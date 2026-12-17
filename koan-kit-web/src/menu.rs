//! A menu: rows of actions in a panel over the page.

use askama::Template;

use crate::arg::{Markup, Text};
use crate::attrs::{Attrs, component};
use crate::button::Button;
use crate::slot::Wrap;

/// Focuses the first row as the menu opens, so the arrow keys have somewhere to start.
const OPENED: &str =
    "evt.newState == 'open' && el.querySelector('[role=menuitem]:not(:disabled)')?.focus()";

/// Moves through the rows with the arrow keys, Home and End, round from either end to the other.
const KEYS: &str = "(i => (at => (n => n == null || (evt.preventDefault(), i.at(n % i.length)?.focus()))\
    ({ArrowDown: at + 1, ArrowUp: at > 0 ? at - 1 : -1, Home: 0, End: -1}[evt.key]))(i.indexOf(document.activeElement)))\
    ([...el.querySelectorAll('[role=menuitem]:not(:disabled)')])";

/// Closes once a row is chosen.
const CHOSEN: &str = "evt.target.closest('[role=menuitem]') && el.hidePopover()";

/// What a [`Menu`] holds, in order.
#[derive(Clone, Debug)]
enum Row<'a> {
    Item(Box<Button<'a>>),
    Heading(Text<'a>),
    Separator,
}

/// Rows of actions over the page: `kit::Menu::new("track-1", "track").item(kit::Button::standard("play next").post(url))`.
///
/// A [`Button`] opens it with [`opens_menu`](Button::opens_menu), and it sits under that button, turning to the side with
/// room. The arrow keys, Home and End move through the rows; choosing one, Escape and a press outside close it. Each
/// item is a button of any weight, drawn as a row: one that goes somewhere takes [`href`](Button::href), one that cannot
/// be undone [`bad`](Button::bad). A row named for something from outside the app keeps its case with
/// `.class("normal-case")`.
#[must_use = "a menu draws nothing until it is rendered"]
#[derive(Clone, Debug, Template)]
#[template(path = "menu.html")]
pub struct Menu<'a> {
    label: Text<'a>,
    rows: Vec<Row<'a>>,
    content: Markup,
    manual: bool,
    attrs: Attrs<'a>,
}

impl<'a> Menu<'a> {
    /// An empty menu with the id a button opens it by, named `label` for a screen reader.
    pub fn new(id: impl Into<Text<'a>>, label: impl Into<Text<'a>>) -> Self {
        let mut attrs = Attrs::default();
        attrs.set_id(id.into());
        Self {
            label: label.into(),
            rows: Vec::new(),
            content: Markup::default(),
            manual: false,
            attrs,
        }
    }

    /// A row doing what `button` does.
    pub fn item(mut self, button: Button<'a>) -> Self {
        self.rows
            .push(Row::Item(Box::new(button.attr("role", "menuitem"))));
        self
    }

    /// What the rows after it are about: the thing the menu acts on, or a group's name. It keeps its case.
    pub fn heading(mut self, words: impl Into<Text<'a>>) -> Self {
        self.rows.push(Row::Heading(words.into()));
        self
    }

    /// A rule between two groups of rows.
    pub fn separator(mut self) -> Self {
        self.rows.push(Row::Separator);
        self
    }

    /// Filled, placed, opened and closed by the page's own script rather than by a button: one menu for every row of a
    /// list, opened at the pointer. The script sets `left` and `top`, calls `showPopover()`, and keeps its own keys.
    pub fn manual(mut self) -> Self {
        self.manual = true;
        self
    }
}

impl Wrap for Menu<'_> {
    /// Rows a template writes itself, after those given as props: a `<button role="menuitem">`, `<p class="heading">` or
    /// `<hr>` each.
    fn wrap(mut self, content: Markup) -> Self {
        self.content = content;
        self
    }
}

component!(Menu);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_menu_is_a_popover_of_items_a_button_opens() {
        let menu = Menu::new("track-1", "track")
            .heading("Archangel")
            .item(Button::standard("play next").post("/next?a='b'"))
            .separator()
            .item(Button::standard("remove").bad().post("/remove"))
            .to_string();
        assert!(
            menu.starts_with(
                "<div class=\"menu\" popover role=\"menu\" aria-label=\"track\" id=\"track-1\""
            ),
            "{menu}"
        );
        assert!(
            menu.contains("<p class=\"heading\">Archangel</p>"),
            "{menu}"
        );
        assert_eq!(menu.matches("role=\"menuitem\"").count(), 2, "{menu}");
        assert!(menu.contains("<hr>"), "{menu}");
        let opener = Button::quiet("more").opens_menu("track-1").to_string();
        assert!(
            opener.contains(
                "commandfor=\"track-1\" command=\"toggle-popover\" aria-haspopup=\"menu\""
            ),
            "{opener}"
        );
    }

    #[test]
    fn a_menu_the_script_runs_carries_no_expressions() {
        let menu = Menu::new("track-menu", "track").manual().to_string();
        assert!(menu.contains("popover=\"manual\""), "{menu}");
        assert!(!menu.contains("data-on"), "{menu}");
    }
}
