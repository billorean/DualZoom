use std::fmt;

pub use crate::core::physics::{Point2i, Rect2i};

#[cfg(target_os = "windows")]
pub mod windows;

/// Motor de inyección sintética utilizado en la plataforma.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinchBackend {
    /// Pantalla táctil sintética (`PT_TOUCH`, Win10 1809+ / Win11).
    Touch,
    /// Panel táctil de precisión sintético (`PT_TOUCHPAD`, Win11 24H2+).
    Touchpad,
}

impl fmt::Display for PinchBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Touch => f.write_str("PT_TOUCH (CreateSyntheticPointerDevice)"),
            Self::Touchpad => f.write_str("PT_TOUCHPAD (CreateSyntheticPointerDevice2)"),
        }
    }
}

/// Contrato mínimo para inyectores de gestos de dos dedos.
pub trait PinchInjector {
    type Error: std::error::Error;

    fn backend(&self) -> PinchBackend;
    fn is_active(&self) -> bool;
    fn begin(&mut self, p1: Point2i, p2: Point2i) -> Result<(), Self::Error>;
    fn update(&mut self, p1: Point2i, p2: Point2i) -> Result<(), Self::Error>;
    fn end(&mut self, p1: Point2i, p2: Point2i) -> Result<(), Self::Error>;
    fn cancel(&mut self);
}
