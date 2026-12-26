//! A sheet: the square panel over the window, its head with a title and the
//! actions trailing, its scrolling body; and the one place a question is
//! asked before a write (`confirm`, `name`), drawn over the whole window by
//! `overlay`. A menu that asks is gone the moment it is used, so the
//! question lives here instead.

use std::rc::Rc;
use std::time::Instant;

use crate::components::field::{FieldState as InputState, InputEvent};
use gpui::prelude::*;
use gpui::*;

use super::{Button, ButtonKind, Fading, Rise, SlideUp, TextField, Veil};
use crate::theme::wash::WindowWash;
use crate::theme::{KoanStyled, Look, Space, Tone, TypeRole, label};

/// The most of the window's height a sheet's panel takes on the desktop.
pub const TALLEST: f32 = 0.8;

/// A sheet's panel: square, `bg`, a hairline `rule`, 560 wide. A dialog to
/// a screen reader, named `name` in the app's words: what its head says.
/// As tall as its content up to `TALLEST` of the window (on a phone, the
/// `room` it has), where its
/// `body` scrolls; a view drawn in it makes `content` its root, or its body
/// cannot shrink.
pub fn panel(name: impl AsRef<str>, look: &Look) -> Stateful<Div> {
    super::accessible(
        div().id("sheet-panel"),
        gpui::Role::Dialog,
        Some(label(name)),
    )
    .flex()
    .flex_col()
    .w(px(560.0))
    .max_w_full()
    // On a phone the room above the keyboard holds it instead (`Rise`).
    .when(!look.compact, |panel| panel.max_h(relative(TALLEST)))
    // Shrinks within what holds it, its body scrolling.
    .min_h_0()
    .bg(look.palette.bg.hsla())
    .border(look.hairline)
    .border_color(look.palette.rule.hsla())
}

/// Keeps Tab and Shift-Tab among a sheet's own controls while it is up: a
/// sheet drawn by its owner rather than presented through `present`.
pub fn trap_focus(panel: Stateful<Div>, focus: &FocusHandle, cx: &mut App) -> impl IntoElement {
    use super::focus_trap::FocusTrap as _;
    panel.focus_trap(focus, cx)
}

/// Tab and Shift-Tab: the next control in the window's order, kept inside
/// the innermost sheet, question or menu holding the keyboard, as the
/// window's root keeps it. For an app that binds Tab in a context of its
/// own, which the root's binding never reaches.
pub fn step_focus(forward: bool, window: &mut Window, cx: &mut App) {
    super::focus_trap::step(forward, window, cx);
}

/// A sheet that is a screen on a phone (a list to choose from, a flow of
/// steps, an editor): the whole window, standing on the window's wash as Now
/// Playing does rather than on an opaque ground, its content inside the safe
/// area and clear of the keyboard, coming up from the foot. On the desktop,
/// `panel` over a `scrim` as any sheet. `content` is rooted in `content()`.
pub fn screen(
    id: impl Into<ElementId>,
    name: impl AsRef<str>,
    content: impl IntoElement,
    look: &Look,
    window: &Window,
    cx: &App,
) -> Stateful<Div> {
    if !look.compact {
        return scrim(id, look, window).child(Rise::new(panel(name, look).child(content)));
    }
    let insets = super::system_insets(super::Clear::Keyboard, window);
    let ground = div()
        .absolute()
        .inset_0()
        .map(|d| match WindowWash::shared(window, cx) {
            Some(wash) => d.child(wash.cached(StyleRefinement::default().size_full())),
            None => d.bg(look.palette.bg.hsla()),
        });
    let screen = super::accessible(
        div().id("sheet-screen"),
        gpui::Role::Dialog,
        Some(label(name)),
    )
    .relative()
    .size_full()
    .flex()
    .flex_col()
    .pt(insets.top)
    .pb(insets.bottom)
    .pl(insets.left)
    .pr(insets.right)
    .child(ground)
    .child(content);
    div()
        .id(id.into())
        .absolute()
        .inset_0()
        .occlude()
        .child(SlideUp::new(screen))
}

/// The height a sheet's panel may take on a phone: the window less the
/// system's insets and the keyboard, a step off each edge.
pub fn room(look: &Look, window: &Window) -> Pixels {
    let insets = super::system_insets(super::Clear::Keyboard, window);
    window.viewport_size().height - insets.top - insets.bottom - look.space(Space::L) * 2.
}

/// The root of a view drawn in a panel: a column that shrinks to the
/// panel's height, so its `body` scrolls, and grows to fill a `screen`.
pub fn content() -> Div {
    div()
        .flex()
        .flex_col()
        .flex_grow_1()
        .flex_shrink_1()
        .min_h_0()
}

/// A wide sheet's panel, 880 wide and as tall as it may be: one whose body
/// ends in a table of paths that fills the rest, as organise's preview does.
pub fn wide_panel(name: impl AsRef<str>, look: &Look) -> Stateful<Div> {
    panel(name, look).w(px(880.0)).h(relative(TALLEST))
}

/// A sheet's panel as tall as it may be, whatever its content: one holding
/// a long list to choose from. The whole room on a phone (`room`),
/// `TALLEST` of the window on the desktop.
pub fn tall_panel(name: impl AsRef<str>, look: &Look, window: &Window) -> Stateful<Div> {
    let panel = panel(name, look);
    if look.compact {
        panel.h(room(look, window))
    } else {
        panel.h(relative(TALLEST))
    }
}

/// The least width a head's title keeps beside its actions, in points.
const TITLE_ROOM: f32 = 120.0;

/// A sheet's head: its title in the app's words, and its actions trailing.
/// Over a body that scrolls it is given to the body (`Body::head`), which
/// passes under it; over anything else it is drawn first.
pub fn head(title: impl AsRef<str>, actions: Vec<AnyElement>, look: &Look) -> impl IntoElement {
    head_data(label(title), actions, look)
}

/// A sheet's head whose title is data, a profile's name, which keeps its
/// case.
pub fn head_data(
    title: impl Into<SharedString>,
    actions: Vec<AnyElement>,
    look: &Look,
) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .flex_wrap()
        .items_center()
        .justify_end()
        .gap(look.space(Space::M))
        .px(look.space(Space::L))
        .pt(look.space(Space::L))
        .pb(look.space(Space::M))
        // A title too long beside its actions wraps, and the actions keep
        // their width; where they would leave it no room, on a phone, they
        // go under it.
        .child(
            div()
                .flex_1()
                .min_w(look.sized(TITLE_ROOM))
                .text_role(TypeRole::TitleSmall, look)
                .text_color(look.palette.strong.hsla())
                .child(title.into()),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .gap(look.space(Space::M))
                .children(actions),
        )
}

/// A sheet's scrolling body, as `body` makes it: styled and filled as a
/// `div` is, its ends giving under a finger (`Giving`). Its `head` and
/// `foot` are drawn over it, and it passes beneath them.
#[derive(IntoElement)]
pub struct Body {
    id: ElementId,
    base: Stateful<Div>,
    head: Option<AnyElement>,
    foot: Option<AnyElement>,
}

impl Body {
    /// The sheet's head, held over the body's top while the body scrolls
    /// beneath it: frosted then, and clear while nothing is under it.
    pub fn head(mut self, head: impl IntoElement) -> Self {
        self.head = Some(head.into_any_element());
        self
    }

    /// The sheet's foot, held over the body's end as `head` is over its
    /// top.
    pub fn foot(mut self, foot: impl IntoElement) -> Self {
        self.foot = Some(foot.into_any_element());
        self
    }
}

/// Which end of a sheet's body a bar is held over.
#[derive(Clone, Copy, PartialEq)]
enum End {
    Head,
    Foot,
}

impl End {
    /// How far the body's content has gone past this end.
    fn past(self, scroll: &ScrollHandle) -> Pixels {
        let offset = -scroll.offset().y;
        match self {
            End::Head => offset,
            End::Foot => scroll.max_offset().y - offset,
        }
    }
}

/// A bar held over one end of a sheet's body: how tall it was last laid
/// out, and whether the body is under it.
struct Held {
    height: Pixels,
    under: bool,
    frost: super::Animated,
}

impl Held {
    fn of(id: &ElementId, name: &'static str, window: &mut Window, cx: &mut App) -> Entity<Held> {
        window.use_keyed_state(super::child(id, name), cx, |_, _| {
            let frost = super::Animated::new();
            frost.hold(0, 0.0);
            Held {
                height: Pixels::ZERO,
                under: false,
                frost,
            }
        })
    }

    /// `bar` on its frost, measured as it is laid out, after the body it is
    /// held over.
    fn draw(
        held: &Entity<Held>,
        bar: AnyElement,
        end: End,
        scroll: &ScrollHandle,
        look: &Look,
        cx: &App,
    ) -> Div {
        let state = held.read(cx);
        // A blur reaches past the bar's edge to what stands beside it, so it
        // comes in with the distance scrolled: none at rest.
        let blur = end.past(scroll).clamp(px(0.), super::insets::FROST_BLUR);
        let ground = super::insets::frost(&state.frost, state.under, blur, true, look);
        let (held, scroll) = (held.clone(), scroll.clone());
        let probe = canvas(
            move |bounds, window, cx| {
                let under = end.past(&scroll) > px(0.5);
                let height = bounds.size.height;
                let was = held.read(cx);
                if was.under == under && was.height == height {
                    return;
                }
                if was.under != under {
                    super::insets::fade_frost(&was.frost, under);
                }
                held.update(cx, |held, _| {
                    held.height = height;
                    held.under = under;
                });
                // A refresh is not taken while the window draws.
                window.on_next_frame(|window, _| window.refresh());
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        div()
            .relative()
            .flex_none()
            .occlude()
            .child(ground)
            .child(probe)
            .child(bar)
    }
}

impl Styled for Body {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl ParentElement for Body {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.base.extend(elements);
    }
}

impl InteractiveElement for Body {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl StatefulInteractiveElement for Body {}

impl RenderOnce for Body {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handle = window
            .use_keyed_state(super::child(&self.id, "scroll"), cx, |_, _| {
                ScrollHandle::new()
            })
            .read(cx)
            .clone();
        let gives = super::child(&self.id, "gives");
        let base = self.base.track_scroll(&handle);
        if self.head.is_none() && self.foot.is_none() {
            return super::Giving::new(gives, &handle, base).into_any_element();
        }
        let look = Look::of(window, cx);
        let over = self
            .head
            .map(|bar| (Held::of(&self.id, "head", window, cx), bar));
        let below = self
            .foot
            .map(|bar| (Held::of(&self.id, "foot", window, cx), bar));
        // The body reaches under each bar by the bar's height, as it was last
        // laid out, and holds its content clear by as much, so the content
        // stands where the bar ends whatever that height was.
        let base = match &over {
            Some((held, _)) => {
                let height = held.read(cx).height;
                base.mt(-height).pt(height + top_room(&look))
            }
            None => base,
        };
        let base = match &below {
            Some((held, _)) => {
                let height = held.read(cx).height;
                base.mb(-height).pb(height + top_room(&look))
            }
            None => base,
        };
        // Each bar is drawn after the body, and so over it.
        content()
            .child(
                content()
                    .flex_col_reverse()
                    .child(super::Giving::new(gives, &handle, base))
                    .children(
                        over.map(|(held, bar)| {
                            Held::draw(&held, bar, End::Head, &handle, &look, cx)
                        }),
                    ),
            )
            .children(
                below.map(|(held, bar)| Held::draw(&held, bar, End::Foot, &handle, &look, cx)),
            )
            .into_any_element()
    }
}

/// The room at a body's clipped edge for the focus ring of a control
/// standing there; the head and foot stand a step off by themselves.
fn top_room(look: &Look) -> Pixels {
    look.space(Space::Xs).max(super::ring_reach())
}

/// A sheet's scrolling body. Its `head` is given to it, so that it scrolls
/// beneath.
pub fn body(id: impl Into<ElementId>, look: &Look) -> Body {
    let id = id.into();
    let base = div()
        .id(id.clone())
        .flex()
        .flex_col()
        .gap(look.space(Space::S))
        .px(look.space(Space::L))
        .pt(top_room(look))
        .pb(look.space(Space::L))
        // Shrinks below its content inside the panel's height, and scrolls;
        // in a `screen`, takes what the head and foot leave.
        .flex_grow_1()
        .min_h_0()
        .overflow_y_scroll();
    Body {
        id,
        base,
        head: None,
        foot: None,
    }
}

/// What a sheet sits on: the whole window dimmed, taking every click, the
/// panel in its middle. The owner listens to it for a click outside the
/// panel, which the panel stops. The dim fades in as it comes up; the owner
/// draws its panel in a `Rise`.
///
/// On a phone the panel stands on the foot of the window instead, the
/// width less a margin, inside the safe area on every edge and clear of the
/// keyboard while it is up, as an iOS sheet does; its `Rise` brings it up
/// from there.
pub fn scrim(id: impl Into<ElementId>, look: &Look, window: &Window) -> Stateful<Div> {
    scrim_leaving(id, false, look, window)
}

/// `scrim`, its veil lifting while what it holds goes back down.
fn scrim_leaving(
    id: impl Into<ElementId>,
    leaving: bool,
    look: &Look,
    window: &Window,
) -> Stateful<Div> {
    if !look.compact {
        // A tablet's safe area and keyboard, nothing on the desktop.
        let insets = super::system_insets(super::Clear::Keyboard, window);
        return div()
            .id(id.into())
            .absolute()
            .inset_0()
            .flex()
            .justify_center()
            .items_center()
            .pl(insets.left + look.space(Space::L))
            .pr(insets.right + look.space(Space::L))
            .pt(insets.top + look.space(Space::L))
            .pb(insets.bottom + look.space(Space::L))
            .occlude()
            .child(Veil::new(look.veil(0.6)));
    }
    let insets = super::system_insets(super::Clear::Keyboard, window);
    div()
        .id(id.into())
        .absolute()
        .inset_0()
        .flex()
        .justify_center()
        .items_end()
        .pl(insets.left + look.space(Space::S))
        .pr(insets.right + look.space(Space::S))
        .pt(insets.top + look.space(Space::L))
        .pb(insets.bottom + look.space(Space::L))
        .occlude()
        .child(Veil::new(look.veil(0.6)).leaving(leaving))
}

/// A scrim with the panel hung near the top on every platform: the search
/// box's, whose results run down toward the keyboard.
pub fn scrim_top(id: impl Into<ElementId>, look: &Look) -> Stateful<Div> {
    div()
        .id(id.into())
        .absolute()
        .inset_0()
        .flex()
        .justify_center()
        .items_start()
        .pt(look.space(Space::Xxl))
        // On a phone the panel takes the width less a margin, under the
        // status bar.
        .when(look.compact, |scrim| {
            scrim
                .px(look.space(Space::S))
                .pt(look.space(Space::Xxl) * 2.)
        })
        .occlude()
        .child(Veil::new(look.veil(0.6)))
}

/// A band under the head or over the foot: a sheet's segmented choice.
pub fn band(content: impl IntoElement, look: &Look) -> impl IntoElement {
    div()
        .px(look.space(Space::L))
        .pb(look.space(Space::M))
        .child(content)
}

/// A sheet's foot: what it says of its state leading, in `fine`, `muted`,
/// and its verbs trailing, wrapping on a narrow window.
pub fn foot(leading: Vec<AnyElement>, actions: Vec<AnyElement>, look: &Look) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .flex_wrap()
        .items_center()
        .justify_end()
        .gap(look.space(Space::M))
        .p(look.space(Space::L))
        .children((!leading.is_empty()).then(|| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(look.space(Space::S))
                .text_role(TypeRole::Fine, look)
                .text_color(look.palette.muted.hsla())
                .children(leading)
        }))
        .children(actions)
}

/// A line of `fine` text in a tone, for footers and notes.
pub fn note(text: impl Into<SharedString>, tone: Tone, look: &Look) -> Div {
    div()
        .text_role(TypeRole::Fine, look)
        .text_color(look.text_color(tone))
        .child(text.into())
}

/// What a question or a confirmation says, in `control`.
fn line(text: impl Into<SharedString>, tone: Tone, look: &Look) -> Div {
    div()
        .text_role(TypeRole::Control, look)
        .text_color(look.text_color(tone))
        .child(text.into())
}

/// What a question shows for what is typed, a line each.
type Preview = Rc<dyn Fn(&str) -> Vec<SharedString>>;
/// What a question does once answered, with what was typed.
type Run = Rc<dyn Fn(String, &mut App)>;
/// Whether the question's verb can be answered yet.
type Ready = Rc<dyn Fn() -> bool>;

/// A question asked before a write: what will change, and the verb that
/// changes it. With a name field, the preview follows what is typed.
struct Ask {
    title: SharedString,
    verb: SharedString,
    destructive: bool,
    /// Whether it can be put away without its verb: a question can, news
    /// (`tell`) has only the one answer.
    cancel: bool,
    /// What the write will change, a line each.
    preview: Preview,
    /// Said under the preview: what the write leaves alone, or how to undo
    /// it.
    note: Option<SharedString>,
    name: Option<Entity<InputState>>,
    ready: Ready,
    run: Run,
    /// The sheet's own keys, for a question without a field; with one, the
    /// field has them and answers Return itself.
    focus: Option<FocusHandle>,
    /// What had the keyboard when the question was asked, which has it back
    /// once the question is answered or put away: a sheet that asked (the
    /// picker) goes on taking its keys.
    before: Option<FocusHandle>,
    _enter: Option<Subscription>,
}

/// The one place a question is asked, over the whole window: a menu that
/// asks is gone the moment it is used, so the question cannot live there.
#[derive(Default)]
pub struct Asking {
    ask: Option<Ask>,
    /// A sheet of the app's own, a view that lives while it shows (organise's
    /// preview), under any question it asks.
    sheet: Option<AnyView>,
    /// The sheet's keys, so the window's bare keys (Space, the arrows) do
    /// not reach the page under it, and what had them before it showed.
    sheet_focus: Option<(FocusHandle, Option<FocusHandle>)>,
    /// Given back on the next draw after the sheet closed, where closing
    /// had no window to give it back in.
    restore: Option<(FocusHandle, Option<FocusHandle>)>,
    /// The sheet is busy with something it must see through (organise
    /// moving files): Escape leaves it be.
    held: bool,
    /// The sheet and the question put away last, fading out where they
    /// stood.
    leaving_sheet: Option<(AnyView, Fading)>,
    leaving_ask: Option<(Ask, Fading)>,
    /// News told and questions offered while a question was open, shown in turn as each is put
    /// away rather than over what the person was answering.
    told: std::collections::VecDeque<Ask>,
}

/// Lets go, once a fade started now has run, of what began fading by then.
fn let_go(cx: &mut App) {
    let host = asking(cx);
    let started = Instant::now();
    let length = Fading::length(cx);
    cx.spawn(async move |cx| {
        cx.background_executor().timer(length).await;
        cx.update(|cx| {
            host.update(cx, |a, cx| {
                let sheet = a.leaving_sheet.take_if(|(_, f)| f.began_by(started));
                let ask = a.leaving_ask.take_if(|(_, f)| f.began_by(started));
                if sheet.is_some() || ask.is_some() {
                    cx.notify();
                }
            })
        });
    })
    .detach();
}

/// Shows `view` as the window's sheet, over the shell and under the
/// question host, replacing any sheet showing. The view draws its own
/// `panel`; the host draws the scrim and the placement, and holds the
/// keyboard while it shows, as a question does.
pub fn present(view: impl Into<AnyView>, window: &mut Window, cx: &mut App) {
    let view = view.into();
    let before = window.focused(cx);
    let focus = cx.focus_handle();
    window.focus(&focus, cx);
    asking(cx).update(cx, |a, cx| {
        // A sheet replacing another gives the keyboard back, when it goes,
        // to what had it before the first.
        let before = match a.sheet_focus.take() {
            Some((_, earlier)) => earlier,
            None => before,
        };
        a.sheet = Some(view);
        a.leaving_sheet = None;
        a.sheet_focus = Some((focus, before));
        a.restore = None;
        a.held = false;
        cx.notify();
    });
}

/// While `held`, the sheet presented is busy with something it must see
/// through, such as files on the move: Escape leaves it showing, as its
/// disabled cancel does. Closing it lets go.
pub fn hold(held: bool, cx: &mut App) {
    asking(cx).update(cx, |a, _| a.held = held);
}

/// Takes the sheet away. The keyboard goes back to what had it before, on
/// the window's next draw.
pub fn close(cx: &mut App) {
    let fading = asking(cx).update(cx, |a, cx| {
        a.held = false;
        let view = a.sheet.take()?;
        a.restore = a.sheet_focus.take();
        a.leaving_sheet = Fading::start(cx).map(|f| (view, f));
        cx.notify();
        a.leaving_sheet.is_some().then_some(())
    });
    if fading.is_some() {
        let_go(cx);
    }
}

/// Where an overlay stands among the window's layers, lowest first. Every
/// layer is drawn after the window's content and the playing bars painted
/// over it, so nothing on a page shows through a panel or a sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    /// A panel over a page: a track's details.
    Panel = 1,
    /// A sheet over the window: organise, the picker, the shortcuts, the
    /// artwork viewer.
    Sheet = 2,
    /// A question asked over everything, sheets included.
    Question = 3,
}

/// The key context of everything drawn over the window: the app binds its
/// shortcuts outside it, so none acts behind a sheet or a question.
pub const MODAL: &str = "Modal";

/// `element` drawn on `layer`, covering its parent: the parent lays it out,
/// and it is painted once the window's content is.
///
/// It holds the keyboard as a modal: its keys are `MODAL`'s, and a ⌘ or Ctrl
/// key nothing inside bound is taken here, so the macOS menu bar's key
/// equivalent behind it does not act either. Keys that type are left alone.
pub fn layered(layer: Layer, element: impl IntoElement) -> impl IntoElement {
    deferred(
        div()
            .absolute()
            .inset_0()
            .key_context(MODAL)
            .on_key_down(|e: &KeyDownEvent, _, cx| {
                let m = &e.keystroke.modifiers;
                if m.platform || m.control || (m.alt && e.keystroke.key_char.is_none()) {
                    cx.stop_propagation();
                }
            })
            .child(element),
    )
    .with_priority(layer as usize)
}

/// The sheet presented, placed over the window, for the shell to draw under
/// `overlay`.
pub fn presented(window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let asking = asking(cx);
    if let Some((sheet, before)) = asking.update(cx, |a, _| a.restore.take())
        // Unless something in the sheet's last moments took it elsewhere.
        && (sheet.contains_focused(window, cx) || window.focused(cx).is_none())
    {
        // Nothing had it before: the sheet fading out does not keep it.
        match before {
            Some(before) => window.focus(&before, cx),
            None => window.blur(cx),
        }
    }
    // Put away, it is drawn where it stood as it fades, holding nothing.
    let (view, focus, fading) = {
        let a = asking.read(cx);
        match (&a.sheet, &a.leaving_sheet) {
            (Some(view), _) => (
                view.clone(),
                a.sheet_focus.as_ref().map(|(f, _)| f.clone()),
                None,
            ),
            (None, Some((view, fading))) => (view.clone(), None, Some(fading.clone())),
            (None, None) => return None,
        }
    };
    let look = Look::of(window, cx);
    let leaving = fading.is_some();
    let scrim = scrim_leaving("sheet", leaving, &look, window)
        // The window's bare keys are bound outside `Ask`.
        .key_context("Ask")
        .when_some(focus.as_ref(), |d, focus| d.track_focus(focus))
        // Escape puts it away as its cancel does, once nothing inside it
        // (a field, a menu) has taken the key for its own.
        .on_key_down({
            let host = asking.clone();
            move |e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    cx.stop_propagation();
                    if !host.read(cx).held {
                        close(cx);
                    }
                }
            }
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(Rise::new(view).leaving(leaving));
    match fading {
        Some(fading) => Some(fading.draw(scrim)),
        None => Some(trapped(scrim, focus.as_ref(), cx)),
    }
}

/// A scrim holding the keyboard keeps Tab inside it.
fn trapped(scrim: Stateful<Div>, focus: Option<&FocusHandle>, cx: &mut App) -> AnyElement {
    use super::focus_trap::FocusTrap as _;
    match focus {
        Some(focus) => scrim.focus_trap(focus, cx).into_any_element(),
        None => scrim.into_any_element(),
    }
}

struct AskingHandle(Entity<Asking>);

impl Global for AskingHandle {}

/// Whether a sheet or a question is up over the window. A command from
/// outside the window (the menu bar's Settings) that would change the page
/// under it leaves the page alone while one is.
pub fn showing(cx: &mut App) -> bool {
    let host = asking(cx);
    let a = host.read(cx);
    a.ask.is_some() || a.sheet.is_some()
}

/// The window's question host, made the first time it is wanted.
pub fn asking(cx: &mut App) -> Entity<Asking> {
    if let Some(handle) = cx.try_global::<AskingHandle>() {
        return handle.0.clone();
    }
    let entity = cx.new(|_| Asking::default());
    cx.set_global(AskingHandle(entity.clone()));
    entity
}

/// What a confirmation shows and does.
pub struct Confirm {
    pub title: SharedString,
    pub verb: SharedString,
    pub destructive: bool,
    pub lines: Vec<SharedString>,
    pub note: Option<SharedString>,
}

/// Asks before `run`: the lines are what it will change.
pub fn confirm(c: Confirm, window: &mut Window, cx: &mut App, run: impl Fn(&mut App) + 'static) {
    let lines = c.lines;
    let before = window.focused(cx);
    let focus = cx.focus_handle();
    window.focus(&focus, cx);
    show(
        Ask {
            title: c.title,
            verb: c.verb,
            destructive: c.destructive,
            cancel: true,
            preview: Rc::new(move |_| lines.clone()),
            note: c.note,
            name: None,
            ready: Rc::new(|| true),
            run: Rc::new(move |_, cx| run(cx)),
            focus: Some(focus),
            before,
            _enter: None,
        },
        cx,
    );
}

/// As `confirm`, for a question nobody asked for, raised by something that
/// happened: one already open keeps the window and the keyboard, and this
/// waits its turn. Dropped if the same question is open or waiting.
pub fn offer(c: Confirm, window: &mut Window, cx: &mut App, run: impl Fn(&mut App) + 'static) {
    let host = asking(cx);
    let a = host.read(cx);
    if a.ask.iter().chain(&a.told).any(|ask| ask.title == c.title) {
        return;
    }
    if a.ask.is_none() {
        return confirm(c, window, cx, run);
    }
    let lines = c.lines;
    let waiting = Ask {
        title: c.title,
        verb: c.verb,
        destructive: c.destructive,
        cancel: true,
        preview: Rc::new(move |_| lines.clone()),
        note: c.note,
        name: None,
        ready: Rc::new(|| true),
        run: Rc::new(move |_, cx| run(cx)),
        focus: Some(cx.focus_handle()),
        before: None,
        _enter: None,
    };
    host.update(cx, |a, _| a.told.push_back(waiting));
}

/// Says why something asked for could not be done, over the window, until
/// it is put away: what failed is news to answer, not a line to miss.
pub fn tell(
    title: impl Into<SharedString>,
    lines: Vec<SharedString>,
    window: &mut Window,
    cx: &mut App,
) {
    let host = asking(cx);
    let waits = host.read(cx).ask.is_some();
    let before = if waits { None } else { window.focused(cx) };
    let focus = cx.focus_handle();
    if !waits {
        window.focus(&focus, cx);
    }
    let news = Ask {
        title: title.into(),
        verb: "ok".into(),
        destructive: false,
        cancel: false,
        preview: Rc::new(move |_| lines.clone()),
        note: None,
        name: None,
        ready: Rc::new(|| true),
        run: Rc::new(|_, _| {}),
        focus: Some(focus),
        before,
        _enter: None,
    };
    if waits {
        host.update(cx, |a, _| a.told.push_back(news));
    } else {
        show(news, cx);
    }
}

/// Asks for a name, saying what it will do with what is typed, before
/// `run` gets it trimmed and not empty.
pub fn name(
    title: impl Into<SharedString>,
    verb: impl Into<SharedString>,
    initial: &str,
    preview: impl Fn(&str) -> Vec<SharedString> + 'static,
    window: &mut Window,
    cx: &mut App,
    run: impl Fn(String, &mut App) + 'static,
) {
    name_when(title, verb, initial, preview, || true, window, cx, run);
}

/// `name`, its verb held until `ready`: for a question whose answer needs
/// something still being read, which its preview says. The host is
/// notified (`asking`) when that changes.
#[allow(clippy::too_many_arguments)]
pub fn name_when(
    title: impl Into<SharedString>,
    verb: impl Into<SharedString>,
    initial: &str,
    preview: impl Fn(&str) -> Vec<SharedString> + 'static,
    ready: impl Fn() -> bool + 'static,
    window: &mut Window,
    cx: &mut App,
    run: impl Fn(String, &mut App) + 'static,
) {
    let ready: Ready = Rc::new(ready);
    let initial = initial.to_owned();
    let before = window.focused(cx);
    let input = cx.new(|cx| InputState::new(window, cx).default_value(initial));
    let focus = input.read(cx).focus_handle(cx);
    window.focus(&focus, cx);
    let focus = None;
    let run: Run = Rc::new(run);
    let enter = {
        let (run, ready) = (run.clone(), ready.clone());
        window.subscribe(&input, cx, move |input, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                let typed = input.read(cx).value().trim().to_owned();
                if !typed.is_empty() && ready() {
                    dismiss(window, cx);
                    run(typed, cx);
                }
            }
        })
    };
    show(
        Ask {
            title: title.into(),
            verb: verb.into(),
            destructive: false,
            cancel: true,
            preview: Rc::new(preview),
            note: None,
            name: Some(input.clone()),
            ready,
            run,
            focus,
            before,
            _enter: Some(enter),
        },
        cx,
    );
    // The preview follows the field.
    let host = asking(cx);
    cx.observe(&input, move |_, cx| host.update(cx, |_, cx| cx.notify()))
        .detach();
}

fn show(mut ask: Ask, cx: &mut App) {
    asking(cx).update(cx, |a, cx| {
        // Asked as a sheet closes (the picker's "new playlist…"): the
        // keyboard goes back, once this is answered, to what had it before
        // the sheet, not to the sheet going away.
        if let Some((_, before)) = a.restore.take() {
            ask.before = before;
        }
        a.ask = Some(ask);
        a.leaving_ask = None;
        cx.notify();
    });
}

/// Puts the question away. Whether there was one to put away: a question
/// already fading, its buttons still drawn, has nothing left to answer.
fn dismiss(window: &mut Window, cx: &mut App) -> bool {
    let Some((before, fading)) = asking(cx).update(cx, |a, cx| {
        cx.notify();
        let mut ask = a.ask.take()?;
        ask._enter = None;
        let mut before = ask.before.take();
        a.leaving_ask = Fading::start(cx).map(|f| (ask, f));
        if let Some(mut next) = a.told.pop_front() {
            next.before = before.take();
            before = next.focus.clone();
            a.ask = Some(next);
        }
        Some((before, a.leaving_ask.is_some()))
    }) else {
        return false;
    };
    match before {
        Some(before) => window.focus(&before, cx),
        // Nothing had the keyboard before: the field fading out does not
        // keep it.
        None => window.blur(cx),
    }
    if fading {
        let_go(cx);
    }
    true
}

/// The question being asked, over the window, for the shell to draw.
pub fn overlay(window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let host = asking(cx);
    let a = host.read(cx);
    // Put away, it is drawn where it stood as it fades, taking no keys.
    let (ask, fading) = match (&a.ask, &a.leaving_ask) {
        (Some(ask), _) => (ask, None),
        (None, Some((ask, fading))) => (ask, Some(fading.clone())),
        (None, None) => return None,
    };
    let live = fading.is_none();
    let look = Look::of(window, cx);
    let typed = ask
        .name
        .as_ref()
        .map(|i| i.read(cx).value().trim().to_owned());
    let lines = (ask.preview)(typed.as_deref().unwrap_or(""));
    let blocked = typed.as_ref().is_some_and(String::is_empty) || !(ask.ready)();
    let go = {
        let (run, name, ready) = (ask.run.clone(), ask.name.clone(), ask.ready.clone());
        move |window: &mut Window, cx: &mut App| {
            let typed = name
                .as_ref()
                .map(|i| i.read(cx).value().trim().to_owned())
                .unwrap_or_default();
            if name.is_some() && typed.is_empty() || !ready() {
                return;
            }
            if dismiss(window, cx) {
                run(typed, cx);
            }
        }
    };
    let go = Rc::new(go);
    let named = ask.name.is_some();
    let cancel = Button::new("ask-cancel", ButtonKind::Compact)
        .label("cancel")
        .on_click(|_, window, cx| {
            dismiss(window, cx);
        });
    let verb = {
        let go = go.clone();
        let kind = if ask.destructive {
            ButtonKind::Compact
        } else {
            ButtonKind::Prominent
        };
        Button::new("ask-go", kind)
            .label(ask.verb.as_ref())
            .destructive(ask.destructive)
            .disabled(blocked)
            .on_click(move |_, window, cx| go(window, cx))
    };
    let rows: Vec<AnyElement> = lines
        .into_iter()
        .map(|text| line(text, Tone::Ink, &look).into_any_element())
        .collect();
    let focus = ask.focus.clone().filter(|_| live);
    let scrim = scrim_leaving("ask", !live, &look, window)
        .key_context("Ask")
        .when_some(focus.as_ref(), |d, focus| d.track_focus(focus))
        .when(live, |d| {
            d.on_key_down(
                move |e: &KeyDownEvent, window, cx| match e.keystroke.key.as_str() {
                    "escape" => {
                        dismiss(window, cx);
                    }
                    "enter" if !named => go(window, cx),
                    _ => {}
                },
            )
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            Rise::new(
                panel(ask.title.as_ref(), &look).child(
                    body("ask-body", &look)
                        .head(head(
                            ask.title.as_ref(),
                            if ask.cancel {
                                vec![cancel.into_any_element(), verb.into_any_element()]
                            } else {
                                vec![verb.into_any_element()]
                            },
                            &look,
                        ))
                        .when_some(ask.name.as_ref(), |d, input| {
                            d.child(TextField::new(input).label("name"))
                        })
                        .children(rows)
                        .when_some(ask.note.clone(), |d, n| {
                            d.child(line(n, Tone::Muted, &look))
                        }),
                ),
            )
            .leaving(!live),
        );
    match fading {
        Some(fading) => Some(fading.draw(scrim)),
        None => Some(trapped(scrim, focus.as_ref(), cx)),
    }
}

/// A section of a sheet: its heading, its rows, and a footer saying what
/// they mean, a step off them as a form's is.
pub fn section(
    title: Option<&str>,
    rows: Vec<AnyElement>,
    footer: Option<SharedString>,
    look: &Look,
) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(look.space(Space::Xs))
        .when_some(title, |d, t| d.child(super::SectionHeader::new(t)))
        .children(rows)
        // The section's note stands a step off its rows, as a form's does.
        .when_some(footer, |d, f| {
            d.child(note(f, Tone::Muted, look).mt(look.space(Space::S)))
        })
}

/// A row a click acts on: what it is, a line beneath, and what trails, lit
/// under the pointer as the kit's controls are. The fill reaches past the
/// text by the space it is set in by, so the text lines up with the sheet's.
pub fn choice_row(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    detail: Option<SharedString>,
    trailing: Option<AnyElement>,
    look: &Look,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> ChoiceRow {
    ChoiceRow {
        id: id.into(),
        title: title.into(),
        detail,
        trailing,
        look: *look,
        on_click: Box::new(on_click),
    }
}

/// What a choice row runs when it is picked.
type OnChoose = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// A row a click acts on, made by `choice_row`.
#[derive(IntoElement)]
pub struct ChoiceRow {
    id: ElementId,
    title: SharedString,
    detail: Option<SharedString>,
    trailing: Option<AnyElement>,
    look: Look,
    on_click: OnChoose,
}

impl RenderOnce for ChoiceRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = &self.look;
        let inset = look.space(Space::S);
        super::lit_row(self.id, window, cx)
            .flex()
            .items_center()
            .justify_between()
            .gap(look.space(Space::M))
            .py(inset)
            .px(inset)
            .mx(-inset)
            .on_click(self.on_click)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(
                        div()
                            .text_role(TypeRole::Body, look)
                            .text_color(look.palette.ink.hsla())
                            .child(self.title),
                    )
                    .when_some(self.detail, |d, detail| {
                        d.child(note(detail, Tone::Muted, look))
                    }),
            )
            .children(self.trailing)
    }
}

/// A confirmation's panel body: its title with its buttons trailing (the
/// way out compact, then the verb, prominent, or compact in `bad` where it
/// destroys something), and what will happen.
pub fn confirmation(
    title: impl Into<SharedString>,
    message: impl Into<SharedString>,
    buttons: Vec<AnyElement>,
    look: &Look,
) -> Div {
    div()
        .flex()
        .flex_col()
        .child(head_data(title, buttons, look))
        .child(
            line(message, Tone::Muted, look)
                .px(look.space(Space::L))
                .pb(look.space(Space::L)),
        )
}

/// A sheet's body scrolled by the kit's `ScrollArea`, which keeps a field
/// being typed in clear of the keyboard: `body`'s sides, foot and gap around
/// `rows`, standing a step off what is held above it.
pub fn scroll_body(
    id: impl Into<ElementId>,
    rows: Vec<AnyElement>,
    look: &Look,
) -> super::ScrollArea {
    super::ScrollArea::new(
        id,
        div()
            .flex()
            .flex_col()
            .gap(look.space(Space::S))
            .px(look.space(Space::L))
            .pt(look.space(Space::M))
            .pb(look.space(Space::L))
            .children(rows),
    )
    .gives()
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::theme::KoanTheme;
    use core::prelude::v1::test;

    struct Tall {
        in_place: bool,
    }

    impl Render for Tall {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let look = Look::of(window, cx);
            let panel = panel("tall", &look)
                .debug_selector(|| "panel".into())
                .child(
                    body("body", &look)
                        .debug_selector(|| "body".into())
                        .child(div().h(px(20_000.0))),
                );
            div().size_full().child(if self.in_place {
                scrim_top("scrim", &look).child(Rise::in_place(panel))
            } else {
                scrim("scrim", &look, window).child(Rise::new(panel))
            })
        }
    }

    /// Draws a sheet taller than the window and checks it stops at `tallest`
    /// of the window's height, its body inside it.
    fn stays_inside(
        cx: &mut TestAppContext,
        touch: bool,
        reduce_motion: bool,
        in_place: bool,
        tallest: f32,
    ) {
        cx.update(|cx| {
            crate::theme::init(cx);
            cx.global_mut::<KoanTheme>().touch = touch;
            cx.set_reduce_motion(reduce_motion);
        });
        let (_view, ref mut cx) = cx.add_window_view(|_, _| Tall { in_place });
        let cx: &mut VisualTestContext = cx;
        if touch {
            cx.simulate_resize(size(px(402.), px(874.)));
        }
        cx.run_until_parked_with_frame();
        let height = cx.update(|window, _| window.viewport_size().height);
        let panel = cx.debug_bounds("panel").expect("the panel is drawn");
        let body = cx.debug_bounds("body").expect("the body is drawn");
        assert!(
            panel.size.height <= height * tallest,
            "{panel:?} in a window {height:?} tall"
        );
        assert!(panel.bottom() <= height, "{panel:?} runs past the foot");
        assert!(body.bottom() <= panel.bottom(), "{body:?} leaves {panel:?}");
    }

    struct Headed {
        bars: bool,
    }

    impl Render for Headed {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let look = Look::of(window, cx);
            let bar = |name: &'static str| div().debug_selector(move || name.into()).h(px(60.));
            div().size_full().child(
                scrim("scrim", &look, window).child(
                    panel("headed", &look)
                        .debug_selector(|| "panel".into())
                        .child(
                            body("body", &look)
                                .debug_selector(|| "body".into())
                                .when(self.bars, |b| b.head(bar("head")).foot(bar("foot")))
                                .child(
                                    div()
                                        .flex_none()
                                        .debug_selector(|| "rows".into())
                                        .h(px(20_000.)),
                                ),
                        ),
                ),
            )
        }
    }

    /// The body runs under its head and foot, its content starting where the
    /// head ends, and passes beneath the head as it scrolls.
    #[gpui::test]
    fn a_body_scrolls_beneath_its_head_and_foot(cx: &mut TestAppContext) {
        cx.update(crate::theme::init);
        let (_, ref mut cx) = cx.add_window_view(|_, _| Headed { bars: true });
        let cx: &mut VisualTestContext = cx;
        for _ in 0..3 {
            cx.update(|window, _| window.refresh());
            cx.run_until_parked_with_frame();
        }
        let of = |cx: &mut VisualTestContext, name: &'static str| {
            cx.debug_bounds(name).expect("it is drawn")
        };
        let (panel, head, foot) = (of(cx, "panel"), of(cx, "head"), of(cx, "foot"));
        let (body, rows) = (of(cx, "body"), of(cx, "rows"));
        assert!(head.top() - panel.top() <= px(2.), "{head:?} in {panel:?}");
        assert!(
            panel.bottom() - foot.bottom() <= px(2.),
            "{foot:?} in {panel:?}"
        );
        assert_eq!(body.top(), head.top());
        assert_eq!(body.bottom(), foot.bottom());
        assert_eq!(rows.top(), head.bottom() + crate::components::ring_reach());
        cx.simulate_event(gpui::ScrollEvent {
            position: body.center(),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-200.))),
            source: gpui::ScrollSource::Pointer,
            ..Default::default()
        });
        cx.run_until_parked_with_frame();
        assert!(of(cx, "rows").top() < of(cx, "head").top());
    }

    #[gpui::test]
    fn a_tall_sheet_stays_inside_the_window(cx: &mut TestAppContext) {
        stays_inside(cx, false, false, false, TALLEST);
    }

    #[gpui::test]
    fn a_tall_sheet_hung_near_the_top_stays_inside_the_window(cx: &mut TestAppContext) {
        stays_inside(cx, false, false, true, TALLEST);
    }

    #[gpui::test]
    fn a_tall_sheet_stays_inside_a_phone(cx: &mut TestAppContext) {
        stays_inside(cx, true, false, false, 1.0);
    }

    #[gpui::test]
    fn a_tall_sheet_stays_inside_a_phone_without_motion(cx: &mut TestAppContext) {
        stays_inside(cx, true, true, false, 1.0);
    }

    struct Asker {
        focus: FocusHandle,
    }

    impl Render for Asker {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .track_focus(&self.focus)
                .children(overlay(window, cx))
        }
    }

    /// A question put away with Escape gives the keyboard back to what
    /// asked, so a sheet that asked goes on taking its keys.
    #[gpui::test]
    fn the_keyboard_goes_back_to_what_asked(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::theme::init(cx);
        });
        let (asker, ref mut cx) = cx.add_window_view(|_, cx| Asker {
            focus: cx.focus_handle(),
        });
        let cx: &mut VisualTestContext = cx;
        let focus = asker.read_with(cx, |a, _| a.focus.clone());
        cx.update(|window, cx| {
            window.focus(&focus, cx);
            confirm(
                Confirm {
                    title: "replace the queue".into(),
                    verb: "replace".into(),
                    destructive: true,
                    lines: vec!["3 tracks come off the queue.".into()],
                    note: None,
                },
                window,
                cx,
                |_| {},
            );
        });
        let host = cx.update(|_, cx| asking(cx));
        cx.update(|_, cx| host.update(cx, |_, cx| cx.notify()));
        cx.run_until_parked_with_frame();
        assert!(!cx.update(|window, _| focus.is_focused(window)));
        cx.simulate_keystrokes("escape");
        cx.run_until_parked_with_frame();
        assert!(cx.update(|_, cx| host.read(cx).ask.is_none()));
        assert!(cx.update(|window, _| focus.is_focused(window)));
    }

    /// A question fading out still draws its verb, which a screen reader or
    /// the keyboard can reach past the pointer's cover; answering it again
    /// runs nothing, so a destructive action happens once.
    #[gpui::test]
    fn a_fading_question_answers_once(cx: &mut TestAppContext) {
        use std::cell::Cell;

        use gpui::accesskit::Action;

        use crate::components::testing::{act, redraw, stage, tree};

        let runs = Rc::new(Cell::new(0));
        let (_, ref mut cx) = stage(cx, |window, cx| {
            overlay(window, cx)
                .map(|element| vec![("ask", element)])
                .unwrap_or_default()
        });
        cx.update(|window, cx| {
            let runs = runs.clone();
            confirm(
                Confirm {
                    title: "replace the queue".into(),
                    verb: "replace".into(),
                    destructive: true,
                    lines: vec!["3 tracks come off the queue.".into()],
                    note: None,
                },
                window,
                cx,
                move |_| runs.set(runs.get() + 1),
            );
        });
        redraw(cx);
        act(cx, "replace", Action::Click);
        assert_eq!(runs.get(), 1);
        redraw(cx);
        let fading = tree(cx)["nodes"]
            .as_object()
            .is_some_and(|nodes| nodes.values().any(|n| n["aria"]["label"] == "replace"));
        assert!(fading, "the question fades out where it stood");
        act(cx, "replace", Action::Click);
        assert_eq!(runs.get(), 1, "a fading question ran its action again");
    }

    /// A question fading out is drawn inert: a click on the window beneath
    /// lands at once, and Tab never reaches its buttons.
    #[gpui::test]
    fn a_fading_question_leaves_the_window_its_input(cx: &mut TestAppContext) {
        use std::cell::Cell;

        use gpui::accesskit::Action;

        use crate::components::testing::{act, bounds, click_at, redraw, stage, tree};

        let clicks = Rc::new(Cell::new(0));
        let page_focus = cx.update(|cx| cx.focus_handle().tab_stop(true));
        let (_, ref mut cx) = stage(cx, {
            let (clicks, page_focus) = (clicks.clone(), page_focus.clone());
            move |window, cx| {
                let clicks = clicks.clone();
                let page = div()
                    .id("page")
                    .size(px(200.))
                    .track_focus(&page_focus)
                    .on_click(move |_, _, _| clicks.set(clicks.get() + 1))
                    .into_any_element();
                // The question over the page, as a window draws it.
                let window_like = div()
                    .relative()
                    .size(px(400.))
                    .child(page)
                    .children(overlay(window, cx))
                    .into_any_element();
                vec![("window", window_like)]
            }
        });
        cx.update(|window, cx| {
            confirm(
                Confirm {
                    title: "replace the queue".into(),
                    verb: "replace".into(),
                    destructive: true,
                    lines: vec!["3 tracks come off the queue.".into()],
                    note: None,
                },
                window,
                cx,
                |_| {},
            );
        });
        redraw(cx);
        act(cx, "cancel", Action::Click);
        redraw(cx);
        let fading = tree(cx)["nodes"]
            .as_object()
            .is_some_and(|nodes| nodes.values().any(|n| n["aria"]["label"] == "replace"));
        assert!(fading, "the question fades out where it stood");
        let at = bounds(cx, "window").origin + point(px(100.), px(100.));
        click_at(cx, at);
        assert_eq!(clicks.get(), 1, "the fading question took the click");
        // The page is the window's one stop while the question fades.
        for _ in 0..4 {
            cx.update(|window, cx| window.focus_next(cx));
            cx.run_until_parked_with_frame();
            assert!(
                cx.update(|window, _| page_focus.is_focused(window)),
                "tab entered the fading question"
            );
        }
    }

    /// News told over the window has only its one answer, and goes with it.
    #[gpui::test]
    fn told_news_goes_with_its_one_answer(cx: &mut TestAppContext) {
        use gpui::accesskit::Action;

        use crate::components::testing::{act, redraw, stage, tree};

        let (_, ref mut cx) = stage(cx, |window, cx| {
            overlay(window, cx)
                .map(|element| vec![("ask", element)])
                .unwrap_or_default()
        });
        cx.update(|window, cx| {
            tell(
                "playlist not made",
                vec!["the library is busy".into()],
                window,
                cx,
            )
        });
        redraw(cx);
        let labels: Vec<String> = tree(cx)["nodes"]
            .as_object()
            .expect("nodes")
            .values()
            .filter_map(|n| n["aria"]["label"].as_str().map(str::to_owned))
            .collect();
        assert!(labels.iter().any(|l| l == "ok"), "{labels:?}");
        assert!(!labels.iter().any(|l| l == "cancel"), "{labels:?}");
        act(cx, "ok", Action::Click);
        let host = cx.update(|_, cx| asking(cx));
        assert!(cx.update(|_, cx| host.read(cx).ask.is_none()));
    }

    /// News told while a question is open waits for it: the question keeps
    /// what was typed, and the news follows once it is answered.
    #[gpui::test]
    fn news_waits_for_the_question_open(cx: &mut TestAppContext) {
        use gpui::accesskit::Action;

        use crate::components::testing::{act, redraw, stage, tree};

        let labels = |cx: &mut VisualTestContext| -> Vec<String> {
            tree(cx)["nodes"]
                .as_object()
                .expect("nodes")
                .values()
                .filter_map(|n| n["aria"]["label"].as_str().map(str::to_owned))
                .collect()
        };
        let (_, ref mut cx) = stage(cx, |window, cx| {
            overlay(window, cx)
                .map(|element| vec![("ask", element)])
                .unwrap_or_default()
        });
        cx.update(|window, cx| {
            confirm(
                Confirm {
                    title: "delete the playlist".into(),
                    verb: "delete".into(),
                    destructive: true,
                    lines: vec!["It goes.".into()],
                    note: None,
                },
                window,
                cx,
                |_| {},
            );
            tell("not added", vec!["the library is busy".into()], window, cx);
        });
        redraw(cx);
        let now = labels(cx);
        assert!(now.iter().any(|l| l == "delete"), "{now:?}");
        assert!(!now.iter().any(|l| l == "ok"), "{now:?}");
        act(cx, "cancel", Action::Click);
        redraw(cx);
        let now = labels(cx);
        assert!(now.iter().any(|l| l == "ok"), "{now:?}");
    }

    /// A question nobody asked for waits for the one open, and is put once
    /// however often it is raised meanwhile.
    #[gpui::test]
    fn an_offer_waits_for_the_question_open(cx: &mut TestAppContext) {
        use crate::components::testing::stage;

        let question = |title: &str| Confirm {
            title: title.to_owned().into(),
            verb: "go".into(),
            destructive: false,
            lines: vec![],
            note: None,
        };
        let (_, ref mut cx) = stage(cx, |_, _| vec![]);
        cx.update(|window, cx| {
            confirm(question("asked"), window, cx, |_| {});
            offer(question("raised"), window, cx, |_| {});
            offer(question("raised"), window, cx, |_| {});
            let open = |cx: &mut App| {
                let host = asking(cx);
                host.read(cx).ask.as_ref().map(|ask| ask.title.to_string())
            };
            assert_eq!(open(cx).as_deref(), Some("asked"));
            dismiss(window, cx);
            assert_eq!(open(cx).as_deref(), Some("raised"));
            dismiss(window, cx);
            assert_eq!(open(cx), None);
        });
    }

    struct Both {
        focus: FocusHandle,
    }

    impl Render for Both {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .track_focus(&self.focus)
                .children(presented(window, cx))
                .children(overlay(window, cx))
        }
    }

    /// A question asked as a sheet closes, with nothing drawn between, gives
    /// the keyboard back to what had it before the sheet.
    #[gpui::test]
    fn a_question_from_a_closing_sheet_gives_the_page_its_keys_back(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::theme::init(cx);
        });
        let (both, ref mut cx) = cx.add_window_view(|_, cx| Both {
            focus: cx.focus_handle(),
        });
        let cx: &mut VisualTestContext = cx;
        let page = both.read_with(cx, |b, _| b.focus.clone());
        let redraw = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| both.update(cx, |_, cx| cx.notify()));
            cx.run_until_parked_with_frame();
        };
        cx.update(|window, cx| {
            window.focus(&page, cx);
            let panel = cx.new(|_| Panel);
            present(panel, window, cx);
        });
        redraw(cx);
        cx.update(|window, cx| {
            close(cx);
            name(
                "new playlist",
                "create",
                "",
                |_| Vec::new(),
                window,
                cx,
                |_, _| {},
            );
        });
        redraw(cx);
        assert!(!cx.update(|window, _| page.is_focused(window)));
        cx.simulate_keystrokes("escape");
        redraw(cx);
        assert!(cx.update(|window, _| page.is_focused(window)));
    }

    struct Presenter {
        focus: FocusHandle,
    }

    impl Render for Presenter {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .track_focus(&self.focus)
                .children(presented(window, cx))
        }
    }

    struct Panel;

    impl Render for Panel {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full()
        }
    }

    /// A sheet presented over the window goes with Escape, as its cancel
    /// does, and gives the keyboard back to what presented it.
    #[gpui::test]
    fn a_presented_sheet_goes_with_escape(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::theme::init(cx);
        });
        let (presenter, ref mut cx) = cx.add_window_view(|_, cx| Presenter {
            focus: cx.focus_handle(),
        });
        let cx: &mut VisualTestContext = cx;
        let focus = presenter.read_with(cx, |p, _| p.focus.clone());
        cx.update(|window, cx| {
            window.focus(&focus, cx);
            let panel = cx.new(|_| Panel);
            present(panel, window, cx);
        });
        let host = cx.update(|_, cx| asking(cx));
        cx.update(|_, cx| presenter.update(cx, |_, cx| cx.notify()));
        cx.run_until_parked_with_frame();
        assert!(cx.update(|_, cx| host.read(cx).sheet.is_some()));
        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| presenter.update(cx, |_, cx| cx.notify()));
        cx.run_until_parked_with_frame();
        assert!(cx.update(|_, cx| host.read(cx).sheet.is_none()));
        assert!(cx.update(|window, _| focus.is_focused(window)));
    }

    /// A sheet busy with something it must see through stays through
    /// Escape, and goes with it again once it lets go.
    #[gpui::test]
    fn a_held_sheet_stays_through_escape(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::theme::init(cx);
        });
        let (presenter, ref mut cx) = cx.add_window_view(|_, cx| Presenter {
            focus: cx.focus_handle(),
        });
        let cx: &mut VisualTestContext = cx;
        let focus = presenter.read_with(cx, |p, _| p.focus.clone());
        cx.update(|window, cx| {
            window.focus(&focus, cx);
            let panel = cx.new(|_| Panel);
            present(panel, window, cx);
            hold(true, cx);
        });
        let host = cx.update(|_, cx| asking(cx));
        let redraw = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| presenter.update(cx, |_, cx| cx.notify()));
            cx.run_until_parked_with_frame();
        };
        redraw(cx);
        cx.simulate_keystrokes("escape");
        redraw(cx);
        assert!(
            cx.update(|_, cx| host.read(cx).sheet.is_some()),
            "held, it stays"
        );
        cx.update(|_, cx| hold(false, cx));
        cx.simulate_keystrokes("escape");
        redraw(cx);
        assert!(
            cx.update(|_, cx| host.read(cx).sheet.is_none()),
            "let go, it goes"
        );
    }
}
