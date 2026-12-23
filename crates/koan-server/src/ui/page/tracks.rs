//! Tracks: every track the filters let through, a page at a time. Picking
//! one plays on through the page.

use askamastar::{Address, Page, view};
use axum::response::Result;
use koan_core::db::queries;
use koan_core::shelves;
use koan_kit_web as kit;

use super::Section;
use crate::ui::cx::Cx;
use crate::ui::frame::Frame;
use crate::ui::parts::browse::{self, Browse, Kind, Toolbar, browser};
use crate::ui::parts::count;
use crate::ui::parts::track::{Row, Rows};

/// Tracks on one page of the track browser.
const PAGE: u32 = 200;

browser! {
    /// The tracks, as a [`Browse`] narrows and orders them, and which page of
    /// them, from 0.
    Tracks at "/tracks", page: u32
}

#[view("tracks/page.html")]
pub(in crate::ui) struct TracksPage {
    frame: Frame,
    total: u64,
    toolbar: Toolbar,
    rows: Vec<Row>,
    previous: Option<Tracks>,
    next: Option<Tracks>,
}

impl TracksPage {
    fn counted(&self) -> String {
        count(self.total, "track", "tracks")
    }
}

impl Page for Tracks {
    type Cx = Cx;
    type View = TracksPage;

    async fn load(&self, cx: &Cx) -> Result<TracksPage> {
        let browse = Browse::from(self.clone());
        let (by, first) = (browse.clone(), self.page.saturating_mul(PAGE));
        let read = cx.read(Section::Tracks, move |db, cx| {
            let listing = by.tracks(cx.user.user_id, shelves::now());
            let total = listing.count(db)?;
            let tracks = listing.page(db, PAGE, first)?;
            let rows = Rows::read(db, &cx.user, &tracks).numbered(tracks, first as usize + 1);
            let options = browse::options(&cx.ui, db, queries::library_stamp(db)?);
            Ok((total, rows, options))
        });
        let (total, rows, options) = read.await?;
        let page = |n| self.clone().page(n);
        Ok(TracksPage {
            frame: Frame::of(cx, Section::Tracks, "Tracks"),
            total,
            toolbar: Toolbar::of::<Self>(browse, Kind::Tracks, options),
            rows,
            previous: self.page.checked_sub(1).map(page),
            next: (u64::from(first) + u64::from(PAGE) < total).then(|| page(self.page + 1)),
        })
    }
}
