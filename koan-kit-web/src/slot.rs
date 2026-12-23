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
//! The component is drawn first, and the block is then written where that has its content, straight on to the page. So a
//! part of an askamastar page that is in the block is there just as it was written, which it has to be to be sent by itself.

use std::fmt::{self, Display, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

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
    /// None for a component that has to know what it holds, such as a list that says when it is empty. All of it is in
    /// `before`.
    block: Option<T>,
    after: String,
}

impl<T: Display> Wrapped<T> {
    fn new(component: impl Wrap + Clone + Display, block: T) -> Result<Self, fmt::Error> {
        let slot = Slot::default();
        let empty = component.clone().wrap(Markup::slot(slot.clone()));
        let mut around = Around::default();
        write!(around, "{empty}")?;
        let Around { html, slots } = &mut around;
        if let [slot_at] = slots[..]
            && !html.contains(SLOT)
            && !slot.is_looked_at.load(Ordering::Relaxed)
        {
            let after = html.split_off(slot_at);
            return Ok(Self {
                before: around.html,
                block: Some(block),
                after,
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

/// What stands for a block that is yet to be written. No HTML has one.
const SLOT: char = '\0';

/// What a component is given to hold in place of such a block.
#[derive(Clone, Debug, Default)]
pub(crate) struct Slot {
    /// Whether the component asked what is in it. It is atomic only for a component to be [`Send`].
    is_looked_at: Arc<AtomicBool>,
}

impl Slot {
    /// What is in it, which a component that asks is given in the end.
    pub(crate) fn look(&self) -> &'static str {
        self.is_looked_at.store(true, Ordering::Relaxed);
        ""
    }
}

impl Display for Slot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_char(SLOT)
    }
}

/// What a component is drawn on to find where in it its slot is.
#[derive(Default)]
struct Around {
    html: String,
    slots: Vec<usize>,
}

impl Write for Around {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.html.push_str(text);
        Ok(())
    }

    /// A slot comes as a character only where the component writes it here. In anything that is made of it first, it is
    /// part of a text.
    fn write_char(&mut self, c: char) -> fmt::Result {
        if c == SLOT {
            self.slots.push(self.html.len());
        } else {
            self.html.push(c);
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
    use askama::Template;

    use super::*;
    use crate::{Card, Choices, Disclosure, Empty, List, Sheet, TopBar};

    /// Writes a character as one, as a part of an askamastar page does to find out if it is written straight on to it.
    struct Part;

    impl Display for Part {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_char('*')
        }
    }

    impl HtmlSafe for Part {}

    /// A page that notes where a character came as one.
    #[derive(Default)]
    struct Page {
        html: String,
        chars: Vec<usize>,
    }

    impl Write for Page {
        fn write_str(&mut self, text: &str) -> fmt::Result {
            self.html.push_str(text);
            Ok(())
        }

        fn write_char(&mut self, c: char) -> fmt::Result {
            self.chars.push(self.html.len());
            self.html.push(c);
            Ok(())
        }
    }

    #[derive(Template)]
    #[template(
        ext = "html",
        source = "<p>page</p>{% filter crate::wrap(TopBar::new(\"<app>\", \"/\")) %}<nav>{% filter crate::wrap(Card::new(\"a card\")) %}<b>{{ part }}</b>{% endfilter %}</nav>{% endfilter %}"
    )]
    struct Nested {
        part: Part,
    }

    #[test]
    fn a_block_is_written_straight_on_to_the_page() {
        let mut page = Page::default();
        Nested { part: Part }.render_into(&mut page).unwrap();
        assert_eq!(page.html.matches("<b>*</b>").count(), 1, "{}", page.html);
        assert_eq!(page.chars, [page.html.find('*').unwrap()], "{}", page.html);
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
