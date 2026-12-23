//! Library: the library's own lists, which the sidebar shows as links and a
//! phone, with one tab for them all, as this page; and for an admin, the
//! rescan, the covers and the counts, each a part that follows what it shows.

use askamastar::{Live, Page, Part as _, get, view};
use axum::response::Result;
use koan_kit_web as kit;

use super::Section;
use super::favourites::Favourites;
use super::history::History;
use super::playlists::Playlists;
use super::recently_played::RecentlyPlayed;
use super::tracks::Tracks;
use crate::ui::cx::Cx;
use crate::ui::frame::Frame;
use crate::ui::is_admin;
use caches::{Counts, Covers};
use rescan::{Rescan, Scan};

pub(in crate::ui) mod caches;
pub(in crate::ui) mod rescan;

#[get("/library")]
pub(in crate::ui) struct Library;

#[view("library/page.html")]
pub(in crate::ui) struct LibraryPage {
    frame: Frame,
    admin: Option<Admin>,
}

/// What an admin alone sees.
struct Admin {
    scan: Live<Scan>,
    covers: Live<Covers>,
    counts: Live<Counts>,
}

impl LibraryPage {
    fn lists(&self) -> [(String, &'static str); 5] {
        [
            (Playlists::at().to_string(), "Playlists"),
            (Tracks::at().to_string(), "Tracks"),
            (RecentlyPlayed::at().to_string(), "Recently played"),
            (Favourites::at().to_string(), "Favourites"),
            (History::at().to_string(), "History"),
        ]
    }
}

impl Page for Library {
    type Cx = Cx;
    type View = LibraryPage;

    async fn load(&self, cx: &Cx) -> Result<LibraryPage> {
        let admin = if is_admin(&cx.user) {
            Some(Admin {
                scan: Scan::live((), cx).await?,
                covers: Covers::live((), cx).await?,
                counts: Counts::live((), cx).await?,
            })
        } else {
            None
        };
        Ok(LibraryPage {
            frame: Frame::of(cx, Section::Library, "Library"),
            admin,
        })
    }
}
