//! Artists: every artist the filters let through, in their order.

use askamastar::{Page, view};
use axum::response::Result;
use koan_core::db::queries::{self, ArtistRow};
use koan_core::shelves;
use koan_kit_web as kit;

use super::Section;
use super::artist::Artist;
use crate::ui::cx::Cx;
use crate::ui::frame::Frame;
use crate::ui::parts::browse::{self, Browse, Kind, Toolbar, browser};
use crate::ui::parts::count;

browser! {
    /// The artists, as a [`Browse`] narrows and orders them.
    Artists at "/artists"
}

#[view("artists/page.html")]
pub(in crate::ui) struct ArtistsPage {
    frame: Frame,
    filtered: bool,
    toolbar: Toolbar,
    artists: Vec<ArtistRow>,
}

impl ArtistsPage {
    fn albums(&self, a: &ArtistRow) -> String {
        count(a.album_count as u64, "album", "albums")
    }
}

impl Page for Artists {
    type Cx = Cx;
    type View = ArtistsPage;

    async fn load(&self, cx: &Cx) -> Result<ArtistsPage> {
        let browse = Browse::from(self.clone());
        let by = browse.clone();
        let read = cx.read(Section::Artists, move |db, cx| {
            let artists = queries::list_artists(db, &by.artists(cx.user.user_id, shelves::now()))?;
            Ok((artists, browse::options(&cx.ui, db)))
        });
        let (artists, options) = read.await?;
        Ok(ArtistsPage {
            frame: Frame::of(cx, Section::Artists, "Artists"),
            filtered: browse.filtered(),
            toolbar: Toolbar::of::<Self>(browse, Kind::Artists, options),
            artists,
        })
    }
}
