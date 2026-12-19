use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GetAncestor, GetClientRect, GetCursorPos, WindowFromPoint,
};

use super::WinError;
use crate::platform::{Point2i, Rect2i};

/// Métricas físicas y DPI del monitor donde se encuentra el cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorMetrics {
    pub monitor_rect: Rect2i,
    pub work_rect: Rect2i,
    pub dpi_x: u32,
    pub dpi_y: u32,
}

impl MonitorMetrics {
    /// Factor de escala relativo a 96 DPI (p. ej. `1.5` al 150%).
    pub fn scale_factor(&self) -> f32 {
        (self.dpi_x as f32 / 96.0).max(0.5)
    }
}

/// Activa el modo `PerMonitorV2` para evitar virtualización de coordenadas en pantallas HiDPI.
pub fn enable_per_monitor_v2() -> Result<(), WinError> {
    // SAFETY: `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2` es una constante válida de Win32.
    let ok = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    if ok != 0 {
        return Ok(());
    }

    let err = WinError::last("SetProcessDpiAwarenessContext");
    // `ERROR_ACCESS_DENIED` indica que el proceso ya tiene DPI awareness fijado (p. ej. vía manifest).
    if err.code == ERROR_ACCESS_DENIED {
        return Ok(());
    }
    Err(err)
}

/// Obtiene la posición actual del cursor en píxeles físicos del escritorio virtual.
pub fn cursor_position() -> Result<Point2i, WinError> {
    let mut pt = POINT { x: 0, y: 0 };
    // SAFETY: `pt` es un puntero válido y correctamente alineado a `POINT`.
    let ok = unsafe { GetCursorPos(&mut pt) };
    if ok == 0 {
        return Err(WinError::last("GetCursorPos"));
    }
    Ok(Point2i::new(pt.x, pt.y))
}

/// Consulta los límites y el DPI efectivo del monitor que contiene `pt`.
pub fn monitor_metrics_at(pt: Point2i) -> Result<MonitorMetrics, WinError> {
    let win_pt = POINT { x: pt.x, y: pt.y };
    // SAFETY: `MonitorFromPoint` acepta cualquier coordenada 2D y bandera válida.
    let hmon = unsafe { MonitorFromPoint(win_pt, MONITOR_DEFAULTTONEAREST) };
    if hmon.is_null() {
        return Err(WinError::last("MonitorFromPoint"));
    }

    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        rcMonitor: RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        },
        rcWork: RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        },
        dwFlags: 0,
    };

    // SAFETY: `info.cbSize` está inicializado al tamaño exacto de `MONITORINFO` y `hmon` no es nulo.
    let ok = unsafe { GetMonitorInfoW(hmon, &mut info) };
    if ok == 0 {
        return Err(WinError::last("GetMonitorInfoW"));
    }

    let mut dpi_x = 96u32;
    let mut dpi_y = 96u32;
    // SAFETY: `hmon` es válido y los punteros de salida apuntan a variables mutables válidas.
    let hr = unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
    if hr < 0 {
        // Fallback conservador a 96 DPI si la consulta falla.
        dpi_x = 96;
        dpi_y = 96;
    }

    Ok(MonitorMetrics {
        monitor_rect: rect_from_win(info.rcMonitor),
        work_rect: rect_from_win(info.rcWork),
        dpi_x,
        dpi_y,
    })
}

/// Devuelve el área cliente en coordenadas de pantalla de la ventana raíz situada bajo `pt`,
/// intersectada con el monitor activo para evitar coordenadas fuera de pantalla y tamaños colapsados.
pub fn target_client_rect_at(pt: Point2i, metrics: Option<MonitorMetrics>) -> Option<Rect2i> {
    let win_pt = POINT { x: pt.x, y: pt.y };
    // SAFETY: `WindowFromPoint` acepta cualquier coordenada 2D y devuelve un HWND o nulo.
    let hwnd = unsafe { WindowFromPoint(win_pt) };
    if hwnd.is_null() {
        return None;
    }

    // SAFETY: `hwnd` no es nulo y `GA_ROOT` normaliza controles hijos a la ventana principal.
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    let target = if root.is_null() { hwnd } else { root };

    let mut client = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: `target` no es nulo y `client` es un puntero válido a `RECT`.
    if unsafe { GetClientRect(target, &mut client) } == 0 {
        return None;
    }

    let mut top_left = POINT {
        x: client.left,
        y: client.top,
    };
    let mut bottom_right = POINT {
        x: client.right,
        y: client.bottom,
    };

    // SAFETY: `target` es válido y ambos punteros `POINT` son válidos.
    let ok_tl = unsafe { ClientToScreen(target, &mut top_left) };
    let ok_br = unsafe { ClientToScreen(target, &mut bottom_right) };
    if ok_tl == 0 || ok_br == 0 {
        return None;
    }

    let mut rect = Rect2i::new(top_left.x, top_left.y, bottom_right.x, bottom_right.y);
    if let Some(m) = metrics {
        rect = rect.intersect(m.monitor_rect)?;
    }

    let scale = metrics.map_or(1.0, |m| m.scale_factor());
    let min_dim = (160.0 * scale).round() as i32;
    if rect.width() >= min_dim && rect.height() >= min_dim {
        Some(rect)
    } else {
        None
    }
}

const fn rect_from_win(r: RECT) -> Rect2i {
    Rect2i::new(r.left, r.top, r.right, r.bottom)
}
