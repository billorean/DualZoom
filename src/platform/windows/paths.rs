use std::ffi::{OsString, c_void};
use std::fs;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::ptr;
use std::slice;

use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::UI::Shell::{
    FOLDERID_LocalAppData, FOLDERID_RoamingAppData, SHGetKnownFolderPath,
};
use windows_sys::core::{GUID, PWSTR};

use super::WinError;
use super::autostart;
use super::locale;
use crate::core::config::{Config, ConfigWarning};
use crate::core::i18n::Lang;

const APP_DIR_NAME: &str = "DualZoom";
const CONFIG_FILE_NAME: &str = "config.ini";

/// Resultado de cargar (o inicializar por primera vez) `%APPDATA%\DualZoom\config.ini`.
#[derive(Debug)]
pub struct LoadedConfig {
    pub path: PathBuf,
    pub config: Config,
    pub warnings: Vec<ConfigWarning>,
    pub created_default: bool,
}

/// Guard RAII para liberar buffers devueltos por APIs Shell mediante `CoTaskMemFree`.
struct CoTaskMemGuard(PWSTR);

impl Drop for CoTaskMemGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` fue asignado por `SHGetKnownFolderPath` con el asignador COM.
            unsafe {
                CoTaskMemFree(self.0 as *const c_void);
            }
            self.0 = ptr::null_mut();
        }
    }
}

fn known_folder_path(folder_id: &GUID, ctx: &'static str) -> Result<PathBuf, WinError> {
    let mut raw_ptr: PWSTR = ptr::null_mut();
    // SAFETY: `folder_id` es un GUID Win32 válido, `htoken = null` consulta el usuario actual,
    // y `raw_ptr` recibe el buffer UTF-16 terminado en nulo asignado por Shell.
    let hr = unsafe { SHGetKnownFolderPath(folder_id, 0, ptr::null_mut(), &mut raw_ptr) };
    let _guard = CoTaskMemGuard(raw_ptr);

    if hr < 0 || raw_ptr.is_null() {
        return Err(WinError::from_code(ctx, hr as u32));
    }

    // SAFETY: `SHGetKnownFolderPath` garantiza una cadena UTF-16 terminada en nulo válida
    // mientras `_guard` permanezca vivo.
    let len = unsafe {
        let mut n = 0usize;
        while *raw_ptr.add(n) != 0 {
            n += 1;
        }
        n
    };
    let wide = unsafe { slice::from_raw_parts(raw_ptr, len) };
    Ok(PathBuf::from(OsString::from_wide(wide)))
}

/// Devuelve `%APPDATA%\DualZoom` mediante `SHGetKnownFolderPath(FOLDERID_RoamingAppData)`.
pub fn config_dir() -> Result<PathBuf, WinError> {
    Ok(known_folder_path(
        &FOLDERID_RoamingAppData,
        "SHGetKnownFolderPath(RoamingAppData)",
    )?
    .join(APP_DIR_NAME))
}

/// Devuelve `%APPDATA%\DualZoom\config.ini`.
pub fn config_file_path() -> Result<PathBuf, WinError> {
    Ok(config_dir()?.join(CONFIG_FILE_NAME))
}

/// Devuelve el directorio de instalación por usuario (`%LocalAppData%\Programs\DualZoom`).
pub fn local_install_dir() -> Result<PathBuf, WinError> {
    Ok(
        known_folder_path(&FOLDERID_LocalAppData, "SHGetKnownFolderPath(LocalAppData)")?
            .join("Programs")
            .join(APP_DIR_NAME),
    )
}

/// Carga `%APPDATA%\DualZoom\config.ini`. Si no existe, crea el directorio y escribe el archivo
/// comentado con los valores por defecto (sincronizando `autostart` con el estado real del Registro).
pub fn load_or_create_config() -> Result<LoadedConfig, String> {
    let path = config_file_path().map_err(|e| format!("Failed to resolve %APPDATA%: {e}"))?;

    if !path.exists() {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                format!(
                    "Failed to create configuration directory '{}': {e}",
                    parent.display()
                )
            })?;
        }
        let default_cfg = Config {
            autostart: autostart::is_enabled(),
            ..Config::default()
        };
        let lang = Lang::resolve(default_cfg.language, locale::detect_system_lang());
        let ini_text = default_cfg.to_ini_string_for_lang(lang);
        fs::write(&path, ini_text).map_err(|e| {
            format!(
                "Failed to write initial configuration to '{}': {e}",
                path.display()
            )
        })?;
        return Ok(LoadedConfig {
            path,
            config: default_cfg,
            warnings: Vec::new(),
            created_default: true,
        });
    }

    let raw = fs::read_to_string(&path)
        .map_err(|e| format!("Failed to read '{}': {e}", path.display()))?;
    let (config, warnings) = Config::parse_ini(&raw);

    Ok(LoadedConfig {
        path,
        config,
        warnings,
        created_default: false,
    })
}

/// Guarda `config` en `%APPDATA%\DualZoom\config.ini`, creando el directorio si no existe.
pub fn save_config(config: &Config) -> Result<(), String> {
    let path = config_file_path().map_err(|e| format!("Failed to resolve %APPDATA%: {e}"))?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create directory '{}': {e}", parent.display()))?;
    }
    let lang = Lang::resolve(config.language, locale::detect_system_lang());
    fs::write(&path, config.to_ini_string_for_lang(lang))
        .map_err(|e| format!("Failed to save '{}': {e}", path.display()))
}

/// Actualiza la línea `autostart = true|false` en `config.ini` preservando comentarios y formato.
pub fn update_autostart_setting(enabled: bool) -> Result<(), String> {
    let path = config_file_path().map_err(|e| format!("Failed to resolve %APPDATA%: {e}"))?;
    let content = match fs::read_to_string(&path) {
        Ok(c) => c,
        Err(_) => {
            let cfg = Config::default();
            let lang = Lang::resolve(cfg.language, locale::detect_system_lang());
            cfg.to_ini_string_for_lang(lang)
        }
    };

    let target_line = format!("autostart = {enabled}");
    let mut replaced = false;
    let mut out = String::with_capacity(content.len() + 32);

    for line in content.lines() {
        let trimmed = line.trim();
        let is_autostart = !trimmed.starts_with('#')
            && !trimmed.starts_with(';')
            && trimmed
                .split_once('=')
                .is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case("autostart"));
        if is_autostart && !replaced {
            out.push_str(&target_line);
            out.push('\n');
            replaced = true;
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }

    if !replaced {
        out.push_str(&target_line);
        out.push('\n');
    }

    fs::write(&path, out).map_err(|e| format!("Failed to save '{}': {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_roaming_and_local_paths() {
        let cfg = config_file_path().expect("debe resolver %APPDATA%\\DualZoom\\config.ini");
        assert!(cfg.ends_with(PathBuf::from("DualZoom").join("config.ini")));

        let install =
            local_install_dir().expect("debe resolver %LocalAppData%\\Programs\\DualZoom");
        assert!(install.ends_with(PathBuf::from("Programs").join("DualZoom")));
    }
}
