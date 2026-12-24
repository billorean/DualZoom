use std::env;
use std::ptr;

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ, RegCloseKey, RegDeleteValueW,
    RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};

use super::WinError;

const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE_NAME: &str = "DualZoom";

struct RegKeyGuard(HKEY);

impl Drop for RegKeyGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` fue abierto por `RegOpenKeyExW` y solo se cierra una vez.
            unsafe {
                RegCloseKey(self.0);
            }
            self.0 = ptr::null_mut();
        }
    }
}

fn to_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn open_run_key(access: u32) -> Result<RegKeyGuard, WinError> {
    let subkey = to_wide_nul(RUN_SUBKEY);
    let mut hkey: HKEY = ptr::null_mut();
    // SAFETY: `HKEY_CURRENT_USER` es una clave predefinida válida y `subkey` termina en nulo.
    let status = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, access, &mut hkey) };
    if status != ERROR_SUCCESS {
        return Err(WinError::from_code("RegOpenKeyExW(HKCU\\...\\Run)", status));
    }
    Ok(RegKeyGuard(hkey))
}

/// Comprueba si existe la entrada `"DualZoom"` en `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
pub fn is_enabled() -> bool {
    let Ok(key) = open_run_key(KEY_READ) else {
        return false;
    };
    let name = to_wide_nul(VALUE_NAME);
    let mut reg_type = 0u32;
    let mut data_len = 0u32;
    // SAFETY: Consulta solo existencia y longitud (`lpdata = null`).
    let status = unsafe {
        RegQueryValueExW(
            key.0,
            name.as_ptr(),
            ptr::null(),
            &mut reg_type,
            ptr::null_mut(),
            &mut data_len,
        )
    };
    status == ERROR_SUCCESS && reg_type == REG_SZ && data_len > 2
}

/// Comprueba si la entrada de autoinicio apunta exactamente al ejecutable actual (`--minimized`).
pub fn is_pointing_to_current_exe() -> bool {
    let Ok(exe_path) = env::current_exe() else {
        return false;
    };
    let expected = format!("\"{}\" --minimized", exe_path.display());

    let Ok(key) = open_run_key(KEY_READ) else {
        return false;
    };
    let name = to_wide_nul(VALUE_NAME);
    let mut reg_type = 0u32;
    let mut data_len = 0u32;
    // SAFETY: Primera consulta solo para conocer la longitud requerida.
    let status = unsafe {
        RegQueryValueExW(
            key.0,
            name.as_ptr(),
            ptr::null(),
            &mut reg_type,
            ptr::null_mut(),
            &mut data_len,
        )
    };
    if status != ERROR_SUCCESS || reg_type != REG_SZ || data_len < 2 {
        return false;
    }

    let u16_len = (data_len as usize).div_ceil(2);
    let mut buf = vec![0u16; u16_len];
    let mut actual_len = (buf.len() * size_of::<u16>()) as u32;
    // SAFETY: `buf` tiene tamaño suficiente y termina en `u16` válido.
    let q_status = unsafe {
        RegQueryValueExW(
            key.0,
            name.as_ptr(),
            ptr::null(),
            &mut reg_type,
            buf.as_mut_ptr() as *mut u8,
            &mut actual_len,
        )
    };
    if q_status != ERROR_SUCCESS || reg_type != REG_SZ {
        return false;
    }

    let valid_u16 = (actual_len as usize / 2).min(buf.len());
    let slice = &buf[..valid_u16];
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    let value = String::from_utf16_lossy(&slice[..end]);
    value.trim().eq_ignore_ascii_case(&expected)
}

/// Crea o elimina la entrada de autoinicio por usuario apuntando al ejecutable actual con `--minimized`.
pub fn set_enabled(enabled: bool) -> Result<(), WinError> {
    let key = open_run_key(KEY_WRITE)?;
    let name = to_wide_nul(VALUE_NAME);

    if enabled {
        let exe_path = env::current_exe().map_err(|e| {
            WinError::from_code("env::current_exe", e.raw_os_error().unwrap_or(2) as u32)
        })?;
        let command = format!("\"{}\" --minimized", exe_path.display());
        let wide_cmd = to_wide_nul(&command);
        let byte_len = (wide_cmd.len() * size_of::<u16>()) as u32;

        // SAFETY: `wide_cmd` es UTF-16 terminado en nulo y `byte_len` refleja su tamaño exacto en bytes.
        let status = unsafe {
            RegSetValueExW(
                key.0,
                name.as_ptr(),
                0,
                REG_SZ,
                wide_cmd.as_ptr() as *const u8,
                byte_len,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(WinError::from_code("RegSetValueExW(Run\\DualZoom)", status));
        }
    } else {
        // SAFETY: `key.0` está abierto con `KEY_WRITE` y `name` es UTF-16 terminado en nulo.
        let status = unsafe { RegDeleteValueW(key.0, name.as_ptr()) };
        if status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND {
            return Err(WinError::from_code(
                "RegDeleteValueW(Run\\DualZoom)",
                status,
            ));
        }
    }

    Ok(())
}

/// Comprueba si el autoinicio está activo para el modo actual.
/// En modo portable solo devuelve `true` si la entrada del Registro apunta a este ejecutable.
pub fn is_enabled_for_mode(portable: bool) -> bool {
    if portable {
        is_pointing_to_current_exe()
    } else {
        is_enabled()
    }
}

/// Sincroniza el Registro con `enabled` respetando el modo portable (en modo portable con
/// `enabled == false` no modifica el Registro a menos que la entrada apunte a este ejecutable).
pub fn sync_for_mode(portable: bool, enabled: bool) -> Result<(), WinError> {
    if enabled {
        if !is_pointing_to_current_exe() {
            set_enabled(true)?;
        }
    } else if portable {
        if is_pointing_to_current_exe() {
            set_enabled(false)?;
        }
    } else if is_enabled() {
        set_enabled(false)?;
    }
    Ok(())
}
