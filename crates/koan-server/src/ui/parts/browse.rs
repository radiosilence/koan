//! Sorting and filtering the album, artist and track browsers.
//!
//! The state is the page's address and nothing else: a reload, the back
//! button and a copied link all land on the same listing, and the server
//! reads it straight into the SQL that narrows and orders the library. The
//! toolbar is a form that reads its page in place as it changes.
//!
//! The shelves are filters here: `fav`, `recent` and `q` narrow a browser
//! exactly as `koan_core::shelves` narrows a shelf, so a shelf page's section
//! heading ([`Browse::of_shelf`]) opens the listing its preview is the head of.

use koan_core::db::queries::{
    AlbumFilter, AlbumOrder, AlbumQuery, ArtistOrder, ArtistQuery, TrackFilter, TrackOrder,
};
use koan_core::shelves::{Shelf, Tracks};
use serde::{Deserialize, Deserializer};

mod sort;
#[cfg(test)]
mod tests;
mod toolbar;

pub(in crate::ui) use sort::{Kind, Sort};
pub(in crate::ui) use toolbar::{Options, Toolbar, options};

/// How a browser is narrowed and ordered: what its address says.
#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub(in crate::ui) struct Browse {
    pub(in crate::ui) sort: Option<Sort>,
    /// Fixes a random order, so a reload or a link lands on the same shuffle.
    pub(in crate::ui) seed: Option<i64>,
    /// The name filter: album title or artist name on the album browser, the
    /// artist's name on the artist browser.
    pub(in crate::ui) q: String,
    pub(in crate::ui) fav: bool,
    /// Played in the last `shelves::RECENT_DAYS`.
    pub(in crate::ui) recent: bool,
    pub(in crate::ui) lossless: bool,
    pub(in crate::ui) codec: String,
    pub(in crate::ui) from: Option<i32>,
    pub(in crate::ui) to: Option<i32>,
    pub(in crate::ui) genre: String,
}

/// The address of a page that lists by a [`Browse`], and what more it says.
macro_rules! browser {
    ($(#[$doc:meta])* $name:ident at $path:tt $(, $(#[$said:meta])* $more:ident: $of:ty)?) => {
        $(#[$doc])*
        #[askamastar::get($path)]
        pub(in crate::ui) struct $name {
            sort: Option<$crate::ui::parts::browse::Sort>,
            seed: Option<i64>,
            q: String,
            #[serde(deserialize_with = "crate::ui::parts::browse::flag")]
            fav: bool,
            #[serde(deserialize_with = "crate::ui::parts::browse::flag")]
            recent: bool,
            #[serde(deserialize_with = "crate::ui::parts::browse::flag")]
            lossless: bool,
            codec: String,
            from: Option<i32>,
            to: Option<i32>,
            genre: String,
            $($(#[$said])* $more: $of,)?
        }

        impl From<$name> for $crate::ui::parts::browse::Browse {
            fn from(at: $name) -> Self {
                Self {
                    sort: at.sort,
                    seed: at.seed,
                    q: at.q,
                    fav: at.fav,
                    recent: at.recent,
                    lossless: at.lossless,
                    codec: at.codec,
                    from: at.from,
                    to: at.to,
                    genre: at.genre,
                }
            }
        }

        impl From<$crate::ui::parts::browse::Browse> for $name {
            fn from(by: $crate::ui::parts::browse::Browse) -> Self {
                Self {
                    sort: by.sort,
                    seed: by.seed,
                    q: by.q,
                    fav: by.fav,
                    recent: by.recent,
                    lossless: by.lossless,
                    codec: by.codec,
                    from: by.from,
                    to: by.to,
                    genre: by.genre,
                    $($more: Self::at().$more,)?
                }
            }
        }
    };
}
pub(in crate::ui) use browser;

/// A checkbox: on when sent with any value but a blank or `0`.
pub(in crate::ui) fn flag<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    let s = String::deserialize(d)?;
    Ok(!matches!(s.trim(), "" | "0" | "false" | "off"))
}

fn set(s: &str) -> Option<&str> {
    Some(s.trim()).filter(|s| !s.is_empty())
}

impl Browse {
    /// The listing that `shelf`'s preview of `kind` is the head of: the shelf
    /// as the filter, and its order as the sort.
    pub(in crate::ui) fn of_shelf(shelf: Shelf, kind: Kind) -> Self {
        let mut by = Self {
            sort: Some(match (shelf, kind) {
                (Shelf::Recent, _) => Sort::Played,
                (Shelf::Search(_), _) => Sort::Best,
                (_, Kind::Artists) => Sort::Name,
                _ => Sort::Artist,
            }),
            ..Self::default()
        };
        match shelf {
            Shelf::Favourites => by.fav = true,
            Shelf::Recent => by.recent = true,
            Shelf::Search(q) => by.q = q.into(),
            // The web UI downloads nothing, so it has no such shelves to link from.
            Shelf::Downloaded | Shelf::Saved => {}
        }
        by
    }

    /// A seed for a random order that arrived without one. It goes into the
    /// page's address, so that going back comes to the same shuffle.
    pub(in crate::ui) fn new_seed(&self) -> Option<i64> {
        let is_wanted = self.sort == Some(Sort::Random) && self.seed.is_none();
        is_wanted.then(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.subsec_nanos() as i64 ^ d.as_secs() as i64)
        })
    }

    fn filter(&self) -> AlbumFilter<'_> {
        AlbumFilter {
            lossless: self.lossless,
            codec: set(&self.codec),
            year_from: self.from,
            year_to: self.to,
            genre: set(&self.genre),
            // The server's library is all on the server.
            on_device: false,
            ..Default::default()
        }
    }

    /// The sort asked for, where `kind` offers it, or the one it opens on:
    /// last played while the recently played filter is on.
    fn sort(&self, kind: Kind) -> Sort {
        let offered = |s: &Sort| {
            kind.sorts().contains(s)
                || (*s == Sort::Played && self.recent)
                || (*s == Sort::Best && set(&self.q).is_some())
        };
        match self.sort.filter(offered) {
            Some(s) => s,
            None if self.recent => Sort::Played,
            None => kind.sorts()[0],
        }
    }

    /// `user` is whose favourites and plays the shelf filters narrow to, at
    /// `now`.
    pub(in crate::ui) fn albums(&self, user: i64, now: i64) -> AlbumQuery<'_> {
        let order = match self.sort(Kind::Albums) {
            Sort::Title => AlbumOrder::Title,
            Sort::Artist => AlbumOrder::ArtistThenDate,
            Sort::Year => AlbumOrder::YearDesc,
            Sort::YearAsc => AlbumOrder::YearAsc,
            Sort::Random => AlbumOrder::Random(self.seed.unwrap_or(0)),
            Sort::Played => AlbumOrder::LastPlayed,
            Sort::Best => AlbumOrder::Relevance,
            _ => AlbumOrder::RecentlyAdded,
        };
        AlbumQuery {
            order,
            search: set(&self.q),
            favourites_of: if self.fav {
                Shelf::Favourites.albums(user, now).favourites_of
            } else {
                None
            },
            played: self
                .recent
                .then(|| Shelf::Recent.albums(user, now).played)
                .flatten(),
            filter: self.filter(),
            ..Default::default()
        }
    }

    pub(in crate::ui) fn artists(&self, user: i64, now: i64) -> ArtistQuery<'_> {
        let order = match self.sort(Kind::Artists) {
            Sort::Albums => ArtistOrder::AlbumCount,
            Sort::Recent => ArtistOrder::RecentlyAdded,
            Sort::Played => ArtistOrder::LastPlayed,
            Sort::Best => ArtistOrder::Relevance,
            _ => ArtistOrder::Name,
        };
        ArtistQuery {
            order,
            search: set(&self.q),
            favourites_of: if self.fav {
                Shelf::Favourites.artists(user, now).favourites_of
            } else {
                None
            },
            played: self
                .recent
                .then(|| Shelf::Recent.artists(user, now).played)
                .flatten(),
            filter: self.filter(),
            ..Default::default()
        }
    }

    /// The track browser's listing. `q` is the full-text index, as the search
    /// shelf's tracks are.
    pub(in crate::ui) fn tracks(&self, user: i64, now: i64) -> Tracks {
        let (order, descending) = match self.sort(Kind::Tracks) {
            Sort::Title => (TrackOrder::Title, false),
            Sort::Album => (TrackOrder::Album, false),
            Sort::Duration => (TrackOrder::Duration, false),
            Sort::Played => (TrackOrder::LastPlayed, true),
            Sort::Best => (TrackOrder::Relevance, false),
            _ => (TrackOrder::ArtistAlbumDiscTrack, false),
        };
        let shelf = |s: Shelf| s.tracks(user, now).filter;
        Tracks {
            filter: TrackFilter {
                search: set(&self.q).and_then(|q| Shelf::Search(q).tracks(user, now).filter.search),
                favourites_of: if self.fav {
                    shelf(Shelf::Favourites).favourites_of
                } else {
                    None
                },
                played: self.recent.then(|| shelf(Shelf::Recent).played).flatten(),
                codec: set(&self.codec).map(str::to_owned),
                genre: set(&self.genre).map(str::to_owned),
                year_start: self.from,
                year_end: self.to,
                ..Default::default()
            },
            order,
            descending,
        }
    }

    /// Whether anything narrows the listing.
    pub(in crate::ui) fn filtered(&self) -> bool {
        self.active() > 0
    }

    /// How many filters are on, for the collapsed toolbar's label.
    fn active(&self) -> usize {
        [
            set(&self.q).is_some(),
            self.fav,
            self.recent,
            self.lossless,
            set(&self.codec).is_some(),
            set(&self.genre).is_some(),
            self.from.is_some() || self.to.is_some(),
        ]
        .into_iter()
        .filter(|on| *on)
        .count()
    }
}
