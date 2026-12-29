//! Sheets: a dialog that rises from the bottom on a phone and is a centred panel elsewhere, and the one sheet a page
//! keeps for asking before a change.
//!
//! A sheet is a `<dialog>` opened by a button's `commandfor` and closed by `command="close"`, a press outside it or
//! Escape, so opening one needs no script (§8). [`Confirm`] is the sheet every [`Button::confirm`](crate::Button::confirm)
//! and [`Button::preview`](crate::Button::preview) on the page opens: the button hands it the question, the action and
//! its tone through signals, the sheet asks, and its yes sends the button's request. One per page, so a list of a
//! thousand rows carries no thousand dialogs.

use std::fmt;

use askama::Template;
use askama_datastar::{ElementPatchMode, Html, PatchElements, PatchSignals};
use axum::response::sse::Event;

use crate::arg::{Content, Markup, Text, address};
use crate::attrs::{Attrs, component, css_ident, render};
use crate::button::Button;
use crate::slot::Wrap;

/// The id of the page's [`Confirm`].
pub(crate) const CONFIRM_ID: &str = "kit-confirm";

/// What every sheet runs as it starts, once for the page: it publishes how much of the viewport an on-screen keyboard
/// covers as `--keyboard-inset` on the root, which the stylesheet lifts a sheet by. iOS shrinks the visual viewport for
/// its keyboard and leaves the layout viewport a fixed sheet sits in alone, and nothing in CSS exposes the gap. A
/// browser that resizes the layout viewport instead measures zero, the stylesheet's fallback; one without
/// `visualViewport` is left alone. The value is written only when it changes, since the viewport's scroll fires on
/// every pan.
pub(crate) const KEYBOARD_INSET: &str = "(r => !r || r._kitkeyboard || (r._kitkeyboard = () => (n => n != r._kitinset && (r._kitinset = n, r.style.setProperty('--keyboard-inset', n + 'px')))(Math.round(Math.max(0, r.clientHeight - visualViewport.height - visualViewport.offsetTop))), visualViewport.addEventListener('resize', r._kitkeyboard), visualViewport.addEventListener('scroll', r._kitkeyboard), r._kitkeyboard()))(window.visualViewport && document.documentElement)";

/// Has a sheet that loads read its body, in place of what it had.
pub(crate) const READ: &str = "(s => (s.replaceChildren(), s.ariaBusy = 'true', @get(el.dataset.url, {retryMaxCount: 1})))(el.querySelector(':scope > section'))";

/// Shows the words of the answer that failed in the sheet it was asked from, as text.
pub(crate) const FAILED: &str = "(why => (why.textContent = argsRaw.text, why.hidden = false))(el.querySelector(':scope > .notice'))";

/// What a button that asks does when pressed, alongside opening the sheet: it hands the sheet its question, yes, URL,
/// preview, tone and form from its own attributes and class, so no text reaches the expression; marks the sheet ready
/// at once when there is no preview to wait for; keeps the button, to tell it when the answer succeeds; and counts the
/// opening, which empties the last preview and fetches this one. One expression, its parts joined by commas, so a
/// button that sends a form can run it inside its own.
pub(crate) const OPEN_CONFIRM: &str = "$_kitconfirm.ask = el.dataset.ask, $_kitconfirm.yes = el.dataset.yes, \
$_kitconfirm.url = el.dataset.url, $_kitconfirm.preview = el.dataset.preview || '', \
$_kitconfirm.detail = el.dataset.detail || '', $_kitconfirm.form = el.getAttribute('form') || '', \
$_kitconfirm.bad = el.classList.contains('bad') || 'yesBad' in el.dataset, $_kitconfirm.ready = !el.dataset.preview, \
$_kitconfirm.done = false, document.getElementById('kit-confirm')._kitopener = el, \
$_kitconfirm.open = true, $_kitconfirm.n++";

/// The event the button that asked hears once its answer succeeded, that is once the action's handler closed the
/// sheet with [`Confirm::close`]. It bubbles, and `detail.url` is the URL that was posted.
pub const CONFIRMED: &str = "kit-confirmed";

/// A sheet: `kit::Sheet::new("add", "add a download")`, opened by `kit::Button::primary("add").opens("add")`.
///
/// Its body is [`body`](Self::body), or the markup of a `{% filter kit::wrap(sheet) %}` block, or what it
/// [`loads`](Self::loads) as it opens; its [`actions`](Self::action) sit in its head, after its title, where they stay
/// as the body scrolls beneath. On a phone it rises above the on-screen keyboard with no script of the app's.
///
/// What is asked from inside it is answered inside it, since a flash would sit under the dimmed page. An askamastar
/// action needs nothing for that. The words of an error show beneath the sheet's head until something else is asked from
/// inside it or it closes, and it closes by itself once the answer to one of its [`actions`](Self::action) says where to
/// go or what was done. Another handler answers with [`Sheet::error`] or [`Sheet::dismiss`].
///
/// Opening it focuses the field or button its body marks `autofocus`, such as by
/// [`Input::autofocus`](crate::Input::autofocus); or else its [`close`](Self::close); or else its title. An action is
/// never focused for it, so a stray Enter commits nothing.
#[must_use = "a sheet draws nothing until it is rendered"]
#[derive(Clone, Debug, Template)]
#[template(path = "sheet.html")]
pub struct Sheet<'a> {
    title: Text<'a>,
    close: Text<'a>,
    body: Content<'a>,
    loads: Text<'a>,
    actions: Vec<Button<'a>>,
    attrs: Attrs<'a>,
}

impl<'a> Sheet<'a> {
    /// A sheet with the id its opening button names, headed `title`.
    pub fn new(id: impl Into<Text<'a>>, title: impl Into<Text<'a>>) -> Self {
        let mut attrs = Attrs::default();
        attrs.set_id(id.into());
        Self {
            title: title.into(),
            close: Text::default(),
            body: Content::default(),
            loads: Text::default(),
            actions: Vec::new(),
            attrs,
        }
    }

    /// Reads its body from `url` each time a button's [`opens`](crate::Button::opens) opens it, for a body that
    /// depends on the server, such as a list of albums to move images into: it empties, shows the ensō, and fetches.
    /// The handler answers with [`Sheet::fill`]; an action that is done with it answers with [`Sheet::dismiss`]. The
    /// page's own script may change the address, `data-url` on the sheet, before it opens.
    ///
    /// Its [`actions`](Self::action) are hidden until the body arrives, so neither a press nor Tab and Return can act
    /// on a body not yet there. If the read is answered with an error, or cannot be sent twice in a row, the sheet
    /// closes, and a [`Flash::region`](crate::Flash::region) told [`failed`](crate::Flash::failed) or
    /// [`unreachable`](crate::Flash::unreachable) says so.
    pub fn loads(mut self, url: impl fmt::Display) -> Self {
        self.loads = address(url);
        self
    }

    /// A button in its head that closes it, saying `label`, before its actions: `"cancel"` on one with a verb,
    /// `"close"` on one without. Without one it closes from its actions, a press outside it, or Escape.
    pub fn close(mut self, label: impl Into<Text<'a>>) -> Self {
        self.close = label.into();
        self
    }

    /// What it holds: words, or markup the handler rendered.
    pub fn body(mut self, body: impl Into<Content<'a>>) -> Self {
        self.body = body.into();
        self
    }

    /// An action at the end of its head, after any already given: `kit::Button::primary("add").post("/add")`, or
    /// `kit::Button::bordered("delete").bad()` where it destroys.
    ///
    /// The head comes before the body, so of the actions that [`sends`](crate::Button::sends) a form in it, the first
    /// is the one Enter in a field presses, ahead of the form's own submit. Where that is not what Enter should do,
    /// leave the form's actions in the form.
    pub fn action(mut self, button: Button<'a>) -> Self {
        self.actions.push(button);
        self
    }

    /// Whether something in the body asks for the focus as the sheet opens.
    fn body_takes_focus(&self) -> bool {
        match &self.body {
            Content::Markup(markup) => has_autofocus(markup.as_str()),
            Content::Text(_) => false,
        }
    }
}

impl Sheet<'_> {
    /// A loading handler's answer: `body` in the sheet `id`, in place of the ensō. Words are escaped.
    pub fn fill<'c>(id: &str, body: impl Into<Content<'c>>) -> PatchElements {
        Self::answer(id, body.into(), false)
    }

    /// An action handler's answer once the sheet `id` has done its work: it closes, its body emptied, so it reads its
    /// body again when next opened.
    #[must_use]
    pub fn dismiss(id: &str) -> PatchElements {
        Self::answer(id, Content::default(), true)
    }

    /// A handler's answer when what was asked from the sheet `id` failed, or part of it did: `message` beneath its head,
    /// beside whatever else the answer changes. Words are escaped; markup a template rendered, such as a reason with a
    /// link, is kept. It goes as something else is asked from inside the sheet, and as that closes.
    pub fn error<'m>(id: &str, message: impl Into<Content<'m>>) -> PatchElements {
        render(&SheetError {
            sheet: id,
            message: message.into(),
        })
        .patch()
        .mode(ElementPatchMode::Replace)
    }

    fn answer(id: &str, body: Content<'_>, close: bool) -> PatchElements {
        render(&SheetBody { body, close })
            .patch()
            .selector(format!("#{} > section", css_ident(id)))
            .mode(ElementPatchMode::Replace)
    }
}

/// Whether a tag in `html` has the attribute `autofocus`: not the word in its text, nor in another attribute's value.
fn has_autofocus(html: &str) -> bool {
    html.split('<').skip(1).any(|tag| {
        // The pieces between quotes are values; a tag ends at the first `>` outside one.
        for (nth, piece) in tag.split('"').enumerate() {
            if nth % 2 == 1 {
                continue;
            }
            let (names, ends) = match piece.split_once('>') {
                Some((names, _)) => (names, true),
                None => (piece, false),
            };
            if names
                .split_whitespace()
                .skip(usize::from(nth == 0))
                .any(|name| name.split('=').next() == Some("autofocus"))
            {
                return true;
            }
            if ends {
                return false;
            }
        }
        false
    })
}

/// A sheet's body alone, as [`Sheet::fill`] and [`Sheet::dismiss`] send it.
#[derive(Template)]
#[template(path = "sheet_body.html")]
struct SheetBody<'c> {
    body: Content<'c>,
    close: bool,
}

impl Wrap for Sheet<'_> {
    fn wrap(mut self, content: Markup) -> Self {
        self.body = content.into();
        self
    }
}

component!(Sheet);

/// The page's one sheet for asking before a change: place `kit::Confirm::new("cancel")` once, in the page's shell, and
/// every [`Button::confirm`](crate::Button::confirm) and [`Button::preview`](crate::Button::preview) on it asks here.
///
/// Opening it empties whatever it last held and disables its yes until this button's question is in place: at once
/// for a question, and for a preview once [`Confirm::preview`] has answered for this opening, since every opening,
/// a question's too, aborts the last one's preview request. Its yes is busy while the request runs, and the sheet stays
/// open until the action's handler closes it with [`Confirm::close`], so a failure is seen where it happened. The form
/// that its yes sent is then reset, so that the next time it is asked the last answer is not still there.
///
/// An action of askamastar's needs neither that nor [`Confirm::error`]. The sheet closes by itself when the answer says
/// where to go or what was done, or is a view to put on the page, and shows the words of one that is an error.
#[must_use = "a sheet draws nothing until it is rendered"]
#[derive(Clone, Debug, Template)]
#[template(path = "confirm.html")]
pub struct Confirm<'a> {
    cancel: Text<'a>,
    attrs: Attrs<'a>,
}

impl<'a> Confirm<'a> {
    /// The sheet, whose cancel says `cancel`.
    pub fn new(cancel: impl Into<Text<'a>>) -> Self {
        let mut attrs = Attrs::default();
        attrs.set_id(Text::from(CONFIRM_ID));
        Self {
            cancel: cancel.into(),
            attrs,
        }
    }
}

impl Confirm<'_> {
    /// A preview handler's answer: `content` in the sheet, and its yes enabled. `events(kit::Confirm::preview(plan))`.
    pub fn preview(content: impl Into<Markup>) -> [Event; 2] {
        let content: Markup = content.into();
        [
            Html::from(content)
                .patch()
                .selector("#kit-confirm-preview")
                .mode(ElementPatchMode::Inner)
                .into(),
            PatchSignals::new(r#"{"_kitconfirm":{"ready":true}}"#).into(),
        ]
    }

    /// A handler's answer when the change, or its preview, failed: `message` inside the sheet, which stays open, since
    /// a flash would sit under the dimmed page. Words are escaped; markup a template rendered, such as a reason with a
    /// link, is kept. The next opening clears it.
    pub fn error<'m>(message: impl Into<Content<'m>>) -> PatchElements {
        Sheet::error(CONFIRM_ID, message)
    }

    /// An action handler's last word once its change is made: the sheet closes, and the button that asked hears
    /// [`CONFIRMED`], so the page's own script can follow the change. Without it the sheet stays open, so a handler that
    /// fails says so in place.
    #[must_use]
    pub fn close() -> PatchSignals {
        PatchSignals::new(r#"{"_kitconfirm":{"open":false,"done":true}}"#)
    }

    /// An action handler's last word when the page it was asked on is gone, such as the album just deleted: the
    /// browser goes to `href`, a path on this site. No [`close`](Self::close) is needed, since the page goes with the
    /// sheet. Any handler can answer with it.
    ///
    /// It is `askama_datastar::go`, which the kit defers to.
    ///
    /// # Panics
    ///
    /// When `href` is not a path on this origin: it must start with `/`, and not with `//` or `/\\`, which a browser
    /// reads as another host, and hold no whitespace or control character, which a browser strips before reading it,
    /// so `/\t/host` would be `//host`.
    pub fn go(href: impl fmt::Display) -> PatchElements {
        askama_datastar::go(&href.to_string())
    }
}

component!(Confirm);

/// A failure said inside a sheet: words in a paragraph, markup in a block.
#[derive(Template)]
#[template(path = "sheet_error.html")]
struct SheetError<'m> {
    sheet: &'m str,
    message: Content<'m>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flat::Flat as _;

    #[test]
    fn a_sheet_is_named_by_its_title_and_closes_with_no_script() {
        let sheet = Sheet::new("add", "add a download")
            .close("close")
            .body("Paste a link.")
            .flat();
        assert!(sheet.contains("aria-labelledby=\"add-title\""), "{sheet}");
        assert!(
            sheet.contains("<h2 id=\"add-title\">add a download</h2>"),
            "{sheet}"
        );
        assert!(
            sheet.contains("commandfor=\"add\" command=\"close\""),
            "{sheet}"
        );
        assert!(sheet.contains("closedby=\"any\""), "{sheet}");
    }

    #[test]
    fn a_sheets_buttons_are_in_its_head() {
        for sheet in [
            Sheet::new("add", "add a download")
                .close("cancel")
                .action(Button::primary("verb"))
                .body("Paste a link.")
                .flat(),
            Confirm::new("cancel").flat(),
        ] {
            let (head, rest) = sheet.split_once("</header>").expect("a sheet has a head");
            assert!(
                !head.contains("compact"),
                "a head's buttons are one size: {head}"
            );
            assert!(head.contains("<header class=\"frost\""), "{head}");
            assert_eq!(head.matches("<button").count(), 2, "{head}");
            let cancel = head.find(">cancel<").expect("the head has its cancel");
            let verb = head.rfind("<button").expect("the head has its verb");
            assert!(cancel < verb, "cancel leads, the verb is last: {head}");
            assert!(
                !rest.contains("<button") && !rest.contains("<footer"),
                "{rest}"
            );
        }
        assert!(
            !Sheet::new("plain", "plain").flat().contains("actions"),
            "a sheet with no buttons has no row for them"
        );
    }

    #[test]
    fn opening_a_sheet_never_focuses_its_action() {
        let sheet = || Sheet::new("gone", "delete it?").action(Button::bordered("delete").bad());
        let title = "<h2 id=\"gone-title\" tabindex=\"-1\" autofocus>";
        assert!(sheet().flat().contains(title));
        let closes = sheet().close("cancel").flat();
        assert!(
            closes.contains("command=\"close\" autofocus>cancel<"),
            "{closes}"
        );
        let field = crate::Input::text("name").autofocus().flat();
        let filled = sheet().close("cancel").body(Markup::kit(field)).flat();
        assert_eq!(
            filled.matches(" autofocus").count(),
            1,
            "a field that asks for the focus has it alone: {filled}"
        );
        assert!(
            sheet()
                .body(Markup::kit("<p>no autofocus here</p>".into()))
                .flat()
                .contains(title),
            "the word is not the attribute"
        );
    }

    #[test]
    fn autofocus_is_read_from_tags_alone() {
        for on in [
            "<input autofocus>",
            "<p>a</p><input value=\"a > b\" autofocus />",
            "<i autofocus=\"\">",
        ] {
            assert!(has_autofocus(on), "{on}");
        }
        for off in [
            "<p> autofocus </p>",
            "<input value=\" autofocus \">",
            "autofocus",
            "<input data-autofocus>",
        ] {
            assert!(!has_autofocus(off), "{off}");
        }
    }

    #[test]
    fn a_sheet_that_loads_reads_its_body_as_it_opens() {
        let sheet = Sheet::new("mover", "move to")
            .loads("/albums/1/mover?x='y'")
            .to_string();
        assert!(
            sheet.contains("data-url=\"/albums/1/mover?x=&#39;y&#39;\""),
            "{sheet}"
        );
        assert!(
            sheet.contains("data-on:command=\"evt.command == 'show-modal' &amp;&amp;"),
            "{sheet}"
        );
        assert!(
            sheet.contains("@get(el.dataset.url, {retryMaxCount: 1})"),
            "a sheet the person just opened gives up after a second attempt: {sheet}"
        );
        assert!(sheet.contains("<section></section>"), "{sheet}");
        let fill = format!("{:?}", Sheet::fill("mover", "<b>"));
        assert!(fill.contains("#mover > section"), "{fill}");
        assert!(fill.contains("&#60;b&#62;"), "{fill}");
        let dismiss = format!("{:?}", Sheet::dismiss("mover"));
        assert!(dismiss.contains("close()"), "{dismiss}");
    }

    #[test]
    fn a_sheet_that_loads_closes_when_the_read_fails() {
        let sheet = Sheet::new("mover", "move to")
            .loads("/mover")
            .action(Button::primary("move"))
            .to_string();
        assert!(
            sheet.contains(
                "from === el ? ['error', 'retries-failed'].includes(type) &amp;&amp; el.close()"
            ),
            "a failed read must not leave the ensō turning: {sheet}"
        );
        let css = include_str!("../kit.css");
        assert!(
            css.contains("dialog.sheet[data-url]:has(> section[aria-busy=\"true\"]) > header > .actions > :not([command=\"close\"]) {\n    visibility: hidden;"),
            "its actions wait for the body, out of Tab's reach too"
        );
    }

    #[test]
    fn every_sheet_keeps_above_the_keyboard() {
        for sheet in [
            Sheet::new("a", "a").to_string(),
            Confirm::new("cancel").to_string(),
        ] {
            assert!(sheet.contains("--keyboard-inset"), "{sheet}");
        }
        assert!(
            !KEYBOARD_INSET.contains('"') && !KEYBOARD_INSET.contains(';'),
            "one expression, in a double-quoted attribute"
        );
    }

    #[test]
    fn confirm_cannot_be_answered_before_its_own_preview_arrives() {
        let sheet = Confirm::new("cancel").to_string();
        assert!(
            sheet.contains(
                "data-attr:aria-disabled=\"(!$_kitconfirm.ready || $_kitconfirmbusy) &amp;&amp; 'true'\""
            ) && sheet.contains("data-on:click=\"!$_kitconfirm.ready || $_kitconfirmbusy || ("),
            "yes must wait for the sheet to be ready: {sheet}"
        );
        assert!(
            OPEN_CONFIRM.contains("$_kitconfirm.ready = !el.dataset.preview"),
            "opening for a preview must clear readiness until the preview lands"
        );
        assert!(
            sheet.contains("el._kitpreview?.abort(), el.replaceChildren()"),
            "every opening must abort the last one's preview, or a late answer could land under another question"
        );
        let [_, ready] = Confirm::preview(Markup::kit("<p>two files</p>".into()));
        assert!(
            format!("{ready:?}").contains("ready"),
            "the preview's answer readies the sheet"
        );
    }

    #[test]
    fn an_error_shows_inside_the_sheet_escaped() {
        for (patch, id) in [
            (Confirm::error("refused: <403>"), "kit-confirm-error"),
            (Sheet::error("add", "refused: <403>"), "add-error"),
        ] {
            let patch = format!("{patch:?}");
            assert!(patch.contains(&format!("id=\\\"{id}\\\"")), "{patch}");
            assert!(patch.contains("&#60;403&#62;"), "{patch}");
        }
        let sheet = Sheet::new("add", "add a download").to_string();
        assert!(sheet.contains("<p id=\"add-error\""), "{sheet}");
    }

    #[test]
    #[should_panic(expected = "/\\t/evil.example")]
    fn go_refuses_a_path_a_browser_would_read_as_another_host() {
        let _ = Confirm::go("/\t/evil.example");
    }

    #[test]
    fn markup_in_an_error_is_a_block() {
        let patch = format!("{:?}", Confirm::error(Markup::kit("<p>a</p>".into())));
        assert!(
            patch.contains("<div id=\\\"kit-confirm-error\\\""),
            "{patch}"
        );
    }

    #[test]
    fn a_running_answer_cannot_be_dismissed() {
        let sheet = Confirm::new("cancel").to_string();
        assert!(
            sheet.contains("data-attr:closedby=\"$_kitconfirmbusy ? 'none' : 'any'\""),
            "{sheet}"
        );
    }

    #[test]
    fn a_confirm_opener_reads_only_its_own_data() {
        assert!(
            !OPEN_CONFIRM.contains('"'),
            "the expression sits in a double-quoted attribute"
        );
        for read in [
            "el.dataset.ask",
            "el.dataset.yes",
            "el.dataset.url",
            "el.dataset.preview",
        ] {
            assert!(OPEN_CONFIRM.contains(read), "{read}");
        }
    }
}
