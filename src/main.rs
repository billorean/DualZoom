#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cli;
mod core;
mod platform;

use std::env;
use std::process::ExitCode;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use cli::{CliCommand, RunOptions};
#[cfg(target_os = "windows")]
use platform::windows::{
    WinError, autostart, diagnose, dpi,
    instance::{InstanceAcquire, SingleInstance},
    paths, settings_window,
    tray::{self, TrayHost},
};

static ABORT_REQUESTED: AtomicBool = AtomicBool::new(false);
static MAIN_THREAD_ID: AtomicU32 = AtomicU32::new(0);

fn main() -> ExitCode {
    let command = match cli::parse_args(env::args().skip(1)) {
        Ok(cmd) => cmd,
        Err(err) => {
            attach_parent_console_if_needed();
            eprintln!("{err}\n");
            print_usage();
            return ExitCode::FAILURE;
        }
    };

    match command {
        CliCommand::Help => {
            attach_parent_console_if_needed();
            print_usage();
            ExitCode::SUCCESS
        }
        CliCommand::Version => {
            attach_parent_console_if_needed();
            println!(
                "DualZoom {} - Trackpad pinch-to-zoom for your mouse",
                env!("CARGO_PKG_VERSION")
            );
            ExitCode::SUCCESS
        }
        CliCommand::Diagnose => {
            attach_parent_console_if_needed();
            #[cfg(target_os = "windows")]
            {
                diagnose::run()
            }
            #[cfg(not(target_os = "windows"))]
            {
                eprintln!("DualZoom is only implemented for Windows.");
                ExitCode::FAILURE
            }
        }
        CliCommand::Run(opts) => {
            if opts.verbose {
                attach_parent_console_if_needed();
            }
            #[cfg(target_os = "windows")]
            {
                run_windows(opts)
            }
            #[cfg(not(target_os = "windows"))]
            {
                let _ = opts;
                eprintln!("DualZoom is only implemented for Windows.");
                ExitCode::FAILURE
            }
        }
    }
}

/// Cuando el binario se compila con `windows_subsystem = "windows"`, adjunta la consola padre
/// (PowerShell/CMD) solo para flags CLI (`--diagnose`, `--help`, `--version`, `--verbose`).
fn attach_parent_console_if_needed() {
    #[cfg(all(target_os = "windows", not(debug_assertions)))]
    {
        use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
        // SAFETY: `ATTACH_PARENT_PROCESS` es una constante válida de Win32; si no hay consola
        // padre (p. ej. iniciado desde Explorador), devuelve 0 de forma inofensiva.
        unsafe {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

#[cfg(target_os = "windows")]
fn show_startup_error(msg: &str) {
    eprintln!("{msg}");
    #[cfg(not(debug_assertions))]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
        let title: Vec<u16> = "DualZoom"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let text: Vec<u16> = msg.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: Ambas cadenas UTF-16 están terminadas en nulo.
        unsafe {
            MessageBoxW(
                ptr::null_mut(),
                text.as_ptr(),
                title.as_ptr(),
                MB_OK | MB_ICONERROR,
            );
        }
    }
}

#[cfg(target_os = "windows")]
fn run_windows(opts: RunOptions) -> ExitCode {
    if opts.verbose {
        let _ = install_ctrl_handler();
    }

    if let Err(err) = dpi::enable_per_monitor_v2() {
        show_startup_error(&format!(
            "Failed to enable PerMonitorV2 DPI awareness: {err}"
        ));
        return ExitCode::FAILURE;
    }

    let _single_instance = match SingleInstance::acquire_default() {
        Ok(InstanceAcquire::Acquired(guard)) => guard,
        Ok(InstanceAcquire::AlreadyRunning) => {
            if !opts.minimized {
                let _ = tray::notify_existing_instance_show_settings();
            }
            if opts.verbose {
                eprintln!("DualZoom is already running.");
            }
            return ExitCode::SUCCESS;
        }
        Err(err) => {
            show_startup_error(&format!("Failed to acquire single-instance mutex: {err}"));
            return ExitCode::FAILURE;
        }
    };

    let loaded = match paths::load_or_create_config() {
        Ok(cfg) => cfg,
        Err(err) => {
            show_startup_error(&err);
            return ExitCode::FAILURE;
        }
    };

    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, MSG, TranslateMessage,
    };

    // SAFETY: `GetCurrentThreadId` no tiene precondiciones.
    let tid = unsafe { GetCurrentThreadId() };
    MAIN_THREAD_ID.store(tid, Ordering::Release);

    let host = match TrayHost::start(loaded.config.clone(), opts.backend_override, opts.verbose) {
        Ok(h) => h,
        Err(err) => {
            show_startup_error(&format!("Failed to start DualZoom: {err}"));
            MAIN_THREAD_ID.store(0, Ordering::Release);
            return ExitCode::FAILURE;
        }
    };

    if opts.verbose {
        println!(
            "=== DualZoom {} - Trackpad pinch-to-zoom for your mouse ===",
            env!("CARGO_PKG_VERSION")
        );
        println!(
            "Config:      {} ({})",
            loaded.path.display(),
            loaded.mode.as_str()
        );
        println!(
            "UI language: {} | OSD: {}",
            host.active_lang().code(),
            loaded.config.show_osd
        );
        println!("Backend:     {}", host.active_backend());
        println!(
            "Trigger:     {} | sensitivity={:.2} | smoothing_ms={} | timeout_ms={}",
            loaded.config.trigger,
            loaded.config.sensitivity,
            loaded.config.smoothing_ms,
            loaded.config.gesture_timeout_ms
        );
        println!(
            "Autostart:   {}",
            autostart::is_enabled_for_mode(loaded.mode.is_portable())
        );
        println!("Minimized:   {}", opts.minimized);
    }

    let mut msg = MSG {
        hwnd: ptr::null_mut(),
        message: 0,
        wParam: 0,
        lParam: 0,
        time: 0,
        pt: windows_sys::Win32::Foundation::POINT { x: 0, y: 0 },
    };

    while !ABORT_REQUESTED.load(Ordering::Acquire) {
        // SAFETY: `msg` es un puntero válido; `GetMessageW` duerme con 0% CPU entre mensajes
        // y despacha los callbacks de bandeja, `WM_HOTKEY`, sesión y `WH_MOUSE_LL`.
        let status = unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) };
        if status <= 0 {
            if status < 0 {
                eprintln!("GetMessageW error: {}", WinError::last("GetMessageW"));
            }
            break;
        }
        if settings_window::handle_dialog_message(&msg) {
            continue;
        }
        // SAFETY: `msg` proviene directamente de `GetMessageW`.
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    MAIN_THREAD_ID.store(0, Ordering::Release);
    drop(host);
    ExitCode::SUCCESS
}

#[cfg(target_os = "windows")]
fn install_ctrl_handler() -> Result<(), WinError> {
    use windows_sys::Win32::System::Console::{
        CTRL_BREAK_EVENT, CTRL_C_EVENT, CTRL_CLOSE_EVENT, SetConsoleCtrlHandler,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};

    unsafe extern "system" fn handler(ctrl_type: u32) -> i32 {
        match ctrl_type {
            CTRL_C_EVENT | CTRL_BREAK_EVENT | CTRL_CLOSE_EVENT => {
                ABORT_REQUESTED.store(true, Ordering::Release);
                let tid = MAIN_THREAD_ID.load(Ordering::Acquire);
                if tid != 0 {
                    // SAFETY: `PostThreadMessageW` es thread-safe para despertar `GetMessageW` con `WM_QUIT`.
                    unsafe {
                        PostThreadMessageW(tid, WM_QUIT, 0, 0);
                    }
                }
                1
            }
            _ => 0,
        }
    }

    // SAFETY: `handler` tiene convención `"system"` y solo accede a atómicos y `PostThreadMessageW`.
    let ok = unsafe { SetConsoleCtrlHandler(Some(handler), 1) };
    if ok == 0 {
        return Err(WinError::last("SetConsoleCtrlHandler"));
    }
    Ok(())
}

fn print_usage() {
    println!(
        "DualZoom {} - Trackpad pinch-to-zoom for your mouse\n\
         \n\
         Usage:\n\
         \x20 dualzoom [options]\n\
         \n\
         Options:\n\
         \x20 --minimized                    Start quietly in the system tray\n\
         \x20 --diagnose                     Print environment, DPI, UIPI, backend, and config diagnostics\n\
         \x20 --backend <auto|touchpad|touch>\n\
         \x20                                Temporarily override the injection backend\n\
         \x20 --verbose, -v                  Log worker state transitions to the parent console\n\
         \x20 --version, -V                  Show version\n\
         \x20 --help, -h                     Show this help",
        env!("CARGO_PKG_VERSION")
    );
}
