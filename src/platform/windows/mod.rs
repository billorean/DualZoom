pub mod autostart;
pub mod diagnose;
pub mod dpi;
pub mod hook;
pub mod hotkey;
pub mod injector;
pub mod instance;
pub mod integrity;
pub mod locale;
pub mod osd;
pub mod paths;
pub mod settings_window;
pub mod tray;
pub mod window_watch;
pub mod worker;

use std::fmt;

use windows_sys::Win32::Foundation::GetLastError;

/// Error de llamada Win32 con contexto y código devuelto por `GetLastError`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WinError {
    pub context: &'static str,
    pub code: u32,
}

impl WinError {
    pub fn last(context: &'static str) -> Self {
        // SAFETY: `GetLastError` es thread-safe y no tiene precondiciones de memoria.
        let code = unsafe { GetLastError() };
        Self { context, code }
    }

    pub const fn from_code(context: &'static str, code: u32) -> Self {
        Self { context, code }
    }
}

impl fmt::Display for WinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} failed (Win32 error {} / 0x{:08X})",
            self.context, self.code, self.code
        )
    }
}

impl std::error::Error for WinError {}
