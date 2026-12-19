use std::cell::{RefCell, UnsafeCell};
use std::ffi::c_void;
use std::mem::MaybeUninit;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicPtr, AtomicU8, AtomicUsize, Ordering};

use windows_sys::Win32::Foundation::{HANDLE, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::Threading::SetEvent;
use windows_sys::Win32::UI::HiDpi::GetSystemMetricsForDpi;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_ESCAPE, VK_LMENU, VK_LWIN, VK_RMENU, VK_RWIN, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetSystemMetrics, HHOOK, MSLLHOOKSTRUCT, SM_CXDRAG, SetWindowsHookExW,
    UnhookWindowsHookEx, WH_MOUSE_LL, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_RBUTTONDOWN, WM_RBUTTONUP, WM_XBUTTONDOWN, WM_XBUTTONUP, XBUTTON1, XBUTTON2,
};

use super::WinError;
use super::injector::DUALZOOM_EXTRA_INFO;
use super::window_watch;
use crate::core::config::TriggerKind;
use crate::core::state::{
    ButtonDownAction, ButtonMoveAction, ButtonTriggerMachine, ButtonUpAction, GestureStateMachine,
    ModifierState, MouseButton, WheelSample,
};

const QUEUE_CAPACITY: usize = 64;
const QUEUE_MASK: usize = QUEUE_CAPACITY - 1;

/// Evento compacto `Copy` enviado desde `WH_MOUSE_LL` hacia el hilo *worker* sin asignaciones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookEvent {
    Wheel(WheelSample),
    TriggerReleased,
    ReinjectDown(MouseButton),
    ReinjectClick(MouseButton),
}

/// Ring buffer SPSC lock-free de tamaño fijo sin asignaciones en heap.
///
/// Invariante de concurrencia: un único hilo productor (`WH_MOUSE_LL` / hilo UI) llama a `push`
/// y un único hilo consumidor (`worker`) llama a `pop`.
pub struct SpscQueue {
    slots: [UnsafeCell<MaybeUninit<HookEvent>>; QUEUE_CAPACITY],
    head: AtomicUsize,
    tail: AtomicUsize,
}

// SAFETY: La propiedad de cada ranura está particionada estrictamente entre el único productor
// (`tail`, sincronizado con Release/Acquire) y el único consumidor (`head`, Release/Acquire).
unsafe impl Sync for SpscQueue {}

impl SpscQueue {
    pub const fn new() -> Self {
        Self {
            slots: [const { UnsafeCell::new(MaybeUninit::uninit()) }; QUEUE_CAPACITY],
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
        }
    }

    /// Inserta un evento sin bloquear ni asignar memoria. Devuelve `false` si el buffer está lleno.
    pub fn push(&self, event: HookEvent) -> bool {
        let tail = self.tail.load(Ordering::Relaxed);
        let head = self.head.load(Ordering::Acquire);
        if tail.wrapping_sub(head) >= QUEUE_CAPACITY {
            return false;
        }

        let idx = tail & QUEUE_MASK;
        // SAFETY: El consumidor no lee índices `>= tail`; esta ranura pertenece exclusivamente
        // al productor hasta el `store(Release)` siguiente.
        unsafe {
            (*self.slots[idx].get()).write(event);
        }
        self.tail.store(tail.wrapping_add(1), Ordering::Release);
        true
    }

    /// Inserta un evento de rueda reservando 4 ranuras libres para eventos críticos de control
    /// (`ReinjectClick`, `ReinjectDown`, `TriggerReleased`).
    pub fn push_wheel(&self, event: HookEvent) -> bool {
        let tail = self.tail.load(Ordering::Relaxed);
        let head = self.head.load(Ordering::Acquire);
        if tail.wrapping_sub(head) + 4 >= QUEUE_CAPACITY {
            return false;
        }

        let idx = tail & QUEUE_MASK;
        // SAFETY: Idéntica invariante de propiedad exclusiva de `slots[idx]` que `push`.
        unsafe {
            (*self.slots[idx].get()).write(event);
        }
        self.tail.store(tail.wrapping_add(1), Ordering::Release);
        true
    }

    /// Extrae el siguiente evento en orden FIFO. Devuelve `None` si el buffer está vacío.
    pub fn pop(&self) -> Option<HookEvent> {
        let head = self.head.load(Ordering::Relaxed);
        let tail = self.tail.load(Ordering::Acquire);
        if head == tail {
            return None;
        }

        let idx = head & QUEUE_MASK;
        // SAFETY: `head != tail` y la carga `Acquire` garantiza que el productor ya escribió
        // completamente el valor en `slots[idx]`.
        let event = unsafe { (*self.slots[idx].get()).assume_init_read() };
        self.head.store(head.wrapping_add(1), Ordering::Release);
        Some(event)
    }

    /// Descarta todos los eventos pendientes (uso seguro desde el consumidor al iniciar/reiniciar).
    pub fn drain(&self) {
        while self.pop().is_some() {}
    }
}

static EVENT_QUEUE: SpscQueue = SpscQueue::new();
static WAKE_EVENT_HANDLE: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static GESTURE_ACTIVE_HINT: AtomicBool = AtomicBool::new(false);
static HOOK_INSTALLED: AtomicBool = AtomicBool::new(false);
static PAUSED: AtomicBool = AtomicBool::new(false);
static ACTIVE_TRIGGER_CODE: AtomicU8 = AtomicU8::new(0);
static BUTTON_TRIGGER_HELD: AtomicBool = AtomicBool::new(false);
static BUTTON_RESET_REQUESTED: AtomicBool = AtomicBool::new(false);
static CANCEL_PENDING: AtomicBool = AtomicBool::new(false);
static DRAG_THRESHOLD_PX: AtomicI32 = AtomicI32::new(4);

#[cfg(test)]
pub(crate) fn test_hook_lock() -> std::sync::MutexGuard<'static, ()> {
    static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Actualiza el umbral de arrastre de `RMB` según el DPI real del monitor activo.
pub fn refresh_drag_threshold_for_dpi(dpi: u32) {
    let clamped_dpi = dpi.clamp(72, 384);
    // SAFETY: `GetSystemMetricsForDpi` no tiene precondiciones de memoria.
    let drag_px = unsafe { GetSystemMetricsForDpi(SM_CXDRAG, clamped_dpi) }.max(4);
    let prev = DRAG_THRESHOLD_PX.swap(drag_px, Ordering::AcqRel);
    if prev != drag_px {
        BUTTON_RESET_REQUESTED.store(true, Ordering::Release);
    }
}

/// Consume la bandera atómica de cancelación pendiente (no se pierde aunque la cola se llene).
#[inline]
pub fn take_cancel_pending() -> bool {
    CANCEL_PENDING.swap(false, Ordering::AcqRel)
}

thread_local! {
    /// Estado del disparador de botón en el hilo dueño de `WH_MOUSE_LL` (cero `unsafe`).
    static BUTTON_MACHINE: RefCell<ButtonTriggerMachine> = const { RefCell::new(ButtonTriggerMachine::new(5)) };
}

/// Acceso al ring buffer compartido para el hilo *worker*.
pub fn event_queue() -> &'static SpscQueue {
    &EVENT_QUEUE
}

/// Configura el disparador activo en caliente (lock-free; usado en recarga de config.ini).
pub fn set_active_trigger(trigger: TriggerKind) {
    ACTIVE_TRIGGER_CODE.store(encode_trigger(trigger), Ordering::Release);
    force_cancel_and_reset();
}

#[inline]
pub fn current_trigger() -> TriggerKind {
    decode_trigger(ACTIVE_TRIGGER_CODE.load(Ordering::Acquire))
}

/// Indica si la captura global está actualmente pausada.
#[inline]
pub fn is_paused() -> bool {
    PAUSED.load(Ordering::Acquire)
}

/// Alterna el estado de pausa global y cancela cualquier gesto en curso al pausar.
pub fn toggle_paused() -> bool {
    let was_paused = PAUSED.fetch_xor(true, Ordering::AcqRel);
    let now_paused = !was_paused;
    if now_paused {
        force_cancel_and_reset();
    }
    now_paused
}

/// Cancela cualquier gesto activo y reinicia el estado de botón pendiente (seguro ante bloqueo de
/// sesión, cambio de ventana, pausa o cierre).
pub fn force_cancel_and_reset() {
    BUTTON_RESET_REQUESTED.store(true, Ordering::Release);
    BUTTON_TRIGGER_HELD.store(false, Ordering::Release);
    CANCEL_PENDING.store(true, Ordering::Release);
    if GESTURE_ACTIVE_HINT.load(Ordering::Acquire) {
        signal_worker();
    }
}

/// Actualiza la pista atómica de gesto activo usada por el *hook* para notificar cancelaciones.
pub fn set_gesture_active_hint(active: bool) {
    GESTURE_ACTIVE_HINT.store(active, Ordering::Release);
}

/// Lee el estado global actual de las teclas modificadoras (O(1), sin heap).
#[inline]
pub fn read_modifier_state() -> ModifierState {
    ModifierState {
        left_alt: is_vk_down(VK_LMENU),
        right_alt: is_vk_down(VK_RMENU),
        ctrl: is_vk_down(VK_CONTROL),
        shift: is_vk_down(VK_SHIFT),
        win: is_vk_down(VK_LWIN) || is_vk_down(VK_RWIN),
    }
}

/// Comprueba desde el hilo *worker* si el disparador configurado sigue presionado.
///
/// Para disparadores de botón (`xbutton1`, `xbutton2`, `rmb`), como `WH_MOUSE_LL` suprime `DOWN`,
/// Windows no actualiza `GetAsyncKeyState`; se consulta la bandera atómica `BUTTON_TRIGGER_HELD`.
#[inline]
pub fn is_trigger_held(trigger: TriggerKind) -> bool {
    if PAUSED.load(Ordering::Acquire) {
        return false;
    }
    match trigger {
        TriggerKind::Alt => read_modifier_state().is_left_alt_only(),
        TriggerKind::CtrlShift => read_modifier_state().is_ctrl_shift_only(),
        TriggerKind::XButton1 | TriggerKind::XButton2 | TriggerKind::Rmb => {
            BUTTON_TRIGGER_HELD.load(Ordering::Acquire)
        }
    }
}

/// Indica si la tecla `Esc` está presionada.
#[inline]
pub fn is_escape_down() -> bool {
    is_vk_down(VK_ESCAPE)
}

#[inline]
fn is_vk_down(vk: u16) -> bool {
    // SAFETY: `GetAsyncKeyState` solo consulta el estado global de teclado y es segura desde
    // cualquier hilo sin precondiciones de memoria.
    let state = unsafe { GetAsyncKeyState(vk as i32) as u16 };
    (state & 0x8000) != 0
}

const fn encode_trigger(t: TriggerKind) -> u8 {
    match t {
        TriggerKind::Alt => 0,
        TriggerKind::XButton1 => 1,
        TriggerKind::XButton2 => 2,
        TriggerKind::Rmb => 3,
        TriggerKind::CtrlShift => 4,
    }
}

const fn decode_trigger(code: u8) -> TriggerKind {
    match code {
        1 => TriggerKind::XButton1,
        2 => TriggerKind::XButton2,
        3 => TriggerKind::Rmb,
        4 => TriggerKind::CtrlShift,
        _ => TriggerKind::Alt,
    }
}

/// Wrapper RAII del *hook* global `WH_MOUSE_LL`.
///
/// Garantiza la desinstalación determinística mediante `UnhookWindowsHookEx` en `Drop`.
pub struct MouseHook {
    handle: HHOOK,
}

impl MouseHook {
    /// Instala el *hook* `WH_MOUSE_LL` en el hilo actual (que debe ejecutar un bucle de mensajes).
    ///
    /// `wake_event` debe permanecer válido al menos hasta que `MouseHook` sea destruido (`Drop`).
    pub fn install(wake_event: HANDLE, trigger: TriggerKind) -> Result<Self, WinError> {
        if wake_event.is_null() {
            return Err(WinError::from_code(
                "MouseHook::install(null wake_event)",
                87,
            ));
        }

        if HOOK_INSTALLED
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(WinError::from_code("MouseHook ya instalado", 183));
        }

        // SAFETY: `GetSystemMetrics(SM_CXDRAG)` no tiene precondiciones de memoria.
        let drag_px = unsafe { GetSystemMetrics(SM_CXDRAG) }.max(4);
        DRAG_THRESHOLD_PX.store(drag_px, Ordering::Release);
        BUTTON_MACHINE.with(|cell| {
            *cell.borrow_mut() = ButtonTriggerMachine::new(drag_px);
        });

        PAUSED.store(false, Ordering::Release);
        BUTTON_TRIGGER_HELD.store(false, Ordering::Release);
        BUTTON_RESET_REQUESTED.store(false, Ordering::Release);
        CANCEL_PENDING.store(false, Ordering::Release);
        ACTIVE_TRIGGER_CODE.store(encode_trigger(trigger), Ordering::Release);
        WAKE_EVENT_HANDLE.store(wake_event, Ordering::Release);

        // SAFETY: `low_level_mouse_proc` cumple la firma exacta `HOOKPROC` (`extern "system"`).
        // Para `WH_MOUSE_LL`, `hmod = null` y `dwThreadId = 0` están oficialmente soportados.
        let handle = unsafe {
            SetWindowsHookExW(WH_MOUSE_LL, Some(low_level_mouse_proc), ptr::null_mut(), 0)
        };
        if handle.is_null() {
            let err = WinError::last("SetWindowsHookExW(WH_MOUSE_LL)");
            WAKE_EVENT_HANDLE.store(ptr::null_mut(), Ordering::Release);
            HOOK_INSTALLED.store(false, Ordering::Release);
            return Err(err);
        }

        Ok(Self { handle })
    }
}

impl Drop for MouseHook {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: `self.handle` proviene de `SetWindowsHookExW` y solo se libera una vez aquí.
            unsafe {
                UnhookWindowsHookEx(self.handle);
            }
            self.handle = ptr::null_mut();
        }
        WAKE_EVENT_HANDLE.store(ptr::null_mut(), Ordering::Release);
        GESTURE_ACTIVE_HINT.store(false, Ordering::Release);
        BUTTON_TRIGGER_HELD.store(false, Ordering::Release);
        HOOK_INSTALLED.store(false, Ordering::Release);
    }
}

/// Callback de `WH_MOUSE_LL`: camino crítico estrictamente libre de asignaciones, I/O y bloqueos.
unsafe extern "system" fn low_level_mouse_proc(
    n_code: i32,
    w_param: WPARAM,
    l_param: LPARAM,
) -> LRESULT {
    if n_code >= 0 {
        let msg = w_param as u32;
        // SAFETY: Cuando `n_code >= 0` en `WH_MOUSE_LL`, Windows garantiza que `l_param`
        // apunta a una estructura `MSLLHOOKSTRUCT` válida durante la llamada.
        let info = unsafe { &*(l_param as *const MSLLHOOKSTRUCT) };

        if info.dwExtraInfo != DUALZOOM_EXTRA_INFO {
            if BUTTON_RESET_REQUESTED.swap(false, Ordering::AcqRel) {
                let drag_px = DRAG_THRESHOLD_PX.load(Ordering::Acquire).max(4);
                BUTTON_MACHINE.with(|cell| {
                    let mut bm = cell.borrow_mut();
                    bm.cancel_hold();
                    bm.set_drag_threshold_px(drag_px);
                });
                BUTTON_TRIGGER_HELD.store(false, Ordering::Release);
            }

            if !PAUSED.load(Ordering::Relaxed) {
                let trigger = current_trigger();
                if let Some(btn) = MouseButton::from_trigger(trigger) {
                    if handle_button_trigger(msg, info, btn) {
                        return 1;
                    }
                } else if handle_modifier_trigger(msg, info, trigger) {
                    return 1;
                }
            }
        }
    }

    // SAFETY: Reenvío estándar al siguiente hook de la cadena.
    unsafe { CallNextHookEx(ptr::null_mut(), n_code, w_param, l_param) }
}

/// Maneja `Alt` izquierdo y `Ctrl+Shift`. Devuelve `true` si el mensaje debe consumirse.
#[inline]
fn handle_modifier_trigger(msg: u32, info: &MSLLHOOKSTRUCT, trigger: TriggerKind) -> bool {
    if msg == WM_MOUSEWHEEL {
        let mods = read_modifier_state();
        if GestureStateMachine::should_intercept_modifier_wheel(trigger, mods)
            && !window_watch::is_point_bypassed(info.pt.x, info.pt.y)
        {
            let delta = (info.mouseData >> 16) as i16;
            if delta != 0 {
                let sample = WheelSample {
                    delta,
                    x: info.pt.x,
                    y: info.pt.y,
                };
                let _ = EVENT_QUEUE.push_wheel(HookEvent::Wheel(sample));
                signal_worker();
            }
            return true;
        }
    } else if (msg == WM_LBUTTONDOWN || msg == WM_RBUTTONDOWN || msg == WM_MBUTTONDOWN)
        && GESTURE_ACTIVE_HINT.load(Ordering::Relaxed)
    {
        CANCEL_PENDING.store(true, Ordering::Release);
        signal_worker();
    }
    false
}

/// Maneja `xbutton1`, `xbutton2` y `rmb` sin romper clics normales ni *right-drag*.
/// Devuelve `true` si el mensaje debe consumirse.
#[inline]
fn handle_button_trigger(msg: u32, info: &MSLLHOOKSTRUCT, btn: MouseButton) -> bool {
    // Camino ultra-rápido para `WM_MOUSEMOVE`: solo procesa si hay un `RMB` pendiente de arrastre.
    if msg == WM_MOUSEMOVE {
        if btn == MouseButton::Rmb && BUTTON_TRIGGER_HELD.load(Ordering::Relaxed) {
            let action = BUTTON_MACHINE.with(|cell| {
                let mut bm = cell.borrow_mut();
                if bm.is_pending_rmb() {
                    bm.on_mouse_move(btn, info.pt.x, info.pt.y)
                } else {
                    ButtonMoveAction::None
                }
            });
            if let ButtonMoveAction::ReinjectDown(b) = action {
                BUTTON_TRIGGER_HELD.store(false, Ordering::Release);
                let _ = EVENT_QUEUE.push(HookEvent::ReinjectDown(b));
                signal_worker();
            }
        }
        return false;
    }

    if is_matching_button_down(msg, info.mouseData, btn) {
        if window_watch::is_point_bypassed(info.pt.x, info.pt.y) {
            return false;
        }
        let action =
            BUTTON_MACHINE.with(|cell| cell.borrow_mut().on_button_down(info.pt.x, info.pt.y));
        if action == ButtonDownAction::SuppressPending {
            BUTTON_TRIGGER_HELD.store(true, Ordering::Release);
            return true;
        }
        return false;
    }

    if is_matching_button_up(msg, info.mouseData, btn) {
        let action = BUTTON_MACHINE.with(|cell| cell.borrow_mut().on_button_up(btn));
        BUTTON_TRIGGER_HELD.store(false, Ordering::Release);
        match action {
            ButtonUpAction::PassThrough => return false,
            ButtonUpAction::ReinjectClick(b) => {
                let _ = EVENT_QUEUE.push(HookEvent::ReinjectClick(b));
                signal_worker();
                return true;
            }
            ButtonUpAction::SuppressEndZoom => {
                let _ = EVENT_QUEUE.push(HookEvent::TriggerReleased);
                signal_worker();
                return true;
            }
            ButtonUpAction::SuppressOnly => return true,
        }
    }

    if msg == WM_MOUSEWHEEL && BUTTON_TRIGGER_HELD.load(Ordering::Relaxed) {
        if window_watch::is_point_bypassed(info.pt.x, info.pt.y) {
            return false;
        }
        let consumed = BUTTON_MACHINE.with(|cell| cell.borrow_mut().on_wheel());
        if consumed {
            let delta = (info.mouseData >> 16) as i16;
            if delta != 0 {
                let sample = WheelSample {
                    delta,
                    x: info.pt.x,
                    y: info.pt.y,
                };
                let _ = EVENT_QUEUE.push_wheel(HookEvent::Wheel(sample));
                signal_worker();
            }
            return true;
        }
    }

    // Otro botón físico (p. ej. clic izquierdo) cancela un gesto activo sin consumirse.
    if (msg == WM_LBUTTONDOWN || msg == WM_MBUTTONDOWN || msg == WM_RBUTTONDOWN)
        && !is_matching_button_down(msg, info.mouseData, btn)
        && GESTURE_ACTIVE_HINT.load(Ordering::Relaxed)
    {
        CANCEL_PENDING.store(true, Ordering::Release);
        signal_worker();
    }

    false
}

#[inline]
const fn is_matching_button_down(msg: u32, mouse_data: u32, btn: MouseButton) -> bool {
    match btn {
        MouseButton::Rmb => msg == WM_RBUTTONDOWN,
        MouseButton::XButton1 => msg == WM_XBUTTONDOWN && ((mouse_data >> 16) as u16) == XBUTTON1,
        MouseButton::XButton2 => msg == WM_XBUTTONDOWN && ((mouse_data >> 16) as u16) == XBUTTON2,
    }
}

#[inline]
const fn is_matching_button_up(msg: u32, mouse_data: u32, btn: MouseButton) -> bool {
    match btn {
        MouseButton::Rmb => msg == WM_RBUTTONUP,
        MouseButton::XButton1 => msg == WM_XBUTTONUP && ((mouse_data >> 16) as u16) == XBUTTON1,
        MouseButton::XButton2 => msg == WM_XBUTTONUP && ((mouse_data >> 16) as u16) == XBUTTON2,
    }
}

#[inline]
fn signal_worker() {
    let wake = WAKE_EVENT_HANDLE.load(Ordering::Acquire);
    if !wake.is_null() {
        // SAFETY: Mientras `MouseHook` está vivo, `wake` apunta a un evento Win32 válido y
        // `SetEvent` es no bloqueante.
        unsafe {
            SetEvent(wake);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spsc_queue_fifo_and_wraparound() {
        let q = SpscQueue::new();
        assert_eq!(q.pop(), None);

        for round in 0..3 {
            for i in 0..QUEUE_CAPACITY {
                let ev = HookEvent::Wheel(WheelSample {
                    delta: (round * 100 + i as i16),
                    x: i as i32,
                    y: round as i32,
                });
                assert!(q.push(ev));
            }
            assert!(!q.push(HookEvent::TriggerReleased));

            for i in 0..QUEUE_CAPACITY {
                let expected = HookEvent::Wheel(WheelSample {
                    delta: (round * 100 + i as i16),
                    x: i as i32,
                    y: round as i32,
                });
                assert_eq!(q.pop(), Some(expected));
            }
            assert_eq!(q.pop(), None);
        }
    }
}
