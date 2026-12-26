//! One record as a row of a list: its sleeve, which plays it, beside its
//! title, credit, and year · format, which wrap, so a long title is read
//! whole; then its heart. A click opens the record. Shared by the album
//! browser and an artist's page.

use koan_kit::app::*;

use super::actions;
use super::covers::Sleeve;
use super::drag::PlayableDrag;
use super::rows::Reveal;
use super::tile::{Part, Record, TileHost};
use super::tokens::Paint;
use crate::components::{Cover, CoverArt, CursorSpot, RowKind, RowMetrics, TableRow, Text};
use crate::theme::Tone;

/// What a row shows beyond its record.
pub struct AlbumRowState {
    pub favourite: bool,
    pub playing: bool,
    pub selected: bool,
    /// Under the list's keyboard cursor while the list holds the keyboard.
    pub cursor: Option<CursorSpot>,
    pub sleeve: Sleeve,
    /// What dragging the row carries, and what its menu acts on.
    pub drag: PlayableDrag,
    /// Run after a menu verb: ends the pick when the menu acted on one.
    pub after: actions::After,
    /// Its place among the page's records, of how many, for a screen reader.
    pub place: (usize, usize),
    /// Scrolls the row into view for a screen reader.
    pub reveal: Option<Reveal>,
}

/// The side of a row's sleeve: a record heading's, as the queue's.
pub fn sleeve(p: &Paint) -> Pixels {
    RowMetrics::heading_sleeve(&p.look)
}

/// The least a row is tall, before its words wrap.
pub fn height(p: &Paint) -> Pixels {
    RowMetrics::height(RowKind::Heading, &p.look)
}

pub fn album_row<V: TileHost>(
    p: &Paint,
    record: &Record,
    state: AlbumRowState,
    cx: &mut Context<V>,
) -> AnyElement {
    let AlbumRowState {
        favourite,
        playing,
        selected,
        drag,
        ..
    } = state;
    let p = &p.picked(selected);
    let id = record.id;
    let side = sleeve(p);
    let view = cx.weak_entity();
    let click = |part: Part| {
        super::listen(
            view.clone(),
            move |host: &mut V, e: &ClickEvent, window, cx| {
                if part != Part::Title {
                    cx.stop_propagation();
                }
                host.clicked(id, part, e.modifiers(), window, cx)
            },
        )
    };
    let key = id as u64;
    let credit = record.credit.iter().enumerate().map(|(i, (name, artist))| {
        crate::components::link_element(
            ("album-row-credit", key << 8 | i as u64),
            name.clone(),
            p.ink,
            artist.map(|artist| crate::components::link_action(click(Part::Artist(artist)))),
        )
        .into_any_element()
    });
    let detail: Vec<SharedString> = [record.year.clone(), record.codec.clone()]
        .into_iter()
        .flatten()
        .collect();
    let heart = crate::components::Heart::new(("album-row-heart", key), favourite)
        .when(!favourite && !p.look.touch, |d| {
            d.invisible()
                .group_hover(crate::components::ROW_GROUP, |s| s.visible())
        })
        .on_click(click(Part::Heart));
    let target = actions::MenuTarget {
        items: drag.items.clone(),
        album: None,
        after: state.after,
    };
    let spoken = p.a11y.then(|| {
        let credit: String = record
            .credit
            .iter()
            .map(|(name, _)| name.as_ref())
            .collect();
        crate::components::spoken([
            record.title.as_ref(),
            credit.as_str(),
            record.year.as_deref().unwrap_or(""),
            if playing { "playing" } else { "" },
            if favourite { "favourite" } else { "" },
        ])
    });
    let (place, count) = state.place;
    TableRow::new(("album-row", key), RowKind::Heading)
        .wraps(true)
        .when_some(spoken, |row, spoken| row.spoken(spoken).place(place, count))
        .when_some(state.reveal, |row, reveal| {
            row.on_reveal(move |_, _| reveal.run())
        })
        .selected(selected)
        .cursor(state.cursor.is_some())
        .when_some(state.cursor.as_ref(), |row, spot| row.spot(spot))
        .lead_exact(
            side,
            div()
                .id(("album-row-sleeve", key))
                .cursor_pointer()
                .on_click(click(Part::Sleeve))
                .child(Cover::new(CoverArt::from(state.sleeve), side)),
        )
        .title(
            Text::in_tone(if playing { Tone::Accent } else { Tone::Ink })
                .picked(selected)
                .child(record.title.clone()),
        )
        .when(!record.credit.is_empty(), |row| {
            row.line(div().flex().flex_wrap().min_w_0().children(credit))
        })
        .when(!detail.is_empty(), |row| row.line(detail.join(" · ")))
        .figure(
            if p.look.touch { 28.0 } else { 20.0 },
            div().w_full().flex().justify_center().child(heart),
        )
        .on_click(click(Part::Title))
        .on_drag(drag, |drag: &PlayableDrag, at, _, cx| drag.preview(at, cx))
        .on_mouse_down(MouseButton::Right, actions::mark(view, target))
        .into_any_element()
}
