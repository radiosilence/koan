//! Pictures whole, over the page: [`Viewer`] and its [`Slide`]s.

use askama::Template;

use crate::arg::{Content, Text};
use crate::attrs::{Attrs, component};

/// Shows the slide its button names, once the dialog is open and has a width to scroll by.
pub(crate) const OPEN: &str = "evt.command == 'show-modal' && (n => requestAnimationFrame(() => \
el.firstElementChild.children[n]?.scrollIntoView({behavior: 'instant', inline: 'start', block: 'nearest'})))\
(+(evt.source?.dataset.slide ?? 0))";

/// A slide whose picture has come, or will not.
pub(crate) const SHOWN: &str = "el.closest('li').setAttribute('data-shown', '')";

/// A picture that cannot be had is shown small, or not at all.
pub(crate) const FAILED: &str = "el.dataset.small && el.getAttribute('src') != el.dataset.small \
? (el.src = el.dataset.small) : (el.hidden = true, el.closest('li').setAttribute('data-shown', ''))";

/// Once a turn has ended, the next starts from where it stands, and a screen reader is told what is shown.
pub(crate) const SETTLED: &str = "el._kitto = undefined, el.parentElement.querySelector('.said').textContent = \
el.children[Math.round(el.scrollLeft / el.clientWidth)]?.querySelector('img').alt ?? ''";

/// The arrow keys turn to the next and the one before. With a modifier they are the browser's.
pub(crate) const KEYS: &str = "!(evt.altKey || evt.ctrlKey || evt.metaKey || evt.shiftKey) && ['ArrowLeft', 'ArrowRight'].includes(evt.key) && (evt.preventDefault(), evt.stopPropagation(), \
el.querySelector(evt.key == 'ArrowLeft' ? ':scope > .back' : ':scope > .on')?.click())";

/// A picture in a [`Viewer`]: its address, and what is said under it.
#[must_use = "a slide shows nothing until a viewer has it"]
#[derive(Clone, Debug)]
pub struct Slide<'a> {
    src: Text<'a>,
    small: Text<'a>,
    alt: Text<'a>,
    caption: Content<'a>,
}

impl<'a> Slide<'a> {
    /// The picture at `src`, full size. It is fetched as it comes near to being seen.
    pub fn new(src: impl Into<Text<'a>>) -> Self {
        Self {
            src: src.into(),
            small: Text::default(),
            alt: Text::default(),
            caption: Content::default(),
        }
    }

    /// The same picture, small, for when the full size cannot be had.
    pub fn small(mut self, small: impl Into<Text<'a>>) -> Self {
        self.small = small.into();
        self
    }

    /// What it shows, or which of them it is, for somebody who cannot see it. It is read out as the picture is turned to.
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

    /// Counted from the slide a turn under way is going to, so a quick second press goes one further.
    fn step(on: bool) -> String {
        let by = if on { "+ 1" } else { "- 1" };
        format!(
            "(r => (r._kitto = Math.min(r.children.length - 1, Math.max(0, \
(r._kitto ?? Math.round(r.scrollLeft / r.clientWidth)) {by})), r.scrollTo({{left: r._kitto * r.clientWidth, behavior: \
matchMedia('(prefers-reduced-motion: reduce)').matches ? 'instant' : 'smooth'}})))(el.closest('dialog').firstElementChild)"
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
            .slides([
                Slide::new("/1").small("/1s").caption("by <A>"),
                Slide::new("/2"),
            ])
            .to_string();
        assert_eq!(html.matches("<figure>").count(), 2, "{html}");
        assert!(html.contains("by &#60;A&#62;"), "{html}");
        assert!(
            html.contains("commandfor=\"seen\" command=\"close\""),
            "{html}"
        );
        assert!(html.contains("data-preserve-attr=\"open\""), "{html}");
        assert_eq!(html.matches("data-small=").count(), 1, "{html}");
        for script in [OPEN, KEYS, SHOWN, FAILED, SETTLED] {
            assert!(!script.contains('"'), "{script}");
        }
    }

    #[test]
    fn one_picture_has_nowhere_to_turn() {
        let html = Viewer::new("seen", "Low")
            .slides([Slide::new("/1")])
            .to_string();
        assert!(!html.contains("aria-label=\"next\""), "{html}");
    }
}
