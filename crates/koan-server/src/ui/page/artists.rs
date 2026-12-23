//! Artists: every artist the filters let through, in their order.

use askamastar::{Page, view};
use axum::response::Result;
use koan_core::db::queries::{self, ArtistQuery, ArtistRow};
use koan_core::shelves;
use koan_kit_web as kit;

use super::Section;
use super::artist::Artist;
use crate::ui::cx::Cx;
use crate::ui::frame::Frame;
use crate::ui::parts::browse::{self, Browse, Kind, Toolbar, browser};
use crate::ui::parts::count;
use crate::ui::parts::heart::{self, Hearts};
use crate::ui::parts::pieces::{self, Pieces};

browser! {
    /// The artists, as a [`Browse`] narrows and orders them, and whether all
    /// of them are drawn at once.
    Artists at "/artists", whole: bool
}

#[view("artists/page.html")]
pub(in crate::ui) struct ArtistsPage {
    frame: Frame,
    /// How many there are, and whether a filter chose them.
    total: u64,
    filtered: bool,
    toolbar: Toolbar,
    artists: Pieces<Vec<ArtistRow>>,
}

impl ArtistsPage {
    fn counted(&self) -> String {
        count(self.total, "artist", "artists")
    }

    fn albums(&self, a: &ArtistRow) -> String {
        count(a.album_count as u64, "album", "albums")
    }
}

impl Page for Artists {
    type Cx = Cx;
    type View = ArtistsPage;

    async fn load(&self, cx: &Cx) -> Result<ArtistsPage> {
        // The rest of a random order is of the same shuffle.
        let browse = Browse::from(self.clone()).seeded();
        let (by, whole) = (browse.clone(), self.whole);
        let read = cx.read(Section::Artists, move |db, cx| {
            // A filter goes by them, though no row has one.
            let hearts = Hearts::read(db, &cx.user, heart::Kind::Artist);
            let library = queries::library_stamp(db)?;
            let version = pieces::version(library, hearts.as_ref(), ());
            let by = ArtistQuery {
                limit: pieces::limit(whole),
                ..by.artists(cx.user.user_id, shelves::now())
            };
            let (artists, total) = queries::list_artists_counted(db, &by)?;
            let options = browse::options(&cx.ui, db, library);
            Ok((artists, total, version, options))
        });
        let (artists, total, version, options) = read.await?;
        let all: Self = browse.clone().into();
        Ok(ArtistsPage {
            frame: Frame::of(cx, Section::Artists, "Artists"),
            total,
            filtered: browse.filtered(),
            toolbar: Toolbar::of::<Self>(browse, Kind::Artists, options),
            artists: Pieces::of(artists, total, &all.whole(true), version, |artists| artists),
        })
    }
}
