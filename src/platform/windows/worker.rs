use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, RwLock, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CancelWaitableTimer, CreateEventW,
    CreateWaitableTimerExW, INFINITE, SetEvent, SetWaitableTimer, TIMER_ALL_ACCESS,
    WaitForMultipleObjects, WaitForSingleObject,
};

use super::WinError;
use super::dpi;
use super::hook::{self, HookEvent};
use super::injector::{
    ActiveInjector, TouchpadInjector, reinject_mouse_button_click, reinject_mouse_button_down,
    send_alt_mask_key,
};
use crate::core::config::{BackendSetting, Config, TriggerKind};
use crate::core::physics::{PhysicsAction, PhysicsParams, PinchPhysics, SurfaceGeometry};
use crate::core::state::{
    GestureStateMachine, TickDecision, TriggerReleaseDecision, WheelDecision,
};
use crate::platform::{PinchBackend, PinchInjector, Point2i, Rect2i};

const FRAME_INTERVAL_MS: i64 = 8; // ~125 Hz during active gesture
const MAX_SETTLE_WINDOW_MS: u64 = 90;
const MIN_IMMEDIATE_SETTLE_MS: u64 = 16;

const fn encode_backend(backend: PinchBackend) -> u8 {
    match backend {
        PinchBackend::Touch => 0,
        PinchBackend::Touchpad => 1,
    }
}

const fn decode_backend(code: u8) -> PinchBackend {
    match code {
        1 => PinchBackend::Touchpad,
        _ => PinchBackend::Touch,
    }
}

fn compute_settle_window_ms(
    smoothing_ms: u32,
    began_this_iteration: bool,
    has_pending: bool,
) -> u64 {
    if !has_pending {
        return 0;
    }
    let base = (smoothing_ms as u64).min(MAX_SETTLE_WINDOW_MS);
    if began_this_iteration {
        base.max(MIN_IMMEDIATE_SETTLE_MS)
    } else {
        base
    }
}
#[cfg(test)]
pub const DEFAULT_GESTURE_TIMEOUT_MS: u64 = 250;

/// Parámetros de arranque del hilo *worker*.
#[derive(Debug, Clone, Copy)]
pub struct WorkerConfig {
    pub backend_setting: BackendSetting,
    pub trigger: TriggerKind,
    pub physics: PhysicsParams,
    pub gesture_timeout_ms: u64,
    pub verbose: bool,
}

impl WorkerConfig {
    pub fn from_config(
        cfg: &Config,
        backend_override: Option<BackendSetting>,
        verbose: bool,
    ) -> Self {
        Self {
            backend_setting: backend_override.unwrap_or(cfg.backend),
            trigger: cfg.trigger,
            physics: cfg.physics_params(),
            gesture_timeout_ms: cfg.gesture_timeout_ms,
            verbose,
        }
    }

    #[cfg(test)]
    pub fn new(backend_setting: BackendSetting, verbose: bool) -> Self {
        Self {
            backend_setting,
            trigger: TriggerKind::Alt,
            physics: PhysicsParams::default(),
            gesture_timeout_ms: DEFAULT_GESTURE_TIMEOUT_MS,
            verbose,
        }
    }
}

/// Wrapper RAII para `HANDLE` Win32 sincronizables (eventos y timers).
struct OwnedHandle(HANDLE);

// SAFETY: Los `HANDLE` de eventos y timers del kernel Win32 son seguros de transferir y señalar
// entre hilos del mismo proceso.
unsafe impl Send for OwnedHandle {}
// SAFETY: `SetEvent` y `WaitForSingleObject` sobre el mismo handle son thread-safe en Win32.
unsafe impl Sync for OwnedHandle {}

impl OwnedHandle {
    fn create_auto_reset_event() -> Result<Self, WinError> {
        // SAFETY: Todos los punteros nulos son válidos para crear un evento anónimo auto-reset.
        let handle = unsafe { CreateEventW(ptr::null(), 0, 0, ptr::null()) };
        if handle.is_null() {
            return Err(WinError::last("CreateEventW"));
        }
        Ok(Self(handle))
    }

    fn create_high_res_timer() -> Result<Self, WinError> {
        // SAFETY: Punteros nulos válidos; se intenta primero alta resolución (Win10 1803+) para
        // evitar `timeBeginPeriod(1)` y preservar ahorro energético.
        let handle = unsafe {
            CreateWaitableTimerExW(
                ptr::null(),
                ptr::null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS,
            )
        };
        if !handle.is_null() {
            return Ok(Self(handle));
        }

        // Fallback conservador si una compilación antigua no soporta `HIGH_RESOLUTION`.
        // SAFETY: Misma invocación estándar con flags = 0.
        let fallback =
            unsafe { CreateWaitableTimerExW(ptr::null(), ptr::null(), 0, TIMER_ALL_ACCESS) };
        if fallback.is_null() {
            return Err(WinError::last("CreateWaitableTimerExW"));
        }
        Ok(Self(fallback))
    }

    fn raw(&self) -> HANDLE {
        self.0
    }

    fn set_event(&self) {
        // SAFETY: `self.0` es un handle de evento válido mientras `self` esté vivo.
        unsafe {
            SetEvent(self.0);
        }
    }

    fn arm_relative_ms(&self, ms: i64) -> Result<(), WinError> {
        // Valor negativo = tiempo relativo en intervalos de 100 ns.
        // `lPeriod = 0` es obligatorio para timers `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION`.
        let due_time: i64 = -(ms.max(1) * 10_000);
        // SAFETY: `self.0` es un timer válido y `due_time` apunta a un `i64` en stack.
        let ok = unsafe { SetWaitableTimer(self.0, &due_time, 0, None, ptr::null(), 0) };
        if ok == 0 {
            return Err(WinError::last("SetWaitableTimer"));
        }
        Ok(())
    }

    fn cancel_timer(&self) {
        // SAFETY: `self.0` es un timer válido.
        unsafe {
            CancelWaitableTimer(self.0);
        }
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` fue creado por Win32 y se cierra una única vez al soltar el dueño.
            unsafe {
                CloseHandle(self.0);
            }
            self.0 = ptr::null_mut();
        }
    }
}

/// Controlador RAII del hilo *worker* de inyección.
///
/// Debe declararse antes que `MouseHook` para que `MouseHook` se destruya primero y deje de
/// señalar `wake_event` antes de que `WorkerHandle::drop` cierre el handle.
pub struct WorkerHandle {
    wake_event: Arc<OwnedHandle>,
    stop_flag: Arc<AtomicBool>,
    shared_config: Arc<RwLock<WorkerConfig>>,
    config_generation: Arc<AtomicU64>,
    active_backend: Arc<AtomicU8>,
    join_handle: Option<JoinHandle<()>>,
}

impl WorkerHandle {
    pub fn spawn(config: WorkerConfig) -> Result<Self, WinError> {
        let wake_event = Arc::new(OwnedHandle::create_auto_reset_event()?);

        hook::event_queue().drain();
        let _ = hook::take_cancel_pending();
        hook::set_gesture_active_hint(false);

        let stop_flag = Arc::new(AtomicBool::new(false));
        let shared_config = Arc::new(RwLock::new(config));
        let config_generation = Arc::new(AtomicU64::new(0));
        let active_backend = Arc::new(AtomicU8::new(encode_backend(PinchBackend::Touch)));
        let thread_wake = Arc::clone(&wake_event);
        let thread_stop = Arc::clone(&stop_flag);
        let thread_cfg = Arc::clone(&shared_config);
        let thread_gen = Arc::clone(&config_generation);
        let thread_backend = Arc::clone(&active_backend);
        let (init_tx, init_rx) = mpsc::sync_channel::<Result<PinchBackend, WinError>>(1);

        // Tanto `HSYNTHETICPOINTERDEVICE` como el waitable timer se crean, usan y destruyen
        // en el mismo hilo `dualzoom-worker` para respetar afinidad de hilo Win32 sin `unsafe Send`.
        let join_handle = thread::Builder::new()
            .name("dualzoom-worker".into())
            .spawn(move || {
                let init_res = (|| -> Result<(ActiveInjector, OwnedHandle), WinError> {
                    let injector = ActiveInjector::new_for_setting(config.backend_setting)?;
                    let frame_timer = OwnedHandle::create_high_res_timer()?;
                    Ok((injector, frame_timer))
                })();

                match init_res {
                    Ok((injector, frame_timer)) => {
                        let resolved = injector.backend();
                        thread_backend.store(encode_backend(resolved), Ordering::Release);
                        let _ = init_tx.send(Ok(resolved));
                        worker_loop(
                            config,
                            thread_cfg,
                            thread_gen,
                            thread_backend,
                            injector,
                            thread_wake,
                            frame_timer,
                            thread_stop,
                        );
                    }
                    Err(err) => {
                        let _ = init_tx.send(Err(err));
                    }
                }
            })
            .map_err(|_| WinError::from_code("thread::Builder::spawn(dualzoom-worker)", 8))?;

        match init_rx.recv() {
            Ok(Ok(_resolved_backend)) => Ok(Self {
                wake_event,
                stop_flag,
                shared_config,
                config_generation,
                active_backend,
                join_handle: Some(join_handle),
            }),
            Ok(Err(err)) => {
                let _ = join_handle.join();
                Err(err)
            }
            Err(_) => {
                let _ = join_handle.join();
                Err(WinError::from_code("worker init channel closed", 1359))
            }
        }
    }

    pub fn wake_event_handle(&self) -> HANDLE {
        self.wake_event.raw()
    }

    pub fn active_backend(&self) -> PinchBackend {
        decode_backend(self.active_backend.load(Ordering::Acquire))
    }

    /// Aplica una nueva configuración en caliente al hilo *worker* sin reiniciar el proceso.
    pub fn reload_config(&self, new_cfg: WorkerConfig) {
        if let Ok(mut guard) = self.shared_config.write() {
            *guard = new_cfg;
        }
        self.config_generation.fetch_add(1, Ordering::Release);
        hook::force_cancel_and_reset();
        self.wake_event.set_event();
    }
}

impl Drop for WorkerHandle {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        self.wake_event.set_event();
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

fn surface_geometry_for(backend: PinchBackend, anchor: Point2i) -> SurfaceGeometry {
    match backend {
        PinchBackend::Touch => {
            let metrics = dpi::monitor_metrics_at(anchor).ok();
            let scale = metrics.map_or(1.0, |m| m.scale_factor());
            let fallback_bounds = metrics
                .map(|m| m.work_rect)
                .unwrap_or_else(|| Rect2i::new(0, 0, 1920, 1080));
            let bounds = dpi::target_client_rect_at(anchor, metrics).unwrap_or(fallback_bounds);
            SurfaceGeometry::for_touch(anchor, bounds, scale)
        }
        PinchBackend::Touchpad => SurfaceGeometry::for_touchpad(
            TouchpadInjector::surface_center(),
            TouchpadInjector::surface_rect(),
        ),
    }
}

fn apply_physics_action(
    injector: &mut ActiveInjector,
    action: PhysicsAction,
    verbose: bool,
) -> Result<(), WinError> {
    match action {
        PhysicsAction::NoChange => Ok(()),
        PhysicsAction::Update(p1, p2) => injector.update(p1, p2),
        PhysicsAction::RepinchEnd(p1, p2) => {
            if verbose {
                println!("[worker] Re-pinch: phase 1 (UP at limit)");
            }
            injector.end(p1, p2)
        }
        PhysicsAction::RepinchBegin(p1, p2) => {
            if verbose {
                println!("[worker] Re-pinch: phase 2 (DOWN re-centered)");
            }
            injector.begin(p1, p2)
        }
    }
}

fn finish_gesture_safely(
    injector: &mut ActiveInjector,
    physics: Option<PinchPhysics>,
    verbose: bool,
    reason: &str,
) {
    if let Some(phys) = physics {
        if !phys.is_waiting_repinch_begin() {
            // La guarda anti-tap `touch_slop_span` solo aplica a `PT_TOUCH`; en `PT_TOUCHPAD`
            // los gestos no generan eventos táctiles DOM y deben cerrarse siempre con `UP`.
            let safe_to_end =
                injector.backend() != PinchBackend::Touch || phys.has_exceeded_touch_slop();
            if safe_to_end {
                let pair = phys.current_pair();
                let _ = injector.end(pair.0, pair.1);
                if verbose {
                    println!("[worker] Active -> Idle ({reason})");
                }
            } else {
                injector.cancel();
                if verbose {
                    println!("[worker] Active -> Idle ({reason}, anti-tap cancel)");
                }
            }
        } else if verbose {
            println!("[worker] Active -> Idle ({reason}, contacts already released in re-pinch)");
        }
    } else {
        injector.cancel();
    }
    hook::set_gesture_active_hint(false);
}

#[allow(clippy::too_many_arguments)]
fn worker_loop(
    mut config: WorkerConfig,
    shared_config: Arc<RwLock<WorkerConfig>>,
    config_generation: Arc<AtomicU64>,
    active_backend: Arc<AtomicU8>,
    mut injector: ActiveInjector,
    wake_event: Arc<OwnedHandle>,
    frame_timer: OwnedHandle,
    stop_flag: Arc<AtomicBool>,
) {
    let start_epoch = Instant::now();
    let mut seen_gen = config_generation.load(Ordering::Acquire);
    let mut timeout_ms = config.gesture_timeout_ms.clamp(50, 2000);
    let mut sm = GestureStateMachine::new(timeout_ms);
    let mut physics: Option<PinchPhysics> = None;
    let mut last_frame_time = Instant::now();
    let mut timer_armed = false;

    while !stop_flag.load(Ordering::Acquire) {
        let timer_fired = if !sm.is_active() {
            if timer_armed {
                frame_timer.cancel_timer();
                timer_armed = false;
            }
            // Reposo real: 0% CPU hasta recibir un evento del hook o señal de parada.
            // SAFETY: `wake_event` permanece vivo durante toda la ejecución de `worker_loop`.
            unsafe {
                WaitForSingleObject(wake_event.raw(), INFINITE);
            }
            last_frame_time = Instant::now();
            false
        } else {
            if !timer_armed {
                let _ = frame_timer.arm_relative_ms(FRAME_INTERVAL_MS);
                timer_armed = true;
            }
            let handles = [wake_event.raw(), frame_timer.raw()];
            // SAFETY: Ambos handles son válidos y no nulos durante todo `worker_loop`.
            let wait_res = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
            if wait_res == WAIT_OBJECT_0 + 1 {
                timer_armed = false;
                true
            } else {
                false
            }
        };

        if stop_flag.load(Ordering::Acquire) {
            break;
        }

        // Aplicar recarga de `config.ini` en caliente sin contención en el camino crítico.
        let current_gen = config_generation.load(Ordering::Acquire);
        if current_gen != seen_gen {
            seen_gen = current_gen;
            if let Ok(guard) = shared_config.read() {
                let new_cfg = *guard;
                let backend_changed = new_cfg.backend_setting != config.backend_setting;
                config = new_cfg;
                timeout_ms = config.gesture_timeout_ms.clamp(50, 2000);
                if sm.on_external_cancel() {
                    injector.cancel();
                    physics = None;
                    hook::set_gesture_active_hint(false);
                }
                sm = GestureStateMachine::new(timeout_ms);
                if backend_changed {
                    if let Ok(new_inj) = ActiveInjector::new_for_setting(config.backend_setting) {
                        active_backend.store(encode_backend(new_inj.backend()), Ordering::Release);
                        injector = new_inj;
                    }
                }
                if config.verbose {
                    println!(
                        "[worker] Config reloaded (trigger={}, backend={}, sensitivity={:.2})",
                        config.trigger,
                        injector.backend(),
                        config.physics.sensitivity
                    );
                }
            }
        }

        let now = Instant::now();
        let now_ms = start_epoch.elapsed().as_millis() as u64;

        // 0. Revisar cancelación atómica dedicada (inmune a saturación de `EVENT_QUEUE`).
        if hook::take_cancel_pending() && sm.on_external_cancel() {
            injector.cancel();
            physics = None;
            hook::set_gesture_active_hint(false);
            if config.verbose {
                println!("[worker] Active -> Idle (external cancel)");
            }
        }

        // 1. Drenar todos los eventos acumulados en el ring buffer lock-free.
        let mut began_this_iteration = false;
        let requires_mask_key = config.trigger == TriggerKind::Alt;
        while let Some(ev) = hook::event_queue().pop() {
            match ev {
                HookEvent::ReinjectDown(btn) => {
                    if let Err(err) = reinject_mouse_button_down(btn) {
                        if config.verbose {
                            eprintln!("[worker] Failed to reinject DOWN ({btn:?}): {err}");
                        }
                    }
                }
                HookEvent::ReinjectClick(btn) => {
                    if let Err(err) = reinject_mouse_button_click(btn) {
                        if config.verbose {
                            eprintln!("[worker] Failed to reinject click ({btn:?}): {err}");
                        }
                    }
                }
                HookEvent::TriggerReleased => {
                    let has_pending = physics
                        .as_ref()
                        .is_some_and(PinchPhysics::has_pending_motion);
                    let settle_ms = compute_settle_window_ms(
                        config.physics.smoothing_ms,
                        began_this_iteration,
                        has_pending,
                    );
                    match sm.on_trigger_released_at(now_ms, settle_ms) {
                        TriggerReleaseDecision::NoOp | TriggerReleaseDecision::StartSettling => {}
                        TriggerReleaseDecision::EndNow => {
                            finish_gesture_safely(
                                &mut injector,
                                physics.take(),
                                config.verbose,
                                "trigger button released",
                            );
                        }
                    }
                }
                HookEvent::Wheel(sample) => match sm.on_wheel(now_ms, sample, requires_mask_key) {
                    WheelDecision::Ignore => {}
                    WheelDecision::Begin {
                        anchor_x,
                        anchor_y,
                        delta,
                        send_mask_key,
                    } => {
                        if send_mask_key {
                            if let Err(err) = send_alt_mask_key() {
                                if config.verbose {
                                    eprintln!("[worker] Failed to send mask key 0xE8: {err}");
                                }
                            }
                        }

                        let geom = surface_geometry_for(
                            injector.backend(),
                            Point2i::new(anchor_x, anchor_y),
                        );
                        let mut phys = PinchPhysics::new(geom, config.physics);
                        let initial_pair = phys.current_pair();
                        phys.apply_wheel_delta(delta);

                        match injector.begin(initial_pair.0, initial_pair.1) {
                            Ok(()) => {
                                hook::set_gesture_active_hint(true);
                                physics = Some(phys);
                                began_this_iteration = true;
                                if config.verbose {
                                    println!(
                                        "[worker] Idle -> Active (trigger={}, anchor=({}, {}), delta={delta})",
                                        config.trigger, anchor_x, anchor_y
                                    );
                                }
                            }
                            Err(err) => {
                                let _ = sm.on_external_cancel();
                                hook::set_gesture_active_hint(false);
                                if config.verbose {
                                    eprintln!("[worker] Failed to start injection: {err}");
                                }
                            }
                        }
                    }
                    WheelDecision::Continue { delta } => {
                        if let Some(phys) = physics.as_mut() {
                            phys.apply_wheel_delta(delta);
                            if config.verbose {
                                println!("[worker] Wheel continue (delta={delta})");
                            }
                        }
                    }
                },
            }
        }

        // 2. Evaluar estado del gesto y emitir frame interpolado si sigue activo.
        // Si acabamos de emitir DOWN en este mismo instante, dejamos 1 tick (~8 ms) antes del
        // primer UPDATE para garantizar timestamps Win32 estrictamente crecientes.
        if began_this_iteration {
            last_frame_time = now;
        } else if sm.is_active() {
            if hook::is_escape_down() {
                let _ = sm.on_external_cancel();
                injector.cancel();
                physics = None;
                hook::set_gesture_active_hint(false);
                if config.verbose {
                    println!("[worker] Active -> Idle (aborted by Esc)");
                }
                continue;
            }

            let elapsed_since_frame_ms = now.saturating_duration_since(last_frame_time).as_millis();
            if !timer_fired && elapsed_since_frame_ms < FRAME_INTERVAL_MS as u128 {
                continue;
            }
            let dt_ms = (now.saturating_duration_since(last_frame_time).as_secs_f32() * 1000.0)
                .clamp(1.0, 50.0);
            last_frame_time = now;

            let has_pending = physics
                .as_ref()
                .is_some_and(PinchPhysics::has_pending_motion);
            let settle_ms =
                compute_settle_window_ms(config.physics.smoothing_ms, false, has_pending);
            let tick = sm.on_tick(
                now_ms,
                hook::is_trigger_held(config.trigger),
                false,
                settle_ms,
                has_pending,
            );
            match tick {
                TickDecision::Idle => {}
                TickDecision::Continue => {
                    if let Some(phys) = physics.as_mut() {
                        let action = phys.step(dt_ms);
                        if let Err(err) =
                            apply_physics_action(&mut injector, action, config.verbose)
                        {
                            if config.verbose {
                                eprintln!("[worker] Injection error: {err}; canceling gesture");
                            }
                            injector.cancel();
                            let _ = sm.on_external_cancel();
                            physics = None;
                            hook::set_gesture_active_hint(false);
                        }
                    }
                }
                TickDecision::ContinueSettling => {
                    if let Some(phys) = physics.as_mut() {
                        let action = phys.step_with_options(dt_ms, false);
                        if let Err(err) =
                            apply_physics_action(&mut injector, action, config.verbose)
                        {
                            if config.verbose {
                                eprintln!(
                                    "[worker] Injection error while settling: {err}; canceling"
                                );
                            }
                            injector.cancel();
                            let _ = sm.on_external_cancel();
                            physics = None;
                            hook::set_gesture_active_hint(false);
                        } else if action == PhysicsAction::NoChange && !phys.has_pending_motion() {
                            // Solo cerrar en esta iteración si no emitimos un UPDATE arriba,
                            // respetando ~1 tick entre UPDATE y UP.
                            sm.finish_settling_now();
                            finish_gesture_safely(
                                &mut injector,
                                physics.take(),
                                config.verbose,
                                "settled after trigger release",
                            );
                        }
                    }
                }
                TickDecision::EndTimeout => {
                    finish_gesture_safely(&mut injector, physics.take(), config.verbose, "timeout");
                }
                TickDecision::EndTriggerReleased => {
                    finish_gesture_safely(
                        &mut injector,
                        physics.take(),
                        config.verbose,
                        "trigger released",
                    );
                }
                TickDecision::CancelEscape => {
                    injector.cancel();
                    physics = None;
                    hook::set_gesture_active_hint(false);
                    if config.verbose {
                        println!("[worker] Active -> Idle (aborted by Esc)");
                    }
                }
            }
        }
    }

    // Garantiza limpieza explícita antes de salir (respaldada además por `Drop` de `ActiveInjector`).
    if injector.is_active() {
        injector.cancel();
    }
    hook::set_gesture_active_hint(false);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::windows::hook::MouseHook;

    #[test]
    fn worker_and_mouse_hook_raii_lifecycle() {
        let _guard = hook::test_hook_lock();
        let worker = WorkerHandle::spawn(WorkerConfig::new(BackendSetting::Auto, false))
            .expect("WorkerHandle debe iniciar con backend auto y high-res timer");
        let hook = MouseHook::install(worker.wake_event_handle(), TriggerKind::Alt)
            .expect("WH_MOUSE_LL debe instalarse limpiamente");
        // Orden explícito: desenganchar hook antes de detener el worker y cerrar wake_event.
        drop(hook);
        drop(worker);
    }
}
