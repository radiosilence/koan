//! What every page has around its own content, drawn by `frame.html`, which
//! their templates extend: the nav, which is the sidebar on a wide screen and
//! the tab bar on a phone; the transport bar; and the track menu.
//!
//! Following a link puts another page in the place of the one shown, all but
//! what the player's script fills: the transport bar, the track menu and the
//! wash behind the page say `data-ignore-morph`, so music plays on.

use std::sync::Arc;

use askamastar::{Action, Address, view};
use axum::http::StatusCode;
use koan_kit_web as kit;

use super::assets::Assets;
use super::cx::Cx;
use super::parts::{Scrub, Transport};
use super::{UiState, is_admin};
use crate::auth::AuthUser;
use crate::ui::routes::_outside::auth::{Renew, SignOut};
use crate::ui::routes::_outside::ui::ProxyRenew;
use crate::ui::routes::_signed_in::_shell::account::Account;
use crate::ui::routes::_signed_in::_shell::albums::Albums;
use crate::ui::routes::_signed_in::_shell::artists::Artists;
use crate::ui::routes::_signed_in::_shell::favourites::Favourites;
use crate::ui::routes::_signed_in::_shell::history::History;
use crate::ui::routes::_signed_in::_shell::index::Home;
use crate::ui::routes::_signed_in::_shell::library::Library;
use crate::ui::routes::_signed_in::_shell::playlists::Playlists;
use crate::ui::routes::_signed_in::_shell::queue::Queue;
use crate::ui::routes::_signed_in::_shell::recent::RecentlyPlayed;
use crate::ui::routes::_signed_in::_shell::search::Search;
use crate::ui::routes::_signed_in::_shell::tracks::Tracks;

/// Which entry of the nav a page is under.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    Albums,
    Artists,
    Tracks,
    Playlists,
    Library,
    Search,
    Queue,
    RecentlyPlayed,
    Favourites,
    History,
    Account,
}

impl Section {
    /// Under the phone's Library tab, which stands for the lists the sidebar
    /// names one by one.
    fn in_library(self) -> bool {
        matches!(
            self,
            Section::Library
                | Section::Playlists
                | Section::RecentlyPlayed
                | Section::Favourites
                | Section::History
                | Section::Tracks
        )
    }
}

pub struct Frame {
    pub(super) assets: Arc<Assets>,
    title: String,
    pub(super) nav: Nav,
    pub(super) player: Player,
}

impl Frame {
    /// Around a page of `section` called `title`.
    pub(super) fn of(cx: &Cx, section: Section, title: impl Into<String>) -> Self {
        Self {
            assets: cx.ui.assets.clone(),
            title: title.into(),
            nav: Nav::new(&cx.ui, &cx.user, section),
            player: Player::new(&cx.ui),
        }
    }

    pub(super) fn head(&self) -> kit::Head<'_> {
        self.assets
            .head()
            .title(format!("{} · kōan", self.title))
            .wash(&self.assets.wash)
    }
}

/// On a wide screen it ends with who is signed in and the version; on a phone
/// it is six tabs, each as wide as its label, which fit a 360 px screen at the
/// meta size, so there Playlists and the other lists become Library, a page of
/// them all.
#[view("frame/nav.html")]
pub struct Nav {
    section: Section,
    username: String,
    /// Whether the wide sidebar links the Library page, for its rescan.
    admin: bool,
    auth_enabled: bool,
}

/// A link in the nav.
struct Entry {
    href: String,
    label: &'static str,
    current: bool,
    /// Classes placing it: hidden on one width or the other, or set apart.
    place: &'static str,
}

/// The nav row's look: lowercase in `muted`, the page shown in the accent
/// with a rule on its leading edge, and no fill. On a phone, the tab bar's:
/// the page shown in the accent and underlined.
const ENTRY: &str = "border-l-2 border-transparent px-2.5 py-1.5 text-muted lowercase hover:text-ink hover:no-underline aria-[current=page]:border-brand aria-[current=page]:text-brand max-wide:flex max-wide:flex-auto max-wide:items-center max-wide:justify-center max-wide:[--busy-at:50%] max-wide:border-l-0 max-wide:px-0 max-wide:text-meta max-wide:underline-offset-4 max-wide:aria-[current=page]:underline";

/// Where an entry shows.
const WIDE: &str = "max-wide:hidden";
const PHONE: &str = "wide:hidden";
const BOTH: &str = "";

impl Nav {
    pub(super) fn new(s: &UiState, user: &AuthUser, section: Section) -> Self {
        Self {
            section,
            username: user.username.clone(),
            admin: is_admin(user),
            auth_enabled: s.auth_enabled,
        }
    }

    fn entry(
        &self,
        to: impl Address,
        label: &'static str,
        of: Section,
        place: &'static str,
    ) -> Entry {
        Entry {
            href: to.to_string(),
            label,
            current: self.section == of,
            place,
        }
    }

    fn entries(&self) -> Vec<Entry> {
        let mut all = vec![
            self.entry(Albums::at(), "Albums", Section::Albums, BOTH),
            self.entry(Artists::at(), "Artists", Section::Artists, BOTH),
            self.entry(Tracks::at(), "Tracks", Section::Tracks, WIDE),
            self.entry(Playlists::at(), "Playlists", Section::Playlists, WIDE),
            Entry {
                current: self.section.in_library(),
                ..self.entry(Library::at(), "Library", Section::Library, PHONE)
            },
            self.entry(Search::at(), "Search", Section::Search, BOTH),
            self.entry(Queue::at(), "Queue", Section::Queue, BOTH),
            self.entry(
                RecentlyPlayed::at(),
                "Recently played",
                Section::RecentlyPlayed,
                "mt-3 max-wide:hidden",
            ),
            self.entry(Favourites::at(), "Favourites", Section::Favourites, WIDE),
            self.entry(History::at(), "History", Section::History, WIDE),
        ];
        // The Library page holds the rescan and every scan's progress. A
        // phone reaches it through its Library tab; a wide screen lists the
        // page's other links itself, so only an admin needs it there.
        if self.admin {
            all.push(self.entry(Library::at(), "Library", Section::Library, WIDE));
        }
        all.push(self.entry(Account::at(), "Account", Section::Account, PHONE));
        all
    }

    fn on_account(&self) -> bool {
        self.section == Section::Account
    }

    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }
}

/// The transport bar. It stays from page to page, so nothing in it depends on
/// which is shown.
#[view("frame/player.html")]
pub struct Player {
    /// Where the script renews the session, and where it asks if that did
    /// not: behind a trusted proxy, of the proxy first, since there is then no
    /// refresh cookie.
    renew: [Action; 2],
}

impl Player {
    pub(super) fn new(s: &UiState) -> Self {
        let mut renew = [Renew::at(), ProxyRenew::at()];
        if s.proxy_auth.is_some() {
            renew.reverse();
        }
        Self { renew }
    }
}

/// Why a page has nothing of its own to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// What the address names is not there, or not this account's to see.
    NotFound,
    /// The library could not be read.
    Unavailable,
}

impl Refusal {
    /// The answer's status, and the page's title and words.
    pub(super) fn said(self) -> (StatusCode, &'static str, &'static str) {
        match self {
            Refusal::NotFound => (
                StatusCode::NOT_FOUND,
                "Not here",
                "Nothing in the library has this address: it may have been removed, or the link is wrong.",
            ),
            Refusal::Unavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                "The library is unavailable",
                "The server could not read its library. Try again in a moment.",
            ),
        }
    }
}

/// The page drawn in place of one that has nothing of its own to show.
#[view("frame/refused.html")]
pub struct Refused {
    frame: Frame,
    title: &'static str,
    detail: &'static str,
}

impl Refused {
    pub(super) fn new(frame: Frame, title: &'static str, detail: &'static str) -> Self {
        Self {
            frame,
            title,
            detail,
        }
    }
}
