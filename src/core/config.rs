use std::fmt;

use crate::core::filter::AppFilter;
use crate::core::i18n::Lang;
use crate::core::physics::PhysicsParams;

/// Disparador configurable para iniciar el gesto de zoom con la rueda del ratón.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TriggerKind {
    /// Alt izquierdo (`VK_LMENU`, defecto).
    #[default]
    Alt,
    /// Botón lateral 1 (Atrás).
    XButton1,
    /// Botón lateral 2 (Adelante).
    XButton2,
    /// Botón derecho del ratón (`RMB`).
    Rmb,
    /// `Ctrl + Shift` simultáneos.
    CtrlShift,
}

impl TriggerKind {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "alt" | "lalt" | "left_alt" => Some(Self::Alt),
            "xbutton1" | "xb1" => Some(Self::XButton1),
            "xbutton2" | "xb2" => Some(Self::XButton2),
            "rmb" | "right" => Some(Self::Rmb),
            "ctrl_shift" | "ctrl+shift" => Some(Self::CtrlShift),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Alt => "alt",
            Self::XButton1 => "xbutton1",
            Self::XButton2 => "xbutton2",
            Self::Rmb => "rmb",
            Self::CtrlShift => "ctrl_shift",
        }
    }
}

impl fmt::Display for TriggerKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Preferencia de motor de inyección en Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BackendSetting {
    /// Selecciona `PT_TOUCHPAD` en Windows 11 24H2+ y usa `PT_TOUCH` como fallback automático.
    #[default]
    Auto,
    /// Fuerza `PT_TOUCHPAD` (`CreateSyntheticPointerDevice2`), con fallback a `PT_TOUCH` si no existe.
    Touchpad,
    /// Fuerza `PT_TOUCH` (`CreateSyntheticPointerDevice`).
    Touch,
}

impl BackendSetting {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "touchpad" | "pt_touchpad" => Some(Self::Touchpad),
            "touch" | "pt_touch" => Some(Self::Touch),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Touchpad => "touchpad",
            Self::Touch => "touch",
        }
    }
}

impl fmt::Display for BackendSetting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Preferencia de idioma de la interfaz.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LanguageSetting {
    #[default]
    Auto,
    Es,
    En,
}

impl LanguageSetting {
    pub fn parse(raw: &str) -> Option<Self> {
        let norm = raw.trim().to_ascii_lowercase();
        if norm == "auto" {
            Some(Self::Auto)
        } else if norm == "es" || norm.starts_with("es-") {
            Some(Self::Es)
        } else if norm == "en" || norm.starts_with("en-") {
            Some(Self::En)
        } else {
            None
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Es => "es",
            Self::En => "en",
        }
    }
}

impl fmt::Display for LanguageSetting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Atajo global parseado de forma independiente del SO (p. ej. `Ctrl+Alt+Z`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedHotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    /// Código virtual estándar Win32 (A-Z `0x41..=0x5A`, 0-9 `0x30..=0x39`, F1-F24 `0x70..=0x87`, etc.).
    pub vk_code: u32,
}

impl ParsedHotkey {
    /// Parsea una combinación tipo `"Ctrl+Alt+Z"`. Devuelve `Ok(None)` si está vacía (deshabilitado).
    pub fn parse(raw: &str) -> Result<Option<Self>, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }

        let mut ctrl = false;
        let mut alt = false;
        let mut shift = false;
        let mut win = false;
        let mut vk_code: Option<u32> = None;

        for part in trimmed.split('+') {
            let tok = part.trim().to_ascii_lowercase();
            if tok.is_empty() {
                return Err(format!("empty token in pause_hotkey='{trimmed}'"));
            }
            match tok.as_str() {
                "ctrl" | "control" => ctrl = true,
                "alt" | "menu" => alt = true,
                "shift" => shift = true,
                "win" | "super" | "meta" => win = true,
                key => {
                    if vk_code.is_some() {
                        return Err(format!(
                            "more than one main key in pause_hotkey='{trimmed}'"
                        ));
                    }
                    vk_code = Some(parse_vk_token(key).ok_or_else(|| {
                        format!("unsupported key '{key}' in pause_hotkey='{trimmed}'")
                    })?);
                }
            }
        }

        let Some(vk) = vk_code else {
            return Err(format!("missing main key in pause_hotkey='{trimmed}'"));
        };

        // Require at least one modifier except for dedicated function keys (F1-F24, Pause, ScrollLock).
        let is_standalone_ok = (0x70..=0x87).contains(&vk) || vk == 0x13 || vk == 0x91;
        if !(ctrl || alt || shift || win || is_standalone_ok) {
            return Err(format!(
                "pause_hotkey='{trimmed}' requires at least one modifier (Ctrl/Alt/Shift/Win)"
            ));
        }

        Ok(Some(Self {
            ctrl,
            alt,
            shift,
            win,
            vk_code: vk,
        }))
    }
}

fn parse_vk_token(tok: &str) -> Option<u32> {
    let bytes = tok.as_bytes();
    if bytes.len() == 1 {
        let b = bytes[0];
        if b.is_ascii_lowercase() {
            return Some(b.to_ascii_uppercase() as u32); // 'A'..='Z' => 0x41..=0x5A
        }
        if b.is_ascii_digit() {
            return Some(b as u32); // '0'..='9' => 0x30..=0x39
        }
    }

    if let Some(num_str) = tok.strip_prefix('f') {
        if let Ok(n) = num_str.parse::<u32>() {
            if (1..=24).contains(&n) {
                return Some(0x6F + n); // F1=0x70 .. F24=0x87
            }
        }
    }

    match tok {
        "pause" => Some(0x13),
        "space" => Some(0x20),
        "pageup" | "pgup" => Some(0x21),
        "pagedown" | "pgdn" => Some(0x22),
        "end" => Some(0x23),
        "home" => Some(0x24),
        "insert" | "ins" => Some(0x2D),
        "delete" | "del" => Some(0x2E),
        "scrolllock" => Some(0x91),
        _ => None,
    }
}

/// Advertencia no fatal generada al leer `config.ini` (útil en `--diagnose`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigWarning {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ConfigWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

/// Configuración completa persistente de DualZoom (`%APPDATA%\DualZoom\config.ini`).
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub language: LanguageSetting,
    pub autostart: bool,
    pub pause_hotkey: String,
    pub show_osd: bool,
    pub trigger: TriggerKind,
    pub backend: BackendSetting,
    pub sensitivity: f32,
    pub smoothing_ms: u32,
    pub gesture_timeout_ms: u64,
    pub invert_zoom: bool,
    pub excluded_apps: AppFilter,
    pub fallback_apps: AppFilter,
    pub check_updates: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            language: LanguageSetting::Auto,
            autostart: false,
            pause_hotkey: "Ctrl+Alt+Z".to_string(),
            show_osd: true,
            trigger: TriggerKind::Alt,
            backend: BackendSetting::Auto,
            sensitivity: 1.0,
            smoothing_ms: 80,
            gesture_timeout_ms: 250,
            invert_zoom: false,
            excluded_apps: AppFilter::from_list_str("acad.exe, blender.exe, sketchup.exe"),
            fallback_apps: AppFilter::default(),
            check_updates: false,
        }
    }
}

impl Config {
    pub fn physics_params(&self) -> PhysicsParams {
        PhysicsParams {
            sensitivity: self.sensitivity,
            smoothing_ms: self.smoothing_ms,
            invert_zoom: self.invert_zoom,
        }
        .sanitized()
    }

    /// Analiza un archivo `.ini` tolerando BOM UTF-8, comentarios (`#` y `;`), espacios, claves
    /// desconocidas y valores fuera de rango (aplicando clamping y devolviendo advertencias).
    pub fn parse_ini(content: &str) -> (Self, Vec<ConfigWarning>) {
        let mut cfg = Self::default();
        let mut warnings = Vec::new();
        let mut section = String::new();

        let content = content.strip_prefix('\u{FEFF}').unwrap_or(content);

        for (idx, raw_line) in content.lines().enumerate() {
            let line_no = idx + 1;
            let trimmed = raw_line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
                continue;
            }

            if let Some(rest) = trimmed.strip_prefix('[') {
                if let Some(end) = rest.find(']') {
                    section = rest[..end].trim().to_ascii_lowercase();
                } else {
                    warnings.push(ConfigWarning {
                        line: line_no,
                        message: "section header missing closing ']'".to_string(),
                    });
                }
                continue;
            }

            let Some((raw_key, raw_val)) = trimmed.split_once('=') else {
                warnings.push(ConfigWarning {
                    line: line_no,
                    message: "line is not in key = value format (ignored)".to_string(),
                });
                continue;
            };

            let key = raw_key.trim().to_ascii_lowercase();
            let val = strip_inline_comment(raw_val).trim();

            match (section.as_str(), key.as_str()) {
                ("general" | "", "language") => match LanguageSetting::parse(val) {
                    Some(v) => cfg.language = v,
                    None => warnings.push(ConfigWarning {
                        line: line_no,
                        message: format!("invalid value for language='{val}' (using auto)"),
                    }),
                },
                ("general" | "", "autostart") => match parse_bool(val) {
                    Some(v) => cfg.autostart = v,
                    None => warnings.push(ConfigWarning {
                        line: line_no,
                        message: format!("invalid value for autostart='{val}'"),
                    }),
                },
                ("general" | "hotkeys" | "", "pause_hotkey") => {
                    cfg.pause_hotkey = val.to_string();
                }
                ("general" | "", "show_osd") => match parse_bool(val) {
                    Some(v) => cfg.show_osd = v,
                    None => warnings.push(ConfigWarning {
                        line: line_no,
                        message: format!("invalid value for show_osd='{val}'"),
                    }),
                },
                ("zoom" | "", "trigger") => match TriggerKind::parse(val) {
                    Some(v) => cfg.trigger = v,
                    None => warnings.push(ConfigWarning {
                        line: line_no,
                        message: format!("invalid value for trigger='{val}' (using alt)"),
                    }),
                },
                ("zoom" | "", "backend") => match BackendSetting::parse(val) {
                    Some(v) => cfg.backend = v,
                    None => warnings.push(ConfigWarning {
                        line: line_no,
                        message: format!("invalid value for backend='{val}' (using auto)"),
                    }),
                },
                ("zoom" | "", "sensitivity") => match val.parse::<f32>() {
                    Ok(v) if v.is_finite() => {
                        let clamped = v.clamp(0.1, 5.0);
                        if (clamped - v).abs() > f32::EPSILON {
                            warnings.push(ConfigWarning {
                                line: line_no,
                                message: format!(
                                    "sensitivity={v} out of range (0.1..5.0), clamped to {clamped}"
                                ),
                            });
                        }
                        cfg.sensitivity = clamped;
                    }
                    _ => warnings.push(ConfigWarning {
                        line: line_no,
                        message: format!("invalid value for sensitivity='{val}'"),
                    }),
                },
                ("zoom" | "", "smoothing_ms") => match val.parse::<u32>() {
                    Ok(v) => {
                        let clamped = v.min(500);
                        if clamped != v {
                            warnings.push(ConfigWarning {
                                line: line_no,
                                message: format!(
                                    "smoothing_ms={v} out of range (0..500), clamped to {clamped}"
                                ),
                            });
                        }
                        cfg.smoothing_ms = clamped;
                    }
                    Err(_) => warnings.push(ConfigWarning {
                        line: line_no,
                        message: format!("invalid value for smoothing_ms='{val}'"),
                    }),
                },
                ("zoom" | "", "gesture_timeout_ms") => match val.parse::<u64>() {
                    Ok(v) => {
                        let clamped = v.clamp(50, 2000);
                        if clamped != v {
                            warnings.push(ConfigWarning {
                                line: line_no,
                                message: format!(
                                    "gesture_timeout_ms={v} out of range (50..2000), clamped to {clamped}"
                                ),
                            });
                        }
                        cfg.gesture_timeout_ms = clamped;
                    }
                    Err(_) => warnings.push(ConfigWarning {
                        line: line_no,
                        message: format!("invalid value for gesture_timeout_ms='{val}'"),
                    }),
                },
                ("zoom" | "", "invert_zoom") => match parse_bool(val) {
                    Some(v) => cfg.invert_zoom = v,
                    None => warnings.push(ConfigWarning {
                        line: line_no,
                        message: format!("invalid value for invert_zoom='{val}'"),
                    }),
                },
                ("apps" | "", "excluded_apps") => {
                    cfg.excluded_apps = AppFilter::from_list_str(val);
                }
                ("apps" | "", "fallback_apps") => {
                    cfg.fallback_apps = AppFilter::from_list_str(val);
                }
                ("updates" | "general" | "", "check_updates") => match parse_bool(val) {
                    Some(v) => cfg.check_updates = v,
                    None => warnings.push(ConfigWarning {
                        line: line_no,
                        message: format!("invalid value for check_updates='{val}'"),
                    }),
                },
                _ => {
                    // Claves desconocidas o futuras se ignoran sin bloquear el arranque.
                    warnings.push(ConfigWarning {
                        line: line_no,
                        message: format!("unknown key '[{section}] {key}' (ignored)"),
                    });
                }
            }
        }

        (cfg, warnings)
    }

    /// Genera el contenido comentado de `config.ini` en el idioma indicado.
    pub fn to_ini_string_for_lang(&self, lang: Lang) -> String {
        match lang {
            Lang::Es => format!(
                "# DualZoom - Trackpad pinch-to-zoom for your mouse\n\
                 # Guarda este archivo y recarga la configuración desde el menú de bandeja.\n\
                 \n\
                 [general]\n\
                 # auto | es | en\n\
                 language = {language}\n\
                 autostart = {autostart}\n\
                 # Atajo global para pausar/reanudar (vacío para desactivar)\n\
                 pause_hotkey = {pause_hotkey}\n\
                 # Mostrar indicador en pantalla (OSD) al pausar o reanudar\n\
                 show_osd = {show_osd}\n\
                 \n\
                 [zoom]\n\
                 # alt (Alt izquierdo) | xbutton1 | xbutton2 | rmb | ctrl_shift\n\
                 trigger = {trigger}\n\
                 # auto (PT_TOUCHPAD en Win11 24H2+, respaldo a PT_TOUCH) | touchpad | touch\n\
                 backend = {backend}\n\
                 # Intensidad del pellizco por muesca (0.1 a 5.0)\n\
                 sensitivity = {sensitivity:.2}\n\
                 # Suavizado exponencial en milisegundos (0 a 500)\n\
                 smoothing_ms = {smoothing_ms}\n\
                 # Espera tras la última muesca antes de liberar contactos (50 a 2000 ms)\n\
                 gesture_timeout_ms = {gesture_timeout_ms}\n\
                 invert_zoom = {invert_zoom}\n\
                 \n\
                 [apps]\n\
                 # Ejecutables separados por comas donde DualZoom se desactiva automáticamente\n\
                 excluded_apps = {excluded_apps}\n\
                 # Reservado para v1.x+: apps que usarán micro-deltas Ctrl+WM_MOUSEWHEEL\n\
                 fallback_apps = {fallback_apps}\n\
                 \n\
                 [updates]\n\
                 # Planificado para v1.x+: verificación pasiva de nuevas versiones en GitHub\n\
                 check_updates = {check_updates}\n",
                language = self.language,
                autostart = self.autostart,
                pause_hotkey = self.pause_hotkey,
                show_osd = self.show_osd,
                trigger = self.trigger,
                backend = self.backend,
                sensitivity = self.sensitivity,
                smoothing_ms = self.smoothing_ms,
                gesture_timeout_ms = self.gesture_timeout_ms,
                invert_zoom = self.invert_zoom,
                excluded_apps = self.excluded_apps.to_list_string(),
                fallback_apps = self.fallback_apps.to_list_string(),
                check_updates = self.check_updates,
            ),
            Lang::En => format!(
                "# DualZoom - Trackpad pinch-to-zoom for your mouse\n\
                 # Save this file and reload configuration from the tray menu.\n\
                 \n\
                 [general]\n\
                 # auto | es | en\n\
                 language = {language}\n\
                 autostart = {autostart}\n\
                 # Global hotkey to pause/resume (leave empty to disable)\n\
                 pause_hotkey = {pause_hotkey}\n\
                 # Show on-screen indicator (OSD) when pausing or resuming\n\
                 show_osd = {show_osd}\n\
                 \n\
                 [zoom]\n\
                 # alt (Left Alt) | xbutton1 | xbutton2 | rmb | ctrl_shift\n\
                 trigger = {trigger}\n\
                 # auto (PT_TOUCHPAD on Win11 24H2+, fallback to PT_TOUCH) | touchpad | touch\n\
                 backend = {backend}\n\
                 # Pinch strength per wheel notch (0.1 to 5.0)\n\
                 sensitivity = {sensitivity:.2}\n\
                 # Exponential smoothing in milliseconds (0 to 500)\n\
                 smoothing_ms = {smoothing_ms}\n\
                 # Delay after the last wheel notch before releasing contacts (50 to 2000 ms)\n\
                 gesture_timeout_ms = {gesture_timeout_ms}\n\
                 invert_zoom = {invert_zoom}\n\
                 \n\
                 [apps]\n\
                 # Comma-separated executables where DualZoom disables capture automatically\n\
                 excluded_apps = {excluded_apps}\n\
                 # Reserved for v1.x+: apps that will use Ctrl+WM_MOUSEWHEEL micro-deltas\n\
                 fallback_apps = {fallback_apps}\n\
                 \n\
                 [updates]\n\
                 # Planned for v1.x+: passive GitHub Releases update check\n\
                 check_updates = {check_updates}\n",
                language = self.language,
                autostart = self.autostart,
                pause_hotkey = self.pause_hotkey,
                show_osd = self.show_osd,
                trigger = self.trigger,
                backend = self.backend,
                sensitivity = self.sensitivity,
                smoothing_ms = self.smoothing_ms,
                gesture_timeout_ms = self.gesture_timeout_ms,
                invert_zoom = self.invert_zoom,
                excluded_apps = self.excluded_apps.to_list_string(),
                fallback_apps = self.fallback_apps.to_list_string(),
                check_updates = self.check_updates,
            ),
        }
    }

    /// Genera el contenido comentado de `config.ini` en inglés por defecto.
    #[cfg(test)]
    pub fn to_ini_string(&self) -> String {
        self.to_ini_string_for_lang(Lang::En)
    }
}

fn parse_bool(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn strip_inline_comment(val: &str) -> &str {
    // Respeta '#' solo si está precedido por espacio o al inicio (para no romper valores raros).
    let bytes = val.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'#' && (i == 0 || bytes[i - 1].is_ascii_whitespace()) {
            return &val[..i];
        }
    }
    val
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_roundtrips_without_warnings() {
        let default_cfg = Config::default();
        for lang in [Lang::En, Lang::Es] {
            let ini = default_cfg.to_ini_string_for_lang(lang);
            let (parsed, warnings) = Config::parse_ini(&ini);
            assert!(
                warnings.is_empty(),
                "warnings inesperados para {lang:?}: {warnings:?}"
            );
            assert_eq!(parsed, default_cfg);
        }
        let ini_default = default_cfg.to_ini_string();
        let (parsed, warnings) = Config::parse_ini(&ini_default);
        assert!(warnings.is_empty());
        assert_eq!(parsed, default_cfg);
    }

    #[test]
    fn handles_utf8_bom_comments_clamping_and_unknown_keys() {
        let sample = "\u{FEFF}\
            ; comentario inicial\n\
            [general]\n\
            language = ES\n\
            autostart = true # activar al inicio\n\
            pause_hotkey = Ctrl+Shift+P\n\
            show_osd = false\n\
            \n\
            [zoom]\n\
            trigger = xbutton1\n\
            backend = touchpad\n\
            sensitivity = 99.0\n\
            smoothing_ms = 9999\n\
            gesture_timeout_ms = 10\n\
            invert_zoom = yes\n\
            future_option = 42\n\
            \n\
            [apps]\n\
            excluded_apps = ACAD.exe, Blender.exe\n\
            fallback_apps = SumatraPDF.exe\n\
            línea rota sin igual\n";

        let (cfg, warnings) = Config::parse_ini(sample);
        assert_eq!(cfg.language, LanguageSetting::Es);
        assert!(cfg.autostart);
        assert_eq!(cfg.pause_hotkey, "Ctrl+Shift+P");
        assert!(!cfg.show_osd);
        assert_eq!(cfg.trigger, TriggerKind::XButton1);
        assert_eq!(cfg.backend, BackendSetting::Touchpad);
        assert_eq!(cfg.sensitivity, 5.0);
        assert_eq!(cfg.smoothing_ms, 500);
        assert_eq!(cfg.gesture_timeout_ms, 50);
        assert!(cfg.invert_zoom);
        assert!(cfg.excluded_apps.matches_str("acad.exe"));
        assert!(cfg.excluded_apps.matches_str("blender.exe"));
        assert!(cfg.fallback_apps.matches_str("sumatrapdf.exe"));
        assert_eq!(warnings.len(), 5);
        assert!(warnings[0].to_string().starts_with("line "));
        assert!(warnings.iter().all(|w| w.message.contains("out of range")
            || w.message.contains("unknown key")
            || w.message.contains("not in key = value")));
    }

    #[test]
    fn parses_regional_language_prefixes() {
        assert_eq!(LanguageSetting::parse("es-mx"), Some(LanguageSetting::Es));
        assert_eq!(LanguageSetting::parse("ES-AR"), Some(LanguageSetting::Es));
        assert_eq!(LanguageSetting::parse("en-ca"), Some(LanguageSetting::En));
        assert_eq!(LanguageSetting::parse("en-AU"), Some(LanguageSetting::En));
        assert_eq!(LanguageSetting::parse("fr-FR"), None);
    }

    #[test]
    fn v1_0_ini_without_show_osd_defaults_to_enabled() {
        let legacy = "[general]\nlanguage = es\nautostart = false\npause_hotkey = Ctrl+Alt+Z\n";
        let (cfg, warnings) = Config::parse_ini(legacy);
        assert!(warnings.is_empty());
        assert!(cfg.show_osd);
    }

    #[test]
    fn empty_file_returns_defaults() {
        let (cfg, warnings) = Config::parse_ini("");
        assert!(warnings.is_empty());
        assert_eq!(cfg, Config::default());
    }

    #[test]
    fn parses_pause_hotkeys_and_rejects_invalid_ones() {
        assert_eq!(ParsedHotkey::parse("").unwrap(), None);
        assert_eq!(
            ParsedHotkey::parse("Ctrl + Alt + z").unwrap(),
            Some(ParsedHotkey {
                ctrl: true,
                alt: true,
                shift: false,
                win: false,
                vk_code: b'Z' as u32,
            })
        );
        assert_eq!(
            ParsedHotkey::parse("F12").unwrap(),
            Some(ParsedHotkey {
                ctrl: false,
                alt: false,
                shift: false,
                win: false,
                vk_code: 0x7B,
            })
        );
        // Tecla sola sin modificador no debe permitirse para evitar secuestrar escritura normal.
        assert!(ParsedHotkey::parse("Z").is_err());
        assert!(ParsedHotkey::parse("Ctrl+Alt").is_err());
        let err = ParsedHotkey::parse("Z").unwrap_err();
        assert!(err.contains("requires at least one modifier"));
    }
}
