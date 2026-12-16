//! kōan's design system for GPUI: the theme (tokens, type roles, Geist Mono,
//! the icon set, the accent, the wash) and the components every page is
//! built from. It knows nothing of the engine or of kōan's data, so it is
//! built and tested alone; `cargo run -p koan-kit` opens the storybook, which
//! shows every component.
//! The design is `docs/design/koan-kit.md`.

pub mod app;
pub mod components;
pub mod format;
pub mod menu_bar;
pub mod storybook;
pub mod theme;
pub mod update;

/// GPUI past the components, for what koan-kit does not cover: each name a
/// page takes from here is counted by `mise run gui:theme-leaks`, with a comment
/// saying why.
pub mod raw {
    pub use crate::app::platform::application;
    pub use gpui::*;
    pub use gpui_platform as platform;
}

/// A window's capture with its channels in the order image files keep them.
/// GPUI captures in BGRA, as the renderer draws.
pub fn rgba(capture: gpui::BgraImage) -> image::RgbaImage {
    let size = capture.size();
    let (width, height) = (size.width.0 as u32, size.height.0 as u32);
    let mut pixels = capture.into_bytes();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    image::RgbaImage::from_raw(width, height, pixels).expect("a capture holds its pixels")
}
