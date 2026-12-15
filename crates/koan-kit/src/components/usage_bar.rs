//! A whole split into kinds: a bar with one segment per kind, each as wide as
//! its share of the whole, and under it each kind's swatch and label. For a
//! store and what fills it, such as the download cache: what is kept, what
//! may go, and how much is free.
//!
//! The whole is the larger of the capacity and what the kinds add up to, so
//! a store over its capacity fills the bar and says so through its legend,
//! not by drawing past its end.

use gpui::prelude::*;
use gpui::*;

use crate::theme::{KoanStyled, Look, Tone, TypeRole};

/// The bar's thickness, in points.
const HEIGHT: f32 = 6.0;
/// A swatch in the legend, in points.
const SWATCH: f32 = 8.0;

/// One kind: its amount, its label and the tone it is drawn in. A faint kind
/// is the tone at half strength, for what is there but on its way out.
struct Kind {
    amount: f64,
    label: SharedString,
    tone: Tone,
    faint: bool,
}

/// A bar of kinds against a capacity.
#[derive(IntoElement)]
pub struct UsageBar {
    id: ElementId,
    capacity: Option<f64>,
    kinds: Vec<Kind>,
}

impl UsageBar {
    /// A bar with no kinds yet, against no capacity: its kinds then fill it
    /// whole.
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            capacity: None,
            kinds: Vec::new(),
        }
    }

    /// What the store holds at most. The rest of the bar past the kinds is
    /// the free part, drawn as the rule.
    pub fn capacity(mut self, capacity: Option<f64>) -> Self {
        self.capacity = capacity.filter(|c| c.is_finite() && *c > 0.0);
        self
    }

    /// A kind, drawn after those given before it. One of nothing is left out
    /// of the bar and the legend.
    pub fn kind(mut self, amount: f64, label: impl Into<SharedString>, tone: Tone) -> Self {
        self.push(amount, label.into(), tone, false);
        self
    }

    /// A kind in its tone at half strength.
    pub fn faint_kind(mut self, amount: f64, label: impl Into<SharedString>, tone: Tone) -> Self {
        self.push(amount, label.into(), tone, true);
        self
    }

    fn push(&mut self, amount: f64, label: SharedString, tone: Tone, faint: bool) {
        if amount.is_finite() && amount > 0.0 {
            self.kinds.push(Kind {
                amount,
                label,
                tone,
                faint,
            });
        }
    }
}

impl RenderOnce for UsageBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = Look::of(window, cx);
        let used: f64 = self.kinds.iter().map(|k| k.amount).sum();
        let whole = self.capacity.unwrap_or(0.0).max(used);
        let color = |kind: &Kind| {
            let c = look.color(kind.tone);
            if kind.faint { c.opacity(0.5) } else { c }
        };
        let bar = div()
            .w_full()
            .h(px(HEIGHT))
            .flex()
            .flex_row()
            .overflow_hidden()
            .bg(look.palette.rule.hsla())
            .children(self.kinds.iter().filter(|_| whole > 0.0).map(|kind| {
                div()
                    .h_full()
                    .flex_none()
                    .w(relative((kind.amount / whole) as f32))
                    .bg(color(kind))
            }));
        let legend = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap_x(px(12.0))
            .gap_y(px(2.0))
            .children(self.kinds.iter().map(|kind| {
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().flex_none().size(px(SWATCH)).bg(color(kind)))
                    .child(
                        div()
                            .text_role(TypeRole::Fine, &look)
                            .text_color(look.color(Tone::Muted))
                            .whitespace_nowrap()
                            .child(kind.label.clone()),
                    )
            }));
        // The legend says it all in words: the bar is drawing only.
        div()
            .id(self.id)
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(bar)
            .child(legend)
    }
}
