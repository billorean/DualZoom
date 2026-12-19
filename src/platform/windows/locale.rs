use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;

use crate::core::i18n::Lang;

/// Identificador primario de idioma español en Win32 (`LANG_SPANISH = 0x0A`).
const PRIMARY_LANG_SPANISH: u16 = 0x0A;

/// Detecta el idioma de interfaz configurado por el usuario en Windows.
pub fn detect_system_lang() -> Lang {
    // SAFETY: `GetUserDefaultUILanguage` no toma argumentos ni tiene precondiciones de memoria.
    let lang_id = unsafe { GetUserDefaultUILanguage() };
    let primary = lang_id & 0x03FF;
    if primary == PRIMARY_LANG_SPANISH {
        Lang::Es
    } else {
        Lang::En
    }
}
