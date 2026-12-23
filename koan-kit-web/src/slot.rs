//! Children for a component, written in the template that places it.
//!
//! askama resolves `{% include %}`, `{% import %}` and `{% extends %}` against the app's own template directories,
//! so a crate's templates cannot hold an app's markup. A filter block can: askama renders the block's markup, escaping
//! its values as everywhere, and hands it to the filter marked safe. `kit::wrap` takes it and puts it inside the
//! component it is given:
//!
//! ```html
//! {% filter kit::wrap(kit::Sheet::new("add", "add a download").close("close")) %}
//!   <form action="/downloads" method="post">…</form>
//! {% endfilter %}
//! ```
//!
//! Only a filter block's content, or a value a template has marked `|safe`, can arrive here: what the filter takes is
//! askama's `Safe`, so a plain string cannot be passed off as markup.
//!
//! The component is drawn first, with a [`Slot`] where the block goes, and the block is then written there, straight on to
//! the page. So what is in it can tell where on the page it is, as a part of an askamastar page has to for it to be sent
//! by itself.

use std::fmt::{self, Display, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use askama::filters::{HtmlSafe, Safe};

use crate::arg::Markup;

/// A component with a slot for markup: a sheet's body, a disclosure's, a notice's words, a field's control.
pub trait Wrap {
    /// The component holding `content`.
    #[must_use]
    fn wrap(self, content: Markup) -> Self;
}

/// A component around the block of a template, as [`wrap`] draws it.
pub struct Wrapped<T> {
    before: String,
    /// None for a component that looked at what it holds, such as a list that says when it is empty. It was given the
    /// block's markup, and all of it is in `before`.
    block: Option<T>,
    after: String,
}

impl<T: Display> Wrapped<T> {
    fn new(component: impl Wrap + Clone + Display, block: T) -> Result<Self, fmt::Error> {
        let slot = Slot::default();
        let mut around = Around::default();
        let empty = component.clone().wrap(Markup::slot(slot.clone()));
        around.slot = slot;
        write!(around, "{empty}")?;
        if around.slot.is(State::Placed) {
            return Ok(Self {
                before: around.before,
                block: Some(block),
                after: around.after,
            });
        }
        let mut content = String::new();
        write!(content, "{block}")?;
        let full = component.wrap(Markup::kit(content));
        Ok(Self {
            before: full.to_string(),
            block: None,
            after: String::new(),
        })
    }
}

impl<T: Display> Display for Wrapped<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.before)?;
        if let Some(block) = &self.block {
            block.fmt(f)?;
        }
        f.write_str(&self.after)
    }
}

impl<T: Display> HtmlSafe for Wrapped<T> {}

/// What a component is given in place of a block, to see where it writes it. It is atomic only for a component that has
/// one to be [`Send`].
#[derive(Clone, Debug, Default)]
pub(crate) struct Slot(Arc<AtomicU8>);

#[derive(Clone, Copy)]
#[repr(u8)]
enum State {
    /// Nothing has been done with it. This is the default.
    Untouched,
    /// It is being written, on something that has not taken it.
    Offered,
    /// It was written once, on what is drawn [`Around`] it.
    Placed,
    /// It was looked at, or written more than once or on something else, so what is in the block is needed.
    Wanted,
}

impl Slot {
    /// What is in it, which a component that asks is given in the end.
    pub(crate) fn look(&self) -> &'static str {
        self.set(State::Wanted);
        ""
    }

    fn is(&self, state: State) -> bool {
        self.0.load(Ordering::Relaxed) == state as u8
    }

    fn set(&self, state: State) {
        self.0.store(state as u8, Ordering::Relaxed);
    }
}

impl Display for Slot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let is_first = self.is(State::Untouched);
        self.set(State::Offered);
        f.write_str("")?;
        if !(is_first && self.is(State::Placed)) {
            self.set(State::Wanted);
        }
        Ok(())
    }
}

/// What a component is drawn on to find what is before its slot, and what is after it.
#[derive(Default)]
struct Around {
    slot: Slot,
    before: String,
    after: String,
}

impl Write for Around {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if self.slot.is(State::Offered) {
            self.slot.set(State::Placed);
        } else if self.slot.is(State::Placed) {
            self.after.push_str(text);
        } else {
            self.before.push_str(text);
        }
        Ok(())
    }
}

pub use filter::wrap;

#[expect(
    missing_docs,
    clippy::missing_errors_doc,
    clippy::inline_always,
    reason = "askama's filter_fn writes the filter as a struct and a builder, with no docs of its own"
)]
mod filter {
    use super::{Display, HtmlSafe, Safe, Wrap, Wrapped};

    /// The filter: `{% filter kit::wrap(component) %}…{% endfilter %}` draws the component with the block inside it.
    ///
    /// # Errors
    ///
    /// None of its own: it fails only where rendering the block's content does.
    #[askama::filter_fn]
    pub fn wrap<T: Display + Copy, C: Wrap + Clone + HtmlSafe>(
        content: &Safe<T>,
        _: &dyn askama::Values,
        component: C,
    ) -> askama::Result<Wrapped<T>> {
        Ok(Wrapped::new(component, content.0)?)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use askama::Template;

    use super::*;
    use crate::{Card, Choices, Disclosure, Empty, List, Sheet, TopBar};

    /// Text that notes how much of the page is before it.
    struct Noted {
        length: Rc<Cell<usize>>,
        at: Rc<Cell<Option<usize>>>,
    }

    impl Display for Noted {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            self.at.set(Some(self.length.get()));
            f.write_str("noted")
        }
    }

    /// A page that says how long it is as it is written.
    #[derive(Default)]
    struct Page {
        html: String,
        length: Rc<Cell<usize>>,
    }

    impl Write for Page {
        fn write_str(&mut self, text: &str) -> fmt::Result {
            self.html.push_str(text);
            self.length.set(self.html.len());
            Ok(())
        }
    }

    #[derive(Template)]
    #[template(
        ext = "html",
        source = "<p>page</p>{% filter crate::wrap(TopBar::new(\"<app>\", \"/\")) %}<nav>{% filter crate::wrap(Card::new(\"a card\")) %}<b>{{ noted }}</b>{% endfilter %}</nav>{% endfilter %}"
    )]
    struct Nested {
        noted: Noted,
    }

    #[test]
    fn a_block_is_written_where_it_goes_on_the_page() {
        let mut page = Page::default();
        let at = Rc::new(Cell::new(None));
        let noted = Noted {
            length: Rc::clone(&page.length),
            at: Rc::clone(&at),
        };
        Nested { noted }.render_into(&mut page).unwrap();
        assert_eq!(at.get(), page.html.find("noted"), "{}", page.html);
        assert_eq!(page.html.matches("noted").count(), 1, "{}", page.html);
    }

    #[test]
    fn it_is_drawn_as_if_the_component_had_held_it() {
        fn check(component: impl Wrap + Clone + Display, block: &str) {
            let held = component.clone().wrap(Markup::kit(block.to_owned()));
            let wrapped = Wrapped::new(component, block).unwrap();
            assert_eq!(wrapped.to_string(), held.to_string());
        }
        for block in [
            "",
            " \n ",
            "<li>x</li>",
            "<summary>s</summary><p>x</p>",
            "<input autofocus>",
        ] {
            check(Card::new("card"), block);
            check(Choices::new("choices").empty("none"), block);
            check(Disclosure::new("more"), block);
            check(Empty::new("nothing"), block);
            check(List::default().empty("none"), block);
            check(Sheet::new("sheet", "sheet").close("close"), block);
            check(TopBar::new("app", "/"), block);
        }
    }

    /// A component of an app's own, which writes what it holds twice, or as a string of its own.
    #[derive(Clone)]
    struct Own {
        content: Markup,
        times: usize,
    }

    impl Wrap for Own {
        fn wrap(mut self, content: Markup) -> Self {
            self.content = content;
            self
        }
    }

    impl Display for Own {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            let text = self.content.to_string();
            write!(f, "<i>{text}</i>")?;
            (0..self.times).try_for_each(|_| write!(f, "<b>{}</b>", self.content))
        }
    }

    #[test]
    fn one_that_does_anything_else_with_it_is_given_it() {
        for times in 0..3 {
            let own = Own {
                content: Markup::default(),
                times,
            };
            let html = Wrapped::new(own, "x").unwrap().to_string();
            assert_eq!(html, format!("<i>x</i>{}", "<b>x</b>".repeat(times)));
        }
    }
}
