//! A small fact set apart: [`Badge`].

use askama::Template;

use crate::arg::{Flag, Text};
use crate::attrs::{Attrs, component};
use crate::icon::Glyph;

/// A small fact set apart from what it is about: `kit::Badge::new("FLAC 24/96")`.
///
/// A format, a length, a kind: something that does not change while it is watched. How a thing stands is a
/// [`Status`](crate::Status), whose word and colour say whether it is well. [`over`](Self::over) is one laid over a
/// picture, placed by [`class`](Self::class) within an element that is `relative`.
#[must_use = "a badge draws nothing until it is rendered"]
#[derive(Clone, Debug, Template)]
#[template(path = "badge.html")]
pub struct Badge<'a> {
    text: Text<'a>,
    icon: Option<Glyph>,
    icon_only: bool,
    attrs: Attrs<'a>,
}

impl<'a> Badge<'a> {
    /// One saying `text`, in the case it is given.
    pub fn new(text: impl Into<Text<'a>>) -> Self {
        Self {
            text: text.into(),
            icon: None,
            icon_only: false,
            attrs: Attrs::default(),
        }
    }

    /// A glyph before its words.
    pub fn icon(mut self, icon: Glyph) -> Self {
        self.icon = Some(icon);
        self
    }

    /// The glyph alone, its words its name for a screen reader and shown over it: a mark in a tile's corner.
    pub fn icon_only(mut self, icon: Glyph) -> Self {
        self.icon = Some(icon);
        self.icon_only = true;
        self
    }

    /// In the accent: the fact is a match, such as the format that was asked for.
    pub fn accent(mut self, on: impl Into<Flag>) -> Self {
        if on.into().get() {
            self.attrs.add_class("accent");
        }
        self
    }

    /// Laid over a picture or a video, on a veil of the ground so that it reads on any.
    pub fn over(mut self) -> Self {
        self.attrs.add_class("over");
        self
    }
}

component!(Badge);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icon;

    #[test]
    fn a_badge_says_a_fact() {
        assert_eq!(
            Badge::new("FLAC <24/96>").to_string(),
            "<span class=\"badge\">FLAC &#60;24/96&#62;</span>"
        );
        let match_found = Badge::new("gif").over().accent(true).accent(false);
        assert_eq!(
            match_found.to_string(),
            "<span class=\"badge over accent\">gif</span>"
        );
    }

    #[test]
    fn a_glyph_alone_is_named() {
        let html = Badge::new("has a caption")
            .icon_only(icon::INFO)
            .to_string();
        assert!(
            html.starts_with("<span class=\"badge\" title=\"has a caption\"><svg")
                && html.contains("role=\"img\" aria-label=\"has a caption\""),
            "{html}"
        );
        let led = Badge::new("3:12").icon(icon::PLAY).to_string();
        assert!(
            led.contains("aria-hidden=\"true\"") && led.ends_with("</svg>3:12</span>"),
            "{led}"
        );
    }
}
