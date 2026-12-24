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
    smaller: Option<(Amount, Text<'a>)>,
    sizes: &'static str,
    lazy: bool,
    unwatched: bool,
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

    /// The smaller file, what that has on a side, and what the other has.
    fn files(&self) -> Option<(&Text<'a>, &Amount, &Amount)> {
        let (side, src) = self.smaller.as_ref()?;
        Some((src, side, self.size.as_ref()?))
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

    /// The same picture in a file of `side` pixels, at `src`, for the browser to fetch where that is enough for the
    /// width that [`sizes`](Self::sizes) says and the screen it is on. The first needs its [`size`](Self::size) for the
    /// two to be told apart.
    pub fn smaller(mut self, side: impl Into<Amount>, src: impl Into<Text<'a>>) -> Self {
        self.smaller = Some((side.into(), src.into()));
        self
    }

    /// How wide it is drawn, as an `<img>`'s `sizes` says it, `"(max-width: 720px) 45vw, 200px"`; the width of the
    /// window where it is not said. A width less than the one drawn has a dense screen take the smaller file, for a page
    /// of many pictures on a phone's line.
    pub fn sizes(mut self, sizes: &'static str) -> Self {
        self.sizes = sizes;
        self
    }

    /// Fetched only as it nears the screen: every picture of a long grid.
    pub fn lazy(mut self, on: impl Into<Flag>) -> Self {
        self.lazy = on.into().get();
        self
    }

    /// Whether the picture itself sees to its failing, as it does unless this is `false`: for one of thousands, on a page
    /// whose script hears every `error` as it is captured and gives the `<img>` that failed the class `missing`.
    pub fn watched(mut self, on: impl Into<Flag>) -> Self {
        self.unwatched = !on.into().get();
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
        let html = Artwork::new("/c?a=1&b=2")
            .size(600)
            .smaller(300, "/s?a=1&b=2")
            .sizes("200px")
            .to_string();
        assert!(
            html.contains(
                "<img src=\"/c?a=1&#38;b=2\" srcset=\"/s?a=1&#38;b=2 300w, /c?a=1&#38;b=2 600w\" sizes=\"200px\" alt"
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
