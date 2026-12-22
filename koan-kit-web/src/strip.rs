//! A row of pictures that scrolls sideways: [`Strip`].

use askama::Template;

use crate::arg::{Markup, Text};
use crate::attrs::{Attrs, component};
use crate::slot::Wrap;

/// Shows the arrows where there is more than fits, and disables the one with nowhere to go: as the row starts, is
/// resized, is scrolled and has tiles added.
pub(crate) const WATCH: &str = "el._kitturns = () => (t => (t.hidden = el.scrollWidth <= el.clientWidth + 1, \
t.firstElementChild.disabled = el.scrollLeft <= 1, \
t.lastElementChild.disabled = el.scrollLeft >= el.scrollWidth - el.clientWidth - 1))(el.parentElement.querySelector('.turns')), \
new ResizeObserver(el._kitturns).observe(el), new MutationObserver(el._kitturns).observe(el, {childList: true})";

/// One row of square tiles under a heading, more of them than a page has room for, none of them needed to read it:
/// `{% filter kit::wrap(kit::Strip::new("pictures", "Pictures")) %}<li>…</li>{% endfilter %}`.
///
/// At rest its first tile lines up with the page's content. It scrolls out to both edges of the page, so a tile leaves
/// by them and is never cut off at the page's padding, which the page names as `--strip-gutter` where it is not 16px.
/// A tile is as wide as one of a grid of `minmax(160px, 1fr)` columns 18px apart, so the row lines up with such a grid.
///
/// A finger or a trackpad moves it, and it settles on a tile. Under a pointer its heading has arrows that turn a page.
#[must_use = "a strip draws nothing until it is rendered"]
#[derive(Clone, Debug, Template)]
#[template(path = "strip.html")]
pub struct Strip<'a> {
    title: Text<'a>,
    back: Text<'a>,
    on: Text<'a>,
    content: Markup,
    attrs: Attrs<'a>,
}

impl<'a> Strip<'a> {
    /// A row with an id of its own, which keeps its place as the page is patched, headed `title`.
    pub fn new(id: impl Into<Text<'a>>, title: impl Into<Text<'a>>) -> Self {
        let mut attrs = Attrs::default();
        attrs.set_id(id.into());
        Self {
            title: title.into(),
            back: "back".into(),
            on: "more".into(),
            content: Markup::default(),
            attrs,
        }
    }

    /// What its arrows are called, in the page's language.
    pub fn turns(mut self, back: impl Into<Text<'a>>, on: impl Into<Text<'a>>) -> Self {
        self.back = back.into();
        self.on = on.into();
        self
    }

    /// Its tiles, each an `<li>`, when they are not the markup of a `wrap` block.
    pub fn content(mut self, content: impl Into<Markup>) -> Self {
        self.content = content.into();
        self
    }

    /// A page is what is seen inside the gutters and the gap after it, which is a whole number of tiles.
    fn turn(&self, on: bool) -> String {
        let sign = if on { "" } else { "-" };
        format!(
            "(r => r.scrollBy({{left: {sign}(r.clientWidth - 2 * parseFloat(getComputedStyle(r).paddingLeft) + 18), \
behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'instant' : 'smooth'}}))\
(el.closest('.strip').querySelector('ul'))"
        )
    }
}

impl Wrap for Strip<'_> {
    fn wrap(mut self, content: Markup) -> Self {
        self.content = content;
        self
    }
}

component!(Strip);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_strip_holds_its_tiles_under_named_arrows() {
        let html = Strip::new("p", "Pictures")
            .turns("zurück", "weiter")
            .content(Markup::kit("<li>a</li>".into()))
            .to_string();
        assert!(html.contains("id=\"p\""), "{html}");
        assert!(html.contains("<li>a</li></ul>"), "{html}");
        assert!(html.contains("aria-label=\"zurück\""), "{html}");
        assert!(html.contains("aria-label=\"weiter\""), "{html}");
        assert!(
            html.contains("hidden data-preserve-attr=\"hidden\""),
            "{html}"
        );
        assert_eq!(html.matches("data-preserve-attr=\"disabled\"").count(), 2);
        assert!(!WATCH.contains('"'), "it sits in a double-quoted attribute");
    }
}
