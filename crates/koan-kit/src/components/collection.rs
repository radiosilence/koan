//! A page of different kinds of thing answering one question (what was
//! favourited, played lately, downloaded, or matches a search): the Mac's
//! `MixedCollection`. Sections stacked under the page's header, each with its
//! heading: pills wrapping left to right, record tiles in as many columns as
//! fit, rows the full width.
//!
//! Sections rather than a picker of kinds, for the reason the Mac gives:
//! they are all answers to one question, and a mode to remember is a worse
//! way to find a record.
//!
//! The collection owns the layout: the margins, the space between sections,
//! the pills' flow, the tiles' columns and gaps. The owner gives it the
//! header, each section's heading and its items, and reads the tile grid it
//! should build tiles for from the collection's `CollectionWidth`, which the
//! collection measures and keeps up to date. It scrolls as one column, for
//! the previews it is built for; a listing too long to lay out whole is the
//! browsers' job.

use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::*;

use super::{EmptyState, PageHeader, Pill, RowMetrics, ScrollArea, SectionHeading, TileGrid};
use crate::theme::{Look, Space};

/// The width a collection was last laid out at, for the tile grid its owner
/// builds tiles for. Held by the owning view; the collection notifies that
/// view when the width changes.
#[derive(Clone, Default)]
pub struct CollectionWidth(Rc<Cell<Option<Pixels>>>);

impl CollectionWidth {
    /// The grid the collection lays tiles out on, once it has been measured.
    pub fn grid(&self, look: &Look) -> Option<TileGrid> {
        let width = self.0.get()?;
        Some(TileGrid::inside_on(
            width,
            RowMetrics::page_margin(look),
            look,
        ))
    }
}

/// What hears which tile leads the page: `None` while it stands at its top.
type OnLeading = Rc<dyn Fn(Option<usize>, &mut Window, &mut App)>;

/// How far a page is scrolled before a tile leads it rather than its header.
const LEADS_FROM: Pixels = px(8.0);

/// Where on a page the tile leading it is read, down from the bar: a third
/// of the way, and on towards the foot over the last of the scroll, so the
/// rows that can never be scrolled that high lead in their turn.
fn leading_line(top: Pixels, bottom: Pixels, remaining: Pixels) -> Pixels {
    (top + (bottom - top) / 3.0).max(bottom - remaining)
}

enum Items {
    Pills(Vec<AnyElement>),
    Tiles(TileGrid, Vec<AnyElement>),
    Rows(Vec<AnyElement>),
}

/// One kind of thing in a collection, under its heading.
pub struct CollectionSection {
    heading: SectionHeading,
    items: Items,
}

impl CollectionSection {
    /// Things named as chips (`Pill`s), wrapping.
    pub fn pills(heading: SectionHeading, pills: impl IntoIterator<Item = Pill>) -> Self {
        Self {
            heading,
            items: Items::Pills(
                pills
                    .into_iter()
                    .map(IntoElement::into_any_element)
                    .collect(),
            ),
        }
    }

    /// Record tiles on `grid`, each `grid.side` wide and `grid.tile_height()`
    /// tall, in rows.
    pub fn tiles(
        heading: SectionHeading,
        grid: TileGrid,
        tiles: impl IntoIterator<Item = AnyElement>,
    ) -> Self {
        Self {
            heading,
            items: Items::Tiles(grid, tiles.into_iter().collect()),
        }
    }

    /// Table rows, the full width; each row insets itself by the page's
    /// margin, as `TableRow` does.
    pub fn rows(heading: SectionHeading, rows: impl IntoIterator<Item = AnyElement>) -> Self {
        Self {
            heading,
            items: Items::Rows(rows.into_iter().collect()),
        }
    }

    fn is_empty(&self) -> bool {
        match &self.items {
            Items::Pills(v) | Items::Tiles(_, v) | Items::Rows(v) => v.is_empty(),
        }
    }
}

/// Sections of pills or tiles in rows that wrap, under an optional page
/// header, with an empty state when there are no sections.
#[derive(IntoElement)]
pub struct Collection {
    id: ElementId,
    width: CollectionWidth,
    header: Option<PageHeader>,
    sections: Vec<CollectionSection>,
    empty: Option<EmptyState>,
    follow: Option<super::CursorSpot>,
    leading: Option<OnLeading>,
    under_bar: bool,
    under_foot: bool,
}

impl Collection {
    /// A collection at `width`, the page's measure of how many fit a row.
    pub fn new(id: impl Into<ElementId>, width: &CollectionWidth) -> Self {
        Self {
            id: id.into(),
            width: width.clone(),
            header: None,
            sections: Vec::new(),
            empty: None,
            follow: None,
            leading: None,
            under_bar: false,
            under_foot: false,
        }
    }

    /// A page that scrolls under a phone's bar and its foot
    /// (`ScrollArea::under_bar`).
    pub fn under_bar(mut self) -> Self {
        self.under_bar = true;
        self
    }

    /// A page held clear of a phone's bar that scrolls under its foot alone
    /// (`ScrollArea::under_foot`).
    pub fn under_foot(mut self) -> Self {
        self.under_foot = true;
        self
    }

    /// Brings the page's keyboard cursor into view as the keys move it,
    /// wherever it is laid out: a pill in its flow, a tile in its row.
    pub fn follow(mut self, spot: &super::CursorSpot) -> Self {
        self.follow = Some(spot.clone());
        self
    }

    /// Hears which tile leads the page as it scrolls, for what follows it, as
    /// a wash does: the first of the row a third of the way down, counted
    /// over every section's tiles, and `None` while the page stands at its
    /// top. Called after the frame, only when it changes.
    pub fn on_leading(
        mut self,
        hears: impl Fn(Option<usize>, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.leading = Some(Rc::new(hears));
        self
    }

    /// The page header above the sections.
    pub fn header(mut self, header: PageHeader) -> Self {
        self.header = Some(header);
        self
    }

    /// A section; one with nothing in it is left out, heading and all.
    pub fn section(mut self, section: CollectionSection) -> Self {
        if !section.is_empty() {
            self.sections.push(section);
        }
        self
    }

    /// What the page says when no section has anything in it.
    pub fn empty(mut self, empty: EmptyState) -> Self {
        self.empty = Some(empty);
        self
    }
}

impl RenderOnce for Collection {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = Look::of(window, cx);
        let margin = RowMetrics::page_margin(&look);
        let cell = self.width.0.clone();
        let measure = canvas(
            move |bounds, window, _| {
                // A notify from inside the frame that measured is cleared with
                // that frame; the next one is asked for instead, which draws
                // the tiles at the width just found.
                if cell.get() != Some(bounds.size.width) {
                    cell.set(Some(bounds.size.width));
                    window.request_animation_frame();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();

        let scroll = window
            .use_keyed_state(
                ElementId::NamedChild(std::sync::Arc::new(self.id.clone()), "scroll".into()),
                cx,
                |_, _| ScrollHandle::new(),
            )
            .read(cx)
            .clone();
        // Where each row of tiles stands this frame, by its first tile.
        let rows: Rc<std::cell::RefCell<Vec<(usize, Pixels)>>> = Rc::default();
        let mut counted = 0;
        let leads = self.leading.is_some();

        let inset = |content: AnyElement| div().w_full().px(margin).child(content);
        let empty = self.sections.is_empty();
        // One line per heading, pill flow, row of tiles and table row, so
        // any of them can be scrolled into view.
        let mut lines: Vec<AnyElement> =
            vec![div().h(RowMetrics::page_top(&look)).into_any_element()];
        lines.extend(self.header.map(|h| {
            inset(h.into_any_element())
                .pb(RowMetrics::header_gap(&look))
                .into_any_element()
        }));
        for section in self.sections {
            lines.push(inset(section.heading.into_any_element()).into_any_element());
            match section.items {
                Items::Pills(pills) => {
                    lines.push(
                        inset(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(Pill::gap(&look))
                                .children(pills)
                                .into_any_element(),
                        )
                        .into_any_element(),
                    );
                }
                Items::Tiles(grid, tiles) => {
                    let columns = grid.columns.max(1);
                    let mut tiles = tiles.into_iter().peekable();
                    while tiles.peek().is_some() {
                        let row: Vec<AnyElement> = tiles.by_ref().take(columns).collect();
                        let first = counted;
                        counted += row.len();
                        let rows = rows.clone();
                        let stands = leads.then(|| {
                            canvas(
                                move |at, _, _| rows.borrow_mut().push((first, at.top())),
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full()
                        });
                        // On the grid's inset, the page's margin: the first
                        // column is level with the heading above it.
                        lines.push(
                            div()
                                .relative()
                                .w_full()
                                .px(grid.inset)
                                .flex()
                                .gap(grid.gap)
                                .h(grid.row)
                                .children(row)
                                .children(stands)
                                .into_any_element(),
                        );
                    }
                }
                Items::Rows(rows) => {
                    lines.extend(
                        rows.into_iter()
                            .map(|row| div().w_full().child(row).into_any_element()),
                    );
                }
            }
        }
        lines.push(div().h(look.space(Space::Xl)).into_any_element());

        // After the content, whose rows have been laid out this frame.
        let leading = self.leading.map(|hears| {
            let led = window.use_keyed_state(
                ElementId::NamedChild(std::sync::Arc::new(self.id.clone()), "leading".into()),
                cx,
                |_, _| None,
            );
            let bar = if self.under_bar {
                super::bar_inset(window, cx)
            } else {
                Pixels::ZERO
            };
            let scroll = scroll.clone();
            canvas(
                move |area, window, cx| {
                    let scrolled = -scroll.offset().y;
                    let remaining = scroll.max_offset().y - scrolled;
                    let line = leading_line(area.top() + bar, area.bottom(), remaining);
                    let leads = (scrolled >= LEADS_FROM)
                        .then(|| rows.borrow().iter().rfind(|(_, top)| *top <= line).copied())
                        .flatten()
                        .map(|(first, _)| first);
                    if *led.read(cx) != leads {
                        led.update(cx, |led, _| *led = leads);
                        window.defer(cx, move |window, cx| hears(leads, window, cx));
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
        });

        div()
            .relative()
            .size_full()
            .child(measure)
            .map(|d| match (empty, self.empty) {
                (true, Some(state)) => d.child(
                    div()
                        .size_full()
                        .flex()
                        .flex_col()
                        .when(self.under_bar, |d| d.pt(super::bar_inset(window, cx)))
                        .child(div().w_full().flex().flex_col().children(lines))
                        .child(div().flex_1().flex().child(state)),
                ),
                _ => {
                    let area = ScrollArea::items(self.id, lines)
                        .handle(&scroll)
                        .when(self.under_bar, ScrollArea::under_bar)
                        .when(self.under_foot, ScrollArea::under_foot);
                    d.child(match &self.follow {
                        Some(spot) => area.follow(spot),
                        None => area,
                    })
                }
            })
            .children(leading)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use core::prelude::v1::test;

    struct Page {
        width: CollectionWidth,
    }

    impl Render for Page {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let look = Look::of(window, cx);
            let mut collection = Collection::new("c", &self.width)
                .header(PageHeader::new("shelf"))
                .section(CollectionSection::rows(
                    SectionHeading::new("nothing"),
                    Vec::new(),
                ))
                .section(CollectionSection::pills(
                    SectionHeading::new("artists"),
                    (0..3usize).map(|i| Pill::new(("pill", i), crate::theme::Icon::Artist, "a")),
                ));
            if let Some(grid) = self.width.grid(&look) {
                let tiles = (0..grid.columns + 1).map(|i| {
                    div()
                        .debug_selector(move || format!("tile-{i}"))
                        .w(grid.side)
                        .h(grid.tile_height())
                        .into_any_element()
                });
                collection = collection.section(CollectionSection::tiles(
                    SectionHeading::new("albums"),
                    grid,
                    tiles,
                ));
            }
            div().w(px(700.)).h(px(900.)).child(collection)
        }
    }

    /// The line the leading tile is read at: a third of the way down, until
    /// the foot of the page nears and takes it to the bottom.
    #[test]
    fn every_row_can_lead() {
        let line = |remaining| leading_line(px(60.0), px(660.0), px(remaining));
        assert_eq!(line(5000.0), px(260.0));
        assert_eq!(line(300.0), px(360.0));
        assert_eq!(line(0.0), px(660.0));
    }

    /// A page at its top is led by no tile; scrolled, by the row at the
    /// line, heard once.
    #[gpui::test]
    fn the_leading_tile_is_heard_as_the_page_scrolls(cx: &mut TestAppContext) {
        struct Long {
            width: CollectionWidth,
            heard: Rc<std::cell::RefCell<Vec<Option<usize>>>>,
        }
        impl Render for Long {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let look = Look::of(window, cx);
                let grid = self
                    .width
                    .grid(&look)
                    .unwrap_or_else(|| TileGrid::for_width(px(700.), &look.scale));
                let heard = self.heard.clone();
                let tiles = (0..60).map(|_| div().size(grid.side).into_any_element());
                div().w(px(700.)).h(px(600.)).child(
                    Collection::new("long", &self.width)
                        .on_leading(move |leads, _, _| heard.borrow_mut().push(leads))
                        .section(CollectionSection::tiles(
                            SectionHeading::new("pictures"),
                            grid,
                            tiles,
                        )),
                )
            }
        }
        cx.update(|cx| {
            crate::theme::init(cx);
        });
        let heard = Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = heard.clone();
        let (_, ref mut cx) = cx.add_window_view(|_, _| Long {
            width: CollectionWidth::default(),
            heard,
        });
        let cx: &mut VisualTestContext = cx;
        cx.run_until_parked_with_frame();
        assert!(seen.borrow().is_empty());
        let mut wheel = |by: f32| {
            cx.simulate_event(ScrollEvent {
                position: point(px(300.), px(300.)),
                delta: ScrollDelta::Pixels(point(px(0.), px(by))),
                ..Default::default()
            });
            cx.run_until_parked_with_frame();
        };
        wheel(-20.);
        assert_eq!(seen.borrow().last(), Some(&Some(0)), "the row in view");
        wheel(-900.);
        let middle = *seen.borrow().last().expect("a row leads");
        assert!(middle.is_some_and(|at| at > 0 && at < 59));
        wheel(-100_000.);
        let last = *seen.borrow().last().expect("the last row leads");
        assert!(last > middle);
        wheel(100_000.);
        assert_eq!(*seen.borrow().last().expect("the top"), None);
        assert_eq!(seen.borrow().len(), 4);
    }

    /// The collection measures itself, so the page's tiles come on the
    /// next frame in as many columns as fit, one more than fits wrapping to
    /// a row of its own.
    #[gpui::test]
    fn tiles_fill_the_measured_columns_and_wrap(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::theme::init(cx);
        });
        let (page, ref mut cx) = cx.add_window_view(|_, _| Page {
            width: CollectionWidth::default(),
        });
        let cx: &mut VisualTestContext = cx;
        cx.run_until_parked_with_frame();
        let columns = cx.update(|window, cx| {
            let look = Look::of(window, cx);
            page.read(cx).width.grid(&look).map(|g| g.columns)
        });
        let columns = columns.expect("measured after the first frame");
        assert!(columns > 1);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked_with_frame();
        let first = cx.debug_bounds("tile-0").expect("tiles drawn");
        let second = cx.debug_bounds("tile-1").unwrap();
        let wrapped = cx
            .debug_bounds(Box::leak(format!("tile-{columns}").into_boxed_str()))
            .unwrap();
        assert_eq!(first.origin.y, second.origin.y);
        assert!(second.origin.x > first.origin.x);
        assert!(wrapped.origin.y > first.origin.y);
        assert_eq!(wrapped.origin.x, first.origin.x);
    }
}
