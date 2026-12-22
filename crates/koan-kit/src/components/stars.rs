//! A score out of a few stars, as a review prints it: full ones, a half, then
//! empty outlines to make up the number. Drawn from the icon set, and read
//! out as the score ("3.5 out of 5"). It is a fact, not a control.

use gpui::prelude::*;
use gpui::*;

use super::accessible;
use crate::theme::{Icon, KoanIcon, Look, Tone, TypeRole};

/// A score in stars, counted in halves.
#[derive(IntoElement)]
pub struct Stars {
    id: ElementId,
    halves: u8,
    of: u8,
    role: TypeRole,
    tone: Tone,
}

impl Stars {
    /// `halves` half stars out of `of` whole ones: 7 of 5 is three and a half
    /// stars out of five.
    pub fn new(id: impl Into<ElementId>, halves: u8, of: u8) -> Self {
        Self {
            id: id.into(),
            halves: halves.min(of.saturating_mul(2)),
            of,
            role: TypeRole::Control,
            tone: Tone::Strong,
        }
    }

    /// The type the stars are sized to.
    pub fn role(mut self, role: TypeRole) -> Self {
        self.role = role;
        self
    }

    /// In `tone` rather than `strong`.
    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }
}

fn glyph(halves: u8, at: u8) -> Icon {
    match halves.saturating_sub(at * 2) {
        0 => Icon::Star,
        1 => Icon::StarHalf,
        _ => Icon::StarFilled,
    }
}

impl RenderOnce for Stars {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let color = Look::of(window, cx).color(self.tone);
        let said = format!("{} out of {}", f32::from(self.halves) / 2.0, self.of);
        accessible(div().id(self.id), Role::Label, Some(said.into()))
            .flex()
            .flex_none()
            .children((0..self.of).map(|at| {
                KoanIcon::new(glyph(self.halves, at))
                    .role(self.role)
                    .color(color)
                    .fill(color)
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn a_half_stands_between_the_full_and_the_empty() {
        let drawn = |halves| (0..5).map(|at| glyph(halves, at)).collect::<Vec<_>>();
        use Icon::{Star, StarFilled, StarHalf};
        assert_eq!(
            drawn(7),
            [StarFilled, StarFilled, StarFilled, StarHalf, Star]
        );
        assert_eq!(drawn(0), [Star; 5]);
        assert_eq!(drawn(10), [StarFilled; 5]);
    }
}
