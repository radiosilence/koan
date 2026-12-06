//! A line too long for its room, shown whole by scrolling through it, as a
//! player's title does: it rests at its start, scrolls to show its end,
//! rests there and returns. Only a line that overflows moves; one that fits
//! is drawn as it stands. The GPU moves it: the line is painted once, in
//! slices its room wide, each a layer (`AnimatedLayer`) that the `TICKER`
//! program shifts at present time, so the views around it are not drawn
//! again while it scrolls. Under Reduce Motion, and where the renderer draws
//! no shaders, it ends in an ellipsis instead.
//!
//! Why slices: a layer's texture holds what its content painted, and its
//! content is clipped by its ancestors. A line laid out past its room's edge
//! may be past the window's too, and would come back blank. Each slice is
//! the line drawn shifted left by its own multiple of the room's width, so
//! what it paints lies inside the room; the program draws, at each pixel of
//! the room, whichever slice holds the text the scroll has brought there.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::*;

use super::animated::{Animated, Ease, Repeat, ShaderProgram};
use super::layer::AnimatedLayer;
use crate::theme::KoanTheme;

/// Where a ticker stands at present time. Uniforms 0 and 1: the slice's start
/// along the line and its width, 2 how far the line scrolls, 3, 4 and 5 the
/// shares of a cycle spent resting at the start, scrolling and resting at
/// the end (the rest of it is the return), all in device pixels where they
/// are lengths. Track 1: the cycles run, whose fraction is the place in one.
pub static TICKER: ShaderProgram = ShaderProgram {
    name: "koan-ticker",
    msl: r#"
float4 shade(float2 position, float2 size, float time, constant float *u, texture2d<float> image, float4 tile) {
    float run = koan_track(u, 1, time);
    float phase = run - floor(run);
    float rest = u[3];
    float travel = max(u[4], 0.0001);
    float hold = u[5];
    float back = max(1.0 - rest - travel - hold, 0.0001);
    float t = 0.0;
    if (phase < rest) {
        t = 0.0;
    } else if (phase < rest + travel) {
        t = smoothstep(0.0, 1.0, (phase - rest) / travel);
    } else if (phase < rest + travel + hold) {
        t = 1.0;
    } else {
        t = 1.0 - smoothstep(0.0, 1.0, (phase - rest - travel - hold) / back);
    }
    // The place along the line shown at this pixel of the room.
    float x = position.x - u[0] + u[2] * t;
    if (x < u[0] || x >= u[0] + u[1]) {
        return float4(0.0);
    }
    float4 c = koan_sample(image, tile, float2(x, position.y) / size);
    float3 rgb = c.a > 0.0 ? c.rgb / c.a : float3(0.0);
    return float4(rgb, c.a);
}
"#,
    wgsl: r#"
fn shade(position: vec2<f32>, size: vec2<f32>, time: f32, u: array<vec4<f32>, 20>, tile: vec4<f32>) -> vec4<f32> {
    let run = koan_track(u, 1u, time);
    let phase = run - floor(run);
    let start = u[0].x;
    let width = u[0].y;
    let distance = u[0].z;
    let rest = u[0].w;
    let travel = max(u[1].x, 0.0001);
    let hold = u[1].y;
    let back = max(1.0 - rest - travel - hold, 0.0001);
    var t = 0.0;
    if (phase < rest) {
        t = 0.0;
    } else if (phase < rest + travel) {
        t = smoothstep(0.0, 1.0, (phase - rest) / travel);
    } else if (phase < rest + travel + hold) {
        t = 1.0;
    } else {
        t = 1.0 - smoothstep(0.0, 1.0, (phase - rest - travel - hold) / back);
    }
    let x = position.x - start + distance * t;
    if (x < start || x >= start + width) {
        return vec4<f32>(0.0);
    }
    let c = koan_sample(tile, vec2<f32>(x, position.y) / size);
    var rgb = vec3<f32>(0.0);
    if (c.a > 0.0) {
        rgb = c.rgb / c.a;
    }
    return vec4<f32>(rgb, c.a);
}
"#,
    prepare: None,
};

/// How long a cycle rests at the line's start before scrolling.
const REST: f32 = 2.5;
/// How long it rests at the line's end.
const HOLD: f32 = 1.5;
/// How long it takes to return to the start.
const BACK: f32 = 0.6;
/// How fast it scrolls, in points a second: slow enough to read as it goes.
const SPEED: f32 = 30.0;

/// One cycle's timing for a line `overflow` points longer than its room:
/// the cycle's length in seconds, and the shares resting, scrolling and
/// holding take of it.
fn cycle(overflow: f32) -> (f32, [f32; 3]) {
    let travel = (overflow / SPEED).max(1.0);
    let period = REST + travel + HOLD + BACK;
    (period, [REST / period, travel / period, HOLD / period])
}

/// What a ticker keeps across frames: the room's width and the line's, as
/// last laid out, each slice's layer, and what its scroll was started for.
#[derive(Default)]
struct Kept {
    room: Cell<Pixels>,
    line: Cell<Pixels>,
    slices: RefCell<Vec<Animated>>,
    started: RefCell<Option<(SharedString, i32, i32, u32)>>,
}

/// A line of text that scrolls through what does not fit, in the text style
/// it sits in. Takes the width it is given, as a truncated line would.
#[derive(IntoElement)]
pub struct Ticker {
    id: ElementId,
    text: SharedString,
    cycles: Option<u32>,
}

impl Ticker {
    /// `text` on one line, scrolling for as long as it is drawn.
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            cycles: None,
        }
    }

    /// Scrolls `cycles` times each time the line changes, and then rests at
    /// its start, cut at the room's edge: for a line always in view, such as
    /// a player's bar, which would otherwise keep the screen presenting.
    pub fn cycles(mut self, cycles: u32) -> Self {
        self.cycles = Some(cycles.max(1));
        self
    }
}

/// Whether a ticker may move: the renderer draws shaders and the person has
/// not asked for less motion.
fn moves(cx: &App) -> bool {
    super::SHADED
        && match cx.try_global::<KoanTheme>() {
            Some(_) => KoanTheme::motion_allowed(cx),
            None => !cx.reduce_motion(),
        }
}

/// A probe recording the width it is laid out at into `width`, and drawing
/// `view` again when that changed.
fn probe(width: Rc<Kept>, line: bool, view: EntityId) -> impl IntoElement {
    canvas(
        move |bounds, _, cx| {
            let cell = if line { &width.line } else { &width.room };
            if cell.get() != bounds.size.width {
                cell.set(bounds.size.width);
                cx.notify(view);
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

impl RenderOnce for Ticker {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if !moves(cx) {
            return div()
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(self.text)
                .into_any_element();
        }
        let kept = window
            .use_keyed_state(self.id.clone(), cx, |_, _| Rc::new(Kept::default()))
            .read(cx)
            .clone();
        let view = window.current_view();
        let (room, line) = (kept.room.get(), kept.line.get());
        let overflow = line - room;
        let scrolls = room > Pixels::ZERO && overflow > px(1.0);
        let slices = if scrolls {
            (f32::from(line) / f32::from(room)).ceil() as usize
        } else {
            0
        };
        if scrolls {
            let scale = window.scale_factor();
            let mut layers = kept.slices.borrow_mut();
            while layers.len() < slices {
                layers.push(Animated::new());
            }
            let (period, [rest, travel, hold]) = cycle(f32::from(overflow));
            for (i, layer) in layers.iter().take(slices).enumerate() {
                layer.set(0, i as f32 * f32::from(room) * scale);
                layer.set(1, f32::from(room) * scale);
                layer.set(2, f32::from(overflow) * scale);
                layer.set(3, rest);
                layer.set(4, travel);
                layer.set(5, hold);
            }
            // Started again only for a new line or a new room, so a frame
            // drawn for anything else leaves it where it is.
            let started = (
                self.text.clone(),
                f32::from(overflow).round() as i32,
                f32::from(room).round() as i32,
                slices as u32,
            );
            let mut was = kept.started.borrow_mut();
            if was.as_ref() != Some(&started) {
                *was = Some(started);
                let now = Animated::now();
                let length = Duration::from_secs_f32(period);
                for layer in layers.iter().take(slices) {
                    match self.cycles {
                        Some(n) => layer.segment(
                            1,
                            0.0,
                            n as f32,
                            now,
                            length * n,
                            Ease::Linear,
                            Repeat::Once,
                        ),
                        None => layer.segment(1, 0.0, 1.0, now, length, Ease::Linear, Repeat::Loop),
                    }
                }
            }
        } else {
            *kept.started.borrow_mut() = None;
        }
        let layers = kept.slices.borrow().clone();
        div()
            .id(self.id)
            .relative()
            .w_full()
            .min_w_0()
            .flex()
            .overflow_hidden()
            .whitespace_nowrap()
            .child(probe(kept.clone(), false, view))
            // The line as it lies, which sizes the room's height and is
            // measured: drawn while it fits, hidden while the slices draw it.
            .child(
                div()
                    .relative()
                    .flex_none()
                    .when(scrolls, |d| d.invisible())
                    .child(self.text.clone())
                    .child(probe(kept, true, view)),
            )
            .children(
                layers
                    .into_iter()
                    .take(slices)
                    .enumerate()
                    .map(|(i, layer)| {
                        AnimatedLayer::new(
                            &layer,
                            div()
                                .absolute()
                                .top_0()
                                .left(-room * i as f32)
                                .flex_none()
                                .child(self.text.clone()),
                        )
                        .program(&TICKER)
                    }),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn a_cycle_rests_scrolls_holds_and_returns_in_its_length() {
        let (period, [rest, travel, hold]) = cycle(90.0);
        assert!((period - (REST + 3.0 + HOLD + BACK)).abs() < 1e-4);
        assert!((rest * period - REST).abs() < 1e-4);
        assert!((travel * period - 3.0).abs() < 1e-4);
        assert!((hold * period - HOLD).abs() < 1e-4);
        assert!(rest + travel + hold < 1.0);
    }

    #[test]
    fn a_short_overflow_still_takes_a_second_to_scroll() {
        let (period, [_, travel, _]) = cycle(4.0);
        assert!((travel * period - 1.0).abs() < 1e-4);
    }
}
