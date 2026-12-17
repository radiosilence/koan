//! A cover, a photo or a playlist's face: [`Artwork`].

use askama::Template;

use crate::arg::{Amount, Flag, Text};
use crate::attrs::{Attrs, component};

/// A square picture with the ensō behind it: `kit::Artwork::new(url).size(300)`.
///
/// The ensō, faded, is what shows while the picture is on its way, where it failed to load and where there is none
/// ([`empty`](Self::empty)), so a grid keeps its shape throughout. It fills the width it is given: size it with
/// [`class`](Self::class). The picture is decoration beside the name it belongs to unless [`alt`](Self::alt) says what
/// it shows.
#[must_use = "artwork draws nothing until it is rendered"]
#[derive(Clone, Debug, Default, Template)]
#[template(path = "artwork.html")]
pub struct Artwork<'a> {
    src: Text<'a>,
    alt: Text<'a>,
    size: Option<Amount>,
    lazy: bool,
    attrs: Attrs<'a>,
}

impl<'a> Artwork<'a> {
    /// The picture at `src`.
    pub fn new(src: impl Into<Text<'a>>) -> Self {
        Self {
            src: src.into(),
            ..Self::default()
        }
    }

    /// No picture: the ensō alone.
    pub fn empty() -> Self {
        Self::default()
    }

    /// What it shows, for a picture that says something the words beside it do not.
    pub fn alt(mut self, alt: impl Into<Text<'a>>) -> Self {
        self.alt = alt.into();
        self
    }

    /// The pixels its file has on a side.
    pub fn size(mut self, side: impl Into<Amount>) -> Self {
        self.size = Some(side.into());
        self
    }

    /// Fetched only as it nears the screen: every picture of a long grid.
    pub fn lazy(mut self, on: impl Into<Flag>) -> Self {
        self.lazy = on.into().get();
        self
    }
}

component!(Artwork);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artwork_holds_its_picture_and_stands_without_one() {
        let html = Artwork::new("/c?a=1&b=2").size(300).lazy(true).to_string();
        assert!(
            html.starts_with(
                "<span class=\"artwork\"><img src=\"/c?a=1&#38;b=2\" alt=\"\" width=\"300\" height=\"300\" \
                 loading=\"lazy\" decoding=\"async\" data-on:error="
            ),
            "{html}"
        );
        assert_eq!(
            Artwork::empty().to_string(),
            "<span class=\"artwork\"></span>"
        );
    }
}
