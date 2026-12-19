use std::ptr;
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering};

use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, GetLastError, HWND, POINT};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EVENT_SYSTEM_FOREGROUND, FindWindowExW, GA_ROOT, GetAncestor, GetForegroundWindow,
    GetWindowThreadProcessId, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WindowFromPoint,
};

use super::WinError;
use super::hook;
use super::integrity::{self, HandleGuard};
use crate::core::filter::AppFilter;

const CACHE_SLOTS: usize = 8;
const CACHE_MASK: usize = CACHE_SLOTS - 1;
const FLAG_BYPASSED: u64 = 1;
const FLAG_VALID: u64 = 2;

const CORE_WINDOW_CLASS_UTF16: &[u16] = &[
    b'W' as u16,
    b'i' as u16,
    b'n' as u16,
    b'd' as u16,
    b'o' as u16,
    b'w' as u16,
    b's' as u16,
    b'.' as u16,
    b'U' as u16,
    b'I' as u16,
    b'.' as u16,
    b'C' as u16,
    b'o' as u16,
    b'r' as u16,
    b'e' as u16,
    b'.' as u16,
    b'C' as u16,
    b'o' as u16,
    b'r' as u16,
    b'e' as u16,
    b'W' as u16,
    b'i' as u16,
    b'n' as u16,
    b'd' as u16,
    b'o' as u16,
    b'w' as u16,
    0,
];

struct CacheSlot {
    hwnd: AtomicIsize,
    pid_and_flags: AtomicU64,
}

impl CacheSlot {
    const fn new() -> Self {
        Self {
            hwnd: AtomicIsize::new(0),
            pid_and_flags: AtomicU64::new(0),
        }
    }

    fn clear(&self) {
        self.hwnd.store(0, Ordering::Release);
        self.pid_and_flags.store(0, Ordering::Release);
    }

    fn lookup(&self, hwnd_key: isize, pid: u32) -> Option<bool> {
        let cached_hwnd = self.hwnd.load(Ordering::Acquire);
        if cached_hwnd != hwnd_key {
            return None;
        }
        let packed = self.pid_and_flags.load(Ordering::Acquire);
        if (packed & FLAG_VALID) == 0 {
            return None;
        }
        let cached_pid = (packed >> 2) as u32;
        if cached_pid != pid {
            return None;
        }
        Some((packed & FLAG_BYPASSED) != 0)
    }

    fn store(&self, hwnd_key: isize, pid: u32, bypassed: bool) {
        let packed = ((pid as u64) << 2) | FLAG_VALID | u64::from(bypassed);
        self.pid_and_flags.store(packed, Ordering::Release);
        self.hwnd.store(hwnd_key, Ordering::Release);
    }
}

static EXCLUDED_FILTER: RwLock<AppFilter> = RwLock::new(AppFilter::new_const());
static HAS_EXCLUDED_APPS: AtomicBool = AtomicBool::new(false);
static SELF_INTEGRITY_RID: AtomicU32 = AtomicU32::new(0);
static SELF_NEEDS_UIPI_CHECK: AtomicBool = AtomicBool::new(true);
static BYPASS_CACHE: [CacheSlot; CACHE_SLOTS] = [const { CacheSlot::new() }; CACHE_SLOTS];

fn clear_cache() {
    for slot in &BYPASS_CACHE {
        slot.clear();
    }
}

#[inline]
fn cache_slot_for(hwnd_key: isize) -> &'static CacheSlot {
    let idx = ((hwnd_key as usize) >> 4) & CACHE_MASK;
    &BYPASS_CACHE[idx]
}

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
    clear_cache();
}

/// Actualiza la lista de aplicaciones excluidas y pre-calienta el caché con la ventana actual.
pub fn set_excluded_apps(filter: AppFilter) {
    let has_entries = !filter.is_empty();
    if let Ok(mut guard) = EXCLUDED_FILTER.write() {
        *guard = filter;
    }
    HAS_EXCLUDED_APPS.store(has_entries, Ordering::Release);
    clear_cache();

    if has_entries || SELF_NEEDS_UIPI_CHECK.load(Ordering::Acquire) {
        // SAFETY: `GetForegroundWindow` no tiene precondiciones de memoria.
        let fg = unsafe { GetForegroundWindow() };
        if !fg.is_null() {
            warm_cache_for_hwnd(fg);
        }
    }
}

/// Consulta rápida para `WH_MOUSE_LL`: devuelve `true` si la ventana bajo `(x, y)` está bloqueada
/// por UIPI (elevada/protegida) o pertenece a `excluded_apps`. Usa caché O(1) de 8 ranuras
/// indexado por `(HWND, PID)` y únicamente buffers fijos en stack en *cache miss*.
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

    let root_pid = window_pid(root);
    if root_pid == 0 {
        return false;
    }

    let slot = cache_slot_for(root_key);
    if let Some(cached) = slot.lookup(root_key, root_pid) {
        return cached;
    }

    let bypassed = check_hwnd_bypassed_no_alloc(hwnd, root, root_pid, check_excl, check_uipi);
    slot.store(root_key, root_pid, bypassed);
    bypassed
}

fn root_window_of(hwnd: HWND) -> HWND {
    // SAFETY: `hwnd` no es nulo y `GA_ROOT` es una bandera válida.
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    if root.is_null() { hwnd } else { root }
}

#[inline]
fn window_pid(hwnd: HWND) -> u32 {
    let mut pid: u32 = 0;
    // SAFETY: `hwnd` es válido y `pid` apunta a un `u32` en stack.
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    pid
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
    let root_pid = window_pid(root);
    if root_pid == 0 {
        return;
    }
    let bypassed = check_hwnd_bypassed_no_alloc(hwnd, root, root_pid, check_excl, check_uipi);
    cache_slot_for(root_key).store(root_key, root_pid, bypassed);
}

fn is_application_frame_host_utf16(path_utf16: &[u16]) -> bool {
    const TARGET: &[u8] = b"applicationframehost.exe";
    let mut start = 0;
    for (i, &unit) in path_utf16.iter().enumerate() {
        if unit == b'\\' as u16 || unit == b'/' as u16 {
            start = i + 1;
        }
    }
    let base = &path_utf16[start..];
    if base.len() != TARGET.len() {
        return false;
    }
    base.iter()
        .zip(TARGET.iter())
        .all(|(&u, &b)| u <= 0x7F && (u as u8).to_ascii_lowercase() == b)
}

fn resolve_uwp_child_pid(child_hwnd: HWND, root_hwnd: HWND, root_pid: u32) -> Option<u32> {
    if !child_hwnd.is_null() && child_hwnd != root_hwnd {
        let child_pid = window_pid(child_hwnd);
        if child_pid != 0 && child_pid != root_pid {
            return Some(child_pid);
        }
    }
    // SAFETY: Busca una ventana hija `Windows.UI.Core.CoreWindow` en el host UWP.
    let core = unsafe {
        FindWindowExW(
            root_hwnd,
            ptr::null_mut(),
            CORE_WINDOW_CLASS_UTF16.as_ptr(),
            ptr::null(),
        )
    };
    if !core.is_null() {
        let core_pid = window_pid(core);
        if core_pid != 0 && core_pid != root_pid {
            return Some(core_pid);
        }
    }
    None
}

/// Evalúa UIPI y `excluded_apps` usando únicamente buffers fijos en stack y `try_read` no
/// bloqueante (cero asignaciones en heap dentro del callback `WH_MOUSE_LL`).
fn check_hwnd_bypassed_no_alloc(
    child_hwnd: HWND,
    root_hwnd: HWND,
    root_pid: u32,
    check_excl: bool,
    check_uipi: bool,
) -> bool {
    let mut target_pid = root_pid;
    let mut path_buf = [0u16; 1024];

    for attempt in 0..2 {
        // SAFETY: Solicita permiso mínimo de consulta de información limitada del proceso destino.
        let proc_handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, target_pid) };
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

        let mut len = path_buf.len() as u32;
        // SAFETY: `proc_guard.0` es válido y `path_buf` tiene capacidad `len` unidades UTF-16.
        let ok =
            unsafe { QueryFullProcessImageNameW(proc_guard.0, 0, path_buf.as_mut_ptr(), &mut len) };
        if ok == 0 || len == 0 {
            return false;
        }
        let path_slice = &path_buf[..(len as usize).min(path_buf.len())];

        // En apps UWP/MSIX, la ventana raíz pertenece a `ApplicationFrameHost.exe`; resolver
        // el proceso real del `CoreWindow` hijo en una segunda pasada.
        if attempt == 0 && is_application_frame_host_utf16(path_slice) {
            if let Some(real_pid) = resolve_uwp_child_pid(child_hwnd, root_hwnd, target_pid) {
                target_pid = real_pid;
                continue;
            }
        }

        if !check_excl {
            return false;
        }

        return match EXCLUDED_FILTER.try_read() {
            Ok(guard) => guard.matches_path_utf16(path_slice),
            Err(_) => false,
        };
    }

    false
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
        clear_cache();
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
