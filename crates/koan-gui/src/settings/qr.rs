//! A link as a QR code: the engine's code, as every app draws it, drawn by
//! koan-kit's `QrCode`.

use koan_kit::app::*;

use crate::components::QrCode;

#[derive(Clone)]
pub struct Code(QrCode);

impl Code {
    /// The engine's code for `text`.
    pub fn new(text: &str) -> Option<Code> {
        let code = koan_runtime::qr_code(text.to_owned())?;
        Some(Code(QrCode::new(&code.dark, code.width as usize)))
    }

    /// How wide a code is drawn, in points at 100 %.
    pub const SIDE: f32 = QrCode::SIDE;

    /// The code drawn `side` across, its light border included.
    pub fn element(&self, side: Pixels) -> impl IntoElement + use<> {
        self.0.element(side)
    }
}
