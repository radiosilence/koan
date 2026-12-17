//! A dense table, as a sheet holds one: an EQ's bands, a curve's points.
//! Columns are declared once, fixed or flexing, aligned at their start or
//! their end, in points that grow with the text size; the header and every
//! row lay their cells out on them, so a figure lines up down the table
//! whatever its row holds. A cell takes one column or spans several, and a
//! row may end in a trailing cell (an options menu) past the columns.

use std::rc::Rc;

use gpui::prelude::*;
use gpui::*;

use crate::theme::{KoanStyled, Look, Space, Tone, TypeRole};

/// Where a dense table's cell sits in its column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Start,
    End,
}

/// A column of a `DenseTable`: fixed at a width or taking what is left.
#[derive(Clone, Copy, Debug)]
pub struct Column {
    /// Points at 100 %, or `None` to take what is left.
    width: Option<f32>,
    align: Align,
}

impl Column {
    /// `points` wide at 100 % text, its cells aligned as `align` says.
    pub fn fixed(points: f32, align: Align) -> Self {
        Self {
            width: Some(points),
            align,
        }
    }

    /// Taking the width the fixed columns leave, its cells at its start.
    pub fn flex() -> Self {
        Self {
            width: None,
            align: Align::Start,
        }
    }
}

/// A row's cells: each takes one column, or `span` of them.
#[derive(Default)]
pub struct DenseRow {
    cells: Vec<(usize, AnyElement)>,
    trailing: Option<AnyElement>,
}

impl DenseRow {
    /// A row with no cells yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// A cell in the next column.
    pub fn cell(mut self, content: impl IntoElement) -> Self {
        self.cells.push((1, content.into_any_element()));
        self
    }

    /// One cell across `columns` columns.
    pub fn span(mut self, columns: usize, content: impl IntoElement) -> Self {
        self.cells
            .push((columns.max(1), content.into_any_element()));
        self
    }

    /// Past the columns, at the row's end.
    pub fn trailing(mut self, content: impl IntoElement) -> Self {
        self.trailing = Some(content.into_any_element());
        self
    }
}

/// A dense table for an editor: columns of fixed or flexible width, an
/// optional header, and tight rows of cells.
#[derive(IntoElement)]
pub struct DenseTable {
    columns: Rc<[Column]>,
    header: Option<Vec<SharedString>>,
    rows: Vec<DenseRow>,
    trailing: Option<Pixels>,
}

impl DenseTable {
    /// A table of `columns`.
    pub fn new(columns: impl Into<Rc<[Column]>>) -> Self {
        Self {
            columns: columns.into(),
            header: None,
            rows: Vec::new(),
            trailing: None,
        }
    }

    /// The columns' titles over a rule, in `fine`, `muted`, as written: they are units
    /// ("Hz", "dB") as often as words.
    pub fn header(mut self, titles: impl IntoIterator<Item = impl Into<SharedString>>) -> Self {
        self.header = Some(titles.into_iter().map(Into::into).collect());
        self
    }

    /// Room at every row's end for a trailing cell `width` wide, the
    /// header's and those without one included, so the columns line up down
    /// the table whichever rows have one.
    pub fn trailing_width(mut self, width: Pixels) -> Self {
        self.trailing = Some(width);
        self
    }

    /// A row, under the last.
    pub fn row(mut self, row: DenseRow) -> Self {
        self.rows.push(row);
        self
    }

    /// Rows, under the last.
    pub fn rows(mut self, rows: impl IntoIterator<Item = DenseRow>) -> Self {
        self.rows.extend(rows);
        self
    }
}

/// `columns` laid out as one cell: its width, or the rest of the row when
/// any of them flexes; aligned as its first column is.
fn cell(columns: &[Column], gap: Pixels, look: &Look, content: AnyElement) -> Div {
    let flexes = columns.iter().any(|c| c.width.is_none());
    let align = columns.first().map_or(Align::Start, |c| c.align);
    let width: f32 = columns.iter().filter_map(|c| c.width).sum();
    let gaps = gap * columns.len().saturating_sub(1) as f32;
    div()
        .min_w_0()
        .flex()
        .items_center()
        .map(|d| {
            if flexes {
                d.flex_1()
            } else {
                d.flex_none().w(px(width * look.scale.size) + gaps)
            }
        })
        .when(align == Align::End, |d| d.justify_end())
        .child(content)
}

fn lay_out(
    columns: &[Column],
    row: DenseRow,
    trailing: Option<Pixels>,
    gap: Pixels,
    look: &Look,
) -> Div {
    let mut at = 0;
    let mut cells = Vec::with_capacity(row.cells.len());
    for (span, content) in row.cells {
        let end = (at + span).min(columns.len());
        if at >= end {
            break;
        }
        cells.push(cell(&columns[at..end], gap, look, content));
        at = end;
    }
    div()
        .flex()
        .items_center()
        .gap(gap)
        .children(cells)
        .map(|d| match (trailing, row.trailing) {
            (Some(width), t) => {
                d.child(div().flex_none().w(width).flex().justify_end().children(t))
            }
            (None, t) => d.children(t.map(|t| div().flex_none().child(t))),
        })
}

impl RenderOnce for DenseTable {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = Look::of(window, cx);
        // A phone's width has no room between the columns for a wider gap.
        let gap = look.space(if look.compact { Space::S } else { Space::L });
        let columns = self.columns.clone();
        let header = self.header.map(|titles| {
            let row = titles
                .into_iter()
                .fold(DenseRow::new(), |row, title| row.cell(title));
            lay_out(&columns, row, self.trailing, gap, &look)
                .text_role(TypeRole::Fine, &look)
                .text_color(look.text_color(Tone::Muted))
                .pb(look.space(Space::Xs))
                .border_b(look.hairline)
                .border_color(look.palette.rule.hsla())
        });
        div()
            .flex()
            .flex_col()
            .children(header)
            .children(self.rows.into_iter().map(|row| {
                lay_out(&columns, row, self.trailing, gap, &look)
                    .py(look.space(Space::Xs))
                    // Under touch a row is a finger's height, so a figure
                    // typed into is not a line's sliver to hit.
                    .min_h(look.target())
                    .text_role(TypeRole::Meta, &look)
                    .text_color(look.palette.ink.hsla())
            }))
    }
}
