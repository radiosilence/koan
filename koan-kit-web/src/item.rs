//! One thing of a list, as a panel of its own: an [`Item`].

use askama::Template;

use crate::arg::{Markup, Text};
use crate::attrs::{Attrs, component};
use crate::slot::Wrap;
use crate::status::{Status, Tone};

/// One thing of a list with a state and actions of its own, such as a download: its name leads a panel, with how it
/// stands at the far end. `kit::Item::new(name).status(kit::Status::ok("downloading"))`.
///
/// What is under the name is the markup of a `{% filter kit::wrap(item) %}` block. A line about it, such as where it
/// comes from or goes, carries the class `about`; a [`Transfer`](crate::Transfer), a [`Disclosure`](crate::Disclosure)
/// and a row of buttons follow as they are.
#[must_use = "an item draws nothing until it is rendered"]
#[derive(Clone, Debug, Template)]
#[template(path = "item.html")]
pub struct Item<'a> {
    name: Text<'a>,
    href: Text<'a>,
    hint: Text<'a>,
    status: Option<Status<'a>>,
    tone: Option<Tone>,
    body: Markup,
    attrs: Attrs<'a>,
}

impl<'a> Item<'a> {
    /// The thing called `name`.
    pub fn new(name: impl Into<Text<'a>>) -> Self {
        Self {
            name: name.into(),
            href: Text::default(),
            hint: Text::default(),
            status: None,
            tone: None,
            body: Markup::default(),
            attrs: Attrs::default(),
        }
    }

    /// Where its name leads: a page of its own.
    pub fn href(mut self, href: impl Into<Text<'a>>) -> Self {
        self.href = href.into();
        self
    }

    /// Its name in full, shown over it, when the name is a short form.
    pub fn hint(mut self, hint: impl Into<Text<'a>>) -> Self {
        self.hint = hint.into();
        self
    }

    /// How it stands.
    pub fn status(mut self, status: Status<'a>) -> Self {
        self.status = Some(status);
        self
    }

    /// One that wants a person's attention, marked along its leading edge. The other tones draw no mark.
    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = matches!(tone, Tone::Warn | Tone::Bad).then_some(tone);
        self
    }
}

impl Wrap for Item<'_> {
    fn wrap(mut self, content: Markup) -> Self {
        self.body = content;
        self
    }
}

component!(Item);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_leads_with_its_name_and_how_it_stands() {
        let item = Item::new("Untrue <3")
            .href("/jobs/1")
            .hint("Burial/Untrue")
            .status(Status::ok("downloading"))
            .id("job-1")
            .wrap(Markup::kit("<p class=\"about\">from jc</p>".into()))
            .to_string();
        assert!(item.contains("class=\"panel item\" id=\"job-1\""), "{item}");
        assert!(
            item.contains(
                "<strong title=\"Burial/Untrue\"><a href=\"/jobs/1\">Untrue &#60;3</a></strong>"
            ),
            "{item}"
        );
        assert!(
            item.contains("downloading") && item.contains("from jc"),
            "{item}"
        );
        let plain = Item::new("Untrue").to_string();
        assert!(plain.contains("<strong>Untrue</strong>"), "{plain}");
    }

    #[test]
    fn only_a_tone_that_wants_attention_marks_the_edge() {
        let marked = |tone| Item::new("x").tone(tone).to_string();
        assert!(marked(Tone::Warn).contains("class=\"panel item edge-warn\""));
        assert!(marked(Tone::Bad).contains("class=\"panel item edge-bad\""));
        assert!(marked(Tone::Ok).contains("class=\"panel item\""));
    }
}
