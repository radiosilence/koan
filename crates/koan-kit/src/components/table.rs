//! A table's row, as the Mac's lists draw theirs: fixed cells leading (a
//! status, a number, a sleeve), the title over its lines of detail flexing
//! and truncating, and fixed figure columns trailing, right-aligned (a
//! codec, a length). Its height, padding, inset and column gap are
//! `RowMetrics`', so every list's rows line up under the page's header.
//!
//! It takes elements, not records: what a cell shows is the page's, where it
//! sits is the row's. Listeners attach to it as to a `div` (clicks, drags,
//! drops, menus), and its selection is drawn here. A row has no hover fill
//! (the user's call over the spec's 30 % `hover`): what shows under the
//! pointer is the play mark and the heart, through `ROW_GROUP`.

use gpui::prelude::*;
use gpui::*;

use super::{Handler, RowKind, RowMetrics};
use crate::theme::{KoanStyled, Look, TypeRole};

/// A fixed-width cell, its width in points at 100 % and grown with the text
/// size.
struct Cell {
    width: Width,
    content: AnyElement,
}

enum Width {
    Points(f32),
    Exact(Pixels),
    /// At least this many points, wider where its content needs it.
    AtLeast(f32),
}

/// A virtualised list of `TableRow`s: only the rows on screen are made, so a
/// table of tens of thousands (a library's organise plan) costs a screenful.
/// `rows` makes the rows of a range; with `cx.processor` it reads the view.
pub fn table_list(
    id: impl Into<ElementId>,
    count: usize,
    rows: impl 'static + Fn(std::ops::Range<usize>, &mut Window, &mut App) -> Vec<TableRow>,
) -> UniformList {
    uniform_list(id, count, rows)
}

/// A row of a table: leading cells, a title over lines that flexes and
/// truncates (or wraps, `wraps`), and figure columns trailing, at the heights `RowMetrics`
/// gives its kind.
#[derive(IntoElement)]
pub struct TableRow {
    base: Stateful<Div>,
    kind: RowKind,
    selected: bool,
    /// Under the keyboard's cursor while its list holds the keyboard.
    cursor: bool,
    spot: Option<super::CursorSpot>,
    leading: Vec<Cell>,
    title: Option<AnyElement>,
    lines: Vec<AnyElement>,
    trailing: Vec<Cell>,
    spoken: Option<SharedString>,
    place: Option<(usize, usize)>,
    reveal: Option<Handler<()>>,
    landed: Option<u64>,
    /// The first of the rows that landed, which the insertion line closes
    /// into.
    seam: bool,
    /// The title and lines wrap rather than truncate (`wraps`).
    wraps: bool,
}

impl TableRow {
    /// A row of `kind`, given its cells by the methods.
    pub fn new(id: impl Into<ElementId>, kind: RowKind) -> Self {
        Self {
            base: div().id(id),
            kind,
            selected: false,
            cursor: false,
            spot: None,
            leading: Vec::new(),
            title: None,
            lines: Vec::new(),
            trailing: Vec::new(),
            spoken: None,
            place: None,
            reveal: None,
            landed: None,
            seam: false,
            wraps: false,
        }
    }

    /// The title and its lines wrap onto as many lines as they need rather
    /// than ending in an ellipsis, so the row is as tall as its words, its
    /// kind's height the least: a classical movement's title is told from
    /// its neighbours by its last words. The trailing figures keep to the
    /// title's first line, as the iOS lists set them; beside a leading cell
    /// taller than the words (a sleeve) the words are centred, and once they
    /// wrap taller the cell keeps to their top. Only in a list that measures each row
    /// (`RowList`, `ListState`, or every row laid out), never a uniform one.
    pub fn wraps(mut self, wraps: bool) -> Self {
        self.wraps = wraps;
        self
    }

    /// The row has just landed where it is (dropped there, moved there,
    /// added from elsewhere), the `landing`th time its list has had rows
    /// land: its ground lifts to the accent and settles back, under its
    /// text, so the eye finds where the rows went. Drawn new, it answers
    /// too, since arriving is the news.
    pub fn landed(mut self, landing: Option<u64>) -> Self {
        self.landed = landing;
        self
    }

    /// Of rows landing, the first: the insertion line they were dropped at
    /// closes into it along its top edge as its ground lifts.
    pub fn seam(mut self, first: bool) -> Self {
        self.seam = first;
        self
    }

    /// The row as one node for a screen reader, read as `name` (the title,
    /// its credit and record, its length and state): a list item, or a
    /// heading for a record's heading. The controls inside stay reachable as
    /// its children.
    pub fn spoken(mut self, name: impl Into<SharedString>) -> Self {
        self.spoken = Some(name.into());
        self
    }

    /// Row `ix` of `count`, so a reader says where it is in a list that
    /// draws only what is on screen.
    pub fn place(mut self, ix: usize, count: usize) -> Self {
        self.place = Some((ix, count));
        self
    }

    /// Run when a screen reader moves to the row: the list scrolls the
    /// neighbour the reader is heading for on screen, so it can go on past
    /// what was drawn (`RowListState::reveal_around`, `reveal_around`), and
    /// the view that drew the row is drawn again so the neighbour reaches the
    /// tree even on an idle window.
    pub fn on_reveal(mut self, reveal: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.reveal = Some(std::sync::Arc::new(move |_, window, cx| reveal(window, cx)));
        self
    }

    /// A cell before the title, `points` wide, its content at its trailing
    /// edge so a column of numbers lines up.
    pub fn lead(mut self, points: f32, content: impl IntoElement) -> Self {
        self.leading.push(Cell {
            width: Width::Points(points),
            content: content.into_any_element(),
        });
        self
    }

    /// A leading cell measured by the list, as a number column wide enough
    /// for its longest number.
    pub fn lead_exact(mut self, width: Pixels, content: impl IntoElement) -> Self {
        self.leading.push(Cell {
            width: Width::Exact(width),
            content: content.into_any_element(),
        });
        self
    }

    /// The title, in `body` and `ink` unless the content says otherwise.
    pub fn title(mut self, content: impl IntoElement) -> Self {
        self.title = Some(content.into_any_element());
        self
    }

    /// A line under the title, in `meta` and `muted` unless the content says
    /// otherwise: a credit, a record, a count.
    pub fn line(mut self, content: impl IntoElement) -> Self {
        self.lines.push(content.into_any_element());
        self
    }

    /// A figure column after the title, `points` wide and right-aligned, in
    /// `meta` and `muted`.
    pub fn figure(mut self, points: f32, content: impl IntoElement) -> Self {
        self.trailing.push(Cell {
            width: Width::Points(points),
            content: content.into_any_element(),
        });
        self
    }

    /// A figure column at least `points` wide that grows to fit its
    /// content, taking the room from the title: for a figure whose words
    /// vary, which a fixed column would clip at a large text size.
    pub fn figure_fitted(mut self, points: f32, content: impl IntoElement) -> Self {
        self.trailing.push(Cell {
            width: Width::AtLeast(points),
            content: content.into_any_element(),
        });
        self
    }

    /// Picked: on `selection`, its title, lines and figures in
    /// `on_selection` unless their content says otherwise, which a page
    /// that colours its cells does by `on_selection` too.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Where the cursor's ring tells its page it was laid out, while this
    /// is under the cursor: what the page's scroll area follows and the menu
    /// key opens under.
    pub fn spot(mut self, spot: &super::CursorSpot) -> Self {
        self.spot = Some(spot.clone());
        self
    }

    /// Under the keyboard's cursor: its list holds the keyboard and the
    /// arrows have come to it. Drawn with the focus ring while the keyboard
    /// was used last.
    pub fn cursor(mut self, cursor: bool) -> Self {
        self.cursor = cursor;
        self
    }
}

impl InteractiveElement for TableRow {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl StatefulInteractiveElement for TableRow {}

/// For what a row's owner draws on its edges, as a drop's insertion line.
impl Styled for TableRow {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

/// One line of a row: clipped at the column's edge.
fn clipped(content: AnyElement) -> Div {
    div()
        .min_w(px(0.))
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .child(content)
}

/// A wrapping row's text: as many lines as its words need.
fn wrapped(content: AnyElement) -> Div {
    div().min_w(px(0.)).whitespace_normal().child(content)
}

/// The hover group every row is, for what shows only under the pointer:
/// the play button over the number, the heart.
pub const ROW_GROUP: &str = "koan-row";

/// What a row's play button runs.
type Play = std::rc::Rc<dyn Fn(&mut Window, &mut App)>;

/// A row's number column: the number, the playing bars in its place while
/// the row is the current track (moving while it plays, flat while it is
/// paused, so the paused track still reads as the current one), and under the pointer the play button, as the Mac's
/// `RowPlayButton`: the play mark in the accent, which plays from the row.
#[derive(IntoElement)]
pub struct RowNumber {
    id: ElementId,
    number: SharedString,
    glyph: Option<crate::theme::Icon>,
    current: bool,
    picked: bool,
    bars: Option<AnyElement>,
    on_play: Option<Play>,
}

impl RowNumber {
    /// A row's number column saying `number`.
    pub fn new(id: impl Into<ElementId>, number: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            number: number.into(),
            glyph: None,
            current: false,
            picked: false,
            bars: None,
            on_play: None,
        }
    }

    /// A row with no number leads with its kind's glyph instead, in
    /// `muted`, as the Mac's browsers do: the microphone for an artist.
    pub fn glyph(id: impl Into<ElementId>, icon: crate::theme::Icon) -> Self {
        Self {
            glyph: Some(icon),
            ..Self::new(id, SharedString::default())
        }
    }

    /// The row is the one playing or paused: its number in the accent.
    pub fn current(mut self, current: bool) -> Self {
        self.current = current;
        self
    }

    /// The row is picked: the number, glyph and play mark in `on_selection`,
    /// on the row's `selection` fill, where `muted` and the accent fade.
    pub fn picked(mut self, picked: bool) -> Self {
        self.picked = picked;
        self
    }

    /// Drawn in the number's place while the row is current, playing or
    /// paused: the bars fall flat on a pause rather than giving the number
    /// back.
    pub fn bars(mut self, bars: impl IntoElement) -> Self {
        self.bars = Some(bars.into_any_element());
        self
    }

    /// What the play button over the number does.
    pub fn on_play(mut self, play: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_play = Some(std::rc::Rc::new(play));
        self
    }
}

impl RenderOnce for RowNumber {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = Look::of(window, cx);
        let accent = if self.picked {
            look.palette.on_selection.hsla()
        } else {
            look.text_color(crate::theme::Tone::Accent)
        };
        // A press on the play mark rings it; the ring stays drawn as the
        // bars take the number's place once the row starts playing.
        let answers = super::Answerer::of(&self.id, window, cx);
        let rung = answers.layer(window, cx);
        if let Some(bars) = self.bars {
            return div()
                .relative()
                .flex()
                .justify_end()
                .child(bars)
                .children(rung)
                .into_any_element();
        }
        let tone = if self.current || self.picked {
            accent
        } else {
            look.palette.muted.hsla()
        };
        let number = div()
            .text_role(TypeRole::Meta, &look)
            .text_color(tone)
            .when(self.on_play.is_some(), |d| {
                d.group_hover(ROW_GROUP, |s| s.invisible())
            })
            .map(|d| match self.glyph {
                Some(icon) => d.child(
                    crate::theme::KoanIcon::new(icon)
                        .role(TypeRole::Body)
                        .color(tone),
                ),
                None => d.child(self.number),
            });
        div()
            .relative()
            .flex()
            .justify_end()
            .child(number)
            .children(rung)
            .when_some(self.on_play, |d, play| {
                let accent = look.accent.hsla();
                d.child(
                    div()
                        .id(self.id)
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_end()
                        .invisible()
                        .group_hover(ROW_GROUP, |s| s.visible())
                        .cursor_pointer()
                        .child(
                            crate::theme::KoanIcon::new(crate::theme::Icon::PlayMark)
                                .role(TypeRole::Body)
                                .color(accent),
                        )
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            answers.start(super::Answer::Ring, accent, cx);
                            play(window, cx)
                        }),
                )
            })
            .into_any_element()
    }
}

impl RenderOnce for TableRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = Look::of(window, cx);
        let p = look.palette;
        let scale = look.scale.size;
        let selected = self.selected;
        let wraps = self.wraps;
        let on = p.on_selection.hsla();
        // A wrapping row's cells stand on the title's first line, their
        // content centred in it: a leading cell (a sleeve) at least a line
        // tall, a trailing figure exactly one, so a touch target larger than
        // the line reaches past it rather than pushing the row taller.
        let first_line = look.line_height(TypeRole::Body);
        let cell = |cell: Cell, lead: bool| {
            match cell.width {
                Width::Points(points) => div().w(px(points * scale)),
                Width::Exact(width) => div().w(width),
                Width::AtLeast(points) => div().min_w(px(points * scale)),
            }
            .flex_none()
            .flex()
            .items_center()
            .justify_end()
            .when(wraps && lead, |d| d.min_h(first_line))
            .when(wraps && !lead, |d| d.h(first_line))
            .child(cell.content)
        };
        let line = |content: AnyElement| {
            if wraps {
                wrapped(content)
            } else {
                clipped(content)
            }
        };
        let heading = self.kind == RowKind::Heading;
        let mut base = self.base;
        let lift = self.landed.and_then(|landing| {
            let id = base.interactivity().element_id.clone()?;
            let answers = super::Answerer::of(&id, window, cx);
            let answer = if self.seam {
                super::Answer::Landed
            } else {
                super::Answer::Lift
            };
            answers.announce(landing, answer, look.accent.hsla(), window, cx);
            answers.layer(window, cx)
        });
        let base = match self.spoken {
            Some(name) => super::accessible(
                base,
                if heading {
                    gpui::Role::Heading
                } else {
                    gpui::Role::ListItem
                },
                Some(name),
            )
            .when(heading, |row| row.aria_level(3))
            .when(!heading, |row| row.aria_selected(selected))
            .when_some(self.place, |row, (ix, count)| {
                row.aria_position_in_set(ix + 1).aria_size_of_set(count)
            }),
            None => base,
        };
        // The list holding the row is drawn again once it has scrolled: a
        // scroll handle's change asks for no frame, and on an idle window the
        // neighbour would never be drawn, so never reach the tree.
        let list_view = window.current_view();
        let base = match self.reveal {
            Some(reveal) => base.on_a11y_action(
                gpui::AccessibleAction::ScrollIntoView,
                move |_, window, cx| {
                    reveal(&(), window, cx);
                    cx.notify(list_view);
                },
            ),
            None => base,
        };
        let height = RowMetrics::height(self.kind, &look);
        let leading = self.leading.into_iter().map(|c| cell(c, true));
        let text = div()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .justify_center()
            .children(self.title.map(|title| {
                line(title)
                    .text_role(TypeRole::Body, &look)
                    .text_color(if selected { on } else { p.ink.hsla() })
            }))
            .children(self.lines.into_iter().map(|content| {
                line(content)
                    .text_role(TypeRole::Meta, &look)
                    .text_color(if selected { on } else { p.muted.hsla() })
            }));
        let trailing = self.trailing.into_iter().map(|figure| {
            cell(figure, false)
                .text_role(TypeRole::Meta, &look)
                .text_color(if selected { on } else { p.muted.hsla() })
        });
        // A wrapping row holds its cells and words in a band of their own,
        // centred in the row while it is no taller than its kind. The
        // leading cells keep to the band's top. The words and the trailing
        // figures, top-aligned so the figures keep to the first line, are
        // centred beside a leading cell taller than they are (a sleeve), and
        // start at its top once they wrap taller.
        let gap = RowMetrics::column_gap(&look);
        let content = if wraps {
            vec![
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .items_start()
                    .gap(gap)
                    .children(leading)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .self_center()
                            .flex()
                            .items_start()
                            .gap(gap)
                            .child(text)
                            .children(trailing),
                    )
                    .into_any_element(),
            ]
        } else {
            leading
                .map(IntoElement::into_any_element)
                .chain(std::iter::once(text.into_any_element()))
                .chain(trailing.map(IntoElement::into_any_element))
                .collect()
        };
        base.group(ROW_GROUP)
            .relative()
            .map(|d| if wraps { d.min_h(height) } else { d.h(height) })
            .w_full()
            .flex()
            .items_center()
            .px(RowMetrics::page_margin(&look))
            .py(RowMetrics::padding(&look))
            .gap(RowMetrics::column_gap(&look))
            .when(self.selected, |d| d.bg(p.selection.hsla()))
            .children(lift)
            // With more contrast, a picked row is outlined as well as filled:
            // a fill alone can sit close to the ground.
            .children((self.selected && look.contrast).then(|| {
                div()
                    .absolute()
                    .inset_0()
                    .border(look.hairline)
                    .border_color(p.strong.hsla())
            }))
            .children(content)
            .children(
                (self.cursor && window.last_input_was_keyboard())
                    .then(|| super::cursor_ring(&look, self.spot.as_ref())),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    // `gpui::*` brings GPUI's `test` attribute, which would expand its own
    // `#[test]` into itself.
    use core::prelude::v1::test;

    struct Row {
        title: &'static str,
    }

    impl Render for Row {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(400.)).child(
                TableRow::new("row", RowKind::Heading)
                    .wraps(true)
                    .lead_exact(
                        px(80.),
                        div().size(px(80.)).debug_selector(|| "sleeve".into()),
                    )
                    .title(div().debug_selector(|| "title".into()).child(self.title))
                    .figure(40., div().debug_selector(|| "figure".into()).child("3:12")),
            )
        }
    }

    /// A short title beside a tall sleeve sits at the sleeve's middle, its
    /// figure on its line; one that wraps taller starts at the sleeve's top.
    #[gpui::test]
    fn the_words_are_centred_beside_a_taller_sleeve(cx: &mut TestAppContext) {
        cx.update(crate::theme::init);
        let (row, ref mut cx) = cx.add_window_view(|_, _| Row { title: "short" });
        cx.run_until_parked_with_frame();
        let sleeve = cx.debug_bounds("sleeve").expect("drawn");
        let title = cx.debug_bounds("title").expect("drawn");
        let figure = cx.debug_bounds("figure").expect("drawn");
        assert!(
            (title.center().y - sleeve.center().y).abs() < px(1.),
            "centred: {title:?} beside {sleeve:?}"
        );
        assert!(
            figure.top() >= title.top() - px(1.) && figure.bottom() <= title.bottom() + px(1.),
            "on its line: {figure:?} beside {title:?}"
        );
        row.update(cx, |row, cx| {
            row.title = "a title of a great many words that wraps onto line after line \
                         after line after line after line after line after line";
            cx.notify();
        });
        cx.run_until_parked_with_frame();
        let sleeve = cx.debug_bounds("sleeve").expect("drawn");
        let title = cx.debug_bounds("title").expect("drawn");
        assert!(title.size.height > sleeve.size.height, "wrapped: {title:?}");
        assert!(
            (title.top() - sleeve.top()).abs() < px(1.),
            "from the sleeve's top"
        );
    }
}
