use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey, UnregisterHotKey,
};

use super::WinError;
use crate::core::config::ParsedHotkey;

/// Identificador interno de `WM_HOTKEY` para pausar/reanudar DualZoom.
pub const PAUSE_HOTKEY_ID: i32 = 1;

/// Wrapper RAII sobre `RegisterHotKey` / `UnregisterHotKey` (sin necesidad de `WH_KEYBOARD_LL`).
pub struct PauseHotkey {
    hwnd: HWND,
    id: i32,
}

/// Convierte los modificadores de `ParsedHotkey` al bitmask `MOD_*` de Win32 con `MOD_NOREPEAT`.
pub const fn modifiers_for(hotkey: ParsedHotkey) -> u32 {
    let mut mods = MOD_NOREPEAT;
    if hotkey.ctrl {
        mods |= MOD_CONTROL;
    }
    if hotkey.alt {
        mods |= MOD_ALT;
    }
    if hotkey.shift {
        mods |= MOD_SHIFT;
    }
    if hotkey.win {
        mods |= MOD_WIN;
    }
    mods
}

impl PauseHotkey {
    pub fn register(hwnd: HWND, hotkey: ParsedHotkey) -> Result<Self, WinError> {
        let mods = modifiers_for(hotkey);

        // SAFETY: `hwnd` es una ventana válida del hilo actual y `mods`/`vk_code` están validados.
        let ok = unsafe { RegisterHotKey(hwnd, PAUSE_HOTKEY_ID, mods, hotkey.vk_code) };
        if ok == 0 {
            return Err(WinError::last("RegisterHotKey(pause_hotkey)"));
        }

        Ok(Self {
            hwnd,
            id: PAUSE_HOTKEY_ID,
        })
    }
}

impl Drop for PauseHotkey {
    fn drop(&mut self) {
        if !self.hwnd.is_null() {
            // SAFETY: `self.hwnd` sigue viva mientras `PauseHotkey` existe (orden inverso RAII).
            unsafe {
                UnregisterHotKey(self.hwnd, self.id);
            }
            self.hwnd = std::ptr::null_mut();
        }
    }
}
