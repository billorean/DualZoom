use crate::core::config::LanguageSetting;

/// Idioma activo de la interfaz (embebido en v1; base lista para `locales/*.ini` en v1.x).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Es,
    En,
}

impl Lang {
    /// Resuelve el idioma efectivo a partir de `config.ini` y el idioma del sistema operativo.
    pub const fn resolve(setting: LanguageSetting, system_lang: Self) -> Self {
        match setting {
            LanguageSetting::Auto => system_lang,
            LanguageSetting::Es => Self::Es,
            LanguageSetting::En => Self::En,
        }
    }

    pub const fn code(self) -> &'static str {
        match self {
            Self::Es => "es",
            Self::En => "en",
        }
    }
}

/// Claves estables de traducción (mapeo 1:1 con futuras traducciones en `locales/*.ini`).
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextKey {
    TrayTooltipActive,
    TrayTooltipPaused,
    OsdActive,
    OsdPaused,
    MenuStatusActive,
    MenuStatusPaused,
    MenuSettings,
    MenuPause,
    MenuResume,
    MenuReloadConfig,
    MenuOpenConfig,
    MenuAutostart,
    MenuExit,
    SettingsTitle,
    SettingsTrigger,
    SettingsTriggerAlt,
    SettingsTriggerXButton1,
    SettingsTriggerXButton2,
    SettingsTriggerRmb,
    SettingsTriggerCtrlShift,
    SettingsBackend,
    SettingsBackendAuto,
    SettingsBackendTouchpad,
    SettingsBackendTouch,
    SettingsSensitivity,
    SettingsSmoothing,
    SettingsTimeout,
    SettingsInvertZoom,
    SettingsPauseHotkey,
    SettingsShowOsd,
    SettingsExcludedApps,
    SettingsLanguage,
    SettingsLanguageAuto,
    SettingsAutostart,
    SettingsReset,
    SettingsSave,
    SettingsCancel,
    SettingsValidationTitle,
    SettingsInvalidNumber,
    SettingsRangeSensitivity,
    SettingsRangeSmoothing,
    SettingsRangeTimeout,
    SettingsInvalidHotkey,
    SettingsHotkeyConflictTitle,
    SettingsHotkeyConflictMsg,
    SettingsSaveError,
    TrayErrorTitle,
    TrayOpenConfigError,
    TrayReloadConfigError,
}

/// Catálogo de cadenas de interfaz (cero asignaciones para idiomas embebidos).
#[derive(Debug, Clone, Copy)]
pub struct Strings {
    pub tray_tooltip_active: &'static str,
    pub tray_tooltip_paused: &'static str,
    pub osd_active: &'static str,
    pub osd_paused: &'static str,
    pub menu_status_active: &'static str,
    pub menu_status_paused: &'static str,
    pub menu_settings: &'static str,
    pub menu_pause: &'static str,
    pub menu_resume: &'static str,
    pub menu_reload_config: &'static str,
    pub menu_open_config: &'static str,
    pub menu_autostart: &'static str,
    pub menu_exit: &'static str,

    pub settings_title: &'static str,
    pub settings_trigger: &'static str,
    pub settings_trigger_alt: &'static str,
    pub settings_trigger_xbutton1: &'static str,
    pub settings_trigger_xbutton2: &'static str,
    pub settings_trigger_rmb: &'static str,
    pub settings_trigger_ctrl_shift: &'static str,
    pub settings_backend: &'static str,
    pub settings_backend_auto: &'static str,
    pub settings_backend_touchpad: &'static str,
    pub settings_backend_touch: &'static str,
    pub settings_sensitivity: &'static str,
    pub settings_smoothing: &'static str,
    pub settings_timeout: &'static str,
    pub settings_invert_zoom: &'static str,
    pub settings_pause_hotkey: &'static str,
    pub settings_show_osd: &'static str,
    pub settings_excluded_apps: &'static str,
    pub settings_language: &'static str,
    pub settings_language_auto: &'static str,
    pub settings_autostart: &'static str,
    pub settings_reset: &'static str,
    pub settings_save: &'static str,
    pub settings_cancel: &'static str,
    pub settings_validation_title: &'static str,
    pub settings_invalid_number: &'static str,
    pub settings_range_sensitivity: &'static str,
    pub settings_range_smoothing: &'static str,
    pub settings_range_timeout: &'static str,
    pub settings_invalid_hotkey: &'static str,
    pub settings_hotkey_conflict_title: &'static str,
    pub settings_hotkey_conflict_msg: &'static str,
    pub settings_save_error: &'static str,
    pub tray_error_title: &'static str,
    pub tray_open_config_error: &'static str,
    pub tray_reload_config_error: &'static str,
}

impl Strings {
    pub const fn for_lang(lang: Lang) -> &'static Self {
        match lang {
            Lang::Es => &ES,
            Lang::En => &EN,
        }
    }

    #[cfg(test)]
    pub const fn get(&self, key: TextKey) -> &'static str {
        match key {
            TextKey::TrayTooltipActive => self.tray_tooltip_active,
            TextKey::TrayTooltipPaused => self.tray_tooltip_paused,
            TextKey::OsdActive => self.osd_active,
            TextKey::OsdPaused => self.osd_paused,
            TextKey::MenuStatusActive => self.menu_status_active,
            TextKey::MenuStatusPaused => self.menu_status_paused,
            TextKey::MenuSettings => self.menu_settings,
            TextKey::MenuPause => self.menu_pause,
            TextKey::MenuResume => self.menu_resume,
            TextKey::MenuReloadConfig => self.menu_reload_config,
            TextKey::MenuOpenConfig => self.menu_open_config,
            TextKey::MenuAutostart => self.menu_autostart,
            TextKey::MenuExit => self.menu_exit,
            TextKey::SettingsTitle => self.settings_title,
            TextKey::SettingsTrigger => self.settings_trigger,
            TextKey::SettingsTriggerAlt => self.settings_trigger_alt,
            TextKey::SettingsTriggerXButton1 => self.settings_trigger_xbutton1,
            TextKey::SettingsTriggerXButton2 => self.settings_trigger_xbutton2,
            TextKey::SettingsTriggerRmb => self.settings_trigger_rmb,
            TextKey::SettingsTriggerCtrlShift => self.settings_trigger_ctrl_shift,
            TextKey::SettingsBackend => self.settings_backend,
            TextKey::SettingsBackendAuto => self.settings_backend_auto,
            TextKey::SettingsBackendTouchpad => self.settings_backend_touchpad,
            TextKey::SettingsBackendTouch => self.settings_backend_touch,
            TextKey::SettingsSensitivity => self.settings_sensitivity,
            TextKey::SettingsSmoothing => self.settings_smoothing,
            TextKey::SettingsTimeout => self.settings_timeout,
            TextKey::SettingsInvertZoom => self.settings_invert_zoom,
            TextKey::SettingsPauseHotkey => self.settings_pause_hotkey,
            TextKey::SettingsShowOsd => self.settings_show_osd,
            TextKey::SettingsExcludedApps => self.settings_excluded_apps,
            TextKey::SettingsLanguage => self.settings_language,
            TextKey::SettingsLanguageAuto => self.settings_language_auto,
            TextKey::SettingsAutostart => self.settings_autostart,
            TextKey::SettingsReset => self.settings_reset,
            TextKey::SettingsSave => self.settings_save,
            TextKey::SettingsCancel => self.settings_cancel,
            TextKey::SettingsValidationTitle => self.settings_validation_title,
            TextKey::SettingsInvalidNumber => self.settings_invalid_number,
            TextKey::SettingsRangeSensitivity => self.settings_range_sensitivity,
            TextKey::SettingsRangeSmoothing => self.settings_range_smoothing,
            TextKey::SettingsRangeTimeout => self.settings_range_timeout,
            TextKey::SettingsInvalidHotkey => self.settings_invalid_hotkey,
            TextKey::SettingsHotkeyConflictTitle => self.settings_hotkey_conflict_title,
            TextKey::SettingsHotkeyConflictMsg => self.settings_hotkey_conflict_msg,
            TextKey::SettingsSaveError => self.settings_save_error,
            TextKey::TrayErrorTitle => self.tray_error_title,
            TextKey::TrayOpenConfigError => self.tray_open_config_error,
            TextKey::TrayReloadConfigError => self.tray_reload_config_error,
        }
    }
}

const ES: Strings = Strings {
    tray_tooltip_active: "DualZoom — Activo",
    tray_tooltip_paused: "DualZoom — Pausado",
    osd_active: "DualZoom Activo",
    osd_paused: "DualZoom Pausado",
    menu_status_active: "Estado: Activo",
    menu_status_paused: "Estado: Pausado",
    menu_settings: "Configuración...",
    menu_pause: "Pausar",
    menu_resume: "Reanudar",
    menu_reload_config: "Recargar configuración",
    menu_open_config: "Abrir config.ini",
    menu_autostart: "Iniciar con Windows",
    menu_exit: "Salir",

    settings_title: "DualZoom — Configuración",
    settings_trigger: "Disparador:",
    settings_trigger_alt: "Alt izquierdo (alt)",
    settings_trigger_xbutton1: "Botón lateral 1 (xbutton1)",
    settings_trigger_xbutton2: "Botón lateral 2 (xbutton2)",
    settings_trigger_rmb: "Clic derecho (rmb)",
    settings_trigger_ctrl_shift: "Ctrl + Shift (ctrl_shift)",
    settings_backend: "Motor de inyección:",
    settings_backend_auto: "Automático (auto)",
    settings_backend_touchpad: "Touchpad de precisión (touchpad)",
    settings_backend_touch: "Táctil (touch)",
    settings_sensitivity: "Sensibilidad (0.1 – 5.0):",
    settings_smoothing: "Suavizado en ms (0 – 500):",
    settings_timeout: "Liberación en ms (50 – 2000):",
    settings_invert_zoom: "Invertir dirección del zoom",
    settings_pause_hotkey: "Atajo de pausa:",
    settings_show_osd: "Mostrar OSD al pausar/reanudar",
    settings_excluded_apps: "Apps excluidas (.exe, comas):",
    settings_language: "Idioma:",
    settings_language_auto: "Automático (auto)",
    settings_autostart: "Iniciar con Windows",
    settings_reset: "&Restablecer",
    settings_save: "&Guardar",
    settings_cancel: "&Cancelar",
    settings_validation_title: "DualZoom — Valor inválido",
    settings_invalid_number: "Revisa los valores numéricos (sensibilidad, suavizado y liberación).",
    settings_range_sensitivity: "La sensibilidad debe estar entre 0.1 y 5.0.",
    settings_range_smoothing: "El suavizado debe estar entre 0 y 500 ms.",
    settings_range_timeout: "El tiempo de liberación debe estar entre 50 y 2000 ms.",
    settings_invalid_hotkey: "El atajo de pausa no es válido (ej. Ctrl+Alt+Z, F12 o vacío).",
    settings_hotkey_conflict_title: "DualZoom — Conflicto de atajo",
    settings_hotkey_conflict_msg: "La configuración se guardó, pero el atajo de pausa ya está en uso por otra aplicación. Elige otra combinación o déjalo vacío.",
    settings_save_error: "No se pudo guardar config.ini. Verifica los permisos de escritura en la carpeta de configuración:",
    tray_error_title: "DualZoom — Error",
    tray_open_config_error: "No se pudo abrir config.ini con el editor predeterminado.",
    tray_reload_config_error: "No se pudo recargar config.ini. Verifica que sea válido y accesible.",
};

const EN: Strings = Strings {
    tray_tooltip_active: "DualZoom — Active",
    tray_tooltip_paused: "DualZoom — Paused",
    osd_active: "DualZoom Active",
    osd_paused: "DualZoom Paused",
    menu_status_active: "Status: Active",
    menu_status_paused: "Status: Paused",
    menu_settings: "Settings...",
    menu_pause: "Pause",
    menu_resume: "Resume",
    menu_reload_config: "Reload configuration",
    menu_open_config: "Open config.ini",
    menu_autostart: "Start with Windows",
    menu_exit: "Exit",

    settings_title: "DualZoom — Settings",
    settings_trigger: "Trigger:",
    settings_trigger_alt: "Left Alt (alt)",
    settings_trigger_xbutton1: "Side button 1 (xbutton1)",
    settings_trigger_xbutton2: "Side button 2 (xbutton2)",
    settings_trigger_rmb: "Right click (rmb)",
    settings_trigger_ctrl_shift: "Ctrl + Shift (ctrl_shift)",
    settings_backend: "Injection backend:",
    settings_backend_auto: "Automatic (auto)",
    settings_backend_touchpad: "Precision Touchpad (touchpad)",
    settings_backend_touch: "Touch (touch)",
    settings_sensitivity: "Sensitivity (0.1 – 5.0):",
    settings_smoothing: "Smoothing in ms (0 – 500):",
    settings_timeout: "Gesture timeout in ms (50 – 2000):",
    settings_invert_zoom: "Invert zoom direction",
    settings_pause_hotkey: "Pause hotkey:",
    settings_show_osd: "Show OSD on pause/resume",
    settings_excluded_apps: "Excluded apps (.exe, comma-separated):",
    settings_language: "Language:",
    settings_language_auto: "Automatic (auto)",
    settings_autostart: "Start with Windows",
    settings_reset: "&Reset defaults",
    settings_save: "&Save",
    settings_cancel: "&Cancel",
    settings_validation_title: "DualZoom — Invalid value",
    settings_invalid_number: "Check the numeric fields (sensitivity, smoothing, and timeout).",
    settings_range_sensitivity: "Sensitivity must be between 0.1 and 5.0.",
    settings_range_smoothing: "Smoothing must be between 0 and 500 ms.",
    settings_range_timeout: "Gesture timeout must be between 50 and 2000 ms.",
    settings_invalid_hotkey: "The pause hotkey is invalid (e.g. Ctrl+Alt+Z, F12, or empty).",
    settings_hotkey_conflict_title: "DualZoom — Hotkey conflict",
    settings_hotkey_conflict_msg: "Settings were saved, but the pause hotkey is already in use by another application. Choose a different combination or leave it empty.",
    settings_save_error: "Could not save config.ini. Check write permissions in the configuration folder:",
    tray_error_title: "DualZoom — Error",
    tray_open_config_error: "Could not open config.ini with the default editor.",
    tray_reload_config_error: "Could not reload config.ini. Check that the file is valid and accessible.",
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_language_from_setting_and_system() {
        assert_eq!(Lang::resolve(LanguageSetting::Auto, Lang::Es), Lang::Es);
        assert_eq!(Lang::resolve(LanguageSetting::Auto, Lang::En), Lang::En);
        assert_eq!(Lang::resolve(LanguageSetting::Es, Lang::En), Lang::Es);
        assert_eq!(Lang::resolve(LanguageSetting::En, Lang::Es), Lang::En);
    }

    #[test]
    fn es_and_en_catalogs_have_non_empty_entries_for_all_keys() {
        let all_keys = [
            TextKey::TrayTooltipActive,
            TextKey::TrayTooltipPaused,
            TextKey::OsdActive,
            TextKey::OsdPaused,
            TextKey::MenuStatusActive,
            TextKey::MenuStatusPaused,
            TextKey::MenuSettings,
            TextKey::MenuPause,
            TextKey::MenuResume,
            TextKey::MenuReloadConfig,
            TextKey::MenuOpenConfig,
            TextKey::MenuAutostart,
            TextKey::MenuExit,
            TextKey::SettingsTitle,
            TextKey::SettingsTrigger,
            TextKey::SettingsTriggerAlt,
            TextKey::SettingsTriggerXButton1,
            TextKey::SettingsTriggerXButton2,
            TextKey::SettingsTriggerRmb,
            TextKey::SettingsTriggerCtrlShift,
            TextKey::SettingsBackend,
            TextKey::SettingsBackendAuto,
            TextKey::SettingsBackendTouchpad,
            TextKey::SettingsBackendTouch,
            TextKey::SettingsSensitivity,
            TextKey::SettingsSmoothing,
            TextKey::SettingsTimeout,
            TextKey::SettingsInvertZoom,
            TextKey::SettingsPauseHotkey,
            TextKey::SettingsShowOsd,
            TextKey::SettingsExcludedApps,
            TextKey::SettingsLanguage,
            TextKey::SettingsLanguageAuto,
            TextKey::SettingsAutostart,
            TextKey::SettingsReset,
            TextKey::SettingsSave,
            TextKey::SettingsCancel,
            TextKey::SettingsValidationTitle,
            TextKey::SettingsInvalidNumber,
            TextKey::SettingsRangeSensitivity,
            TextKey::SettingsRangeSmoothing,
            TextKey::SettingsRangeTimeout,
            TextKey::SettingsInvalidHotkey,
            TextKey::SettingsHotkeyConflictTitle,
            TextKey::SettingsHotkeyConflictMsg,
            TextKey::SettingsSaveError,
            TextKey::TrayErrorTitle,
            TextKey::TrayOpenConfigError,
            TextKey::TrayReloadConfigError,
        ];
        for lang in [Lang::Es, Lang::En] {
            let s = Strings::for_lang(lang);
            for key in all_keys {
                assert!(
                    !s.get(key).is_empty(),
                    "clave vacía {key:?} para {:?}",
                    lang
                );
            }
        }
    }
}
