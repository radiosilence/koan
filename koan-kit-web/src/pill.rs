//! A thing named in a collection: [`Pill`].

use std::fmt;

use askama::Template;

use crate::arg::{Text, address};
use crate::attrs::{Attrs, component};
use crate::icon::Glyph;

/// A thing on one line among others, linked to its page: `kit::Pill::new("Burial", url).icon(kit::icon::ARTIST)`.
///
/// For what has a name and no picture worth drawing, such as the artists on a shelf of records. Pills sit in a wrapping
/// row 8 pixels apart, `flex flex-wrap gap-2`. It names a thing, so it keeps its case, and a long name is cut short.
#[must_use = "a pill draws nothing until it is rendered"]
#[derive(Clone, Debug, Template)]
#[template(path = "pill.html")]
pub struct Pill<'a> {
    name: Text<'a>,
    href: Text<'a>,
    icon: Option<Glyph>,
    attrs: Attrs<'a>,
}

impl<'a> Pill<'a> {
    /// `name`, going to `href`.
    pub fn new(name: impl Into<Text<'a>>, href: impl fmt::Display) -> Self {
        Self {
            name: name.into(),
            href: address(href),
            icon: None,
            attrs: Attrs::default(),
        }
    }

    /// The glyph of its kind, before the name.
    pub fn icon(mut self, icon: Glyph) -> Self {
        self.icon = Some(icon);
        self
    }
}

component!(Pill);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pill_links_a_name() {
        assert_eq!(
            Pill::new("Mount Kimbie & friends", "/a/1").to_string(),
            "<a class=\"pill\" href=\"/a/1\"><span>Mount Kimbie &#38; friends</span></a>"
        );
    }
}
