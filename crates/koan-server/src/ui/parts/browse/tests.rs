use super::*;
use crate::ui::fixture::*;

#[test]
fn blank_fields_are_unset() {
    let b = Browse {
        sort: Some(Sort::Year),
        q: " aphex ".into(),
        lossless: true,
        codec: " ".into(),
        from: Some(1990),
        genre: "Drum & Bass".into(),
        ..Browse::default()
    };
    let q = b.albums(0, 0);
    assert_eq!(q.search, Some("aphex"));
    assert_eq!(b.artists(0, 0).search, Some("aphex"));
    assert_eq!(q.order, AlbumOrder::YearDesc);
    assert!(q.favourites_of.is_none() && q.filter.lossless);
    assert_eq!(
        (q.filter.codec, q.filter.year_from, q.filter.year_to),
        (None, Some(1990), None)
    );
    assert_eq!(q.filter.genre, Some("Drum & Bass"));
    assert_eq!(b.active(), 4);
}

#[test]
fn last_played_is_an_order_only_while_the_recent_filter_is_on() {
    let mut b = Browse {
        sort: Some(Sort::Played),
        ..Browse::default()
    };
    assert_eq!(b.albums(0, 0).order, AlbumOrder::RecentlyAdded);
    b.recent = true;
    assert_eq!(b.albums(0, 0).order, AlbumOrder::LastPlayed);
}

/// A shelf's heading opens its own listing: the same narrowing, the same
/// order. The counts and rows matching follow from that; the pages' tests
/// check them against a library.
#[test]
fn a_shelfs_listing_is_the_shelf() {
    let (user, now) = (7, 1_800_000_000);
    for shelf in [Shelf::Favourites, Shelf::Recent, Shelf::Search("moss")] {
        let open = |kind| Browse::of_shelf(shelf, kind);
        let (want, by) = (shelf.albums(user, now), open(Kind::Albums));
        let got = by.albums(user, now);
        assert_eq!(
            (got.order, got.favourites_of, got.played, got.search),
            (want.order, want.favourites_of, want.played, want.search),
            "{shelf:?} albums"
        );
        let (want, by) = (shelf.artists(user, now), open(Kind::Artists));
        let got = by.artists(user, now);
        assert_eq!(
            (got.order, got.favourites_of, got.played, got.search),
            (want.order, want.favourites_of, want.played, want.search),
            "{shelf:?} artists"
        );
        let (want, by) = (shelf.tracks(user, now), open(Kind::Tracks));
        let got = by.tracks(user, now);
        assert_eq!((got.order, got.descending), (want.order, want.descending));
        assert_eq!(
            (
                got.filter.favourites_of,
                got.filter.played,
                got.filter.search
            ),
            (
                want.filter.favourites_of,
                want.filter.played,
                want.filter.search
            ),
            "{shelf:?} tracks"
        );
    }
}

#[test]
fn a_random_order_keeps_its_seed() {
    let mut b = Browse {
        sort: Some(Sort::Random),
        ..Browse::default()
    };
    b.seed = b.new_seed();
    let seed = b.seed.unwrap();
    assert_eq!(b.albums(0, 0).order, AlbumOrder::Random(seed));
    assert_eq!(b.new_seed(), None);
    assert_eq!(Browse::default().new_seed(), None);
}

#[tokio::test]
async fn sorting_and_filtering_live_in_the_query_string() {
    let f = setup(true);
    let page = |uri: &str| {
        let req = authed(&f.state, uri).body(Body::empty()).unwrap();
        let app = f.app.clone();
        async move { send(&app, req).await }
    };
    let r = page("/albums?sort=title&lossless=1&genre=").await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(
        r.body.contains("Hymn &#60;to&#62; Moisture"),
        "FLAC is lossless"
    );
    assert!(r.body.contains("<option value=\"title\" selected>"));
    assert!(r.body.contains("name=\"lossless\" value=\"true\" checked"));
    assert!(r.body.contains("sort · filter · 1"), "{}", r.body);

    // A value that does not parse costs only itself.
    let r = page("/albums?sort=nonsense&from=19x0&q=moist").await;
    assert!(r.body.contains("sort · filter · 1"), "{}", r.body);
    assert!(r.body.contains("Hymn &#60;to&#62; Moisture"));

    let r = page("/albums?codec=MP3").await;
    assert!(r.body.contains("No albums match."));
    let r = page("/albums?from=2020").await;
    assert!(r.body.contains("No albums match."), "released 2019");
    let r = page("/albums?from=2015&to=2019").await;
    assert!(r.body.contains("Hymn &#60;to&#62; Moisture"));

    // A value from a link, not among those offered, is still shown and kept.
    let r = page("/albums?genre=%22%3E%3Cscript%3E").await;
    assert!(
        r.body
            .contains("<option value=\"&#34;&#62;&#60;script&#62;\" selected>")
    );
    assert!(!r.body.contains("\"><script>"));

    for uri in [
        "/artists?sort=albums&fav=1",
        "/artists?sort=recent&lossless=1",
    ] {
        assert_eq!(page(uri).await.status, StatusCode::OK, "{uri}");
    }
    let r = page("/albums?sort=random&seed=7").await;
    assert_eq!(input_value(&r.body, "seed").as_deref(), Some("7"));
}

#[tokio::test]
async fn a_shelf_heading_opens_the_browser_its_preview_is_the_head_of() {
    let f = setup(true);
    {
        let db = Database::open(&f.dir.path().join("koan.db")).unwrap();
        queries::add_favourite(&db.conn, 1, f.track_id).unwrap();
        for n in 2..=12 {
            let path = f.dir.path().join(format!("{n}.flac"));
            std::fs::write(&path, b"x").unwrap();
            let id =
                queries::upsert_track(&db.conn, &meta(&path, &format!("Track {n:02}"), n)).unwrap();
            queries::add_favourite(&db.conn, 1, id).unwrap();
        }
    }
    let get = |uri: &str| authed(&f.state, uri).body(Body::empty()).unwrap();
    let shelf = send(&f.app, get("/favourites")).await.body;
    let preview = row_ids(&shelf);
    assert_eq!(preview.len(), 10, "ten in the preview");
    // The Tracks heading: a link, with the shelf's whole count in it.
    let heading = shelf
        .split("<h2 class=\"section-title\">")
        .skip(1)
        .find(|h| h.split(['<', '>']).any(|text| text.trim() == "Tracks"))
        .expect("a Tracks heading");
    assert!(heading.contains(">12</span>"), "{heading}");
    let link = heading
        .split("href=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .replace("&#38;", "&");
    assert!(link.starts_with("/tracks?"), "{link}");

    let browser = send(&f.app, get(&link)).await.body;
    assert!(browser.contains("12 tracks"), "the count the heading gave");
    assert_eq!(
        row_ids(&browser)[..10],
        preview[..],
        "the same tracks, in the same order"
    );
    assert!(
        browser.contains("name=\"fav\" value=\"true\" checked"),
        "the filter shows, to be cleared"
    );
}
