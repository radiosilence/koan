//! The header over a page: clear while the page is at its top, and blurring
//! what runs under it as the page scrolls.

use gpui::prelude::*;
use gpui::{AnyElement, App, Edges, ElementId, Pixels, Window, div};

use super::insets::drawing_behind;
use super::{BarNotices, Frost, OnPicture, Toolbar, bar_probe, over_pages};

/// The header a shell draws over its page, after it in a `relative` parent
/// that both fill. It is clear with the page at its top, and its ground comes
/// in with the distance scrolled: a blur, or over a page with a `Masthead` what
/// that asks for, its buttons drawn to be read on the picture. The page leaves
/// it room (`bar_inset`) and scrolls under it (`ScrollArea::under_bar`).
///
/// ```ignore
/// div().relative().size_full().child(page).child(
///     BlurHeader::new("bar")
///         .toolbar(Toolbar::new().principal(ToolbarTitle::new("albums")))
///         .clear_of(system_insets(Clear::System, window)),
/// )
/// ```
#[derive(IntoElement)]
pub struct BlurHeader {
    id: ElementId,
    toolbar: Option<Toolbar>,
    notices: Option<AnyElement>,
    clear_of: Edges<Pixels>,
}

impl BlurHeader {
    /// A header with nothing in it: over a page with no toolbar, the ground of
    /// the status bar alone (`clear_of`).
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            toolbar: None,
            notices: None,
            clear_of: Edges::default(),
        }
    }

    /// Its buttons and title.
    pub fn toolbar(mut self, toolbar: Toolbar) -> Self {
        self.toolbar = Some(toolbar);
        self
    }

    /// What hangs under the toolbar, each of which may draw nothing: legible
    /// on any picture (`BarNotices`).
    pub fn notices(mut self, notices: impl IntoElement) -> Self {
        self.notices = Some(notices.into_any_element());
        self
    }

    /// Holds what is in it clear of the system's insets at the top and the
    /// sides, its ground filling them (`system_insets`).
    pub fn clear_of(mut self, insets: Edges<Pixels>) -> Self {
        self.clear_of = insets;
        self
    }
}

impl RenderOnce for BlurHeader {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // The page in front sets the room that every page leaves.
        let measured = !drawing_behind(window, cx);
        OnPicture::bar(
            over_pages(div().id(self.id), cx)
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .flex()
                .flex_col()
                .pt(self.clear_of.top)
                .pl(self.clear_of.left)
                .pr(self.clear_of.right)
                .child(Frost::bar())
                .when(measured, |d| d.child(bar_probe()))
                .children(self.toolbar.map(Toolbar::flush))
                .children(self.notices.map(BarNotices::new)),
        )
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;
    use gpui::{Context, Render, ScrollHandle, TestAppContext, point, px};

    use super::super::insets::bar_ground;
    use super::super::{
        Clear, CoverArt, Masthead, PageBehind, PageHeader, ScrollArea, Scrollbar, ToolbarMetrics,
        bar_inset, page_shown, system_insets,
    };
    use super::*;

    /// A page scrolled under its header, under a picture where it has one.
    struct Shell {
        scroll: ScrollHandle,
        picture: bool,
        toolbar: bool,
        behind: bool,
    }

    impl Render for Shell {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            page_shown("front", window, cx);
            let rows = div().h(px(4000.0));
            let page = if self.picture {
                let room = Masthead::room(window.viewport_size().width, window, cx);
                let masthead = Masthead::new("masthead", room, "open", "whose", |_, _, _| {})
                    .art(CoverArt::Colour(gpui::black()))
                    .header(PageHeader::data("Name"));
                div()
                    .size_full()
                    .child(
                        div()
                            .id("page")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .child(masthead)
                            .child(rows),
                    )
                    .child(Scrollbar::vertical(&self.scroll).under_bar().headed(true))
                    .into_any_element()
            } else {
                ScrollArea::new("page", rows)
                    .handle(&self.scroll)
                    .under_bar()
                    .into_any_element()
            };
            let insets = system_insets(Clear::System, window);
            let header = |id: &'static str| BlurHeader::new(id).clear_of(insets);
            let behind = self.behind.then(|| {
                let tall = header("under").notices(div().h(px(90.0)));
                PageBehind::new("behind", div().relative().size_full().child(tall))
            });
            div()
                .relative()
                .size_full()
                .children(behind)
                .child(page)
                .child(header("header").when(self.toolbar, |d| d.toolbar(Toolbar::new())))
        }
    }

    fn shell(cx: &mut TestAppContext, picture: bool, toolbar: bool) -> Vec<f32> {
        cx.update(crate::theme::init);
        let scroll = ScrollHandle::new();
        let (shell, ref mut cx) = cx.add_window_view(|_, _| Shell {
            scroll: scroll.clone(),
            picture,
            toolbar,
            behind: false,
        });
        [0.0, 7.0, 14.0, 2000.0, 0.0]
            .map(|by| {
                scroll.set_offset(point(px(0.0), px(-by)));
                shell.update(cx, |_, cx| cx.notify());
                cx.run_until_parked_with_frame();
                cx.run_until_parked_with_frame();
                cx.update(|window, cx| bar_ground(window, cx))
            })
            .to_vec()
    }

    #[gpui::test]
    fn it_is_clear_at_the_top_and_comes_in_with_the_scroll(cx: &mut TestAppContext) {
        assert_eq!(shell(cx, false, true), [0.0, 0.5, 1.0, 1.0, 0.0]);
    }

    #[gpui::test]
    fn over_a_picture_it_waits_for_the_pictures_foot(cx: &mut TestAppContext) {
        assert_eq!(shell(cx, true, true), [0.0, 0.0, 0.0, 1.0, 0.0]);
    }

    #[gpui::test]
    fn the_page_in_front_alone_sets_the_room(cx: &mut TestAppContext) {
        cx.update(crate::theme::init);
        let (shell, ref mut cx) = cx.add_window_view(|_, _| Shell {
            scroll: ScrollHandle::new(),
            picture: false,
            toolbar: true,
            behind: true,
        });
        cx.run_until_parked_with_frame();
        let room = |cx: &mut gpui::VisualTestContext| cx.update(|window, cx| bar_inset(window, cx));
        assert_eq!(room(cx), ToolbarMetrics::HEIGHT);
        // With no toolbar it is the status bar's height, which is none here.
        shell.update(cx, |shell, cx| {
            shell.toolbar = false;
            cx.notify();
        });
        cx.run_until_parked_with_frame();
        assert_eq!(room(cx), px(0.0));
    }
}
