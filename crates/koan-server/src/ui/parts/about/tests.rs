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
    let (first, rest) = html
        .split_once(&format!("about-album-{}-reviews", f.album_id))
        .expect("more");
    assert_eq!(first.matches("“Well good”").count(), QUOTES, "{html}");
    assert_eq!(rest.matches("“Well good”").count(), 2, "{html}");
    assert!(
        first.contains("aria-label=\"4 out of 5\"") && first.contains("B+"),
        "{html}"
    );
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
        controversies: ["javascript:alert(1)", "https://en.wikipedia.org/wiki/A"]
            .map(|url| Controversy {
                heading: "The affair".into(),
                text: "It happened.".into(),
                source: "Wikipedia".into(),
                url: url.into(),
            })
            .into(),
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
    assert!(html.contains(r#"src="/ui/picture/"#), "{html}");
    assert!(html.contains("?whole=true"), "{html}");
    assert!(html.contains(r#"data-slide="0""#), "{html}");
    let after = html.split_once(">Controversies</h2>").unwrap().1;
    assert!(after.contains(">Pictures</h2>"), "the row is last: {html}");
    assert!(!html.contains("small.jpg"), "{html}");
    assert!(!html.contains("javascript:alert"), "{html}");
}

/// The page around it is not read again, and what is gathered on another
/// record is not for this page.
#[tokio::test]
async fn what_is_gathered_while_a_page_is_open_reaches_it_alone() {
    use futures_util::StreamExt as _;

    let f = setup(true);
    let url = format!("/album/{}", f.album_id);
    let opened = authed(&f.state, &url).body(Body::empty()).unwrap();
    let opened = send(&f.app, opened).await;
    assert_eq!(opened.attribute("data-live"), Some("parts"));
    let followed = following(&f.state, &url, &opened);
    let followed = f.app.clone().oneshot(followed).await.unwrap();
    let mut events = followed.into_body().into_data_stream();
    let mut said = async |within| {
        let next = tokio::time::timeout(std::time::Duration::from_millis(within), events.next());
        let bytes = next.await.ok()??.unwrap();
        Some(String::from_utf8_lossy(&bytes).into_owned())
    };

    let review = |words| Gathered {
        reviews: vec![review(1, Some(words), None)],
        ..Gathered::finished()
    };
    store(&f, GatheredKind::Artist, artist(&f), &review("Of somebody"));
    assert_eq!(said(500).await, None);

    store(
        &f,
        GatheredKind::Album,
        f.album_id,
        &review("Late but good"),
    );
    let part = said(10_000).await.expect("the part");
    assert!(part.contains("Late but good"), "{part}");
    assert!(!part.contains("Hymn"), "{part}");
}

/// It would be loaded again each minute for as long as it is open.
#[tokio::test]
async fn a_page_follows_nothing_once_every_source_has_answered() {
    use std::time::Duration;

    let f = setup(true);
    let url = format!("/album/{}", f.album_id);
    let open = async || {
        let page = authed(&f.state, &url).body(Body::empty()).unwrap();
        send(&f.app, page).await
    };
    let opened = open().await;
    assert_eq!(opened.attribute("data-live"), Some("parts"));

    let gathered = Gathered {
        reviews: vec![review(1, Some("Late but good"), None)],
        ..Gathered::finished()
    };
    store(&f, GatheredKind::Album, f.album_id, &gathered);
    // The page that is open is told, and has nothing to come back for once its
    // stream has ended.
    let follow = async |within| {
        let request = following(&f.state, &url, &opened);
        let (_, said) = askama_datastar::escaping::send(&f.app, request, within).await;
        said
    };
    let told = follow(Duration::from_secs(1)).await;
    assert!(told.contains("Late but good"), "{told}");
    let again = follow(Duration::from_secs(10)).await;
    assert!(again.contains("event: datastar-over"), "{again}");
    assert_eq!(open().await.attribute("data-live"), None);
}

/// Without a metamuse no source ever answers, so waiting for one would load the
/// page again each minute for as long as it is open.
#[tokio::test]
async fn a_page_follows_nothing_where_nobody_can_be_asked() {
    let f = setup_alone();
    for url in [
        format!("/album/{}", f.album_id),
        format!("/artist/{}", artist(&f)),
    ] {
        let page = authed(&f.state, &url).body(Body::empty()).unwrap();
        let opened = send(&f.app, page).await;
        assert_eq!(opened.status, StatusCode::OK, "{url}");
        assert_eq!(opened.attribute("data-live"), None, "{url}");
    }
}

/// The rest of the page is worth having without it.
#[tokio::test]
async fn a_page_opens_when_what_is_written_cannot_be_read() {
    let f = setup(true);
    let gathered = Gathered::finished();
    store(&f, GatheredKind::Album, f.album_id, &gathered);
    let db = Database::open(&f.dir.path().join("koan.db")).unwrap();
    db.conn
        .execute("UPDATE gathered SET body = 'x'", [])
        .unwrap();
    let html = page(&f, &format!("/album/{}", f.album_id)).await;
    assert!(html.contains(r#"<div id="about">"#), "{html}");
    assert!(!html.contains("unavailable"), "{html}");
}

#[test]
fn a_controversy_is_known_by_what_it_is_and_whose() {
    let ids = |subject, headings: &[&str]| -> Vec<String> {
        let controversies = headings.iter().map(|h| Controversy {
            heading: (*h).into(),
            text: "It happened.".into(),
            source: "S".into(),
            url: "https://s".into(),
        });
        let found = Found {
            controversies: controversies.collect(),
            ..Default::default()
        };
        let about = About::new(subject, None, found);
        about.controversies.into_iter().map(|c| c.id).collect()
    };
    let one = ids(Subject::Artist(1), &["A"]);
    assert_eq!(ids(Subject::Artist(1), &["B", "A"])[1..], one[..]);
    assert_ne!(ids(Subject::Artist(2), &["A"]), one);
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
