//! A list of rows to choose from: [`Choices`].

use askama::Template;

use crate::arg::{Content, Markup, Text};
use crate::attrs::{Attrs, component};
use crate::slot::Wrap;

/// A scrolling list of rows, each a choice: `kit::Choices::new("folders").choice(kit::Button::bordered(name).get(url))`.
///
/// For a picker whose list may be long, such as a folder's contents or the albums to move images into. It scrolls
/// within 40% of the window's height, so what stands around it stays in place, and a `max-h-*` in
/// [`class`](Self::class) changes that. Each row is a [`Button`](crate::Button) or a [`Link`](crate::Link) that acts on
/// the press, or a [`Check`](crate::Check) that a form sends; whatever its weight, it is drawn across the whole row,
/// keeps its case, since it names a thing, and wraps rather than being cut short. A link to the choice already made
/// takes `current(true)`.
///
/// Rows a template builds with a loop are the markup of a `{% filter kit::wrap(choices) %}` block, `<li>` elements each
/// holding one control, after those given. With nothing in it, it draws its [`empty`](Self::empty) words, if given, as
/// a compact [`Empty`](crate::Empty). For values to read rather than choose, [`List`](crate::List).
#[must_use = "choices draw nothing until they are rendered"]
#[derive(Clone, Debug, Template)]
#[template(path = "choices.html")]
pub struct Choices<'a> {
    label: Text<'a>,
    given: Vec<Markup>,
    rows: Markup,
    empty: Text<'a>,
    attrs: Attrs<'a>,
}

impl<'a> Choices<'a> {
    /// None yet, the list named `label` for a screen reader.
    pub fn new(label: impl Into<Text<'a>>) -> Self {
        Self {
            label: label.into(),
            given: Vec::new(),
            rows: Markup::default(),
            empty: Text::default(),
            attrs: Attrs::default(),
        }
    }

    /// A row, after those already given: a [`Button`](crate::Button), a [`Link`](crate::Link) or a
    /// [`Check`](crate::Check).
    pub fn choice(mut self, control: impl Into<Markup>) -> Self {
        self.given.push(control.into());
        self
    }

    /// What it says when there is nothing to choose: `"this folder is empty"`.
    pub fn empty(mut self, words: impl Into<Text<'a>>) -> Self {
        self.empty = words.into();
        self
    }

    fn is_empty(&self) -> bool {
        self.given.is_empty() && self.rows.as_str().trim().is_empty()
    }

    /// The words that stand in its place.
    fn instead(&self) -> Option<Content<'_>> {
        self.empty
            .present()
            .map(|words| crate::Empty::new(words).compact().into())
    }
}

impl Wrap for Choices<'_> {
    fn wrap(mut self, content: Markup) -> Self {
        self.rows = content;
        self
    }
}

component!(Choices);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Button, Check};

    #[test]
    fn each_choice_is_a_row_of_a_named_list() {
        let html = Choices::new("folders")
            .choice(Button::bordered("Films & TV").get("/browse?films"))
            .choice(Check::radio("to", "a1", "Holiday"))
            .wrap(Markup::kit("<li><a href=\"/x\">x</a></li>".into()))
            .to_string();
        assert!(
            html.starts_with("<ul class=\"choices\" aria-label=\"folders\"><li><button"),
            "{html}"
        );
        assert!(html.contains("Films &#38; TV"), "{html}");
        assert_eq!(html.matches("<li>").count(), 3, "{html}");
    }

    #[test]
    fn nothing_to_choose_says_so() {
        let empty = Choices::new("folders").id("folders");
        assert_eq!(empty.to_string(), "<div id=\"folders\"></div>");
        let html = empty.empty("this folder is <empty>").to_string();
        assert!(
            html.starts_with("<div id=\"folders\">")
                && html.contains("this folder is &#60;empty&#62;"),
            "a patch finds it by its id either way: {html}"
        );
    }
}
