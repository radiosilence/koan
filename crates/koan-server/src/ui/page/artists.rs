//! Artists: every artist the filters let through, in their order. A page has
//! the first of them and grows as it is scrolled, as Albums does.

use askamastar::{Address, Page, view};
use axum::response::Result;
use koan_core::db::queries::{self, ArtistQuery, ArtistRow};
use koan_core::shelves;
use koan_kit_web as kit;

use super::Section;
use super::artist::Artist;
use crate::html::Html;
use crate::ui::cx::Cx;
use crate::ui::frame::Frame;
use crate::ui::parts::browse::{self, Browse, Kind, Toolbar, browser};
use crate::ui::parts::count;

/// Artists on a page as it opens, and how many more each time its end is near.
const PAGE: u32 = 150;

browser! {
    /// The artists, as a [`Browse`] narrows and orders them, and how many of
    /// them are shown.
    Artists at "/artists", #[default(PAGE)] shown: u32
}

#[view("artists/page.html")]
pub(in crate::ui) struct ArtistsPage {
    frame: Frame,
    /// How many the filters let through, where any is on.
    found: Option<u64>,
    toolbar: Toolbar,
    artists: Vec<ArtistRow>,
    /// The link to the page with more of them.
    more: Option<Html>,
}

impl ArtistsPage {
    fn counted(&self, found: &u64) -> String {
        count(*found, "artist", "artists")
    }

    fn albums(&self, a: &ArtistRow) -> String {
        count(a.album_count as u64, "album", "albums")
    }
}

impl Page for Artists {
    type Cx = Cx;
    type View = ArtistsPage;

    async fn load(&self, cx: &Cx) -> Result<ArtistsPage> {
        let browse = Browse::from(self.clone());
        let (by, shown) = (browse.clone(), self.shown);
        let read = cx.read(Section::Artists, move |db, cx| {
            let by = ArtistQuery {
                limit: Some(shown),
                ..by.artists(cx.user.user_id, shelves::now())
            };
            let (artists, total) = queries::list_artists_counted(db, &by)?;
            Ok((artists, total, browse::options(&cx.ui, db)))
        });
        let (artists, total, options) = read.await?;
        let further = || self.clone().shown(shown.saturating_add(PAGE)).more();
        Ok(ArtistsPage {
            frame: Frame::of(cx, Section::Artists, "Artists"),
            found: browse.filtered().then_some(total),
            toolbar: Toolbar::of::<Self>(browse, Kind::Artists, options),
            artists,
            more: (u64::from(shown) < total).then(further),
        })
    }
}
