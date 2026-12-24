//! A summary that opens onto what it stands for: details most readers pass
//! over, under a chevron that turns as they open.

use gpui::prelude::*;
use gpui::*;

use super::{accessible, child, ease, fade, focus, pointer, ring, track};
use crate::theme::{Icon, KoanIcon, KoanStyled, Look, Motion, Space, TypeRole};

/// A summary in `control` after a chevron, and a body drawn only while it is
/// open, set in past the chevron. It keeps whether it is open itself, under
/// its id.
#[derive(IntoElement)]
pub struct Disclosure {
    id: ElementId,
    summary: SharedString,
    open: bool,
    body: Vec<AnyElement>,
}

impl Disclosure {
    /// A closed one whose `summary`, a sentence or a name, keeps its case.
    pub fn new(id: impl Into<ElementId>, summary: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            summary: summary.into(),
            open: false,
            body: Vec::new(),
        }
    }

    /// Whether it starts open, until the person opens or closes it.
    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }
}

impl ParentElement for Disclosure {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.body.extend(elements);
    }
}

impl RenderOnce for Disclosure {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = Look::of(window, cx);
        let starts = self.open;
        let state = window.use_keyed_state(child(&self.id, "open"), cx, |_, _| starts);
        let open = *state.read(cx);
        let summary = child(&self.id, "summary");
        let handle = focus(&summary, window, cx);
        let hover = pointer(&child(&summary, "pointer"), window, cx);
        let hovered = hover.read(cx).hovered;
        let turned = ease(child(&self.id, "turn"), open, Motion::NORMAL, window, cx);
        let color = fade(
            child(&summary, "hover"),
            hovered,
            look.palette.ink.hsla(),
            look.palette.strong.hsla(),
            window,
            cx,
        );
        let glyph = px(crate::theme::icons::side(look.points(TypeRole::Control)));
        let gap = look.space(Space::Xs);
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                track(
                    accessible(
                        div().id(summary),
                        gpui::Role::Button,
                        Some(self.summary.clone()),
                    ),
                    &hover,
                )
                .aria_expanded(open)
                .relative()
                .flex()
                .items_center()
                .gap(gap)
                .min_h(look.target())
                .cursor_pointer()
                .track_focus(&handle)
                .text_role(TypeRole::Control, &look)
                .text_color(color)
                .child(
                    KoanIcon::new(Icon::Disclosure)
                        .role(TypeRole::Control)
                        .color(color)
                        .turned(turned * 0.25),
                )
                .child(div().min_w_0().child(self.summary))
                .children(ring(&handle, &look, window))
                .on_click(move |_, _, cx| {
                    state.update(cx, |open, cx| {
                        *open = !*open;
                        cx.notify();
                    })
                }),
            )
            .when(open, |d| {
                d.child(
                    div()
                        .pl(glyph + gap)
                        .pt(look.space(Space::Xs))
                        .pb(look.space(Space::S))
                        .children(self.body),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::components::testing::{click, node, press, stage};
    use core::prelude::v1::test;

    /// The body is there only while it is open, which a click and the keys
    /// both change.
    #[gpui::test]
    fn opens_and_closes_by_the_pointer_and_the_keys(cx: &mut TestAppContext) {
        let (_, ref mut cx) = stage(cx, |_, _| {
            vec![(
                "advanced",
                Disclosure::new("advanced", "advanced")
                    .child(div().debug_selector(|| "body".into()).child("more"))
                    .into_any_element(),
            )]
        });
        assert!(cx.debug_bounds("body").is_none());
        assert_eq!(node(cx, "advanced").1["expanded"], false);
        click(cx, "advanced");
        assert!(cx.debug_bounds("body").is_some());
        cx.update(|window, cx| window.focus_next(cx));
        press(cx, "enter");
        assert!(cx.debug_bounds("body").is_none());
    }
}
