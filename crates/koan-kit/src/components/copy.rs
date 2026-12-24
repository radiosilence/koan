//! Copying a value: a button that says what it copies ("copy link"), a field
//! showing the value joined to its button (a key, an address), and a value
//! that copies itself when clicked (a server's address). Each says
//! "copied" for a moment after, so the click is seen to have done something,
//! and answers with a line drawn under it (the button's press answers as
//! every button's does), keeping that moment itself: a page holds no state
//! for it.

use std::time::Duration;

use gpui::prelude::*;
use gpui::*;

use super::field::{FieldState, TextField};
use super::{Button, ButtonKind, Tooltip, accessible, child, focus, ring};
use crate::theme::{Icon, KoanStyled, Look, Space, TypeRole, label};

/// How long "copied" stands in for the label.
const COPIED: Duration = Duration::from_secs(2);

/// Whether a copy was made a moment ago, and the timer that ends the moment.
#[derive(Default)]
struct Moment {
    copied: bool,
    _reset: Option<Task<()>>,
}

fn moment(id: &ElementId, window: &mut Window, cx: &mut App) -> Entity<Moment> {
    window.use_keyed_state(child(id, "copied"), cx, |_, _| Moment::default())
}

/// Puts `value` on the clipboard and starts the moment.
fn copy(state: &Entity<Moment>, value: &SharedString, cx: &mut App) {
    cx.write_clipboard(
        ClipboardKind::Standard,
        ClipboardItem::new_string(value.to_string()),
    );
    state.update(cx, |m, cx| {
        m.copied = true;
        m._reset = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED).await;
            this.update(cx, |m, cx| {
                m.copied = false;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    });
}

/// A button that copies a value to the clipboard and says so with a tick.
#[derive(IntoElement)]
pub struct CopyButton {
    id: ElementId,
    label: SharedString,
    value: SharedString,
    kind: ButtonKind,
    icon: Icon,
    disabled: bool,
}

impl CopyButton {
    /// `label` says what is copied, in the app's words: "copy link".
    pub fn new(
        id: impl Into<ElementId>,
        label: impl AsRef<str>,
        value: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            label: crate::theme::label(label),
            value: value.into(),
            kind: ButtonKind::Bordered,
            icon: Icon::Copy,
            disabled: false,
        }
    }

    /// Nothing to copy yet: the link is still being made.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Drawn as `kind` rather than a compact button.
    pub fn kind(mut self, kind: ButtonKind) -> Self {
        self.kind = kind;
        self
    }

    /// The glyph before the label, the copy glyph unless what is copied has
    /// one of its own (a link to share).
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = icon;
        self
    }
}

impl RenderOnce for CopyButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = moment(&self.id, window, cx);
        let copied = state.read(cx).copied;
        let value = self.value;
        // The face is monospaced: each word padded either side to the longer
        // one's length keeps the button's width, and the word centred, as it
        // says "copied" and back, so what is beside it does not move.
        let said = label("copied");
        let width = said.chars().count().max(self.label.chars().count());
        let held = |text: &SharedString| -> SharedString {
            let pad = width - text.chars().count();
            let (before, after) = (pad / 2, pad - pad / 2);
            format!(
                "{}{text}{}",
                "\u{a0}".repeat(before),
                "\u{a0}".repeat(after)
            )
            .into()
        };
        Button::new(self.id, self.kind)
            .text(if copied {
                held(&said)
            } else {
                held(&self.label)
            })
            .icon(if copied { Icon::Check } else { self.icon })
            .disabled(self.disabled)
            .on_click(move |_, _, cx| copy(&state, &value, cx))
    }
}

/// A value in a read-only field joined to the button that copies it: a key,
/// an address to type elsewhere. The field takes the width it is given, and
/// the value can be selected in it to copy by hand.
#[derive(IntoElement)]
pub struct CopyField {
    id: ElementId,
    name: SharedString,
    value: SharedString,
    description: Option<SharedString>,
}

impl CopyField {
    /// `name` says what the value is to a screen reader, in the app's words:
    /// "server address".
    pub fn new(
        id: impl Into<ElementId>,
        name: impl AsRef<str>,
        value: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            name: label(name),
            value: value.into(),
            description: None,
        }
    }

    /// A sentence above the field saying what the value is for, in `fine`,
    /// `muted`.
    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }
}

impl RenderOnce for CopyField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = Look::of(window, cx);
        let shown = self.value.clone();
        let field = window.use_keyed_state(child(&self.id, "field"), cx, |window, cx| {
            FieldState::new(window, cx)
                .read_only(true)
                .default_value(shown)
        });
        if field.read(cx).value() != self.value {
            let value = self.value.clone();
            field.update(cx, |field, cx| field.set_value(value, window, cx));
        }
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(look.space(Space::Xs))
            .children(self.description.map(|description| {
                div()
                    .text_role(TypeRole::Fine, &look)
                    .text_color(look.palette.muted.hsla())
                    .child(description)
            }))
            .child(
                div()
                    .flex()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(TextField::new(&field).label(self.name).joined()),
                    )
                    // Stretched to the field's height, whatever its type's.
                    .child(div().flex_none().flex().child(CopyButton::new(
                        child(&self.id, "copy"),
                        "copy",
                        self.value,
                    ))),
            )
    }
}

/// A value shown in `control`, `muted`, `ink` under the pointer or touch, which a
/// click copies: the value reads "copied" for a moment after.
#[derive(IntoElement)]
pub struct CopyText {
    id: ElementId,
    value: SharedString,
    help: Option<SharedString>,
}

impl CopyText {
    /// `value`, which a press copies.
    pub fn new(id: impl Into<ElementId>, value: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            value: value.into(),
            help: None,
        }
    }

    /// The tooltip, where "copy" does not say what is copied: "copy the
    /// server's address".
    pub fn help(mut self, help: impl Into<SharedString>) -> Self {
        self.help = Some(label(help.into()));
        self
    }
}

impl RenderOnce for CopyText {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = Look::of(window, cx);
        let state = moment(&self.id, window, cx);
        let copied = state.read(cx).copied;
        let answers = super::Answerer::of(&self.id, window, cx);
        let handle = focus(&self.id, window, cx);
        let accent = look.accent.hsla();
        let ink = look.palette.ink.hsla();
        let value = self.value;
        let help = self.help.unwrap_or_else(|| label("copy"));
        // A button to a screen reader, named by what it copies and the value.
        let name: SharedString = format!("{help}: {value}").into();
        // GPUI turns Enter and Space on the focused value into a click; the
        // ring stands outside the text, which clips.
        accessible(div().id(self.id), gpui::Role::Button, Some(name))
            .relative()
            .flex()
            .min_w_0()
            .cursor_pointer()
            .track_focus(&handle)
            .text_role(TypeRole::Control, &look)
            .text_color(if look.touch {
                ink
            } else {
                look.palette.muted.hsla()
            })
            .hover(move |s| s.text_color(ink))
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(if copied {
                        label("copied")
                    } else {
                        value.clone()
                    }),
            )
            .children(answers.layer(window, cx))
            .children(ring(&handle, &look, window))
            .tooltip(move |window, cx| Tooltip::view(help.clone(), window, cx))
            .on_click(move |_, _, cx| {
                answers.start(super::Answer::Sweep, accent, cx);
                copy(&state, &value, cx)
            })
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    use super::*;
    use core::prelude::v1::test;

    struct Page;

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(300.)).child(
                div()
                    .debug_selector(|| "copy".into())
                    .child(CopyButton::new("copy", "copy link", "https://koan.rocks/x")),
            )
        }
    }

    /// A click puts the value on the clipboard and says so for a moment.
    #[gpui::test]
    fn a_copy_lands_on_the_clipboard_and_says_so(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::theme::init(cx);
        });
        let (_, ref mut cx) = cx.add_window_view(|_, _| Page);
        let cx: &mut VisualTestContext = cx;
        cx.run_until_parked_with_frame();
        let at = cx.debug_bounds("copy").expect("drawn").center();
        cx.simulate_click(at, Modifiers::default());
        cx.run_until_parked_with_frame();
        let copied = cx.update(|_, cx| {
            cx.read_clipboard(ClipboardKind::Standard)
                .and_then(|c| c.text())
        });
        assert_eq!(copied.as_deref(), Some("https://koan.rocks/x"));
        cx.executor()
            .advance_clock(COPIED + Duration::from_millis(10));
        cx.run_until_parked_with_frame();
    }
}
