use std::ptr;
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows_sys::Win32::Foundation::{CloseHandle, HWND, POINT};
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
use crate::core::filter::AppFilter;

static EXCLUDED_FILTER: RwLock<AppFilter> = RwLock::new(AppFilter::new_const());
static HAS_EXCLUDED_APPS: AtomicBool = AtomicBool::new(false);
static CACHED_ROOT_HWND: AtomicIsize = AtomicIsize::new(0);
static CACHED_IS_EXCLUDED: AtomicBool = AtomicBool::new(false);

/// Actualiza la lista de aplicaciones excluidas y pre-calienta el caché con la ventana actual.
pub fn set_excluded_apps(filter: AppFilter) {
    let has_entries = !filter.is_empty();
    if let Ok(mut guard) = EXCLUDED_FILTER.write() {
        *guard = filter;
    }
    HAS_EXCLUDED_APPS.store(has_entries, Ordering::Release);
    CACHED_ROOT_HWND.store(0, Ordering::Release);
    CACHED_IS_EXCLUDED.store(false, Ordering::Release);

    if has_entries {
        // SAFETY: `GetForegroundWindow` no tiene precondiciones de memoria.
        let fg = unsafe { GetForegroundWindow() };
        if !fg.is_null() {
            warm_cache_for_hwnd(fg);
        }
    }
}

/// Consulta rápida para `WH_MOUSE_LL`: devuelve `true` si la ventana bajo `(x, y)` pertenece a
/// `excluded_apps`. Usa caché O(1) por `HWND` raíz y un buffer fijo en stack en *cache miss*.
#[inline]
pub fn is_point_excluded(x: i32, y: i32) -> bool {
    if !HAS_EXCLUDED_APPS.load(Ordering::Acquire) {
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
        return CACHED_IS_EXCLUDED.load(Ordering::Acquire);
    }

    let excluded = check_hwnd_excluded_no_alloc(root);
    CACHED_IS_EXCLUDED.store(excluded, Ordering::Release);
    CACHED_ROOT_HWND.store(root_key, Ordering::Release);
    excluded
}

fn root_window_of(hwnd: HWND) -> HWND {
    // SAFETY: `hwnd` no es nulo y `GA_ROOT` es una bandera válida.
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    if root.is_null() { hwnd } else { root }
}

fn warm_cache_for_hwnd(hwnd: HWND) {
    if !HAS_EXCLUDED_APPS.load(Ordering::Acquire) {
        return;
    }
    let root = root_window_of(hwnd);
    let root_key = root as isize;
    if root_key == 0 {
        return;
    }
    let excluded = check_hwnd_excluded_no_alloc(root);
    CACHED_IS_EXCLUDED.store(excluded, Ordering::Release);
    CACHED_ROOT_HWND.store(root_key, Ordering::Release);
}

/// Evalúa si el proceso dueño de `hwnd` coincide con `excluded_apps` usando únicamente un buffer
/// en stack de 512 unidades UTF-16 (cero asignaciones en heap y `try_read` no bloqueante).
fn check_hwnd_excluded_no_alloc(hwnd: HWND) -> bool {
    let mut pid: u32 = 0;
    // SAFETY: `hwnd` es válido y `pid` apunta a un `u32` en stack.
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    if pid == 0 {
        return false;
    }

    // SAFETY: Solicita permiso mínimo de consulta de nombre de imagen (funciona sin Admin para
    // procesos del mismo nivel de integridad; en procesos protegidos devuelve nulo y se maneja).
    let proc_handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if proc_handle.is_null() {
        return false;
    }

    let mut path_buf = [0u16; 512];
    let mut len = path_buf.len() as u32;
    // SAFETY: `proc_handle` es válido, `path_buf` tiene capacidad `len` unidades UTF-16.
    let ok = unsafe { QueryFullProcessImageNameW(proc_handle, 0, path_buf.as_mut_ptr(), &mut len) };
    // SAFETY: `proc_handle` se cierra determinísticamente antes de salir de esta función.
    unsafe {
        CloseHandle(proc_handle);
    }

    if ok == 0 || len == 0 {
        return false;
    }

    let path_slice = &path_buf[..(len as usize).min(path_buf.len())];
    match EXCLUDED_FILTER.try_read() {
        Ok(guard) => guard.matches_path_utf16(path_slice),
        Err(_) => false,
    }
}

/// Wrapper RAII sobre `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` para pre-calentar `excluded_apps`
/// y cancelar cualquier gesto activo inmediatamente al cambiar de ventana.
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
