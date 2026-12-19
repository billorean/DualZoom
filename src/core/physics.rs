/// Punto 2D en coordenadas enteras (píxeles físicos de pantalla o unidades HIMETRIC).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Point2i {
    pub x: i32,
    pub y: i32,
}

impl Point2i {
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

/// Rectángulo 2D definido por bordes inclusivo/exclusivo al estilo Win32.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect2i {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect2i {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub const fn width(&self) -> i32 {
        self.right - self.left
    }

    pub const fn height(&self) -> i32 {
        self.bottom - self.top
    }

    /// Calcula la intersección de dos rectángulos. Devuelve `None` si no se solapan.
    pub const fn intersect(&self, other: Self) -> Option<Self> {
        let left = if self.left > other.left {
            self.left
        } else {
            other.left
        };
        let top = if self.top > other.top {
            self.top
        } else {
            other.top
        };
        let right = if self.right < other.right {
            self.right
        } else {
            other.right
        };
        let bottom = if self.bottom < other.bottom {
            self.bottom
        } else {
            other.bottom
        };
        if right > left && bottom > top {
            Some(Self::new(left, top, right, bottom))
        } else {
            None
        }
    }

    /// Restringe un punto dentro del rectángulo aplicando un margen interno.
    pub fn clamp_point(&self, pt: Point2i, margin: i32) -> Point2i {
        let min_x = self.left.saturating_add(margin);
        let max_x = self.right.saturating_sub(margin);
        let min_y = self.top.saturating_add(margin);
        let max_y = self.bottom.saturating_sub(margin);

        let x = if min_x <= max_x {
            pt.x.clamp(min_x, max_x)
        } else {
            self.left + self.width() / 2
        };
        let y = if min_y <= max_y {
            pt.y.clamp(min_y, max_y)
        } else {
            self.top + self.height() / 2
        };

        Point2i::new(x, y)
    }
}

/// Calcula dos puntos de contacto simétricos alrededor de `center` sobre la diagonal a 45°
/// (con semidistancia `half_span` por eje) garantizando que ambos permanezcan dentro de `bounds`.
pub fn symmetric_clamped_pair(
    center: Point2i,
    half_span: i32,
    bounds: Rect2i,
    margin: i32,
) -> (Point2i, Point2i) {
    let clamped_center = bounds.clamp_point(center, margin);
    let max_left = clamped_center.x - (bounds.left + margin);
    let max_right = (bounds.right - margin) - clamped_center.x;
    let max_top = clamped_center.y - (bounds.top + margin);
    let max_bottom = (bounds.bottom - margin) - clamped_center.y;

    let max_dx = max_left.min(max_right).max(0);
    let max_dy = max_top.min(max_bottom).max(0);
    let effective = half_span.max(1).min(max_dx).min(max_dy);

    // Si el cursor está junto a un borde, desplaza el centro hacia el interior para preservar
    // la relación de distancias del gesto sin deformar el factor de escala.
    if effective < half_span {
        let avail_x = ((bounds.width() - 2 * margin) / 2).max(1);
        let avail_y = ((bounds.height() - 2 * margin) / 2).max(1);
        let span = half_span.max(1).min(avail_x).min(avail_y);
        let shifted_center = bounds.clamp_point(center, margin + span);
        return (
            Point2i::new(shifted_center.x - span, shifted_center.y - span),
            Point2i::new(shifted_center.x + span, shifted_center.y + span),
        );
    }

    (
        Point2i::new(clamped_center.x - effective, clamped_center.y - effective),
        Point2i::new(clamped_center.x + effective, clamped_center.y + effective),
    )
}

/// Paso logarítmico base por muesca estándar (`WHEEL_DELTA = 120`) con `sensitivity = 1.0`.
/// `exp(0.20) ≈ 1.221x` por muesca al acercar y `exp(-0.20) ≈ 0.819x` al alejar (simétrico).
const BASE_LOG_STEP_PER_NOTCH: f32 = 0.20;
const WHEEL_DELTA_STANDARD: f32 = 120.0;
const SNAP_EPSILON: f32 = 1e-4;
/// Distancia logarítmica mínima pendiente para considerar que aún hay movimiento útil al soltar.
const PENDING_MOTION_EPSILON: f32 = 0.005;

/// Parámetros de física configurables del gesto de zoom.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhysicsParams {
    /// Multiplicador de intensidad por muesca (rango seguro `0.1..=5.0`, defecto `1.0`).
    pub sensitivity: f32,
    /// Tiempo aproximado de suavizado exponencial en milisegundos (`0..=500`, defecto `80`).
    /// En `t = smoothing_ms` se alcanza ~95% del desplazamiento objetivo (`1 - e^-3`).
    pub smoothing_ms: u32,
    /// Invierte la dirección del zoom respecto al giro de rueda.
    pub invert_zoom: bool,
}

impl Default for PhysicsParams {
    fn default() -> Self {
        Self {
            sensitivity: 1.0,
            smoothing_ms: 80,
            invert_zoom: false,
        }
    }
}

impl PhysicsParams {
    pub fn sanitized(self) -> Self {
        let sensitivity = if self.sensitivity.is_finite() {
            self.sensitivity.clamp(0.1, 5.0)
        } else {
            1.0
        };
        Self {
            sensitivity,
            smoothing_ms: self.smoothing_ms.min(500),
            invert_zoom: self.invert_zoom,
        }
    }
}

/// Límites geométricos de la superficie de inyección (en píxeles físicos o HIMETRIC).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceGeometry {
    pub center: Point2i,
    pub bounds: Rect2i,
    pub margin: i32,
    pub base_span: f32,
    pub min_span: f32,
    pub max_span: f32,
    /// Desplazamiento mínimo de `span` por segmento para garantizar que el SO/navegador
    /// reconozca un pellizco y nunca sintetice un toque/clic al levantar los contactos.
    pub touch_slop_span: i32,
}

impl SurfaceGeometry {
    /// Construye geometría escalada por DPI para pantalla táctil sintética (`PT_TOUCH`).
    pub fn for_touch(anchor: Point2i, bounds: Rect2i, dpi_scale: f32) -> Self {
        let scale = dpi_scale.clamp(0.5, 4.0);
        let margin = (8.0 * scale).round() as i32;
        let max_half = ((bounds.width().min(bounds.height()) / 2) - margin).max(20) as f32;

        let max_span = (280.0 * scale).min(max_half).max(20.0);
        let min_span = (28.0 * scale).min(max_span * 0.35).max(8.0);
        let base_span = (130.0 * scale)
            .min(max_span * 0.55)
            .clamp(min_span + 6.0, (max_span - 6.0).max(min_span + 6.0))
            .min(max_span);
        let max_slop = ((max_span - base_span).min(base_span - min_span) * 0.5).max(4.0);
        let touch_slop_span = (7.0 * scale).round().max(6.0).min(max_slop).round() as i32;

        Self {
            center: anchor,
            bounds,
            margin,
            base_span,
            min_span,
            max_span,
            touch_slop_span,
        }
    }

    /// Construye geometría en unidades HIMETRIC para Precision Touchpad sintético (`PT_TOUCHPAD`).
    pub fn for_touchpad(center: Point2i, bounds: Rect2i) -> Self {
        Self {
            center,
            bounds,
            margin: 200,
            base_span: 1350.0,
            min_span: 450.0,
            max_span: 2700.0,
            touch_slop_span: 0,
        }
    }
}

/// Acción de bajo nivel que el hilo *worker* debe ejecutar sobre el `PinchInjector`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhysicsAction {
    /// No hubo cambio efectivo de coordenadas en este frame.
    NoChange,
    /// Actualizar la posición de los dos contactos activos (`POINTER_FLAG_UPDATE`).
    Update(Point2i, Point2i),
    /// Fase 1 de re-pinch: liberar contactos al alcanzar el límite geométrico (`POINTER_FLAG_UP`).
    /// El siguiente frame emitirá `RepinchBegin` en el radio base, evitando colisiones de timestamp.
    RepinchEnd(Point2i, Point2i),
    /// Fase 2 de re-pinch: iniciar un nuevo par centrado en `base_span` (`POINTER_FLAG_DOWN`).
    RepinchBegin(Point2i, Point2i),
}

/// Motor matemático de interpolación exponencial y *re-pinch* continuo para gestos de pellizco.
///
/// Modela el zoom en espacio logarítmico (`r = base_span * exp(log_scale - origin_log)`) para que
/// cada muesca produzca exactamente el mismo porcentaje de ampliación o reducción, y realiza
/// re-centrado automático en dos frames cuando los contactos virtuales alcanzan los límites.
#[derive(Debug, Clone)]
pub struct PinchPhysics {
    params: PhysicsParams,
    geometry: SurfaceGeometry,
    current_log: f32,
    target_log: f32,
    segment_origin_log: f32,
    min_segment_log: f32,
    max_segment_log: f32,
    min_repinch_remaining_log: f32,
    base_span_i32: i32,
    last_sent_span: i32,
    segment_peak_span_delta: i32,
    last_pair: (Point2i, Point2i),
    repinch_pending_begin: bool,
}

impl PinchPhysics {
    pub fn new(geometry: SurfaceGeometry, params: PhysicsParams) -> Self {
        let params = params.sanitized();
        let initial_span = geometry.base_span.round() as i32;
        let initial_pair = symmetric_clamped_pair(
            geometry.center,
            initial_span,
            geometry.bounds,
            geometry.margin,
        );

        let min_segment_log = (geometry.min_span / geometry.base_span).max(0.05).ln();
        let max_segment_log = (geometry.max_span / geometry.base_span).max(1.05).ln();
        let min_repinch_remaining_log = if geometry.touch_slop_span > 0 {
            let slop_ratio = ((geometry.touch_slop_span as f32 + 1.5)
                / geometry.base_span.max(1.0))
            .clamp(0.0, 0.5);
            (-(1.0 - slop_ratio).ln()).max(0.04)
        } else {
            0.04
        };

        Self {
            params,
            geometry,
            current_log: 0.0,
            target_log: 0.0,
            segment_origin_log: 0.0,
            min_segment_log,
            max_segment_log,
            min_repinch_remaining_log,
            base_span_i32: initial_span,
            last_sent_span: initial_span,
            segment_peak_span_delta: 0,
            last_pair: initial_pair,
            repinch_pending_begin: false,
        }
    }

    /// Par de puntos inicial para `injector.begin(...)`.
    pub const fn current_pair(&self) -> (Point2i, Point2i) {
        self.last_pair
    }

    /// Indica si los contactos fueron liberados temporalmente esperando el `RepinchBegin`.
    pub const fn is_waiting_repinch_begin(&self) -> bool {
        self.repinch_pending_begin
    }

    /// Indica si el segmento actual superó el umbral *touch-slop* (seguro para emitir `UP` normal
    /// sin riesgo de que el navegador sintetice un clic/tap).
    pub const fn has_exceeded_touch_slop(&self) -> bool {
        self.segment_peak_span_delta >= self.geometry.touch_slop_span
    }

    /// Indica si queda desplazamiento interpolado pendiente significativo en el segmento actual.
    pub fn has_pending_motion(&self) -> bool {
        !self.repinch_pending_begin
            && (self.target_log - self.current_log).abs() >= PENDING_MOTION_EPSILON
    }

    /// Acumula una muesca (o delta fraccional `< 120` en ruedas de alta resolución).
    pub fn apply_wheel_delta(&mut self, delta: i16) {
        if delta == 0 {
            return;
        }
        let sign = if self.params.invert_zoom { -1.0 } else { 1.0 };
        let notches = (delta as f32 / WHEEL_DELTA_STANDARD) * sign;
        self.target_log += notches * BASE_LOG_STEP_PER_NOTCH * self.params.sensitivity;
    }

    /// Avanza la simulación un paso de `dt_ms` milisegundos permitiendo *re-pinch* automático.
    pub fn step(&mut self, dt_ms: f32) -> PhysicsAction {
        self.step_with_options(dt_ms, true)
    }

    /// Avanza la simulación un paso de `dt_ms` milisegundos. Durante la fase de asentamiento
    /// (`allow_repinch = false`) se detiene limpiamente en el borde del segmento sin reabrir dedos.
    pub fn step_with_options(&mut self, dt_ms: f32, allow_repinch: bool) -> PhysicsAction {
        if self.repinch_pending_begin {
            // Si el usuario dejó de desplazarse, revirtió o ya soltó el disparador, no abrir
            // un nuevo segmento innecesario que pudiera provocar un tap fantasma.
            if !allow_repinch
                || (self.target_log - self.current_log).abs() < self.min_repinch_remaining_log
            {
                self.target_log = self.current_log;
                return PhysicsAction::NoChange;
            }
            self.repinch_pending_begin = false;
            self.segment_origin_log = self.current_log;
            self.segment_peak_span_delta = 0;
            let span = self.base_span_i32;
            let pair = symmetric_clamped_pair(
                self.geometry.center,
                span,
                self.geometry.bounds,
                self.geometry.margin,
            );
            self.last_sent_span = span;
            self.last_pair = pair;
            return PhysicsAction::RepinchBegin(pair.0, pair.1);
        }

        let remaining = self.target_log - self.current_log;
        if remaining.abs() < SNAP_EPSILON {
            self.current_log = self.target_log;
            return PhysicsAction::NoChange;
        }

        let next_log = if self.params.smoothing_ms == 0 {
            self.target_log
        } else {
            let dt = dt_ms.clamp(0.5, 50.0);
            let tau = (self.params.smoothing_ms as f32 / 3.0).max(1.0);
            let alpha = 1.0 - (-dt / tau).exp();
            let candidate = self.current_log + remaining * alpha;
            if (self.target_log - candidate).abs() < SNAP_EPSILON {
                self.target_log
            } else {
                candidate
            }
        };

        let rel_log = next_log - self.segment_origin_log;
        let hit_high = rel_log >= self.max_segment_log && remaining > SNAP_EPSILON;
        let hit_low = rel_log <= self.min_segment_log && remaining < -SNAP_EPSILON;

        if hit_high || hit_low {
            let clamped_rel = rel_log.clamp(self.min_segment_log, self.max_segment_log);
            let edge_log = self.segment_origin_log + clamped_rel;
            let remaining_beyond_edge = (self.target_log - edge_log).abs();

            let edge_span = (self.geometry.base_span * clamped_rel.exp())
                .clamp(self.geometry.min_span, self.geometry.max_span)
                .round() as i32;
            let edge_pair = symmetric_clamped_pair(
                self.geometry.center,
                edge_span,
                self.geometry.bounds,
                self.geometry.margin,
            );
            self.current_log = edge_log;
            self.segment_peak_span_delta = self
                .segment_peak_span_delta
                .max((edge_span - self.base_span_i32).abs());
            self.last_pair = edge_pair;

            // Solo dispara re-pinch si realmente queda recorrido relevante más allá del límite
            // y estamos aún con el disparador activo.
            if allow_repinch && remaining_beyond_edge >= self.min_repinch_remaining_log {
                self.last_sent_span = edge_span;
                self.repinch_pending_begin = true;
                return PhysicsAction::RepinchEnd(edge_pair.0, edge_pair.1);
            }

            // Durante un gesto activo (`allow_repinch == true`), preservamos `self.target_log`
            // para que muescas sucesivas con baja sensibilidad o micro-deltas acumulen excedente
            // hasta superar `min_repinch_remaining_log` en lugar de quedar bloqueadas en el borde.
            if !allow_repinch {
                self.target_log = edge_log;
            }
            if edge_span == self.last_sent_span {
                return PhysicsAction::NoChange;
            }
            self.last_sent_span = edge_span;
            return PhysicsAction::Update(edge_pair.0, edge_pair.1);
        }

        self.current_log = next_log;
        let span = (self.geometry.base_span * rel_log.exp())
            .clamp(self.geometry.min_span, self.geometry.max_span)
            .round() as i32;

        self.segment_peak_span_delta = self
            .segment_peak_span_delta
            .max((span - self.base_span_i32).abs());

        if span == self.last_sent_span {
            return PhysicsAction::NoChange;
        }

        self.last_sent_span = span;
        let pair = symmetric_clamped_pair(
            self.geometry.center,
            span,
            self.geometry.bounds,
            self.geometry.margin,
        );
        self.last_pair = pair;
        PhysicsAction::Update(pair.0, pair.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_touch_geometry() -> SurfaceGeometry {
        SurfaceGeometry::for_touch(Point2i::new(960, 540), Rect2i::new(0, 0, 1920, 1080), 1.0)
    }

    #[test]
    fn symmetric_pair_centered_in_bounds() {
        let bounds = Rect2i::new(0, 0, 1920, 1080);
        let (p1, p2) = symmetric_clamped_pair(Point2i::new(960, 540), 60, bounds, 8);
        assert_eq!(p1, Point2i::new(900, 480));
        assert_eq!(p2, Point2i::new(1020, 600));
    }

    #[test]
    fn symmetric_pair_shifts_cleanly_near_corner() {
        let bounds = Rect2i::new(0, 0, 1920, 1080);
        let (p1, p2) = symmetric_clamped_pair(Point2i::new(10, 10), 50, bounds, 8);
        assert!(p1.x >= bounds.left + 8 && p1.y >= bounds.top + 8);
        assert!(p2.x <= bounds.right - 8 && p2.y <= bounds.bottom - 8);
        assert_eq!(p2.x - p1.x, 100);
        assert_eq!(p2.y - p1.y, 100);
    }

    #[test]
    fn symmetric_pair_supports_negative_multimonitor_coords() {
        let bounds = Rect2i::new(-1920, 0, 0, 1080);
        let (p1, p2) = symmetric_clamped_pair(Point2i::new(-960, 540), 40, bounds, 8);
        assert_eq!(p1, Point2i::new(-1000, 500));
        assert_eq!(p2, Point2i::new(-920, 580));
    }

    #[test]
    fn exponential_zoom_in_and_out_returns_to_exact_origin() {
        let mut phys = PinchPhysics::new(
            default_touch_geometry(),
            PhysicsParams {
                sensitivity: 1.0,
                smoothing_ms: 0,
                invert_zoom: false,
            },
        );
        let start = phys.current_pair();

        // +2 muescas (acercar) y luego -2 muescas (alejar) deben volver exactamente al inicio.
        phys.apply_wheel_delta(240);
        match phys.step(8.0) {
            PhysicsAction::Update(p1, p2) => assert!(p2.x - p1.x > start.1.x - start.0.x),
            other => panic!("esperaba Update al acercar, obtuve {other:?}"),
        }

        phys.apply_wheel_delta(-240);
        match phys.step(8.0) {
            PhysicsAction::Update(p1, p2) => assert_eq!((p1, p2), start),
            other => panic!("esperaba volver exactamente al inicio, obtuve {other:?}"),
        }
    }

    #[test]
    fn smoothing_converges_monotonically_without_overshoot() {
        let mut phys = PinchPhysics::new(
            default_touch_geometry(),
            PhysicsParams {
                sensitivity: 1.0,
                smoothing_ms: 80,
                invert_zoom: false,
            },
        );
        phys.apply_wheel_delta(120);

        let mut prev_width = phys.current_pair().1.x - phys.current_pair().0.x;
        let mut updates = 0;
        for _ in 0..40 {
            if let PhysicsAction::Update(p1, p2) = phys.step(8.0) {
                let w = p2.x - p1.x;
                assert!(w >= prev_width, "no debe retroceder durante zoom IN");
                prev_width = w;
                updates += 1;
            }
        }
        assert!(
            updates >= 3,
            "debe emitir varios frames suaves, no un salto único"
        );
        assert_eq!(phys.step(8.0), PhysicsAction::NoChange);
    }

    #[test]
    fn fractional_high_res_wheel_deltas_accumulate_cleanly() {
        let mut phys = PinchPhysics::new(
            default_touch_geometry(),
            PhysicsParams {
                sensitivity: 1.0,
                smoothing_ms: 0,
                invert_zoom: false,
            },
        );
        let start_w = phys.current_pair().1.x - phys.current_pair().0.x;
        // 4 micro-deltas de 30 equivalen a 1 muesca estándar de 120.
        for _ in 0..4 {
            phys.apply_wheel_delta(30);
        }
        let action = phys.step(8.0);
        match action {
            PhysicsAction::Update(p1, p2) => assert!(p2.x - p1.x > start_w),
            other => panic!("esperaba Update tras micro-deltas acumulados, obtuve {other:?}"),
        }
    }

    #[test]
    fn invert_zoom_reverses_direction() {
        let mut phys = PinchPhysics::new(
            default_touch_geometry(),
            PhysicsParams {
                sensitivity: 1.0,
                smoothing_ms: 0,
                invert_zoom: true,
            },
        );
        let start_w = phys.current_pair().1.x - phys.current_pair().0.x;
        phys.apply_wheel_delta(120);
        match phys.step(8.0) {
            PhysicsAction::Update(p1, p2) => assert!(p2.x - p1.x < start_w),
            other => panic!("con invert_zoom=true, rueda positiva debe alejar: {other:?}"),
        }
    }

    #[test]
    fn continuous_zoom_triggers_two_phase_repinch_and_stays_in_bounds() {
        let geom =
            SurfaceGeometry::for_touch(Point2i::new(150, 150), Rect2i::new(0, 0, 300, 300), 1.0);
        let mut phys = PinchPhysics::new(
            geom,
            PhysicsParams {
                sensitivity: 1.5,
                smoothing_ms: 40,
                invert_zoom: false,
            },
        );

        // 10 muescas rápidas superan con holgura el límite de una ventana de 300x300.
        for _ in 0..10 {
            phys.apply_wheel_delta(120);
        }

        let mut repinch_ends = 0;
        let mut repinch_begins = 0;
        for _ in 0..80 {
            match phys.step(8.0) {
                PhysicsAction::NoChange => {}
                PhysicsAction::Update(p1, p2) => {
                    assert!(p1.x >= geom.bounds.left + geom.margin);
                    assert!(p2.x <= geom.bounds.right - geom.margin);
                    assert!(p1.y >= geom.bounds.top + geom.margin);
                    assert!(p2.y <= geom.bounds.bottom - geom.margin);
                }
                PhysicsAction::RepinchEnd(p1, p2) => {
                    assert!(phys.is_waiting_repinch_begin());
                    assert!(p1.x >= geom.bounds.left + geom.margin);
                    assert!(p2.x <= geom.bounds.right - geom.margin);
                    repinch_ends += 1;
                }
                PhysicsAction::RepinchBegin(p1, p2) => {
                    assert!(!phys.is_waiting_repinch_begin());
                    assert_eq!(repinch_ends, repinch_begins + 1);
                    assert!(p2.x > p1.x);
                    repinch_begins += 1;
                }
            }
        }
        assert!(
            repinch_ends >= 1,
            "debe disparar al menos un re-pinch continuo"
        );
        assert_eq!(
            repinch_ends, repinch_begins,
            "cada RepinchEnd debe ir seguido de RepinchBegin"
        );
    }

    #[test]
    fn dpi_scaling_scales_touch_spans_proportionally() {
        let g100 =
            SurfaceGeometry::for_touch(Point2i::new(960, 540), Rect2i::new(0, 0, 1920, 1080), 1.0);
        let g150 =
            SurfaceGeometry::for_touch(Point2i::new(1440, 900), Rect2i::new(0, 0, 2880, 1800), 1.5);
        assert!((g150.base_span / g100.base_span - 1.5).abs() < 0.05);
        assert!((g150.min_span / g100.min_span - 1.5).abs() < 0.05);
        assert!((g150.max_span / g100.max_span - 1.5).abs() < 0.05);
    }

    #[test]
    fn no_repinch_when_remaining_tail_beyond_limit_is_tiny() {
        let geom = default_touch_geometry();
        let mut phys = PinchPhysics::new(
            geom,
            PhysicsParams {
                sensitivity: 1.0,
                smoothing_ms: 0,
                invert_zoom: false,
            },
        );
        // Supera el límite máximo por una fracción menor a MIN_REPINCH_REMAINING_LOG.
        phys.target_log = phys.max_segment_log + 0.02;
        let action = phys.step(8.0);
        assert!(
            !matches!(action, PhysicsAction::RepinchEnd(_, _)),
            "no debe abrir re-pinch por un residuo mínimo que causaría tap fantasma"
        );
        assert!(!phys.is_waiting_repinch_begin());
    }

    #[test]
    fn touch_slop_guard_detects_short_vs_valid_pinch() {
        let mut phys = PinchPhysics::new(
            default_touch_geometry(),
            PhysicsParams {
                sensitivity: 1.0,
                smoothing_ms: 80,
                invert_zoom: false,
            },
        );
        // Desplazamiento mínimo (< touch_slop): debe reportar false para forzar CANCEL en vez de UP.
        phys.apply_wheel_delta(30);
        let _ = phys.step(8.0);
        assert!(!phys.has_exceeded_touch_slop());

        // Muesca completa interpolada supera el umbral touch-slop.
        phys.apply_wheel_delta(120);
        for _ in 0..15 {
            let _ = phys.step(8.0);
        }
        assert!(phys.has_exceeded_touch_slop());
    }

    #[test]
    fn rect_intersect_handles_overlap_and_disjoint() {
        let mon = Rect2i::new(0, 0, 1920, 1080);
        let partial = Rect2i::new(1500, 100, 2200, 900);
        assert_eq!(
            mon.intersect(partial),
            Some(Rect2i::new(1500, 100, 1920, 900))
        );

        let outside = Rect2i::new(2000, 0, 2500, 800);
        assert_eq!(mon.intersect(outside), None);

        let neg_mon = Rect2i::new(-1920, 0, 0, 1080);
        let crossing = Rect2i::new(-500, 200, 500, 800);
        assert_eq!(
            neg_mon.intersect(crossing),
            Some(Rect2i::new(-500, 200, 0, 800))
        );
    }

    #[test]
    fn low_sensitivity_single_notch_exceeds_touch_slop_in_both_directions() {
        for scale in [1.0f32, 1.5f32] {
            let w = (1920.0 * scale) as i32;
            let h = (1080.0 * scale) as i32;
            let geom = SurfaceGeometry::for_touch(
                Point2i::new(w / 2, h / 2),
                Rect2i::new(0, 0, w, h),
                scale,
            );
            for sens in [0.3f32, 0.5f32] {
                for delta in [120i16, -120i16] {
                    let mut phys = PinchPhysics::new(
                        geom,
                        PhysicsParams {
                            sensitivity: sens,
                            smoothing_ms: 80,
                            invert_zoom: false,
                        },
                    );
                    phys.apply_wheel_delta(delta);
                    for _ in 0..30 {
                        let _ = phys.step(8.0);
                    }
                    assert!(
                        phys.has_exceeded_touch_slop(),
                        "scale={scale}, sens={sens}, delta={delta} debe superar touch_slop={}",
                        geom.touch_slop_span
                    );
                }
            }
        }
    }

    #[test]
    fn touchpad_geometry_has_zero_touch_slop_and_dynamic_repinch_exceeds_touch_slop() {
        let tp_geom = SurfaceGeometry::for_touchpad(
            Point2i::new(5000, 3000),
            Rect2i::new(0, 0, 10_000, 6000),
        );
        assert_eq!(tp_geom.touch_slop_span, 0);

        let touch_geom = default_touch_geometry();
        let mut phys = PinchPhysics::new(
            touch_geom,
            PhysicsParams {
                sensitivity: 1.0,
                smoothing_ms: 0,
                invert_zoom: false,
            },
        );
        phys.target_log = phys.max_segment_log + phys.min_repinch_remaining_log + 0.005;
        let first = phys.step(8.0);
        assert!(matches!(first, PhysicsAction::RepinchEnd(_, _)));
        let second = phys.step(8.0);
        assert!(matches!(second, PhysicsAction::RepinchBegin(_, _)));
        let _ = phys.step(8.0);
        assert!(phys.has_exceeded_touch_slop());
    }

    #[test]
    fn step_without_repinch_stops_cleanly_at_segment_edge() {
        let geom =
            SurfaceGeometry::for_touch(Point2i::new(150, 150), Rect2i::new(0, 0, 300, 300), 1.0);
        let mut phys = PinchPhysics::new(
            geom,
            PhysicsParams {
                sensitivity: 2.0,
                smoothing_ms: 40,
                invert_zoom: false,
            },
        );
        phys.apply_wheel_delta(600);
        for _ in 0..40 {
            let action = phys.step_with_options(8.0, false);
            assert!(
                !matches!(action, PhysicsAction::RepinchEnd(_, _)),
                "no debe iniciar re-pinch durante el asentamiento"
            );
        }
        assert!(!phys.is_waiting_repinch_begin());
        assert!(!phys.has_pending_motion());
    }

    #[test]
    fn micro_deltas_at_low_sensitivity_accumulate_and_trigger_repinch() {
        let geom = default_touch_geometry();
        let mut phys = PinchPhysics::new(
            geom,
            PhysicsParams {
                sensitivity: 0.1,
                smoothing_ms: 0,
                invert_zoom: false,
            },
        );

        // Posicionamos justo antes del borde superior y enviamos micro-deltas (< min_repinch_remaining_log).
        phys.current_log = phys.max_segment_log - 0.005;
        phys.target_log = phys.current_log;

        let mut saw_repinch_end = false;
        let mut saw_repinch_begin = false;
        for _ in 0..80 {
            phys.apply_wheel_delta(20);
            match phys.step(8.0) {
                PhysicsAction::RepinchEnd(_, _) => {
                    saw_repinch_end = true;
                }
                PhysicsAction::RepinchBegin(_, _) => {
                    saw_repinch_begin = true;
                    break;
                }
                _ => {}
            }
        }
        assert!(
            saw_repinch_end && saw_repinch_begin,
            "los micro-deltas con sensitivity=0.1 deben acumularse y disparar re-pinch"
        );
    }
}
