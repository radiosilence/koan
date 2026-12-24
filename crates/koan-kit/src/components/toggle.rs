use std::sync::Arc;

use gpui::prelude::FluentBuilder;
use gpui::{
    App, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use super::{
    Answer, Answerer, Handler, accessible, answers_click, child, fade, focus, ring, toggled,
};
use crate::theme::{DISABLED_OPACITY, Icon, KoanIcon, KoanStyled, Look, Space, TypeRole, label};

/// A square box at the row's trailing edge, the label leading: a `muted`
/// outline off, filled with the accent and ticked in `bg` on.
#[derive(IntoElement)]
pub struct Toggle {
    id: ElementId,
    label: SharedString,
    checked: bool,
    disabled: bool,
    on_change: Option<Handler<bool>>,
}

impl Toggle {
    /// A row labelled `text`, an app word drawn lowercase, with its box ticked
    /// or not.
    pub fn new(id: impl Into<ElementId>, text: impl AsRef<str>, checked: bool) -> Self {
        Self {
            id: id.into(),
            label: label(text),
            checked,
            disabled: false,
            on_change: None,
        }
    }

    /// Dimmed and taking no press.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// What a press does, given the new state.
    pub fn on_change(mut self, handler: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Arc::new(handler));
        self
    }
}

/// The box's side.
const BOX: f32 = 14.0;

/// The kōan checkbox: a `muted` square that fills with the accent and draws
/// its tick in when checked, and erases it when not, however it was turned
/// (with icons hidden, a ring as it turns on). Toggles draw it, and so does
/// anything picked by ticking. `id` names its answers, so a control that
/// answers its own click starts them under the same id.
#[derive(IntoElement)]
pub struct CheckBox {
    id: ElementId,
    checked: bool,
}

impl CheckBox {
    /// A box, ticked or not.
    pub fn new(id: impl Into<ElementId>, checked: bool) -> Self {
        Self {
            id: id.into(),
            checked,
        }
    }
}

impl RenderOnce for CheckBox {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = Look::of(window, cx);
        let answers = Answerer::of(&self.id, window, cx);
        let accent = look.accent.hsla();
        // Its tick draws itself in, or erases, however it was turned:
        // a click, Settings read again, a shortcut. With icons hidden, a
        // ring as before.
        if look.icons {
            answers.follow(
                self.checked as u64,
                Answer::Tick(self.checked),
                accent,
                window,
                cx,
            );
        } else {
            follow_on(&answers, self.checked, accent, window, cx);
        }
        let tick_side = px(crate::theme::icons::side(BOX * 0.64));
        let drawing = answers.glyph_live(cx);
        let tick_drawn = answers.glyph_layer(tick_side, look.palette.bg.hsla(), None, window, cx);
        // Turned off, the box stays filled while its tick erases, then
        // fades: the tick is drawn in `bg`, so on a ground already fading
        // it would be gone before it was seen erasing.
        let lit = self.checked || drawing;
        let edge = fade(
            child(&self.id, "edge"),
            lit,
            look.palette.muted.hsla(),
            accent,
            window,
            cx,
        );
        let ground = fade(
            child(&self.id, "on"),
            lit,
            accent.opacity(0.0),
            accent,
            window,
            cx,
        );
        div()
            .relative()
            .flex_none()
            .size(px(BOX))
            .border(look.hairline)
            .border_color(edge)
            .child(
                div()
                    .absolute()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(ground)
                    .child(
                        div()
                            .relative()
                            .size(tick_side)
                            .when(self.checked && !drawing, |cell| {
                                cell.child(
                                    KoanIcon::new(Icon::Check)
                                        .points(BOX * 0.64)
                                        .color(look.palette.bg.hsla()),
                                )
                            })
                            .children(tick_drawn),
                    ),
            )
            .children(answers.layer(window, cx))
    }
}

impl RenderOnce for Toggle {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = Look::of(window, cx);
        let handle = focus(&self.id, window, cx);
        let answers = Answerer::of(&self.id, window, cx);
        let accent = look.accent.hsla();
        let icons = look.icons;
        let mut row = switch(div().id(self.id.clone()), self.label.clone(), self.checked)
            .aria_disabled(self.disabled)
            .relative()
            .flex()
            .items_center()
            .justify_between()
            .gap(look.space(Space::M))
            // The Mac toggle's hit height; the whole row takes the click.
            .min_h(look.spaced(24.0).max(look.target()))
            // A label longer than the row wraps, so the box stays on the
            // row's trailing edge.
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_role(TypeRole::Body, &look)
                    .text_color(look.palette.ink.hsla())
                    .child(self.label),
            )
            .child(CheckBox::new(self.id.clone(), self.checked));
        if self.disabled {
            row = row.opacity(DISABLED_OPACITY);
        } else if let Some(on_change) = self.on_change {
            let checked = self.checked;
            #[allow(clippy::arc_with_non_send_sync)] // handlers run on the main thread only
            let flip: Handler<gpui::ClickEvent> = Arc::new(move |_, window, cx| {
                if icons {
                    answers.start(Answer::Tick(!checked), accent, cx);
                } else if !checked {
                    answers.start(Answer::Ring, accent, cx);
                }
                cx.perform_haptic(gpui::HapticFeedback::Selection);
                on_change(&!checked, window, cx)
            });
            row = answers_click(row, flip.clone())
                .track_focus(&handle)
                .cursor_pointer()
                .on_click(move |event, window, cx| flip(event, window, cx));
        }
        row.children(ring(&handle, &look, window))
    }
}

/// One glyph that switches a single thing on and off: `ink` underlined in
/// the accent on, `muted` off. The glyph never changes with the state.
#[derive(IntoElement)]
pub struct IconToggle {
    id: ElementId,
    icon: Icon,
    label: SharedString,
    checked: bool,
    disabled: bool,
    on_change: Option<Handler<bool>>,
}

impl IconToggle {
    /// `text` names the toggle for its tooltip.
    pub fn new(id: impl Into<ElementId>, icon: Icon, text: impl AsRef<str>, checked: bool) -> Self {
        Self {
            id: id.into(),
            icon,
            label: label(text),
            checked,
            disabled: false,
            on_change: None,
        }
    }

    /// What a press does, given the new state.
    pub fn on_change(mut self, handler: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Arc::new(handler));
        self
    }

    /// Dimmed and deaf, for a toggle with nothing to act on.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl RenderOnce for IconToggle {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = Look::of(window, cx);
        let handle = focus(&self.id, window, cx);
        let answers = Answerer::of(&self.id, window, cx);
        follow_on(&answers, self.checked, look.accent.hsla(), window, cx);
        let color = fade(
            child(&self.id, "on"),
            self.checked,
            look.palette.muted.hsla(),
            look.palette.ink.hsla(),
            window,
            cx,
        );
        let underline = fade(
            child(&self.id, "underline"),
            self.checked,
            look.accent.hsla().opacity(0.0),
            look.accent.hsla(),
            window,
            cx,
        );
        let label = self.label.clone();
        let mut toggle = switch(div().id(self.id.clone()), self.label.clone(), self.checked)
            .aria_disabled(self.disabled)
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .min_w(look.icon_target())
            .min_h(look.icon_target())
            .tooltip(move |window, cx| super::Tooltip::view(label.clone(), window, cx))
            // The glyph centred as every toolbar button's is; the on-mark
            // drawn under it, outside the layout, so it lifts nothing.
            .child(
                div()
                    .relative()
                    .child(
                        KoanIcon::new(self.icon)
                            .role(TypeRole::Control)
                            .color(color),
                    )
                    .child(on_mark(underline, &look))
                    .children(answers.layer(window, cx)),
            );
        if self.disabled {
            toggle = toggle.opacity(DISABLED_OPACITY);
        } else if let Some(on_change) = self.on_change {
            let (checked, accent) = (self.checked, look.accent.hsla());
            #[allow(clippy::arc_with_non_send_sync)] // handlers run on the main thread only
            let flip: Handler<gpui::ClickEvent> = {
                let on_change = on_change.clone();
                let answers = answers.clone();
                Arc::new(move |_, window, cx| {
                    if !checked {
                        answers.start(Answer::Ring, accent, cx);
                    }
                    on_change(&!checked, window, cx)
                })
            };
            toggle = answers_click(toggle, flip)
                .track_focus(&handle)
                .cursor_pointer()
                .on_click(move |_, window, cx| {
                    if !checked {
                        answers.start(Answer::Ring, accent, cx);
                    }
                    on_change(&!checked, window, cx)
                });
        }
        toggle.children(ring(&handle, &look, window))
    }
}

/// A toggle as a screen reader meets it: a switch, named, on or off.
fn switch(
    element: gpui::Stateful<gpui::Div>,
    name: SharedString,
    checked: bool,
) -> gpui::Stateful<gpui::Div> {
    accessible(element, gpui::Role::Switch, Some(name)).aria_toggled(toggled(checked))
}

/// The accent hairline a toggle shows while on, 5 points under its glyph
/// and as wide as it: positioned outside the layout, so a toggle's glyph sits
/// where every other glyph in its row does.
pub(crate) fn on_mark(color: gpui::Hsla, look: &Look) -> gpui::Div {
    div()
        .absolute()
        .left_0()
        .right_0()
        .bottom(px(-5.0) - look.hairline)
        .h(look.hairline)
        .bg(color)
}

/// A toggle's ring for turning on however it was turned: the click answers
/// at once, and a change made elsewhere answers as the toggle next draws.
fn follow_on(answers: &Answerer, on: bool, accent: Hsla, window: &mut Window, cx: &mut App) {
    if on {
        answers.follow(1, Answer::Ring, accent, window, cx);
    } else {
        answers.note(0, cx);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui::accesskit::Action;
    use gpui::{IntoElement, TestAppContext};

    use super::*;
    use crate::components::testing::{act, click, node, press, redraw, stage};

    /// A toggle holding its value in `on`, as an owner would, and a
    /// disabled one that must never be told anything.
    fn toggles(
        cx: &mut TestAppContext,
        on: Rc<Cell<bool>>,
        refused: Rc<Cell<bool>>,
    ) -> gpui::VisualTestContext {
        let (_, cx) = stage(cx, move |_, _| {
            let (on, refused) = (on.clone(), refused.clone());
            vec![
                (
                    "fade",
                    Toggle::new("fade", "fade on pause", on.get())
                        .on_change(move |value, _, _| on.set(*value))
                        .into_any_element(),
                ),
                (
                    "locked",
                    Toggle::new("locked", "locked", false)
                        .disabled(true)
                        .on_change(move |_, _, _| refused.set(true))
                        .into_any_element(),
                ),
                (
                    "group",
                    IconToggle::new("group", Icon::Album, "group by album", true)
                        .into_any_element(),
                ),
            ]
        });
        cx
    }

    #[gpui::test]
    fn a_click_flips_the_value_and_the_switch_reports_it(cx: &mut TestAppContext) {
        let on = Rc::new(Cell::new(false));
        let cx = &mut toggles(cx, on.clone(), Rc::default());
        let (_, fade) = node(cx, "fade on pause");
        assert_eq!(fade["role"], "Switch");
        assert_eq!(fade["toggled"], "False");
        click(cx, "fade");
        assert!(on.get());
        redraw(cx);
        assert_eq!(node(cx, "fade on pause").1["toggled"], "True");
        click(cx, "fade");
        assert!(!on.get());
    }

    #[gpui::test]
    fn the_keyboard_flips_a_focused_toggle(cx: &mut TestAppContext) {
        let on = Rc::new(Cell::new(false));
        let cx = &mut toggles(cx, on.clone(), Rc::default());
        cx.update(|window, cx| window.focus_next(cx));
        press(cx, "space");
        assert!(on.get(), "space did not reach the toggle");
    }

    #[gpui::test]
    fn a_screen_reader_s_click_flips_it(cx: &mut TestAppContext) {
        let on = Rc::new(Cell::new(false));
        let cx = &mut toggles(cx, on.clone(), Rc::default());
        act(cx, "fade on pause", Action::Click);
        assert!(on.get());
    }

    #[gpui::test]
    fn a_disabled_toggle_refuses_input_and_says_so(cx: &mut TestAppContext) {
        let refused = Rc::new(Cell::new(false));
        let cx = &mut toggles(cx, Rc::default(), refused.clone());
        click(cx, "locked");
        act(cx, "locked", Action::Click);
        assert!(!refused.get(), "a disabled toggle changed");
        assert_eq!(node(cx, "locked").1["disabled"], true);
    }

    #[gpui::test]
    fn an_icon_toggle_is_a_switch_named_by_its_text(cx: &mut TestAppContext) {
        let cx = &mut toggles(cx, Rc::default(), Rc::default());
        let (_, group) = node(cx, "group by album");
        assert_eq!(group["toggled"], "True");
    }
}
