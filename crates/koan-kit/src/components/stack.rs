//! A navigation stack's motion: a page pushed coming in from the trailing
//! edge over the one it left, and going back by the bar's button or by the
//! swipe from the leading edge, the page following the finger and the page
//! under showing a third of its way behind and dimmed, as UIKit's
//! navigation does. The stack knows nothing of what its pages are: its owner
//! keeps the history and draws the pages, and implements `Stacked` for the
//! two moments the stack hands back, the step back once the page in front
//! has gone and a push come to rest.
//!
//! ```ignore
//! impl Stacked for Shell {
//!     fn page_stack(&mut self) -> &mut PageStack { &mut self.stack }
//!     fn can_go_back(&self, _: &App) -> bool { self.history.len() > 1 }
//!     fn went_back(&mut self, cx: &mut Context<Self>) { self.history.pop(); cx.notify(); }
//! }
//!
//! // Forward: navigate, then let the new page come in.
//! self.history.push(page);
//! PageStack::enter(self, cx);
//!
//! // Drawing: the page in front, and the one under while the push moves.
//! let under = self.stack.shows_under().then(|| self.draw(previous));
//! div()
//!     .on_back_gesture(cx.listener(|this, event, window, cx| {
//!         PageStack::gesture(this, event, window, cx)
//!     }))
//!     .child(self.stack.draw(front, under, &look))
//! ```

use std::time::Duration;

use gpui::prelude::*;
use gpui::{AnyElement, App, BackGestureEvent, BackGesturePhase, Context, Task, Window, div};

use super::{Divider, Push, Speed};
use crate::theme::Look;

/// What a stack's owner answers: where its history stands, and what to do
/// when the stack's motion comes to rest.
pub trait Stacked: Sized + 'static {
    /// The stack its pages move by.
    fn page_stack(&mut self) -> &mut PageStack;

    /// Whether there is a page under the one in front to go back to.
    fn can_go_back(&self, cx: &App) -> bool;

    /// The step back in the owner's history, once the page in front has
    /// gone (or at once, where nothing moves).
    fn went_back(&mut self, cx: &mut Context<Self>);

    /// A page pushed has come to rest over the one it left, which can be let
    /// go of.
    fn arrived(&mut self, _cx: &mut Context<Self>) {}
}

/// A navigation stack's motion: the push's progress (0 the page in front in
/// place, 1 gone off the trailing edge), whether the page under is drawn,
/// and the settle under way.
#[derive(Default)]
pub struct PageStack {
    push: Push,
    /// The page under is drawn, while a swipe or a settle moves the push.
    pushing: bool,
    /// A finger has the page.
    swiping: bool,
    speed: Speed,
    /// A push let go, easing the rest of the way: lands when it fires.
    settle: Option<Task<()>>,
    /// The settle under way ends with a step back.
    backing: bool,
}

impl PageStack {
    /// A stack at rest, the page in front in place.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the page under the one in front is to be drawn: while a
    /// finger or a settle moves the page in front.
    pub fn shows_under(&self) -> bool {
        self.pushing
    }

    /// Whether a push, a back or a swipe let go is still moving.
    pub fn settling(&self) -> bool {
        self.settle.is_some()
    }

    /// Whether a finger has the page in front.
    pub fn swiping(&self) -> bool {
        self.swiping
    }

    /// A page just pushed comes in from the trailing edge over the one it
    /// left. Call it once the owner's history has moved forward. Nothing
    /// moves under Reduce Motion, or while the stack is already moving.
    pub fn enter<T: Stacked>(this: &mut T, cx: &mut Context<T>) {
        let stack = this.page_stack();
        if stack.pushing || !Push::moves(cx) {
            return;
        }
        stack.pushing = true;
        let length = stack.push.enter(cx);
        Self::land(this, length, false, cx);
        cx.notify();
    }

    /// Back, as the bar's button asks: the page in front slides away and
    /// the owner steps back as it goes. Where nothing moves the owner steps
    /// back at once. Whether there was anywhere to go.
    pub fn back<T: Stacked>(this: &mut T, cx: &mut Context<T>) -> bool {
        if !this.can_go_back(cx) || this.page_stack().settle.is_some() {
            return false;
        }
        if !Push::moves(cx) {
            this.went_back(cx);
            return true;
        }
        let stack = this.page_stack();
        stack.swiping = false;
        stack.pushing = true;
        stack.push.follow(0.0);
        let length = stack.push.settle(1.0, cx);
        Self::land(this, length, true, cx);
        cx.notify();
        true
    }

    /// The motion under way lands now: a back steps back at once, a push
    /// comes to rest. For a move that cannot wait, such as another tab
    /// chosen while a back slides, which the timer would otherwise land in
    /// whichever tab shows by then.
    pub fn finish<T: Stacked>(this: &mut T, cx: &mut Context<T>) {
        let stack = this.page_stack();
        if stack.settle.take().is_none() {
            return;
        }
        stack.pushing = false;
        stack.push.follow(0.0);
        if std::mem::take(&mut stack.backing) {
            this.went_back(cx);
        } else {
            this.arrived(cx);
        }
        cx.notify();
    }

    /// The swipe back from the leading edge: the page in front follows the
    /// finger one to one, and once the platform says the swipe went far
    /// enough (half the width, or a flick) it carries on away at the
    /// finger's speed and the owner steps back; otherwise it springs back.
    /// Hand it every `BackGestureEvent` the stage hears.
    pub fn gesture<T: Stacked>(
        this: &mut T,
        event: &BackGestureEvent,
        _window: &mut Window,
        cx: &mut Context<T>,
    ) {
        match event.phase {
            // A swipe the platform offers can still go to another gesture, a
            // scroll, and is then never heard of again: it is one once it
            // moves.
            BackGesturePhase::Started => {}
            BackGesturePhase::Progressed => {
                if !this.can_go_back(cx) {
                    return;
                }
                let stack = this.page_stack();
                stack.settle = None;
                if stack.swiping {
                    stack.speed.step(event.progress - stack.push.at());
                } else {
                    stack.speed = Speed::new();
                }
                // The finger writes the push's progress and nothing is
                // drawn; only the page under coming and going is laid out.
                stack.push.follow(event.progress);
                if !stack.swiping || !stack.pushing {
                    stack.swiping = true;
                    stack.pushing = true;
                    cx.notify();
                }
            }
            BackGesturePhase::Committed | BackGesturePhase::Cancelled => {
                let stack = this.page_stack();
                if !stack.swiping {
                    return;
                }
                stack.swiping = false;
                let back = matches!(event.phase, BackGesturePhase::Committed);
                // On from the finger's speed, whichever way it goes.
                stack.speed.step(event.progress - stack.push.at());
                let length =
                    stack
                        .push
                        .release(if back { 1.0 } else { 0.0 }, stack.speed.get(), cx);
                Self::land(this, length, back, cx);
            }
        }
    }

    /// The push lands `after` from now: the owner steps back once the page
    /// has gone, or hears the page in front is back in place. The one frame
    /// drawn is the layout changing.
    fn land<T: Stacked>(this: &mut T, after: Duration, back: bool, cx: &mut Context<T>) {
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(after).await;
            this.update(cx, |this, cx| {
                let stack = this.page_stack();
                stack.settle = None;
                stack.pushing = false;
                stack.backing = false;
                if back {
                    this.went_back(cx);
                } else {
                    this.arrived(cx);
                }
                cx.notify();
            })
            .ok();
        });
        let stack = this.page_stack();
        stack.backing = back;
        stack.settle = Some(task);
    }

    /// The stage: `front` alone at rest, and while the push moves, `under`
    /// beneath it, a third of its way behind and dimmed, the page in front
    /// edged by a hairline. Both are layers the GPU moves by the push's
    /// progress, so no frame is drawn while the finger moves. The pages
    /// stand over the window's ground: the page going sits over the
    /// uncovered strip alone, so the two never overlap and neither needs a
    /// ground of its own.
    pub fn draw(
        &self,
        front: impl IntoElement,
        under: Option<AnyElement>,
        look: &Look,
    ) -> impl IntoElement {
        let stage = div().relative().size_full();
        match under.filter(|_| self.pushing) {
            None => stage.child(front),
            Some(under) => stage
                .child(self.push.under(
                    div().absolute().inset_0().child(under),
                    look.veil(0.25),
                    !look.opaque,
                ))
                .child(
                    self.push.front(
                        div()
                            .absolute()
                            .inset_0()
                            .child(front)
                            // Over the page, taking no room: the page stands
                            // where it will land.
                            .child(Divider::vertical().absolute().left_0().top_0().bottom_0()),
                    ),
                ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui::{Point, Render, TestAppContext};

    #[derive(Default)]
    struct Shell {
        stack: PageStack,
        backs: usize,
    }

    impl Stacked for Shell {
        fn page_stack(&mut self) -> &mut PageStack {
            &mut self.stack
        }

        fn can_go_back(&self, _: &App) -> bool {
            true
        }

        fn went_back(&mut self, _: &mut Context<Self>) {
            self.backs += 1;
        }
    }

    impl Render for Shell {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    #[gpui::test]
    fn a_swipe_that_never_moves_leaves_the_page_at_rest(cx: &mut TestAppContext) {
        cx.update(crate::theme::init);
        let (shell, ref mut cx) = cx.add_window_view(|_, _| Shell::default());
        let mut swipe = |phase, progress| {
            let event = BackGestureEvent {
                phase,
                start_position: Point::default(),
                progress,
            };
            shell.update_in(cx, |shell, window, cx| {
                PageStack::gesture(shell, &event, window, cx);
                (shell.stack.shows_under(), shell.stack.swiping())
            })
        };
        // Offered, and then taken by a scroll: nothing more is heard.
        assert_eq!(swipe(BackGesturePhase::Started, 0.0), (false, false));
        assert_eq!(swipe(BackGesturePhase::Progressed, 0.1), (true, true));
        assert_eq!(swipe(BackGesturePhase::Committed, 0.6), (true, false));
        cx.advance_clock(Duration::from_secs(1));
        cx.run_until_parked_with_frame();
        shell.update(cx, |shell, _| {
            assert_eq!((shell.stack.shows_under(), shell.backs), (false, 1));
        });
    }
}
