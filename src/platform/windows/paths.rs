use std::ffi::{OsString, c_void};
use std::fs;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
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
const PORTABLE_MARKER_FILES: &[&str] = &["portable", "portable.txt"];

/// Modo de almacenamiento de configuración resuelto al arranque.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigMode {
    /// Modo instalado estándar (`%APPDATA%\DualZoom\config.ini`).
    Installed,
    /// Modo portable (`config.ini` en la misma carpeta que `dualzoom.exe`).
    Portable,
}

impl ConfigMode {
    pub const fn is_portable(self) -> bool {
        matches!(self, Self::Portable)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Installed => "installed",
            Self::Portable => "portable",
        }
    }
}

/// Resultado de cargar (o inicializar por primera vez) `config.ini`.
#[derive(Debug)]
pub struct LoadedConfig {
    pub mode: ConfigMode,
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

fn current_exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
}

fn is_portable_dir(dir: &Path) -> bool {
    if dir.join(CONFIG_FILE_NAME).is_file() {
        return true;
    }
    PORTABLE_MARKER_FILES
        .iter()
        .any(|marker| dir.join(marker).is_file())
}

fn resolve_config_location_in(
    exe_dir: Option<&Path>,
    roaming_app_dir: &Path,
) -> (ConfigMode, PathBuf) {
    if let Some(dir) = exe_dir {
        if is_portable_dir(dir) {
            return (ConfigMode::Portable, dir.join(CONFIG_FILE_NAME));
        }
    }
    (
        ConfigMode::Installed,
        roaming_app_dir.join(CONFIG_FILE_NAME),
    )
}

/// Indica si DualZoom está ejecutándose en modo portable (archivo marcador `portable` o
/// `config.ini` presente junto a `dualzoom.exe`).
pub fn config_mode() -> ConfigMode {
    if current_exe_dir().as_deref().is_some_and(is_portable_dir) {
        ConfigMode::Portable
    } else {
        ConfigMode::Installed
    }
}

/// Resuelve el modo (`portable` o `installed`) y la ruta efectiva de `config.ini`.
pub fn config_location() -> Result<(ConfigMode, PathBuf), WinError> {
    if let Some(dir) = current_exe_dir() {
        if is_portable_dir(&dir) {
            return Ok((ConfigMode::Portable, dir.join(CONFIG_FILE_NAME)));
        }
    }
    let roaming_dir = known_folder_path(
        &FOLDERID_RoamingAppData,
        "SHGetKnownFolderPath(RoamingAppData)",
    )?
    .join(APP_DIR_NAME);
    Ok(resolve_config_location_in(None, &roaming_dir))
}

/// Devuelve el directorio activo de configuración (`%APPDATA%\DualZoom` o la carpeta del `.exe`
/// en modo portable).
pub fn config_dir() -> Result<PathBuf, WinError> {
    let (_, file_path) = config_location()?;
    Ok(file_path
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf))
}

/// Devuelve la ruta efectiva de `config.ini` (`%APPDATA%\DualZoom\config.ini` o junto al `.exe`
/// en modo portable).
pub fn config_file_path() -> Result<PathBuf, WinError> {
    Ok(config_location()?.1)
}

/// Devuelve el directorio de instalación por usuario (`%LocalAppData%\Programs\DualZoom`).
pub fn local_install_dir() -> Result<PathBuf, WinError> {
    Ok(
        known_folder_path(&FOLDERID_LocalAppData, "SHGetKnownFolderPath(LocalAppData)")?
            .join("Programs")
            .join(APP_DIR_NAME),
    )
}

fn write_file_atomic(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            format!(
                "Failed to create configuration directory '{}': {e}",
                parent.display()
            )
        })?;
    }
    let tmp_path = path.with_extension("ini.tmp");
    fs::write(&tmp_path, content)
        .map_err(|e| format!("Failed to write temporary '{}': {e}", tmp_path.display()))?;
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed to save '{}': {err}", path.display()));
    }
    Ok(())
}

/// Carga `config.ini` (desde la carpeta del ejecutable en modo portable o desde
/// `%APPDATA%\DualZoom\config.ini` en modo instalado). Si no existe, lo crea con comentarios
/// y valores por defecto.
pub fn load_or_create_config() -> Result<LoadedConfig, String> {
    let (mode, path) =
        config_location().map_err(|e| format!("Failed to resolve configuration path: {e}"))?;

    if !path.exists() {
        let default_cfg = Config {
            autostart: match mode {
                ConfigMode::Installed => autostart::is_enabled(),
                ConfigMode::Portable => false,
            },
            ..Config::default()
        };
        let lang = Lang::resolve(default_cfg.language, locale::detect_system_lang());
        let ini_text = default_cfg.to_ini_string_for_lang(lang);
        write_file_atomic(&path, &ini_text)?;
        return Ok(LoadedConfig {
            mode,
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
        mode,
        path,
        config,
        warnings,
        created_default: false,
    })
}

/// Guarda `config` en la ruta activa de `config.ini`, creando el directorio si no existe.
pub fn save_config(config: &Config) -> Result<(), String> {
    let path =
        config_file_path().map_err(|e| format!("Failed to resolve configuration path: {e}"))?;
    let lang = Lang::resolve(config.language, locale::detect_system_lang());
    write_file_atomic(&path, &config.to_ini_string_for_lang(lang))
}

/// Actualiza la línea `autostart = true|false` en `config.ini` preservando comentarios y formato.
pub fn update_autostart_setting(enabled: bool) -> Result<(), String> {
    let path =
        config_file_path().map_err(|e| format!("Failed to resolve configuration path: {e}"))?;
    let content = match fs::read_to_string(&path) {
        Ok(c) => c,
        Err(_) => {
            let cfg = Config::default();
            let lang = Lang::resolve(cfg.language, locale::detect_system_lang());
            cfg.to_ini_string_for_lang(lang)
        }
    };

    let out = patch_autostart_in_ini(&content, enabled);
    write_file_atomic(&path, &out)
}

fn patch_autostart_in_ini(content: &str, enabled: bool) -> String {
    let target_line = format!("autostart = {enabled}");
    let mut section = String::new();
    let mut replaced = false;
    let mut lines_out: Vec<String> = Vec::new();
    let mut general_header_idx: Option<usize> = None;

    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix('[') {
            if let Some(end) = rest.find(']') {
                section = rest[..end].trim().to_ascii_lowercase();
                if section == "general" && general_header_idx.is_none() {
                    general_header_idx = Some(lines_out.len());
                }
            }
            lines_out.push(line.to_string());
            continue;
        }

        let in_general = section.is_empty() || section == "general";
        let is_autostart = in_general
            && !trimmed.starts_with('#')
            && !trimmed.starts_with(';')
            && trimmed
                .split_once('=')
                .is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case("autostart"));
        if is_autostart && !replaced {
            lines_out.push(target_line.clone());
            replaced = true;
        } else {
            lines_out.push(line.to_string());
        }
    }

    if !replaced {
        if let Some(idx) = general_header_idx {
            lines_out.insert(idx + 1, target_line);
        } else {
            lines_out.insert(0, "[general]".to_string());
            lines_out.insert(1, target_line);
        }
    }

    let mut out = lines_out.join("\n");
    out.push('\n');
    out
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

    #[test]
    fn portable_mode_detects_marker_or_local_ini_without_affecting_installed_mode() {
        let base = std::env::temp_dir().join(format!("dualzoom_paths_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let roaming = base.join("roaming").join("DualZoom");
        let exe_installed = base.join("exe_installed");
        let exe_marker = base.join("exe_marker");
        let exe_marker_txt = base.join("exe_marker_txt");
        let exe_local_ini = base.join("exe_local_ini");
        for dir in [&exe_installed, &exe_marker, &exe_marker_txt, &exe_local_ini] {
            fs::create_dir_all(dir).expect("debe crear carpeta temporal");
        }
        fs::write(exe_marker.join("portable"), "").expect("debe crear marcador portable");
        fs::write(exe_marker_txt.join("portable.txt"), "").expect("debe crear portable.txt");
        fs::write(exe_local_ini.join("config.ini"), "[general]\n")
            .expect("debe crear config.ini local");

        assert_eq!(
            resolve_config_location_in(Some(&exe_installed), &roaming),
            (ConfigMode::Installed, roaming.join("config.ini"))
        );
        assert_eq!(
            resolve_config_location_in(Some(&exe_marker), &roaming),
            (ConfigMode::Portable, exe_marker.join("config.ini"))
        );
        assert_eq!(
            resolve_config_location_in(Some(&exe_marker_txt), &roaming),
            (ConfigMode::Portable, exe_marker_txt.join("config.ini"))
        );
        assert_eq!(
            resolve_config_location_in(Some(&exe_local_ini), &roaming),
            (ConfigMode::Portable, exe_local_ini.join("config.ini"))
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn patch_autostart_updates_or_inserts_in_general_section() {
        // 1. Clave existente en [general]
        let existing =
            "[general]\nlanguage = es\nautostart = false\n[updates]\ncheck_updates = false\n";
        let updated = patch_autostart_in_ini(existing, true);
        let (cfg, warnings) = Config::parse_ini(&updated);
        assert!(warnings.is_empty());
        assert!(cfg.autostart);

        // 2. Clave ausente con [general] y [updates]: debe ir bajo [general], no al final
        let missing = "[general]\nlanguage = en\n\n[updates]\ncheck_updates = false\n";
        let inserted = patch_autostart_in_ini(missing, true);
        let (cfg, warnings) = Config::parse_ini(&inserted);
        assert!(warnings.is_empty(), "warnings inesperados: {warnings:?}");
        assert!(cfg.autostart);

        // 3. Sin sección [general]: debe anteponer [general]
        let no_general = "[updates]\ncheck_updates = false\n";
        let prepended = patch_autostart_in_ini(no_general, true);
        let (cfg, warnings) = Config::parse_ini(&prepended);
        assert!(warnings.is_empty(), "warnings inesperados: {warnings:?}");
        assert!(cfg.autostart);
    }
}
