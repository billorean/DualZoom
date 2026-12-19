use std::ffi::c_void;
use std::ptr;

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, GetLastError, HANDLE};
use windows_sys::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TOKEN_ELEVATION,
    TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenElevation, TokenIntegrityLevel,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

pub const SECURITY_MANDATORY_LOW_RID: u32 = 0x1000;
pub const SECURITY_MANDATORY_MEDIUM_RID: u32 = 0x2000;
pub const SECURITY_MANDATORY_HIGH_RID: u32 = 0x3000;
pub const SECURITY_MANDATORY_SYSTEM_RID: u32 = 0x4000;

/// Wrapper RAII para handles de proceso/token Win32.
pub(super) struct HandleGuard(pub(super) HANDLE);

impl Drop for HandleGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` es un handle válido de proceso o token cerrado una sola vez.
            unsafe {
                CloseHandle(self.0);
            }
            self.0 = ptr::null_mut();
        }
    }
}

/// Resultado de consultar el nivel de integridad obligatorio (MIC/UIPI) de un proceso destino.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetIntegrity {
    Known(u32),
    AccessDenied,
    Unknown,
}

/// Consulta el RID de integridad y el flag de elevación del proceso actual.
pub fn query_current_process_integrity() -> (Option<u32>, bool) {
    // SAFETY: `GetCurrentProcess` devuelve un pseudo-handle que no requiere `CloseHandle`.
    let current = unsafe { GetCurrentProcess() };
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: Abre el token actual únicamente con `TOKEN_QUERY`.
    if unsafe { OpenProcessToken(current, TOKEN_QUERY, &mut token) } == 0 || token.is_null() {
        return (None, false);
    }
    let token_guard = HandleGuard(token);

    let rid = query_token_integrity_rid(token_guard.0);

    let mut elev = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut ret_len = 0u32;
    // SAFETY: `elev` tiene exactamente el tamaño de `TOKEN_ELEVATION`.
    let elevated = unsafe {
        GetTokenInformation(
            token_guard.0,
            TokenElevation,
            (&mut elev as *mut TOKEN_ELEVATION) as *mut c_void,
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        ) != 0
            && elev.TokenIsElevated != 0
    };

    (rid, elevated)
}

/// Consulta el nivel de integridad de un proceso destino sin asignaciones en heap.
///
/// Devuelve `TargetIntegrity::AccessDenied` cuando `OpenProcessToken` falla con
/// `ERROR_ACCESS_DENIED` (común al consultar procesos `High`/`System` desde `Medium`).
pub fn query_process_integrity(proc_handle: HANDLE) -> TargetIntegrity {
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: `proc_handle` es un handle válido y solo se solicita `TOKEN_QUERY`.
    if unsafe { OpenProcessToken(proc_handle, TOKEN_QUERY, &mut token) } == 0 || token.is_null() {
        // SAFETY: `GetLastError` es thread-safe y refleja el fallo inmediato previo.
        let err = unsafe { GetLastError() };
        return if err == ERROR_ACCESS_DENIED {
            TargetIntegrity::AccessDenied
        } else {
            TargetIntegrity::Unknown
        };
    }
    let token_guard = HandleGuard(token);
    match query_token_integrity_rid(token_guard.0) {
        Some(rid) => TargetIntegrity::Known(rid),
        None => TargetIntegrity::Unknown,
    }
}

/// Extrae el RID obligatorio del token usando únicamente un buffer fijo en stack (cero heap).
fn query_token_integrity_rid(token: HANDLE) -> Option<u32> {
    // `TOKEN_MANDATORY_LABEL` + SID de integridad ocupa ~28 bytes; 32 `usize` dan >= 128/256 bytes.
    let mut buf = [0usize; 32];
    let mut ret_len = 0u32;
    // SAFETY: `buf` está alineado a `usize` y `size_of_val(&buf)` refleja su capacidad exacta.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenIntegrityLevel,
            buf.as_mut_ptr() as *mut c_void,
            size_of_val(&buf) as u32,
            &mut ret_len,
        )
    };
    if ok == 0 {
        return None;
    }

    // SAFETY: `GetTokenInformation` inicializó `TOKEN_MANDATORY_LABEL` al inicio de `buf`.
    let label = unsafe { &*(buf.as_ptr() as *const TOKEN_MANDATORY_LABEL) };
    let sid = label.Label.Sid;
    if sid.is_null() {
        return None;
    }

    // SAFETY: `sid` apunta a un SID válido contenido dentro de `buf`.
    let count_ptr = unsafe { GetSidSubAuthorityCount(sid) };
    if count_ptr.is_null() {
        return None;
    }
    // SAFETY: `count_ptr` fue validado como no nulo.
    let sub_count = unsafe { *count_ptr } as u32;
    if sub_count == 0 {
        return None;
    }

    // SAFETY: `sub_count - 1` es el índice válido de la última subautoridad (RID obligatorio).
    let rid_ptr = unsafe { GetSidSubAuthority(sid, sub_count - 1) };
    if rid_ptr.is_null() {
        return None;
    }
    // SAFETY: `rid_ptr` fue validado como no nulo.
    Some(unsafe { *rid_ptr })
}

/// Determina si UIPI impedirá que `self_rid` inyecte entrada sobre `target`.
pub const fn is_uipi_blocked(self_rid: Option<u32>, target: TargetIntegrity) -> bool {
    match target {
        TargetIntegrity::AccessDenied => true,
        TargetIntegrity::Known(other) => match self_rid {
            Some(me) => other > me,
            None => false,
        },
        TargetIntegrity::Unknown => false,
    }
}

/// Etiqueta legible en inglés del nivel de integridad para salida CLI (`--diagnose`).
pub const fn integrity_label(target: TargetIntegrity) -> &'static str {
    match target {
        TargetIntegrity::AccessDenied => "Access Denied (protected/elevated)",
        TargetIntegrity::Unknown => "Unknown",
        TargetIntegrity::Known(r) if r < SECURITY_MANDATORY_LOW_RID => "Untrusted",
        TargetIntegrity::Known(r) if r < SECURITY_MANDATORY_MEDIUM_RID => "Low",
        TargetIntegrity::Known(r) if r == SECURITY_MANDATORY_MEDIUM_RID => "Medium (standard user)",
        TargetIntegrity::Known(r) if r < SECURITY_MANDATORY_HIGH_RID => "Medium+ (uiAccess)",
        TargetIntegrity::Known(r) if r < SECURITY_MANDATORY_SYSTEM_RID => "High (Administrator)",
        TargetIntegrity::Known(_) => "System",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uipi_blocking_rules_match_mandatory_integrity_levels() {
        let medium = Some(SECURITY_MANDATORY_MEDIUM_RID);
        assert!(!is_uipi_blocked(
            medium,
            TargetIntegrity::Known(SECURITY_MANDATORY_LOW_RID)
        ));
        assert!(!is_uipi_blocked(
            medium,
            TargetIntegrity::Known(SECURITY_MANDATORY_MEDIUM_RID)
        ));
        // uiAccess corre en Medium + 0x10 (0x2010), mayor que Medium estándar.
        assert!(is_uipi_blocked(medium, TargetIntegrity::Known(0x2010)));
        assert!(is_uipi_blocked(
            medium,
            TargetIntegrity::Known(SECURITY_MANDATORY_HIGH_RID)
        ));
        assert!(is_uipi_blocked(
            medium,
            TargetIntegrity::Known(SECURITY_MANDATORY_SYSTEM_RID)
        ));
        assert!(is_uipi_blocked(medium, TargetIntegrity::AccessDenied));
        assert!(!is_uipi_blocked(medium, TargetIntegrity::Unknown));

        let high = Some(SECURITY_MANDATORY_HIGH_RID);
        assert!(!is_uipi_blocked(
            high,
            TargetIntegrity::Known(SECURITY_MANDATORY_MEDIUM_RID)
        ));
        assert!(!is_uipi_blocked(
            high,
            TargetIntegrity::Known(SECURITY_MANDATORY_HIGH_RID)
        ));
        assert!(is_uipi_blocked(
            high,
            TargetIntegrity::Known(SECURITY_MANDATORY_SYSTEM_RID)
        ));
        assert!(is_uipi_blocked(high, TargetIntegrity::AccessDenied));
    }
}
