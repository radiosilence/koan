//! Markup as a test compares it.

use std::fmt::Display;

pub(crate) trait Flat: Display {
    /// It with each run of whitespace as one space, and none before the end of a tag, so that a
    /// test does not depend on where a template's lines break.
    fn flat(&self) -> String {
        let html = self.to_string();
        let words: Vec<_> = html.split_whitespace().collect();
        words.join(" ").replace(" >", ">")
    }
}

impl<T: Display> Flat for T {}
