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

use std::sync::{Arc, PoisonError};

use askamastar::{Address, view};
use koan_core::db::connection::DbError;
use koan_core::db::queries::{
    self, AlbumFilter, AlbumOrder, AlbumQuery, ArtistOrder, ArtistQuery, TrackFilter, TrackOrder,
};
use koan_core::shelves::{Shelf, Tracks};
use koan_kit_web as kit;
use rusqlite::Connection;
use serde::{Deserialize, Deserializer, Serialize};

use crate::html::Html;
use crate::ui::{Logged, UiState};

/// How many genres the filter offers.
const GENRES_OFFERED: u32 = 80;

/// The order a browser lists in.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(in crate::ui) enum Sort {
    /// Recently added.
    Recent,
    Title,
    Artist,
    /// Year, newest first.
    Year,
    YearAsc,
    Random,
    Name,
    /// Most albums first.
    Albums,
    Album,
    Duration,
    /// Last played, while the recently played filter is on.
    Played,
    /// Best match, while a search narrows the listing.
    Best,
}

impl Sort {
    fn as_str(self) -> &'static str {
        match self {
            Sort::Recent => "recent",
            Sort::Title => "title",
            Sort::Artist => "artist",
            Sort::Year => "year",
            Sort::YearAsc => "year-asc",
            Sort::Random => "random",
            Sort::Name => "name",
            Sort::Albums => "albums",
            Sort::Album => "album",
            Sort::Duration => "duration",
            Sort::Played => "played",
            Sort::Best => "best",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Sort::Recent => "Recently added",
            Sort::Title => "Title",
            Sort::Artist => "Artist",
            Sort::Year => "Year, newest",
            Sort::YearAsc => "Year, oldest",
            Sort::Random => "Random",
            Sort::Name => "Name",
            Sort::Albums => "Most albums",
            Sort::Album => "Album",
            Sort::Duration => "Length",
            Sort::Played => "Last played",
            Sort::Best => "Best match",
        }
    }
}

/// Which browser.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::ui) enum Kind {
    Albums,
    Artists,
    Tracks,
}

impl Kind {
    /// The sorts it offers, as the macOS app offers them, the first the one
    /// it opens on.
    fn sorts(self) -> &'static [Sort] {
        match self {
            Kind::Albums => &[
                Sort::Recent,
                Sort::Title,
                Sort::Artist,
                Sort::Year,
                Sort::YearAsc,
                Sort::Random,
            ],
            Kind::Artists => &[Sort::Name, Sort::Albums, Sort::Recent],
            Kind::Tracks => &[Sort::Artist, Sort::Title, Sort::Album, Sort::Duration],
        }
    }
}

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
    ($(#[$doc:meta])* $name:ident at $path:tt $(, $more:ident: $of:ty)?) => {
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
            $($more: $of,)?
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
                    $($more: Default::default(),)?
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

    /// A seed for a random order that arrived without one.
    pub(in crate::ui) fn seeded(mut self) -> Self {
        if self.sort == Some(Sort::Random) && self.seed.is_none() {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.subsec_nanos() as i64 ^ d.as_secs() as i64);
            self.seed = Some(now);
        }
        self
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

/// The codecs and genres the filters offer.
pub(in crate::ui) type Options = Arc<(Vec<String>, Vec<String>)>;

/// The filter options, read again only when the library has moved
/// (`library_stamp`): counting genres reads every track. Read outside the
/// lock, and a failed read is shown as no options and not kept.
pub(in crate::ui) fn options(s: &UiState, conn: &Connection) -> Options {
    let read = || -> Result<Options, DbError> {
        let stamp = queries::library_stamp(conn)?.key();
        let held = s.options.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((at, options)) = held.as_ref()
            && *at == stamp
        {
            return Ok(options.clone());
        }
        drop(held);
        let options = Arc::new((
            queries::album_codecs(conn)?,
            queries::genres(conn, GENRES_OFFERED)?,
        ));
        let mut held = s.options.lock().unwrap_or_else(PoisonError::into_inner);
        *held = Some((stamp, options.clone()));
        Ok(options)
    };
    read().logged().unwrap_or_default()
}

/// The sort and filter controls: a row above the listing on a wide screen,
/// one "sort · filter" disclosure on a phone. A form that reads its page in
/// place as it changes; without script, an ordinary GET.
#[view("parts/toolbar.html")]
pub(in crate::ui) struct Toolbar {
    browse: Browse,
    kind: Kind,
    options: Options,
    /// The attributes of the page's form.
    form: Html,
    /// The page with nothing asked of it.
    reset: String,
    /// The address of a fresh shuffle, in a random order.
    reshuffle: Option<String>,
}

impl Toolbar {
    /// Over the listing at `A`.
    pub(in crate::ui) fn of<A: Address + From<Browse>>(
        browse: Browse,
        kind: Kind,
        options: Options,
    ) -> Self {
        let plain = A::from(Browse::default());
        let reshuffled = || Browse {
            seed: None,
            ..browse.clone()
        };
        Self {
            form: plain.live_form(),
            reset: plain.to_string(),
            reshuffle: (browse.sort(kind) == Sort::Random)
                .then(|| A::from(reshuffled()).to_string()),
            browse,
            kind,
            options,
        }
    }

    /// The phone's disclosure: "sort · filter", and how many filters are on.
    fn summary(&self) -> String {
        match self.browse.active() {
            0 => "sort · filter".to_owned(),
            n => format!("sort · filter · {n}"),
        }
    }

    fn sort(&self) -> kit::Select<'static> {
        let mut sorts: Vec<Sort> = self.kind.sorts().to_vec();
        if self.browse.recent {
            sorts.insert(0, Sort::Played);
        }
        if set(&self.browse.q).is_some() {
            sorts.insert(0, Sort::Best);
        }
        let kind = self.kind;
        kit::Select::new("sort")
            .options(sorts.into_iter().map(|s| (s.as_str(), s.label())))
            .selected(self.browse.sort(kind).as_str())
            .compact()
    }

    /// Kept with a random order, so applying a filter keeps the shuffle.
    fn seed(&self) -> Option<String> {
        self.browse
            .seed
            .filter(|_| self.browse.sort(self.kind) == Sort::Random)
            .map(|s| s.to_string())
    }

    fn name(&self) -> kit::Input<'static> {
        let (hint, width) = match self.kind {
            Kind::Albums => (
                "Album or artist",
                "w-[12em] max-wide:w-auto max-wide:flex-1",
            ),
            Kind::Artists => ("Artist", "w-[12em] max-wide:w-auto max-wide:flex-1"),
            Kind::Tracks => (
                "Title, artist or record",
                "w-[17em] max-wide:w-auto max-wide:flex-1",
            ),
        };
        kit::Input::search("q")
            .value(self.browse.q.clone())
            .placeholder(hint)
            .label("Filter by name")
            .class(width)
            .compact()
    }

    fn checks(&self) -> Vec<kit::Check<'static>> {
        let mut checks = vec![
            kit::Check::new("fav", "favourites")
                .value("true")
                .checked(self.browse.fav),
            kit::Check::new("recent", "recently played")
                .value("true")
                .checked(self.browse.recent),
        ];
        // A track's codec says as much; the album browsers' lossless means a
        // whole record.
        if self.kind != Kind::Tracks {
            checks.push(
                kit::Check::new("lossless", "lossless")
                    .value("true")
                    .checked(self.browse.lossless),
            );
        }
        checks
    }

    /// "Any", then each value offered, then the current one if a link set one
    /// that is not offered, so it still shows.
    fn choice(
        &self,
        name: &'static str,
        offered: &[String],
        current: &str,
    ) -> kit::Select<'static> {
        let mut values: Vec<String> = offered.to_vec();
        if let Some(c) = set(current)
            && !values.iter().any(|v| v == c)
        {
            values.push(c.to_owned());
        }
        kit::Select::new(name)
            .option("", "Any")
            .options(values.into_iter().map(|v| (v.clone(), v)))
            .selected(current.to_owned())
            .compact()
    }

    fn codec(&self) -> kit::Select<'static> {
        self.choice("codec", &self.options.0, &self.browse.codec)
    }

    fn genre(&self) -> kit::Select<'static> {
        self.choice("genre", &self.options.1, &self.browse.genre)
    }

    fn year(
        &self,
        name: &'static str,
        value: Option<i32>,
        label: &'static str,
    ) -> kit::Input<'static> {
        kit::Input::text(name)
            .value(value.map(|y| y.to_string()).unwrap_or_default())
            .placeholder(if name == "from" { "From" } else { "To" })
            .label(label)
            .attr("inputmode", "numeric")
            .attr("maxlength", "4")
            .class("w-[4.5em]")
            .compact()
    }

    fn from(&self) -> kit::Input<'static> {
        self.year("from", self.browse.from, "From year")
    }

    fn to(&self) -> kit::Input<'static> {
        self.year("to", self.browse.to, "To year")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_fields_are_unset() {
        let b = Browse {
            sort: Some(Sort::Year),
            q: " aphex ".into(),
            lossless: true,
            codec: " ".into(),
            from: Some(1990),
            genre: "Drum & Bass".into(),
            ..Browse::default()
        };
        let q = b.albums(0, 0);
        assert_eq!(q.search, Some("aphex"));
        assert_eq!(b.artists(0, 0).search, Some("aphex"));
        assert_eq!(q.order, AlbumOrder::YearDesc);
        assert!(q.favourites_of.is_none() && q.filter.lossless);
        assert_eq!(
            (q.filter.codec, q.filter.year_from, q.filter.year_to),
            (None, Some(1990), None)
        );
        assert_eq!(q.filter.genre, Some("Drum & Bass"));
        assert_eq!(b.active(), 4);
    }

    #[test]
    fn last_played_is_an_order_only_while_the_recent_filter_is_on() {
        let mut b = Browse {
            sort: Some(Sort::Played),
            ..Browse::default()
        };
        assert_eq!(b.albums(0, 0).order, AlbumOrder::RecentlyAdded);
        b.recent = true;
        assert_eq!(b.albums(0, 0).order, AlbumOrder::LastPlayed);
    }

    /// A shelf's heading opens its own listing: the same narrowing, the same
    /// order. The counts and rows matching follow from that; the pages' tests
    /// check them against a library.
    #[test]
    fn a_shelfs_listing_is_the_shelf() {
        let (user, now) = (7, 1_800_000_000);
        for shelf in [Shelf::Favourites, Shelf::Recent, Shelf::Search("moss")] {
            let open = |kind| Browse::of_shelf(shelf, kind);
            let (want, by) = (shelf.albums(user, now), open(Kind::Albums));
            let got = by.albums(user, now);
            assert_eq!(
                (got.order, got.favourites_of, got.played, got.search),
                (want.order, want.favourites_of, want.played, want.search),
                "{shelf:?} albums"
            );
            let (want, by) = (shelf.artists(user, now), open(Kind::Artists));
            let got = by.artists(user, now);
            assert_eq!(
                (got.order, got.favourites_of, got.played, got.search),
                (want.order, want.favourites_of, want.played, want.search),
                "{shelf:?} artists"
            );
            let (want, by) = (shelf.tracks(user, now), open(Kind::Tracks));
            let got = by.tracks(user, now);
            assert_eq!((got.order, got.descending), (want.order, want.descending));
            assert_eq!(
                (
                    got.filter.favourites_of,
                    got.filter.played,
                    got.filter.search
                ),
                (
                    want.filter.favourites_of,
                    want.filter.played,
                    want.filter.search
                ),
                "{shelf:?} tracks"
            );
        }
    }

    #[test]
    fn a_random_order_keeps_its_seed() {
        let b = Browse {
            sort: Some(Sort::Random),
            ..Browse::default()
        }
        .seeded();
        let seed = b.seed.unwrap();
        assert_eq!(b.albums(0, 0).order, AlbumOrder::Random(seed));
        assert_eq!(b.clone().seeded().seed, Some(seed));
    }
}

#[cfg(test)]
mod page_tests {
    use crate::ui::fixture::*;

    #[tokio::test]
    async fn sorting_and_filtering_live_in_the_query_string() {
        let f = setup(true);
        let page = |uri: &str| {
            let req = authed(&f.state, uri).body(Body::empty()).unwrap();
            let app = f.app.clone();
            async move { send(&app, req).await }
        };
        let r = page("/albums?sort=title&lossless=1&genre=").await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(
            r.body.contains("Hymn &#60;to&#62; Moisture"),
            "FLAC is lossless"
        );
        assert!(r.body.contains("<option value=\"title\" selected>"));
        assert!(r.body.contains("name=\"lossless\" value=\"true\" checked"));
        assert!(r.body.contains("sort · filter · 1"), "{}", r.body);

        // A value that does not parse costs only itself.
        let r = page("/albums?sort=nonsense&from=19x0&q=moist").await;
        assert!(r.body.contains("sort · filter · 1"), "{}", r.body);
        assert!(r.body.contains("Hymn &#60;to&#62; Moisture"));

        let r = page("/albums?codec=MP3").await;
        assert!(r.body.contains("No albums match."));
        let r = page("/albums?from=2020").await;
        assert!(r.body.contains("No albums match."), "released 2019");
        let r = page("/albums?from=2015&to=2019").await;
        assert!(r.body.contains("Hymn &#60;to&#62; Moisture"));

        // A value from a link, not among those offered, is still shown and kept.
        let r = page("/albums?genre=%22%3E%3Cscript%3E").await;
        assert!(
            r.body
                .contains("<option value=\"&#34;&#62;&#60;script&#62;\" selected>")
        );
        assert!(!r.body.contains("\"><script>"));

        for uri in [
            "/artists?sort=albums&fav=1",
            "/artists?sort=recent&lossless=1",
            "/albums?sort=random",
        ] {
            assert_eq!(page(uri).await.status, StatusCode::OK, "{uri}");
        }
        let r = page("/albums?sort=random").await;
        assert!(
            input_value(&r.body, "seed").is_some_and(|seed| !seed.is_empty()),
            "the shuffle is pinned"
        );
    }

    #[tokio::test]
    async fn a_shelf_heading_opens_the_browser_its_preview_is_the_head_of() {
        let f = setup(true);
        {
            let db = Database::open(&f.dir.path().join("koan.db")).unwrap();
            queries::add_favourite(&db.conn, 1, f.track_id).unwrap();
            for n in 2..=12 {
                let path = f.dir.path().join(format!("{n}.flac"));
                std::fs::write(&path, b"x").unwrap();
                let id = queries::upsert_track(&db.conn, &meta(&path, &format!("Track {n:02}"), n))
                    .unwrap();
                queries::add_favourite(&db.conn, 1, id).unwrap();
            }
        }
        let get = |uri: &str| authed(&f.state, uri).body(Body::empty()).unwrap();
        let shelf = send(&f.app, get("/favourites")).await.body;
        let preview = row_ids(&shelf);
        assert_eq!(preview.len(), 10, "ten in the preview");
        // The Tracks heading: a link, with the shelf's whole count in it.
        let heading = shelf
            .split("<h2 class=\"section-title\">")
            .skip(1)
            .find(|h| h.contains(">Tracks<"))
            .expect("a Tracks heading");
        assert!(heading.contains(">12</span>"), "{heading}");
        let link = heading
            .split("href=\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap()
            .replace("&#38;", "&");
        assert!(link.starts_with("/tracks?"), "{link}");

        let browser = send(&f.app, get(&link)).await.body;
        assert!(browser.contains("12 tracks"), "the count the heading gave");
        assert_eq!(
            row_ids(&browser)[..10],
            preview[..],
            "the same tracks, in the same order"
        );
        assert!(
            browser.contains("name=\"fav\" value=\"true\" checked"),
            "the filter shows, to be cleared"
        );
    }
}
