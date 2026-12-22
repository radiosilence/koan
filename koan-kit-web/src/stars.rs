//! A score out of a few stars: [`Stars`].

use askama::Template;

use crate::attrs::{Attrs, component};
use crate::icon::{Glyph, STAR, STAR_FILLED, STAR_HALF};

/// A score in stars, counted in halves: `kit::Stars::new(7, 5)` is three and a half out of five.
///
/// Full stars, a half, then empty outlines to make up the number, in the colour of the text around them and read out as
/// the score. It is a fact, not a control.
#[must_use = "stars draw nothing until they are rendered"]
#[derive(Clone, Debug, Template)]
#[template(path = "stars.html")]
pub struct Stars<'a> {
    halves: u8,
    of: u8,
    attrs: Attrs<'a>,
}

impl Stars<'_> {
    /// `halves` half stars out of `of` whole ones.
    pub fn new(halves: u8, of: u8) -> Self {
        Self {
            halves: halves.min(of.saturating_mul(2)),
            of,
            attrs: Attrs::default(),
        }
    }

    fn glyphs(&self) -> impl Iterator<Item = Glyph> {
        let halves = self.halves;
        (0..self.of).map(move |at| match halves.saturating_sub(at * 2) {
            0 => STAR,
            1 => STAR_HALF,
            _ => STAR_FILLED,
        })
    }

    fn said(&self) -> String {
        format!("{} out of {}", f32::from(self.halves) / 2.0, self.of)
    }
}

component!(Stars);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_half_stands_between_the_full_and_the_empty() {
        let names: Vec<_> = Stars::new(7, 5).glyphs().map(|glyph| glyph.name).collect();
        assert_eq!(
            names,
            [
                "star-filled",
                "star-filled",
                "star-filled",
                "star-half",
                "star"
            ]
        );
        let html = Stars::new(7, 5).to_string();
        assert!(
            html.starts_with("<span class=\"stars\" role=\"img\" aria-label=\"3.5 out of 5\">"),
            "{html}"
        );
        assert_eq!(html.matches("<svg").count(), 5);
    }
}
