//! A page that scrolls, with the kōan scrollbar over its edge: shown while
//! it scrolls and while the pointer is over that edge, draggable, taking no
//! width from what scrolls (`Scrollbar`); a list keeps its own handle and
//! lays a `Scrollbar` over itself the same way.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use super::Scrollbar;
use gpui::prelude::FluentBuilder;
use gpui::*;

use super::child;
use super::row_list::{Held, step};

thread_local! {
    /// The field and keyboard height an area has scrolled for, so an area
    /// around it leaves them be.
    static TAKEN: std::cell::RefCell<Option<(FocusHandle, u32)>> =
        const { std::cell::RefCell::new(None) };
}

/// A page that scrolls, with the kōan scrollbar over its edge.
#[derive(IntoElement)]
pub struct ScrollArea {
    id: ElementId,
    content: Content,
    reveal: Option<usize>,
    follow: Option<super::CursorSpot>,
    shrinks: bool,
    under_bar: bool,
    under_foot: bool,
    gives: bool,
    under_drag: bool,
    handle: Option<ScrollHandle>,
}

/// The scrolling column, laid out flex-none when spacers stand around it.
type Column = Box<dyn FnOnce(bool) -> AnyElement>;

enum Content {
    Column(Column),
    Items(Vec<AnyElement>),
}

impl ScrollArea {
    /// `content` is the column that scrolls, styled as the page needs.
    pub fn new(id: impl Into<ElementId>, content: impl IntoElement + Styled + 'static) -> Self {
        let column: Column = Box::new(move |spaced| {
            if spaced {
                content.flex_none().into_any_element()
            } else {
                content.into_any_element()
            }
        });
        Self {
            id: id.into(),
            content: Content::Column(column),
            reveal: None,
            follow: None,
            shrinks: false,
            under_bar: false,
            under_foot: false,
            gives: false,
            under_drag: false,
            handle: None,
        }
    }

    /// A column of items, one under another, any of which `reveal` can
    /// scroll into view: a list the arrow keys move through.
    pub fn items(id: impl Into<ElementId>, items: Vec<AnyElement>) -> Self {
        Self {
            id: id.into(),
            content: Content::Items(items),
            reveal: None,
            follow: None,
            shrinks: false,
            under_bar: false,
            under_foot: false,
            gives: false,
            under_drag: false,
            handle: None,
        }
    }

    /// In a flex column whose height is only capped (a panel with a
    /// `max_h`): takes the room the column has left rather than its
    /// content's height, so it scrolls within the cap instead of being
    /// clipped by it.
    pub fn shrinks(mut self) -> Self {
        self.shrinks = true;
        self
    }

    /// A page that scrolls under a phone's bar and its foot: its content
    /// starts the bar's height down (`bar_inset`) and ends the foot's height
    /// up from the end of the scroll (`foot_inset`), so at either end
    /// nothing is under them, and passes under both as it scrolls. Not for a
    /// sheet, a menu or a panel, which neither is ever over.
    pub fn under_bar(mut self) -> Self {
        self.under_bar = true;
        self.under_foot = true;
        self
    }

    /// The body of a page whose header holds it clear of the bar: it passes
    /// under the phone's foot alone (`foot_inset`).
    pub fn under_foot(mut self) -> Self {
        self.under_foot = true;
        self
    }

    /// Its ends give under a finger or a trackpad (`Giving`): for a sheet, a
    /// menu or a panel. A page's give with the whole page (`Elastic`).
    pub fn gives(mut self) -> Self {
        self.gives = true;
        self
    }

    /// While anything dragged is held near its top or foot, or past them, it
    /// scrolls a step a frame, faster the nearer the edge, until the drag moves
    /// away or ends: for a column of places to drop on, some off screen.
    pub fn scrolls_under_drag(mut self) -> Self {
        self.under_drag = true;
        self
    }

    /// Scrolled through the owner's handle, which reads how far it is
    /// scrolled: a page folding its header as its body scrolls.
    pub fn handle(mut self, handle: &ScrollHandle) -> Self {
        self.handle = Some(handle.clone());
        self
    }

    /// Scrolls item `ix` into view when it changes, and leaves the scroll
    /// to the pointer otherwise.
    pub fn reveal(mut self, ix: Option<usize>) -> Self {
        self.reveal = ix;
        self
    }

    /// Brings a keyboard cursor into view each time the keys move it,
    /// wherever it is laid out inside the content (a pill in a flow, a tile
    /// in a row), the same item again included; the pointer's scrolling is
    /// left alone otherwise.
    pub fn follow(mut self, spot: &super::CursorSpot) -> Self {
        self.follow = Some(spot.clone());
        self
    }
}

/// A drag has moved to `at` in the window `handle`'s area is in. What stands
/// above or below the area is past its edge.
fn dragged(
    held: &Rc<RefCell<Held>>,
    handle: &ScrollHandle,
    at: Point<Pixels>,
    window: &Window,
    cx: &App,
) {
    let area = handle.bounds();
    let column = Bounds::from_corners(
        point(area.left(), Pixels::ZERO),
        point(area.right(), window.viewport_size().height),
    );
    let mut state = held.borrow_mut();
    state.moved(at, column, area);
    if state.stepping || state.speed(area) == 0.0 {
        return;
    }
    state.stepping = true;
    drop(state);
    let began = cx.background_executor().now();
    step_next_frame(held.clone(), handle.clone(), None, began, window);
}

/// The next step of a scroll under a drag. `from` is where the content stood
/// before the last step. Once drawn where that put it, it is told of the drag
/// again: a finger held still sends no moves, and something else is under it.
fn step_next_frame(
    held: Rc<RefCell<Held>>,
    handle: ScrollHandle,
    from: Option<Pixels>,
    last: Instant,
    window: &Window,
) {
    window.on_next_frame(move |window, cx| {
        let (at, drawn) = {
            let held = held.borrow();
            (held.at(), held.drawn)
        };
        if from.is_some() && drawn && cx.has_active_drag() {
            let again = MouseMoveEvent {
                position: at,
                pressed_button: Some(MouseButton::Left),
                modifiers: window.modifiers(),
            };
            window.dispatch_event(PlatformInput::MouseMove(again), cx);
        }
        let mut state = held.borrow_mut();
        state.stepping = false;
        let speed = state.speed(handle.bounds());
        let stands = handle.offset();
        if !cx.has_active_drag() || !drawn || speed == 0.0 || from == Some(stands.y) {
            return;
        }
        let now = cx.background_executor().now();
        let end = -handle.max_offset().y;
        let y = (stands.y - step(speed, last, now)).clamp(end, Pixels::ZERO);
        handle.set_offset(point(stands.x, y));
        (state.stepping, state.drawn) = (true, false);
        if let Some(view) = state.view {
            cx.notify(view);
        }
        drop(state);
        step_next_frame(held, handle, Some(stands.y), now, window);
    });
}

impl RenderOnce for ScrollArea {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handle = match self.handle.clone() {
            Some(handle) => handle,
            None => window
                .use_keyed_state(child(&self.id, "scroll"), cx, |_, _| ScrollHandle::new())
                .read(cx)
                .clone(),
        };
        let giving = self.gives.then(|| child(&self.id, "gives"));
        let revealed = window.use_keyed_state(child(&self.id, "revealed"), cx, |_, _| None);
        if *revealed.read(cx) != self.reveal {
            revealed.update(cx, |r, _| *r = self.reveal);
            if let Some(ix) = self.reveal {
                handle.scroll_to_item(ix);
            }
        }
        let followed = self.follow.is_some().then(|| {
            window
                .use_keyed_state(child(&self.id, "followed"), cx, |_, _| 0u64)
                .clone()
        });
        let typing = window
            .use_keyed_state(child(&self.id, "typing"), cx, |_, _| None)
            .clone();
        // The content's last part of the way clear of the keyboard, moved by
        // the GPU on the keyboard's own curve, so the jump below is not seen.
        let clearing = window
            .use_keyed_state(child(&self.id, "clearing"), cx, |_, _| {
                let animated = super::Animated::new();
                super::layer::standing(&animated);
                animated
            })
            .read(cx)
            .clone();
        let clear_moves = super::SHADED && crate::theme::KoanTheme::motion_allowed(cx);
        let cleared = clearing.clone();
        let under_bar = if self.under_bar {
            super::bar_inset(window, cx)
        } else {
            Pixels::ZERO
        };
        let under_foot = if self.under_foot {
            super::foot_inset(window, cx)
        } else {
            Pixels::ZERO
        };
        let under_drag = self.under_drag.then(|| {
            let held = window
                .use_keyed_state(child(&self.id, "held"), cx, |_, _| {
                    Rc::new(RefCell::new(Held::default()))
                })
                .read(cx)
                .clone();
            held.borrow_mut()
                .draws((under_bar, under_foot), window.current_view(), cx);
            let handle = handle.clone();
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture && cx.has_active_drag() {
                            dragged(&held, &handle, event.position, window, cx);
                        }
                    })
                },
            )
            .absolute()
            .size_full()
        });
        // The room for the bar and the foot is inside what scrolls, so the
        // content passes under them rather than being clipped at their edges.
        let spaced = under_bar > Pixels::ZERO || under_foot > Pixels::ZERO;
        let spacer = |height: Pixels| (height > Pixels::ZERO).then(|| div().flex_none().h(height));
        let scrolled = div()
            .id(self.id)
            .size_full()
            .when(self.shrinks, |d| d.flex_1().min_h_0())
            .overflow_y_scroll()
            .track_scroll(&handle);
        // After the content, so its cursor has been laid out this frame.
        let follow = self.follow.zip(followed).map(|(spot, followed)| {
            let handle = handle.clone();
            canvas(
                move |area, window, cx| {
                    let (moves, Some(at)) = (spot.moves(), spot.bounds()) else {
                        return;
                    };
                    if *followed.read(cx) == moves {
                        return;
                    }
                    followed.update(cx, |f, _| *f = moves);
                    let offset = handle.offset();
                    // Clear of the bar and the foot the content scrolls under.
                    let top = area.top() + under_bar;
                    let bottom = area.bottom() - under_foot;
                    let by = if at.top() < top {
                        top - at.top()
                    } else if at.bottom() > bottom {
                        bottom - at.bottom()
                    } else {
                        return;
                    };
                    handle.set_offset(point(offset.x, offset.y + by));
                    window.refresh();
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full()
        });
        let scrolling = handle.clone();
        let clear_of_keyboard = canvas(
            move |area, window, cx| {
                let keyboard = window.insets().ime.bottom;
                // The keyboard gone: the next time it comes up is a new one.
                if keyboard <= Pixels::ZERO {
                    if typing.read(cx).is_some() {
                        typing.update(cx, |t, _| *t = None);
                    }
                    TAKEN.with_borrow_mut(|taken| *taken = None);
                    return;
                }
                let Some(super::field::Typing {
                    focus,
                    bounds: field,
                    clip,
                }) = super::field::typing_in()
                else {
                    return;
                };
                // Once for each field and each height the keyboard takes,
                // so a scroll by hand afterwards is left alone; and only by
                // the area the field is drawn in, whose clip holds it, not
                // a page's under a sheet. Of nested areas the inner one,
                // whose canvas comes first, takes it.
                let asked = Some((focus.clone(), f32::from(keyboard).to_bits()));
                let inside = |b: Bounds<Pixels>| {
                    b.left() >= area.left() - px(1.)
                        && b.right() <= area.right() + px(1.)
                        && b.top() >= area.top() - px(1.)
                        && b.bottom() <= area.bottom() + px(1.)
                };
                if !focus.is_focused(window)
                    || *typing.read(cx) == asked
                    || !inside(clip)
                    || field.top() < area.top()
                    || TAKEN.with_borrow(|taken| *taken == asked)
                {
                    return;
                }
                typing.update(cx, |t, _| *t = asked.clone());
                TAKEN.with_borrow_mut(|taken| *taken = asked);
                let margin = px(16.);
                let clear = (window.viewport_size().height - keyboard).min(area.bottom()) - margin;
                if field.bottom() <= clear {
                    return;
                }
                let by = (field.bottom() - clear).min(field.top() - area.top());
                let offset = scrolling.offset();
                scrolling.set_offset(point(offset.x, offset.y - by));
                if clear_moves {
                    let device = f32::from(by) * window.scale_factor();
                    cleared.segment(
                        2,
                        device,
                        0.0,
                        super::Animated::now(),
                        std::time::Duration::from_millis(250),
                        super::Ease::Bezier(0.17, 0.59, 0.4, 0.77),
                        super::Repeat::Once,
                    );
                }
                window.refresh();
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        div()
            .relative()
            .size_full()
            .when(self.shrinks, |d| d.flex_1().min_h_0().flex().flex_col())
            .child({
                let area = match self.content {
                    Content::Column(column) if !spaced => scrolled.child(column(false)),
                    Content::Column(column) => scrolled
                        .flex()
                        .flex_col()
                        .children(spacer(under_bar))
                        .child(column(true))
                        .children(spacer(under_foot)),
                    // Each item at its own height: a column taller than the
                    // view scrolls, and no item (an empty spacer least of all)
                    // is shrunk to fit.
                    Content::Items(items) => scrolled
                        .flex()
                        .flex_col()
                        .children(spacer(under_bar))
                        .children(items.into_iter().map(|item| div().flex_none().child(item)))
                        .children(spacer(under_foot)),
                };
                let area = match giving {
                    Some(id) => super::Giving::new(id, &handle, area).into_any_element(),
                    None => area.into_any_element(),
                };
                super::AnimatedLayer::new(&clearing, area)
            })
            .children(follow)
            .children(under_drag)
            .child(clear_of_keyboard)
            .child(
                Scrollbar::vertical(&handle)
                    .when(self.under_bar, Scrollbar::under_bar)
                    .when(self.under_foot, Scrollbar::under_foot),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::testing::frame;
    use core::prelude::v1::test;

    struct Lifted;

    impl Render for Lifted {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    const PLACES: usize = 200;
    const TALL: f32 = 20.;

    /// A column of places, each of which can be dragged and dropped on.
    struct Column {
        handle: ScrollHandle,
        dropped: Option<usize>,
        /// How many times the drag was told to have moved.
        told: usize,
    }

    impl Render for Column {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let places = (0..PLACES).map(|ix| {
                div()
                    .id(ix)
                    .h(px(TALL))
                    .w_full()
                    .flex_none()
                    .on_drag(Lifted, |_, _, _, cx| cx.new(|_| Lifted))
                    .on_drop(cx.listener(move |this, _: &Lifted, _, _| this.dropped = Some(ix)))
            });
            div()
                .size_full()
                .on_drag_move::<Lifted>(cx.listener(|this, _, _, _| this.told += 1))
                .child(
                    ScrollArea::new("places", div().flex().flex_col().children(places))
                        .handle(&self.handle)
                        .scrolls_under_drag(),
                )
        }
    }

    /// `count` of the display's frames; how many had been asked for.
    fn frames(count: usize, cx: &mut VisualTestContext) -> usize {
        (0..count)
            .filter(|_| frame(std::time::Duration::from_millis(16), cx))
            .count()
    }

    fn drag_to(y: Pixels, cx: &mut VisualTestContext) {
        cx.simulate_mouse_move(point(px(100.), y), MouseButton::Left, Modifiers::none());
        frames(1, cx);
    }

    /// The column, with its place at 200 points down picked up.
    fn lifted(cx: &mut TestAppContext) -> (Entity<Column>, VisualTestContext) {
        cx.update(crate::theme::init);
        let (column, mut cx) = cx.add_window_view(|_, _| Column {
            handle: ScrollHandle::new(),
            dropped: None,
            told: 0,
        });
        frames(2, &mut cx);
        let at = point(px(100.), px(190.));
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        drag_to(px(195.), &mut cx);
        drag_to(px(200.), &mut cx);
        assert!(cx.update(|_, cx| cx.has_active_drag()), "picked up");
        (column, cx)
    }

    fn scrolled(column: &Entity<Column>, cx: &mut VisualTestContext) -> Pixels {
        column.read_with(cx, |c, _| -c.handle.offset().y)
    }

    #[gpui::test]
    fn a_drag_held_at_the_foot_scrolls_to_the_places_below(cx: &mut TestAppContext) {
        let (column, ref mut cx) = lifted(cx);
        let foot = cx.update(|window, _| window.viewport_size().height);
        frames(3, cx);
        assert_eq!(frames(3, cx), 0, "nothing scrolls away from the ends");
        assert_eq!(scrolled(&column, cx), px(0.));

        let at = foot - px(5.);
        drag_to(at, cx);
        let told = column.read_with(cx, |c, _| c.told);
        frames(60, cx);
        let far = scrolled(&column, cx);
        assert!(far > px(400.), "{far:?}");
        assert!(
            column.read_with(cx, |c, _| c.told) > told + 30,
            "what is under a drag held still is told of it as it changes"
        );

        // Moved away it stops, and asks for no more frames.
        drag_to(px(200.), cx);
        frames(2, cx);
        let stopped = scrolled(&column, cx);
        assert_eq!(frames(5, cx), 0);
        assert_eq!(scrolled(&column, cx), stopped);

        cx.simulate_mouse_up(
            point(px(100.), px(200.)),
            MouseButton::Left,
            Modifiers::none(),
        );
        let under = (f32::from(stopped + px(200.)) / TALL) as usize;
        assert_eq!(column.read_with(cx, |c, _| c.dropped), Some(under));
    }

    #[gpui::test]
    fn a_drag_held_past_the_last_place_stops_there(cx: &mut TestAppContext) {
        let (column, ref mut cx) = lifted(cx);
        let foot = cx.update(|window, _| window.viewport_size().height);
        drag_to(foot - px(1.), cx);
        frames(600, cx);
        assert_eq!(frames(5, cx), 0, "still asking for frames at the end");
        let end = column.read_with(cx, |c, _| c.handle.max_offset().y);
        assert_eq!(scrolled(&column, cx), end);

        drag_to(px(1.), cx);
        frames(600, cx);
        assert_eq!(frames(5, cx), 0, "still asking for frames at the top");
        assert_eq!(scrolled(&column, cx), px(0.));
    }

    /// Let go while it scrolls, it stops with the drag.
    #[gpui::test]
    fn a_drop_ends_the_scroll(cx: &mut TestAppContext) {
        let (column, ref mut cx) = lifted(cx);
        let at = point(
            px(100.),
            cx.update(|window, _| window.viewport_size().height) - px(5.),
        );
        drag_to(at.y, cx);
        frames(20, cx);
        cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        frames(2, cx);
        let stopped = scrolled(&column, cx);
        assert!(stopped > px(0.));
        assert_eq!(frames(5, cx), 0);
        assert_eq!(scrolled(&column, cx), stopped);
    }
}
