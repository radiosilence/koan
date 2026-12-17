//! The filter over a list: [`FilterField`].

use askama::Template;

use crate::arg::Text;
use crate::attrs::{Attrs, component};
use crate::field::Input;
use crate::icon;

/// Empties the field and says so, as typing would, so whatever listens to it narrows again; it keeps the keyboard.
const CLEAR: &str = "(i => (i.value = '', i.dispatchEvent(new Event('input', {bubbles: true})), \
    i.dispatchEvent(new Event('change', {bubbles: true})), i.focus()))(el.parentElement.querySelector('input'))";

/// Escape empties a field that holds anything, and goes on to whatever it means around the field once it is empty.
const ESCAPE: &str = "evt.key == 'Escape' && el.value && (evt.preventDefault(), evt.stopPropagation(), el.value = '', \
    el.dispatchEvent(new Event('input', {bubbles: true})), el.dispatchEvent(new Event('change', {bubbles: true})))";

/// What narrows a list as it is typed, in a toolbar: the search glyph and the words, with no box, and a mark that clears
/// them while there are any. `kit::FilterField::new(kit::Input::search("q").placeholder("filter albums").label("filter"), "clear")`.
///
/// What the typing does is the app's: a live [`Form`](crate::Form) around it, or a signal the [`Input`] binds. Clearing
/// it, by the mark or with Escape, is a change like any other. A search that is the page's purpose, with its own
/// button, is a [`Combo`](crate::Combo).
#[must_use = "a field draws nothing until it is rendered"]
#[derive(Clone, Debug, Template)]
#[template(path = "filter.html")]
pub struct FilterField<'a> {
    input: Input<'a>,
    clear: Text<'a>,
    attrs: Attrs<'a>,
}

impl<'a> FilterField<'a> {
    /// The filter over `input`, a search whose placeholder says what it narrows, with a mark named `clear` for a screen
    /// reader.
    pub fn new(input: Input<'a>, clear: impl Into<Text<'a>>) -> Self {
        Self {
            input: input.or_placeholder(" ").datastar("on:keydown", ESCAPE),
            clear: clear.into(),
            attrs: Attrs::default(),
        }
    }
}

component!(FilterField);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_filter_clears_by_its_mark_and_by_escape() {
        let html = FilterField::new(
            Input::search("q")
                .placeholder("filter albums")
                .label("filter"),
            "clear",
        )
        .to_string();
        assert!(html.starts_with("<span class=\"filter\">"), "{html}");
        assert!(html.contains("placeholder=\"filter albums\""), "{html}");
        assert!(html.contains("data-on:keydown=\""), "{html}");
        assert!(html.contains("aria-label=\"clear\""), "{html}");
        let listening = FilterField::new(
            Input::search("q").datastar("on:keydown", "evt.key == 'Enter' && $go"),
            "clear",
        )
        .to_string();
        assert_eq!(listening.matches("data-on:keydown=").count(), 1);
        assert!(
            listening.contains("$go; evt.key == &#39;Escape&#39;"),
            "{listening}"
        );
        let bare = FilterField::new(Input::search("q"), "clear").to_string();
        assert!(
            bare.contains("placeholder=\" \""),
            "the mark shows while the placeholder does not, so there is always one: {bare}"
        );
    }
}
