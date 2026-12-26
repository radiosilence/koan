//! The toolbar: its items placed leading, in the middle or trailing, as
//! SwiftUI's `ToolbarItem` placements are, at the toolbar's height and gaps;
//! and the toolbar button, a glyph in a 36-point cell.

use gpui::prelude::*;
use gpui::*;

use super::{Button, ButtonKind};
use crate::theme::{Icon, KoanStyled, KoanTheme, Look};

/// The toolbar's figures, the Mac's unified toolbar measured at 2x: 52
/// tall, its buttons 36-point cells. Gaps are fixed points, as AppKit's.
pub struct ToolbarMetrics;

impl ToolbarMetrics {
    pub const HEIGHT: Pixels = px(TOOLBAR_HEIGHT);
    /// From the toolbar's edges to its first and last cells.
    pub const INSET: Pixels = px(8.);
    /// Between separate items: sidebar, back and forward; select and lyrics.
    pub const ITEM_GAP: Pixels = px(8.);
    /// Between the buttons of one group: a page's filters and sort.
    pub const GROUP_GAP: Pixels = px(2.);
    /// The fixed spacer between groups: the filter field and the buttons
    /// after it, the buttons and the selection's controls.
    pub const SPACER: Pixels = px(16.);
    /// The filter field, from its glyph to the end of its text.
    pub const FIELD: Pixels = px(167.);
    /// The narrowest the filter field gets in a narrow page column, before
    /// any of the toolbar's buttons go.
    pub const FIELD_MIN: Pixels = px(64.);
    /// The filter field's height to click: a toolbar button's.
    pub const FIELD_HIT: Pixels = crate::theme::TOOLBAR_BUTTON;
    /// Between the filter field's glyph and its text.
    pub const FIELD_GLYPH_GAP: Pixels = px(10.);
    /// The window's own buttons (the Mac's traffic lights), 14 tall,
    /// centred on the toolbar.
    pub const WINDOW_BUTTONS_ORIGIN: Point<Pixels> = Point {
        x: px(20.),
        y: px((TOOLBAR_HEIGHT - 14.) / 2.),
    };
}

/// The toolbar's height, in points.
pub const TOOLBAR_HEIGHT: f32 = 52.0;

/// The room the window's own buttons take where they sit over the app (the
/// Mac's traffic lights, at the toolbar's height); none where the window
/// has a title bar or the toolbar draws them.
#[cfg(target_os = "macos")]
pub const WINDOW_BUTTONS: Size<Pixels> = Size {
    width: px(86.),
    height: px(TOOLBAR_HEIGHT),
};
#[cfg(not(target_os = "macos"))]
pub const WINDOW_BUTTONS: Size<Pixels> = Size {
    width: px(0.),
    height: px(0.),
};

/// A toolbar: items leading, in the middle and trailing, at the toolbar's
/// height and gaps.
#[derive(IntoElement, Default)]
pub struct Toolbar {
    inset: Pixels,
    leading: Vec<AnyElement>,
    principal: Option<AnyElement>,
    trailing: Vec<AnyElement>,
    flush: bool,
}

impl Toolbar {
    /// An empty toolbar.
    pub fn new() -> Self {
        Self::default()
    }

    /// No ground and no rule: a bar the page runs under, as in a `BlurHeader`,
    /// which asks for it itself.
    pub fn flush(mut self) -> Self {
        self.flush = true;
        self
    }

    /// The window's own buttons sit over the toolbar's leading edge (the
    /// sidebar they otherwise sit over is hidden): it leaves them their room.
    pub fn under_window_buttons(mut self, under: bool) -> Self {
        self.inset = if under { WINDOW_BUTTONS.width } else { px(0.) };
        self
    }

    /// At the leading edge: back and forward, the sidebar's toggle.
    pub fn leading(mut self, item: impl IntoElement) -> Self {
        self.leading.push(item.into_any_element());
        self
    }

    /// Filling the middle: the page's title, or bare space that moves the
    /// window.
    pub fn principal(mut self, item: impl IntoElement) -> Self {
        self.principal = Some(item.into_any_element());
        self
    }

    /// At the trailing edge: the lyrics toggle, the window's own buttons.
    pub fn trailing(mut self, item: impl IntoElement) -> Self {
        self.trailing.push(item.into_any_element());
        self
    }
}

impl RenderOnce for Toolbar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = Look::of(window, cx);
        super::accessible(div().id("toolbar"), gpui::Role::Toolbar, None)
            .h(ToolbarMetrics::HEIGHT)
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .pl(self.inset + ToolbarMetrics::INSET)
            .pr(ToolbarMetrics::INSET)
            .gap(ToolbarMetrics::ITEM_GAP)
            // With the wash under the whole window the toolbar has no
            // ground; otherwise it is on `bg`. Neither has a rule under it.
            .when(!self.flush && !KoanTheme::washes_window(cx), |d| {
                d.bg(look.palette.bg.hsla())
            })
            .children(self.leading)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .children(self.principal),
            )
            .children(
                self.trailing
                    .into_iter()
                    .map(|item| super::OnPicture::trailing(item, window, cx)),
            )
    }
}

/// The page's name in the toolbar's middle, in the app's words: what says
/// which page this is when the sidebar, which otherwise does, is hidden.
#[derive(IntoElement)]
pub struct ToolbarTitle {
    title: SharedString,
}

impl ToolbarTitle {
    /// A title in the toolbar's middle, an app word drawn lowercase.
    pub fn new(title: impl AsRef<str>) -> Self {
        Self {
            title: crate::theme::label(title),
        }
    }
}

impl RenderOnce for ToolbarTitle {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = Look::of(window, cx);
        div()
            .min_w_0()
            .truncate()
            .text_role(crate::theme::TypeRole::Body, &look)
            .text_color(look.palette.strong.hsla())
            .child(self.title)
    }
}

/// What a page puts in the toolbar, in groups as the Mac's toolbar items:
/// the filter field, then its buttons a fixed spacer after it, 2 points
/// apart, then the selection's controls a spacer further on. Pages declare
/// the groups; the spacing is the toolbar's.
#[derive(IntoElement, Default)]
pub struct ToolbarGroup {
    groups: Vec<Vec<AnyElement>>,
    fills: bool,
}

impl ToolbarGroup {
    /// A group of toolbar items with no items yet.
    pub fn new() -> Self {
        Self {
            groups: vec![Vec::new()],
            fills: false,
        }
    }

    /// Under touch, as wide as the row holding it, for a filter field among
    /// its items to take what the buttons leave: a phone's controls row.
    pub fn fills(mut self) -> Self {
        self.fills = true;
        self
    }

    /// Starts a new group, a fixed spacer after the last.
    pub fn spacer(mut self) -> Self {
        if self.groups.last().is_some_and(|g| !g.is_empty()) {
            self.groups.push(Vec::new());
        }
        self
    }

    /// What is picked and what can be done to it, each part an item of the
    /// row a spacer apart.
    pub fn selection(mut self, selection: ToolbarSelection) -> Self {
        self = self.child(PickedFigure::Count(selection.count));
        if let Some(length) = selection.length {
            self = self.child(PickedFigure::Length(length));
        }
        for action in selection.actions {
            self = self.spacer().child(div().flex_none().child(action));
        }
        self
    }
}

impl ParentElement for ToolbarGroup {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        if self.groups.is_empty() {
            self.groups.push(Vec::new());
        }
        self.groups.last_mut().unwrap().extend(elements);
    }
}

impl RenderOnce for ToolbarGroup {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let touch = Look::of(window, cx).touch;
        // One row, the groups apart by a fixed spacer: every item is the
        // row's own, so when the toolbar is narrow a filter field gives up
        // its width down to its minimum while buttons and spacers keep
        // theirs. Nested rows would each count the field's whole measure as
        // the least they can be, and shrinking them would squeeze the
        // buttons' rows too. The row itself may shrink below its content
        // (`min_w_0`) for the same reason.
        let spacer = ToolbarMetrics::SPACER - ToolbarMetrics::GROUP_GAP * 2.;
        let mut items: Vec<AnyElement> = Vec::new();
        for group in self.groups.into_iter().filter(|g| !g.is_empty()) {
            if !items.is_empty() {
                items.push(div().flex_none().w(spacer).into_any_element());
            }
            items.extend(group);
        }
        div()
            .flex_shrink_1()
            // A filling group grows to its row's width under touch.
            .when(touch && self.fills, |row| row.flex_1())
            .min_w_0()
            .flex()
            .items_center()
            .gap(ToolbarMetrics::GROUP_GAP)
            .children(items)
    }
}

/// A toolbar's button: the glyph in `ink` in a 36-point cell with no ground.
/// Only its colour answers: `strong` under the pointer, the accent pressed,
/// arriving at once and fading on leaving. Selected it rests at `strong` and
/// the pointer takes it to the accent. The word takes its place with icons
/// off.
#[derive(IntoElement)]
pub struct ToolbarButton {
    button: Button,
}

impl ToolbarButton {
    /// `label` names it to VoiceOver, and is drawn with icons off.
    pub fn new(id: impl Into<ElementId>, icon: Icon, label: impl AsRef<str>) -> Self {
        Self {
            button: Button::new(id, ButtonKind::Toolbar).icon(icon).label(label),
        }
    }

    /// Dimmed and taking no press.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.button = self.button.disabled(disabled);
        self
    }

    /// The tooltip: what it does and its keys, "back (⌘[)".
    pub fn help(mut self, help: impl Into<SharedString>) -> Self {
        self.button = self.button.help(help);
        self
    }

    /// Drawn on, in `strong`: a toggle that is on, or a menu or panel it
    /// opened that is showing.
    pub fn selected(mut self, selected: bool) -> Self {
        self.button = self.button.selected(selected);
        self
    }

    /// What a press does.
    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.button = self.button.on_click(handler);
        self
    }
}

/// A popover's trigger: drawn pressed while what it opened shows.
impl super::Selectable for ToolbarButton {
    fn selected(self, selected: bool) -> Self {
        ToolbarButton::selected(self, selected)
    }
}

impl RenderOnce for ToolbarButton {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        self.button
    }
}

/// Closes the menu a `ToolbarMenu` opened: what a row runs before its action.
pub type Dismiss = std::rc::Rc<dyn Fn(&mut Window, &mut App)>;

type Content = std::rc::Rc<dyn Fn(Dismiss, &mut Window, &mut App) -> super::MenuPanel>;

/// A toolbar button that opens a menu panel under it: a page's ⋯, a sort.
/// Drawn pressed while the menu shows.
#[derive(IntoElement)]
pub struct ToolbarMenu {
    id: ElementId,
    button: ToolbarButton,
    content: Content,
}

impl ToolbarMenu {
    /// `content` builds the panel each time it opens; its rows call the
    /// `Dismiss` they are given before they act.
    pub fn new(
        id: impl Into<ElementId>,
        button: ToolbarButton,
        content: impl Fn(Dismiss, &mut Window, &mut App) -> super::MenuPanel + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            button,
            content: std::rc::Rc::new(content),
        }
    }
}

impl RenderOnce for ToolbarMenu {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let content = self.content;
        super::opens_panel(self.id, self.button, move |dismiss, window, cx| {
            content(dismiss, window, cx).into_any_element()
        })
    }
}

/// A word that opens a panel (`opens_panel`): a filter's value, "add to
/// playlist". `control`, `muted`, `ink` under the pointer and while open.
#[derive(IntoElement)]
pub struct TextTrigger {
    id: ElementId,
    label: SharedString,
    open: bool,
}

impl TextTrigger {
    /// `label` is data or the app's words, kept as given.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            open: false,
        }
    }
}

impl super::Selectable for TextTrigger {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }
}

impl RenderOnce for TextTrigger {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = Look::of(window, cx);
        let ink = look.palette.ink.hsla();
        div()
            .id(self.id)
            .cursor_pointer()
            .text_role(crate::theme::TypeRole::Control, &look)
            .text_color(if self.open || look.touch {
                ink
            } else {
                look.palette.muted.hsla()
            })
            .hover(move |s| s.text_color(ink))
            .child(self.label)
    }
}

/// What a page holds, said in the toolbar while the header that says it is
/// scrolled away (`RowListState::lead_shown`): "42 tracks · 2:51:07", in
/// `muted`, cut short where the toolbar is narrow.
#[derive(IntoElement)]
pub struct ToolbarSummary {
    summary: SharedString,
}

impl ToolbarSummary {
    /// `summary` is a figure or two, kept as given.
    pub fn new(summary: impl Into<SharedString>) -> Self {
        Self {
            summary: summary.into(),
        }
    }
}

impl RenderOnce for ToolbarSummary {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = Look::of(window, cx);
        div()
            .min_w_0()
            .truncate()
            .text_role(crate::theme::TypeRole::Meta, &look)
            .text_color(look.palette.muted.hsla())
            .child(self.summary)
    }
}

/// What a toolbar says while things are picked, the Mac's selection bar: how
/// many, in `ink`, then what can be done to them as text buttons in the
/// accent, the toolbar's group spacing between each. A page's group takes it
/// (`ToolbarGroup::selection`).
pub struct ToolbarSelection {
    count: SharedString,
    length: Option<SharedString>,
    actions: Vec<AnyElement>,
}

impl ToolbarSelection {
    /// `count` says how many: "3 selected".
    pub fn new(count: impl Into<SharedString>) -> Self {
        Self {
            count: count.into(),
            length: None,
            actions: Vec::new(),
        }
    }

    /// How long they last together, after the count: "12:34". Where the
    /// toolbar is narrow this is cut short, never the count or a button.
    pub fn lasting(mut self, length: Option<String>) -> Self {
        self.length = length.map(|length| format!(" · {length}").into());
        self
    }

    /// `label` is lowercased with the theme's other labels.
    pub fn action(
        mut self,
        id: impl Into<ElementId>,
        label: impl AsRef<str>,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.actions.push(
            Button::new(id, ButtonKind::Text)
                .label(label)
                .tone(crate::theme::Tone::Accent)
                .on_click(on_click)
                .into_any_element(),
        );
        self
    }
}

/// What a selection says of what is picked.
#[derive(IntoElement)]
enum PickedFigure {
    /// How many, always whole.
    Count(SharedString),
    /// How long they last, cut short where there is no room for it.
    Length(SharedString),
}

impl RenderOnce for PickedFigure {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = Look::of(window, cx);
        let figure = div()
            .text_role(crate::theme::TypeRole::Meta, &look)
            .text_color(look.palette.ink.hsla());
        match self {
            Self::Count(count) => {
                #[cfg(test)]
                let figure = figure.debug_selector(|| "picked-count".into());
                figure.flex_none().whitespace_nowrap().child(count)
            }
            Self::Length(length) => {
                #[cfg(test)]
                let figure = figure.debug_selector(|| "picked-length".into());
                // One line of text with the count: the row's gap is taken back.
                figure
                    .ml(-ToolbarMetrics::GROUP_GAP)
                    .min_w_0()
                    .truncate()
                    .child(length)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use core::prelude::v1::test;

    struct Bar {
        width: Pixels,
    }

    impl Render for Bar {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(self.width).child(
                Toolbar::new()
                    .leading(ToolbarButton::new("back", Icon::Back, "back"))
                    .principal(div().id("drag").size_full())
                    .trailing(
                        ToolbarGroup::new()
                            .selection(
                                ToolbarSelection::new("3 selected")
                                    .lasting(Some("1:02:34".into()))
                                    .action("remove", "remove", |_, _, _| {}),
                            )
                            .spacer()
                            .child(
                                div()
                                    .flex_none()
                                    .debug_selector(|| "sort".into())
                                    .child(ToolbarButton::new("sort", Icon::Sort, "sort")),
                            ),
                    ),
            )
        }
    }

    /// In a narrow toolbar a selection's length gives way, and its count and
    /// buttons stay whole and clear of what is after them.
    #[gpui::test]
    fn a_selections_length_gives_way_before_its_buttons(cx: &mut TestAppContext) {
        cx.update(crate::theme::init);
        let (bar, ref mut cx) = cx.add_window_view(|_, _| Bar { width: px(600.) });
        let at = |width: f32, cx: &mut VisualTestContext| {
            bar.update(cx, |bar, cx| {
                bar.width = px(width);
                cx.notify();
            });
            cx.run_until_parked_with_frame();
            ["picked-count", "picked-length", "sort"].map(|name| cx.debug_bounds(name).expect(name))
        };
        let whole = at(600., cx);
        // The back button and the gaps before what trails are 60 points;
        // half the length short of holding the rest whole.
        let spare = whole[0].left() - px(60.);
        let width = 600. - f32::from(spare + whole[1].size.width / 2.);
        let narrow = at(width, cx);
        assert_eq!(whole[0].size.width, narrow[0].size.width, "the count");
        assert!(
            narrow[1].size.width > px(0.) && narrow[1].size.width < whole[1].size.width,
            "the length kept its measure or went altogether: {:?}",
            narrow[1]
        );
        // What stands between the length and the button after it is the
        // selection's own button.
        assert_eq!(
            whole[2].left() - whole[1].right(),
            narrow[2].left() - narrow[1].right(),
            "the selection's button gave up width"
        );
        assert!(narrow[2].right() <= px(width), "cut off: {:?}", narrow[2]);
    }
}
