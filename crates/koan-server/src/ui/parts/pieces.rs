//! A long list in pieces. A page has the first of them, and the rest comes by
//! itself and is put after them a piece at a time (`Address::rest`): a phone
//! that is given thousands of rows at once hears no tap until it has laid them
//! out. `.in-pieces` in the stylesheet has the browser pass over those that are
//! out of sight.

use std::hash::{DefaultHasher, Hash, Hasher as _};

use askamastar::Address;
use koan_core::db::queries::LibraryStamp;

use super::heart::Hearts;
use crate::html::Html;

/// Items in a piece. A piece of tiles is a grid of its own, so this divides by
/// every number of columns that the stylesheet gives it.
const PIECE: usize = 24;
/// Pieces that a page has as it opens: more than a large window shows.
const FIRST: usize = 3;
/// Items that a page has as it opens.
pub(in crate::ui) const SHOWN: u32 = (PIECE * FIRST) as u32;

/// The `id` of the element that the rest is put in, for the template.
pub(in crate::ui) const REST: &str = "rest";

/// How many items a page reads: the first of them, or `whole`, all there are.
pub(in crate::ui) fn limit(whole: bool) -> Option<u32> {
    (!whole).then_some(SHOWN)
}

/// A list in pieces, each drawn as a `P`.
pub(in crate::ui) struct Pieces<P> {
    pub(in crate::ui) first: Vec<P>,
    pub(in crate::ui) others: Vec<P>,
    /// The link to all of them, where these are not.
    pub(in crate::ui) rest: Option<Html>,
}

impl<P> Pieces<P> {
    /// `items` of the `total` there are, all of which are at `whole`. `draw`
    /// makes a piece of some of them.
    pub(in crate::ui) fn of<T>(
        items: Vec<T>,
        total: u64,
        whole: &impl Address,
        version: u64,
        draw: impl Fn(Vec<T>) -> P,
    ) -> Self {
        let is_part = items.len() == PIECE * FIRST && total > u64::from(SHOWN);
        let mut items = items.into_iter().peekable();
        let mut first = Vec::new();
        while items.peek().is_some() {
            first.push(draw(items.by_ref().take(PIECE).collect()));
        }
        let others = first.split_off(FIRST.min(first.len()));
        Self {
            first,
            others,
            rest: is_part.then(|| whole.rest(REST, version)),
        }
    }

    pub(in crate::ui) fn is_empty(&self) -> bool {
        self.first.is_empty()
    }
}

/// Another number once anything in the library, any of `hearts` or `also` is
/// another, so that a page's list is asked for again.
pub(in crate::ui) fn version(
    library: LibraryStamp,
    hearts: Option<&Hearts>,
    also: impl Hash,
) -> u64 {
    let mut version = DefaultHasher::new();
    (library.key(), hearts.map(Hearts::version), also).hash(&mut version);
    version.finish()
}
