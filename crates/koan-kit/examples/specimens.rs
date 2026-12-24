//! Draws the kit's components one at a time for kit.koan.rocks: each
//! specimen offscreen, dark and light, at twice its size and trimmed to
//! what it drew, as WebP in `public/ui/gpui/`, and `kit/specimens.json` with
//! the code that drew each. The site renders its pages from the two.
//! `mise run kit:specimens` runs it.
//!
//! cargo run -p koan-kit --example specimens -- site

use std::error::Error;
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{AppContext, TestAppContext, px, size};
use image::{ImageFormat, RgbaImage, imageops};
use koan_kit::storybook::specimens::{self, MARGIN, SpecimenView};
use koan_kit::theme;

fn main() -> Result<(), Box<dyn Error>> {
    let site = PathBuf::from(std::env::args().nth(1).ok_or("the site's directory")?);
    let dir = site.join("public/ui/gpui");
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    std::fs::create_dir_all(&dir)?;
    let mut cx = TestAppContext::builder()
        .with_text_system(gpui_platform::current_platform(true).text_system())
        .with_assets(Arc::new(theme::icons::Assets))
        .with_renderer_factory(gpui_platform::current_headless_renderer)
        .build();
    cx.update(|cx| {
        theme::init(cx);
        cx.set_reduce_motion(true);
    });

    let mut index = Vec::new();
    let mut seen = std::collections::HashMap::new();
    for specimen in specimens::all() {
        let at: &mut usize = seen.entry(specimen.of).or_default();
        *at += 1;
        let name = format!("{}-{at}", specimen.of.replace(' ', "-"));
        let mut wide = 0;
        for dark in [true, false] {
            let window = cx.open_headless_window(size(px(680.0), px(420.0)), |_, cx| {
                cx.new(|_| SpecimenView(specimen.draw, specimen.width))
            })?;
            cx.update_window(window.into(), |_, window, cx| {
                theme::pin_appearance(Some(dark), window, cx);
                window.refresh();
            })?;
            // A second frame, for what measures itself in the first.
            for _ in 0..2 {
                cx.run_until_parked_with_frame();
                cx.update_window(window.into(), |_, window, _| window.refresh())?;
            }
            cx.run_until_parked_with_frame();
            let shot = trimmed(
                &koan_kit::rgba(cx.capture_screenshot(window.into())?),
                &name,
            )?;
            wide = shot.width();
            let scheme = if dark { "dark" } else { "light" };
            shot.save_with_format(dir.join(format!("{name}-{scheme}.webp")), ImageFormat::WebP)?;
            cx.update_window(window.into(), |_, window, _| window.remove_window())?;
        }
        println!("{name} {}", wide / 2);
        index.push(serde_json::json!({
            "of": specimen.of,
            "image": name,
            "code": specimen.code,
        }));
    }
    std::fs::write(
        site.join("kit/specimens.json"),
        serde_json::to_string_pretty(&index)? + "\n",
    )?;
    Ok(())
}

/// The shot cut to what it drew, the margin kept on each side.
fn trimmed(shot: &RgbaImage, name: &str) -> Result<RgbaImage, String> {
    let ground = shot.get_pixel(0, 0);
    let (mut left, mut top) = shot.dimensions();
    let (mut right, mut bottom) = (0, 0);
    for (x, y, pixel) in shot.enumerate_pixels() {
        if pixel != ground {
            left = left.min(x);
            top = top.min(y);
            right = right.max(x + 1);
            bottom = bottom.max(y + 1);
        }
    }
    if right == 0 {
        return Err(format!("{name} drew nothing"));
    }
    let margin = MARGIN as u32 * 2;
    // Whole points, so the page shows it at half its pixels exactly.
    let (left, top) = (
        left.saturating_sub(margin) & !1,
        top.saturating_sub(margin) & !1,
    );
    let width = (right + margin).min(shot.width()) - left;
    let height = (bottom + margin).min(shot.height()) - top;
    let (width, height) = (width.next_multiple_of(2), height.next_multiple_of(2));
    Ok(imageops::crop_imm(shot, left, top, width, height).to_image())
}
