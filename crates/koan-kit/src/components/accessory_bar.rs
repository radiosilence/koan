//! A bar over the foot of a touch window, above its tabs: something going
//! on that the person can reach from any page.

use std::rc::Rc;

use gpui::{
    AnyElement, App, ElementId, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce,
    ScrollEvent, ScrollSource, SharedString, StatefulInteractiveElement, Styled, TouchPhase,
    Window, div,
};

use super::{Glide, ProgressBar};
use crate::theme::{Look, Space};

/// How far a finger pushes the bar up before it opens.
const LIFT: f32 = 24.0;

/// What opening the bar runs.
type OnOpen = Rc<dyn Fn(&mut Window, &mut App)>;

/// A bar over a touch window's tabs, on the page's ground, laying out what
/// it is given in a row on the page's steps, centred down it, with an
/// optional progress line along its top edge, `AccessoryBar::height` tall.
/// A tap on the bar, or a finger pushing it up, calls `on_open`, which
/// opens what the bar stands for.
///
/// It holds no parts of its own: an app composes it, typically a picture,
/// `TwoLines` and a `ControlGroup`, whose presses stay the controls'.
#[derive(IntoElement)]
pub struct AccessoryBar {
    id: SharedString,
    children: Vec<AnyElement>,
    progress: Option<(f32, Option<Glide>)>,
    on_open: Option<OnOpen>,
}

impl AccessoryBar {
    /// The bar's height, as iOS draws a phone's bar over the tabs: 56
    /// points.
    pub fn height(look: &Look) -> Pixels {
        look.spaced(56.0)
    }

    /// The side of a picture leading the bar, such as a cover: 30 points.
    pub fn picture(look: &Look) -> Pixels {
        look.spaced(30.0)
    }

    /// An empty bar, its gestures kept under `id`.
    pub fn new(id: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            children: Vec::new(),
            progress: None,
            on_open: None,
        }
    }

    /// A line along the top, `share` of the way across (0 to 1), moved on
    /// the GPU between reports by `glide` when one is given.
    pub fn progress(mut self, share: f32, glide: Option<&Glide>) -> Self {
        self.progress = Some((share, glide.cloned()));
        self
    }

    /// What a tap on the bar, or a finger pushing it up, does. Without it
    /// the bar takes neither.
    pub fn on_open(mut self, on_open: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_open = Some(Rc::new(on_open));
        self
    }
}

impl ParentElement for AccessoryBar {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for AccessoryBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = Look::of(window, cx);
        let id = self.id;
        let progress = self.progress.map(|(share, glide)| {
            let line = ProgressBar::new(
                ElementId::Name(format!("{id}-progress").into()),
                Some(share),
            )
            .thin();
            let line = match &glide {
                Some(glide) => line.glide(glide),
                None => line,
            };
            div().absolute().top_0().left_0().right_0().child(line)
        });
        let mut bar = div()
            .id(ElementId::Name(id.clone()))
            .relative()
            .w_full()
            .h(Self::height(&look))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(look.space(Space::M))
            .pl(look.space(Space::L))
            .pr(look.space(Space::S))
            .bg(look.palette.bg.hsla())
            .children(progress)
            .children(self.children);
        if let Some(open) = self.on_open {
            let lift =
                window.use_keyed_state(ElementId::Name(format!("{id}-lift").into()), cx, |_, _| {
                    None::<Pixels>
                });
            let tapped = open.clone();
            bar = bar
                .on_click(move |_, window, cx| tapped(window, cx))
                .on_scroll(move |event: &ScrollEvent, window, cx| {
                    if event.source != ScrollSource::Touch {
                        return;
                    }
                    let dy = event
                        .delta
                        .pixel_delta(Pixels::from(16.), window.viewport_size())
                        .y;
                    // Every phase but a cancel carries movement: a flick
                    // that lifts before a frame has all of it in its lift.
                    let opened = lift.update(cx, |lift, _| {
                        let pushed = match event.touch_phase {
                            TouchPhase::Started => Some(dy),
                            TouchPhase::Moved | TouchPhase::Ended => lift.map(|was| was + dy),
                            TouchPhase::Cancelled => None,
                        };
                        let opens = pushed.is_some_and(|by| by < -Pixels::from(LIFT));
                        *lift = pushed.filter(|_| !opens && event.touch_phase != TouchPhase::Ended);
                        opens
                    });
                    if opened {
                        // The rest of the swipe and its fling are spent on
                        // opening, so none of it scrolls or drags what opens.
                        window.end_touch_scroll();
                        open(window, cx);
                    }
                    cx.stop_propagation();
                });
        }
        bar
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui::{Context, Render, ScrollDelta, TestAppContext, point, px};

    use super::*;

    struct Foot(Rc<Cell<u32>>);

    impl Render for Foot {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let opened = self.0.clone();
            AccessoryBar::new("bar").on_open(move |_, _| opened.set(opened.get() + 1))
        }
    }

    /// Pushed up past `LIFT` the bar opens once, whichever step of the
    /// finger's carries it there; a touch the system takes away opens
    /// nothing.
    #[gpui::test]
    fn a_push_up_opens_whichever_step_carries_it(cx: &mut TestAppContext) {
        use TouchPhase::{Cancelled, Ended, Moved, Started};
        cx.update(|cx| {
            crate::theme::init(cx);
            crate::theme::KoanTheme::set_touch(true, cx);
        });
        let opened = Rc::new(Cell::new(0));
        let foot = Foot(opened.clone());
        let (_, ref mut cx) = cx.add_window_view(|_, _| foot);
        for (steps, opens) in [
            (&[(Started, 0.), (Moved, -30.), (Ended, 0.)][..], 1),
            (
                &[(Started, 0.), (Moved, -30.), (Moved, -30.), (Ended, -9.)],
                1,
            ),
            (&[(Started, 0.), (Ended, -30.)], 1),
            (&[(Started, -30.), (Ended, 0.)], 1),
            (&[(Started, 0.), (Moved, -20.), (Ended, -10.)], 1),
            (&[(Started, 0.), (Moved, -10.), (Ended, -5.)], 0),
            (&[(Started, 0.), (Moved, -20.), (Cancelled, -10.)], 0),
            (&[(Started, 0.), (Ended, 30.)], 0),
        ] {
            opened.set(0);
            for (touch_phase, dy) in steps {
                cx.simulate_event(ScrollEvent {
                    position: point(px(100.), px(20.)),
                    delta: ScrollDelta::Pixels(point(px(0.), px(*dy))),
                    touch_phase: *touch_phase,
                    source: ScrollSource::Touch,
                    ..Default::default()
                });
            }
            assert_eq!(opened.get(), opens, "{steps:?}");
        }
    }
}
