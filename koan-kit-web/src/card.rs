//! A [`Card`]: one thing on a panel of its own.

use std::fmt;

use askama::Template;

use crate::arg::{Content, Markup, Text, address};
use crate::attrs::{Attrs, component};
use crate::slot::Wrap;
use crate::status::{Status, Tone};

/// One thing on a panel of its own: a download, a peer, a connector.
/// `kit::Card::new("Untrue").status(kit::Status::ok("downloading")).about("from burial-fan")`.
///
/// Its title leads, with a [`status`](Self::status) or anything else [`trailing`](Self::trailing) at the far end and a
/// line [`about`](Self::about) it beneath. The rest is the markup of a `{% filter kit::wrap(card) %}` block, where a
/// line about it that holds links is an element of class `about`, and its buttons go last in one of class `actions`.
#[must_use = "a card draws nothing until it is rendered"]
#[derive(Clone, Debug, Template)]
#[template(path = "card.html")]
pub struct Card<'a> {
    title: Text<'a>,
    href: Text<'a>,
    new_tab: bool,
    within: Vec<(Text<'a>, Text<'a>)>,
    hint: Text<'a>,
    heading: Option<u8>,
    statuses: Vec<Status<'a>>,
    trailing: Content<'a>,
    about: Content<'a>,
    tone: Option<Tone>,
    edge: Option<Tone>,
    body: Markup,
    attrs: Attrs<'a>,
}

impl<'a> Card<'a> {
    /// One titled `title`.
    pub fn new(title: impl Into<Text<'a>>) -> Self {
        Self {
            title: title.into(),
            href: Text::default(),
            new_tab: false,
            within: Vec::new(),
            hint: Text::default(),
            heading: None,
            statuses: Vec::new(),
            trailing: Content::default(),
            about: Content::default(),
            tone: None,
            edge: None,
            body: Markup::default(),
            attrs: Attrs::default(),
        }
    }

    /// Where its title leads: a page of its own.
    pub fn href(mut self, href: impl fmt::Display) -> Self {
        self.href = address(href);
        self
    }

    /// Opens where its title leads in a new tab, for a page on another site.
    pub fn new_tab(mut self) -> Self {
        self.new_tab = true;
        self
    }

    /// What its title is within, a link before it and a slash after; each call goes a level further in:
    /// `kit::Card::new("Untrue").within("Music", "/music").within("Burial", "/music/burial")`.
    pub fn within(mut self, label: impl Into<Text<'a>>, href: impl fmt::Display) -> Self {
        self.within.push((label.into(), address(href)));
        self
    }

    /// Its title in full, shown over it, when the title is a short form.
    pub fn hint(mut self, hint: impl Into<Text<'a>>) -> Self {
        self.hint = hint.into();
        self
    }

    /// Its title as a heading of `level`, so a page of cards can be read by its headings: 2 under the page's own. It is
    /// drawn the same at every level.
    ///
    /// # Panics
    ///
    /// When `level` is not 2 to 6.
    pub fn heading(mut self, level: u8) -> Self {
        assert!(
            (2..=6).contains(&level),
            "a card's heading is 2 to 6, not {level}: 1 is the page's own"
        );
        self.heading = Some(level);
        self
    }

    /// The element its title is.
    fn title_element(&self) -> &'static str {
        match self.heading {
            None => "strong",
            Some(2) => "h2",
            Some(3) => "h3",
            Some(4) => "h4",
            Some(5) => "h5",
            Some(_) => "h6",
        }
    }

    /// How it stands. Each call adds one, for a card that stands in more than one way.
    pub fn status(mut self, status: Status<'a>) -> Self {
        self.statuses.push(status);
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

    /// One that wants a person's attention, marked along its leading edge. The other tones draw no mark, so a list can
    /// pass each card's own; [`edge`](Self::edge) draws any.
    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = matches!(tone, Tone::Warn | Tone::Bad).then_some(tone);
        self
    }

    /// Marked along its leading edge in `tone`, whichever it is and whatever its [`tone`](Self::tone): `Tone::Ok` for the one in use, or the best of several.
    pub fn edge(mut self, tone: Tone) -> Self {
        self.edge = Some(tone);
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
    use crate::flat::Flat as _;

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
    fn a_card_can_be_named_by_its_path_and_stand_in_two_ways() {
        let card = Card::new("Untrue")
            .within("Music", "/music")
            .within("Burial <3", "/music/burial")
            .href("https://example.com/untrue")
            .new_tab()
            .status(Status::ok("shared"))
            .status(Status::warn("incomplete"))
            .flat();
        assert!(
            card.contains(
                "<strong><a href=\"/music\">Music</a> / <a href=\"/music/burial\">Burial &#60;3</a> / \
                 <a href=\"https://example.com/untrue\" target=\"_blank\" rel=\"noopener\">Untrue</a></strong>"
            ),
            "{card}"
        );
        let (shared, incomplete) = (card.find("shared"), card.find("incomplete"));
        assert!(shared.is_some() && shared < incomplete, "{card}");
    }

    #[test]
    fn only_a_tone_that_wants_attention_marks_the_edge() {
        let marked = |tone| Card::new("x").tone(tone).to_string();
        assert!(marked(Tone::Warn).contains("class=\"panel card edge-warn\""));
        assert!(marked(Tone::Bad).contains("class=\"panel card edge-bad\""));
        assert!(marked(Tone::Ok).contains("class=\"panel card\""));
        let edged = Card::new("x").edge(Tone::Ok).to_string();
        assert!(
            edged.contains("class=\"panel card edge-ok\""),
            "a mark asked for is drawn: {edged}"
        );
        let both = Card::new("x").edge(Tone::Ok).tone(Tone::Wait).to_string();
        assert!(
            both.contains("class=\"panel card edge-ok\""),
            "in either order: {both}"
        );
    }

    #[test]
    fn a_card_can_be_one_of_the_pages_headings() {
        let card = Card::new("Untrue").heading(3).href("/jobs/1").to_string();
        assert!(
            card.contains("<h3><a href=\"/jobs/1\">Untrue</a></h3>") && !card.contains("<strong"),
            "{card}"
        );
    }

    #[test]
    #[should_panic(expected = "2 to 6, not 1")]
    fn a_card_is_never_the_pages_own_heading() {
        let _ = Card::new("Untrue").heading(1);
    }
}
