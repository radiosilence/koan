//! Library: the library's own lists, which the sidebar shows as links and a
//! phone, with one tab for them all, as this page; and for an admin, the
//! rescan and the caches, which the page's stream keeps current.

use askama::Template;
use askamastar::get;

use super::favourites::Favourites;
use super::history::History;
use super::playlists::Playlists;
use super::recently_played::RecentlyPlayed;
use super::tracks::Tracks;
use super::{Body, Page, Refusal, Section};
use crate::auth::AuthUser;
use crate::html::Html;
use crate::share::blocking;
use crate::ui::{UiState, is_admin};

pub(in crate::ui) mod caches;
pub(in crate::ui) mod rescan;

#[get("/library")]
pub(in crate::ui) struct Library;

#[derive(Template)]
#[template(path = "library/page.html")]
struct LibraryPage {
    /// The rescan and the caches, for an admin.
    admin: Option<(Html, Html)>,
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
    const SECTION: Section = Section::Library;
    type Args = ();

    async fn body(s: &UiState, user: &AuthUser, (): ()) -> Result<Body, Refusal> {
        let admin = if is_admin(user) {
            let state = s.clone();
            let caches = blocking(move || caches::status(&state))
                .await
                .ok_or(Refusal::Unavailable)?;
            Some((rescan::section(s), caches::section(caches)))
        } else {
            None
        };
        Ok(Body::of("Library", &LibraryPage { admin }))
    }
}
