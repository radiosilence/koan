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
///
/// To dim one, such as a tile not chosen, set the opacity of the artwork and not of the `<img>` inside it, which would
/// let the ensō show through the picture.
#[must_use = "artwork draws nothing until it is rendered"]
#[derive(Clone, Debug, Default, Template)]
#[template(path = "artwork.html")]
pub struct Artwork<'a> {
    src: Text<'a>,
    alt: Text<'a>,
    size: Option<Amount>,
    lazy: bool,
    scripted: Option<(&'static str, Text<'a>)>,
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

    /// A picture the page's own script fills, found by its `data-{key}`: hidden, with nothing to load, until the script
    /// sets its `src` and shows it. The script also hides one that fails.
    pub fn scripted(key: &'static str, value: impl Into<Text<'a>>) -> Self {
        Self {
            scripted: Some((key, value.into())),
            ..Self::default()
        }
    }

    /// The picture's own `data-{key}`, for a script to find it by.
    fn hook(&self) -> Option<Attrs<'a>> {
        self.scripted.as_ref().map(|(key, value)| {
            let mut attrs = Attrs::default();
            attrs.add_data(key, value.clone());
            attrs
        })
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
        assert_eq!(
            Artwork::scripted("np", "cover")
                .class("size-10")
                .to_string(),
            "<span class=\"artwork size-10\"><img data-np=\"cover\" alt=\"\" hidden></span>"
        );
    }
}
