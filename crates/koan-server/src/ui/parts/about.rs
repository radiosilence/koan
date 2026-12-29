//! What has been written about an artist or album: the biography or
//! description, pictures, reviews and controversies, each credited and leading
//! to where it is from. Drawn from what the server holds, so a page waits for
//! nobody; a part of its own, sent again as more is gathered.

use std::hash::{DefaultHasher, Hash, Hasher as _};

use askamastar::{Changes, Part, view};
use axum::http::StatusCode;
use axum::response::Result;
use koan_core::db::queries::gathered::GatheredKind;
use koan_core::gathered::{self, Found, Picture, quotation, review_url, stars};
use koan_core::remote::metamuse::Review;
use koan_core::{album_info, artist_info};
use koan_kit_web as kit;
use rusqlite::Connection;

use crate::share::blocking;
use crate::ui::live::Topic;
use crate::ui::routes::_signed_in::ui::Picture as Address;
use crate::ui::{Logged, UiState, open};

/// What the page opens with; the rest is under "more".
const QUOTES: usize = 4;
const SCORES: usize = 6;

/// Whose page it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Subject {
    Artist(i64),
    Album(i64),
}

impl Subject {
    pub(in crate::ui) fn new(kind: GatheredKind, id: i64) -> Self {
        match kind {
            GatheredKind::Artist => Self::Artist(id),
            GatheredKind::Album => Self::Album(id),
        }
    }

    fn key(self) -> (GatheredKind, i64) {
        match self {
            Self::Artist(id) => (GatheredKind::Artist, id),
            Self::Album(id) => (GatheredKind::Album, id),
        }
    }

    /// The text its page opens with, if anything has been written.
    fn text(self, conn: &Connection) -> Option<Written> {
        match self {
            Self::Artist(id) => {
                let info = artist_info::cached(conn, id).logged()??;
                let source = info
                    .bio_url
                    .as_deref()
                    .map(|u| artist_info::site(u).to_owned());
                Some(Written::new(info.bio?, info.bio_url, source))
            }
            Self::Album(id) => {
                let info = album_info::cached(conn, id).logged()??;
                Some(Written::new(info.about?, info.url, info.source))
            }
        }
    }
}

/// The text a page opens with.
struct Written {
    paragraphs: Vec<String>,
    /// Whose it is, and where.
    from: Option<(String, String)>,
}

impl Written {
    fn new(text: String, url: Option<String>, source: Option<String>) -> Self {
        let linked = |u: &String| u.starts_with("https://") || u.starts_with("http://");
        Self {
            paragraphs: text
                .lines()
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(str::to_owned)
                .collect(),
            from: source.zip(url.filter(linked)),
        }
    }
}

struct Account {
    /// Its own on this page and across pages: what is open stays so as the
    /// region is drawn again, and opens nothing on the next page.
    id: String,
    heading: String,
    text: Written,
}

/// The first few of a section, and the rest.
struct Few<T> {
    first: Vec<T>,
    rest: Vec<T>,
}

impl<T> Few<T> {
    fn of(mut all: Vec<T>, few: usize) -> Self {
        let rest = all.split_off(few.min(all.len()));
        Self { first: all, rest }
    }
}

#[view("parts/about.html")]
pub struct About {
    subject: Subject,
    /// What the ids of this page's parts begin with.
    key: String,
    text: Option<Written>,
    pictures: Vec<Picture>,
    /// Reviews with words to quote, then those that are a score alone.
    quoted: Few<Review>,
    scored: Few<Review>,
    controversies: Vec<Account>,
    /// Whether every source has answered, or there is none to.
    complete: bool,
}

impl Part for About {
    /// Whose page it is, and whether it was all there would be.
    type Key = (Subject, bool);
    type Cx = UiState;

    fn key(&self) -> (Subject, bool) {
        (self.subject, self.complete)
    }

    async fn load((subject, _): (Subject, bool), ui: &UiState) -> Result<Self> {
        let ui = ui.clone();
        let read = blocking(move || Some(Self::read(&open(&ui.pool)?.conn, &ui, subject)));
        Ok(read.await.ok_or(StatusCode::SERVICE_UNAVAILABLE)?)
    }

    /// Nothing once there is no more to come, or each page left open would be
    /// loaded again every minute as its stream connects. What a source says
    /// later is on the page when it is next opened.
    fn changes((subject, complete): (Subject, bool), ui: &UiState) -> Changes {
        if complete {
            return Changes::default();
        }
        ui.topics.follow([Topic::Gathered(subject)])
    }
}

impl About {
    /// For a page being opened: what it lacks is asked for ahead of the rest
    /// of the library.
    pub(in crate::ui) fn opened(conn: &Connection, ui: &UiState, subject: Subject) -> Self {
        let about = Self::read(conn, ui, subject);
        if !about.complete {
            let (kind, id) = subject.key();
            gathered::want(&ui.pool, kind, id).logged();
        }
        about
    }

    /// As it stands. Empty where it cannot be read, since the records and
    /// tracks of the page are worth showing without it.
    fn read(conn: &Connection, ui: &UiState, subject: Subject) -> Self {
        let (kind, id) = subject.key();
        let held = gathered::held(&ui.pool, kind, id).logged();
        let mut found = held.unwrap_or_default();
        found.complete =
            found.complete || !(ui.may_come)(&ui.pool, kind, id).logged().unwrap_or(false);
        Self::new(subject, subject.text(conn), found)
    }

    fn new(subject: Subject, text: Option<Written>, found: Found) -> Self {
        let key = match subject {
            Subject::Artist(id) => format!("about-artist-{id}"),
            Subject::Album(id) => format!("about-album-{id}"),
        };
        let (quoted, scored) = found.reviews.into_iter().partition(|r| r.excerpt.is_some());
        Self {
            text: text.filter(|t| !t.paragraphs.is_empty()),
            pictures: found.pictures,
            quoted: Few::of(quoted, QUOTES),
            scored: Few::of(scored, SCORES),
            controversies: found
                .controversies
                .into_iter()
                .map(|c| Account {
                    id: format!("{key}-{:x}", hash(&(&c.heading, &c.url))),
                    heading: c.heading,
                    text: Written::new(c.text, Some(c.url), Some(c.source)),
                })
                .collect(),
            complete: found.complete,
            key,
            subject,
        }
    }

    /// The pictures full size, over the page.
    fn viewer(&self) -> kit::Viewer<'_> {
        let count = self.pictures.len();
        let slides = self.pictures.iter().enumerate().map(|(n, p)| {
            let credit = Credit {
                url: &p.url,
                credit: &p.credit,
            };
            let slide = kit::Slide::new(Address::at(p.id).whole(true).to_string());
            let slide = match p.width.zip(p.aspect.filter(|aspect| *aspect > 0.0)) {
                Some((width, aspect)) => slide.size(width, (width as f32 / aspect) as u32),
                None => slide,
            };
            slide
                .id(self.id(&format!("picture-{}", p.id)))
                .small(Address::at(p.id).to_string())
                .alt(format!("Picture {} of {count}", n + 1))
                .caption(kit::Markup::render(&credit).logged().unwrap_or_default())
        });
        kit::Viewer::new(self.id("viewer"), "Pictures").slides(slides)
    }

    fn more_reviews(&self) -> usize {
        self.quoted.rest.len() + self.scored.rest.len()
    }

    fn more(&self, count: usize) -> String {
        format!("{count} more")
    }

    fn id(&self, part: &str) -> String {
        format!("{}-{part}", self.key)
    }

    fn quotation(&self, words: &str) -> String {
        quotation(words)
    }

    /// A review's score as stars, where it was printed as stars.
    fn stars(&self, review: &Review) -> Option<kit::Stars<'static>> {
        let score = stars(review.rating.as_deref()?)?;
        Some(kit::Stars::new(score.halves, score.of))
    }

    /// Where the review can be read, if it is online.
    fn address<'a>(&self, review: &'a Review) -> Option<&'a str> {
        review_url(&review.url)
    }

    /// The critic and the year, or whichever is known.
    fn byline(&self, review: &Review) -> Option<String> {
        let year = review.published_at.as_deref().and_then(|at| at.get(..4));
        let said: Vec<&str> = [review.author.as_deref(), year]
            .into_iter()
            .flatten()
            .collect();
        (!said.is_empty()).then(|| said.join(", "))
    }
}

/// Whose a picture is, leading to where it is from.
#[derive(askama::Template)]
#[template(path = "parts/credited.html")]
struct Credit<'a> {
    url: &'a str,
    credit: &'a str,
}

fn hash(of: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    of.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests;
