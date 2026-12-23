//! What opening a page asks of the database, its live stream included.

use std::time::Duration;

use askama_datastar::escaping;
use rusqlite::trace::{TraceEvent, TraceEventCodes};

use super::fixture::*;

/// How long a stream is read for what it asks as it opens.
const WAIT: Duration = Duration::from_millis(400);

type Asked = Arc<parking_lot::Mutex<Vec<String>>>;

/// Every statement the pool's connections run from here on, but for the look
/// at the schema's version each has as it is handed out.
fn asked(f: &Fixture) -> Asked {
    let asked = Asked::default();
    let mut taken: Vec<_> = (0..8).map(|_| f.state.pool.take().unwrap()).collect();
    for db in &mut taken {
        let asked = asked.clone();
        let keep = move |event: TraceEvent<'_>| {
            // A trigger's own statements are told of as comments.
            if let TraceEvent::Stmt(statement, text) = event
                && !text.starts_with("--")
                && !text.starts_with("PRAGMA user_version")
            {
                asked.lock().push(statement.sql().into_owned());
            }
        };
        db.conn
            .trace_v2(TraceEventCodes::SQLITE_TRACE_STMT, Some(keep))
            .unwrap();
    }
    for db in taken {
        f.state.pool.put_back(db);
    }
    asked
}

/// Opens `at` as a browser does, whole and then its stream, and says how many
/// statements each ran.
async fn open(f: &Fixture, asked: &Asked, at: &str) -> [usize; 2] {
    asked.lock().clear();
    let page = send(&f.app, authed(&f.state, at).body(Body::empty()).unwrap()).await;
    assert_eq!(page.status, StatusCode::OK, "{at}");
    let loaded = std::mem::take(&mut *asked.lock());
    if page.body.contains("data-at=") {
        assert!(!page.body.contains("data-live="), "{at} is live");
        println!("{at}\n  loaded: {loaded:#?}");
        return [loaded.len(), 0];
    }
    let signals = page
        .body
        .split_once("data-signals=\"")
        .and_then(|(_, rest)| rest.split_once('"'))
        .expect("the page's signals")
        .0
        .replace("&#34;", "\"");
    let query = form_urlencoded::byte_serialize(signals.as_bytes()).collect::<String>();
    let live = authed(&f.state, &format!("/ui/live?datastar={query}"))
        .header("datastar-request", "true")
        .body(Body::empty())
        .unwrap();
    escaping::send(&f.app, live, WAIT).await;
    let followed = asked.lock();
    println!("{at}\n  loaded: {loaded:#?}\n  followed: {followed:#?}");
    [loaded.len(), followed.len()]
}

#[tokio::test]
async fn opening_a_page_reads_it_and_no_more() {
    let f = setup(true);
    let artist = {
        let db = Database::open(f.state.pool.path()).unwrap();
        for album in 1..4 {
            for n in 1..4 {
                let file = f.dir.path().join(format!("{album}-{n}.flac"));
                std::fs::write(&file, b"0123456789").unwrap();
                let mut m = meta(&file, &format!("Track {n}"), n);
                m.album = format!("Album {album}");
                queries::upsert_track(&db.conn, &m).unwrap();
            }
        }
        queries::tracks_by_ids(&db.conn, &[f.track_id]).unwrap()[0]
            .artist_id
            .unwrap()
    };
    let asked = asked(&f);
    // The filters' choices are read once for as long as the library stays as it is.
    open(&f, &asked, "/albums").await;
    for (at, [loaded, followed]) in [
        ("/albums".to_owned(), [9, 0]),
        (format!("/album/{}", f.album_id), [11, 1]),
        (format!("/artist/{artist}"), [12, 1]),
    ] {
        assert_eq!(open(&f, &asked, &at).await, [loaded, followed], "{at}");
    }
}
