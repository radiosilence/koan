//! Named values read off something, dense, under a section header: the Mac's
//! track info, where each of a track's sources lists its own fields. The
//! name in a column as wide as the longest, in `muted`; the value beside it, in `ink`,
//! wrapping. Both in `fine`.

use gpui::prelude::*;
use gpui::*;

use super::{SectionHeader, text_widths};
use crate::theme::{KoanStyled, Look, Space, TypeRole};

/// A titled group of name and value pairs, for reading a value off.
#[derive(IntoElement)]
pub struct DetailGroup {
    title: SharedString,
    rows: Vec<(SharedString, SharedString)>,
}

impl DetailGroup {
    /// A group whose title is data (a source's kind), which keeps its case.
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            rows: Vec::new(),
        }
    }

    /// A name and its value.
    pub fn row(mut self, name: impl Into<SharedString>, value: impl Into<SharedString>) -> Self {
        self.rows.push((name.into(), value.into()));
        self
    }

    /// Names and their values.
    pub fn rows(
        mut self,
        rows: impl IntoIterator<Item = (impl Into<SharedString>, impl Into<SharedString>)>,
    ) -> Self {
        self.rows
            .extend(rows.into_iter().map(|(n, v)| (n.into(), v.into())));
        self
    }
}

impl RenderOnce for DetailGroup {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = Look::of(window, cx);
        let p = look.palette;
        let names: Vec<SharedString> = self.rows.iter().map(|(name, _)| name.clone()).collect();
        let column = text_widths(&names, TypeRole::Fine, window, cx)
            .into_iter()
            .fold(Pixels::ZERO, Pixels::max)
            .ceil();
        div()
            .flex()
            .flex_col()
            .gap(look.space(Space::Xs))
            .child(SectionHeader::data(self.title))
            .children(self.rows.into_iter().map(|(name, value)| {
                div()
                    .flex()
                    .items_start()
                    .gap(look.space(Space::L))
                    .text_role(TypeRole::Fine, &look)
                    .child(
                        div()
                            .flex_none()
                            .w(column)
                            // Leaves the values room on a phone, a long name
                            // wrapping.
                            .max_w(relative(0.5))
                            .text_color(p.muted.hsla())
                            .child(name),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(p.ink.hsla())
                            .child(value),
                    )
            }))
    }
}
