/// Lista normalizada de ejecutables (p. ej. `excluded_apps` o `fallback_apps`) con búsqueda
/// insensible a mayúsculas y sin asignaciones en el camino crítico.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AppFilter {
    /// Nombres base normalizados en minúsculas (p. ej. `acad.exe`, `blender.exe`).
    entries: Vec<String>,
}

impl AppFilter {
    /// Constructor `const` vacío para inicialización en `static`.
    pub const fn new_const() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// Construye el filtro desde una lista separada por comas, punto y coma o saltos de línea.
    pub fn from_list_str(raw: &str) -> Self {
        let mut entries = Vec::new();
        for token in raw.split([',', ';', '\r', '\n']) {
            if let Some(norm) = normalize_exe_name(token) {
                if !entries.contains(&norm) {
                    entries.push(norm);
                }
            }
        }
        Self { entries }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[cfg(test)]
    pub fn entries(&self) -> &[String] {
        &self.entries
    }

    /// Serializa la lista en formato humano separado por `, `.
    pub fn to_list_string(&self) -> String {
        self.entries.join(", ")
    }

    /// Comprueba coincidencia contra una ruta completa o nombre de archivo UTF-8 sin asignar.
    #[cfg(test)]
    pub fn matches_str(&self, path_or_name: &str) -> bool {
        if self.entries.is_empty() {
            return false;
        }
        let base = basename_str(path_or_name);
        if base.is_empty() {
            return false;
        }
        self.entries
            .iter()
            .any(|entry| entry.eq_ignore_ascii_case(base))
    }

    /// Comprueba coincidencia directamente sobre un buffer UTF-16 de ruta completa de Windows
    /// (p. ej. salida en stack de `QueryFullProcessImageNameW`), sin ninguna asignación en heap.
    pub fn matches_path_utf16(&self, full_path_utf16: &[u16]) -> bool {
        if self.entries.is_empty() || full_path_utf16.is_empty() {
            return false;
        }
        let base = basename_utf16(full_path_utf16);
        if base.is_empty() {
            return false;
        }
        self.entries
            .iter()
            .any(|entry| eq_utf16_ascii_ci(base, entry))
    }
}

fn normalize_exe_name(raw: &str) -> Option<String> {
    let cleaned = raw.chars().filter(|c| !c.is_control()).collect::<String>();
    let trimmed = cleaned.trim().trim_matches('"').trim_matches('\'').trim();
    if trimmed.is_empty() {
        return None;
    }
    let base = basename_str(trimmed);
    if base.is_empty() {
        return None;
    }
    Some(base.to_ascii_lowercase())
}

fn basename_str(path: &str) -> &str {
    let trimmed = path.trim();
    match trimmed.rfind(['\\', '/']) {
        Some(idx) => &trimmed[idx + 1..],
        None => trimmed,
    }
}

fn basename_utf16(path: &[u16]) -> &[u16] {
    let mut start = 0;
    for (i, &unit) in path.iter().enumerate() {
        if unit == b'\\' as u16 || unit == b'/' as u16 {
            start = i + 1;
        }
    }
    &path[start..]
}

fn eq_utf16_ascii_ci(utf16: &[u16], ascii_lower: &str) -> bool {
    let mut chars = ascii_lower.chars();
    let mut idx = 0usize;
    loop {
        match chars.next() {
            None => return idx == utf16.len(),
            Some(ch) => {
                let Some(&unit) = utf16.get(idx) else {
                    return false;
                };
                idx += 1;
                if ch.is_ascii() {
                    if unit > 0x7F {
                        return false;
                    }
                    let u_byte = (unit as u8).to_ascii_lowercase();
                    if u_byte != (ch as u8) {
                        return false;
                    }
                } else {
                    // Fallback exacto para caracteres Unicode en nombres de archivo no ASCII.
                    let mut buf = [0u16; 2];
                    let encoded = ch.encode_utf16(&mut buf);
                    if unit != encoded[0] {
                        return false;
                    }
                    if encoded.len() == 2 {
                        let Some(&unit2) = utf16.get(idx) else {
                            return false;
                        };
                        idx += 1;
                        if unit2 != encoded[1] {
                            return false;
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_normalizes_and_deduplicates_list() {
        let filter = AppFilter::from_list_str(
            r#" ACAD.EXE , "C:\Program Files\Blender\blender.exe"; acad.exe,  , etabs.exe "#,
        );
        assert_eq!(filter.entries(), &["acad.exe", "blender.exe", "etabs.exe"]);
        assert_eq!(filter.to_list_string(), "acad.exe, blender.exe, etabs.exe");
    }

    #[test]
    fn parses_multiline_lists_and_strips_control_chars() {
        let filter = AppFilter::from_list_str(
            "acad.exe\r\nblender.exe,\n\"C:\\Apps\\sketchup.exe\";\tetabs.exe\r\nACAD.EXE\n",
        );
        assert_eq!(
            filter.entries(),
            &["acad.exe", "blender.exe", "sketchup.exe", "etabs.exe"]
        );
        assert_eq!(
            filter.to_list_string(),
            "acad.exe, blender.exe, sketchup.exe, etabs.exe"
        );
    }

    #[test]
    fn matches_str_and_utf16_without_case_sensitivity() {
        let filter = AppFilter::from_list_str("acad.exe, blender.exe");
        assert!(filter.matches_str(r"C:\Program Files\Autodesk\AutoCAD\ACAD.exe"));
        assert!(filter.matches_str("Blender.EXE"));
        assert!(!filter.matches_str("brave.exe"));

        let utf16: Vec<u16> = r"C:\Program Files\Blender Foundation\BLENDER.EXE"
            .encode_utf16()
            .collect();
        assert!(filter.matches_path_utf16(&utf16));

        let other: Vec<u16> = r"C:\Windows\explorer.exe".encode_utf16().collect();
        assert!(!filter.matches_path_utf16(&other));
    }
}
