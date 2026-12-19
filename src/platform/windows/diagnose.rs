use std::env;
use std::ffi::c_void;
use std::process::ExitCode;
use std::ptr;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_SUCCESS, GetLastError, HANDLE, HWND, POINT,
};
use windows_sys::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TOKEN_ELEVATION,
    TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenElevation, TokenIntegrityLevel,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_DWORD, REG_SZ, RegCloseKey, RegOpenKeyExW,
    RegQueryValueExW,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GetAncestor, GetForegroundWindow, GetWindowThreadProcessId, WindowFromPoint,
};

use super::autostart;
use super::dpi;
use super::injector::{self, TouchInjector, TouchpadInjector};
use super::instance::{InstanceAcquire, SingleInstance};
use super::locale;
use super::paths;
use crate::core::i18n::Lang;
use crate::platform::PinchInjector;

const SECURITY_MANDATORY_LOW_RID: u32 = 0x1000;
const SECURITY_MANDATORY_MEDIUM_RID: u32 = 0x2000;
const SECURITY_MANDATORY_HIGH_RID: u32 = 0x3000;
const SECURITY_MANDATORY_SYSTEM_RID: u32 = 0x4000;

struct HandleGuard(HANDLE);

impl Drop for HandleGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` es un handle de proceso o token válido cerrado exactamente una vez.
            unsafe {
                CloseHandle(self.0);
            }
            self.0 = ptr::null_mut();
        }
    }
}

/// Ejecuta el diagnóstico completo (`dualzoom --diagnose`) y devuelve código de salida.
pub fn run() -> ExitCode {
    println!(
        "=== DualZoom {} — Diagnóstico ===",
        env!("CARGO_PKG_VERSION")
    );
    println!("Arquitectura: {}", env::consts::ARCH);
    println!("Windows:      {}", read_windows_version_summary());

    if let Ok(exe) = env::current_exe() {
        println!("Ejecutable:   {}", exe.display());
    }
    if let Ok(install_dir) = paths::local_install_dir() {
        println!("Dir usuario:  {}", install_dir.display());
    }

    // Nivel de integridad propio (UIPI)
    let (self_rid, self_elevated) = query_current_process_integrity();
    println!(
        "Integridad:   {} (elevado={})",
        integrity_label(self_rid),
        self_elevated
    );
    if !self_elevated {
        println!(
            "Nota UIPI:    Sin elevación, Windows bloquea la inyección sobre ventanas ejecutadas como Administrador."
        );
    }

    // Estado de instancia única (comprobación no intrusiva)
    match SingleInstance::acquire_default() {
        Ok(InstanceAcquire::AlreadyRunning) => {
            println!("Instancia:    DualZoom ya está en ejecución en esta sesión");
        }
        Ok(InstanceAcquire::Acquired(guard)) => {
            println!("Instancia:    Ninguna otra instancia activa");
            drop(guard);
        }
        Err(e) => eprintln!("Instancia:    Error comprobando mutex -> {e}"),
    }

    match dpi::enable_per_monitor_v2() {
        Ok(()) => println!("DPI mode:     PerMonitorV2 OK"),
        Err(e) => eprintln!("DPI mode:     ERROR -> {e}"),
    }

    let sys_lang = locale::detect_system_lang();
    println!("Idioma SO:    {}", sys_lang.code());
    println!("Autoinicio:   {} (HKCU\\...\\Run)", autostart::is_enabled());

    let mut excluded_filter = None;
    match paths::load_or_create_config() {
        Ok(loaded) => {
            let effective_lang = Lang::resolve(loaded.config.language, sys_lang);
            let resolved_backend = injector::resolve_backend(loaded.config.backend);
            println!(
                "config.ini:   {} ({})",
                loaded.path.display(),
                if loaded.created_default {
                    "creado ahora con defaults"
                } else {
                    "existente"
                }
            );
            println!(
                "Ajustes:      trigger={}, backend={} -> {}, sensitivity={:.2}, smoothing_ms={}, timeout_ms={}, invert={}",
                loaded.config.trigger,
                loaded.config.backend,
                resolved_backend,
                loaded.config.sensitivity,
                loaded.config.smoothing_ms,
                loaded.config.gesture_timeout_ms,
                loaded.config.invert_zoom,
            );
            println!(
                "Interfaz:     language={} (efectivo={}), autostart={}, pause_hotkey='{}'",
                loaded.config.language,
                effective_lang.code(),
                loaded.config.autostart,
                loaded.config.pause_hotkey
            );
            println!(
                "Excluidas:    {}",
                if loaded.config.excluded_apps.is_empty() {
                    "(ninguna)".to_string()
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
                println!("Advertencias en config.ini:");
                for w in &loaded.warnings {
                    println!("  - {w}");
                }
            }
            excluded_filter = Some(loaded.config.excluded_apps);
        }
        Err(e) => eprintln!("Error cargando config.ini: {e}"),
    }

    // Monitor y ventana bajo cursor / en primer plano (chequeo UIPI + exclusión)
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
            let hover_hwnd = unsafe { WindowFromPoint(POINT { x: cursor.x, y: cursor.y }) };
            report_window_status(
                "Ventana bajo cursor",
                hover_hwnd,
                self_rid,
                excluded_filter.as_ref(),
            );
        }
        Err(e) => eprintln!("Error leyendo cursor: {e}"),
    }

    // SAFETY: `GetForegroundWindow` no tiene precondiciones.
    let fg_hwnd = unsafe { GetForegroundWindow() };
    report_window_status(
        "Ventana activa",
        fg_hwnd,
        self_rid,
        excluded_filter.as_ref(),
    );

    // Prueba de creación/liberación RAII de backends sintéticos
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
                println!("Backend 2:    {} -> OK (preferido en Win11 24H2+)", inj.backend());
                drop(inj);
            }
            Err(e) => eprintln!("Backend 2:    PT_TOUCHPAD -> ERROR ({e})"),
        }
    } else {
        println!(
            "Backend 2:    PT_TOUCHPAD -> no disponible en esta versión de Windows (se usará PT_TOUCH)"
        );
    }

    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn report_window_status(
    label: &str,
    hwnd: HWND,
    self_rid: Option<u32>,
    excluded: Option<&crate::core::filter::AppFilter>,
) {
    if hwnd.is_null() {
        println!("{label}: (ninguna)");
        return;
    }
    // SAFETY: `hwnd` no es nulo y `GA_ROOT` es válido.
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    let target = if root.is_null() { hwnd } else { root };

    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(target, &mut pid);
    }
    if pid == 0 {
        println!("{label}: PID desconocido");
        return;
    }

    // SAFETY: Solicita información mínima del proceso destino.
    let raw_proc = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw_proc.is_null() {
        let err = unsafe { GetLastError() };
        if err == ERROR_ACCESS_DENIED {
            println!("{label}: PID {pid} — acceso denegado (proceso protegido/elevado; UIPI bloqueará zoom)");
        } else {
            println!("{label}: PID {pid} — no consultable (Win32 error {err})");
        }
        return;
    }
    let proc_guard = HandleGuard(raw_proc);

    let mut buf = [0u16; 512];
    let mut len = buf.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(proc_guard.0, 0, buf.as_mut_ptr(), &mut len) };
    let (exe_name, is_excluded) = if ok != 0 && len > 0 {
        let slice = &buf[..(len as usize).min(buf.len())];
        let full = String::from_utf16_lossy(slice);
        let base = full
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(&full)
            .to_string();
        let excl = excluded.is_some_and(|f| f.matches_path_utf16(slice));
        (base, excl)
    } else {
        ("(desconocido)".to_string(), false)
    };

    let target_rid = query_process_integrity_rid(proc_guard.0);
    let uipi_blocked = match (self_rid, target_rid) {
        (Some(me), Some(other)) => other > me,
        _ => false,
    };

    println!(
        "{label}: {exe_name} (PID {pid}, integridad={}, excluida={is_excluded}, bloqueada_UIPI={uipi_blocked})",
        integrity_label(target_rid)
    );
}

fn query_current_process_integrity() -> (Option<u32>, bool) {
    // SAFETY: `GetCurrentProcess` devuelve un pseudo-handle que no requiere `CloseHandle`.
    let current = unsafe { GetCurrentProcess() };
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: Abre el token actual solo para consulta (`TOKEN_QUERY`).
    if unsafe { OpenProcessToken(current, TOKEN_QUERY, &mut token) } == 0 || token.is_null() {
        return (None, false);
    }
    let token_guard = HandleGuard(token);

    let rid = query_token_integrity_rid(token_guard.0);

    let mut elev = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut ret_len = 0u32;
    // SAFETY: `elev` tiene el tamaño exacto de `TOKEN_ELEVATION`.
    let elevated = unsafe {
        GetTokenInformation(
            token_guard.0,
            TokenElevation,
            (&mut elev as *mut TOKEN_ELEVATION) as *mut c_void,
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        ) != 0
            && elev.TokenIsElevated != 0
    };

    (rid, elevated)
}

fn query_process_integrity_rid(proc_handle: HANDLE) -> Option<u32> {
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: `proc_handle` es válido y solo se pide `TOKEN_QUERY`.
    if unsafe { OpenProcessToken(proc_handle, TOKEN_QUERY, &mut token) } == 0 || token.is_null() {
        return None;
    }
    let token_guard = HandleGuard(token);
    query_token_integrity_rid(token_guard.0)
}

fn query_token_integrity_rid(token: HANDLE) -> Option<u32> {
    let mut needed = 0u32;
    // SAFETY: Primera llamada con buffer nulo para consultar tamaño requerido.
    unsafe {
        GetTokenInformation(token, TokenIntegrityLevel, ptr::null_mut(), 0, &mut needed);
    }
    if needed == 0 || needed > 4096 {
        return None;
    }

    // Buffer alineado a `usize` para alojar `TOKEN_MANDATORY_LABEL` + SID.
    let words = (needed as usize).div_ceil(size_of::<usize>());
    let mut buf = vec![0usize; words];
    let mut ret_len = 0u32;
    // SAFETY: `buf` está alineado y tiene al menos `needed` bytes.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenIntegrityLevel,
            buf.as_mut_ptr() as *mut c_void,
            needed,
            &mut ret_len,
        )
    };
    if ok == 0 {
        return None;
    }

    // SAFETY: `GetTokenInformation` inicializó `TOKEN_MANDATORY_LABEL` al principio de `buf`.
    let label = unsafe { &*(buf.as_ptr() as *const TOKEN_MANDATORY_LABEL) };
    let sid = label.Label.Sid;
    if sid.is_null() {
        return None;
    }

    // SAFETY: `sid` es un SID válido dentro de `buf` mientras `buf` esté vivo.
    let count_ptr = unsafe { GetSidSubAuthorityCount(sid) };
    if count_ptr.is_null() {
        return None;
    }
    let sub_count = unsafe { *count_ptr } as u32;
    if sub_count == 0 {
        return None;
    }

    let rid_ptr = unsafe { GetSidSubAuthority(sid, sub_count - 1) };
    if rid_ptr.is_null() {
        return None;
    }
    Some(unsafe { *rid_ptr })
}

fn integrity_label(rid: Option<u32>) -> &'static str {
    match rid {
        None => "desconocida",
        Some(r) if r < SECURITY_MANDATORY_LOW_RID => "Untrusted",
        Some(r) if r < SECURITY_MANDATORY_MEDIUM_RID => "Low",
        Some(r) if r < SECURITY_MANDATORY_HIGH_RID => "Medium (usuario estándar)",
        Some(r) if r < SECURITY_MANDATORY_SYSTEM_RID => "High (Administrador)",
        Some(_) => "System",
    }
}

fn read_windows_version_summary() -> String {
    let subkey: Vec<u16> = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut hkey: HKEY = ptr::null_mut();
    // SAFETY: Consulta de solo lectura sobre `HKLM\...\CurrentVersion`.
    let status = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), 0, KEY_READ, &mut hkey) };
    if status != ERROR_SUCCESS || hkey.is_null() {
        return "Windows (versión no disponible)".to_string();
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
