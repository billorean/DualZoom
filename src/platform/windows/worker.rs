use std::ptr;
use std::sync::{Arc, RwLock, mpsc};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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
use crate::core::state::{GestureStateMachine, TickDecision, WheelDecision};
use crate::platform::{PinchBackend, PinchInjector, Point2i, Rect2i};

const FRAME_INTERVAL_MS: i64 = 8; // ~125 Hz durante gesto activo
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
    pub fn from_config(cfg: &Config, backend_override: Option<BackendSetting>, verbose: bool) -> Self {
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
    active_backend: PinchBackend,
    join_handle: Option<JoinHandle<()>>,
}

impl WorkerHandle {
    pub fn spawn(config: WorkerConfig) -> Result<Self, WinError> {
        let wake_event = Arc::new(OwnedHandle::create_auto_reset_event()?);

        hook::event_queue().drain();
        hook::set_gesture_active_hint(false);

        let stop_flag = Arc::new(AtomicBool::new(false));
        let shared_config = Arc::new(RwLock::new(config));
        let config_generation = Arc::new(AtomicU64::new(0));
        let thread_wake = Arc::clone(&wake_event);
        let thread_stop = Arc::clone(&stop_flag);
        let thread_cfg = Arc::clone(&shared_config);
        let thread_gen = Arc::clone(&config_generation);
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
                        let _ = init_tx.send(Ok(resolved));
                        worker_loop(
                            config,
                            thread_cfg,
                            thread_gen,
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
            Ok(Ok(active_backend)) => Ok(Self {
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

    pub const fn active_backend(&self) -> PinchBackend {
        self.active_backend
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
            let bounds = dpi::target_client_rect_at(anchor).unwrap_or(fallback_bounds);
            SurfaceGeometry::for_touch(anchor, bounds, scale)
        }
        PinchBackend::Touchpad => {
            SurfaceGeometry::for_touchpad(TouchpadInjector::surface_center(), TouchpadInjector::surface_rect())
        }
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
                println!("[worker] Re-pinch: fase 1 (UP en límite)");
            }
            injector.end(p1, p2)
        }
        PhysicsAction::RepinchBegin(p1, p2) => {
            if verbose {
                println!("[worker] Re-pinch: fase 2 (DOWN re-centrado)");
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
            if phys.has_exceeded_touch_slop() {
                let pair = phys.current_pair();
                let _ = injector.end(pair.0, pair.1);
                if verbose {
                    println!("[worker] Active -> Idle ({reason})");
                }
            } else {
                // El segmento actual no superó touch-slop: cancelar explícitamente con
                // POINTER_FLAG_CANCELED evita que el navegador sintetice un tap/clic.
                injector.cancel();
                if verbose {
                    println!("[worker] Active -> Idle ({reason}, cancel anti-tap)");
                }
            }
        } else if verbose {
            println!("[worker] Active -> Idle ({reason}, contactos ya liberados en re-pinch)");
        }
    } else {
        injector.cancel();
    }
    hook::set_gesture_active_hint(false);
}

fn worker_loop(
    mut config: WorkerConfig,
    shared_config: Arc<RwLock<WorkerConfig>>,
    config_generation: Arc<AtomicU64>,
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
    let mut last_tick = Instant::now();

    while !stop_flag.load(Ordering::Acquire) {
        if !sm.is_active() {
            frame_timer.cancel_timer();
            // Reposo real: 0% CPU hasta recibir un evento del hook o señal de parada.
            // SAFETY: `wake_event` permanece vivo durante toda la ejecución de `worker_loop`.
            unsafe {
                WaitForSingleObject(wake_event.raw(), INFINITE);
            }
            last_tick = Instant::now();
        } else {
            let _ = frame_timer.arm_relative_ms(FRAME_INTERVAL_MS);
            let handles = [wake_event.raw(), frame_timer.raw()];
            // SAFETY: Ambos handles son válidos y no nulos durante todo `worker_loop`.
            let wait_res = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
            let _ = wait_res == WAIT_OBJECT_0;
        }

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
                        injector = new_inj;
                    }
                }
                if config.verbose {
                    println!(
                        "[worker] Configuración recargada (trigger={}, backend={}, sensitivity={:.2})",
                        config.trigger,
                        injector.backend(),
                        config.physics.sensitivity
                    );
                }
            }
        }

        let now = Instant::now();
        let now_ms = start_epoch.elapsed().as_millis() as u64;
        let dt_ms = (now.saturating_duration_since(last_tick).as_secs_f32() * 1000.0)
            .clamp(1.0, 50.0);
        last_tick = now;

        // 1. Drenar todos los eventos acumulados en el ring buffer lock-free.
        let mut began_this_iteration = false;
        let requires_mask_key = config.trigger == TriggerKind::Alt;
        while let Some(ev) = hook::event_queue().pop() {
            match ev {
                HookEvent::ReinjectDown(btn) => {
                    if let Err(err) = reinject_mouse_button_down(btn) {
                        if config.verbose {
                            eprintln!("[worker] Error re-inyectando DOWN ({btn:?}): {err}");
                        }
                    }
                }
                HookEvent::ReinjectClick(btn) => {
                    if let Err(err) = reinject_mouse_button_click(btn) {
                        if config.verbose {
                            eprintln!("[worker] Error re-inyectando clic ({btn:?}): {err}");
                        }
                    }
                }
                HookEvent::TriggerReleased => {
                    if sm.on_trigger_released() {
                        finish_gesture_safely(
                            &mut injector,
                            physics.take(),
                            config.verbose,
                            "botón disparador liberado",
                        );
                    }
                }
                HookEvent::Cancel => {
                    if sm.on_external_cancel() {
                        injector.cancel();
                        physics = None;
                        hook::set_gesture_active_hint(false);
                        if config.verbose {
                            println!("[worker] Active -> Idle (cancelado externamente)");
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
                                    eprintln!("[worker] Error enviando mask key 0xE8: {err}");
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
                                eprintln!("[worker] Error iniciando inyección: {err}");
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
        if sm.is_active() && !began_this_iteration {
            let tick = sm.on_tick(
                now_ms,
                hook::is_trigger_held(config.trigger),
                hook::is_escape_down(),
            );
            match tick {
                TickDecision::Idle => {}
                TickDecision::Continue => {
                    if let Some(phys) = physics.as_mut() {
                        let action = phys.step(dt_ms);
                        if let Err(err) =
                            apply_physics_action(&mut injector, action, config.verbose)
                        {
                            eprintln!("[worker] Error en inyección: {err}; cancelando gesto");
                            injector.cancel();
                            let _ = sm.on_external_cancel();
                            physics = None;
                            hook::set_gesture_active_hint(false);
                        }
                    }
                }
                TickDecision::EndTimeout => {
                    finish_gesture_safely(
                        &mut injector,
                        physics.take(),
                        config.verbose,
                        "timeout",
                    );
                }
                TickDecision::EndTriggerReleased => {
                    finish_gesture_safely(
                        &mut injector,
                        physics.take(),
                        config.verbose,
                        "disparador liberado",
                    );
                }
                TickDecision::CancelEscape => {
                    injector.cancel();
                    physics = None;
                    hook::set_gesture_active_hint(false);
                    if config.verbose {
                        println!("[worker] Active -> Idle (abortado por Esc)");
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
        let worker = WorkerHandle::spawn(WorkerConfig::new(BackendSetting::Auto, false))
            .expect("WorkerHandle debe iniciar con backend auto y high-res timer");
        let hook = MouseHook::install(worker.wake_event_handle(), TriggerKind::Alt)
            .expect("WH_MOUSE_LL debe instalarse limpiamente");
        // Orden explícito: desenganchar hook antes de detener el worker y cerrar wake_event.
        drop(hook);
        drop(worker);
    }
}
