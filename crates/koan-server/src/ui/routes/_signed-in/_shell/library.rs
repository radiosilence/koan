//! Library: the library's own lists, which the sidebar shows as links and a
//! phone, with one tab for them all, as this page; and for an admin, the
//! rescan, the covers and the counts, each a part that follows what it shows.

use askamastar::{Live, Page, Part as _, get, view};
use axum::response::Result;
use koan_kit_web as kit;

use crate::ui::cx::Cx;
use crate::ui::frame::Frame;
use crate::ui::frame::Section;
use crate::ui::is_admin;
use crate::ui::routes::_signed_in::_shell::_admin::library::caches::{Counts, Covers};
use crate::ui::routes::_signed_in::_shell::_admin::library::scan::{Rescan, Scan};
use crate::ui::routes::_signed_in::_shell::favourites::Favourites;
use crate::ui::routes::_signed_in::_shell::history::History;
use crate::ui::routes::_signed_in::_shell::playlists::Playlists;
use crate::ui::routes::_signed_in::_shell::recent::RecentlyPlayed;
use crate::ui::routes::_signed_in::_shell::tracks::Tracks;

#[get("/library")]
pub struct Library;

#[view("_signed-in/_shell/library/page.html")]
pub struct LibraryPage {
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
