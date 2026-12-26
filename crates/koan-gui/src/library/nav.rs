//! What the library pages keep beside the app's navigator: where each listing
//! was scrolled to, and the track whose details are open. Moves go to the
//! navigator, which the pages reach through this.

use std::collections::HashMap;

use koan_kit::app::*;

use crate::components::RowOffset;
use crate::navigator::Navigator;
pub use crate::navigator::Route as Page;

/// A place on a page that survives the page being laid out again: the item
/// at the top of the screen, named by what it shows, and how far into it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anchor {
    pub at: Anchored,
    pub offset: Pixels,
    /// Where the item was, for when it is gone: the place nearest it rather
    /// than the top.
    pub item_ix: usize,
    /// Left in the list of records rather than the tiles: an offset into a
    /// row of one means nothing in the other.
    pub as_list: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Anchored {
    Header,
    Heading(Heading),
    /// The row of records that starts with this one.
    Album {
        id: i64,
        features: bool,
    },
    Track(i64),
    /// The biography at the page's end.
    About,
}

/// A heading on a page, by what it heads rather than where it falls, since
/// headings come and go as sections do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heading {
    Section(koan_runtime::ReleaseSection),
    Features,
    Appearances,
}

/// A record's row went and came back as another: the page made for `from`
/// is now `to`'s.
pub struct Relinked {
    pub from: Page,
    pub to: Page,
}

impl EventEmitter<Relinked> for Nav {}

pub struct Nav {
    navigator: Entity<Navigator>,
    /// How far down each page was scrolled when it was left, put back when
    /// it is shown again.
    offsets: HashMap<Page, Pixels>,
    /// The same, for pages laid out in items of different heights.
    anchors: HashMap<Page, Anchor>,
    /// The same, for a list of rows (`RowList`): the row at the top and how
    /// far into it.
    places: HashMap<Page, RowOffset>,
    /// The track whose details are open over the page.
    pub info: Option<i64>,
    _navigator: Subscription,
}

impl Nav {
    pub fn new(navigator: Entity<Navigator>, cx: &mut Context<Self>) -> Self {
        // Pages observe this, so a move or a rewind reaches them through it.
        // A track's details belong to the page they were opened on.
        // A page that names a row keeps its place only while some history
        // can return to it: the row's id can come back as another record's.
        let watch = cx.observe(&navigator, |nav: &mut Self, navigator, cx| {
            nav.info = None;
            let navigator = navigator.read(cx);
            let kept = |page: &Page| !page.names_row() || navigator.holds(*page);
            nav.offsets.retain(|page, _| kept(page));
            nav.anchors.retain(|page, _| kept(page));
            nav.places.retain(|page, _| kept(page));
            cx.notify()
        });
        Self {
            navigator,
            offsets: HashMap::new(),
            anchors: HashMap::new(),
            places: HashMap::new(),
            info: None,
            _navigator: watch,
        }
    }

    /// The window's navigator, for links that lead from a page's rows.
    pub fn navigator(&self) -> Entity<Navigator> {
        self.navigator.clone()
    }

    pub fn current(&self, cx: &App) -> Page {
        self.navigator.read(cx).current()
    }

    pub fn open(&mut self, page: Page, cx: &mut Context<Self>) {
        self.navigator.update(cx, |nav, cx| {
            if nav.go(page) {
                cx.notify();
            }
        });
    }

    /// A record's row went and came back as another (`Navigator::relink`):
    /// its visits follow it, and the page made for it is kept as the new
    /// route's, so it keeps its scroll.
    pub fn relink(&mut self, from: Page, to: Page, cx: &mut Context<Self>) {
        cx.emit(Relinked { from, to });
        self.navigator.update(cx, |nav, cx| {
            nav.relink(from, to);
            cx.notify();
        });
    }

    pub fn offset(&self, page: Page) -> Option<Pixels> {
        self.offsets.get(&page).copied()
    }

    /// Not a change anyone redraws for, so it does not notify. A page keeps
    /// one kind of place: this replaces a row list's (`remember_place`).
    pub fn remember_offset(&mut self, page: Page, offset: Pixels) {
        self.places.remove(&page);
        self.offsets.insert(page, offset);
    }

    /// Where a page's row list was left, if it was left as a list.
    pub fn place(&self, page: Page) -> Option<RowOffset> {
        self.places.get(&page).copied()
    }

    /// A row list's place, kept as the row and how far into it, so it comes
    /// back to the same row whatever the rows' heights. Replaces an offset
    /// the page kept while drawn another way (`remember_offset`), which
    /// means nothing to a list.
    pub fn remember_place(&mut self, page: Page, place: RowOffset) {
        self.offsets.remove(&page);
        self.places.insert(page, place);
    }

    /// The page opens at its top next time: a shelf's "see all" opens its
    /// listing from the start.
    pub fn forget_place(&mut self, page: Page) {
        self.offsets.remove(&page);
        self.anchors.remove(&page);
        self.places.remove(&page);
    }

    pub fn anchor(&self, page: Page) -> Option<Anchor> {
        self.anchors.get(&page).copied()
    }

    pub fn remember_anchor(&mut self, page: Page, anchor: Anchor) {
        self.anchors.insert(page, anchor);
    }

    /// How many times the page has been sent back to its top from the
    /// sidebar; a page goes to its top when this moves.
    pub fn rewinds(&self, page: Page, cx: &App) -> u64 {
        u64::from(self.navigator.read(cx).rewinds(page))
    }

    pub fn show_info(&mut self, track: i64, cx: &mut Context<Self>) {
        self.info = Some(track);
        cx.notify();
    }

    pub fn close_info(&mut self, cx: &mut Context<Self>) {
        if self.info.take().is_some() {
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    use koan_kit::app::test::TestAppContext;

    /// A list's place comes back as the row it was, however far into that
    /// row it was scrolled: a row taller than any guess at it.
    #[koan_kit::app::test::test]
    fn a_place_deep_in_a_tall_row_keeps_the_row(cx: &mut TestAppContext) {
        let navigator = cx.new(|_| Navigator::default());
        let nav = cx.new(|cx| Nav::new(navigator, cx));
        let place = RowOffset {
            item_ix: 7,
            offset_in_item: Pixels::from(300.),
        };
        nav.update(cx, |nav, _| nav.remember_place(Page::Tracks, place));
        nav.read_with(cx, |nav, _| {
            assert_eq!(nav.place(Page::Tracks), Some(place))
        });
    }

    /// A page keeps the place of the view it was left in alone: the albums'
    /// tiles' offset is no place in their list, nor the other way round.
    #[koan_kit::app::test::test]
    fn a_page_keeps_one_kind_of_place(cx: &mut TestAppContext) {
        let navigator = cx.new(|_| Navigator::default());
        let nav = cx.new(|cx| Nav::new(navigator, cx));
        let place = RowOffset {
            item_ix: 3,
            offset_in_item: Pixels::from(10.),
        };
        nav.update(cx, |nav, _| {
            nav.remember_place(Page::Albums, place);
            nav.remember_offset(Page::Albums, Pixels::from(900.));
        });
        nav.read_with(cx, |nav, _| {
            assert_eq!(nav.place(Page::Albums), None, "left as tiles");
            assert_eq!(nav.offset(Page::Albums), Some(Pixels::from(900.)));
        });
        nav.update(cx, |nav, _| nav.remember_place(Page::Albums, place));
        nav.read_with(cx, |nav, _| {
            assert_eq!(nav.offset(Page::Albums), None, "left as a list");
            assert_eq!(nav.place(Page::Albums), Some(place));
        });
    }
}
