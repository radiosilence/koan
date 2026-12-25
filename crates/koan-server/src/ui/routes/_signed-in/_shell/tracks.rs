//! Tracks: every track the filters let through, a page at a time. Picking
//! one plays on through the page.

use askamastar::{Address, Page, get, view};
use axum::response::Result;
use koan_core::db::queries;
use koan_core::shelves;
use koan_kit_web as kit;

use crate::ui::cx::Cx;
use crate::ui::frame::Frame;
use crate::ui::frame::Section;
use crate::ui::parts::browse::{self, Browse, Kind, Sort, Toolbar, browser};
use crate::ui::parts::count;
use crate::ui::parts::track::{Row, Rows};

/// Tracks on one page of the track browser.
const PAGE: u32 = 200;

/// The tracks, as a [`Browse`] narrows and orders them, and which page of
/// them, from 0.
#[get("/tracks")]
pub struct Tracks {
    pub sort: Option<Sort>,
    pub seed: Option<i64>,
    pub q: String,
    #[serde(deserialize_with = "crate::ui::parts::browse::flag")]
    pub fav: bool,
    #[serde(deserialize_with = "crate::ui::parts::browse::flag")]
    pub recent: bool,
    #[serde(deserialize_with = "crate::ui::parts::browse::flag")]
    pub lossless: bool,
    pub codec: String,
    pub from: Option<i32>,
    pub to: Option<i32>,
    pub genre: String,
    pub page: u32,
}

browser!(Tracks, page);

#[view("_signed-in/_shell/tracks/page.html")]
pub struct TracksPage {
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
