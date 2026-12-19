use crate::core::config::TriggerKind;

/// Estado instantáneo de las teclas modificadoras relevantes para decidir si interceptar la rueda.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ModifierState {
    pub left_alt: bool,
    pub right_alt: bool,
    pub ctrl: bool,
    pub shift: bool,
    pub win: bool,
}

impl ModifierState {
    /// Devuelve `true` únicamente cuando `Alt` izquierdo está presionado sin otros modificadores.
    ///
    /// Descarta explícitamente `AltGr` (`right_alt` + `ctrl` en teclados ES/LATAM),
    /// `Ctrl + Rueda`, `Shift + Rueda`, `Alt + Ctrl + Rueda` y `Win + Rueda`.
    pub const fn is_left_alt_only(self) -> bool {
        self.left_alt && !self.right_alt && !self.ctrl && !self.shift && !self.win
    }

    /// Devuelve `true` únicamente cuando `Ctrl` y `Shift` están presionados juntos (sin Alt/Win).
    /// Preserva intactos `Ctrl + Rueda` solo y `Shift + Rueda` solo.
    pub const fn is_ctrl_shift_only(self) -> bool {
        self.ctrl && self.shift && !self.left_alt && !self.right_alt && !self.win
    }
}

/// Botón físico del ratón utilizado cuando el disparador configurado es de botón.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    XButton1,
    XButton2,
    Rmb,
}

impl MouseButton {
    pub const fn from_trigger(trigger: TriggerKind) -> Option<Self> {
        match trigger {
            TriggerKind::XButton1 => Some(Self::XButton1),
            TriggerKind::XButton2 => Some(Self::XButton2),
            TriggerKind::Rmb => Some(Self::Rmb),
            TriggerKind::Alt | TriggerKind::CtrlShift => None,
        }
    }
}

/// Estado interno para disparadores de botón (`xbutton1`, `xbutton2`, `rmb`) que evita activar
/// "Atrás/Adelante", menús contextuales o romper *right-drag*.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ButtonPhase {
    #[default]
    Released,
    Pending {
        down_x: i32,
        down_y: i32,
    },
    Zooming,
    PassedThrough,
    /// Un reset externo ocurrió mientras el botón seguía presionado: suprimir el próximo `UP`
    /// huérfano para evitar menús contextuales o acciones espurias.
    SwallowNextUp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonDownAction {
    /// Dejar pasar el botón normalmente (`CallNextHookEx`).
    PassThrough,
    /// Suprimir `DOWN` temporalmente hasta ver si se gira la rueda o se suelta.
    SuppressPending,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonMoveAction {
    None,
    /// El usuario comenzó un arrastre con `RMB`: re-inyectar `RBUTTONDOWN` y dejar pasar.
    ReinjectDown(MouseButton),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonUpAction {
    /// Dejar pasar `UP` normalmente (`CallNextHookEx`).
    PassThrough,
    /// Era un clic normal sin rueda: suprimir este `UP` y re-inyectar `DOWN + UP`.
    ReinjectClick(MouseButton),
    /// Se usó como modificador de zoom: suprimir `UP` y finalizar el gesto de zoom.
    SuppressEndZoom,
    /// Suprimir un `UP` huérfano tras cancelación externa (`Pending`/`Zooming`).
    SuppressOnly,
}

/// Máquina de estados pura para disparadores basados en botones del ratón.
#[derive(Debug, Clone, Copy)]
pub struct ButtonTriggerMachine {
    phase: ButtonPhase,
    drag_threshold_px: i32,
}

impl ButtonTriggerMachine {
    pub const fn new(drag_threshold_px: i32) -> Self {
        Self {
            phase: ButtonPhase::Released,
            drag_threshold_px: if drag_threshold_px < 2 {
                2
            } else {
                drag_threshold_px
            },
        }
    }

    pub const fn is_pending_rmb(&self) -> bool {
        matches!(self.phase, ButtonPhase::Pending { .. })
    }

    #[cfg(test)]
    pub const fn is_holding_for_zoom(&self) -> bool {
        matches!(
            self.phase,
            ButtonPhase::Pending { .. } | ButtonPhase::Zooming
        )
    }

    #[cfg(test)]
    pub fn reset(&mut self) {
        self.phase = ButtonPhase::Released;
    }

    /// Actualiza el umbral de arrastre en píxeles físicos (p. ej. tras cambio de DPI).
    pub fn set_drag_threshold_px(&mut self, drag_threshold_px: i32) {
        self.drag_threshold_px = if drag_threshold_px < 2 {
            2
        } else {
            drag_threshold_px
        };
    }

    /// Cancela una retención activa (`Pending`/`Zooming`) marcando `SwallowNextUp` para evitar
    /// que un `UP` huérfano llegue a la aplicación al soltar físicamente el botón.
    pub fn cancel_hold(&mut self) {
        self.phase = match self.phase {
            ButtonPhase::Pending { .. } | ButtonPhase::Zooming => ButtonPhase::SwallowNextUp,
            ButtonPhase::Released | ButtonPhase::PassedThrough | ButtonPhase::SwallowNextUp => {
                ButtonPhase::Released
            }
        };
    }

    pub fn on_button_down(&mut self, x: i32, y: i32) -> ButtonDownAction {
        match self.phase {
            ButtonPhase::Released | ButtonPhase::SwallowNextUp => {
                self.phase = ButtonPhase::Pending {
                    down_x: x,
                    down_y: y,
                };
                ButtonDownAction::SuppressPending
            }
            _ => ButtonDownAction::PassThrough,
        }
    }

    /// Para `RMB`, si el cursor se mueve más allá del umbral antes de girar la rueda, abandona
    /// `Pending` y re-inyecta `RBUTTONDOWN` para no romper *right-drag* en CAD/Explorer.
    pub fn on_mouse_move(&mut self, button: MouseButton, x: i32, y: i32) -> ButtonMoveAction {
        if button != MouseButton::Rmb {
            return ButtonMoveAction::None;
        }
        if let ButtonPhase::Pending { down_x, down_y } = self.phase {
            let dx = (x - down_x).abs();
            let dy = (y - down_y).abs();
            if dx >= self.drag_threshold_px || dy >= self.drag_threshold_px {
                self.phase = ButtonPhase::PassedThrough;
                return ButtonMoveAction::ReinjectDown(MouseButton::Rmb);
            }
        }
        ButtonMoveAction::None
    }

    /// Devuelve `true` si la rueda debe consumirse para zoom (pasando de `Pending` a `Zooming`).
    pub fn on_wheel(&mut self) -> bool {
        match self.phase {
            ButtonPhase::Pending { .. } => {
                self.phase = ButtonPhase::Zooming;
                true
            }
            ButtonPhase::Zooming => true,
            ButtonPhase::Released | ButtonPhase::PassedThrough | ButtonPhase::SwallowNextUp => {
                false
            }
        }
    }

    pub fn on_button_up(&mut self, button: MouseButton) -> ButtonUpAction {
        match self.phase {
            ButtonPhase::Pending { .. } => {
                self.phase = ButtonPhase::Released;
                ButtonUpAction::ReinjectClick(button)
            }
            ButtonPhase::Zooming => {
                self.phase = ButtonPhase::Released;
                ButtonUpAction::SuppressEndZoom
            }
            ButtonPhase::PassedThrough => {
                self.phase = ButtonPhase::Released;
                ButtonUpAction::PassThrough
            }
            ButtonPhase::SwallowNextUp => {
                self.phase = ButtonPhase::Released;
                ButtonUpAction::SuppressOnly
            }
            ButtonPhase::Released => ButtonUpAction::PassThrough,
        }
    }
}

/// Estado observable del ciclo de vida del gesto de zoom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GesturePhase {
    Idle,
    Active,
    /// Fase breve de asentamiento tras soltar el disparador para completar la interpolación.
    Settling {
        deadline_ms: u64,
    },
}

/// Decisión devuelta al recibir la liberación explícita de un disparador de botón.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerReleaseDecision {
    NoOp,
    StartSettling,
    EndNow,
}

/// Evento de rueda normalizado que entra en la máquina de estados.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WheelSample {
    /// Delta bruto de `WM_MOUSEWHEEL` (múltiplo típico de 120; positivo = acercar).
    pub delta: i16,
    /// Posición física X del cursor al momento del evento.
    pub x: i32,
    /// Posición física Y del cursor al momento del evento.
    pub y: i32,
}

/// Acción devuelta por `GestureStateMachine::on_wheel`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WheelDecision {
    /// Evento ignorado (p. ej. delta 0).
    Ignore,
    /// Nuevo gesto iniciado desde `Idle`.
    Begin {
        anchor_x: i32,
        anchor_y: i32,
        delta: i16,
        send_mask_key: bool,
    },
    /// Gesto ya activo: acumular nuevo delta y refrescar el timeout.
    Continue { delta: i16 },
}

/// Acción devuelta por `GestureStateMachine::on_tick`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TickDecision {
    /// No hay gesto activo.
    Idle,
    /// Mantener el gesto activo e interpolar un frame más.
    Continue,
    /// Continuar asentando la interpolación restante sin permitir nuevo *re-pinch*.
    ContinueSettling,
    /// Finalizar limpiamente (`POINTER_FLAG_UP`) por inactividad (`gesture_timeout_ms`).
    EndTimeout,
    /// Finalizar limpiamente (`POINTER_FLAG_UP`) porque el usuario soltó el disparador.
    EndTriggerReleased,
    /// Abortar (`POINTER_FLAG_UP | POINTER_FLAG_CANCELED`) porque el usuario pulsó `Esc`.
    CancelEscape,
}

/// Máquina de estados pura y determinista del gesto (independiente del SO).
#[derive(Debug, Clone)]
pub struct GestureStateMachine {
    phase: GesturePhase,
    gesture_timeout_ms: u64,
    last_wheel_ms: u64,
    anchor_x: i32,
    anchor_y: i32,
}

impl GestureStateMachine {
    pub const fn new(gesture_timeout_ms: u64) -> Self {
        Self {
            phase: GesturePhase::Idle,
            gesture_timeout_ms,
            last_wheel_ms: 0,
            anchor_x: 0,
            anchor_y: 0,
        }
    }

    #[cfg(test)]
    pub const fn phase(&self) -> GesturePhase {
        self.phase
    }

    pub const fn is_active(&self) -> bool {
        matches!(
            self.phase,
            GesturePhase::Active | GesturePhase::Settling { .. }
        )
    }

    #[cfg(test)]
    pub const fn anchor(&self) -> (i32, i32) {
        (self.anchor_x, self.anchor_y)
    }

    /// Evalúa si el *hook* debe consumir `WM_MOUSEWHEEL` para disparadores de teclado (`alt` o `ctrl_shift`).
    pub const fn should_intercept_modifier_wheel(
        trigger: TriggerKind,
        mods: ModifierState,
    ) -> bool {
        match trigger {
            TriggerKind::Alt => mods.is_left_alt_only(),
            TriggerKind::CtrlShift => mods.is_ctrl_shift_only(),
            TriggerKind::XButton1 | TriggerKind::XButton2 | TriggerKind::Rmb => false,
        }
    }

    /// Procesa una muesca de rueda ya aceptada por el *hook*.
    pub fn on_wheel(
        &mut self,
        now_ms: u64,
        sample: WheelSample,
        requires_mask_key: bool,
    ) -> WheelDecision {
        if sample.delta == 0 {
            return WheelDecision::Ignore;
        }

        self.last_wheel_ms = now_ms;
        match self.phase {
            GesturePhase::Idle => {
                self.phase = GesturePhase::Active;
                self.anchor_x = sample.x;
                self.anchor_y = sample.y;
                WheelDecision::Begin {
                    anchor_x: sample.x,
                    anchor_y: sample.y,
                    delta: sample.delta,
                    send_mask_key: requires_mask_key,
                }
            }
            GesturePhase::Active => WheelDecision::Continue {
                delta: sample.delta,
            },
            GesturePhase::Settling { .. } => {
                self.phase = GesturePhase::Active;
                WheelDecision::Continue {
                    delta: sample.delta,
                }
            }
        }
    }

    /// Procesa la liberación explícita del disparador (p. ej. al soltar `XButton`/`RMB`).
    pub fn on_trigger_released_at(
        &mut self,
        now_ms: u64,
        settle_window_ms: u64,
    ) -> TriggerReleaseDecision {
        match self.phase {
            GesturePhase::Active => {
                if settle_window_ms > 0 {
                    self.phase = GesturePhase::Settling {
                        deadline_ms: now_ms.saturating_add(settle_window_ms),
                    };
                    TriggerReleaseDecision::StartSettling
                } else {
                    self.phase = GesturePhase::Idle;
                    TriggerReleaseDecision::EndNow
                }
            }
            GesturePhase::Idle | GesturePhase::Settling { .. } => TriggerReleaseDecision::NoOp,
        }
    }

    /// Cierra inmediatamente una fase de asentamiento cuando la física ya convergió.
    pub fn finish_settling_now(&mut self) {
        if matches!(self.phase, GesturePhase::Settling { .. }) {
            self.phase = GesturePhase::Idle;
        }
    }

    /// Procesa un evento externo de cancelación (clic de ratón, cambio de ventana, pausa o cierre).
    /// Devuelve `true` si había un gesto activo o en asentamiento que debe cancelarse.
    pub fn on_external_cancel(&mut self) -> bool {
        if self.is_active() {
            self.phase = GesturePhase::Idle;
            true
        } else {
            false
        }
    }

    /// Evalúa condiciones de finalización o asentamiento en cada frame del hilo *worker*.
    pub fn on_tick(
        &mut self,
        now_ms: u64,
        trigger_held: bool,
        escape_pressed: bool,
        settle_window_ms: u64,
        has_pending_motion: bool,
    ) -> TickDecision {
        if self.phase == GesturePhase::Idle {
            return TickDecision::Idle;
        }

        if escape_pressed {
            self.phase = GesturePhase::Idle;
            return TickDecision::CancelEscape;
        }

        match self.phase {
            GesturePhase::Idle => TickDecision::Idle,
            GesturePhase::Settling { deadline_ms } => {
                if !has_pending_motion || now_ms >= deadline_ms {
                    self.phase = GesturePhase::Idle;
                    TickDecision::EndTriggerReleased
                } else {
                    TickDecision::ContinueSettling
                }
            }
            GesturePhase::Active => {
                if !trigger_held {
                    if has_pending_motion && settle_window_ms > 0 {
                        self.phase = GesturePhase::Settling {
                            deadline_ms: now_ms.saturating_add(settle_window_ms),
                        };
                        return TickDecision::ContinueSettling;
                    }
                    self.phase = GesturePhase::Idle;
                    return TickDecision::EndTriggerReleased;
                }

                if now_ms.saturating_sub(self.last_wheel_ms) >= self.gesture_timeout_ms {
                    self.phase = GesturePhase::Idle;
                    return TickDecision::EndTimeout;
                }

                TickDecision::Continue
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intercepts_left_alt_and_ctrl_shift_preserving_native_shortcuts() {
        let left_alt = ModifierState {
            left_alt: true,
            ..Default::default()
        };
        assert!(GestureStateMachine::should_intercept_modifier_wheel(
            TriggerKind::Alt,
            left_alt
        ));
        assert!(!GestureStateMachine::should_intercept_modifier_wheel(
            TriggerKind::CtrlShift,
            left_alt
        ));

        let ctrl_shift = ModifierState {
            ctrl: true,
            shift: true,
            ..Default::default()
        };
        assert!(GestureStateMachine::should_intercept_modifier_wheel(
            TriggerKind::CtrlShift,
            ctrl_shift
        ));
        assert!(!GestureStateMachine::should_intercept_modifier_wheel(
            TriggerKind::Alt,
            ctrl_shift
        ));

        // Ctrl solo y Shift solo nunca deben interceptarse en ningún modo.
        for trigger in [TriggerKind::Alt, TriggerKind::CtrlShift] {
            assert!(!GestureStateMachine::should_intercept_modifier_wheel(
                trigger,
                ModifierState::default()
            ));
            assert!(!GestureStateMachine::should_intercept_modifier_wheel(
                trigger,
                ModifierState {
                    ctrl: true,
                    ..Default::default()
                }
            ));
            assert!(!GestureStateMachine::should_intercept_modifier_wheel(
                trigger,
                ModifierState {
                    shift: true,
                    ..Default::default()
                }
            ));
            // AltGr (right_alt + ctrl)
            assert!(!GestureStateMachine::should_intercept_modifier_wheel(
                trigger,
                ModifierState {
                    right_alt: true,
                    ctrl: true,
                    ..Default::default()
                }
            ));
        }
    }

    #[test]
    fn button_trigger_handles_normal_click_zoom_and_rmb_drag() {
        let mut bm = ButtonTriggerMachine::new(5);

        // 1. Clic normal sin rueda: suprime DOWN y re-inyecta clic completo en UP.
        assert_eq!(
            bm.on_button_down(100, 100),
            ButtonDownAction::SuppressPending
        );
        assert_eq!(
            bm.on_button_up(MouseButton::XButton1),
            ButtonUpAction::ReinjectClick(MouseButton::XButton1)
        );
        assert!(!bm.is_holding_for_zoom());

        // 2. Botón + Rueda: consume rueda y suprime UP sin navegar atrás ni abrir menú.
        assert_eq!(
            bm.on_button_down(100, 100),
            ButtonDownAction::SuppressPending
        );
        assert!(bm.on_wheel());
        assert!(bm.on_wheel());
        assert_eq!(
            bm.on_button_up(MouseButton::XButton1),
            ButtonUpAction::SuppressEndZoom
        );

        // 3. RMB + arrastre (> umbral) re-inyecta RBUTTONDOWN y deja pasar el resto.
        assert_eq!(
            bm.on_button_down(200, 200),
            ButtonDownAction::SuppressPending
        );
        assert_eq!(
            bm.on_mouse_move(MouseButton::Rmb, 202, 201),
            ButtonMoveAction::None
        );
        assert_eq!(
            bm.on_mouse_move(MouseButton::Rmb, 206, 200),
            ButtonMoveAction::ReinjectDown(MouseButton::Rmb)
        );
        assert!(!bm.on_wheel());
        assert_eq!(
            bm.on_button_up(MouseButton::Rmb),
            ButtonUpAction::PassThrough
        );
    }

    #[test]
    fn cancel_hold_swallows_orphaned_up_and_recovers_on_next_down() {
        let mut bm = ButtonTriggerMachine::new(5);

        // Cancelación durante Pending suprime el UP huérfano.
        assert_eq!(
            bm.on_button_down(100, 100),
            ButtonDownAction::SuppressPending
        );
        bm.cancel_hold();
        assert!(!bm.is_holding_for_zoom());
        assert!(!bm.on_wheel());
        assert_eq!(
            bm.on_mouse_move(MouseButton::Rmb, 200, 200),
            ButtonMoveAction::None
        );
        assert_eq!(
            bm.on_button_up(MouseButton::Rmb),
            ButtonUpAction::SuppressOnly
        );
        assert_eq!(
            bm.on_button_up(MouseButton::Rmb),
            ButtonUpAction::PassThrough
        );

        // Cancelación durante Zooming seguida de un nuevo DOWN (si el UP se perdió) se recupera.
        assert_eq!(bm.on_button_down(10, 10), ButtonDownAction::SuppressPending);
        assert!(bm.on_wheel());
        bm.cancel_hold();
        assert_eq!(bm.on_button_down(20, 20), ButtonDownAction::SuppressPending);
        assert_eq!(
            bm.on_button_up(MouseButton::Rmb),
            ButtonUpAction::ReinjectClick(MouseButton::Rmb)
        );
        bm.reset();
        assert_eq!(
            bm.on_button_up(MouseButton::Rmb),
            ButtonUpAction::PassThrough
        );
    }

    #[test]
    fn begins_continues_and_ends_on_timeout() {
        let mut sm = GestureStateMachine::new(250);
        assert_eq!(sm.phase(), GesturePhase::Idle);

        let d1 = sm.on_wheel(
            1000,
            WheelSample {
                delta: 120,
                x: 500,
                y: 400,
            },
            true,
        );
        assert_eq!(
            d1,
            WheelDecision::Begin {
                anchor_x: 500,
                anchor_y: 400,
                delta: 120,
                send_mask_key: true,
            }
        );
        assert!(sm.is_active());
        assert_eq!(sm.anchor(), (500, 400));

        let d2 = sm.on_wheel(
            1100,
            WheelSample {
                delta: 120,
                x: 510,
                y: 405,
            },
            true,
        );
        assert_eq!(d2, WheelDecision::Continue { delta: 120 });

        assert_eq!(
            sm.on_tick(1250, true, false, 80, true),
            TickDecision::Continue
        );
        assert_eq!(
            sm.on_tick(1350, true, false, 80, true),
            TickDecision::EndTimeout
        );
        assert_eq!(sm.phase(), GesturePhase::Idle);
    }

    #[test]
    fn ends_immediately_when_trigger_released_or_escape_pressed() {
        let mut sm = GestureStateMachine::new(250);
        sm.on_wheel(
            100,
            WheelSample {
                delta: -120,
                x: 300,
                y: 300,
            },
            true,
        );
        assert_eq!(
            sm.on_tick(120, false, false, 80, false),
            TickDecision::EndTriggerReleased
        );
        assert!(!sm.is_active());

        sm.on_wheel(
            200,
            WheelSample {
                delta: 120,
                x: 300,
                y: 300,
            },
            true,
        );
        assert_eq!(
            sm.on_tick(210, true, true, 80, true),
            TickDecision::CancelEscape
        );
        assert!(!sm.is_active());
    }

    #[test]
    fn settling_completes_on_convergence_deadline_or_reenters_active() {
        let mut sm = GestureStateMachine::new(250);
        sm.on_wheel(
            100,
            WheelSample {
                delta: 120,
                x: 300,
                y: 300,
            },
            true,
        );
        assert_eq!(
            sm.on_trigger_released_at(110, 60),
            TriggerReleaseDecision::StartSettling
        );
        assert!(sm.is_active());
        assert_eq!(
            sm.on_tick(130, false, false, 60, true),
            TickDecision::ContinueSettling
        );
        // Nueva rueda durante asentamiento reactiva el gesto.
        assert_eq!(
            sm.on_wheel(
                140,
                WheelSample {
                    delta: 120,
                    x: 300,
                    y: 300,
                },
                true,
            ),
            WheelDecision::Continue { delta: 120 }
        );
        assert_eq!(sm.phase(), GesturePhase::Active);

        // Soltar con movimiento pendiente y superar deadline cierra limpiamente.
        assert_eq!(
            sm.on_tick(150, false, false, 40, true),
            TickDecision::ContinueSettling
        );
        assert_eq!(
            sm.on_tick(190, false, false, 40, true),
            TickDecision::EndTriggerReleased
        );
        assert_eq!(sm.phase(), GesturePhase::Idle);

        // Escape durante asentamiento aborta de inmediato.
        sm.on_wheel(
            200,
            WheelSample {
                delta: 120,
                x: 300,
                y: 300,
            },
            true,
        );
        assert_eq!(
            sm.on_trigger_released_at(210, 60),
            TriggerReleaseDecision::StartSettling
        );
        assert_eq!(
            sm.on_tick(220, false, true, 60, true),
            TickDecision::CancelEscape
        );
        assert_eq!(sm.phase(), GesturePhase::Idle);
    }

    #[test]
    fn external_cancel_transitions_only_when_active() {
        let mut sm = GestureStateMachine::new(250);
        assert!(!sm.on_external_cancel());

        sm.on_wheel(
            10,
            WheelSample {
                delta: 120,
                x: 100,
                y: 100,
            },
            true,
        );
        assert!(sm.on_external_cancel());
        assert!(!sm.is_active());
        assert!(!sm.on_external_cancel());
    }
}
