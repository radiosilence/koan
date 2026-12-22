//! What has been written about an artist or album: the biography or
//! description, pictures, reviews and controversies, each credited and leading
//! to where it is from. Drawn from what the server holds, so a page waits for
//! nobody; its live stream sends the region again as more is gathered.

use askama::Template;
use axum::extract::Path;
use axum::response::Response;
use koan_core::db::queries::gathered::GatheredKind;
use koan_core::gathered::{self, Found, Picture, quotation, stars};
use koan_core::remote::metamuse::Review;
use koan_core::{album_info, artist_info};
use koan_kit_web as kit;

use crate::html::{Html, Render};
use crate::share::blocking;
use crate::ui::{Logged, UiState, open, paths};

/// What the page opens with; the rest is under "more".
const PICTURES: usize = 8;
const QUOTES: usize = 4;
const SCORES: usize = 6;
/// How tall a picture is drawn, as `h-40` in the template.
const HEIGHT: f32 = 160.0;

/// Whose page it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum Subject {
    Artist(i64),
    Album(i64),
}

impl Subject {
    /// The one whose page `route` is.
    pub(in crate::ui) fn of(route: &str) -> Option<Self> {
        let id = |pattern: &str| {
            let (before, _) = pattern.split_once('{')?;
            route.strip_prefix(before)?.parse().ok()
        };
        id(paths::ARTIST)
            .map(Self::Artist)
            .or_else(|| id(paths::ALBUM).map(Self::Album))
    }

    fn key(self) -> (GatheredKind, i64) {
        match self {
            Self::Artist(id) => (GatheredKind::Artist, id),
            Self::Album(id) => (GatheredKind::Album, id),
        }
    }

    /// The region for a page being opened: what it lacks is asked for ahead
    /// of the rest of the library.
    pub(in crate::ui) fn opened(self, s: &UiState) -> Option<Html> {
        let (kind, id) = self.key();
        let (html, complete) = self.draw(s)?;
        if !complete {
            gathered::want(&s.pool, kind, id).logged()?;
        }
        Some(html)
    }

    /// The region as it stands.
    pub(in crate::ui) fn region(self, s: &UiState) -> Option<Html> {
        Some(self.draw(s)?.0)
    }

    /// The region, and whether every source has answered.
    fn draw(self, s: &UiState) -> Option<(Html, bool)> {
        let text = {
            let db = open(&s.pool)?;
            match self {
                Self::Artist(id) => artist_info::cached(&db.conn, id).logged()?.and_then(|i| {
                    let source = i
                        .bio_url
                        .as_deref()
                        .map(|u| artist_info::site(u).to_owned());
                    Some(Written::new(i.bio?, i.bio_url, source))
                }),
                Self::Album(id) => album_info::cached(&db.conn, id)
                    .logged()?
                    .and_then(|i| Some(Written::new(i.about?, i.url, i.source))),
            }
        };
        let (kind, id) = self.key();
        let found = gathered::held(&s.pool, kind, id).logged()?;
        let complete = found.complete;
        Some((About::new(text, found).html(), complete))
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

#[derive(Template)]
#[template(path = "parts/about.html")]
struct About {
    text: Option<Written>,
    pictures: Few<Picture>,
    /// Reviews with words to quote, then those that are a score alone.
    quoted: Few<Review>,
    scored: Few<Review>,
    controversies: Vec<Account>,
}

impl About {
    fn new(text: Option<Written>, found: Found) -> Self {
        let (quoted, scored) = found.reviews.into_iter().partition(|r| r.excerpt.is_some());
        Self {
            text: text.filter(|t| !t.paragraphs.is_empty()),
            pictures: Few::of(found.pictures, PICTURES),
            quoted: Few::of(quoted, QUOTES),
            scored: Few::of(scored, SCORES),
            controversies: found
                .controversies
                .into_iter()
                .map(|c| Account {
                    heading: c.heading,
                    text: Written::new(c.text, Some(c.url), Some(c.source)),
                })
                .collect(),
        }
    }

    /// How wide a picture is drawn: a panorama or a pillar is cut to its
    /// middle.
    fn width(&self, picture: &Picture) -> u32 {
        (picture.aspect.unwrap_or(1.0).clamp(0.67, 2.2) * HEIGHT) as u32
    }

    fn picture(&self, picture: &Picture) -> String {
        paths::picture(picture.id)
    }

    fn more_reviews(&self) -> usize {
        self.quoted.rest.len() + self.scored.rest.len()
    }

    fn more(&self, count: usize) -> String {
        format!("{count} more")
    }

    fn controversy_id(&self, n: &usize) -> String {
        format!("about-controversy-{n}")
    }

    fn quotation(&self, words: &str) -> String {
        quotation(words)
    }

    /// A review's verdict: stars where it was printed as stars.
    fn verdict(&self, review: &Review) -> Option<String> {
        let rating = review.rating.as_deref()?;
        Some(stars(rating).unwrap_or_else(|| rating.to_owned()))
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

/// A picture a page was drawn with, passed on from its source, so a browser
/// asks nobody but this server. Only what is a picture by its bytes: a source
/// could send anything.
pub(in crate::ui) async fn picture(Path(id): Path<i64>) -> Response {
    let found = blocking(move || {
        let bytes = gathered::picture(id, false)
            .inspect_err(|e| log::info!("web UI: picture {id}: {e}"))
            .ok()??;
        let kind = koan_core::index::folder_art::image_mime(&bytes)?;
        Some((bytes, kind))
    })
    .await;
    let (bytes, kind) = found.unzip();
    // The id is of the address, so the same one is the same picture.
    crate::share::picture(bytes.map(Into::into), kind.unwrap_or_default(), true)
}

#[cfg(test)]
mod tests {
    use koan_core::db::queries::gathered::store_gathered;
    use koan_core::remote::metamuse::{Controversy, Gathered, GatheredPicture};

    use super::*;
    use crate::ui::fixture::*;

    fn review(n: usize, words: Option<&str>, rating: Option<&str>) -> Review {
        Review {
            publication: format!("Paper {n}"),
            url: format!("https://paper.example/{n}"),
            rating: rating.map(Into::into),
            author: Some("A. Critic".into()),
            published_at: Some("1997-06-01".into()),
            excerpt: words.map(Into::into),
        }
    }

    fn store(f: &Fixture, kind: GatheredKind, id: i64, gathered: &Gathered) {
        let db = Database::open(&f.dir.path().join("koan.db")).unwrap();
        let uid = queries::gathered::gathered_uid(&db.conn, kind, id, false)
            .unwrap()
            .unwrap();
        store_gathered(&db.conn, kind, &uid, gathered, 1).unwrap();
        koan_core::signal::gathered_written().bump();
    }

    async fn page(f: &Fixture, url: &str) -> String {
        let req = authed(&f.state, url).body(Body::empty()).unwrap();
        send(&f.app, req).await.body
    }

    fn artist(f: &Fixture) -> i64 {
        let db = Database::open(&f.dir.path().join("koan.db")).unwrap();
        queries::tracks_by_ids(&db.conn, &[f.track_id]).unwrap()[0]
            .artist_id
            .unwrap()
    }

    #[test]
    fn a_subject_is_read_from_its_page_alone() {
        assert_eq!(Subject::of("/artist/7"), Some(Subject::Artist(7)));
        assert_eq!(Subject::of("/album/8"), Some(Subject::Album(8)));
        for other in ["/artists", "/artist/7/share", "/albums", "/"] {
            assert_eq!(Subject::of(other), None, "{other}");
        }
    }

    #[tokio::test]
    async fn an_album_page_quotes_a_few_reviews_and_keeps_the_rest_under_more() {
        let f = setup(true);
        let url = format!("/album/{}", f.album_id);
        let empty = page(&f, &url).await;
        assert!(empty.contains(r#"<div id="about">"#), "{empty}");
        assert!(!empty.contains(">Reviews</h2>"), "{empty}");

        let mut reviews: Vec<Review> = (0..6)
            .map(|n| review(n, Some("Well good"), Some("4/5")))
            .collect();
        reviews.push(review(9, None, Some("B+")));
        let gathered = Gathered {
            reviews,
            ..Gathered::finished()
        };
        store(&f, GatheredKind::Album, f.album_id, &gathered);
        let html = page(&f, &url).await;
        let (first, rest) = html.split_once("about-reviews").expect("more");
        assert_eq!(first.matches("“Well good”").count(), QUOTES, "{html}");
        assert_eq!(rest.matches("“Well good”").count(), 2, "{html}");
        assert!(first.contains("★★★★☆") && first.contains("B+"), "{html}");
        assert!(first.contains("A. Critic, 1997"), "{html}");
    }

    #[tokio::test]
    async fn an_artist_page_shows_text_and_pictures_through_this_server_alone() {
        let f = setup(true);
        let id = artist(&f);
        {
            let db = Database::open(&f.dir.path().join("koan.db")).unwrap();
            db.conn
                .execute(
                    "INSERT INTO artist_info (artist_id, bio, bio_url, fetched_at)
                     VALUES (?1, 'One.' || char(10) || 'Two.', 'https://www.theaudiodb.com/artist/1', 1)",
                    [id],
                )
                .unwrap();
        }
        let gathered = Gathered {
            pictures: vec![GatheredPicture {
                url: "https://pictures.example/a.jpg".into(),
                thumbnail_url: Some("https://pictures.example/small.jpg".into()),
                width: Some(300),
                height: Some(200),
                source: "Wikimedia Commons".into(),
                credit: Some("A. Person".into()),
                licence: Some("CC BY 2.0".into()),
            }],
            controversies: vec![Controversy {
                heading: "The affair".into(),
                text: "It happened.".into(),
                source: "Wikipedia".into(),
                url: "javascript:alert(1)".into(),
            }],
            ..Gathered::finished()
        };
        store(&f, GatheredKind::Artist, id, &gathered);
        let html = page(&f, &format!("/artist/{id}")).await;
        assert!(
            html.contains(">One.</p>") && html.contains(">Two.</p>"),
            "{html}"
        );
        assert!(html.contains(">TheAudioDB</a>"), "{html}");
        assert!(html.contains("A. Person · CC BY 2.0"), "{html}");
        assert!(html.contains(r#"src="ui/picture/"#), "{html}");
        assert!(html.contains(r#"width="240""#), "{html}");
        assert!(!html.contains("small.jpg"), "{html}");
        assert!(!html.contains("javascript:alert"), "{html}");
    }

    #[tokio::test]
    async fn what_is_gathered_while_a_page_is_open_reaches_it() {
        let f = setup(true);
        let url = format!("/album/{}", f.album_id);
        let signals = serde_json::json!({ "url": url }).to_string();
        let query: String = form_urlencoded::byte_serialize(signals.as_bytes()).collect();
        let req = authed(&f.state, &format!("/ui/live?datastar={query}"))
            .header("datastar-request", "true")
            .body(Body::empty())
            .unwrap();
        let mut body = f
            .app
            .clone()
            .oneshot(req)
            .await
            .unwrap()
            .into_body()
            .into_data_stream();
        let gathered = Gathered {
            reviews: vec![review(1, Some("Late but good"), None)],
            ..Gathered::finished()
        };
        let mut stored = false;
        let read = async {
            use futures_util::StreamExt as _;
            let mut all = String::new();
            while let Some(Ok(chunk)) = body.next().await {
                all += &String::from_utf8_lossy(&chunk);
                if !stored && all.contains("id=\"about\"") {
                    assert!(!all.contains("Late but good"));
                    store(&f, GatheredKind::Album, f.album_id, &gathered);
                    stored = true;
                }
                if all.contains("Late but good") {
                    return true;
                }
            }
            false
        };
        let arrived = tokio::time::timeout(std::time::Duration::from_secs(10), read).await;
        assert_eq!(arrived, Ok(true));
    }

    #[tokio::test]
    async fn a_picture_no_page_was_drawn_with_is_not_fetched() {
        let f = setup(true);
        let req = authed(&f.state, "/ui/picture/1")
            .body(Body::empty())
            .unwrap();
        assert_eq!(send(&f.app, req).await.status, StatusCode::NOT_FOUND);
        let req = Request::get("/ui/picture/1").body(Body::empty()).unwrap();
        assert_eq!(send(&f.app, req).await.status, StatusCode::UNAUTHORIZED);
    }
}
