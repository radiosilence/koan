//! A drawer: a panel along the page's trailing edge, over the page without taking it over.

use askama::Template;

use crate::arg::{Content, Markup, Text};
use crate::attrs::{Attrs, component};
use crate::button::Button;
use crate::slot::Wrap;

/// Closes once a link in it is followed here, since the page it leads to is under the drawer. One opened elsewhere, as
/// with a modifier held, leaves it open.
const FOLLOWED: &str = "evt.target.closest('a[href]') && !(evt.metaKey || evt.ctrlKey || evt.shiftKey || evt.altKey) && el.hidePopover()";

/// A panel along the trailing edge, across a phone's whole width: what is waiting, a queue, whatever is looked at beside
/// the page rather than instead of it. `kit::Drawer::new("waiting", "notifications").close("close")`.
///
/// A [`Button`] opens and closes it with [`opens_drawer`](Button::opens_drawer), with no script. The page behind is not
/// dimmed and is still live: a press on it, Escape and [`close`](Self::close) close the drawer, and so does following a
/// link in it. A task that has to be finished or given up is a [`Sheet`](crate::Sheet).
///
/// Its body is [`body`](Self::body), or the markup of a `{% filter kit::wrap(drawer) %}` block. Whether it is open is
/// known to the browser alone, so what it holds can be patched while it is.
#[must_use = "a drawer draws nothing until it is rendered"]
#[derive(Clone, Debug, Template)]
#[template(path = "drawer.html")]
pub struct Drawer<'a> {
    title: Text<'a>,
    close: Text<'a>,
    body: Content<'a>,
    actions: Vec<Button<'a>>,
    attrs: Attrs<'a>,
}

impl<'a> Drawer<'a> {
    /// A drawer with the id its button names, headed `title`.
    pub fn new(id: impl Into<Text<'a>>, title: impl Into<Text<'a>>) -> Self {
        let mut attrs = Attrs::default();
        attrs.set_id(id.into());
        Self {
            title: title.into(),
            close: Text::default(),
            body: Content::default(),
            actions: Vec::new(),
            attrs,
        }
    }

    /// A button in its head that closes it, saying `label`. Across a phone there is no page left to press, so a drawer
    /// has one.
    pub fn close(mut self, label: impl Into<Text<'a>>) -> Self {
        self.close = label.into();
        self
    }

    /// What it holds: words, or markup the handler rendered.
    pub fn body(mut self, body: impl Into<Content<'a>>) -> Self {
        self.body = body.into();
        self
    }

    /// An action on all of what it holds, in its head before [`close`](Self::close): `kit::Button::quiet("clear")`.
    pub fn action(mut self, button: Button<'a>) -> Self {
        self.actions.push(button);
        self
    }
}

impl Wrap for Drawer<'_> {
    fn wrap(mut self, content: Markup) -> Self {
        self.body = content.into();
        self
    }
}

component!(Drawer);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flat::Flat as _;

    #[test]
    fn a_drawer_is_a_popover_a_button_opens() {
        let drawer = Drawer::new("waiting", "notifications")
            .close("close")
            .body("<b>")
            .flat();
        assert!(
            drawer.starts_with(
                "<div class=\"drawer\" popover role=\"dialog\" aria-labelledby=\"waiting-title\" id=\"waiting\""
            ),
            "{drawer}"
        );
        assert!(
            drawer.contains("commandfor=\"waiting\" command=\"hide-popover\" autofocus>close<"),
            "{drawer}"
        );
        assert!(
            drawer.contains("<section>&#60;b&#62;</section>"),
            "{drawer}"
        );
        let opener = Button::quiet("notifications")
            .opens_drawer("waiting")
            .to_string();
        assert!(
            opener.contains(
                "commandfor=\"waiting\" command=\"toggle-popover\" aria-haspopup=\"dialog\""
            ),
            "{opener}"
        );
    }

    #[test]
    fn a_drawer_with_no_close_focuses_its_title() {
        let drawer = Drawer::new("queue", "queue").flat();
        assert!(
            drawer.contains("<h2 id=\"queue-title\" tabindex=\"-1\" autofocus>queue</h2>"),
            "{drawer}"
        );
        assert!(!drawer.contains("actions"), "{drawer}");
    }
}
