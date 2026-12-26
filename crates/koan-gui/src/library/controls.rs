//! The library page's controls in the window's toolbar: its filter field,
//! then filters, sort, a new deal and select (a record's or an artist's page
//! has select, and an artist's the choice of tiles or a list), as the Mac's toolbar carries
//! them. The shell draws the slot in the toolbar's trailing items; the page
//! on screen fills it, and its controls redraw whenever the page does.

use std::rc::Rc;

use koan_kit::app::*;

type Build = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

#[derive(Default)]
pub struct ControlsSlot {
    build: Option<Build>,
    _page: Option<Subscription>,
    _browse: Option<Subscription>,
}

impl ControlsSlot {
    /// The controls of `page`, as its `controls` draws them.
    pub fn show<V: 'static>(
        &mut self,
        page: &Entity<V>,
        controls: fn(&mut V, &mut Window, &mut Context<V>) -> AnyElement,
        cx: &mut Context<Self>,
    ) {
        let weak = page.downgrade();
        self.build = Some(Rc::new(move |window, cx| {
            weak.update(cx, |page, cx| controls(page, window, cx))
                .unwrap_or_else(|_| div().into_any_element())
        }));
        self._page = Some(cx.observe(page, |_, _, cx| cx.notify()));
        self._browse = None;
        cx.notify();
    }

    /// The controls of `page`, redrawn only when what they show moves:
    /// what `shown` reads of the page, as whether it is picking, and the browse state their filter
    /// and sort buttons read, when they have any. A page notifies for every
    /// sleeve that lands while it scrolls, which leaves its controls as they
    /// were.
    pub fn show_keyed<V: 'static, K: PartialEq + 'static>(
        &mut self,
        page: &Entity<V>,
        controls: fn(&mut V, &mut Window, &mut Context<V>) -> AnyElement,
        shown: fn(&V) -> K,
        browse: Option<&Entity<super::browse::Browse>>,
        cx: &mut Context<Self>,
    ) {
        let weak = page.downgrade();
        self.build = Some(Rc::new(move |window, cx| {
            weak.update(cx, |page, cx| controls(page, window, cx))
                .unwrap_or_else(|_| div().into_any_element())
        }));
        let mut was = shown(page.read(cx));
        self._page = Some(cx.observe(page, move |_, page, cx| {
            let now = shown(page.read(cx));
            if now != was {
                was = now;
                cx.notify();
            }
        }));
        self._browse = browse.map(|browse| cx.observe(browse, |_, _, cx| cx.notify()));
        cx.notify();
    }

    /// Whether a page's controls are in the slot.
    pub fn shows(&self) -> bool {
        self.build.is_some()
    }

    /// A page with no controls of its own.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        if self.build.take().is_some() {
            self._page = None;
            self._browse = None;
            cx.notify();
        }
    }
}

impl Render for ControlsSlot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let controls = self.build.clone().map(|build| build(window, cx));
        // `min_w_0`, so a filter field among the controls can give up its
        // width in a narrow toolbar (koan-kit's `ToolbarGroup`).
        div().flex().items_center().min_w_0().children(controls)
    }
}
