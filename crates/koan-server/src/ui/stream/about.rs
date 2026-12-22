//! An artist's or album's page live: what has been written about it, as the
//! server gathers it.

use askama_datastar::Last;

use super::{Changed, Live, Pass, Shown, Topic, last};
use crate::auth::AuthUser;
use crate::share::blocking;
use crate::ui::UiState;
use crate::ui::parts::about::Subject;

pub(in crate::ui) struct About {
    subject: Option<Subject>,
    sent: Last,
}

impl Live for About {
    /// Reading a library for the first time stores something every second for
    /// hours, nearly all of it about others.
    const THROTTLE: std::time::Duration = std::time::Duration::from_secs(1);

    fn open(s: &UiState, _: &AuthUser, shown: &Shown) -> Self {
        let path = shown.url.split(['?', '#']).next().unwrap_or_default();
        Self {
            subject: Subject::of(s.route(path)),
            sent: last(),
        }
    }

    async fn draw(&mut self, s: &UiState, c: &Changed) -> Pass {
        let Some(subject) = self.subject.filter(|_| c.topic(Topic::Gathered)) else {
            return Pass::Nothing;
        };
        let state = s.clone();
        match blocking(move || subject.region(&state)).await {
            Some(html) => Pass::Drew(self.sent.send(&html).into_iter().collect()),
            None => Pass::Failed,
        }
    }
}
