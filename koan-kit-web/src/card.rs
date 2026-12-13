//! A [`Card`]: one thing on a panel of its own.

use askama::Template;

use crate::arg::{Content, Markup, Text};
use crate::attrs::{Attrs, component};
use crate::slot::Wrap;
use crate::status::{Status, Tone};

/// One thing on a panel of its own: a download, a peer, a connector.
/// `kit::Card::new("Untrue").status(kit::Status::ok("downloading")).about("from burial-fan")`.
///
/// Its title leads, with a [`status`](Self::status) or anything else [`trailing`](Self::trailing) at the far end and a
/// line [`about`](Self::about) it beneath. The rest is the markup of a `{% filter kit::wrap(card) %}` block, where a
/// line about it that holds links is an element of class `about`.
#[must_use = "a card draws nothing until it is rendered"]
#[derive(Clone, Debug, Template)]
#[template(path = "card.html")]
pub struct Card<'a> {
    title: Text<'a>,
    href: Text<'a>,
    hint: Text<'a>,
    status: Option<Status<'a>>,
    trailing: Content<'a>,
    about: Content<'a>,
    tone: Option<Tone>,
    body: Markup,
    attrs: Attrs<'a>,
}

impl<'a> Card<'a> {
    /// One titled `title`.
    pub fn new(title: impl Into<Text<'a>>) -> Self {
        Self {
            title: title.into(),
            href: Text::default(),
            hint: Text::default(),
            status: None,
            trailing: Content::default(),
            about: Content::default(),
            tone: None,
            body: Markup::default(),
            attrs: Attrs::default(),
        }
    }

    /// Where its title leads: a page of its own.
    pub fn href(mut self, href: impl Into<Text<'a>>) -> Self {
        self.href = href.into();
        self
    }

    /// Its title in full, shown over it, when the title is a short form.
    pub fn hint(mut self, hint: impl Into<Text<'a>>) -> Self {
        self.hint = hint.into();
        self
    }

    /// How it stands.
    pub fn status(mut self, status: Status<'a>) -> Self {
        self.status = Some(status);
        self
    }

    /// Anything else at the far end of the title: a count, a rate.
    pub fn trailing(mut self, trailing: impl Into<Content<'a>>) -> Self {
        self.trailing = trailing.into();
        self
    }

    /// A line about it, under the title.
    pub fn about(mut self, about: impl Into<Content<'a>>) -> Self {
        self.about = about.into();
        self
    }

    /// One that wants a person's attention, marked along its leading edge. The other tones draw no mark.
    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = matches!(tone, Tone::Warn | Tone::Bad).then_some(tone);
        self
    }
}

impl Wrap for Card<'_> {
    fn wrap(mut self, content: Markup) -> Self {
        self.body = content;
        self
    }
}

component!(Card);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_leads_with_its_name_and_how_it_stands() {
        let card = Card::new("Untrue <3")
            .href("/jobs/1")
            .hint("Burial/Untrue")
            .status(Status::ok("downloading"))
            .id("job-1")
            .wrap(Markup::kit("<p class=\"about\">from jc</p>".into()))
            .to_string();
        assert!(card.contains("class=\"panel card\" id=\"job-1\""), "{card}");
        assert!(
            card.contains(
                "<strong title=\"Burial/Untrue\"><a href=\"/jobs/1\">Untrue &#60;3</a></strong>"
            ),
            "{card}"
        );
        assert!(
            card.contains("downloading") && card.contains("from jc"),
            "{card}"
        );
        let counted = Card::new("lossy").trailing("12").about("<3").to_string();
        assert!(
            counted.contains("<span>12</span>")
                && counted.contains("<p class=\"about\">&#60;3</p>"),
            "{counted}"
        );
        let plain = Card::new("Untrue").to_string();
        assert!(
            !plain.contains("about") && !plain.contains("<span>"),
            "{plain}"
        );
        assert!(plain.contains("<strong>Untrue</strong>"), "{plain}");
    }

    #[test]
    fn only_a_tone_that_wants_attention_marks_the_edge() {
        let marked = |tone| Card::new("x").tone(tone).to_string();
        assert!(marked(Tone::Warn).contains("class=\"panel card edge-warn\""));
        assert!(marked(Tone::Bad).contains("class=\"panel card edge-bad\""));
        assert!(marked(Tone::Ok).contains("class=\"panel card\""));
    }
}
