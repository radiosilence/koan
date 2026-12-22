//! A picture across the top of a page, out to its edges and up under the
//! bar: whose page it is, before anything on it is read. It has no words of
//! its own and none are drawn over it; the page's header follows it.

use std::sync::Arc;

use gpui::prelude::*;
use gpui::*;

use super::{CoverArt, FadeIn, Tooltip, accessible, bar_inset};
use crate::theme::Look;

type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// A page's picture, `Masthead::room` large. Pressing it is the page's to
/// answer.
#[derive(IntoElement)]
pub struct Masthead {
    id: ElementId,
    room: Size<Pixels>,
    layers: Vec<CoverArt>,
    label: SharedString,
    tip: SharedString,
    on_click: Click,
}

impl Masthead {
    /// The room it takes on a page `width` wide in `window`: a share of the
    /// width, and never so much of the height that the page under it is out
    /// of sight.
    pub fn room(width: Pixels, window: &Window, cx: &App) -> Size<Pixels> {
        let share = if Look::of(window, cx).compact {
            0.7
        } else {
            0.36
        };
        let most = window.viewport_size().height * 0.45;
        size(width, (width * share).min(most).max(px(160.0)).round())
    }

    /// `label` is what a press does, and `tip` whose picture it is.
    pub fn new(
        id: impl Into<ElementId>,
        room: Size<Pixels>,
        label: impl Into<SharedString>,
        tip: impl Into<SharedString>,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            room,
            layers: Vec::new(),
            label: label.into(),
            tip: tip.into(),
            on_click: Box::new(on_click),
        }
    }

    /// The picture, over any given before it: the small rendition first, so
    /// it shows while the original is on its way. Nothing is drawn for one
    /// that has not landed.
    pub fn art(mut self, art: CoverArt) -> Self {
        self.layers.push(art);
        self
    }
}

/// How a picture of `aspect` covers `room`, the top `bar` of which is under
/// the page's bar: its size, and its place in it. What is cut goes from the
/// foot more than the head, where the faces are, and less again from the head
/// by what the bar hides of it.
fn covering(aspect: f32, room: Size<Pixels>, bar: Pixels) -> Bounds<Pixels> {
    let width = room.width.max(room.height * aspect);
    let height = width / aspect;
    let hidden = (height - (room.height - bar)) * 0.2;
    let cut = (hidden - bar).max(Pixels::ZERO);
    Bounds {
        origin: point((room.width - width) / 2.0, -cut),
        size: size(width, height),
    }
}

fn laid(image: Arc<RenderImage>, room: Size<Pixels>, bar: Pixels) -> Div {
    let pixels = image.size(0);
    let aspect = pixels.width.0.max(1) as f32 / pixels.height.0.max(1) as f32;
    let place = covering(aspect, room, bar);
    div().size_full().relative().child(
        img(ImageSource::Render(image))
            .absolute()
            .left(place.origin.x)
            .top(place.origin.y)
            .w(place.size.width)
            .h(place.size.height),
    )
}

impl RenderOnce for Masthead {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (room, tip) = (self.room, self.tip);
        let bar = bar_inset(window, cx);
        let ground = Look::of(window, cx).palette.surface.hsla();
        let layers = self.layers.into_iter().enumerate().filter_map(|(ix, art)| {
            Some(match art {
                CoverArt::Image(image) => div()
                    .absolute()
                    .inset_0()
                    .child(FadeIn::new(("masthead", ix), laid(image, room, bar)).fill()),
                CoverArt::Colour(colour) => div().absolute().inset_0().bg(colour),
                CoverArt::Loading | CoverArt::Missing => return None,
            })
        });
        accessible(div().id(self.id), Role::Button, Some(self.label))
            .relative()
            .w(room.width)
            .h(room.height)
            .overflow_hidden()
            .bg(ground)
            .cursor_pointer()
            .tooltip(move |window, cx| Tooltip::view(tip.clone(), window, cx))
            .children(layers)
            .on_click(self.on_click)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn a_picture_covers_its_room_and_keeps_its_head() {
        let room = size(px(900.0), px(300.0));
        let tall = covering(1.5, room, px(0.0));
        assert_eq!(tall.size, size(px(900.0), px(600.0)));
        assert_eq!(tall.origin, point(px(0.0), px(-60.0)));
        assert_eq!(covering(1.5, room, px(50.0)).origin.y, px(-20.0));
        assert_eq!(covering(3.0, room, px(50.0)).origin.y, px(0.0));
        let wide = covering(6.0, room, px(0.0));
        assert_eq!(wide.size, size(px(1800.0), px(300.0)));
        assert_eq!(wide.origin.x, px(-450.0));
    }
}
