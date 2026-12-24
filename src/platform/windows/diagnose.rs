use std::env;
use std::process::ExitCode;
use std::ptr;

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_HOTKEY_ALREADY_REGISTERED, ERROR_SUCCESS, GetLastError, HWND, POINT,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_DWORD, REG_SZ, RegCloseKey, RegOpenKeyExW,
    RegQueryValueExW,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GA_ROOT, GetAncestor, GetForegroundWindow, GetWindowThreadProcessId,
    WindowFromPoint,
};

use super::autostart;
use super::dpi;
use super::hotkey::{self, PAUSE_HOTKEY_ID};
use super::injector::{self, TouchInjector, TouchpadInjector};
use super::instance::{InstanceAcquire, SingleInstance};
use super::integrity::{self, HandleGuard, TargetIntegrity};
use super::locale;
use super::paths;
use crate::core::config::ParsedHotkey;
use crate::core::i18n::Lang;
use crate::platform::PinchInjector;

/// Ejecuta el diagnóstico completo (`dualzoom --diagnose`) en inglés y devuelve código de salida.
pub fn run() -> ExitCode {
    println!(
        "=== DualZoom {} - Diagnostics ===",
        env!("CARGO_PKG_VERSION")
    );
    println!("Architecture: {}", env::consts::ARCH);
    println!("Windows:      {}", read_windows_version_summary());

    if let Ok(exe) = env::current_exe() {
        println!("Executable:   {}", exe.display());
    }
    if let Ok(install_dir) = paths::local_install_dir() {
        println!("User dir:     {}", install_dir.display());
    }

    // Current process integrity level (UIPI)
    let (self_rid, self_elevated) = integrity::query_current_process_integrity();
    let self_target = self_rid.map_or(TargetIntegrity::Unknown, TargetIntegrity::Known);
    println!(
        "Integrity:    {} (elevated={})",
        integrity::integrity_label(self_target),
        self_elevated
    );
    if !self_elevated {
        println!(
            "UIPI note:    While unelevated, DualZoom bypasses elevated windows so clicks/wheel pass through normally."
        );
    }

    // Single-instance check (non-intrusive)
    let mut already_running = false;
    match SingleInstance::acquire_default() {
        Ok(InstanceAcquire::AlreadyRunning) => {
            already_running = true;
            println!("Instance:     Another DualZoom instance is running in this session");
        }
        Ok(InstanceAcquire::Acquired(guard)) => {
            println!("Instance:     No other instance active");
            drop(guard);
        }
        Err(e) => eprintln!("Instance:     Mutex check error -> {e}"),
    }

    match dpi::enable_per_monitor_v2() {
        Ok(()) => println!("DPI mode:     PerMonitorV2 OK"),
        Err(e) => eprintln!("DPI mode:     ERROR -> {e}"),
    }

    let sys_lang = locale::detect_system_lang();
    let mode = paths::config_mode();
    println!("OS language:  {}", sys_lang.code());
    println!("Mode:         {}", mode.as_str());
    println!(
        "Autostart:    {} (HKCU\\...\\Run)",
        autostart::is_enabled_for_mode(mode.is_portable())
    );

    let mut excluded_filter = None;
    match paths::load_or_create_config() {
        Ok(loaded) => {
            let effective_lang = Lang::resolve(loaded.config.language, sys_lang);
            let resolved_backend = injector::resolve_backend(loaded.config.backend);
            println!(
                "config.ini:   {} ({})",
                loaded.path.display(),
                if loaded.created_default {
                    "created now with defaults"
                } else {
                    "existing"
                }
            );
            println!(
                "Settings:     trigger={}, backend={} -> {}, sensitivity={:.2}, smoothing_ms={}, timeout_ms={}, invert={}",
                loaded.config.trigger,
                loaded.config.backend,
                resolved_backend,
                loaded.config.sensitivity,
                loaded.config.smoothing_ms,
                loaded.config.gesture_timeout_ms,
                loaded.config.invert_zoom,
            );
            println!(
                "UI:           language={} (effective={}), autostart={}, pause_hotkey='{}', show_osd={}",
                loaded.config.language,
                effective_lang.code(),
                loaded.config.autostart,
                loaded.config.pause_hotkey,
                loaded.config.show_osd
            );
            println!(
                "Pause hotkey: {}",
                probe_pause_hotkey(&loaded.config.pause_hotkey, already_running)
            );
            println!(
                "Excluded:     {}",
                if loaded.config.excluded_apps.is_empty() {
                    "(none)".to_string()
                } else {
                    loaded.config.excluded_apps.to_list_string()
                }
            );
            if !loaded.config.fallback_apps.is_empty() {
                println!(
                    "Fallback v1x: {}",
                    loaded.config.fallback_apps.to_list_string()
                );
            }
            if !loaded.warnings.is_empty() {
                println!("Config warnings:");
                for w in &loaded.warnings {
                    println!("  - {w}");
                }
            }
            excluded_filter = Some(loaded.config.excluded_apps);
        }
        Err(e) => eprintln!("Error loading config.ini: {e}"),
    }

    // Monitor and hovered/foreground window (UIPI + exclusion check)
    match dpi::cursor_position() {
        Ok(cursor) => {
            println!("Cursor:       ({}, {})", cursor.x, cursor.y);
            if let Ok(m) = dpi::monitor_metrics_at(cursor) {
                println!(
                    "Monitor:      {}x{} | DPI: {}x{} ({:.0}%)",
                    m.monitor_rect.width(),
                    m.monitor_rect.height(),
                    m.dpi_x,
                    m.dpi_y,
                    m.scale_factor() * 100.0
                );
            }
            // SAFETY: `WindowFromPoint` acepta cualquier coordenada.
            let hover_hwnd = unsafe {
                WindowFromPoint(POINT {
                    x: cursor.x,
                    y: cursor.y,
                })
            };
            report_window_status(
                "Hovered window",
                hover_hwnd,
                self_rid,
                excluded_filter.as_ref(),
            );
        }
        Err(e) => eprintln!("Error reading cursor position: {e}"),
    }

    // SAFETY: `GetForegroundWindow` no tiene precondiciones.
    let fg_hwnd = unsafe { GetForegroundWindow() };
    report_window_status(
        "Active window ",
        fg_hwnd,
        self_rid,
        excluded_filter.as_ref(),
    );

    // RAII lifecycle check of synthetic pointer backends
    let mut ok = true;
    match TouchInjector::new() {
        Ok(inj) => {
            println!("Backend 1:    {} -> OK", inj.backend());
            drop(inj);
        }
        Err(e) => {
            eprintln!("Backend 1:    PT_TOUCH -> ERROR ({e})");
            ok = false;
        }
    }

    let ptp_exported = TouchpadInjector::is_available();
    if ptp_exported {
        match TouchpadInjector::new() {
            Ok(inj) => {
                println!(
                    "Backend 2:    {} -> OK (preferred on Win11 24H2+)",
                    inj.backend()
                );
                drop(inj);
            }
            Err(e) => eprintln!("Backend 2:    PT_TOUCHPAD -> ERROR ({e})"),
        }
    } else {
        println!(
            "Backend 2:    PT_TOUCHPAD -> unavailable on this Windows version (PT_TOUCH will be used)"
        );
    }

    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn probe_pause_hotkey(raw: &str, already_running: bool) -> String {
    match ParsedHotkey::parse(raw) {
        Ok(None) => "disabled".to_string(),
        Err(err) => format!("INVALID ({err})"),
        Ok(Some(hk)) => {
            let mods = hotkey::modifiers_for(hk);
            // SAFETY: Prueba no intrusiva sobre la cola del hilo actual; se libera de inmediato.
            let ok = unsafe { RegisterHotKey(ptr::null_mut(), PAUSE_HOTKEY_ID, mods, hk.vk_code) };
            if ok != 0 {
                // SAFETY: `RegisterHotKey` tuvo éxito justo arriba con el mismo ID.
                unsafe {
                    UnregisterHotKey(ptr::null_mut(), PAUSE_HOTKEY_ID);
                }
                "available (OK)".to_string()
            } else {
                // SAFETY: `GetLastError` refleja el fallo inmediato de `RegisterHotKey`.
                let err = unsafe { GetLastError() };
                if err == ERROR_HOTKEY_ALREADY_REGISTERED {
                    if already_running {
                        "in use (likely by the running DualZoom instance or another app)"
                            .to_string()
                    } else {
                        "CONFLICT (already registered by another application)".to_string()
                    }
                } else {
                    format!("error (Win32 {err})")
                }
            }
        }
    }
}

fn resolve_uwp_child_pid(child_hwnd: HWND, root_hwnd: HWND, root_pid: u32) -> Option<u32> {
    if !child_hwnd.is_null() && child_hwnd != root_hwnd {
        let mut child_pid = 0u32;
        // SAFETY: `child_hwnd` es válido y `child_pid` apunta a un `u32` en stack.
        unsafe {
            GetWindowThreadProcessId(child_hwnd, &mut child_pid);
        }
        if child_pid != 0 && child_pid != root_pid {
            return Some(child_pid);
        }
    }
    let cls: Vec<u16> = "Windows.UI.Core.CoreWindow"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: Busca una ventana hija `Windows.UI.Core.CoreWindow` dentro del host UWP.
    let core = unsafe { FindWindowExW(root_hwnd, ptr::null_mut(), cls.as_ptr(), ptr::null()) };
    if !core.is_null() {
        let mut core_pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(core, &mut core_pid);
        }
        if core_pid != 0 && core_pid != root_pid {
            return Some(core_pid);
        }
    }
    None
}

fn report_window_status(
    label: &str,
    hwnd: HWND,
    self_rid: Option<u32>,
    excluded: Option<&crate::core::filter::AppFilter>,
) {
    if hwnd.is_null() {
        println!("{label}: (none)");
        return;
    }
    // SAFETY: `hwnd` no es nulo y `GA_ROOT` es válido.
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    let target = if root.is_null() { hwnd } else { root };

    let mut pid = 0u32;
    // SAFETY: `target` es válido y `pid` apunta a un `u32` en stack.
    unsafe {
        GetWindowThreadProcessId(target, &mut pid);
    }
    if pid == 0 {
        println!("{label}: unknown PID");
        return;
    }

    let mut buf = [0u16; 1024];
    for attempt in 0..2 {
        // SAFETY: Solicita información mínima del proceso destino.
        let raw_proc = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if raw_proc.is_null() {
            // SAFETY: `GetLastError` refleja el fallo inmediato de `OpenProcess`.
            let err = unsafe { GetLastError() };
            if err == ERROR_ACCESS_DENIED {
                println!(
                    "{label}: PID {pid} - access denied (protected/elevated process; uipi_blocked=true)"
                );
            } else {
                println!("{label}: PID {pid} - unable to query (Win32 error {err})");
            }
            return;
        }
        let proc_guard = HandleGuard(raw_proc);

        let mut len = buf.len() as u32;
        // SAFETY: `proc_guard.0` es válido y `buf` tiene capacidad `len`.
        let ok = unsafe { QueryFullProcessImageNameW(proc_guard.0, 0, buf.as_mut_ptr(), &mut len) };
        let (exe_name, is_excluded) = if ok != 0 && len > 0 {
            let slice = &buf[..(len as usize).min(buf.len())];
            let full = String::from_utf16_lossy(slice);
            let base = full.rsplit(['\\', '/']).next().unwrap_or(&full).to_string();
            if attempt == 0 && base.eq_ignore_ascii_case("ApplicationFrameHost.exe") {
                if let Some(real_pid) = resolve_uwp_child_pid(hwnd, target, pid) {
                    pid = real_pid;
                    continue;
                }
            }
            let excl = excluded.is_some_and(|f| f.matches_path_utf16(slice));
            (base, excl)
        } else {
            ("(unknown)".to_string(), false)
        };

        let target_integrity = integrity::query_process_integrity(proc_guard.0);
        let uipi_blocked = integrity::is_uipi_blocked(self_rid, target_integrity);

        println!(
            "{label}: {exe_name} (PID {pid}, integrity={}, excluded={is_excluded}, uipi_blocked={uipi_blocked})",
            integrity::integrity_label(target_integrity)
        );
        return;
    }
}

fn read_windows_version_summary() -> String {
    let subkey: Vec<u16> = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut hkey: HKEY = ptr::null_mut();
    // SAFETY: Consulta de solo lectura sobre `HKLM\...\CurrentVersion`.
    let status =
        unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), 0, KEY_READ, &mut hkey) };
    if status != ERROR_SUCCESS || hkey.is_null() {
        return "Windows (version unavailable)".to_string();
    }

    let display_ver = reg_read_string(hkey, "DisplayVersion").unwrap_or_default();
    let build_str = reg_read_string(hkey, "CurrentBuildNumber").unwrap_or_default();
    let ubr = reg_read_dword(hkey, "UBR").unwrap_or(0);

    // SAFETY: Cierre determinístico de la clave abierta.
    unsafe {
        RegCloseKey(hkey);
    }

    let build_num: u32 = build_str.parse().unwrap_or(0);
    let os_family = if build_num >= 22000 {
        "Windows 11"
    } else {
        "Windows 10"
    };

    if display_ver.is_empty() {
        format!("{os_family} Build {build_str}.{ubr}")
    } else {
        format!("{os_family} {display_ver} (Build {build_str}.{ubr})")
    }
}

fn reg_read_string(hkey: HKEY, name: &str) -> Option<String> {
    let wname: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let mut reg_type = 0u32;
    let mut size = 0u32;
    // SAFETY: Consulta tamaño del valor `REG_SZ`.
    if unsafe {
        RegQueryValueExW(
            hkey,
            wname.as_ptr(),
            ptr::null(),
            &mut reg_type,
            ptr::null_mut(),
            &mut size,
        )
    } != ERROR_SUCCESS
        || reg_type != REG_SZ
        || size < 2
    {
        return None;
    }

    let mut buf = vec![0u16; (size as usize).div_ceil(2)];
    // SAFETY: `buf` tiene tamaño suficiente en bytes para `size`.
    if unsafe {
        RegQueryValueExW(
            hkey,
            wname.as_ptr(),
            ptr::null(),
            &mut reg_type,
            buf.as_mut_ptr() as *mut u8,
            &mut size,
        )
    } != ERROR_SUCCESS
    {
        return None;
    }
    let nul_pos = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..nul_pos]))
}

fn reg_read_dword(hkey: HKEY, name: &str) -> Option<u32> {
    let wname: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let mut reg_type = 0u32;
    let mut val = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: `val` tiene tamaño exacto de `REG_DWORD`.
    if unsafe {
        RegQueryValueExW(
            hkey,
            wname.as_ptr(),
            ptr::null(),
            &mut reg_type,
            (&mut val as *mut u32) as *mut u8,
            &mut size,
        )
    } == ERROR_SUCCESS
        && reg_type == REG_DWORD
    {
        Some(val)
    } else {
        None
    }
}
