//! A record's page: the header with its cover, title, credits as links and
//! play, the one prominent action; then its tracks, under a heading per disc
//! where the record numbers by disc; then what has been written about it,
//! under "about". Most records have nothing written about them, so the page
//! says nothing of looking: the text fades in below the tracks if it comes, and
//! otherwise a line there has it looked up again.

use std::cell::Cell;
use std::rc::Rc;

use koan_kit::app::*;
use koan_runtime::{Album, AlbumInfo, Track};

use super::covers::{Art, Covers, Key, Priority};
use super::drag::{Playable, PlayableDrag};
use super::gathered::{self, Extras};
use super::nav::Page;
use super::rows::{self, RowPart, RowState, TrackList};
use super::selection::Selection;
use super::tile::Grid;
use super::tokens::{Paint, Type, Typeset};
use super::{Dismiss, Lib, SelectAll, actions, chrome};
use crate::components::{Cover, CoverArt, FadeIn, RowKind, RowMetrics, SectionHeading};
use crate::components::{Inset, Stack, Text};
use crate::theme::Space;
use crate::theme::Tone;

/// A line of the list: a disc's heading, or a track and the number it shows.
enum Line {
    Disc(SharedString),
    Track { index: usize, number: SharedString },
}

/// Whether a record numbers by disc: any track on a disc past the first.
fn numbers_by_disc(tracks: &[Track]) -> bool {
    tracks.iter().any(|t| t.disc.unwrap_or(0) > 1)
}

/// The record's tracks as lines, under a heading per disc where it numbers by
/// disc, each row showing its own number, or its place in its disc where the
/// file has none.
fn lines(tracks: &[Track]) -> Vec<Line> {
    let by_disc = numbers_by_disc(tracks);
    let mut out = Vec::new();
    let mut disc: Option<Option<i32>> = None;
    let mut place = 0;
    for (index, track) in tracks.iter().enumerate() {
        let this = track.disc.filter(|d| *d > 0);
        if by_disc && disc != Some(this) {
            disc = Some(this);
            place = 0;
            out.push(Line::Disc(match this {
                Some(d) => format!("disc {d}").into(),
                None => "other tracks".into(),
            }));
        }
        let number = track
            .track_number
            .filter(|n| *n > 0)
            .map_or(place + 1, |n| n as usize);
        out.push(Line::Track {
            index,
            number: number.to_string().into(),
        });
        place += 1;
    }
    out
}

/// How long a record's first read may take before the page says it is
/// still reading.
const SLOW_READ: std::time::Duration = std::time::Duration::from_millis(300);

/// Text longer than this opens clamped, with "more" under it.
const ABOUT_CLAMP: usize = 300;

pub struct AlbumPage {
    lib: Lib,
    album_id: i64,
    info: Option<AlbumInfo>,
    /// The text shown whole rather than its opening.
    expanded: bool,
    look_again: chrome::LookAgain,
    _enrich: Option<Task<()>>,
    extras: Extras,
    _gather: Option<Task<()>>,
    album: Option<Album>,
    tracks: Vec<Track>,
    lines: Vec<Line>,
    /// Read and found nothing: gone from the library, or the read failed.
    gone: Option<bool>,
    request: u64,
    loaded_version: Option<u64>,
    _load: Option<Task<()>>,
    /// The first read has taken long enough to say so: a record from a
    /// server can, where a local one lands within a frame or two.
    slow: bool,
    _slow: Option<Task<()>>,
    /// The keyboard's place among the tracks.
    cursor: crate::components::ListCursor,
    /// Where the cursor was laid out, for the menu key and the scroll.
    spot: crate::components::CursorSpot,
    /// The list holds the keyboard, as of the last frame.
    keyed: bool,
    width: Rc<Cell<Option<Pixels>>>,
    selection: Selection,
    pick: Option<(u64, PlayableDrag)>,
    /// What the list's context menu acts on: the row last right-clicked.
    menu: Option<actions::MenuTarget>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl AlbumPage {
    pub fn new(lib: Lib, album_id: i64, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let id = cx.entity_id();
        let subscriptions = vec![
            // Cached under the window, and draws the accent.
            crate::theme::observe_accent(cx),
            cx.observe(&lib.feed, |this, _, cx| {
                this.load(cx);
                cx.notify();
            }),
            cx.observe(&lib.covers, |_, _, cx| cx.notify()),
            cx.subscribe(&lib.covers, |this, _, gone: &super::covers::Evicted, cx| {
                let tracks: std::collections::HashSet<i64> = gone.tracks.iter().copied().collect();
                this.selection
                    .retain(|p| !matches!(p, Playable::Track(id) if tracks.contains(&id)));
                cx.notify();
            }),
            cx.on_release(move |this, cx| {
                this.lib.covers.update(cx, |c, cx| c.release(id, cx));
            }),
        ];
        let mut this = Self {
            lib,
            album_id,
            info: None,
            expanded: false,
            look_again: chrome::LookAgain::Idle,
            _enrich: None,
            extras: Extras::default(),
            _gather: None,
            album: None,
            tracks: Vec::new(),
            lines: Vec::new(),
            gone: None,
            request: 0,
            loaded_version: None,
            _load: None,
            slow: false,
            _slow: None,
            cursor: Default::default(),
            spot: Default::default(),
            keyed: false,
            width: Rc::new(Cell::new(None)),
            selection: Selection::default(),
            pick: None,
            menu: None,
            focus: cx.focus_handle().tab_stop(true),
            _subscriptions: subscriptions,
        };
        this.load(cx);
        this.enrich(cx);
        this.gather(cx);
        // One timer for the first read alone, so a spinner shows only for a
        // read there was something to wait for.
        this._slow = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SLOW_READ).await;
            this.update(cx, |this, cx| {
                if this.album.is_none() && this.gone.is_none() {
                    this.slow = true;
                    cx.notify();
                }
            })
            .ok();
        }));
        this
    }

    /// The record and its tracks, read again when the library moves: a
    /// download landing writes a path onto one of these rows.
    fn load(&mut self, cx: &mut Context<Self>) {
        let version = self.lib.feed.read(cx).library_version;
        if version.is_none() || version == self.loaded_version {
            return;
        }
        self.loaded_version = version;
        self.request += 1;
        let request = self.request;
        let (engine, id) = (self.lib.engine.clone(), self.album_id);
        let uid = self.album.as_ref().and_then(|a| a.uid.clone());
        self._load = Some(cx.spawn(async move |this, cx| {
            // Once shown, the record is followed by its uid: a sync can
            // delete its row and add it back as another, and its old id can
            // come back as some other record.
            let mut id = id;
            if let Some(uid) = uid {
                let now = engine.clone().album_for_uid(uid).await;
                let found = this.update(cx, |this, cx| {
                    if this.request != request {
                        return None;
                    }
                    match now {
                        Ok(Some(now)) => {
                            if now != id {
                                this.album_id = now;
                                this.gather(cx);
                                this.lib.nav.update(cx, |nav, cx| {
                                    nav.relink(Page::Album(id), Page::Album(now), cx)
                                });
                            }
                            Some(now)
                        }
                        Ok(None) => {
                            this.tracks.clear();
                            this.lines.clear();
                            this.selection.retain(|_| false);
                            this.gone = Some(false);
                            cx.notify();
                            None
                        }
                        Err(_) => Some(id),
                    }
                });
                match found {
                    Ok(Some(now)) => id = now,
                    _ => return,
                }
            }
            let page = engine.album_page(id).await;
            this.update(cx, |this, cx| {
                if this.request != request {
                    return;
                }
                match page {
                    Ok(page) if page.album.is_some() => {
                        this.lines = lines(&page.tracks);
                        this.album = page.album;
                        let ids = |t: &[Track]| -> Vec<i64> { t.iter().map(|t| t.id).collect() };
                        this.cursor.relocate(&ids(&this.tracks), &ids(&page.tracks));
                        this.tracks = page.tracks;
                        this.gone = None;
                    }
                    Ok(_) => {
                        this.tracks.clear();
                        this.lines.clear();
                        this.selection.retain(|_| false);
                        this.gone = Some(false);
                    }
                    Err(e) => {
                        log::warn!("album {id}: {e}");
                        this.gone = Some(true);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// What has been written about the record, from the cache while it is
    /// fresh and otherwise looked up: seconds on a miss, never waited on.
    fn enrich(&mut self, cx: &mut Context<Self>) {
        let (engine, id) = (self.lib.engine.clone(), self.album_id);
        self._enrich = Some(cx.spawn(async move |this, cx| {
            let Some(info) = engine.fetch_album_info(id).await.ok().flatten() else {
                return;
            };
            this.update(cx, |this, cx| {
                this.info = Some(info);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Reviews and controversies, as they come: never waited on.
    fn gather(&mut self, cx: &mut Context<Self>) {
        let engine = self.lib.engine.clone();
        self._gather = Some(cx.spawn(async move |this, cx| {
            let until = std::time::Instant::now() + gathered::PATIENCE;
            loop {
                // Read each time: a sync can move the record to another id.
                let Ok(id) = this.read_with(cx, |this, _| this.album_id) else {
                    return;
                };
                let seen = engine.clone().album_gathered_mark(id).await;
                let found = match engine.clone().album_gathered(id).await {
                    Ok(found) => found,
                    Err(e) => {
                        log::info!("what is written of album {id}: {e}");
                        return;
                    }
                };
                let complete = found.complete;
                // The text comes with the rest.
                let info = engine.clone().album_info(id).await.ok().flatten();
                let shown = this.update(cx, |this, cx| {
                    if this.album_id == id {
                        this.extras.found = found;
                        if info.as_ref().is_some_and(|i| i.about.is_some()) {
                            this.info = info;
                        }
                        cx.notify();
                    }
                });
                if complete || shown.is_err() || std::time::Instant::now() >= until {
                    return;
                }
                engine
                    .clone()
                    .album_gathered_moved(id, seen, gathered::PAUSE)
                    .await;
            }
        }));
    }

    fn look_again(&mut self, cx: &mut Context<Self>) {
        self.look_again = chrome::LookAgain::Looking;
        cx.notify();
        let (engine, id) = (self.lib.engine.clone(), self.album_id);
        self._enrich = Some(cx.spawn(async move |this, cx| {
            let found = engine.refresh_album_info(id).await;
            this.update(cx, |this, cx| {
                this.look_again = match found {
                    Ok(found) => {
                        this.info = found.or(this.info.take());
                        this.gather(cx);
                        chrome::LookAgain::Idle
                    }
                    Err(e) => {
                        log::info!("looking album {id} up again: {e}");
                        chrome::LookAgain::Failed
                    }
                };
                cx.notify();
            })
            .ok();
        }));
    }

    /// Nothing where nobody could be asked.
    fn about(&self, p: &Paint, cx: &mut Context<Self>) -> Option<AnyElement> {
        let info = self.info.as_ref()?;
        let again = chrome::look_again(
            self.look_again,
            p,
            cx.listener(|this, _, _, cx| this.look_again(cx)),
        );
        let Some(about) = info.about.as_ref() else {
            return Some(
                Stack::row()
                    .page_margins()
                    .inset_top(Space::L)
                    .space(Space::M)
                    .type_role(Type::Fine)
                    .tone(Tone::Muted)
                    .child("nothing found about this record")
                    .child(again)
                    .into_any_element(),
            );
        };
        let clamped = about.len() > ABOUT_CLAMP && !self.expanded;
        let mut text = Text::new(Type::Control)
            .tone(Tone::Muted)
            .w_full()
            .min_w_0()
            .max_w(p.look.spaced(680.0))
            .child(about.replace('\n', "\n\n"));
        if clamped {
            text = text.line_clamp(4).text_ellipsis();
        }
        let links = Stack::row()
            .space(Space::M)
            .type_role(Type::Fine)
            .tone(Tone::Muted)
            .when(clamped, |d| {
                d.child(
                    div()
                        .id("about-more")
                        .cursor_pointer()
                        .underline()
                        .child("more")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.expanded = true;
                            cx.notify();
                        })),
                )
            })
            .when_some(
                info.url.clone().zip(info.source.clone()),
                |d, (url, source)| {
                    d.child(
                        div()
                            .id("about-source")
                            .cursor_pointer()
                            .underline()
                            .child(format!("from {}", source.to_lowercase()))
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                    )
                },
            )
            .child(again);
        Some(
            Stack::block()
                .page_margins()
                .w_full()
                .child(SectionHeading::new("about"))
                .child(FadeIn::new(
                    ("album-about", self.album_id as u64),
                    Stack::column()
                        .space(Space::S)
                        .w_full()
                        .child(text)
                        .child(links),
                ))
                .into_any_element(),
        )
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        self.loaded_version = None;
        self.load(cx);
    }

    fn pick(&mut self) -> Option<PlayableDrag> {
        if self.selection.picked().is_empty() {
            return None;
        }
        let revision = self.selection.revision();
        if self.pick.as_ref().is_none_or(|(r, _)| *r != revision) {
            let picked = self.selection.picked();
            let label = chrome::count(picked.len() as u64, "track", "tracks");
            self.pick = Some((
                revision,
                PlayableDrag::new(picked, label).with_sleeve(Some(self.album_id)),
            ));
        }
        self.pick.as_ref().map(|(_, drag)| drag.clone())
    }

    /// One height for every line, the Mac's track row's: room for a credit
    /// under the title whether or not a row names one.
    fn row_kind(&self) -> RowKind {
        RowKind::Text
    }

    fn line(
        &mut self,
        p: &Paint,
        i: usize,
        lead_width: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let kind = self.row_kind();
        let height = crate::components::RowMetrics::height(kind, &p.look);
        let (index, number) = match &self.lines[i] {
            Line::Disc(title) => {
                // A heading to a screen reader.
                return Stack::row()
                    .inset_bottom(Space::Xs)
                    .type_role(Type::Fine)
                    .tone(Tone::Ink)
                    .id(("disc", i))
                    .role(a11y::Role::Heading)
                    .aria_label(title.clone())
                    .aria_level(3)
                    .w_full()
                    .h(height)
                    .items_end()
                    .px(RowMetrics::page_margin(&p.look))
                    .child(title.clone())
                    .into_any_element();
            }
            Line::Track { index, number } => (*index, number.clone()),
        };
        let (id, title) = {
            let t = &self.tracks[index];
            (t.id, t.title.clone())
        };
        let item = Playable::Track(id);
        let selected = self.selection.contains(item);
        let drag = match (selected, self.pick()) {
            (true, Some(pick)) => pick,
            _ => PlayableDrag::new(&[item], title).with_sleeve(Some(self.album_id)),
        };
        let feed = self.lib.feed.read(cx);
        let state = RowState {
            lead: number,
            lead_width,
            current: feed.playing_track == Some(id),
            favourite: feed.is_favourite(item),
            selected,
            gathered: false,
            transfer: feed.transfers.get(&id).copied(),
            saved: feed.is_saved(id),
            out_of_reach: feed.out_of_reach,
            drag,
            kind,
            wraps: true,
            note: None,
            cursor: (self.keyed && self.cursor.at == Some(index)).then(|| self.spot.clone()),
            place: Some((index, self.tracks.len())),
            // Every line is laid out: a reader reaches each without a scroll.
            reveal: None,
        };
        rows::track_row(p, &self.tracks[index], index, state, None, None, cx)
    }

    fn header(
        &mut self,
        p: &Paint,
        _grid: Grid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let album = self.album.clone();
        let side = RowMetrics::header_art(&p.look);
        let key = Key::new(Art::Album(self.album_id), side, window.scale_factor());
        let owner = cx.entity_id();
        let sleeve = self.lib.covers.update(cx, |c: &mut Covers, cx| {
            c.request(owner, [(key, Priority::Visible)], cx);
            c.sleeve(key)
        });
        let total: i64 = self.tracks.iter().filter_map(|t| t.duration_ms).sum();
        let item = Playable::Album(self.album_id);
        let mut details = div().flex().flex_wrap();
        if let Some(album) = &album {
            for (i, part) in album.artist_credit.iter().enumerate() {
                let span = div().id(("page-credit", i)).child(part.text.clone());
                details = details.child(match part.artist_id {
                    Some(artist) => {
                        let nav = self.lib.nav.clone();
                        let ink = p.ink;
                        span.cursor_pointer()
                            .hover(move |s| s.underline().text_color(ink))
                            .on_click(move |_, _, cx| {
                                nav.update(cx, |n, cx| n.open(Page::Artist(artist), cx))
                            })
                            .on_mouse_down(
                                MouseButton::Right,
                                crate::links::press(crate::links::target(
                                    Playable::Artist(artist),
                                    None,
                                )),
                            )
                            .into_any_element()
                    }
                    None => span.into_any_element(),
                });
            }
            let mut rest = Vec::new();
            if let Some(year) = album.year {
                rest.push(year.to_string());
            }
            if let Some(codec) = &album.codec {
                rest.push(codec.to_uppercase());
            }
            if total > 0 {
                rest.push(super::format::duration(Some(total)));
            }
            if !rest.is_empty() {
                // A phone's narrow header gives the facts a line under the
                // credit, as the iOS app's does.
                details = if p.look.compact {
                    div()
                        .flex()
                        .flex_col()
                        .child(details)
                        .child(div().child(rest.join(" · ")))
                } else {
                    details.child(format!(" · {}", rest.join(" · ")))
                };
            }
        }
        let title = album.as_ref().map(|a| a.title.clone()).unwrap_or_default();
        Stack::block().page_margins().page_head().child(
            super::header::playable_header(&self.lib, item, title.clone(), window, cx)
                .art(
                    div()
                        .id("album-sleeve")
                        .cursor_pointer()
                        .tooltip(|window, cx| {
                            crate::components::Tooltip::view("show artwork".into(), window, cx)
                        })
                        .on_click({
                            let (album_id, credit) = (
                                self.album_id,
                                album.as_ref().map(|a| {
                                    SharedString::from(
                                        a.artist_credit
                                            .iter()
                                            .map(|c| c.text.as_str())
                                            .collect::<String>(),
                                    )
                                }),
                            );
                            move |_, window, cx| {
                                crate::artwork::show(
                                    album_id,
                                    title.clone(),
                                    credit.clone(),
                                    window,
                                    cx,
                                )
                            }
                        })
                        .child(Cover::new(CoverArt::from(sleeve), side)),
                )
                .detail(details),
        )
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        let order: Vec<Playable> = self.tracks.iter().map(|t| Playable::Track(t.id)).collect();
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

impl actions::Menus for AlbumPage {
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

impl TrackList for AlbumPage {
    fn row_tracks(&self) -> Vec<&Track> {
        self.tracks.iter().collect()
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
                // The keyboard carries on from the row clicked.
                self.cursor.click(index, event.modifiers().shift);
                let tracks = &self.tracks;
                let order = || tracks.iter().map(|t| Playable::Track(t.id)).collect();
                if rows::select(
                    &mut self.selection,
                    Playable::Track(track),
                    event,
                    order,
                    cx,
                ) {
                    actions::play_list(&self.lib, &self.tracks, index, cx);
                }
                cx.notify();
            }
            part => part.follow(track, &self.lib, cx),
        }
    }
}

impl Render for AlbumPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = &Paint::of(window, cx);
        if self.lib.covers.update(cx, |c, cx| {
            c.admit(super::covers::UPLOAD_BYTES_PER_FRAME, Some(window), cx)
        }) {
            window.request_animation_frame();
        }
        let width = self.width.clone();
        let entity = cx.entity_id();
        let measure = crate::components::width_probe(width, entity);
        let content = match (self.width.get(), self.gone) {
            (_, Some(failed)) => Stack::column()
                .space(Space::M)
                .size_full()
                .items_center()
                .justify_center()
                .child(
                    Text::new(Type::TitleSmall)
                        .tone(Tone::Muted)
                        .child(if failed {
                            "couldn't read this album"
                        } else {
                            "this album isn't in the library any more"
                        }),
                )
                .when(failed, |d| {
                    d.child(
                        chrome::text_button("page-retry", "try again")
                            .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
                    )
                })
                .into_any_element(),
            (Some(width), None) if self.album.is_some() => {
                let grid = Grid::for_look(width, &p.look);
                let lead_width = rows::lead_width(p, self.tracks.len(), window);
                // The page scrolls whole, the header with the tracks, as the
                // iOS app's does, and passes under the toolbar: a header held
                // above the list would cut the tracks off at its edge, and on
                // a phone leave them a sliver of the screen. A record's tracks
                // are few enough to lay out at once.
                let mut items = vec![self.header(p, grid, window, cx).into_any_element()];
                items.extend((0..self.lines.len()).map(|i| self.line(p, i, lead_width, cx)));
                items.extend(self.about(p, cx));
                let reviews = gathered::reviews(
                    &self.extras,
                    p,
                    grid,
                    cx.listener(|this, _, _, cx| {
                        this.extras.all_reviews = true;
                        cx.notify();
                    }),
                );
                let controversies = gathered::controversies(
                    &self.extras,
                    p,
                    cx.listener(|this, _, _, cx| {
                        this.extras.all_controversies = true;
                        cx.notify();
                    }),
                );
                items.extend(
                    [reviews, controversies]
                        .into_iter()
                        .flatten()
                        .map(|section| {
                            Stack::block()
                                .page_margins()
                                .w_full()
                                .child(section)
                                .into_any_element()
                        }),
                );
                items.push(div().h(grid.margin).into_any_element());
                crate::components::ScrollArea::items("album-page", items)
                    .under_bar()
                    .follow(&self.spot)
                    .into_any_element()
            }
            // Still reading: nothing at first, since a local record lands
            // within a frame or two; the spinner once it has not.
            _ if self.slow => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    crate::components::Spinner::new(p.look.font_size(crate::theme::TypeRole::Body))
                        .announced("record-loading", "loading the record"),
                )
                .into_any_element(),
            _ => div().into_any_element(),
        };
        self.keyed = self.focus.is_focused(window);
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
        .child(div().relative().flex_1().min_h_0().child(content))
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

impl AlbumPage {
    /// Whether tracks are being picked: what the toolbar's select shows.
    pub fn picking(&self) -> bool {
        self.selection.is_active()
    }

    /// The page's controls, in the window's toolbar: select.
    pub fn controls(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        crate::components::ToolbarGroup::new()
            .child(chrome::pick_toggle(self.selection.is_active(), cx))
            .into_any_element()
    }
}

impl chrome::Picking for AlbumPage {
    fn selection_mut(&mut self) -> &mut Selection {
        &mut self.selection
    }
}

impl Focusable for AlbumPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl super::keys::KeyedList for AlbumPage {
    fn cursor(&mut self) -> &mut crate::components::ListCursor {
        &mut self.cursor
    }

    fn spot(&self) -> Option<&crate::components::CursorSpot> {
        Some(&self.spot)
    }

    fn len(&self) -> usize {
        self.tracks.len()
    }

    fn pick(&mut self, from: usize, to: usize, _: &mut Context<Self>) {
        let order: Vec<Playable> = self.tracks.iter().map(|t| Playable::Track(t.id)).collect();
        super::keys::mark_range(&mut self.selection, &order, from, to);
    }

    fn toggle(&mut self, ix: usize, _: &mut Context<Self>) {
        let order: Vec<Playable> = self.tracks.iter().map(|t| Playable::Track(t.id)).collect();
        self.selection.click(order[ix], false, &order);
    }

    /// The page's scroll follows the cursor to its row once it is laid out
    /// (`ScrollArea::follow`), clear of the toolbar and the transport.
    fn reveal(&mut self, _: usize, _: &mut Context<Self>) {
        self.spot.moved();
    }

    fn activate(&mut self, ix: usize, _: &mut Window, cx: &mut Context<Self>) {
        actions::play_list(&self.lib, &self.tracks, ix, cx);
    }

    fn menu_at(&mut self, ix: Option<usize>, _: &mut Context<Self>) {
        self.menu = ix.map(|ix| {
            let track = &self.tracks[ix];
            actions::keyed_target(
                &self.selection,
                Playable::Track(track.id),
                track.album_id,
                None,
            )
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn track(disc: Option<i32>, number: Option<i32>) -> Track {
        Track {
            id: 0,
            uid: None,
            title: String::new(),
            artist_name: String::new(),
            artist_credit: Vec::new(),
            album_artist_name: String::new(),
            album_artist_id: None,
            album_artist_credit: Vec::new(),
            credit_differs: false,
            album_title: String::new(),
            album_id: None,
            artist_id: None,
            disc,
            track_number: number,
            duration_ms: None,
            codec: None,
            sample_rate: None,
            bit_depth: None,
            channels: None,
            bitrate: None,
            genre: None,
            source: "local".into(),
            on_server: false,
            on_disk: true,
            path: None,
            is_favourite: false,
        }
    }

    fn shown(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|l| match l {
                Line::Disc(t) => format!("[{t}]"),
                Line::Track { number, .. } => number.to_string(),
            })
            .collect()
    }

    #[test]
    fn a_single_disc_shows_its_own_numbers() {
        let tracks = [track(Some(1), Some(2)), track(Some(1), Some(3))];
        assert_eq!(shown(&lines(&tracks)), ["2", "3"]);
    }

    #[test]
    fn untagged_tracks_number_by_place() {
        let tracks = [track(None, None), track(None, None)];
        assert_eq!(shown(&lines(&tracks)), ["1", "2"]);
    }

    #[test]
    fn discs_get_headings_and_their_own_numbers() {
        let tracks = [
            track(Some(1), Some(1)),
            track(Some(1), None),
            track(Some(2), Some(1)),
            track(None, None),
        ];
        assert_eq!(
            shown(&lines(&tracks)),
            ["[disc 1]", "1", "2", "[disc 2]", "1", "[other tracks]", "1"]
        );
    }
}
