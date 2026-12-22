//! Pictures whole, over the page: [`Viewer`] and its [`Slide`]s.

use askama::Template;

use crate::arg::{Content, Text};
use crate::attrs::{Attrs, component};

/// Shows the slide its button names, once the dialog is open and has a width to scroll by.
pub(crate) const OPEN: &str = "evt.command == 'show-modal' && (n => requestAnimationFrame(() => \
el.firstElementChild.children[n]?.scrollIntoView({behavior: 'instant', inline: 'start', block: 'nearest'})))\
(+(evt.source?.dataset.slide ?? 0))";

/// The arrow keys turn to the next and the one before.
pub(crate) const KEYS: &str = "['ArrowLeft', 'ArrowRight'].includes(evt.key) && (evt.preventDefault(), evt.stopPropagation(), \
el.querySelector(evt.key == 'ArrowLeft' ? ':scope > .back' : ':scope > .on')?.click())";

/// A picture in a [`Viewer`]: its address, and what is said under it.
#[derive(Clone, Debug)]
pub struct Slide<'a> {
    src: Text<'a>,
    alt: Text<'a>,
    caption: Content<'a>,
}

impl<'a> Slide<'a> {
    /// The picture at `src`, full size. It is fetched as it comes near to being seen.
    pub fn new(src: impl Into<Text<'a>>) -> Self {
        Self {
            src: src.into(),
            alt: Text::default(),
            caption: Content::default(),
        }
    }

    /// What it shows, for somebody who cannot see it.
    pub fn alt(mut self, alt: impl Into<Text<'a>>) -> Self {
        self.alt = alt.into();
        self
    }

    /// Under it: its credit, its licence and a link to where it is from.
    pub fn caption(mut self, caption: impl Into<Content<'a>>) -> Self {
        self.caption = caption.into();
        self
    }
}

/// Pictures shown whole over the page, one at a time: `kit::Viewer::new("seen", "Pictures of Low").slides(slides)`.
///
/// A button opens it at a slide with no script: `<button commandfor="seen" command="show-modal" data-slide="3">`. A
/// swipe, the arrow keys and its buttons go from one to the next; Escape, a press beside the picture and its
/// close button leave. It may sit in a
/// region the server patches, since a patch leaves it open where it stands.
#[must_use = "a viewer draws nothing until it is rendered"]
#[derive(Clone, Debug, Template)]
#[template(path = "viewer.html")]
pub struct Viewer<'a> {
    label: Text<'a>,
    slides: Vec<Slide<'a>>,
    back: Text<'a>,
    on: Text<'a>,
    close: Text<'a>,
    attrs: Attrs<'a>,
}

impl<'a> Viewer<'a> {
    /// A viewer with the id its buttons name, called `label` by a screen reader.
    pub fn new(id: impl Into<Text<'a>>, label: impl Into<Text<'a>>) -> Self {
        let mut attrs = Attrs::default();
        attrs.set_id(id.into());
        Self {
            label: label.into(),
            slides: Vec::new(),
            back: "back".into(),
            on: "next".into(),
            close: "close".into(),
            attrs,
        }
    }

    /// Its pictures, in order.
    pub fn slides(mut self, slides: impl IntoIterator<Item = Slide<'a>>) -> Self {
        self.slides.extend(slides);
        self
    }

    /// What its buttons are called, in the page's language.
    pub fn labels(
        mut self,
        back: impl Into<Text<'a>>,
        on: impl Into<Text<'a>>,
        close: impl Into<Text<'a>>,
    ) -> Self {
        self.back = back.into();
        self.on = on.into();
        self.close = close.into();
        self
    }

    fn step(&self, on: bool) -> String {
        let sign = if on { "" } else { "-" };
        format!(
            "(r => r.scrollBy({{left: {sign}r.clientWidth, behavior: \
matchMedia('(prefers-reduced-motion: reduce)').matches ? 'instant' : 'smooth'}}))(el.closest('dialog').firstElementChild)"
        )
    }
}

component!(Viewer);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_viewer_has_a_slide_for_each_picture_and_a_way_out() {
        let html = Viewer::new("seen", "Low")
            .slides([Slide::new("/1").caption("by <A>"), Slide::new("/2")])
            .to_string();
        assert_eq!(html.matches("<figure>").count(), 2, "{html}");
        assert!(html.contains("by &#60;A&#62;"), "{html}");
        assert!(
            html.contains("commandfor=\"seen\" command=\"close\""),
            "{html}"
        );
        assert!(html.contains("data-preserve-attr=\"open\""), "{html}");
        assert!(!OPEN.contains('"') && !KEYS.contains('"'));
    }

    #[test]
    fn one_picture_has_nowhere_to_turn() {
        let html = Viewer::new("seen", "Low")
            .slides([Slide::new("/1")])
            .to_string();
        assert!(!html.contains("aria-label=\"next\""), "{html}");
    }
}
