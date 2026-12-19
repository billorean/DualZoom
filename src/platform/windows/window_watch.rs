use std::ptr;
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};

use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, GetLastError, HWND, POINT};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EVENT_SYSTEM_FOREGROUND, GA_ROOT, GetAncestor, GetForegroundWindow, GetWindowThreadProcessId,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WindowFromPoint,
};

use super::WinError;
use super::hook;
use super::integrity::{self, HandleGuard};
use crate::core::filter::AppFilter;

static EXCLUDED_FILTER: RwLock<AppFilter> = RwLock::new(AppFilter::new_const());
static HAS_EXCLUDED_APPS: AtomicBool = AtomicBool::new(false);
static SELF_INTEGRITY_RID: AtomicU32 = AtomicU32::new(0);
static SELF_NEEDS_UIPI_CHECK: AtomicBool = AtomicBool::new(true);
static CACHED_ROOT_HWND: AtomicIsize = AtomicIsize::new(0);
static CACHED_IS_BYPASSED: AtomicBool = AtomicBool::new(false);

/// Inicializa y cachea el nivel de integridad propio para detectar ventanas bloqueadas por UIPI
/// dentro de `WH_MOUSE_LL` sin asignaciones en heap.
pub fn init_self_integrity() {
    let (rid, _elevated) = integrity::query_current_process_integrity();
    SELF_INTEGRITY_RID.store(rid.unwrap_or(0), Ordering::Release);
    let needs_check = match rid {
        Some(r) => r < integrity::SECURITY_MANDATORY_SYSTEM_RID,
        None => true,
    };
    SELF_NEEDS_UIPI_CHECK.store(needs_check, Ordering::Release);
    CACHED_ROOT_HWND.store(0, Ordering::Release);
    CACHED_IS_BYPASSED.store(false, Ordering::Release);
}

/// Actualiza la lista de aplicaciones excluidas y pre-calienta el caché con la ventana actual.
pub fn set_excluded_apps(filter: AppFilter) {
    let has_entries = !filter.is_empty();
    if let Ok(mut guard) = EXCLUDED_FILTER.write() {
        *guard = filter;
    }
    HAS_EXCLUDED_APPS.store(has_entries, Ordering::Release);
    CACHED_ROOT_HWND.store(0, Ordering::Release);
    CACHED_IS_BYPASSED.store(false, Ordering::Release);

    if has_entries || SELF_NEEDS_UIPI_CHECK.load(Ordering::Acquire) {
        // SAFETY: `GetForegroundWindow` no tiene precondiciones de memoria.
        let fg = unsafe { GetForegroundWindow() };
        if !fg.is_null() {
            warm_cache_for_hwnd(fg);
        }
    }
}

/// Consulta rápida para `WH_MOUSE_LL`: devuelve `true` si la ventana bajo `(x, y)` está bloqueada
/// por UIPI (elevada/protegida) o pertenece a `excluded_apps`. Usa caché O(1) por `HWND` raíz y
/// únicamente buffers fijos en stack en *cache miss*.
#[inline]
pub fn is_point_bypassed(x: i32, y: i32) -> bool {
    let check_excl = HAS_EXCLUDED_APPS.load(Ordering::Acquire);
    let check_uipi = SELF_NEEDS_UIPI_CHECK.load(Ordering::Acquire);
    if !check_excl && !check_uipi {
        return false;
    }

    // SAFETY: `WindowFromPoint` acepta cualquier coordenada 2D.
    let hwnd = unsafe { WindowFromPoint(POINT { x, y }) };
    if hwnd.is_null() {
        return false;
    }

    let root = root_window_of(hwnd);
    let root_key = root as isize;
    if root_key == 0 {
        return false;
    }

    if CACHED_ROOT_HWND.load(Ordering::Acquire) == root_key {
        return CACHED_IS_BYPASSED.load(Ordering::Acquire);
    }

    let bypassed = check_hwnd_bypassed_no_alloc(root, check_excl, check_uipi);
    CACHED_IS_BYPASSED.store(bypassed, Ordering::Release);
    CACHED_ROOT_HWND.store(root_key, Ordering::Release);
    bypassed
}

fn root_window_of(hwnd: HWND) -> HWND {
    // SAFETY: `hwnd` no es nulo y `GA_ROOT` es una bandera válida.
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    if root.is_null() { hwnd } else { root }
}

fn warm_cache_for_hwnd(hwnd: HWND) {
    let check_excl = HAS_EXCLUDED_APPS.load(Ordering::Acquire);
    let check_uipi = SELF_NEEDS_UIPI_CHECK.load(Ordering::Acquire);
    if !check_excl && !check_uipi {
        return;
    }
    let root = root_window_of(hwnd);
    let root_key = root as isize;
    if root_key == 0 {
        return;
    }
    let bypassed = check_hwnd_bypassed_no_alloc(root, check_excl, check_uipi);
    CACHED_IS_BYPASSED.store(bypassed, Ordering::Release);
    CACHED_ROOT_HWND.store(root_key, Ordering::Release);
}

/// Evalúa UIPI y `excluded_apps` usando únicamente buffers fijos en stack y `try_read` no
/// bloqueante (cero asignaciones en heap dentro del callback `WH_MOUSE_LL`).
fn check_hwnd_bypassed_no_alloc(hwnd: HWND, check_excl: bool, check_uipi: bool) -> bool {
    let mut pid: u32 = 0;
    // SAFETY: `hwnd` es válido y `pid` apunta a un `u32` en stack.
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    if pid == 0 {
        return false;
    }

    // SAFETY: Solicita permiso mínimo de consulta de información limitada del proceso destino.
    let proc_handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if proc_handle.is_null() {
        // SAFETY: `GetLastError` refleja el fallo inmediato de `OpenProcess`.
        let err = unsafe { GetLastError() };
        return err == ERROR_ACCESS_DENIED;
    }
    let proc_guard = HandleGuard(proc_handle);

    if check_uipi {
        let raw_self = SELF_INTEGRITY_RID.load(Ordering::Acquire);
        let self_rid = (raw_self != 0).then_some(raw_self);
        let target_integrity = integrity::query_process_integrity(proc_guard.0);
        if integrity::is_uipi_blocked(self_rid, target_integrity) {
            return true;
        }
    }

    if !check_excl {
        return false;
    }

    let mut path_buf = [0u16; 512];
    let mut len = path_buf.len() as u32;
    // SAFETY: `proc_guard.0` es válido y `path_buf` tiene capacidad `len` unidades UTF-16.
    let ok =
        unsafe { QueryFullProcessImageNameW(proc_guard.0, 0, path_buf.as_mut_ptr(), &mut len) };
    if ok == 0 || len == 0 {
        return false;
    }

    let path_slice = &path_buf[..(len as usize).min(path_buf.len())];
    match EXCLUDED_FILTER.try_read() {
        Ok(guard) => guard.matches_path_utf16(path_slice),
        Err(_) => false,
    }
}

/// Wrapper RAII sobre `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` para pre-calentar el caché de
/// UIPI/`excluded_apps` y cancelar cualquier gesto activo al cambiar de ventana.
pub struct WindowWatcher {
    hook: HWINEVENTHOOK,
}

impl WindowWatcher {
    pub fn install() -> Result<Self, WinError> {
        // SAFETY: `win_event_proc` tiene firma exacta `WINEVENTPROC` y `WINEVENT_OUTOFCONTEXT`
        // despacha en el bucle de mensajes del hilo actual sin inyectar DLLs.
        let hook = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                ptr::null_mut(),
                Some(win_event_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        if hook.is_null() {
            return Err(WinError::last("SetWinEventHook(EVENT_SYSTEM_FOREGROUND)"));
        }
        Ok(Self { hook })
    }
}

impl Drop for WindowWatcher {
    fn drop(&mut self) {
        if !self.hook.is_null() {
            // SAFETY: `self.hook` fue creado por `SetWinEventHook` y se libera una sola vez.
            unsafe {
                UnhookWinEvent(self.hook);
            }
            self.hook = ptr::null_mut();
        }
        CACHED_ROOT_HWND.store(0, Ordering::Release);
    }
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if event == EVENT_SYSTEM_FOREGROUND {
        hook::force_cancel_and_reset();
        if !hwnd.is_null() {
            warm_cache_for_hwnd(hwnd);
        }
    }
}
