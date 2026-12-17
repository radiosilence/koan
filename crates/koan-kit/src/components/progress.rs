//! Something under way, as a row: what it is, how far it has come in counts,
//! a line of detail, and a bar that fills as it goes or, with no measure,
//! runs a segment along it; a stop button where it can be stopped. The row
//! decides its own spacing, room below the bar included, so a list of them
//! at a sidebar's foot never sits on the rule beneath.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::*;

use super::{Animated, AnimatedQuad, Ease, Handler, Repeat, SHADED, ShaderProgram};
use crate::theme::{Icon, KoanIcon, KoanStyled, KoanTheme, Look, Motion, Space, TypeRole};

/// The fill's thickness, over a hairline.
const BAR: f32 = 3.0;
/// One run of an unmeasured bar's segment along it, which the next takes
/// back.
const RUN: Duration = Duration::from_millis(1600);
/// The segment's share of the bar.
const SEGMENT: f32 = 0.25;

/// An unmeasured bar's segment, run by the GPU. Uniforms: 1 the segment's
/// share of the bar, 4..8 the colour; track 0 a run along it, there and back.
static RUNNING: ShaderProgram = ShaderProgram {
    name: "koan-progress-running",
    msl: r#"
float4 shade(float2 position, float2 size, float time, constant float *u, texture2d<float> image, float4 tile) {
    float left = (1.0 - u[1]) * koan_track(u, 0, time);
    float x = position.x / size.x;
    float cover = clamp((x - left) * size.x + 0.5, 0.0, 1.0)
        * clamp((left + u[1] - x) * size.x + 0.5, 0.0, 1.0);
    return float4(u[4], u[5], u[6], u[7] * cover);
}
"#,
    wgsl: r#"
fn shade(position: vec2<f32>, size: vec2<f32>, time: f32, u: array<vec4<f32>, 20>, tile: vec4<f32>) -> vec4<f32> {
    let left = (1.0 - u[0].y) * koan_track(u, 0u, time);
    let x = position.x / size.x;
    let cover = clamp((x - left) * size.x + 0.5, 0.0, 1.0)
        * clamp((left + u[0].y - x) * size.x + 0.5, 0.0, 1.0);
    return vec4<f32>(u[1].xyz, u[1].w * cover);
}
"#,
    prepare: None,
};

/// When the first running bar was drawn: every one runs in step.
static START: OnceLock<Instant> = OnceLock::new();

/// A bar on its own, a hairline under a thicker fill: `fraction` from 0 to
/// 1, or `None` while there is no measure, when a segment runs along it and
/// back. With Reduce Motion that is the thicker bar in `rule`, which no
/// amount done looks like.
#[derive(IntoElement)]
pub struct ProgressBar {
    id: ElementId,
    fraction: Option<f32>,
    glide: Option<super::Glide>,
    thin: bool,
}

impl ProgressBar {
    /// A bar filled to `fraction`, or running a segment along it while the
    /// amount is unknown.
    pub fn new(id: impl Into<ElementId>, fraction: Option<f32>) -> Self {
        Self {
            id: id.into(),
            fraction,
            glide: None,
            thin: false,
        }
    }

    /// A hairline high, as an edge it draws along: the mini player's top.
    pub fn thin(mut self) -> Self {
        self.thin = true;
        self
    }

    /// Filled to `glide`'s value as it moves, on the GPU, where the renderer
    /// draws shaders: a transfer's bar, fed by its reports, with no frame
    /// drawn between them. Elsewhere the bar shows `fraction`.
    pub fn glide(mut self, glide: &super::Glide) -> Self {
        self.glide = Some(glide.clone());
        self
    }
}

impl RenderOnce for ProgressBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = Look::of(window, cx);
        let accent = look.color(crate::theme::Tone::Accent);
        let height = if self.thin {
            f32::from(look.hairline)
        } else {
            BAR
        };
        let rule = look.palette.rule.hsla();
        let track = div()
            .w_full()
            .h(px(height))
            .relative()
            .overflow_hidden();
        if self.fraction.is_none() && self.glide.is_none() && !KoanTheme::motion_allowed(cx) {
            return track.bg(rule).into_any_element();
        }
        let track = track.child(super::meter::track_line(px(height), rule, &look));
        if let Some(glide) = self.glide.filter(|_| SHADED) {
            return track
                .child(super::slider::glide_fill(glide, accent, height))
                .into_any_element();
        }
        match self.fraction {
            Some(fraction) => {
                let prism = KoanTheme::prism_gradient(cx);
                let id = super::child(&self.id, "prism");
                track
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .h_full()
                            .w(relative(fraction.clamp(0.0, 1.0)))
                            .map(|fill| match prism {
                                Some(brat) => fill.child(super::PrismFill::new(id, brat)),
                                None => fill.bg(accent),
                            }),
                    )
                    .into_any_element()
            }
            None if SHADED => {
                let running = Animated::new();
                running.set_all(0, &[0.0, SEGMENT, 0.0, 0.0]);
                running.set_color(4, accent);
                running.segment(
                    0,
                    0.0,
                    1.0,
                    *START.get_or_init(Instant::now),
                    RUN,
                    Ease::InOut,
                    Repeat::Alternate,
                );
                track
                    .child(
                        AnimatedQuad::new(&RUNNING, &running)
                            .decorative()
                            .absolute()
                            .size_full(),
                    )
                    .into_any_element()
            }
            None => track
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .h_full()
                        .w(relative(SEGMENT))
                        .bg(accent)
                        .with_animation(self.id, Animation::new(RUN * 2).repeat(), |segment, t| {
                            let there = 1.0 - (t * 2.0 - 1.0).abs();
                            segment.left(relative((1.0 - SEGMENT) * Motion::ease_in_out(there)))
                        }),
                )
                .into_any_element(),
        }
    }
}

/// Something under way, as a row: what it is, its counts and a line of
/// detail over a bar, with a stop button where it can be stopped.
#[derive(IntoElement)]
pub struct ProgressRow {
    id: ElementId,
    title: SharedString,
    counts: Option<SharedString>,
    detail: Option<SharedString>,
    fraction: Option<f32>,
    glide: Option<super::Glide>,
    on_stop: Option<Handler<ClickEvent>>,
    flush: bool,
}

impl ProgressRow {
    /// `title` says what is under way ("scanning the library").
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            counts: None,
            detail: None,
            fraction: None,
            glide: None,
            on_stop: None,
            flush: false,
        }
    }

    /// No padding of its own, for a container that pads it (a card).
    pub fn flush(mut self, flush: bool) -> Self {
        self.flush = flush;
        self
    }

    /// How far it has come, in its own units ("1,204 of 5,000 files").
    pub fn counts(mut self, counts: impl Into<SharedString>) -> Self {
        self.counts = Some(counts.into());
        self
    }

    /// Under the bar: the file or record it is on.
    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// From 0 to 1; left unset, the bar runs a segment.
    pub fn fraction(mut self, fraction: Option<f32>) -> Self {
        self.fraction = fraction;
        self
    }

    /// The bar filled from `glide` as it moves (`ProgressBar::glide`): a
    /// transfer's, fed by its reports.
    pub fn glide(mut self, glide: &super::Glide) -> Self {
        self.glide = Some(glide.clone());
        self
    }

    /// A stop button at the bar's end.
    pub fn on_stop(mut self, stop: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_stop = Some(std::sync::Arc::new(stop));
        self
    }
}

impl RenderOnce for ProgressRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = Look::of(window, cx);
        let muted = look.palette.muted.hsla();
        // Every line truncates within the row: counts alone can outrun a
        // sidebar's width.
        let line = |text: SharedString, role: TypeRole, color: Hsla| {
            div()
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_role(role, &look)
                .text_color(color)
                .child(text)
        };
        let stop = self.on_stop.map(|stop| {
            // A glyph draws in its own colour, so the hover reaches it
            // through the button's group: dim at rest, `muted` under the
            // pointer.
            let group = SharedString::from(format!("stop-{:?}", self.id));
            div()
                .id((self.id.clone(), "stop"))
                .group(group.clone())
                .flex_none()
                .cursor_pointer()
                .child(
                    KoanIcon::new(Icon::Deselect)
                        .role(TypeRole::Fine)
                        .color(if look.touch {
                            muted
                        } else {
                            muted.opacity(0.6)
                        })
                        .hover_color(group, muted),
                )
                .tooltip(|window, cx| {
                    super::Tooltip::view(
                        "stop; what it has already done is kept".into(),
                        window,
                        cx,
                    )
                })
                .on_click(move |e, window, cx| stop(e, window, cx))
        });
        // A progress indicator to a screen reader: what is under way, how far
        // it has come where that is known, its counts as the value said.
        super::accessible(
            div().id(self.id.clone()),
            gpui::Role::ProgressIndicator,
            Some(self.title.clone()),
        )
        .when_some(self.fraction, |d, f| {
            d.aria_numeric_value(f as f64)
                .aria_min_numeric_value(0.0)
                .aria_max_numeric_value(1.0)
        })
        .when_some(self.counts.clone(), |d, counts| d.aria_value(counts))
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(look.space(Space::Xs))
        .when(!self.flush, |d| {
            d.px(look.space(Space::L))
                .pt(look.space(Space::S))
                .pb(look.space(Space::M))
        })
        // The title, and the counts at its end: one line whether or not a
        // count is known yet, so the row does not jump when one arrives.
        .child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .items_baseline()
                .gap(look.space(Space::S))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(line(self.title, TypeRole::Fine, muted)),
                )
                .children(self.counts.map(|c| {
                    div()
                        .flex_none()
                        .whitespace_nowrap()
                        .text_role(TypeRole::Fine, &look)
                        .text_color(muted.opacity(0.7))
                        .child(c)
                })),
        )
        .child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .gap(look.space(Space::S))
                .child(div().flex_1().min_w_0().child(match &self.glide {
                    Some(glide) => ProgressBar::new((self.id, "bar"), self.fraction).glide(glide),
                    None => ProgressBar::new((self.id, "bar"), self.fraction),
                }))
                .children(stop),
        )
        .children(
            self.detail
                .map(|d| line(d, TypeRole::Fine, muted.opacity(0.7))),
        )
    }
}
