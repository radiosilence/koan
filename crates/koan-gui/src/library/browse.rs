//! What the browsers are narrowed and ordered by. The filter and the search
//! are shared by the album, artist and track browsers, as the Mac's are; each
//! listing keeps its own sort. Kept in `gui-state.json` in the configuration's
//! state directory (`places::state`): these are one front end's runtime
//! state, not engine settings, so they stay out of `config.toml` and out of
//! the config directory. The artist sort is held for the run alone: a launch
//! opens the artist browser grouped by name. The album browser's view, its
//! tiles or a list, is kept with them.

use std::path::PathBuf;

use koan_kit::app::*;
use koan_runtime::{AlbumSort, ArtistSort, BrowseFilter, TrackBrowseSort};
use serde::{Deserialize, Serialize};

/// The sorts before any is chosen.
const DEFAULT_ALBUM_SORT: AlbumSort = AlbumSort::RecentlyAdded;
const DEFAULT_TRACK_SORT: TrackBrowseSort = TrackBrowseSort::Artist;

/// How the album browser and an artist's page draw their records: the grid of
/// sleeves, or a list of rows whose titles wrap.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AlbumView {
    #[default]
    Tiles,
    List,
}

impl AlbumView {
    fn key(self) -> &'static str {
        match self {
            AlbumView::Tiles => "tiles",
            AlbumView::List => "list",
        }
    }

    fn of_key(key: &str) -> Option<Self> {
        match key {
            "tiles" => Some(AlbumView::Tiles),
            "list" => Some(AlbumView::List),
            _ => None,
        }
    }
}

pub struct Browse {
    writer: Writer,
    pub filter: BrowseFilter,
    pub search: String,
    pub album_sort: AlbumSort,
    pub track_sort: TrackBrowseSort,
    pub album_view: AlbumView,
    /// The artist sort chosen this run, never written: without one the
    /// listing takes the natural order (`effective_artist_sort`).
    pub artist_sort: Option<ArtistSort>,
    /// Fixes the order under `AlbumSort::Random`, so narrowing a shuffled
    /// listing does not deal it again. A reshuffle is a new seed.
    pub seed: i64,
}

impl Browse {
    /// Reads the stored file. Blocking: call it off the main thread.
    pub fn load() -> Self {
        let stored: Stored = std::fs::read(path())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            writer: Writer::spawn(),
            filter: BrowseFilter {
                favourites: stored.favourites,
                recent: stored.recent,
                downloaded: stored.downloaded,
                lossless: stored.lossless,
                codec: stored.codec,
                year_from: stored.year_from,
                year_to: stored.year_to,
                genre: stored.genre,
                saved: false,
            },
            search: String::new(),
            album_sort: stored
                .album_sort
                .as_deref()
                .and_then(album_sort)
                .unwrap_or(DEFAULT_ALBUM_SORT),
            track_sort: stored
                .track_sort
                .as_deref()
                .and_then(track_sort)
                .unwrap_or(DEFAULT_TRACK_SORT),
            album_view: stored
                .album_view
                .as_deref()
                .and_then(AlbumView::of_key)
                .unwrap_or_default(),
            artist_sort: None,
            seed: seed(),
        }
    }

    /// The defaults, reading nothing from disk: for tests, which must not
    /// read the person's own configuration.
    #[cfg(test)]
    pub fn fresh() -> Self {
        Self {
            writer: Writer::spawn(),
            filter: BrowseFilter::default(),
            search: String::new(),
            album_sort: DEFAULT_ALBUM_SORT,
            track_sort: DEFAULT_TRACK_SORT,
            album_view: AlbumView::default(),
            artist_sort: None,
            seed: seed(),
        }
    }

    /// The album sort in force, as the menu shows it: one only offered
    /// alongside a filter or a search reads as the engine's fallback when
    /// that is gone.
    pub fn effective_album_sort(&self) -> AlbumSort {
        if album_sorts(&self.filter, self.search().is_some()).contains(&self.album_sort) {
            self.album_sort
        } else {
            DEFAULT_ALBUM_SORT
        }
    }

    pub fn effective_track_sort(&self) -> TrackBrowseSort {
        if track_sorts(&self.filter, self.search().is_some()).contains(&self.track_sort) {
            self.track_sort
        } else {
            DEFAULT_TRACK_SORT
        }
    }

    /// The artist sort chosen, while the menu offers it; otherwise the
    /// natural one: by name, best match under a search, last played under
    /// Recently played.
    pub fn effective_artist_sort(&self) -> ArtistSort {
        use koan_core::browse::{ArtistSort as Core, BrowseFilter as CoreFilter};
        let searching = !self.search.trim().is_empty();
        // The artist sorts read the Recently played filter alone, so the
        // rest of the filter is not copied over.
        let filter = CoreFilter {
            recent: self.filter.recent,
            ..CoreFilter::default()
        };
        self.artist_sort
            .filter(|sort| Core::from(*sort).is_offered(&filter, searching))
            .unwrap_or_else(|| Core::natural(&filter, searching).into())
    }

    /// Chooses the artist sort, which is not written to disk.
    pub fn set_artist_sort(&mut self, sort: ArtistSort, cx: &mut Context<Self>) {
        self.artist_sort = Some(sort);
        cx.notify();
    }

    pub fn search(&self) -> Option<String> {
        let trimmed = self.search.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    }

    /// How many filters are on, the year range counting as one: what the
    /// filter control shows, because a narrowed listing otherwise looks like
    /// a missing library.
    pub fn active_filters(&self) -> usize {
        let f = &self.filter;
        [
            f.favourites,
            f.recent,
            f.downloaded,
            f.lossless,
            f.codec.is_some(),
            f.genre.is_some(),
            f.year_from.is_some() || f.year_to.is_some(),
        ]
        .into_iter()
        .filter(|on| *on)
        .count()
    }

    pub fn is_narrowed(&self) -> bool {
        self.active_filters() > 0 || self.search().is_some()
    }

    pub fn update(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Self)) {
        change(self);
        self.save();
        cx.notify();
    }

    /// The search is not kept between launches, so typing writes nothing.
    pub fn set_search(&mut self, search: String, cx: &mut Context<Self>) {
        if search != self.search {
            self.search = search;
            cx.notify();
        }
    }

    pub fn reshuffle(&mut self, cx: &mut Context<Self>) {
        self.seed = seed();
        cx.notify();
    }

    /// No filter and the default sorts, as a reset to defaults leaves them.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.update(cx, |browse| {
            browse.filter = BrowseFilter::default();
            browse.search.clear();
            browse.album_sort = DEFAULT_ALBUM_SORT;
            browse.track_sort = DEFAULT_TRACK_SORT;
            browse.album_view = AlbumView::default();
        });
    }

    fn save(&self) {
        let f = &self.filter;
        self.writer.write(Stored {
            favourites: f.favourites,
            recent: f.recent,
            downloaded: f.downloaded,
            lossless: f.lossless,
            codec: f.codec.clone(),
            year_from: f.year_from,
            year_to: f.year_to,
            genre: f.genre.clone(),
            album_sort: Some(album_sort_key(self.album_sort).into()),
            track_sort: Some(track_sort_key(self.track_sort).into()),
            album_view: Some(self.album_view.key().into()),
        });
    }
}

/// Writes the stored file on a thread of its own, the latest state only: two
/// changes in quick succession are one write, and never land out of order.
struct Writer {
    latest: std::sync::Arc<(parking_lot::Mutex<Option<Stored>>, parking_lot::Condvar)>,
}

impl Writer {
    /// The thread lives as long as the app, as the browse state does.
    fn spawn() -> Self {
        let latest =
            std::sync::Arc::new((parking_lot::Mutex::new(None), parking_lot::Condvar::new()));
        let shared = latest.clone();
        std::thread::Builder::new()
            .name("koan-gui-state".into())
            .spawn(move || {
                let (slot, ready) = &*shared;
                loop {
                    let stored: Stored = {
                        let mut slot = slot.lock();
                        loop {
                            if let Some(stored) = slot.take() {
                                break stored;
                            }
                            ready.wait(&mut slot);
                        }
                    };
                    let Ok(bytes) = serde_json::to_vec_pretty(&stored) else {
                        continue;
                    };
                    let path = path();
                    let tmp = path.with_extension("json.tmp");
                    if std::fs::write(&tmp, bytes).is_ok() && std::fs::rename(&tmp, &path).is_err()
                    {
                        std::fs::remove_file(&tmp).ok();
                    }
                }
            })
            .expect("spawn ui state writer");
        Self { latest }
    }

    fn write(&self, stored: Stored) {
        let (slot, ready) = &*self.latest;
        *slot.lock() = Some(stored);
        ready.notify_one();
    }
}

/// The file, in this configuration's state directory (`places::state`).
pub const STATE: &str = "gui-state.json";

fn path() -> PathBuf {
    koan_core::places::state().join(STATE)
}

/// Removes the stored file, so the next `load` reads the defaults. Blocking:
/// call it off the main thread.
pub fn forget_stored() {
    match std::fs::remove_file(path()) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => log::warn!("could not remove {STATE}: {e}"),
    }
}

fn seed() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as i64)
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Stored {
    favourites: bool,
    recent: bool,
    downloaded: bool,
    lossless: bool,
    codec: Option<String>,
    year_from: Option<i32>,
    year_to: Option<i32>,
    genre: Option<String>,
    album_sort: Option<String>,
    track_sort: Option<String>,
    album_view: Option<String>,
}

/// The sorts a menu offers under the current filter and search.
pub fn album_sorts(filter: &BrowseFilter, searching: bool) -> Vec<AlbumSort> {
    koan_runtime::album_sorts_offered(filter.clone(), searching)
}

pub fn artist_sorts(filter: &BrowseFilter, searching: bool) -> Vec<ArtistSort> {
    koan_runtime::artist_sorts_offered(filter.clone(), searching)
}

pub fn track_sorts(filter: &BrowseFilter, searching: bool) -> Vec<TrackBrowseSort> {
    koan_runtime::track_sorts_offered(filter.clone(), searching)
}

/// Every sort, for reading a stored name back.
fn every_filter() -> BrowseFilter {
    BrowseFilter {
        recent: true,
        downloaded: true,
        ..BrowseFilter::default()
    }
}

pub fn album_sort_label(sort: AlbumSort) -> &'static str {
    match sort {
        AlbumSort::RecentlyAdded => "recently added",
        AlbumSort::Title => "title",
        AlbumSort::Artist => "artist",
        AlbumSort::Year => "year, newest",
        AlbumSort::YearAsc => "year, oldest",
        AlbumSort::Random => "random",
        AlbumSort::LastPlayed => "last played",
        AlbumSort::Downloaded => "most downloaded",
        AlbumSort::BestMatch => "best match",
    }
}

pub fn artist_sort_label(sort: ArtistSort) -> &'static str {
    match sort {
        ArtistSort::Name => "a–z",
        ArtistSort::Albums => "most records",
        ArtistSort::Tracks => "most tracks",
        ArtistSort::RecentlyAdded => "recently added",
        ArtistSort::LastPlayed => "last played",
        ArtistSort::BestMatch => "best match",
    }
}

pub fn track_sort_label(sort: TrackBrowseSort) -> &'static str {
    match sort {
        TrackBrowseSort::Artist => "artist",
        TrackBrowseSort::Title => "title",
        TrackBrowseSort::Album => "album",
        TrackBrowseSort::Duration => "duration",
        TrackBrowseSort::LastPlayed => "last played",
        TrackBrowseSort::BestMatch => "best match",
    }
}

/// Stable names for the stored file, so a preference survives the enum
/// gaining or reordering cases.
fn album_sort_key(sort: AlbumSort) -> &'static str {
    match sort {
        AlbumSort::RecentlyAdded => "recentlyAdded",
        AlbumSort::Title => "title",
        AlbumSort::Artist => "artist",
        AlbumSort::Year => "year",
        AlbumSort::YearAsc => "yearAsc",
        AlbumSort::Random => "random",
        AlbumSort::LastPlayed => "lastPlayed",
        AlbumSort::Downloaded => "downloaded",
        AlbumSort::BestMatch => "bestMatch",
    }
}

fn album_sort(key: &str) -> Option<AlbumSort> {
    album_sorts(&every_filter(), true)
        .into_iter()
        .find(|s| album_sort_key(*s) == key)
}

fn track_sort_key(sort: TrackBrowseSort) -> &'static str {
    match sort {
        TrackBrowseSort::Artist => "artist",
        TrackBrowseSort::Title => "title",
        TrackBrowseSort::Album => "album",
        TrackBrowseSort::Duration => "duration",
        TrackBrowseSort::LastPlayed => "lastPlayed",
        TrackBrowseSort::BestMatch => "bestMatch",
    }
}

fn track_sort(key: &str) -> Option<TrackBrowseSort> {
    track_sorts(&every_filter(), true)
        .into_iter()
        .find(|s| track_sort_key(*s) == key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sort_reads_back_from_its_stored_name() {
        for sort in album_sorts(&every_filter(), true) {
            assert_eq!(album_sort(album_sort_key(sort)), Some(sort));
        }
        for sort in track_sorts(&every_filter(), true) {
            assert_eq!(track_sort(track_sort_key(sort)), Some(sort));
        }
        assert_eq!(album_sort("nonsense"), None);
    }

    #[test]
    fn the_album_view_reads_back_and_defaults_to_tiles() {
        for view in [AlbumView::Tiles, AlbumView::List] {
            assert_eq!(AlbumView::of_key(view.key()), Some(view));
        }
        assert_eq!(AlbumView::of_key("nonsense"), None);
        let stored: Stored = serde_json::from_str("{}").unwrap();
        assert_eq!(
            stored.album_view.as_deref().and_then(AlbumView::of_key),
            None
        );
        assert_eq!(AlbumView::default(), AlbumView::Tiles);
    }

    #[test]
    fn a_sort_offered_only_with_a_filter_falls_back_without_it() {
        let mut browse = Browse {
            writer: Writer::spawn(),
            filter: BrowseFilter::default(),
            search: String::new(),
            album_sort: AlbumSort::LastPlayed,
            track_sort: TrackBrowseSort::BestMatch,
            album_view: AlbumView::List,
            artist_sort: Some(ArtistSort::LastPlayed),
            seed: 0,
        };
        assert_eq!(browse.effective_artist_sort(), ArtistSort::Name);
        assert_eq!(browse.effective_album_sort(), AlbumSort::RecentlyAdded);
        assert_eq!(browse.effective_track_sort(), TrackBrowseSort::Artist);
        browse.filter.recent = true;
        browse.search = "x".into();
        assert_eq!(browse.effective_album_sort(), AlbumSort::LastPlayed);
        assert_eq!(browse.effective_track_sort(), TrackBrowseSort::BestMatch);
        assert_eq!(browse.effective_artist_sort(), ArtistSort::LastPlayed);
    }

    #[test]
    fn the_artist_sort_follows_the_filter_until_one_is_chosen() {
        let mut browse = Browse::fresh();
        assert_eq!(browse.effective_artist_sort(), ArtistSort::Name);
        browse.search = "x".into();
        assert_eq!(browse.effective_artist_sort(), ArtistSort::BestMatch);
        browse.filter.recent = true;
        assert_eq!(browse.effective_artist_sort(), ArtistSort::LastPlayed);
        browse.artist_sort = Some(ArtistSort::Tracks);
        assert_eq!(browse.effective_artist_sort(), ArtistSort::Tracks);
    }
}
