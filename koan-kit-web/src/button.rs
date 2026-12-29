//! A button: what it says, how much it weighs, and what it does.
//!
//! One type draws every action, so a request, a link, a command and a submit all look and behave alike. What a
//! button does decides its markup: a request carries its URL in `data-url` and a constant expression that reads it,
//! with the busy signal of that request on the button; a question first opens the page's [`Confirm`](crate::Confirm);
//! a command opens or closes a dialog through `commandfor`, with no script; a link is an `<a>` with a real `href`, so a
//! modified click is the browser's.

use std::fmt;

use crate::action::{Busy, Method};
use crate::arg::{Flag, Text, address};
use crate::attrs::{Attrs, attribute, component};
use crate::icon::Glyph;
use crate::sheet::{CONFIRM_ID, OPEN_CONFIRM};

/// How much a button weighs on its page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Weight {
    /// Filled with the accent: the one main action of a page, a card or a form.
    Primary,
    /// Outlined: a button's weight unless the page says otherwise, and every action repeated down a long list.
    #[default]
    Bordered,
    /// The label alone, a step up from the text around it.
    Standard,
    /// A bar's text button: muted until hovered.
    Quiet,
    /// Goes somewhere, or a lesser action inline with text: underlined.
    Link,
    /// Laid over a picture or a video, on a veil of the ground so it reads whatever is under it: the arrows between
    /// pictures, a video's start. A glyph alone takes a 48-pixel target, since a picture gives no edge to aim by.
    Over,
}

impl Weight {
    /// The kit's class, or none for the bordered default, which is `<button>` as the kit draws it.
    fn class(self) -> Option<&'static str> {
        match self {
            Self::Primary => Some("primary"),
            Self::Bordered => None,
            Self::Standard => Some("standard"),
            Self::Quiet => Some("quiet"),
            Self::Link => Some("link"),
            Self::Over => Some("over"),
        }
    }

    /// The size a glyph is drawn at beside the label: 1.2 times the label's type, as the stroke rule assumes.
    fn glyph_px(self) -> f64 {
        match self {
            Self::Primary => 18.0,
            Self::Standard => 16.8,
            Self::Bordered | Self::Quiet | Self::Link | Self::Over => 15.6,
        }
    }
}

/// What a button does when pressed.
#[derive(Clone, Debug, Default)]
enum Act<'a> {
    /// Nothing the kit wires: the app's own `.datastar()` or script, or a placeholder.
    #[default]
    Nothing,
    /// Submits its form, busy while the form's request runs when the form is a [`Form`](crate::Form).
    Submit(Option<Busy>),
    /// Goes to `href`, drawn as an `<a>`.
    Link(Text<'a>),
    /// Sends a request, after a question or a preview when one is set.
    Request {
        method: Method,
        url: Text<'a>,
        ask: Option<Ask<'a>>,
    },
    /// Opens or closes the dialog, drawer or menu with this id, with no script.
    Command {
        command: &'static str,
        target: Text<'a>,
        /// What it opens, as `aria-haspopup` has it, where the platform does not say.
        popup: Option<&'static str>,
    },
}

/// What a button asks before its request goes.
#[derive(Clone, Debug)]
struct Ask<'a> {
    question: Text<'a>,
    yes: Text<'a>,
    preview: Text<'a>,
}

/// A button, or a link drawn as one: `kit::Button::primary("connect").post(url)`.
///
/// Its weight is its constructor; [`bad`](Self::bad), [`fill`](Self::fill) and an [`icon`](Self::icon) qualify it,
/// and one action says what it does: [`post`](Self::post), [`get`](Self::get), [`href`](Self::href),
/// [`opens`](Self::opens), [`closes`](Self::closes) or [`submit`](Self::submit). A request can ask first, with
/// [`confirm`](Self::confirm) or [`preview`](Self::preview).
#[must_use = "a button draws nothing until it is rendered"]
#[derive(Clone, Debug, askama::Template)]
#[template(path = "button.html")]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a prop of its own, as HTML's boolean attributes are"
)]
pub struct Button<'a> {
    label: Text<'a>,
    weight: Weight,
    bad: bool,
    fill: bool,
    busy: bool,
    disabled: bool,
    autofocus: bool,
    icon: Option<Glyph>,
    icon_only: bool,
    /// How many of what it opens there are, or empty.
    count: Text<'a>,
    named: Option<(&'static str, Text<'a>)>,
    act: Act<'a>,
    /// A question given before the request it guards.
    pending: Option<Ask<'a>>,
    /// A line under the question, and whether yes is destructive whatever this button's tone.
    detail: Text<'a>,
    yes_bad: bool,
    /// The busy signal's key, when it is not the request.
    busy_key: Text<'a>,
    /// The id of the form whose fields its request sends.
    form: Text<'a>,
    /// A link that loads its page in place.
    in_place: bool,
    /// Drawn at the size of a compact field.
    compact: bool,
    /// The glyph it shows while pressed, and whether it is.
    toggle: Option<(Glyph, bool)>,
    attrs: Attrs<'a>,
}

impl<'a> Button<'a> {
    /// A button of `weight` saying `label`.
    pub fn new(weight: Weight, label: impl Into<Text<'a>>) -> Self {
        Self {
            label: label.into(),
            weight,
            bad: false,
            fill: false,
            busy: false,
            disabled: false,
            autofocus: false,
            icon: None,
            icon_only: false,
            count: Text::default(),
            named: None,
            act: Act::Nothing,
            pending: None,
            detail: Text::default(),
            yes_bad: false,
            busy_key: Text::default(),
            form: Text::default(),
            in_place: false,
            compact: false,
            toggle: None,
            attrs: Attrs::default(),
        }
    }

    /// The one main action of a page, a card or a form, filled with the accent.
    pub fn primary(label: impl Into<Text<'a>>) -> Self {
        Self::new(Weight::Primary, label)
    }

    /// Outlined: the default weight, and every action repeated down a long list.
    pub fn bordered(label: impl Into<Text<'a>>) -> Self {
        Self::new(Weight::Bordered, label)
    }

    /// The label alone, a step up from the text around it.
    pub fn standard(label: impl Into<Text<'a>>) -> Self {
        Self::new(Weight::Standard, label)
    }

    /// A bar's text button, muted until hovered.
    pub fn quiet(label: impl Into<Text<'a>>) -> Self {
        Self::new(Weight::Quiet, label)
    }

    /// Underlined, for an action inline with text.
    pub fn link(label: impl Into<Text<'a>>) -> Self {
        Self::new(Weight::Link, label)
    }

    /// Laid over a picture or a video, on a veil of the ground: `kit::Button::over("next").icon_only(icon::CHEVRON_RIGHT)`.
    pub fn over(label: impl Into<Text<'a>>) -> Self {
        Self::new(Weight::Over, label)
    }

    /// Another weight, for a button whose weight the view decides.
    pub fn weight(mut self, weight: Weight) -> Self {
        self.weight = weight;
        self
    }

    /// Destructive: drawn in the error tone, on any weight.
    pub fn bad(mut self) -> Self {
        self.bad = true;
        self
    }

    /// Filled with its tone rather than outlined: a quiet fill on the default weight, the error colour on a
    /// [`bad`](Self::bad) one.
    pub fn fill(mut self) -> Self {
        self.fill = true;
        self
    }

    /// A glyph before the label, at the label's size.
    pub fn icon(mut self, glyph: Glyph) -> Self {
        self.icon = Some(glyph);
        self
    }

    /// The glyph alone, on a 40-pixel target, 44 under a finger, with the label as its accessible name.
    pub fn icon_only(mut self, glyph: Glyph) -> Self {
        self.icon = Some(glyph);
        self.icon_only = true;
        self
    }

    /// How many there are of what it leads to, after its label, or on the corner of a glyph alone, whose name then ends
    /// with it. Empty draws none.
    pub fn count(mut self, count: impl Into<Text<'a>>) -> Self {
        self.count = count.into();
        self
    }

    /// Unavailable, and drawn so.
    pub fn disabled(mut self, on: impl Into<Flag>) -> Self {
        self.disabled = on.into().get();
        self
    }

    /// Drawn as running, with the spinner after its label, for a request the server knows is still going. A
    /// request the button sends shows this by itself while it runs.
    pub fn busy(mut self, on: impl Into<Flag>) -> Self {
        self.busy = on.into().get();
        self
    }

    /// Focused when its page or dialog opens: the safe choice in a question, such as cancel.
    pub fn autofocus(mut self) -> Self {
        self.autofocus = true;
        self
    }

    /// The `name` and `value` it submits with its form, so one form can tell its buttons apart: a consent page's
    /// allow and deny.
    pub fn named(mut self, name: &'static str, value: impl Into<Text<'a>>) -> Self {
        self.named = Some((name, value.into()));
        self
    }

    /// Posts to `url` when pressed, once, busy while its request runs. The URL travels in `data-url` and the expression
    /// that sends it is the kit's own, so nothing in the URL reaches script. The route sits behind
    /// `require_datastar_on_post`.
    pub fn post(mut self, url: impl fmt::Display) -> Self {
        self.act = Act::Request {
            method: Method::Post,
            url: address(url),
            ask: self.take_ask(),
        };
        self
    }

    /// Reads `url` when pressed, busy while its request runs: for a fragment the page shows on demand. A change is a
    /// [`post`](Self::post).
    ///
    /// # Panics
    ///
    /// When a question was given: a question guards a change, and a GET changes nothing.
    pub fn get(mut self, url: impl fmt::Display) -> Self {
        self.refuse_pending("reads with .get()");
        self.act = Act::Request {
            method: Method::Get,
            url: address(url),
            ask: None,
        };
        self
    }

    /// Asks `question` before it posts, in the page's [`Confirm`](crate::Confirm), whose yes says `yes`. The answer
    /// is the button's own request: its URL, and its tone, so a [`bad`](Self::bad) button's yes is destructive too.
    /// A page holding one places `kit::Confirm` once.
    pub fn confirm(mut self, question: impl Into<Text<'a>>, yes: impl Into<Text<'a>>) -> Self {
        self.ask(Ask {
            question: question.into(),
            yes: yes.into(),
            preview: Text::default(),
        });
        self
    }

    /// A line under the question in the page's [`Confirm`](crate::Confirm): what the change does, in more words.
    pub fn detail(mut self, detail: impl Into<Text<'a>>) -> Self {
        self.detail = detail.into();
        self
    }

    /// The question's yes is destructive, though this button is not: a quiet "close unpinned" whose yes still reads
    /// as the loss it is.
    pub fn yes_bad(mut self) -> Self {
        self.yes_bad = true;
        self
    }

    /// Joins the group `key` names: while any of its controls' requests runs, every one of them ignores a press and is
    /// drawn as disabled, and the one pressed alone shows the spinner, as a card's actions do.
    /// A key per row keeps rows posting one URL apart.
    pub fn busy_key(mut self, key: impl Into<Text<'a>>) -> Self {
        self.busy_key = key.into();
        self
    }

    /// Sends the fields of the form whose id is `form` with its request, as that form's submit: a form with several
    /// actions gives each its own button, `kit::Button::bordered("enrich").post(enrich).sends("library")`, each posting
    /// to its own URL and busy by itself. The button is a submit of that form, inside it or not, so Enter in a field
    /// presses the form's first one, and the form's `required` and other constraints are checked before anything goes.
    /// With [`confirm`](Self::confirm) the question is asked once the form is valid, and its yes sends the fields. Once
    /// that is done the form is reset to what the page was drawn with, so the handler of one that edits something, and
    /// is still on the page, draws it again with what was saved.
    pub fn sends(mut self, form: impl Into<Text<'a>>) -> Self {
        self.form = form.into();
        self
    }

    /// For a link: a plain click reads the page in place with `@get`, its handler patching what changes, while a
    /// modified click, a middle click or a page without script follows the real `href`. Busy while it loads, and a
    /// second press meanwhile does nothing. The address becomes the `href` in a history entry of its own, and Back to
    /// an entry made this way reloads it, so a reload, Back and a copied address all name the page shown.
    pub fn in_place(mut self) -> Self {
        self.in_place = true;
        self
    }

    /// The size of a compact field, so it lines up beside one in a row or a toolbar: `meta` type and tight padding. A
    /// `compact` class on any container does the same for every control inside it.
    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    /// Shows `glyph` in place of its own while pressed, and says whether it is pressed to a screen reader: play and
    /// pause, mute. The page's script or a Datastar binding sets `aria-pressed` as the state changes; this sets it as
    /// the page opens.
    pub fn toggles(mut self, glyph: Glyph, pressed: impl Into<Flag>) -> Self {
        self.toggle = Some((glyph, pressed.into().get()));
        self
    }

    /// Shows the server's preview of what the post will change before it goes: the page's
    /// [`Confirm`](crate::Confirm) opens asking `question`, reads `preview` into itself, and enables `yes` only once
    /// this button's preview has arrived. The preview's handler answers with
    /// [`Confirm::preview`](crate::Confirm::preview).
    pub fn preview(
        mut self,
        preview: impl Into<Text<'a>>,
        question: impl Into<Text<'a>>,
        yes: impl Into<Text<'a>>,
    ) -> Self {
        self.ask(Ask {
            question: question.into(),
            yes: yes.into(),
            preview: preview.into(),
        });
        self
    }

    /// Goes to `href`: drawn as a link, so it works before any script and a modified click opens a tab.
    ///
    /// # Panics
    ///
    /// When a question was given: a link goes before anything could ask it.
    pub fn href(mut self, href: impl fmt::Display) -> Self {
        self.refuse_pending("is a link");
        self.act = Act::Link(address(href));
        self
    }

    /// Leaves the page where it is as it loads, for a tab or a row that opens: `data-visit="stay"`, which is for whatever
    /// follows the page's links, as askamastar's `<body>` does. The kit's own [`in_place`](Self::in_place) does not read it.
    pub fn stay(mut self) -> Self {
        self.attrs.add_data("visit", "stay".into());
        self
    }

    /// Goes on with the list it ends, and may be followed by itself as it comes near: `data-visit="more"`, read as
    /// [`stay`](Self::stay) is.
    pub fn more(mut self) -> Self {
        self.attrs.add_data("visit", "more".into());
        self
    }

    /// Opens the dialog `id` as a modal (a [`Sheet`](crate::Sheet)), through `commandfor`, with no script.
    ///
    /// # Panics
    ///
    /// When a question was given, which only a post can ask.
    pub fn opens(mut self, id: impl Into<Text<'a>>) -> Self {
        self.refuse_pending("opens a dialog");
        self.act = Act::Command {
            command: "show-modal",
            target: id.into(),
            popup: None,
        };
        self
    }

    /// Closes the dialog `id`, through `commandfor`, with no script: a sheet's cancel.
    ///
    /// # Panics
    ///
    /// When a question was given, which only a post can ask.
    pub fn closes(mut self, id: impl Into<Text<'a>>) -> Self {
        self.refuse_pending("closes a dialog");
        self.act = Act::Command {
            command: "close",
            target: id.into(),
            popup: None,
        };
        self
    }

    /// Opens the [`Menu`](crate::Menu) `id` under it, and closes it again, through `commandfor`, with no script.
    ///
    /// # Panics
    ///
    /// When a question was given, which only a post can ask.
    pub fn opens_menu(mut self, id: impl Into<Text<'a>>) -> Self {
        self.refuse_pending("opens a menu");
        self.act = Act::Command {
            command: "toggle-popover",
            target: id.into(),
            popup: Some("menu"),
        };
        self
    }

    /// Opens the [`Drawer`](crate::Drawer) `id`, and closes it again, through `commandfor`, with no script.
    ///
    /// # Panics
    ///
    /// When a question was given, which only a post can ask.
    pub fn opens_drawer(mut self, id: impl Into<Text<'a>>) -> Self {
        self.refuse_pending("opens a drawer");
        self.act = Act::Command {
            command: "toggle-popover",
            target: id.into(),
            popup: Some("dialog"),
        };
        self
    }

    /// Submits its form. [`Form::submit`](crate::Form::submit) gives one that is busy while the form's request runs.
    ///
    /// # Panics
    ///
    /// When a question was given: a submit would go without asking it. A form that asks first gives its button the
    /// form's action and id, `.post(action).sends(id).confirm(question, yes)`, which keeps Enter and `required`.
    pub fn submit(mut self) -> Self {
        self.refuse_pending("submits its form");
        self.act = Act::Submit(None);
        self
    }

    /// A submit busy by `signal`, the form's.
    pub(crate) fn submits_with(mut self, signal: Busy) -> Self {
        self.refuse_pending("submits its form");
        self.act = Act::Submit(Some(signal));
        self
    }

    /// Puts a question on the request this button sends, or keeps it for the request it will be given, so the
    /// order of `.post()` and `.confirm()` does not matter.
    ///
    /// A question that could not be asked is refused in every build, since dropping it would let a destructive press
    /// go without asking.
    fn ask(&mut self, ask: Ask<'a>) {
        match &mut self.act {
            Act::Request {
                method, ask: slot, ..
            } => {
                assert!(
                    *method == Method::Post,
                    "a question guards a change; this button reads with .get(), which changes nothing"
                );
                *slot = Some(ask);
            }
            Act::Nothing => self.pending = Some(ask),
            _ => panic!("a question guards a .post(); this button does something else"),
        }
    }

    /// Refuses a question given before an action that cannot ask it.
    fn refuse_pending(&self, does: &str) {
        assert!(
            self.pending.is_none(),
            "a question guards a .post(); this button {does}, so the question would never be asked"
        );
    }

    fn take_ask(&mut self) -> Option<Ask<'a>> {
        self.pending.take()
    }

    /// The classes the kit draws it with, the app's after them.
    fn classes(&self, link: bool) -> Vec<&'static str> {
        let mut classes = Vec::with_capacity(6);
        if link {
            classes.push("button");
        }
        if self.icon_only {
            // A glyph alone is drawn the same at every weight but over a picture, whose veil it keeps.
            if self.weight == Weight::Over {
                classes.push("over");
            }
            classes.push("icon-button");
        } else if let Some(class) = self.weight.class() {
            classes.push(class);
        }
        if self.bad {
            classes.push("bad");
        }
        if self.fill {
            classes.push("fill");
        }
        if self.busy {
            classes.push("busy");
        }
        if self.compact {
            classes.push("compact");
        }
        classes
    }
}

impl Button<'_> {
    /// Its own busy signal, named by the request it sends: how it goes and where, the form it sends, the name and value
    /// it submits, its group and its id. Not by its label, which may change between draws (a count, a playing mark)
    /// while the request runs. Two buttons sending the same request share it; an [`id`](Self::id) tells them apart.
    fn own_busy(&self, method: &str, url: &str) -> Busy {
        let (name, value) = self
            .named
            .as_ref()
            .map_or(("", ""), |(name, value)| (*name, value.as_str()));
        Busy::own(&[
            method,
            url,
            self.form.as_str(),
            name,
            value,
            self.busy_key.as_str(),
            self.attrs.id(),
        ])
    }

    /// Whether a signal of its own request makes it busy.
    fn has_signal(&self) -> bool {
        matches!(
            self.act,
            Act::Submit(Some(_)) | Act::Request { ask: None, .. }
        )
    }

    /// Whether `signal`'s request runs, as an expression. What the server set (`.busy(true)`) is folded into it, since
    /// Datastar's class and attr plugins own what they bind and would strip a static one as the signal starts false.
    fn while_busy(&self, signal: Busy) -> String {
        let always = if self.busy { "true || " } else { "" };
        format!("{always}${signal}")
    }

    /// Spinning while `own` is set, and drawn and said to be unavailable while `group` is. It is `aria-disabled` and
    /// not `disabled`, which would take the focus from the button and leave it on the page, so a press while it is set
    /// is for the button's or the form's expression to ignore.
    fn busy_by(&self, f: &mut fmt::Formatter<'_>, own: Busy, group: Busy) -> fmt::Result {
        write!(
            f,
            " data-class:busy=\"{}\" data-attr:aria-disabled=\"({}) &amp;&amp; 'true'\"",
            self.while_busy(own),
            self.while_busy(group)
        )
    }
}

/// The fields of the form that a button sends, as its request's options have them.
const FIELDS: &str = "contentType: 'form', selector: '#' + CSS.escape(el.form.id)";

/// What a plain click on a link that loads in place does; a modified or middle click is the browser's.
pub(crate) const FOLLOW_GUARD: &str = "evt.metaKey || evt.ctrlKey || evt.shiftKey || evt.altKey || evt.button || (evt.preventDefault(), ";

/// What a link that loaded in place does once its request is sent: the address becomes its `href`, in a history entry
/// of its own, and the entry it left is marked too, so that Back, Forward, a reload and a copied address all name the
/// page shown. A step through the history to a marked entry reloads it, since the page holds whatever was loaded in
/// place last, unless the page has a [`Navigation`](crate::Navigation), which loads it in place instead; the listener
/// is the window's, added once, so it outlives the link a patch may remove.
pub(crate) const FOLLOW_HISTORY: &str = "history.state?.kit || history.replaceState({kit: 1}, ''), \
history.pushState({kit: 1}, '', el.href), \
window._kithistory ??= (addEventListener('popstate', e => e.state?.kit &amp;&amp; !document.getElementById('kit-navigation') &amp;&amp; location.reload()), 1)";

/// Writes the attributes that make a link load in place, busy by its own signal and ignored while its group's runs. On
/// a page with a [`Navigation`](crate::Navigation) the link leaves the click to it, marked `data-in-place`, so one
/// listener owns the history and knows what the page shows.
pub(crate) fn in_place_attributes(
    f: &mut fmt::Formatter<'_>,
    own: Busy,
    key: &Text<'_>,
) -> fmt::Result {
    let (own, group) = indicators(f, own, key)?;
    write!(
        f,
        " data-in-place data-class:busy=\"${own}\" data-on:click=\"document.getElementById('kit-navigation') || {FOLLOW_GUARD}${group} || ({}, {FOLLOW_HISTORY}))\"",
        Method::Get.ask("el.getAttribute('href')", "", group)
    )
}

impl<'a> Button<'a> {
    /// Whether it is drawn as a link.
    fn is_link(&self) -> bool {
        matches!(self.act, Act::Link(_))
    }

    /// Whether it sends a form's fields with its request.
    fn sends_form(&self) -> bool {
        !self.form.is_empty() && matches!(self.act, Act::Request { .. })
    }

    /// Its `type`: a submit when it submits or sends a form.
    fn kind(&self) -> &'static str {
        if self.sends_form() || matches!(self.act, Act::Submit(_)) {
            "submit"
        } else {
            "button"
        }
    }

    /// Its `class`: the kit's, then the app's.
    fn class_attr(&self) -> Option<String> {
        let mut classes = self.classes(self.is_link());
        classes.extend(self.attrs.class_list());
        (!classes.is_empty()).then(|| classes.join(" "))
    }

    /// The size its glyphs are drawn at.
    fn px(&self) -> f64 {
        if self.compact {
            15.6
        } else if self.icon_only && self.weight == Weight::Over {
            24.0
        } else if self.icon_only {
            18.0
        } else {
            self.weight.glyph_px()
        }
    }

    /// What it does, as attributes.
    fn wiring(&self) -> Wiring<'_, 'a> {
        Wiring(self)
    }
}

/// A button's attributes between its class and the common props: what it does, its name and value, and its state.
struct Wiring<'b, 'a>(&'b Button<'a>);

impl askama::filters::HtmlSafe for Wiring<'_, '_> {}

impl fmt::Display for Wiring<'_, '_> {
    #[expect(
        clippy::too_many_lines,
        reason = "one element's attributes written in order, read top to bottom"
    )]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let button = self.0;
        let link = button.is_link();
        let sends = button.sends_form();
        if sends && let Act::Request { method, url, .. } = &button.act {
            // The form's own submit, should one be made before Datastar loads: refused by `require_datastar_on_post`,
            // as a Form's is, or read as a page.
            attribute(f, "form", button.form.as_str())?;
            attribute(f, "formaction", url.as_str())?;
            if *method == Method::Get {
                f.write_str(" formmethod=\"get\"")?;
            }
        }
        match &button.act {
            // A disabled link has no href, so it neither navigates nor takes focus.
            Act::Link(href) if !button.disabled => {
                attribute(f, "href", href.as_str())?;
                if button.in_place {
                    in_place_attributes(
                        f,
                        button.own_busy("link", href.as_str()),
                        &button.busy_key,
                    )?;
                }
            }
            Act::Nothing | Act::Link(_) => {}
            Act::Submit(signal) => {
                if let Some(busy) = signal {
                    button.busy_by(f, *busy, *busy)?;
                }
            }
            Act::Command {
                command,
                target,
                popup,
            } => {
                attribute(f, "commandfor", target.as_str())?;
                write!(f, " command=\"{command}\"")?;
                if let Some(popup) = popup {
                    write!(f, " aria-haspopup=\"{popup}\"")?;
                }
            }
            Act::Request {
                method,
                url,
                ask: None,
            } => {
                attribute(f, "data-url", url.as_str())?;
                let (own, group) = indicators(
                    f,
                    button.own_busy(method.form(), url.as_str()),
                    &button.busy_key,
                )?;
                button.busy_by(f, own, group)?;
                // A form left invalid would start a request Datastar abandons unsettled, keeping the button busy for
                // good, so the form is checked here first, its messages shown, as a Form's submit does.
                let (prevent, valid) = if sends {
                    (
                        "evt.preventDefault(), ",
                        "(el.form.noValidate || el.form.reportValidity()) &amp;&amp; ",
                    )
                } else {
                    ("", "")
                };
                write!(
                    f,
                    " data-on:click=\"{prevent}{} || {valid}{}\"",
                    button.while_busy(group),
                    method.ask("el.dataset.url", if sends { FIELDS } else { "" }, group)
                )?;
            }
            Act::Request {
                url,
                ask: Some(ask),
                ..
            } => {
                attribute(f, "data-url", url.as_str())?;
                attribute(f, "data-ask", ask.question.as_str())?;
                attribute(f, "data-yes", ask.yes.as_str())?;
                if let Some(preview) = ask.preview.present() {
                    attribute(f, "data-preview", preview)?;
                }
                if let Some(detail) = button.detail.present() {
                    attribute(f, "data-detail", detail)?;
                }
                if button.yes_bad {
                    f.write_str(" data-yes-bad")?;
                }
                // It asks nothing while its group is busy, and is never the one that makes it so: the sheet is over
                // the rest of the page until its yes is answered.
                let group = button
                    .busy_key
                    .present()
                    .map(|key| button.while_busy(Busy::keyed(key)));
                if let Some(busy) = &group {
                    write!(f, " data-attr:aria-disabled=\"({busy}) &amp;&amp; 'true'\"")?;
                }
                if sends {
                    // A submit cannot also be a command, so it opens the sheet itself, once the form is valid: the
                    // browser's own messages say what is missing, and Enter in a field asks as a press does.
                    let unless = group.map_or_else(String::new, |busy| format!("{busy} || "));
                    write!(
                        f,
                        " data-on:click=\"evt.preventDefault(), {unless}(el.form.noValidate || el.form.reportValidity()) &amp;&amp; ({OPEN_CONFIRM}, \
                         document.getElementById('{CONFIRM_ID}').showModal())\""
                    )?;
                } else {
                    write!(
                        f,
                        " commandfor=\"{CONFIRM_ID}\" command=\"show-modal\" data-on:click=\""
                    )?;
                    match group {
                        Some(busy) => {
                            write!(f, "({busy}) ? evt.preventDefault() : ({OPEN_CONFIRM})\"")
                        }
                        None => write!(f, "{OPEN_CONFIRM}\""),
                    }?;
                }
            }
        }
        if let Some((name, value)) = &button.named {
            write!(f, " name=\"{name}\"")?;
            attribute(f, "value", value.as_str())?;
        }
        if button.icon_only {
            match button.count.present() {
                Some(count) => {
                    attribute(
                        f,
                        "aria-label",
                        &format!("{}, {count}", button.label.as_str()),
                    )?;
                }
                None => attribute(f, "aria-label", button.label.as_str())?,
            }
        }
        if let Some((_, pressed)) = button.toggle {
            write!(f, " aria-pressed=\"{pressed}\"")?;
        }
        if button.disabled {
            f.write_str(if link {
                " aria-disabled=\"true\""
            } else {
                " disabled"
            })?;
        }
        if button.busy && !button.has_signal() {
            // Said to Datastar as well. Where a morph makes this of a button whose request it answers, that one's signal
            // is let go last, and would take the class off again.
            f.write_str(" data-class:busy=\"true\"")?;
        }
        if button.autofocus {
            f.write_str(" autofocus")?;
        }
        Ok(())
    }
}

/// Declares the signals a request is busy by, as the indicators of the element that sends it: its own, which spins
/// it, and its group's, while which every control in the group ignores a press, or its own again when it has none.
fn indicators(
    f: &mut fmt::Formatter<'_>,
    own: Busy,
    key: &Text<'_>,
) -> Result<(Busy, Busy), fmt::Error> {
    write!(f, " data-indicator=\"{own}\"")?;
    let group = match key.present() {
        Some(key) => {
            let group = Busy::keyed(key);
            write!(f, " data-indicator:{group}")?;
            group
        }
        None => own,
    };
    Ok((own, group))
}

component!(Button);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flat::Flat as _;
    use crate::icon;
    use crate::link::Link;

    #[test]
    fn a_button_over_a_picture_is_a_glyph_on_a_larger_target() {
        let next = Button::over("next image")
            .icon_only(icon::CHEVRON_RIGHT)
            .to_string();
        assert!(next.contains("class=\"over icon-button\""), "{next}");
        assert!(next.contains("aria-label=\"next image\""), "{next}");
        assert!(next.contains("width=\"24\""), "{next}");
        let worded = Button::over("play").to_string();
        assert!(worded.contains("class=\"over\""), "{worded}");
    }

    #[test]
    fn a_post_carries_its_url_as_data_and_the_expression_is_constant() {
        let button = Button::quiet("remove")
            .bad()
            .post("/albums/1'); alert(1)//")
            .to_string();
        assert!(
            button.contains("data-url=\"/albums/1&#39;); alert(1)//\""),
            "{button}"
        );
        assert!(
            button.contains(&format!(
                "data-on:click=\"${} || @post(el.dataset.url, {{retryMaxCount: 0}}).catch(() =&gt; {{}})\"",
                signal(&button)
            )),
            "{button}"
        );
        assert!(button.contains("class=\"quiet bad\""), "{button}");
    }

    /// The busy signal a rendered control declares.
    fn signal(html: &str) -> &str {
        let (_, rest) = html
            .split_once("data-indicator=\"")
            .expect("a request declares its busy signal");
        rest.split('"').next().expect("the attribute is closed")
    }

    #[test]
    fn a_request_is_busy_by_its_own_signal() {
        let button = Button::primary("scan").post("/scan").to_string();
        let busy = signal(&button);
        assert!(
            button.contains(&format!("data-class:busy=\"${busy}\"")),
            "{button}"
        );
        assert!(
            button.contains(&format!(
                "data-attr:aria-disabled=\"(${busy}) &amp;&amp; 'true'\""
            )),
            "{button}"
        );
        assert!(
            button.contains(&format!("data-on:click=\"${busy} || @post(")),
            "a press while it runs is ignored: {button}"
        );
        let other = Button::bordered("retry").post("/scan?again").to_string();
        assert_ne!(
            busy,
            signal(&other),
            "a patch adding or removing one would clear the other's busy state"
        );
        let twin = Button::primary("scan")
            .post("/scan")
            .id("scan-2")
            .to_string();
        assert_ne!(busy, signal(&twin), "an id tells two alike apart");
    }

    #[test]
    fn rows_posting_one_url_with_their_own_values_are_busy_apart() {
        let row = |id: &'static str| {
            Button::quiet("remove")
                .post("/rows/remove")
                .named("id", id)
                .to_string()
        };
        assert_ne!(
            signal(&row("1")),
            signal(&row("2")),
            "one press would spin every row, and a patch clear the running one"
        );
    }

    #[test]
    fn a_label_that_changes_keeps_the_signal() {
        let retry = |n: u32| {
            Button::bordered(format!("retry ({n})"))
                .post("/jobs/1/retry")
                .to_string()
        };
        assert_eq!(
            signal(&retry(2)),
            signal(&retry(3)),
            "a redraw mid-request would drop the spinner"
        );
        let link = |label: &'static str| Link::new(label, "/p/2").in_place().to_string();
        assert_eq!(signal(&link("next")), signal(&link("next ▶")));
    }

    #[test]
    fn an_app_class_is_escaped_once() {
        let button = Button::quiet("x").class("[&>svg]:size-4").to_string();
        assert!(
            button.contains("class=\"quiet [&#38;&#62;svg]:size-4\""),
            "{button}"
        );
        let link = Link::new("x", "/x").class("[&>svg]:size-4").to_string();
        assert!(link.contains("class=\"[&#38;&#62;svg]:size-4\""), "{link}");
        let nav = crate::Navigation::new().class("[&>svg]:size-4").to_string();
        assert!(nav.contains("class=\"[&#38;&#62;svg]:size-4\""), "{nav}");
        let tick = crate::Check::new("a", "a")
            .bare()
            .class("[&>svg]:size-4")
            .to_string();
        assert!(tick.contains("class=\"[&#38;&#62;svg]:size-4\""), "{tick}");
    }

    #[test]
    fn the_same_button_draws_the_same_markup() {
        let draw = || {
            Button::bordered("retry")
                .post("/jobs/1/retry")
                .busy_key("card-1")
                .to_string()
        };
        assert_eq!(
            draw(),
            draw(),
            "a stream that sends a region only when it differs would resend it"
        );
        let link = || Link::new("next", "/p/2").in_place().to_string();
        assert_eq!(link(), link());
    }

    #[test]
    fn a_shared_key_disables_the_group_and_spins_the_one_pressed() {
        let first = Button::bordered("retry")
            .post("/jobs/1/retry")
            .busy_key("card-1")
            .to_string();
        let second = Button::bordered("next")
            .post("/jobs/1/next")
            .busy_key("card-1")
            .to_string();
        let group = Busy::keyed("card-1");
        for button in [&first, &second] {
            assert!(
                button.contains(&format!("data-indicator:{group}")),
                "{button}"
            );
            assert!(
                button.contains(&format!(
                    "data-attr:aria-disabled=\"(${group}) &amp;&amp; 'true'\""
                )),
                "{button}"
            );
            assert!(
                button.contains(&format!("data-on:click=\"${group} || @post(")),
                "{button}"
            );
            let own = signal(button);
            assert!(
                button.contains(&format!("data-class:busy=\"${own}\"")),
                "only the one pressed spins: {button}"
            );
        }
        assert_ne!(signal(&first), signal(&second));
        assert!(
            first.contains(
                "@post(el.dataset.url, {requestCancellation: 'disabled', retryMaxCount: 0}).catch(() =&gt; {})"
            ),
            "{first}"
        );
    }

    #[test]
    fn a_button_sends_its_forms_fields_to_its_own_url() {
        let button = Button::bordered("enrich")
            .post("/library/enrich")
            .sends("library")
            .to_string();
        assert!(
            button.starts_with("<button type=\"submit\""),
            "Enter in a field presses it: {button}"
        );
        assert!(
            button.contains("form=\"library\" formaction=\"/library/enrich\""),
            "{button}"
        );
        assert!(
            button.contains(&format!(
                "data-on:click=\"evt.preventDefault(), ${} || (el.form.noValidate || el.form.reportValidity()) &amp;&amp; @post(el.dataset.url, {{contentType: 'form', selector: '#' + CSS.escape(el.form.id), retryMaxCount: 0}}).catch(() =&gt; {{}})\"",
                signal(&button)
            )),
            "{button}"
        );
    }

    #[test]
    fn a_form_that_asks_first_checks_itself_then_asks() {
        let button = Button::primary("ban")
            .post("/bans")
            .sends("ban")
            .confirm("ban this user?", "ban")
            .to_string();
        assert!(button.contains("type=\"submit\""), "{button}");
        assert!(
            !button.contains("commandfor"),
            "a submit is not a command: {button}"
        );
        assert!(
            button.contains("(el.form.noValidate || el.form.reportValidity()) &amp;&amp; ("),
            "required is kept: {button}"
        );
        assert!(button.contains("showModal()"), "{button}");
    }

    #[test]
    fn a_link_loads_in_place_and_a_toggle_shows_its_state() {
        let link = Button::link("up").href("/browse?up").in_place().to_string();
        assert!(link.contains("href=\"/browse?up\""), "{link}");
        assert!(link.contains("@get(el.getAttribute('href')"), "{link}");
        let play = Button::quiet("play")
            .icon_only(icon::PLAY)
            .toggles(icon::PAUSE, false)
            .to_string();
        assert!(play.contains("aria-pressed=\"false\""), "{play}");
        assert_eq!(play.matches("<svg").count(), 1, "one that folds: {play}");
        let pin = Button::quiet("pin")
            .icon_only(icon::PIN)
            .toggles(icon::PIN_FILLED, false)
            .to_string();
        assert_eq!(pin.matches("<svg").count(), 2, "{pin}");
    }

    #[test]
    #[should_panic(expected = "would never be asked")]
    fn a_question_before_a_submit_is_refused() {
        let _ = Button::primary("delete account")
            .bad()
            .confirm("delete your account?", "delete")
            .submit();
    }

    #[test]
    #[should_panic(expected = "changes nothing")]
    fn a_question_on_a_read_is_refused() {
        let _ = Button::bordered("export")
            .get("/export")
            .confirm("export?", "export");
    }

    #[test]
    fn a_link_is_an_anchor_with_a_real_href() {
        let link = Button::primary("sign in").href("/login").flat();
        assert_eq!(
            link,
            "<a class=\"button primary\" href=\"/login\">sign in</a>"
        );
    }

    #[test]
    fn a_question_is_asked_whichever_order_it_is_given_in() {
        let before = Button::bordered("delete")
            .confirm("Delete it?", "delete")
            .post("/x")
            .to_string();
        let after = Button::bordered("delete")
            .post("/x")
            .confirm("Delete it?", "delete")
            .to_string();
        assert_eq!(before, after);
        assert!(
            before.contains("commandfor=\"kit-confirm\" command=\"show-modal\""),
            "{before}"
        );
        assert!(
            before.contains("data-ask=\"Delete it?\" data-yes=\"delete\""),
            "{before}"
        );
        assert!(
            !before.contains("data-indicator"),
            "the sheet's yes sends the request, not this: {before}"
        );
    }

    #[test]
    fn an_icon_alone_is_named_by_its_label() {
        let button = Button::quiet("more").icon_only(icon::MORE).to_string();
        assert!(button.contains("class=\"icon-button\""), "{button}");
        assert!(button.contains("aria-label=\"more\""), "{button}");
        assert!(
            !button.contains(">more<"),
            "the label is not drawn beside the glyph: {button}"
        );
    }

    #[test]
    fn a_count_is_drawn_and_heard() {
        let glyph = Button::quiet("<new>").icon_only(icon::BELL).count(3);
        let button = glyph.to_string();
        assert!(
            button.contains("aria-label=\"&#60;new&#62;, 3\""),
            "{button}"
        );
        assert!(
            button.contains("<small class=\"count\">3</small>"),
            "{button}"
        );
        let none = glyph.count("").to_string();
        assert!(none.contains("aria-label=\"&#60;new&#62;\""), "{none}");
        assert!(!none.contains("count"), "{none}");
        let worded = Button::bordered("messages").count(3).to_string();
        assert!(
            worded.contains(">messages<small class=\"count\">3</small>"),
            "{worded}"
        );
    }

    #[test]
    fn what_the_server_set_survives_datastar_binding() {
        let button = Button::primary("rescan")
            .post("/scan")
            .busy(true)
            .to_string();
        let busy = signal(&button);
        assert!(
            button.contains(&format!("data-class:busy=\"true || ${busy}\"")),
            "{button}"
        );
        assert!(
            button.contains(&format!("data-on:click=\"true || ${busy} || @post(")),
            "{button}"
        );
        let off = Button::bordered("delete")
            .post("/x")
            .disabled(true)
            .to_string();
        assert!(off.contains(" disabled>"), "{off}");
    }

    #[test]
    fn a_disabled_link_goes_nowhere() {
        let link = Button::primary("download")
            .href("/d")
            .disabled(true)
            .to_string();
        assert!(!link.contains("href"), "{link}");
        assert!(link.contains("aria-disabled=\"true\""), "{link}");
    }

    #[test]
    fn a_command_needs_no_script() {
        let button = Button::quiet("cancel").closes("add").flat();
        assert_eq!(
            button,
            "<button type=\"button\" class=\"quiet\" commandfor=\"add\" command=\"close\">cancel</button>"
        );
    }
}
