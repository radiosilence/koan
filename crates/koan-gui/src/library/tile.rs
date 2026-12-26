//! One record in a grid, shared by the album browser and an artist's page so
//! they behave alike: the sleeve plays the record, the title opens it, each
//! credited artist links to their page. While picking, the whole tile ticks.
//!
//! Each tile is a cached view of its own: the pointer moving over a grid
//! redraws the tile it enters and the one it leaves, and nothing else.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use koan_kit::app::*;
use koan_runtime::{Album, AlbumOnDevice};

use super::actions;
use super::covers::Sleeve;
use super::drag::{Playable, PlayableDrag};
use super::tokens::{Paint, Type};
use crate::components::{
    Arrival, TileArt, TileGrid, TileMark, TileSleeve, origin_probe, text_widths,
};
use crate::theme::KoanTheme;
use crate::theme::tokens::Motion;

use crate::components::{Stack, Text};
use crate::theme::Hsla;
use crate::theme::Tone;

/// The record grid, koan-kit's: every tile the same size, nothing measured.
pub type Grid = TileGrid;

/// Which part of a tile was clicked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Sleeve,
    Title,
    Artist(i64),
    Heart,
}

/// What a page holding tiles does with them.
pub trait TileHost: actions::Menus {
    fn clicked(
        &mut self,
        album: i64,
        part: Part,
        modifiers: Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    );

    /// A screen reader moved to the record's tile: a page that draws only
    /// what is on screen scrolls it, and its neighbours, into view.
    fn revealed(&mut self, _album: i64, _cx: &mut Context<Self>) {}
}

/// A record as its tile draws it: the strings made once, when the listing
/// arrives, so a frame neither formats nor copies text, and the shaped lines
/// GPUI caches by their text are found again.
pub struct Record {
    pub id: i64,
    pub title: SharedString,
    pub credit: Vec<(SharedString, Option<i64>)>,
    /// " · 1999" after a credit, "1999" alone.
    pub year_after: Option<SharedString>,
    pub year: Option<SharedString>,
    pub codec: Option<SharedString>,
    pub badge: Option<SharedString>,
    pub on_device: Option<AlbumOnDevice>,
}

impl Record {
    pub fn of(album: &Album) -> Self {
        Self {
            id: album.id,
            title: album.title.clone().into(),
            credit: album
                .artist_credit
                .iter()
                .map(|part| (part.text.clone().into(), part.artist_id))
                .collect(),
            year_after: album.year.map(|y| format!(" · {y}").into()),
            year: album.year.map(|y| y.to_string().into()),
            codec: album.codec.as_ref().map(|c| c.to_uppercase().into()),
            badge: album.release_badge.clone().map(Into::into),
            on_device: album.on_device,
        }
    }

    /// A record on the page of an artist it is by: its caption names who else
    /// it is by, which is what tells one recording of a work from another.
    pub fn beside(album: &Album, artist: i64) -> Self {
        let mut record = Self::of(album);
        record.credit = beside(record.credit, artist);
        record
    }

    /// The same as its tile there says it: the year leads, since a long
    /// credit is cut short at its end.
    pub fn on_page_of(album: &Album, artist: i64) -> Self {
        let mut record = Self::beside(album, artist);
        if !record.credit.is_empty()
            && let Some(year) = record.year.take()
        {
            record.credit.insert(0, (format!("{year} · ").into(), None));
            record.year_after = None;
        }
        record
    }
}

/// `credit` without `artist` and the text joining them to the rest: empty
/// where it names nobody else.
fn beside(
    mut credit: Vec<(SharedString, Option<i64>)>,
    artist: i64,
) -> Vec<(SharedString, Option<i64>)> {
    if let Some(at) = credit.iter().position(|(_, id)| *id == Some(artist)) {
        credit.drain(at.saturating_sub(1)..(at + 1).max(2).min(credit.len()));
    }
    if credit.iter().any(|(_, id)| id.is_some()) {
        credit
    } else {
        Vec::new()
    }
}

/// What a tile shows beyond its record. Compared on each frame, so a tile
/// whose state did not move replays its last frame.
#[derive(Clone)]
pub struct TileState {
    pub favourite: bool,
    pub playing: bool,
    pub arriving: bool,
    pub selecting: bool,
    pub selected: bool,
    pub starting: bool,
    /// Under the grid's keyboard cursor while the grid holds the keyboard:
    /// where its ring tells the grid it was laid out.
    pub cursor: Option<crate::components::CursorSpot>,
    pub show_artist: bool,
    pub side: Pixels,
    pub sleeve: Sleeve,
    /// What dragging the tile carries, and what its menu acts on: the page's
    /// pick when the tile is in it, built once for the pick; itself
    /// otherwise.
    pub drag: PlayableDrag,
    /// Which pick `drag` was built for; `None` for the tile alone.
    pub pick: Option<u64>,
    /// Run after a menu verb: ends the pick when the menu acted on one.
    pub after: actions::After,
    /// Its place among the page's records, of how many, for a screen reader.
    pub place: (usize, usize),
}

impl TileState {
    fn same(&self, other: &TileState) -> bool {
        self.favourite == other.favourite
            && self.playing == other.playing
            && self.arriving == other.arriving
            && self.selecting == other.selecting
            && self.selected == other.selected
            && self.starting == other.starting
            && self.cursor.is_some() == other.cursor.is_some()
            && self.show_artist == other.show_artist
            && self.side == other.side
            && self.pick == other.pick
            && self.place == other.place
            && self.sleeve.same(&other.sleeve)
    }
}

/// One tile as a view of its own, rendered cached by the page: a hover, a
/// heart or a sleeve arriving redraws this tile, and every other tile on
/// screen replays its last frame.
pub struct TileView<V: TileHost> {
    host: WeakEntity<V>,
    record: Rc<Record>,
    state: TileState,
    /// The part under the pointer: the play mark and dim (over the sleeve),
    /// the heart (anywhere on the tile) and the underlines are made only
    /// then, so the tiles on screen carry no hidden overlays.
    hovered: Option<Part>,
    /// Where the tile was laid out, for telling the parts apart by position:
    /// the tile has one interactive element, not one per part, since a
    /// scrolling grid lays out and hit-tests every tile every frame.
    origin: Rc<Cell<Point<Pixels>>>,
    /// The credit's names' widths, shaped at the size they were drawn at
    /// when the pointer first needed them.
    credit_widths: Option<(Pixels, Vec<Pixels>)>,
    /// The title's width, found as the credit's are, to tell whether the
    /// tile cuts it short.
    title_width: Option<(Pixels, Pixels)>,
    /// The sleeve fading in, while it does.
    fade: Option<Arrival>,
    /// The record's colour, last shown before its sleeve: what the sleeve
    /// fades in over.
    ground: Option<Hsla>,
    _accent: Subscription,
}

impl<V: TileHost> TileView<V> {
    pub fn new(
        host: WeakEntity<V>,
        record: Rc<Record>,
        state: TileState,
        cx: &mut Context<Self>,
    ) -> Self {
        // Made on its colour, the sleeve then fades in over that.
        let ground = match &state.sleeve {
            Sleeve::Colour(colour) => Some(*colour),
            _ => None,
        };
        Self {
            host,
            record,
            state,
            hovered: None,
            origin: Rc::new(Cell::new(Point::default())),
            credit_widths: None,
            title_width: None,
            fade: None,
            ground,
            // The accent is drawn only in the playing bars: a step of the
            // rainbow's draws the playing tile again, not every tile.
            _accent: crate::theme::observe_accent_when(cx, |tile: &Self| tile.state.playing),
        }
    }

    /// The part of the tile at `position`, in window coordinates.
    fn part_at(&mut self, position: Point<Pixels>, window: &Window, cx: &App) -> Option<Part> {
        let local = position - self.origin.get();
        let (x, y) = (f32::from(local.x), f32::from(local.y));
        let side = f32::from(self.state.side);
        if x < 0.0 || y < 0.0 || x > side {
            return None;
        }
        let look = crate::theme::Look::of(window, cx);
        if y < side {
            let shown = !self.state.selecting;
            return Some(if shown && TileArt::on_heart(self.state.side, x, y) {
                Part::Heart
            } else if look.touch && shown {
                // A finger opens the record wherever it taps, as on iOS:
                // playing it replaces the queue, which no stray tap should
                // do. The record's page and the tile's menu play it.
                Part::Title
            } else {
                Part::Sleeve
            });
        }
        let (title, credit) = TileGrid::caption_lines(&look, self.state.side);
        if title.contains(&y) {
            return Some(Part::Title);
        }
        if !self.state.show_artist || !credit.contains(&y) {
            return None;
        }
        let size = look.font_size(Type::Fine);
        if self
            .credit_widths
            .as_ref()
            .is_none_or(|(at, _)| *at != size)
        {
            let texts: Vec<SharedString> =
                self.record.credit.iter().map(|(t, _)| t.clone()).collect();
            self.credit_widths = Some((size, text_widths(&texts, Type::Fine, window, cx)));
        }
        let widths = &self.credit_widths.as_ref()?.1;
        let mut left = 0.0;
        for ((_, artist), width) in self.record.credit.iter().zip(widths) {
            let right = left + f32::from(*width);
            if (left..right).contains(&x) {
                return artist.map(Part::Artist);
            }
            left = right;
        }
        None
    }

    /// Whether the title is too long for the tile, and so drawn cut short.
    fn title_cut(&mut self, window: &Window, cx: &App) -> bool {
        let size = crate::theme::Look::of(window, cx).font_size(Type::Meta);
        let width = match self.title_width {
            Some((at, width)) if at == size => width,
            _ => {
                let title = std::slice::from_ref(&self.record.title);
                let width = text_widths(title, Type::Meta, window, cx).into_iter().sum();
                self.title_width = Some((size, width));
                width
            }
        };
        width > self.state.side
    }

    /// Shows `record` in `state`, redrawing only if either moved.
    pub fn show(&mut self, record: &Rc<Record>, state: TileState, cx: &mut Context<Self>) {
        if !Rc::ptr_eq(&self.record, record) {
            self.credit_widths = None;
            self.title_width = None;
        }
        let moved = !Rc::ptr_eq(&self.record, record) || !self.state.same(&state);
        // A sleeve arriving where there was none fades in; one replacing a
        // stand-in of another size, or already in memory, is just shown.
        if let Sleeve::Colour(colour) = &state.sleeve {
            self.ground = Some(*colour);
        }
        self.fade = match (&self.state.sleeve, &state.sleeve) {
            (Sleeve::Ready(..), Sleeve::Ready(..)) => self.fade.take(),
            (_, Sleeve::Ready(_, arrived))
                if arrived.elapsed() < Motion::ARRIVE && KoanTheme::motion_allowed(cx) =>
            {
                let arrival = Arrival::since(*arrived, Motion::ARRIVE);
                // Once more as it lands, without what stood beneath.
                let wait = arrival.lands().saturating_duration_since(Instant::now());
                cx.spawn(async move |tile, cx| {
                    cx.background_executor().timer(wait).await;
                    tile.update(cx, |_, cx| cx.notify()).ok();
                })
                .detach();
                Some(arrival)
            }
            _ => None,
        };
        self.record = record.clone();
        self.state = state;
        if moved {
            cx.notify();
        }
    }
}

impl<V: TileHost> Render for TileView<V> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = &Paint::of(window, cx);
        // A tile scrolled under a still pointer: the part under it is found
        // again here, since no move tells the tile so.
        if self.hovered.is_some() {
            self.hovered = self.part_at(window.mouse_position(), window, cx);
        }
        // The whole title, where the tile cuts it. Made while the pointer is
        // anywhere on the tile, so it is there before the pointer rests on
        // the title.
        let whole_title = (self.hovered.is_some() && !p.look.touch && self.title_cut(window, cx))
            .then(|| self.record.title.clone());
        let (record, state) = (&self.record, &self.state);
        let id = record.id;
        let side = state.side;
        let hovered = self.hovered;

        // Nothing below takes the pointer; the tile's root does, for all of
        // it (see `origin`).
        let sleeve = match &state.sleeve {
            Sleeve::Ready(image, _) => {
                if self.fade.as_ref().is_some_and(Arrival::landed) {
                    self.fade = None;
                }
                TileSleeve::Image {
                    image: image.clone(),
                    arrival: self.fade.clone(),
                    ground: self.ground,
                }
            }
            Sleeve::Colour(colour) => TileSleeve::Colour(*colour),
            Sleeve::Waiting => TileSleeve::Loading,
            Sleeve::None => TileSleeve::Missing,
        };
        let over_sleeve = matches!(hovered, Some(Part::Sleeve | Part::Heart));
        let mark = if state.starting {
            Some(TileMark::Starting)
        } else if over_sleeve && !state.selecting {
            Some(TileMark::Play)
        } else {
            None
        };
        let art = TileArt::new(("tile-art", id as u64), side, sleeve)
            .codec(record.codec.clone())
            .badge(record.badge.clone())
            .mark(mark)
            .playing(
                state
                    .playing
                    .then(|| crate::levels::bars(p.accent).into_any_element()),
            )
            .on_device(on_device(record.on_device, state.arriving))
            .on_device_glide(
                record
                    .on_device
                    .filter(|d| state.arriving && d.total > 0)
                    .and_then(|d| crate::transfers::album_bar(record.id, d.have, d.total, cx)),
            )
            .heart(
                state.favourite,
                hovered == Some(Part::Heart),
                hovered.is_some() || state.favourite,
            )
            .pick(state.selecting.then_some(state.selected))
            .cursor(state.cursor.is_some())
            .when_some(state.cursor.as_ref(), |art, spot| art.spot(spot))
            // The rainbow refracts through the sleeve the pointer is on.
            .sheen(
                crate::theme::KoanTheme::prism_now()
                    .filter(|_| over_sleeve)
                    .map(|brat| (ElementId::from("tile-sheen"), brat)),
            );

        let title = Text::new(Type::Meta)
            .tone(Tone::Ink)
            .w_full()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .when(hovered == Some(Part::Title) && !state.selecting, |d| {
                d.underline()
            })
            .child(record.title.clone());
        let title = div()
            .id("tile-title")
            .w_full()
            .when_some(whole_title, |d, whole| {
                d.tooltip(move |window, cx| {
                    crate::components::Tooltip::view(whole.clone(), window, cx)
                })
            })
            .child(title);

        let mut credit = Stack::row()
            .type_role(Type::Fine)
            .tone(Tone::Muted)
            .w_full()
            .overflow_hidden()
            .whitespace_nowrap();
        if state.show_artist {
            for (text, artist) in &record.credit {
                let lit =
                    !state.selecting && artist.is_some() && hovered == artist.map(Part::Artist);
                credit = credit.child(
                    div()
                        .when(lit, |d| d.underline().text_color(p.ink))
                        .child(text.clone()),
                );
            }
            credit = credit.children(record.year_after.clone());
        } else {
            credit = credit.children(record.year.clone());
        }

        let origin = self.origin.clone();
        let host = self.host.clone();
        let drag = state.drag.clone();
        let target = actions::MenuTarget {
            items: drag.items.clone(),
            album: None,
            after: state.after.clone(),
        };
        // To a screen reader the tile is one link to its record, read as
        // what its caption says, with its place among the page's records;
        // its click opens the record as the title's does.
        let spoken = p.a11y.then(|| {
            crate::components::spoken(
                [record.title.to_string()]
                    .into_iter()
                    .chain(state.show_artist.then(|| {
                        record
                            .credit
                            .iter()
                            .map(|(text, _)| text.as_ref())
                            .collect()
                    }))
                    .chain(record.year.as_ref().map(|y| y.to_string()))
                    .chain(state.favourite.then(|| "favourite".to_owned()))
                    .chain(state.playing.then(|| "playing".to_owned())),
            )
        });
        let (place, count) = state.place;
        let opens = self.host.clone();
        let reveals = self.host.clone();
        div()
            .id(("tile", id as u64))
            .when_some(spoken, |tile, spoken| {
                tile.role(a11y::Role::Link)
                    .aria_label(spoken)
                    .aria_position_in_set(place + 1)
                    .aria_size_of_set(count)
                    .aria_selected(state.selecting && state.selected)
                    .on_a11y_action(a11y::AccessibleAction::Click, move |_, window, cx| {
                        opens
                            .update(cx, |host, cx| {
                                host.clicked(id, Part::Title, Modifiers::default(), window, cx)
                            })
                            .ok();
                    })
                    .on_a11y_action(a11y::AccessibleAction::ScrollIntoView, move |_, _, cx| {
                        reveals.update(cx, |host, cx| host.revealed(id, cx)).ok();
                    })
            })
            .relative()
            .flex()
            .flex_col()
            .w(side)
            .gap(TileGrid::caption_gap())
            .cursor_pointer()
            .child(origin_probe(origin))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, window, cx| {
                let part = this.part_at(e.position, window, cx);
                if part != this.hovered {
                    this.hovered = part;
                    cx.notify();
                }
            }))
            // Entering or leaving, by the pointer or by a scroll under a still
            // one: GPUI checks hover again as it paints.
            .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                let part = if *hovered {
                    this.part_at(window.mouse_position(), window, cx)
                } else {
                    None
                };
                if part != this.hovered {
                    this.hovered = part;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                // While picking, or starting a pick with ⌘, any part ticks the
                // tile, the gaps between its lines included: the host takes it.
                let picks = this.state.selecting || e.modifiers().secondary(cx);
                let part = this
                    .part_at(e.position(), window, cx)
                    .or(picks.then_some(Part::Sleeve));
                let Some(part) = part else { return };
                cx.stop_propagation();
                let modifiers = e.modifiers();
                host.update(cx, |host, cx| host.clicked(id, part, modifiers, window, cx))
                    .ok();
            }))
            .child(art)
            .child(title)
            .child(credit)
            .on_drag(drag, |drag: &PlayableDrag, at, _, cx| drag.preview(at, cx))
            .on_mouse_down(MouseButton::Right, actions::mark(self.host.clone(), target))
            // An artist's name gives the artist's menu, as a link does.
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, e: &MouseDownEvent, window, cx| {
                    if this.state.selecting {
                        return;
                    }
                    if let Some(Part::Artist(artist)) = this.part_at(e.position, window, cx) {
                        crate::links::press(crate::links::target(Playable::Artist(artist), None))(
                            e, window, cx,
                        );
                    }
                }),
            )
    }
}

/// The tile views a page keeps for the records on screen: made when a
/// record scrolls in, kept while it stays, and let go once it has been off
/// screen for a frame.
pub struct Tiles<V: TileHost> {
    views: HashMap<i64, (Entity<TileView<V>>, u64)>,
    frame: u64,
}

impl<V: TileHost> Default for Tiles<V> {
    fn default() -> Self {
        Self {
            views: HashMap::new(),
            frame: 0,
        }
    }
}

impl<V: TileHost> Tiles<V> {
    /// Starts a frame's tiles; the last frame's that were not shown again go.
    pub fn begin(&mut self) {
        let frame = self.frame;
        self.views.retain(|_, (_, used)| *used + 1 >= frame);
        self.frame += 1;
    }

    /// The tile for `record` in `state`, `height` tall with its caption, as
    /// an element the page lays out.
    pub fn tile(
        &mut self,
        record: &Rc<Record>,
        state: TileState,
        height: Pixels,
        cx: &mut Context<V>,
    ) -> AnyElement {
        let frame = self.frame;
        let side = state.side;
        let view = match self.views.get_mut(&record.id) {
            Some((view, used)) => {
                *used = frame;
                view.update(cx, |tile, cx| tile.show(record, state, cx));
                view.clone()
            }
            None => {
                let host = cx.weak_entity();
                let record = record.clone();
                let view = cx.new(|cx| TileView::new(host, record, state, cx));
                self.views
                    .insert(view.read(cx).record.id, (view.clone(), frame));
                view
            }
        };
        AnyView::from(view)
            .cached(StyleRefinement::default().w(side).h(height))
            .into_any_element()
    }
}

/// How much of the record is on this device, where the listing says: any of
/// it, so one track here and the whole record read apart at a glance, or
/// none while some arrives. A record only in the library has no count, and a
/// server's record with nothing here shows nothing.
fn on_device(on_device: Option<AlbumOnDevice>, arriving: bool) -> Option<f32> {
    match on_device {
        Some(d) if d.total > 0 && (d.have > 0 || arriving) => {
            Some(d.have.min(d.total) as f32 / d.total as f32)
        }
        None if arriving => Some(0.0),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    /// `text` without the artist `id`, who is one of its linked names.
    fn without(parts: &[(&str, Option<i64>)], id: i64) -> String {
        let parts = parts.iter().map(|(t, id)| (t.to_string().into(), *id));
        beside(parts.collect(), id)
            .iter()
            .map(|(t, _)| t.as_ref())
            .collect()
    }

    /// Holds tiles and does nothing with them.
    struct Host;

    impl actions::Menus for Host {
        fn lib(&self) -> &crate::library::Lib {
            unreachable!("a hover reads no library")
        }

        fn menu_target(&mut self) -> &mut Option<actions::MenuTarget> {
            unreachable!("a hover opens no menu")
        }

        fn menu_target_ref(&self) -> &Option<actions::MenuTarget> {
            &None
        }
    }

    impl TileHost for Host {
        fn clicked(
            &mut self,
            _: i64,
            _: Part,
            _: Modifiers,
            _: &mut Window,
            _: &mut Context<Self>,
        ) {
        }
    }

    /// Whether resting the pointer on the title of a tile named `title`
    /// shows a tooltip.
    fn title_tells(title: &'static str, cx: &mut koan_kit::app::test::TestAppContext) -> bool {
        use crate::components::TOOLTIPS_DRAWN;
        use std::sync::atomic::Ordering;

        cx.update(|cx| {
            crate::theme::init(cx);
        });
        let side = Pixels::from(160.0);
        let record = Rc::new(Record {
            id: 1,
            title: title.into(),
            credit: Vec::new(),
            year_after: None,
            year: Some("2002".into()),
            codec: None,
            badge: None,
            on_device: None,
        });
        let state = TileState {
            favourite: false,
            playing: false,
            arriving: false,
            selecting: false,
            selected: false,
            starting: false,
            cursor: None,
            show_artist: false,
            side,
            sleeve: Sleeve::None,
            drag: PlayableDrag::new(&[Playable::Album(1)], title),
            pick: None,
            after: None,
            place: (0, 1),
        };
        let host = cx.new(|_| Host).downgrade();
        let (_, ref mut cx) = cx.add_window_view(|_, cx| TileView::new(host, record, state, cx));
        cx.run_until_parked_with_frame();
        let line = cx.update(|window, cx| {
            let (title, _) = TileGrid::caption_lines(&crate::theme::Look::of(window, cx), side);
            (title.start + title.end) / 2.0
        });
        let before = TOOLTIPS_DRAWN.load(Ordering::Relaxed);
        // Down the tile onto its title, and still.
        for y in [f32::from(side) / 2.0, line] {
            let at = Point {
                x: Pixels::from(40.0),
                y: Pixels::from(y),
            };
            cx.simulate_mouse_move(at, None, Modifiers::default());
            cx.run_until_parked_with_frame();
        }
        cx.advance_clock(std::time::Duration::from_millis(700));
        cx.run_until_parked_with_frame();
        TOOLTIPS_DRAWN.load(Ordering::Relaxed) > before
    }

    /// Both in one test, since the count of tooltips drawn is the process's.
    #[koan_kit::app::test::test]
    fn a_title_cut_short_is_told_whole_in_a_tooltip(cx: &mut koan_kit::app::test::TestAppContext) {
        assert!(!title_tells("Mix Sessions 2", cx));
        assert!(title_tells("As Heard on Radio Soulwax Pt. 3", cx));
    }

    #[test]
    fn a_page_names_who_else_a_record_is_by() {
        let elgar = [
            ("Elgar", Some(1)),
            (", ", None),
            ("Vaughan Williams", Some(2)),
            ("; ", None),
            ("Kennedy", Some(3)),
        ];
        assert_eq!(without(&elgar, 1), "Vaughan Williams; Kennedy");
        assert_eq!(without(&elgar, 2), "Elgar; Kennedy");
        assert_eq!(without(&elgar, 3), "Elgar, Vaughan Williams");
        assert_eq!(without(&[("Elgar", Some(1))], 1), "");
    }
}
