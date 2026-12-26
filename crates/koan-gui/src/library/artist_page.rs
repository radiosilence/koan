//! An artist's page: a picture of them across its top with their name and the
//! page's controls on it, or where there is none wide enough a photograph
//! beside them, play as the one prominent action, their records under a
//! heading per kind of release, the records they feature on, then the
//! article's opening under "about" and their pictures. An artist with
//! no records of their own shows the tracks they appear on instead.
//!
//! The photograph and biography usually arrive after the page: the photo's
//! slot grows to make room, moving the title along, as the photo fades in
//! (`Reveal`); the biography fades in where a spinner stood.
//!
//! The records are tiles, or a list with a row a record, as the album browser
//! draws them (`Browse::album_view`), under the same headings either way.
//!
//! A list of variable-height items (the header, headings, rows of tiles or
//! records, track rows), so only what is on screen is built, however many records an
//! artist features on. A tile's row is of a fixed height, and one not yet
//! measured is taken at its least, which is what lets the page rank sleeves by their distance from the screen.

use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Instant;

use futures::channel::oneshot;
use koan_kit::app::*;
use koan_runtime::{
    Album, AlbumSort, Artist, ArtistInfo, BrowseFilter, Gathered, Picture, ReleaseSection, Track,
};
// virtualised lists and their scroll state, which GPUI owns and koan-kit's rows sit in.
use crate::components::{ListAlignment, ListOffset, ListState, list};

use super::album_row::{self, AlbumRowState};
use super::browse::AlbumView;
use super::covers::{Art, Covers, Key, Priority, Sleeve, UPLOAD_BYTES_PER_FRAME};
use super::drag::{Playable, PlayableDrag};
use super::gathered::{self, Across, Extras};
use super::nav::{Anchor, Anchored, Heading, Page};
use super::rows::{self, RowPart, RowState, TrackList};
use super::selection::Selection;
use super::tile::{Grid, Part, Record as TileRecord, TileHost, TileState, Tiles};
use super::tokens::{Paint, Type, Typeset};
use super::{Dismiss, Lib, SelectAll, actions, chrome};
use crate::components::{
    Cover, CoverArt, FadeIn, Masthead, PageHeader, Reveal, RowMetrics, SectionHeading, Spinner,
    StripState,
};
use crate::components::{Inset, Stack, Text};
use crate::theme::Tone;
use crate::theme::{Measure, Motion, Space, TypeRole};

/// A biography longer than this opens clamped, with "more" under it.
const BIO_CLAMP: usize = 300;
/// How long the page waits, before it is first drawn, for what is held of the
/// artist: long enough for this device's own copy, and no more.
const GRACE: std::time::Duration = std::time::Duration::from_millis(150);
/// How long the pictures of the artist are waited for to choose the one across
/// the page, before it is chosen from those that came.
const CHOOSING: std::time::Duration = std::time::Duration::from_secs(2);
/// Until the header has been laid out once.
const HEADER_GUESS: f32 = 320.0;

struct Record {
    artist: Option<Artist>,
    albums: Vec<Album>,
    features: Vec<Album>,
    appearances: Vec<Track>,
}

/// One item of the page's list.
#[derive(Clone)]
enum Item {
    Header,
    Heading(SharedString, Heading),
    FeaturesHeading,
    /// `albums[range]` of the records or the features: a row of tiles, or in
    /// the list one record.
    Records {
        features: bool,
        range: std::ops::Range<usize>,
    },
    Track(usize),
    /// The biography, or a spinner while it is looked up, then the pictures
    /// and controversies: always last.
    About,
}

pub struct ArtistPage {
    lib: Lib,
    artist_id: i64,
    record: Option<Rc<Record>>,
    info: Option<ArtistInfo>,
    /// The biography shown whole rather than its opening.
    expanded: bool,
    /// The photo, and the biography, became known after the page drew: the
    /// photo's slot grows in and the biography fades in, once. Cleared when
    /// the motion is over, so an item scrolled away and back (a list item is
    /// made again) stands still.
    photo_arriving: bool,
    bio_arriving: bool,
    _arrived: Option<Task<()>>,
    /// The biography is being looked up.
    looking_up: bool,
    look_again: chrome::LookAgain,
    loaded_version: Option<u64>,
    request: u64,
    _load: Option<Task<()>>,
    _enrich: Option<Task<()>>,
    extras: Extras,
    pictures: Rc<[Picture]>,
    /// The one across the top of the page.
    across: Option<Across>,
    /// When that was known, on a page drawn without it, and how tall the
    /// header then was.
    found: Option<(Instant, Pixels)>,
    _opened: Option<Task<()>>,
    /// Which that was last chosen, for the appearance there is: one that suits
    /// stays while more come, until the appearance changes.
    chosen: Option<i64>,
    /// The page is dark, as of the last frame.
    dark: bool,
    /// Pictures still coming are waited for, until `_choosing` is up.
    patient: bool,
    along: StripState,
    /// Moves the row of pictures along by itself.
    _drift: Task<()>,
    /// Sent once what is held of the artist has been read, or was not there
    /// to read: the page is first drawn with it.
    read: Option<oneshot::Sender<()>>,
    reading: Option<oneshot::Receiver<()>>,
    _choosing: Option<Task<()>>,
    _gather: Option<Task<()>>,
    width: Rc<Cell<Option<Pixels>>>,
    /// The items, and the grid they were cut for.
    items: Rc<Vec<Item>>,
    grid: Option<Grid>,
    /// The records drawn as a list rather than tiles, as of the last cut.
    as_list: bool,
    list: ListState,
    /// Where to put the scroll back to the next time the page is cut: on
    /// arriving, after a library change, after a change of columns.
    restore: Option<Anchor>,
    selection: Selection,
    pick: Option<(u64, PlayableDrag)>,
    /// Each record's tile strings, made once per load.
    records: std::collections::HashMap<i64, Rc<TileRecord>>,
    tiles: Tiles<ArtistPage>,
    /// What the list's context menu acts on: the row last right-clicked.
    menu: Option<actions::MenuTarget>,
    starting: HashSet<i64>,
    focus: FocusHandle,
    /// The keyboard's place on the page, in `order`: the records, the
    /// features, then the appearances.
    cursor: crate::components::ListCursor,
    /// Where the cursor was laid out, for the menu key and the scroll.
    spot: crate::components::CursorSpot,
    /// The page holds the keyboard, as of the last frame.
    keyed: bool,
    _subscriptions: Vec<Subscription>,
}

impl ArtistPage {
    pub fn new(lib: Lib, artist_id: i64, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (read, reading) = oneshot::channel();
        let drift = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(StripState::RESTS).await;
                let drifted = this.update_in(cx, |this, window, cx| this.drift(window, cx));
                if drifted.is_err() {
                    return;
                }
            }
        });
        let id = cx.entity_id();
        let pictures = crate::pictures::pictures(cx);
        let subscriptions = vec![
            // Cached under the window, and draws the accent.
            crate::theme::observe_accent(cx),
            cx.observe(&lib.feed, |this, _, cx| {
                this.load(cx);
                cx.notify();
            }),
            cx.observe(&lib.covers, |_, _, cx| cx.notify()),
            cx.observe(&lib.browse, |this, browse, cx| {
                if (browse.read(cx).album_view == AlbumView::List) != this.as_list {
                    cx.notify();
                }
            }),
            cx.observe(&pictures, |this, _, cx| {
                this.lead(cx);
                cx.notify();
            }),
            cx.subscribe(&lib.covers, |this, _, gone: &super::covers::Evicted, cx| {
                let albums: HashSet<i64> = gone.albums.iter().copied().collect();
                let tracks: HashSet<i64> = gone.tracks.iter().copied().collect();
                this.selection.retain(|p| match p {
                    Playable::Album(id) => !albums.contains(&id),
                    Playable::Track(id) => !tracks.contains(&id),
                    Playable::Artist(_) => true,
                });
                cx.notify();
            }),
            cx.on_release(move |this, cx| {
                let page = Page::Artist(this.artist_id);
                if let Some(anchor) = this.anchor() {
                    this.lib
                        .nav
                        .update(cx, |nav, _| nav.remember_anchor(page, anchor));
                }
                this.lib.covers.update(cx, |c, cx| c.release(id, cx));
            }),
        ];
        let restore = lib.nav.read(cx).anchor(Page::Artist(artist_id));
        let as_list = lib.browse.read(cx).album_view == AlbumView::List;
        let mut this = Self {
            lib,
            artist_id,
            record: None,
            info: None,
            expanded: false,
            photo_arriving: false,
            bio_arriving: false,
            _arrived: None,
            looking_up: true,
            look_again: chrome::LookAgain::Idle,
            loaded_version: None,
            request: 0,
            _load: None,
            _enrich: None,
            extras: Extras::default(),
            pictures: Rc::new([]),
            across: None,
            found: None,
            _opened: None,
            chosen: None,
            dark: Paint::of(window, cx).look.dark,
            patient: true,
            along: StripState::default(),
            _drift: drift,
            read: Some(read),
            reading: Some(reading),
            _choosing: None,
            _gather: None,
            width: Rc::new(Cell::new(None)),
            items: Rc::new(Vec::new()),
            grid: None,
            as_list,
            list: ListState::new(0, ListAlignment::Top, crate::components::OVERDRAW),
            restore,
            selection: Selection::default(),
            pick: None,
            records: std::collections::HashMap::new(),
            tiles: Tiles::default(),
            menu: None,
            starting: HashSet::new(),
            focus: cx.focus_handle().tab_stop(true),
            cursor: Default::default(),
            spot: Default::default(),
            keyed: false,
            _subscriptions: subscriptions,
        };
        this.load(cx);
        this.enrich(cx);
        this.gather(cx);
        this
    }

    /// Everything the page draws, read together and again when the library
    /// moves. The biography comes from the cache here; `enrich` asks further.
    fn load(&mut self, cx: &mut Context<Self>) {
        let version = self.lib.feed.read(cx).library_version;
        if version.is_none() || version == self.loaded_version {
            return;
        }
        self.loaded_version = version;
        self.request += 1;
        let request = self.request;
        let (engine, id) = (self.lib.engine.clone(), self.artist_id);
        let reading = self.reading.take();
        let grace = cx.background_executor().timer(GRACE);
        self._load = Some(cx.spawn(async move |this, cx| {
            // Read together: each is its own query, and the page waits for all.
            let (artist, albums, features, info) = futures::join!(
                engine.clone().artist(id),
                engine
                    .clone()
                    .albums(Some(id), AlbumSort::Year, 0, None, BrowseFilter::default()),
                engine.clone().artist_features(id),
                engine.clone().artist_info(id),
            );
            let (artist, info) = (artist.ok().flatten(), info.ok().flatten());
            let (albums, features) = (albums.unwrap_or_default(), features.unwrap_or_default());
            // Only when there is nothing else to show: an artist with records
            // has their tracks one click away on each.
            let appearances = if albums.is_empty() {
                engine.tracks(None, Some(id)).await.unwrap_or_default()
            } else {
                Vec::new()
            };
            if let Some(reading) = reading {
                futures::future::select(reading, std::pin::pin!(grace)).await;
            }
            this.update(cx, |this, cx| {
                if this.request != request {
                    return;
                }
                // Held before the items change under it.
                if this.restore.is_none() {
                    this.restore = this.anchor();
                }
                this.records.clear();
                this.record = Some(Rc::new(Record {
                    artist,
                    albums,
                    features,
                    appearances,
                }));
                this.grid = None;
                if this.info.is_none() {
                    this.info = info;
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// The biography and photograph, from the cache while it is fresh and
    /// otherwise fetched: seconds on a miss, never waited on.
    fn enrich(&mut self, cx: &mut Context<Self>) {
        let (engine, id) = (self.lib.engine.clone(), self.artist_id);
        self._enrich = Some(cx.spawn(async move |this, cx| {
            let found = engine.fetch_artist_info(id).await;
            this.update(cx, |this, cx| this.answered(found, cx)).ok();
        }));
    }

    fn look_again(&mut self, cx: &mut Context<Self>) {
        self.look_again = chrome::LookAgain::Looking;
        self.about_changed(cx);
        let (engine, id) = (self.lib.engine.clone(), self.artist_id);
        self._enrich = Some(cx.spawn(async move |this, cx| {
            let found = engine.refresh_artist_info(id).await;
            this.update(cx, |this, cx| this.answered(found, cx)).ok();
        }));
    }

    fn answered(
        &mut self,
        found: Result<Option<ArtistInfo>, koan_runtime::KoanError>,
        cx: &mut Context<Self>,
    ) {
        let again = self.look_again == chrome::LookAgain::Looking && found.is_ok();
        self.look_again = match &found {
            Ok(_) => chrome::LookAgain::Idle,
            Err(e) => {
                log::info!("looking artist {} up: {e}", self.artist_id);
                chrome::LookAgain::Failed
            }
        };
        self.looking_up = false;
        self.enriched(found.ok().flatten(), cx);
        if again {
            self.gather(cx);
        }
    }

    /// The last item's height may have changed.
    /// Further pictures and controversies, as they come: never waited on.
    fn gather(&mut self, cx: &mut Context<Self>) {
        let (engine, id) = (self.lib.engine.clone(), self.artist_id);
        self._gather = Some(cx.spawn(async move |this, cx| {
            let until = Instant::now() + gathered::PATIENCE;
            loop {
                let seen = engine.clone().artist_gathered_mark(id).await;
                let found = match engine.clone().artist_gathered(id).await {
                    Ok(found) => found,
                    Err(e) => {
                        log::info!("what is gathered of artist {id}: {e}");
                        this.update(cx, |this, _| this.read.take()).ok();
                        return;
                    }
                };
                let complete = found.complete;
                // The text and photograph come with the rest.
                let info = engine.clone().artist_info(id).await.ok().flatten();
                let shown = this.update(cx, |this, cx| {
                    this.gathered(found, cx);
                    let says = info
                        .as_ref()
                        .is_some_and(|i| i.bio.is_some() || i.has_image);
                    if says && this.info != info {
                        // A photograph alone leaves the lookup to end.
                        this.looking_up &= info.as_ref().is_some_and(|i| i.bio.is_none());
                        this.enriched(info, cx);
                    }
                });
                if complete || shown.is_err() || Instant::now() >= until {
                    return;
                }
                engine
                    .clone()
                    .artist_gathered_moved(id, seen, gathered::PAUSE)
                    .await;
            }
        }));
    }

    fn gathered(&mut self, mut found: Gathered, cx: &mut Context<Self>) {
        let pictures = std::mem::take(&mut found.pictures);
        self.extras.found = found;
        self.pictures = pictures.into();
        self.lead(cx);
        self.read.take();
        self.about_changed(cx);
    }

    /// Chooses the picture across the top of the page, passing by one that
    /// could not be fetched, and gives the window its colours.
    fn lead(&mut self, cx: &mut Context<Self>) {
        let across = gathered::across(&self.pictures, self.dark, self.patient, self.chosen, |id| {
            crate::pictures::seen(id, cx)
        });
        if self.across.is_some() != across.is_some() && !self.items.is_empty() {
            // The room opens only in sight: the list measures an item above
            // what it shows once, and would keep the height that one had then.
            let stood = self
                .list
                .bounds_for_item(0)
                .filter(|_| across.is_some() && self.list.logical_scroll_top().item_ix == 0);
            self.found = stood.map(|at| (cx.background_executor().now(), at.size.height));
            self.list.remeasure_items(0..1);
            // And again once it is open, for a page scrolled on meanwhile.
            self._opened = self.found.map(|_| {
                let timer = cx.background_executor().timer(Motion::SETTLE);
                cx.spawn(async move |this, cx| {
                    timer.await;
                    this.update(cx, |this, cx| {
                        this.list.remeasure_items(0..1);
                        cx.notify();
                    })
                    .ok();
                })
            });
        }
        self.across = across;
        let chosen = across.filter(|across| across.chosen);
        if let Some(Across { at, .. }) = chosen {
            self.chosen = Some(self.pictures[at].id);
        } else if across.is_some() && self._choosing.is_none() {
            let timer = cx.background_executor().timer(CHOOSING);
            self._choosing = Some(cx.spawn(async move |this, cx| {
                timer.await;
                this.update(cx, |this, cx| {
                    this.patient = false;
                    this.lead(cx);
                    cx.notify();
                })
                .ok();
            }));
        }
        let picture =
            chosen.and_then(|across| crate::pictures::landed(self.pictures[across.at].id, cx));
        crate::root::ShownRecord::banner(self.artist_id, picture, cx);
    }

    /// Moves the row of pictures along, while it is on screen in the window
    /// in front.
    fn drift(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self
            .list
            .bounds_for_item(self.items.len().saturating_sub(1))
            .is_some_and(|b| b.intersects(&self.list.viewport_bounds()));
        if shown && window.is_window_active() {
            self.along.drift(window, cx);
        }
    }

    /// The last item: the biography, then any pictures and controversies.
    fn ending(
        &mut self,
        p: &Paint,
        record: &Record,
        grid: Grid,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let about = self.about(p, cx);
        let name = record.artist.as_ref().map(|a| a.name.clone());
        let pictures = gathered::pictures(
            &self.pictures,
            self.across
                .map(|across| across.at)
                .or_else(|| self.pictures.iter().position(|p| p.heading)),
            name.unwrap_or_default().into(),
            grid,
            &self.along,
        );
        let controversies = gathered::controversies(
            &self.extras,
            cx.listener(|this, _, _, cx| {
                this.extras.all_controversies = true;
                this.about_changed(cx);
            }),
        );
        let more = pictures.is_some() || controversies.is_some();
        div()
            .w_full()
            .child(about)
            .children(pictures)
            .children(controversies)
            .when(more, |d| d.pb(RowMetrics::page_top(&p.look)))
            .into_any_element()
    }

    fn about_changed(&mut self, cx: &mut Context<Self>) {
        let last = self.items.len();
        self.list.remeasure_items(last.saturating_sub(1)..last);
        cx.notify();
    }

    fn enriched(&mut self, fetched: Option<ArtistInfo>, cx: &mut Context<Self>) {
        if let Some(fetched) = fetched {
            let (had_photo, had_bio) = self
                .info
                .as_ref()
                .map_or((false, false), |i| (i.has_image, i.bio.is_some()));
            let drawn = self.record.is_some();
            self.photo_arriving |= fetched.has_image && !had_photo && drawn;
            if fetched.has_image && !had_photo {
                let art = Art::Artist(self.artist_id);
                self.lib.covers.update(cx, |c, _| c.photo_found(art));
                // Which of the pictures heads the page is known only now.
                self.gather(cx);
                // The window wears the photo too, easing over from
                // the playing record's colours.
                crate::root::ShownRecord::photo_found(self.artist_id, cx);
            }
            self.bio_arriving |= fetched.bio.is_some() && !had_bio && drawn;
            if self.photo_arriving || self.bio_arriving {
                let timer = cx.background_executor().timer(Motion::NORMAL);
                self._arrived = Some(cx.spawn(async move |this, cx| {
                    timer.await;
                    this.update(cx, |this, _| {
                        this.photo_arriving = false;
                        this.bio_arriving = false;
                    })
                    .ok();
                }));
            }
            self.info = Some(fetched);
            self.list.remeasure_items(0..1);
        }
        self.about_changed(cx);
    }

    /// The items for `record`, its records cut into rows of `columns`.
    fn cut(record: &Record, columns: usize) -> Vec<Item> {
        let mut items = vec![Item::Header];
        let rows = |items: &mut Vec<Item>, features: bool, from: usize, len: usize| {
            let mut start = from;
            while start < from + len {
                let end = (start + columns).min(from + len);
                items.push(Item::Records {
                    features,
                    range: start..end,
                });
                start = end;
            }
        };
        // Headed even when there is one section, so a discography of albums
        // alone still says what it is.
        for (section, start, len) in sections(&record.albums) {
            // In the release's own words; the heading puts them in the
            // theme's case.
            items.push(Item::Heading(
                koan_runtime::release_section_title(section).into(),
                Heading::Section(section),
            ));
            rows(&mut items, false, start, len);
        }
        if !record.features.is_empty() {
            items.push(Item::FeaturesHeading);
            rows(&mut items, true, 0, record.features.len());
        }
        if !record.appearances.is_empty() {
            items.push(Item::Heading("appears on".into(), Heading::Appearances));
            items.extend((0..record.appearances.len()).map(Item::Track));
        }
        items.push(Item::About);
        items
    }

    /// A heading's line, with the space above it and below.
    fn heading_height(p: &Paint) -> Pixels {
        SectionHeading::height(&p.look)
    }

    /// How many records a row holds.
    fn across_row(&self, grid: Grid) -> usize {
        if self.as_list { 1 } else { grid.columns }
    }

    fn height(&self, p: &Paint, ix: usize, item: &Item, grid: Grid) -> f32 {
        let measured = |or: Pixels| self.list.bounds_for_item(ix).map_or(or, |b| b.size.height);
        f32::from(match item {
            Item::Header => measured(Pixels::from(HEADER_GUESS)),
            Item::Heading(..) | Item::FeaturesHeading => Self::heading_height(p),
            Item::Records { .. } if self.as_list => measured(album_row::height(p)),
            Item::Records { .. } => grid.row,
            Item::Track(_) => rows::art_height(p),
            Item::About => measured(Pixels::ZERO),
        })
    }

    /// The item at the top of the screen, by what it shows.
    fn anchor(&self) -> Option<Anchor> {
        let record = self.record.as_ref()?;
        let top = self.list.logical_scroll_top();
        let item = self.items.get(top.item_ix)?;
        let at = match item {
            Item::Header => Anchored::Header,
            Item::Heading(_, heading) => Anchored::Heading(*heading),
            Item::FeaturesHeading => Anchored::Heading(Heading::Features),
            Item::Records { features, range } => {
                let albums = if *features {
                    &record.features
                } else {
                    &record.albums
                };
                Anchored::Album {
                    id: albums.get(range.start)?.id,
                    features: *features,
                }
            }
            Item::Track(i) => Anchored::Track(record.appearances.get(*i)?.id),
            Item::About => Anchored::About,
        };
        Some(Anchor {
            at,
            offset: top.offset_in_item,
            item_ix: top.item_ix,
        })
    }

    /// The item that shows `anchor` in the items as now cut.
    fn find(&self, p: &Paint, record: &Record, anchor: Anchor) -> ListOffset {
        let item_ix = self.items.iter().position(|item| match (item, anchor.at) {
            (Item::Header, Anchored::Header) => true,
            (Item::Heading(_, heading), Anchored::Heading(h)) => *heading == h,
            (Item::FeaturesHeading, Anchored::Heading(Heading::Features)) => true,
            (Item::Records { features, range }, Anchored::Album { id, features: f })
                if *features == f =>
            {
                let albums = if *features {
                    &record.features
                } else {
                    &record.albums
                };
                albums
                    .get(range.clone())
                    .is_some_and(|a| a.iter().any(|a| a.id == id))
            }
            (Item::Track(i), Anchored::Track(id)) => {
                record.appearances.get(*i).is_some_and(|t| t.id == id)
            }
            (Item::About, Anchored::About) => true,
            _ => false,
        });
        match item_ix {
            Some(item_ix) => ListOffset {
                item_ix,
                // A place left partway down a tile is past a list row's end.
                offset_in_item: match self.items[item_ix] {
                    Item::Records { .. }
                        if self.as_list && anchor.offset >= album_row::height(p) =>
                    {
                        Pixels::ZERO
                    }
                    _ => anchor.offset,
                },
            },
            // Gone from the page (a record the library lost): the place it
            // was, rather than the top.
            None => ListOffset {
                item_ix: anchor.item_ix.min(self.items.len().saturating_sub(1)),
                offset_in_item: Pixels::ZERO,
            },
        }
    }

    /// How far down the page is scrolled, in points.
    fn offset(&self, p: &Paint) -> Pixels {
        let Some(grid) = self.grid else {
            return Pixels::ZERO;
        };
        let top = self.list.logical_scroll_top();
        let above: f32 = self.items[..top.item_ix.min(self.items.len())]
            .iter()
            .enumerate()
            .map(|(ix, item)| self.height(p, ix, item, grid))
            .sum();
        Pixels::from(above) + top.offset_in_item
    }

    /// Each item's distance from the screen, ranked as the grid ranks its
    /// rows: on screen, then nearest first, up to two screens away. Until the
    /// header is laid out its height is a guess, but the scroll position and
    /// every item's place are measured with the same guess, so it cancels
    /// for everything below the header.
    fn aim(&mut self, p: &Paint, grid: Grid, scale: f32, cx: &mut Context<Self>) {
        let Some(record) = self.record.clone() else {
            return;
        };
        let viewport = f32::from(self.list.viewport_bounds().size.height).max(1.0);
        let top = f32::from(self.offset(p));
        let bottom = top + viewport;
        let mut y = 0.0;
        let mut ranked = Vec::new();
        let side = if self.as_list {
            album_row::sleeve(p)
        } else {
            grid.side
        };
        for (ix, item) in self.items.iter().enumerate() {
            let h = self.height(p, ix, item, grid);
            let distance = (y - bottom).max(top - (y + h)).max(0.0);
            y += h;
            if distance > 2.0 * viewport {
                continue;
            }
            let priority = if distance == 0.0 {
                Priority::Visible
            } else {
                Priority::Ahead(distance)
            };
            match item {
                Item::Header if self.info.as_ref().is_some_and(|i| i.has_image) => {
                    ranked.push((
                        Key::new(
                            Art::Artist(self.artist_id),
                            RowMetrics::artist_photo(&p.look),
                            scale,
                        ),
                        priority,
                    ));
                }
                Item::Records { features, range } => {
                    let albums = if *features {
                        &record.features
                    } else {
                        &record.albums
                    };
                    for album in albums.get(range.clone()).unwrap_or_default() {
                        ranked.push((Key::new(Art::Album(album.id), side, scale), priority));
                    }
                }
                Item::Track(i) => {
                    if let Some(album) = record.appearances.get(*i).and_then(|t| t.album_id) {
                        ranked.push((
                            Key::new(Art::Album(album), Pixels::from(rows::SLEEVE), scale),
                            priority,
                        ));
                    }
                }
                _ => {}
            }
        }
        let owner = cx.entity_id();
        self.lib
            .covers
            .update(cx, |c, cx| c.request(owner, ranked, cx));
    }

    fn pick(&mut self) -> Option<PlayableDrag> {
        if !self.selection.is_active() || self.selection.picked().is_empty() {
            return None;
        }
        let revision = self.selection.revision();
        if self.pick.as_ref().is_none_or(|(r, _)| *r != revision) {
            let picked = self.selection.picked();
            let label = chrome::count(picked.len() as u64, "item", "items");
            self.pick = Some((revision, PlayableDrag::new(picked, label)));
        }
        self.pick.as_ref().map(|(_, drag)| drag.clone())
    }

    /// The page's rows as the keys walk them: each list item holding tiles
    /// or a track, and the part of `order` it shows.
    fn lines(&self) -> Vec<(usize, std::ops::Range<usize>)> {
        let Some(r) = &self.record else {
            return Vec::new();
        };
        let (albums, features) = (r.albums.len(), r.albums.len() + r.features.len());
        self.items
            .iter()
            .enumerate()
            .filter_map(|(ix, item)| match item {
                Item::Records {
                    features: false,
                    range,
                } => Some((ix, range.clone())),
                Item::Records {
                    features: true,
                    range,
                } => Some((ix, albums + range.start..albums + range.end)),
                Item::Track(t) => Some((ix, features + t..features + t + 1)),
                _ => None,
            })
            .collect()
    }

    fn order(&self) -> Vec<Playable> {
        let Some(r) = &self.record else {
            return Vec::new();
        };
        r.albums
            .iter()
            .chain(&r.features)
            .map(|a| Playable::Album(a.id))
            .chain(r.appearances.iter().map(|t| Playable::Track(t.id)))
            .collect()
    }

    fn item(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = &Paint::of(window, cx);
        let (Some(record), Some(grid), Some(item)) =
            (self.record.clone(), self.grid, self.items.get(ix).cloned())
        else {
            return div().into_any_element();
        };
        let scale = window.scale_factor();
        match item {
            // Below the bar, which the page scrolls under; a picture across
            // the page starts at the very top, beneath the bar, and runs out
            // to the page's edges.
            Item::Header => {
                let header = self.header(p, &record, scale, window, cx);
                match self.banner(&record, window, cx) {
                    Some(banner) => div()
                        .mx(-RowMetrics::page_margin(&p.look))
                        .child(banner.header(header)),
                    None => div()
                        .pt(crate::components::bar_inset(window, cx))
                        .child(Stack::block().page_head().w_full().child(header)),
                }
                .into_any_element()
            }
            Item::About => self.ending(p, &record, grid, cx),
            Item::Heading(title, _) => SectionHeading::new(title).into_any_element(),
            Item::FeaturesHeading => {
                let items: Vec<Playable> = record
                    .features
                    .iter()
                    .map(|a| Playable::Album(a.id))
                    .collect();
                let (lib, items2, lib2) = (self.lib.clone(), items.clone(), self.lib.clone());
                SectionHeading::new("features on")
                    .trailing(
                        chrome::text_button("features-play", "play").on_click(move |_, _, cx| {
                            actions::play(&lib, &items, false, cx).detach()
                        }),
                    )
                    .trailing(
                        chrome::text_button("features-shuffle", "shuffle").on_click(
                            move |_, _, cx| actions::play(&lib2, &items2, true, cx).detach(),
                        ),
                    )
                    .into_any_element()
            }
            Item::Records { features, range } => {
                let (albums, first) = if features {
                    (&record.features, record.albums.len() + range.start)
                } else {
                    (&record.albums, range.start)
                };
                // Each tile's place is in its section, not its row.
                let section = (range.start, albums.len());
                let Some(albums) = albums.get(range) else {
                    return div().into_any_element();
                };
                if self.as_list {
                    let Some(album) = albums.first() else {
                        return div().into_any_element();
                    };
                    // A row insets itself by the page's margin, as the body
                    // does.
                    return div()
                        .mx(-RowMetrics::page_margin(&p.look))
                        .child(self.album_row(p, album, first, section, features, ix, scale, cx))
                        .into_any_element();
                }
                self.tiles(albums, first, section, features, grid, scale, cx)
                    .into_any_element()
            }
            Item::Track(index) => {
                let Some(track) = record.appearances.get(index) else {
                    return div().into_any_element();
                };
                let item = Playable::Track(track.id);
                let selected = self.selection.contains(item);
                let drag = match (selected, self.pick()) {
                    (true, Some(pick)) => pick,
                    _ => {
                        PlayableDrag::new(&[item], track.title.clone()).with_sleeve(track.album_id)
                    }
                };
                let sleeve = track.album_id.map(|album| {
                    let key = Key::new(Art::Album(album), Pixels::from(rows::SLEEVE), scale);
                    self.lib.covers.update(cx, |c, _| c.sleeve(key))
                });
                let feed = self.lib.feed.read(cx);
                let state = RowState {
                    lead: (index + 1).to_string().into(),
                    lead_width: rows::lead_width(p, record.appearances.len(), window),
                    current: feed.playing_track == Some(track.id),
                    favourite: feed.is_favourite(item),
                    selected,
                    gathered: true,
                    transfer: feed.transfers.get(&track.id).copied(),
                    saved: feed.is_saved(track.id),
                    out_of_reach: feed.out_of_reach,
                    drag,
                    kind: crate::components::RowKind::Art,
                    wraps: true,
                    note: None,
                    cursor: (self.keyed
                        && self.cursor.at
                            == Some(record.albums.len() + record.features.len() + index))
                    .then(|| self.spot.clone()),
                    place: Some((index, record.appearances.len())),
                    reveal: p.a11y.then(|| rows::Reveal::List(self.list.clone(), ix)),
                };
                // A row insets itself by the page's margin, as the body does.
                div()
                    .mx(-RowMetrics::page_margin(&p.look))
                    .child(rows::track_row(
                        p,
                        track,
                        index,
                        state,
                        sleeve,
                        Some(self.artist_id),
                        cx,
                    ))
                    .into_any_element()
            }
        }
    }

    /// What a drag of `item`, or its menu, acts on: the pick when it is in
    /// it, with the pick's revision and what ends it, or itself.
    fn carried(
        &mut self,
        item: Playable,
        title: &SharedString,
        cx: &mut Context<Self>,
    ) -> (PlayableDrag, Option<u64>, actions::After) {
        match self.pick().filter(|_| self.selection.contains(item)) {
            Some(pick) => {
                let entity = cx.entity();
                let after: actions::After = Some(Rc::new(move |cx: &mut App| {
                    entity.update(cx, |this, cx| {
                        this.selection.end();
                        cx.notify();
                    })
                }));
                (pick, Some(self.selection.revision()), after)
            }
            None => (PlayableDrag::new(&[item], title.clone()), None, None),
        }
    }

    /// `album`'s strings as the view in force words them.
    fn worded(&mut self, album: &Album, features: bool) -> Rc<TileRecord> {
        let (artist, as_list) = (self.artist_id, self.as_list);
        self.records
            .entry(album.id)
            .or_insert_with(|| {
                Rc::new(match (features, as_list) {
                    (true, _) => TileRecord::of(album),
                    (false, true) => TileRecord::beside(album, artist),
                    (false, false) => TileRecord::on_page_of(album, artist),
                })
            })
            .clone()
    }

    /// One record of the list: `at` in the keyboard's order, `item_ix` in the
    /// page's items.
    #[allow(clippy::too_many_arguments)]
    fn album_row(
        &mut self,
        p: &Paint,
        album: &Album,
        at: usize,
        place: (usize, usize),
        features: bool,
        item_ix: usize,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let record = self.worded(album, features);
        let item = Playable::Album(album.id);
        let (drag, _, after) = self.carried(item, &record.title, cx);
        let key = Key::new(Art::Album(album.id), album_row::sleeve(p), scale);
        let sleeve = self
            .lib
            .covers
            .update(cx, |c: &mut Covers, _| c.sleeve(key));
        let feed = self.lib.feed.read(cx);
        let state = AlbumRowState {
            favourite: feed.is_favourite(item),
            playing: feed.playing_album == Some(album.id),
            selected: self.selection.contains(item),
            cursor: (self.keyed && self.cursor.at == Some(at)).then(|| self.spot.clone()),
            sleeve,
            drag,
            after,
            place,
            reveal: p
                .a11y
                .then(|| rows::Reveal::List(self.list.clone(), item_ix)),
        };
        album_row::album_row(p, &record, state, cx)
    }

    #[allow(clippy::too_many_arguments)]
    fn tiles(
        &mut self,
        albums: &[Album],
        first: usize,
        (start, total): (usize, usize),
        features: bool,
        grid: Grid,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let height = grid.tile_height();
        let mut tiles = Vec::with_capacity(albums.len());
        for (ix, album) in albums.iter().enumerate() {
            let record = self.worded(album, features);
            let item = Playable::Album(album.id);
            let selected = self.selection.contains(item);
            let (drag, pick, after) = self.carried(item, &record.title, cx);
            let key = Key::new(Art::Album(album.id), grid.side, scale);
            let sleeve = self
                .lib
                .covers
                .update(cx, |c: &mut Covers, _| c.sleeve(key));
            let feed = self.lib.feed.read(cx);
            let state = TileState {
                favourite: feed.is_favourite(item),
                playing: feed.playing_album == Some(album.id),
                arriving: feed.arriving.contains_key(&album.id),
                selecting: self.selection.is_active(),
                selected,
                starting: self.starting.contains(&album.id),
                cursor: (self.keyed && self.cursor.at == Some(first + ix))
                    .then(|| self.spot.clone()),
                show_artist: !record.credit.is_empty(),
                side: grid.side,
                sleeve,
                drag,
                pick,
                after,
                place: (start + ix, total),
            };
            tiles.push(self.tiles.tile(&record, state, height, cx));
        }
        // Inside the page's margin already, which is the grid's inset.
        div().flex().gap(grid.gap).h(grid.row).children(tiles)
    }

    /// The picture across the top of the page.
    fn banner(
        &self,
        record: &Record,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Masthead> {
        let name = record.artist.as_ref().map(|a| a.name.clone());
        let room = Masthead::room(self.width.get()?, window, cx);
        let name = name.unwrap_or_default().into();
        gathered::banner(&self.pictures, self.across?, name, room, self.found, cx)
    }

    fn header(
        &mut self,
        p: &Paint,
        record: &Record,
        scale: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PageHeader {
        let id = self.artist_id;
        let item = Playable::Artist(id);
        let name = record
            .artist
            .as_ref()
            .map(|a| a.name.clone())
            .unwrap_or_default();
        // No box until the artist is known to have a photo: the header
        // starts at the page's edge. Once known, the box holds its place with
        // the placeholder in it, so the photo itself landing moves nothing;
        // a photo known only after the page drew grows its box in.
        let side = RowMetrics::artist_photo(&p.look);
        let arriving = self.photo_arriving;
        // The box stays only while a photo may yet come: one the covers found
        // there is none of (refused, its address gone) gives the header its
        // room back.
        let no_photo = self
            .lib
            .covers
            .read(cx)
            .is_absent(Art::Artist(self.artist_id));
        let photo = self
            .info
            .as_ref()
            .is_some_and(|i| i.has_image && !no_photo && self.across.is_none())
            .then(|| {
                let art = self.photo(side, scale, cx).unwrap_or(CoverArt::Missing);
                Reveal::new(
                    ("artist-photo", id as u64),
                    Size {
                        width: side,
                        height: side,
                    },
                    self.opening(name.clone().into())
                        .child(Cover::new(art, side).id(("artist-photo-cover", id as u64))),
                )
                .arriving(arriving)
            });
        // An artist with no records of their own is counted by the tracks
        // they appear on, which the page lists instead.
        let detail = match record.albums.len() as u64 {
            0 => chrome::count(record.appearances.len() as u64, "track", "tracks"),
            albums => chrome::count(albums, "album", "albums"),
        };
        let mut header =
            super::header::playable_header(&self.lib, item, name, window, cx).detail(detail);
        if let Some(photo) = photo {
            header = header.art(photo);
        }
        header
    }

    /// The article's opening, under "about" after the records, as the Mac's
    /// page has it; a spinner while it is looked up; word of it when there is
    /// none.
    fn about(&mut self, p: &Paint, cx: &mut Context<Self>) -> AnyElement {
        let id = self.artist_id;
        let again = chrome::look_again(
            self.look_again,
            p,
            cx.listener(|this, _, _, cx| this.look_again(cx)),
        );
        let Some(bio) = self.info.as_ref().and_then(|i| i.bio.clone()) else {
            // Nobody was asked, as for "Various Artists".
            if !self.looking_up && self.info.is_none() && self.look_again == chrome::LookAgain::Idle
            {
                return div().into_any_element();
            }
            if !self.looking_up {
                return Stack::row()
                    .inset_top(Space::L)
                    .space(Space::M)
                    .type_role(Type::Fine)
                    .tone(Tone::Muted)
                    .when(self.info.is_some(), |d| {
                        d.child("nothing found about this artist")
                    })
                    .child(again)
                    .into_any_element();
            }
            return Stack::row()
                .inset_top(Space::L)
                .space(Space::S)
                .type_role(Type::Control)
                .tone(Tone::Muted)
                .items_center()
                .child(Spinner::new(p.look.font_size(TypeRole::Control)))
                .child("looking up biography…")
                .into_any_element();
        };
        let info = self.info.as_ref();
        let long = bio.len() > BIO_CLAMP;
        // As wide as the page, up to a reading measure, so it wraps on a
        // phone too.
        let mut text = Text::new(Type::Control)
            .tone(Tone::Muted)
            .measure(Measure::Prose)
            .child(bio.replace('\n', "\n\n"));
        if long && !self.expanded {
            text = text.line_clamp(4).text_ellipsis();
        }
        let links = Stack::wrapping()
            .space(Space::M)
            .type_role(Type::Fine)
            .tone(Tone::Muted)
            .when(long && !self.expanded, |d| {
                d.child(
                    div()
                        .id("bio-more")
                        .cursor_pointer()
                        .underline()
                        .child("more")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.expanded = true;
                            let last = this.items.len();
                            this.list.remeasure_items(last.saturating_sub(1)..last);
                            cx.notify();
                        })),
                )
            })
            .when_some(info.and_then(|i| i.bio_url.clone()), |d, url| {
                d.child(
                    div()
                        .id("bio-source")
                        .cursor_pointer()
                        .underline()
                        .child(format!(
                            "from {}",
                            koan_core::artist_info::site(&url).to_lowercase()
                        ))
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                )
            })
            .when_some(self.photo_credit(), |d, credit| {
                d.child(div().max_w_full().child(format!("photo: {credit}")))
            })
            .child(again);
        div()
            .w_full()
            .pb(RowMetrics::page_top(&p.look))
            .child(SectionHeading::new("about"))
            .child({
                let body = Stack::column()
                    .space(Space::S)
                    .w_full()
                    .child(text)
                    .child(links);
                if self.bio_arriving {
                    FadeIn::new(("artist-bio", id as u64), body).into_any_element()
                } else {
                    body.into_any_element()
                }
            })
            .into_any_element()
    }

    /// Whose the picture at the head of the page is.
    fn photo_credit(&self) -> Option<String> {
        match self.across.and_then(|across| self.pictures.get(across.at)) {
            Some(picture) => Some(picture.credit.clone()),
            None => self.info.as_ref()?.image_credit.clone(),
        }
    }

    /// The artist's photo, once it has been found and decoded.
    /// What the header's photo sits in: a way into the viewer once the
    /// picture is among those gathered.
    fn opening(&self, name: SharedString) -> Stateful<Div> {
        let photo = div().id("artist-photo-open");
        let all = self.pictures.clone();
        if !all.first().is_some_and(|p| p.heading) {
            return photo;
        }
        photo
            .role(a11y::Role::Button)
            .aria_label("show pictures")
            .cursor_pointer()
            .on_click(move |_, window, cx| {
                crate::artwork::show_pictures(all.clone(), 0, name.clone(), window, cx)
            })
    }

    fn photo(&mut self, side: Pixels, scale: f32, cx: &mut Context<Self>) -> Option<CoverArt> {
        if !self.info.as_ref().is_some_and(|i| i.has_image) {
            return None;
        }
        let key = Key::new(Art::Artist(self.artist_id), side, scale);
        match self.lib.covers.update(cx, |c, _| c.sleeve(key)) {
            Sleeve::Ready(image, _) => Some(CoverArt::Image(image)),
            Sleeve::Colour(colour) => Some(CoverArt::Colour(colour)),
            Sleeve::Waiting => Some(CoverArt::Loading),
            Sleeve::None => None,
        }
    }
    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        let order = self.order();
        self.selection.select_all(&order);
        cx.notify();
    }

    fn dismiss(&mut self, _: &Dismiss, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selection.is_clear() {
            self.selection.end();
            cx.notify();
        }
    }
}

/// The sections of an artist's records, in page order, as (section, start,
/// length): the engine lists them section by section, so a section is a run.
fn sections(albums: &[Album]) -> Vec<(ReleaseSection, usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0;
    for i in 1..=albums.len() {
        if i == albums.len() || albums[i].release_section != albums[start].release_section {
            out.push((albums[start].release_section, start, i - start));
            start = i;
        }
    }
    out
}

impl actions::Menus for ArtistPage {
    fn lib(&self) -> &Lib {
        &self.lib
    }

    fn menu_target(&mut self) -> &mut Option<actions::MenuTarget> {
        &mut self.menu
    }

    fn menu_target_ref(&self) -> &Option<actions::MenuTarget> {
        &self.menu
    }

    fn cursor_spot(&self) -> Option<crate::components::CursorSpot> {
        Some(self.spot.clone())
    }
}

impl TileHost for ArtistPage {
    fn revealed(&mut self, album: i64, cx: &mut Context<Self>) {
        let Some(r) = &self.record else { return };
        let Some(at) = r
            .albums
            .iter()
            .chain(&r.features)
            .position(|record| record.id == album)
        else {
            return;
        };
        if let Some((item, _)) = self
            .lines()
            .into_iter()
            .find(|(_, range)| range.contains(&at))
        {
            crate::components::reveal_around_list(&self.list, item);
            cx.notify();
        }
    }

    fn clicked(
        &mut self,
        album: i64,
        part: Part,
        modifiers: Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        let item = Playable::Album(album);
        let order = self.order();
        // The keyboard carries on from the tile clicked.
        if let Some(at) = order.iter().position(|p| *p == item) {
            self.cursor.click(at, modifiers.shift);
        }
        if self
            .selection
            .take(item, modifiers.shift, modifiers.secondary(cx), &order)
        {
            cx.notify();
            return;
        }
        match part {
            Part::Sleeve => {
                self.starting.insert(album);
                cx.notify();
                let started = actions::play(&self.lib, &[item], false, cx);
                self.lib
                    .nav
                    .update(cx, |nav, cx| nav.open(Page::Album(album), cx));
                cx.spawn(async move |this, cx| {
                    started.await;
                    this.update(cx, |this, cx| {
                        this.starting.remove(&album);
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            Part::Title => self
                .lib
                .nav
                .update(cx, |nav, cx| nav.open(Page::Album(album), cx)),
            Part::Artist(artist) => self
                .lib
                .nav
                .update(cx, |nav, cx| nav.open(Page::Artist(artist), cx)),
            Part::Heart => self
                .lib
                .feed
                .update(cx, |f, cx| f.toggle_favourite(item, cx)),
        }
    }
}

impl TrackList for ArtistPage {
    fn row_tracks(&self) -> Vec<&koan_runtime::Track> {
        self.record
            .as_ref()
            .map(|r| r.appearances.iter().collect())
            .unwrap_or_default()
    }

    fn clicked(
        &mut self,
        index: usize,
        track: i64,
        part: RowPart,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        match part {
            RowPart::Row => {
                if let Some(r) = &self.record {
                    let at = r.albums.len() + r.features.len() + index;
                    self.cursor.click(at, event.modifiers().shift);
                }
                let ids: Vec<i64> = self
                    .record
                    .as_ref()
                    .map(|r| r.appearances.iter().map(|t| t.id).collect())
                    .unwrap_or_default();
                let item = Playable::Track(track);
                let order = || ids.iter().map(|id| Playable::Track(*id)).collect();
                if rows::select(&mut self.selection, item, event, order, cx) {
                    actions::play_list(&self.lib, self.row_tracks(), index, cx);
                }
                cx.notify();
            }
            part => part.follow(track, &self.lib, cx),
        }
    }
}

impl super::keys::KeyedList for ArtistPage {
    fn cursor(&mut self) -> &mut crate::components::ListCursor {
        &mut self.cursor
    }

    fn spot(&self) -> Option<&crate::components::CursorSpot> {
        Some(&self.spot)
    }

    fn len(&self) -> usize {
        self.record.as_ref().map_or(0, |r| {
            r.albums.len() + r.features.len() + r.appearances.len()
        })
    }

    fn columns(&self) -> usize {
        self.grid.map_or(1, |grid| self.across_row(grid))
    }

    /// Rows of a section's tiles hold the column; a section's last row may
    /// be short, and a track row is one.
    fn below(&self, at: usize, rows: isize) -> usize {
        super::keys::line_below(
            &self
                .lines()
                .into_iter()
                .map(|(_, range)| range)
                .collect::<Vec<_>>(),
            at,
            rows,
        )
    }

    /// One thing is marked, as a plain click marks a row, without starting
    /// a pick: the tiles still play on a click. A range starts one.
    fn pick(&mut self, from: usize, to: usize, _: &mut Context<Self>) {
        let order = self.order();
        super::keys::mark_range(&mut self.selection, &order, from, to);
    }

    fn toggle(&mut self, ix: usize, _: &mut Context<Self>) {
        let order = self.order();
        self.selection.click(order[ix], false, &order);
    }

    fn reveal(&mut self, ix: usize, _: &mut Context<Self>) {
        if let Some((item, _)) = self.lines().into_iter().find(|(_, r)| r.contains(&ix)) {
            self.list.scroll_to_reveal_item(item);
        }
    }

    /// Return opens a record, as a click on its title does, and plays the
    /// appearances from a track, as a double click does.
    fn activate(&mut self, ix: usize, _: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.record.clone() else { return };
        match self.order()[ix] {
            Playable::Album(album) => self
                .lib
                .nav
                .update(cx, |nav, cx| nav.open(Page::Album(album), cx)),
            _ => {
                let from = ix - r.albums.len() - r.features.len();
                actions::play_list(&self.lib, &r.appearances, from, cx);
            }
        }
    }

    fn menu_at(&mut self, ix: Option<usize>, cx: &mut Context<Self>) {
        let entity = cx.weak_entity();
        self.menu = ix.map(|ix| {
            let item = self.order()[ix];
            let album = match (item, &self.record) {
                (Playable::Track(id), Some(r)) => r
                    .appearances
                    .iter()
                    .find(|t| t.id == id)
                    .and_then(|t| t.album_id),
                _ => None,
            };
            actions::keyed_target(
                &self.selection,
                item,
                album,
                Some(std::rc::Rc::new(move |cx: &mut App| {
                    entity
                        .update(cx, |this, cx| {
                            this.selection.end();
                            cx.notify();
                        })
                        .ok();
                })),
            )
        });
    }
}

impl ArtistPage {
    /// What the toolbar's controls show of the page: whether records and
    /// tracks are being picked, and whether there are records to draw as
    /// tiles or a list.
    pub fn controls_show(&self) -> (bool, bool) {
        let records = self
            .record
            .as_ref()
            .is_some_and(|r| !r.albums.is_empty() || !r.features.is_empty());
        (self.selection.is_active(), records)
    }

    /// The page's controls, in the window's toolbar: tiles or a list, and
    /// select.
    pub fn controls(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (picking, records) = self.controls_show();
        crate::components::ToolbarGroup::new()
            .children(records.then(|| chrome::album_view_button(&self.lib, cx)))
            .child(chrome::pick_toggle(picking, cx))
            .into_any_element()
    }
}

impl chrome::Picking for ArtistPage {
    fn selection_mut(&mut self) -> &mut Selection {
        &mut self.selection
    }
}

impl Render for ArtistPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = &Paint::of(window, cx);
        // The picture across the page suits the appearance, which may change
        // while it shows: from those that are here, so that one goes straight
        // to the next.
        if std::mem::replace(&mut self.dark, p.look.dark) != p.look.dark {
            if self.chosen.take().is_some() {
                self.patient = false;
            }
            self.lead(cx);
        }
        let width = self.width.clone();
        let entity = cx.entity_id();
        let measure = crate::components::width_probe(width, entity);

        // Cut again when the record or the columns change; the scroll goes
        // back to where it was left once there is content under it.
        if let (Some(width), Some(record)) = (self.width.get(), self.record.clone()) {
            let grid = Grid::for_look(width, &p.look);
            let as_list = self.lib.browse.read(cx).album_view == AlbumView::List;
            if as_list != self.as_list {
                // The records at the top stay there in the other view, which
                // words them its own way.
                if self.restore.is_none() {
                    self.restore = self.anchor();
                }
                self.as_list = as_list;
                self.records.clear();
                self.grid = None;
            }
            // Only the room between tiles moved: the rows are cut as they were.
            if self.grid.is_some_and(|g| g.same_rows(&grid)) {
                self.grid = Some(grid);
            } else if self.grid != Some(grid) {
                // A change of columns keeps the place, as a new record does.
                if self.restore.is_none() {
                    self.restore = self.anchor();
                }
                self.grid = Some(grid);
                self.items = Rc::new(Self::cut(&record, self.across_row(grid)));
                self.list.reset(self.items.len());
                if let Some(anchor) = self.restore.take() {
                    let top = self.find(p, &record, anchor);
                    self.list.scroll_to(top);
                }
            }
            self.aim(p, grid, window.scale_factor(), cx);
        }

        // Tiles not drawn last frame go; a few new sleeves into the atlas.
        self.tiles.begin();
        if self.lib.covers.update(cx, |c, cx| {
            c.admit(UPLOAD_BYTES_PER_FRAME, Some(window), cx)
        }) {
            window.request_animation_frame();
        }
        let view = cx.weak_entity();
        // The page's margin is each item's: the list runs to the page's edges,
        // since it cuts off what its items draw past its own bounds.
        let body = Stack::block().size_full().child(
            list(self.list.clone(), move |ix, window, cx| {
                let item = view
                    .update(cx, |this, cx| this.item(ix, window, cx))
                    .unwrap_or_else(|_| div().into_any_element());
                Stack::block().page_margins().child(item).into_any_element()
            })
            .size_full()
            // Rows are laid out over the bottom padding as the list
            // scrolls: the last ends clear of a phone's foot.
            .pb(crate::components::foot_inset(window, cx)),
        );

        self.keyed = self.focus.is_focused(window);
        let len = super::keys::KeyedList::len(self);
        self.cursor.clamp(len);
        actions::list_menu(
            super::keys::keyed(
                div().key_context("Library List").track_focus(&self.focus),
                cx,
            ),
            cx.weak_entity(),
            actions::Menus::cursor_spot(self),
            window,
            cx,
        )
        .on_action(cx.listener(Self::select_all))
        .on_action(cx.listener(Self::dismiss))
        .relative()
        .size_full()
        .flex()
        .flex_col()
        .typeset(p, Type::Body, p.ink)
        .child(measure)
        .child(
            div()
                .id("artist-page-list")
                .relative()
                .flex_1()
                .min_h_0()
                .child(body)
                .child(crate::components::keep_clear(&self.spot, &self.list))
                // GPUI's scrollbar over a virtualised list, which koan-kit's ScrollArea cannot wrap.
                .child(
                    crate::components::Scrollbar::vertical(&self.list)
                        .under_bar()
                        .headed(self.across.is_some()),
                ),
        )
        .when(self.selection.is_active(), |d| {
            d.child(chrome::selection_bar(
                p,
                &self.lib,
                &self.selection,
                cx.entity(),
                cx,
            ))
        })
    }
}

impl Focusable for ArtistPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::tokens::Scale;
    use core::prelude::v1::test;

    fn album(id: i64, section: ReleaseSection) -> Album {
        Album {
            id,
            uid: None,
            title: String::new(),
            artist_id: 1,
            artist_name: String::new(),
            artist_credit: Vec::new(),
            year: None,
            codec: None,
            label: None,
            total_discs: None,
            total_tracks: None,
            added_at: None,
            on_device: None,
            release_badge: None,
            release_section: section,
        }
    }

    #[test]
    fn sections_are_runs_of_the_engines_order() {
        let albums = [
            album(1, ReleaseSection::Albums),
            album(2, ReleaseSection::Albums),
            album(3, ReleaseSection::Compilations),
        ];
        assert_eq!(
            sections(&albums),
            vec![
                (ReleaseSection::Albums, 0, 2),
                (ReleaseSection::Compilations, 2, 1)
            ]
        );
        assert!(sections(&[]).is_empty());
    }

    #[test]
    fn records_are_cut_into_rows_under_their_headings() {
        let record = Record {
            artist: None,
            albums: (0..5)
                .map(|i| {
                    album(
                        i,
                        if i < 4 {
                            ReleaseSection::Albums
                        } else {
                            ReleaseSection::Compilations
                        },
                    )
                })
                .collect(),
            features: vec![album(9, ReleaseSection::Albums)],
            appearances: Vec::new(),
        };
        let grid = Grid::for_width(Pixels::from(560.0), &Scale::of(100));
        assert_eq!(grid.columns, 3);
        let items = ArtistPage::cut(&record, grid.columns);
        let shape: Vec<String> = items
            .iter()
            .map(|i| match i {
                Item::Header => "header".into(),
                Item::Heading(t, _) => format!("[{t}]"),
                Item::FeaturesHeading => "[features]".into(),
                Item::Records { range, .. } => format!("{}..{}", range.start, range.end),
                Item::Track(i) => format!("track {i}"),
                Item::About => "about".into(),
            })
            .collect();
        assert_eq!(
            shape,
            [
                "header",
                "[Albums / Live Albums]",
                "0..3",
                "3..4",
                "[Compilations]",
                "4..5",
                "[features]",
                "0..1",
                "about"
            ]
        );
        // The list has a row a record, under the same headings.
        let listed = ArtistPage::cut(&record, 1);
        let headings = |items: &[Item]| {
            items
                .iter()
                .filter(|i| matches!(i, Item::Heading(..) | Item::FeaturesHeading))
                .count()
        };
        assert_eq!(headings(&listed), headings(&items));
        assert!(listed.iter().all(|i| match i {
            Item::Records { range, .. } => range.len() == 1,
            _ => true,
        }));
        // Albums alone are headed too.
        let alone = Record {
            artist: None,
            albums: (0..2).map(|i| album(i, ReleaseSection::Albums)).collect(),
            features: Vec::new(),
            appearances: Vec::new(),
        };
        let items = ArtistPage::cut(&alone, grid.columns);
        assert!(matches!(&items[1], Item::Heading(t, _) if t.as_ref() == "Albums / Live Albums"));
    }
}
