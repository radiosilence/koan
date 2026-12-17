//! A state as a word with its mark (`Status`), and the foot of a navigation
//! list (`StatusBlock`): what the app is connected to, as a line
//! with its glyph, and figures about what it holds, under a faint rule. The
//! block decides its own inset, so it lines up with the rows above it.

use gpui::prelude::*;
use gpui::*;

use crate::theme::{
    Icon, KoanIcon, KoanStyled, Look, ROW_RULE_OPACITY, Space, Tone, TypeRole, label,
};

/// The side of a status's mark, in points.
const MARK_SIDE: f32 = 6.0;

/// A state: a square mark and a word, both in its tone, in `meta`. The word
/// says what the colour does, so the colour is never the only way to read it.
/// `Tone::Ok` works, `Warn` works but needs attention, `Bad` failed, `Muted`
/// waits or is unknown, and `Ink` is settled but not verified.
#[derive(IntoElement)]
pub struct Status {
    word: SharedString,
    tone: Tone,
    busy: bool,
}

impl Status {
    /// `word`, in the app's words, in `tone`.
    pub fn new(word: impl AsRef<str>, tone: Tone) -> Self {
        Self {
            word: label(word),
            tone,
            busy: false,
        }
    }

    /// Still being found out: the mark is the ensō turning.
    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }
}

impl RenderOnce for Status {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = Look::of(window, cx);
        let color = look.text_color(self.tone);
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(look.space(Space::S))
            .text_role(TypeRole::Meta, &look)
            .text_color(color)
            .child(if self.busy {
                super::Spinner::new(look.font_size(TypeRole::Meta) * 0.9)
                    .color(color)
                    .into_any_element()
            } else {
                div()
                    .flex_none()
                    .size(px(MARK_SIDE))
                    .bg(color)
                    .into_any_element()
            })
            .child(div().whitespace_nowrap().child(self.word))
    }
}

/// What a line opens when clicked, and the tooltip saying so.
type LineAction = (SharedString, std::rc::Rc<dyn Fn(&mut Window, &mut App)>);

/// The foot of a navigation list: lines saying what the app is connected
/// to, and figures about what it holds.
#[derive(IntoElement, Default)]
pub struct StatusBlock {
    lines: Vec<(Icon, SharedString, Tone, Option<LineAction>)>,
    figures: Vec<SharedString>,
}

impl StatusBlock {
    /// A block with no lines yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// A state, with its glyph: "connected to …", "sharing on port …".
    pub fn line(mut self, icon: Icon, text: impl Into<SharedString>, tone: Tone) -> Self {
        self.lines.push((icon, text.into(), tone, None));
        self
    }

    /// A state that leads somewhere: a click opens what `help` names ("server
    /// settings"), and the line reads `ink` under the pointer.
    pub fn link(
        mut self,
        icon: Icon,
        text: impl Into<SharedString>,
        tone: Tone,
        help: impl Into<SharedString>,
        open: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.lines.push((
            icon,
            text.into(),
            tone,
            Some((crate::theme::label(help.into()), std::rc::Rc::new(open))),
        ));
        self
    }

    /// A figure, in `meta`, `muted`: "5,123 tracks".
    pub fn figure(mut self, text: impl Into<SharedString>) -> Self {
        self.figures.push(text.into());
        self
    }
}

impl RenderOnce for StatusBlock {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = Look::of(window, cx);
        // Nothing under a finger shows what an ellipsis cut off.
        let touch = look.touch;
        let truncated = move |d: Div| {
            d.min_w_0()
                .overflow_hidden()
                .when(!touch, |d| d.whitespace_nowrap().text_ellipsis())
        };
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(look.space(Space::Xs))
            .border_t(look.hairline)
            .border_color(look.palette.ink.hsla().opacity(ROW_RULE_OPACITY))
            .p(look.space(Space::L))
            .children(
                self.lines
                    .into_iter()
                    .enumerate()
                    .map(|(i, (icon, text, tone, action))| {
                        // A line that opens something brightens under the
                        // pointer; under touch nothing hovers, so a muted one
                        // rests at `ink`.
                        let color = if look.touch && action.is_some() && tone == Tone::Muted {
                            look.palette.ink.hsla()
                        } else {
                            look.text_color(tone)
                        };
                        let line = div()
                            .id(("status-line", i))
                            .flex()
                            .items_center()
                            .gap(look.space(Space::Xs))
                            .text_role(TypeRole::Meta, &look)
                            .text_color(color)
                            .child(KoanIcon::new(icon).role(TypeRole::Meta).color(color))
                            .child(truncated(div()).child(text));
                        match action {
                            Some((help, open)) => {
                                let ink = look.palette.ink.hsla();
                                line.cursor_pointer()
                                    .hover(move |s| s.text_color(ink))
                                    .tooltip(move |window, cx| {
                                        super::Tooltip::view(help.clone(), window, cx)
                                    })
                                    .on_click(move |_, window, cx| open(window, cx))
                                    .into_any_element()
                            }
                            None => line.into_any_element(),
                        }
                    }),
            )
            .when(!self.figures.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(look.space(Space::Xxs))
                        .text_role(TypeRole::Meta, &look)
                        .text_color(look.palette.muted.hsla())
                        .children(self.figures.into_iter().map(|f| truncated(div()).child(f))),
                )
            })
    }
}
