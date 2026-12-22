//! A picture as large as the window allows, over everything: the Mac's
//! artwork viewer. The cover square, a caption under it (the title in
//! `title_small`, `strong`, and a line in `meta`, `muted`), on the window
//! dimmed. There is no close button on a picture: the owner closes it on a
//! click anywhere and on Escape, which it listens for on the viewer.

use gpui::prelude::*;
use gpui::*;

use super::{Cover, CoverArt};
use crate::theme::{KoanStyled, Look, Space, TypeRole};

/// A picture as large as the window allows, over everything, with a
/// caption under it.
#[derive(IntoElement)]
pub struct Viewer {
    base: Stateful<Div>,
    art: CoverArt,
    title: SharedString,
    detail: Option<SharedString>,
    from: Option<Point<Pixels>>,
    aspect: Option<f32>,
    widest: Option<Pixels>,
    foot: Option<AnyElement>,
    sides: Option<(AnyElement, AnyElement)>,
}

impl Viewer {
    /// Room for the caption under the cover, and the margin around the lot.
    const CAPTION: f32 = 76.0;
    const MARGIN: f32 = 48.0;
    const LEAST: f32 = 320.0;

    /// `art` captioned with `title`.
    pub fn new(id: impl Into<ElementId>, art: CoverArt, title: impl Into<SharedString>) -> Self {
        Self {
            base: div().id(id),
            art,
            title: title.into(),
            detail: None,
            from: None,
            aspect: None,
            widest: None,
            foot: None,
            sides: None,
        }
    }

    /// Opens out of `from`, in window coordinates: the sleeve that was tapped.
    pub fn from_point(mut self, from: Option<Point<Pixels>>) -> Self {
        self.from = from;
        self
    }

    /// A line under the title.
    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// A picture `aspect` times as wide as it is high, shown whole, where a
    /// cover is square.
    pub fn aspect(mut self, aspect: f32) -> Self {
        self.aspect = Some(aspect);
        self
    }

    /// No wider than this, for a picture with too few pixels to fill the
    /// window sharply.
    pub fn widest(mut self, widest: Pixels) -> Self {
        self.widest = Some(widest);
        self
    }

    /// Under the caption: what can be done with the picture.
    pub fn foot(mut self, foot: impl IntoElement) -> Self {
        self.foot = Some(foot.into_any_element());
        self
    }

    /// At the window's edges, beside the picture: the ways to the one before
    /// and the one after.
    pub fn sides(mut self, before: impl IntoElement, after: impl IntoElement) -> Self {
        self.sides = Some((before.into_any_element(), after.into_any_element()));
        self
    }

    /// The largest a picture of `aspect` is shown in a window of `size`,
    /// leaving the margins and the caption. A phone's picture runs to the
    /// screen's edges.
    pub fn frame(size: Size<Pixels>, aspect: f32, look: &Look) -> Size<Pixels> {
        let beside = if look.compact { 0.0 } else { Self::MARGIN };
        Self::fit_shape(size, aspect, beside, look.scale.space)
    }

    fn fit_shape(size: Size<Pixels>, aspect: f32, beside: f32, space: f32) -> Size<Pixels> {
        let aspect = aspect.clamp(0.05, 20.0);
        let width = (size.width - px(beside * space) * 2.0).max(px(1.0));
        let taken = px((Self::MARGIN + Self::CAPTION) * space);
        let height = (size.height - taken - px(Self::MARGIN * space)).max(px(1.0));
        if width / height > aspect {
            gpui::size(height * aspect, height)
        } else {
            gpui::size(width, width / aspect)
        }
    }

    /// The cover's side in a window of `size`: the largest square that
    /// leaves the margins and the caption, and never smaller than 320. What
    /// the owner decodes the picture at.
    pub fn side(size: Size<Pixels>, look: &Look) -> Pixels {
        Self::fit(size, look.scale.space)
    }

    /// `side` on a spacing scale of `space`.
    fn fit(size: Size<Pixels>, space: f32) -> Pixels {
        let margin = px(Self::MARGIN * space);
        let width = size.width - margin * 2.0;
        let height = size.height - margin * 2.0 - px(Self::CAPTION * space);
        width.min(height).max(px(Self::LEAST * space))
    }
}

impl InteractiveElement for Viewer {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl StatefulInteractiveElement for Viewer {}

impl RenderOnce for Viewer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = Look::of(window, cx);
        let p = look.palette;
        let viewport = window.viewport_size();
        let frame = match self.aspect {
            Some(aspect) => {
                let frame = Self::frame(viewport, aspect, &look);
                match self.widest {
                    Some(widest) if widest < frame.width => size(widest, widest / aspect),
                    _ => frame,
                }
            }
            None => {
                let side = Self::side(viewport, &look);
                size(side, side)
            }
        };
        // A tall picture's caption keeps room for its words.
        let caption = frame.width.max(px(Self::LEAST).min(viewport.width));
        let line = |text: SharedString, role: TypeRole, color: Hsla| {
            div()
                .w_full()
                .text_center()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_role(role, &look)
                .text_color(color)
                .child(text)
        };
        // A dialog to a screen reader, named by its record.
        super::accessible(self.base, gpui::Role::Dialog, Some(self.title.clone()))
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(look.space(Space::L))
            .occlude()
            .cursor_pointer()
            // Pictures are looked at one after another, and the page behind
            // is left out of it.
            .child(super::Veil::new(look.veil(if self.aspect.is_some() {
                0.95
            } else {
                0.85
            })))
            .child({
                let picture = div()
                    .relative()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(look.space(Space::L))
                    .child(Cover::sized(self.art, frame))
                    .child(
                        div()
                            .w(caption)
                            .flex()
                            .flex_col()
                            .gap(look.spaced(3.0))
                            .child(line(self.title, TypeRole::TitleSmall, p.strong.hsla()))
                            .children(self.detail.map(|d| line(d, TypeRole::Meta, p.muted.hsla())))
                            .children(self.foot.map(|f| div().flex().justify_center().child(f))),
                    );
                match self.from {
                    Some(from) => super::ZoomIn::new(from, picture).into_any_element(),
                    None => picture.into_any_element(),
                }
            })
            .when_some(self.sides, |d, (before, after)| {
                let edge = || div().absolute().top_0().bottom_0().flex().items_center();
                let inset = look.space(Space::S);
                d.child(edge().left(inset).child(before))
                    .child(edge().right(inset).child(after))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    /// The largest square the margins and caption leave, never below the
    /// least: a wide window is bound by its height, a tiny one by the floor.
    #[test]
    fn the_cover_fills_what_the_window_leaves() {
        let wide = Viewer::fit(size(px(1600.), px(900.)), 1.0);
        assert_eq!(wide, px(900. - 96. - 76.));
        let tall = Viewer::fit(size(px(700.), px(1200.)), 1.0);
        assert_eq!(tall, px(700. - 96.));
        let photo = Viewer::fit_shape(size(px(1600.), px(900.)), 1.5, 48.0, 1.0);
        assert_eq!(photo, size(px(728. * 1.5), px(728.)));
        let panorama = Viewer::fit_shape(size(px(400.), px(800.)), 4.0, 0.0, 1.0);
        assert_eq!(panorama, size(px(400.), px(100.)));
        let tiny = Viewer::fit(size(px(200.), px(200.)), 1.0);
        assert_eq!(tiny, px(320.));
    }
}
