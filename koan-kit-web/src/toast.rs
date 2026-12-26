//! News of something that happened elsewhere: a [`Toast`], and the region they stack in, [`Toasts`].

use std::fmt;

use askama::Template;
use askama_datastar::{ElementPatchMode, PatchElements};

use crate::arg::{Content, Markup, Text, address};
use crate::attrs::{Attrs, component, css_ident};
use crate::slot::Wrap;
use crate::status::Tone;

/// Gone once it has faded, been dismissed or been followed. It is hidden and not removed, so that a page the server keeps
/// in step still has the element the server will take away.
const GONE: &str = "evt.target === el && (el.hidden = true)";

/// A press on its link or its dismiss button.
const PRESSED: &str = "evt.target.closest('a, button') && (el.hidden = true)";

/// News over the page of something the reader did not just do: a message that came, a download that failed.
/// `kit::Toast::new("message-7", "burial-fan").detail("have you got the vinyl rip?").href("/chat/burial-fan")`.
///
/// It goes by itself after ten seconds, which wait while it is pointed at or holds the focus. So it is for what can be
/// found again elsewhere, such as in a [`Drawer`](crate::Drawer). What a person's own action did is a
/// [`Flash`](crate::Flash).
///
/// It stands in the page's [`Toasts`], below those that came before it. A handler adds one with [`show`](Self::show);
/// a page drawn again as things change draws those of the last few seconds, each with its own id, and each is seen once.
#[must_use = "a toast draws nothing until it is rendered"]
#[derive(Clone, Debug, Template)]
#[template(path = "toast.html")]
pub struct Toast<'a> {
    title: Text<'a>,
    detail: Text<'a>,
    href: Text<'a>,
    dismiss: Text<'a>,
    tone: Option<Tone>,
    attrs: Attrs<'a>,
}

impl<'a> Toast<'a> {
    /// One saying `title`, with an id no other has.
    pub fn new(id: impl Into<Text<'a>>, title: impl Into<Text<'a>>) -> Self {
        let mut attrs = Attrs::default();
        attrs.set_id(id.into());
        Self {
            title: title.into(),
            detail: Text::default(),
            href: Text::default(),
            dismiss: Text::default(),
            tone: None,
            attrs,
        }
    }

    /// What there is to say of it, cut short after two lines.
    pub fn detail(mut self, detail: impl Into<Text<'a>>) -> Self {
        self.detail = detail.into();
        self
    }

    /// Where it leads, from its title.
    pub fn href(mut self, href: impl fmt::Display) -> Self {
        self.href = address(href);
        self
    }

    /// A button that dismisses it, named `label`.
    pub fn dismiss(mut self, label: impl Into<Text<'a>>) -> Self {
        self.dismiss = label.into();
        self
    }

    /// Edged in the tone, for one that wants a person: `Warn` or `Bad`. The others draw as a plain one.
    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = matches!(tone, Tone::Warn | Tone::Bad).then_some(tone);
        self
    }

    /// The toast as a patch that adds it to the page's [`Toasts`], for a handler's answer or a stream.
    #[must_use]
    pub fn show(&self) -> PatchElements {
        self.html()
            .patch()
            .selector(format!("#{}", css_ident(Toasts::ID)))
            .mode(ElementPatchMode::Append)
    }
}

component!(Toast);

/// Where a page's [`Toast`]s stack, along its foot: `kit::Toasts::new()`, once in the page's shell.
///
/// The page's [`Flash`](crate::Flash) region can stand in it, in the block of a `{% filter kit::wrap(kit::Toasts::new()) %}`,
/// and then neither covers the other. It is a live region, so each toast is read out as it comes. The newest four show, and
/// one before them has its turn as they go.
#[must_use = "a region draws nothing until it is rendered"]
#[derive(Clone, Debug, Template)]
#[template(path = "toasts.html")]
pub struct Toasts<'a> {
    content: Content<'a>,
    attrs: Attrs<'a>,
}

impl Toasts<'_> {
    /// The id of the region, which [`Toast::show`] adds to.
    pub const ID: &'static str = "toasts";

    /// The region, empty.
    pub fn new() -> Self {
        let mut attrs = Attrs::default();
        attrs.set_id(Self::ID.into());
        Self {
            content: Content::default(),
            attrs,
        }
    }
}

impl Default for Toasts<'_> {
    fn default() -> Self {
        Self::new()
    }
}

impl Wrap for Toasts<'_> {
    fn wrap(mut self, content: Markup) -> Self {
        self.content = content.into();
        self
    }
}

component!(Toasts);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flat::Flat as _;

    #[test]
    fn a_toast_leads_to_what_it_is_about() {
        let toast = Toast::new("m-7", "<ann>")
            .detail("a & b")
            .href("/chat?name='ann'")
            .dismiss("dismiss")
            .tone(Tone::Bad)
            .flat();
        assert!(
            toast.starts_with(
                "<div class=\"toast news bad\" data-preserve-attr=\"hidden\" id=\"m-7\""
            ),
            "{toast}"
        );
        assert!(
            toast.contains("<a href=\"/chat?name=&#39;ann&#39;\">&#60;ann&#62;</a>"),
            "{toast}"
        );
        assert!(toast.contains("a &#38; b"), "{toast}");
        assert!(toast.contains("aria-label=\"dismiss\""), "{toast}");
        let plain = Toast::new("m-8", "filed").tone(Tone::Ok).flat();
        assert!(plain.contains("class=\"toast news\""), "{plain}");
        assert!(
            !plain.contains("<a") && !plain.contains("<button") && !plain.contains("about"),
            "{plain}"
        );
    }

    #[test]
    fn a_toast_is_added_to_the_region() {
        let patch = format!("{:?}", Toast::new("m-7", "ann").show());
        assert!(patch.contains("#toasts"), "{patch}");
        assert!(patch.contains("Append"), "{patch}");
        let region = Toasts::new().to_string();
        assert_eq!(
            region,
            "<div class=\"toasts\" role=\"log\" data-preserve-attr=\"popover\" id=\"toasts\"></div>"
        );
    }
}
