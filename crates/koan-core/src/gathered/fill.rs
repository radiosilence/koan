//! Keeping what metamuse gathers about every artist and album in the library,
//! ahead of anybody opening their page (`queries::gathered`). For a server.
//!
//! What somebody is waiting for is asked about first, a few at a time and
//! again every few seconds until it is whole. The rest is asked about in the
//! largest questions metamuse takes, which it answers after those of people.
//!
//! From 0.8 metamuse lists what has changed, and that is asked about again as
//! it is listed. The list leaves some things out, so everything has a time to be
//! asked about again as well (`again_after`).

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use unicode_normalization::UnicodeNormalization;

use super::GatheredError;
use crate::config::{Config, MetamuseConfig};
use crate::db::connection::DbError;
use crate::db::pool::Pool;
use crate::db::queries::gathered::{self as store, GatheredKind};
use crate::remote::metamuse::{self, Changed, Gathered, MetamuseError, Standing, Who};
use crate::signal::Wake;
use crate::{album_info, artist_info};

/// What metamuse had not finished with is asked about again after this, unless
/// it lists its changes and has begun to answer. It takes the best part of a day
/// over a library new to it.
const UNFINISHED_AGAIN: Duration = Duration::from_secs(15 * 60);
/// The same of a finished answer, where it does not list what was bettered.
const FINISHED_AGAIN: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// Nor does it renew before this an answer that some source is missing from.
const UNCERTAIN_AGAIN: Duration = Duration::from_secs(6 * 60 * 60);
/// Where metamuse lists its changes: a source it could not reach may not be
/// tried until somebody asks,
const PARTIAL_AGAIN: Duration = Duration::from_secs(24 * 60 * 60);
/// nor a name it did not know,
const UNKNOWN_AGAIN: Duration = Duration::from_secs(14 * 24 * 60 * 60);
/// and it stops renewing what nobody has asked about for three months.
const LISTED_AGAIN: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// How often the list is read, and how often a metamuse without one is asked
/// whether it has one yet.
const FOLLOW: Duration = Duration::from_secs(60);
const NO_LIST: Duration = Duration::from_secs(60 * 60);
/// Between one large question and the next.
const PACE: Duration = Duration::from_secs(1);
/// After metamuse failed to answer.
const AFTER_FAILURE: [Duration; 3] = [
    Duration::from_secs(30),
    Duration::from_secs(2 * 60),
    Duration::from_secs(10 * 60),
];

/// How often what somebody waits for is asked about, and for how long.
const WANTED_AGAIN: Duration = Duration::from_secs(3);
const WANTED_FOR: Duration = Duration::from_secs(2 * 60);
/// The most of it in one question: metamuse takes a larger one for a library
/// being read, and answers it last.
const WANTED_AT_ONCE: usize = 8;
/// The most waited for together. The rest is reached in its turn.
const MOST_WANTED: usize = 256;

/// How long writes to the library have to stop for before it is asked about.
const SETTLE: Duration = Duration::from_secs(5);

static WANTED_MORE: LazyLock<Wake> = LazyLock::new(Wake::new);
static WANTED: LazyLock<Mutex<Wanted>> = LazyLock::new(Mutex::default);
static STARTED: AtomicBool = AtomicBool::new(false);

type Subject = (GatheredKind, String);

/// What pages are open on that is not whole, and until when it is asked for.
#[derive(Default)]
struct Wanted(HashMap<Subject, Instant>);

impl Wanted {
    fn add(&mut self, subject: Subject, now: Instant) {
        if self.0.len() < MOST_WANTED || self.0.contains_key(&subject) {
            self.0.insert(subject, now + WANTED_FOR);
        }
    }

    fn current(&mut self, now: Instant) -> Vec<Subject> {
        self.0.retain(|_, until| *until > now);
        self.0.keys().cloned().collect()
    }
}

/// Ask about this one ahead of the rest: somebody has its page open.
pub fn want(kind: GatheredKind, uid: &str) {
    WANTED.lock().add((kind, uid.to_owned()), Instant::now());
    WANTED_MORE.bump();
}

/// Whether this machine asks a metamuse of its own. One that leaves it to the
/// server it is signed in to does not.
pub fn asks() -> bool {
    Config::cached().metamuse.is_set() && metamuse::keeper().is_none()
}

/// What the thread is woken for.
enum Rung {
    Wanted,
    Library,
    Config,
}

/// Whether this process keeps the text and photographs of its library up to
/// date from here, so that nothing else need look them up ahead of time.
pub(crate) fn gathers() -> bool {
    STARTED.load(Ordering::Relaxed) && asks()
}

/// Start asking, once for each process.
pub fn start() {
    if STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("koan-gathered".into())
        .spawn(|| {
            crate::qos::set_current(crate::qos::Qos::Background);
            run(crate::db::pool::shared())
        });
    if let Err(e) = spawned {
        log::warn!("could not start gathering from metamuse: {e}");
    }
    super::pictures::ahead::start();
}

fn run(pool: &Pool) {
    if let Err(e) = pool
        .get()
        .and_then(|db| store::begin_gathered_era(&db.conn))
    {
        log::warn!("gathering from metamuse: {e}");
    }
    let (tx, rung) = mpsc::channel();
    crate::signal::forward(&WANTED_MORE, tx.clone(), || Rung::Wanted);
    crate::signal::forward(crate::signal::library_written(), tx.clone(), || {
        Rung::Library
    });
    crate::signal::forward(crate::signal::config_changed(), tx, || Rung::Config);
    // `None` with nothing more to ask until it is woken.
    let mut next = Some(Instant::now());
    let mut failures = 0;
    let mut follow_at = Instant::now();
    loop {
        let wait = if asks() {
            ask_for_pages(pool, &Config::cached().metamuse);
            if next.is_some_and(|at| at <= Instant::now()) {
                let service = &Config::cached().metamuse;
                let followed = if follow_at <= Instant::now() {
                    follow(pool, service).map(|rest| follow_at = Instant::now() + rest)
                } else {
                    Ok(())
                };
                let asked = followed.and_then(|()| ask_the_next(pool, service));
                failures = if asked.is_err() { failures + 1 } else { 0 };
                let rest = asked.unwrap_or_else(|e| {
                    log::info!("gathering from metamuse: {e}");
                    AFTER_FAILURE
                        .get(failures - 1)
                        .or(AFTER_FAILURE.last())
                        .copied()
                });
                next = rest.map(|rest| Instant::now() + rest);
                if failures == 0 {
                    next = next.map(|at| at.min(follow_at));
                }
            }
            let rest = next.map(|at| at.saturating_duration_since(Instant::now()));
            if WANTED.lock().0.is_empty() {
                rest
            } else {
                Some(rest.map_or(WANTED_AGAIN, |rest| rest.min(WANTED_AGAIN)))
            }
        } else {
            next = Some(Instant::now());
            None
        };
        let first = match wait {
            Some(wait) => match rung.recv_timeout(wait) {
                Ok(first) => Some(first),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            },
            None => match rung.recv() {
                Ok(first) => Some(first),
                Err(_) => return,
            },
        };
        for rung in first.into_iter().chain(rung.try_iter()) {
            match rung {
                Rung::Wanted => {}
                // Not while metamuse is failing, which the library says
                // nothing about.
                Rung::Library if failures > 0 => {}
                Rung::Library => {
                    let settled = Instant::now() + SETTLE;
                    next = Some(next.map_or(settled, |at| at.min(settled)));
                }
                Rung::Config => {
                    next = Some(Instant::now());
                    follow_at = Instant::now();
                }
            }
        }
    }
}

/// Read what metamuse lists as changed, and have it asked about again. Gives
/// how long to leave the list.
///
/// A position is good at one address. Without one everything is asked about
/// again after it is taken, so that nothing changes unseen between the two.
fn follow(pool: &Pool, service: &MetamuseConfig) -> Result<Duration, GatheredError> {
    let mut after = store::metamuse_position(&pool.get()?.conn, &service.url)?;
    loop {
        let page = match metamuse::changes(service, after.as_deref()) {
            Ok(page) => page,
            Err(MetamuseError::PositionUnknown) if after.is_some() => {
                after = None;
                continue;
            }
            Err(MetamuseError::Refused(why)) if why.contains("Unknown field") => {
                log::debug!("metamuse lists no changes: {why}");
                // Went back to one without: what was left to the list is due.
                in_transaction(pool, |conn| {
                    if store::forget_metamuse_position(conn)? {
                        store::ask_all_again(conn)?;
                    }
                    Ok(())
                })?;
                return Ok(NO_LIST);
            }
            Err(e) => return Err(e.into()),
        };
        in_transaction(pool, |conn| {
            if after.is_none() {
                store::ask_all_again(conn)?;
            }
            for (kind, uid) in listed(conn, &page.changed)? {
                store::ask_again(conn, kind, &uid)?;
            }
            store::set_metamuse_position(conn, &service.url, &page.position)
        })?;
        if !page.more {
            return Ok(FOLLOW);
        }
        after = Some(page.position);
    }
}

fn in_transaction(
    pool: &Pool,
    work: impl FnOnce(&rusqlite::Connection) -> Result<(), DbError>,
) -> Result<(), GatheredError> {
    let db = pool.get()?;
    let tx = crate::db::queries::write_transaction(&db.conn)?;
    work(&tx)?;
    tx.commit().map_err(DbError::from)?;
    Ok(())
}

/// Those held that `changed` may be about.
fn listed(conn: &rusqlite::Connection, changed: &[Changed]) -> Result<Vec<Subject>, DbError> {
    // As metamuse compares them.
    let folded = |s: &str| {
        let words: Vec<&str> = s.split_whitespace().collect();
        words.join(" ").nfc().collect::<String>().to_lowercase()
    };
    let mut found = Vec::new();
    for kind in [GatheredKind::Artist, GatheredKind::Album] {
        let (mut ids, mut words) = (HashSet::new(), HashSet::new());
        for changed in changed {
            if !changed.kind.eq_ignore_ascii_case(kind.as_str()) {
                continue;
            }
            let asked = changed.asked.clone().unwrap_or_default();
            ids.extend(
                [&changed.mbid, &asked.release_mbid]
                    .into_iter()
                    .flatten()
                    .map(|id| id.to_lowercase()),
            );
            if let Some(name) = asked.name.or(asked.artist) {
                words.insert((folded(&name), asked.title.as_deref().map(folded)));
            }
        }
        if ids.is_empty() && words.is_empty() {
            continue;
        }
        for held in store::gathered_names(conn, kind)? {
            let known = held.ids.iter().flatten();
            if known
                .map(|id| id.to_lowercase())
                .any(|id| ids.contains(&id))
                || words.contains(&(folded(&held.artist), held.title.as_deref().map(folded)))
            {
                found.push((kind, held.uid));
            }
        }
    }
    Ok(found)
}

/// How long an answer stands before it is asked about again unprompted.
fn again_after(gathered: &Gathered, follows: bool) -> Duration {
    match gathered.standing {
        Standing::Partial if follows && !gathered.complete => PARTIAL_AGAIN,
        _ if !gathered.complete => UNFINISHED_AGAIN,
        Standing::Unknown if follows => UNKNOWN_AGAIN,
        Standing::Unknown => FINISHED_AGAIN,
        _ if !gathered.certain => UNCERTAIN_AGAIN,
        _ if follows => LISTED_AGAIN,
        _ => FINISHED_AGAIN,
    }
}

/// Ask about what pages are waiting for.
fn ask_for_pages(pool: &Pool, service: &MetamuseConfig) {
    let wanted = WANTED.lock().current(Instant::now());
    for kind in [GatheredKind::Artist, GatheredKind::Album] {
        let uids: Vec<String> = wanted
            .iter()
            .filter(|(k, _)| *k == kind)
            .map(|(_, uid)| uid.clone())
            .collect();
        for uids in uids.chunks(WANTED_AT_ONCE) {
            match ask(pool, service, kind, uids) {
                Ok(whole) => {
                    let mut held = WANTED.lock();
                    for uid in whole {
                        held.0.remove(&(kind, uid));
                    }
                }
                Err(e) => log::info!("gathering for a page: {e}"),
            }
        }
    }
}

/// Ask about as many of those due as one question of each kind holds. Gives
/// how long to leave it before the next, or `None` with an empty library.
fn ask_the_next(pool: &Pool, service: &MetamuseConfig) -> Result<Option<Duration>, GatheredError> {
    let now = crate::clock::unix_secs();
    let unfinished = UNFINISHED_AGAIN.as_secs() as i64;
    let finished = FINISHED_AGAIN.as_secs() as i64;
    let mut any = false;
    for kind in [GatheredKind::Artist, GatheredKind::Album] {
        let due = store::gathered_due(
            &pool.get()?.conn,
            kind,
            now - unfinished,
            now - finished,
            metamuse::MOST_REFS,
        )?;
        if due.is_empty() {
            continue;
        }
        any = true;
        match ask(pool, service, kind, &due) {
            Ok(_) => {}
            // Of one of them, without saying which.
            Err(GatheredError::Metamuse(MetamuseError::Refused(why))) => {
                log::warn!(
                    "metamuse refused a question about {} {kind:?}s: {why}",
                    due.len()
                );
                let db = pool.get()?;
                for uid in &due {
                    store::note_gathered_asked(&db.conn, kind, uid, now)?;
                }
            }
            Err(e) => return Err(e),
        }
    }
    if any {
        return Ok(Some(PACE));
    }
    let db = pool.get()?;
    // `asked_at` may be put in the future: see `ask`.
    store::prune_gathered(&db.conn, now + LISTED_AGAIN.as_secs() as i64)?;
    let next = store::gathered_next_due(&db.conn, unfinished, finished)?;
    Ok(next.map(|at| Duration::from_secs((at - now).max(1) as u64)))
}

/// Ask about `uids` and keep the answers. Gives those there is no more to ask
/// about: finished with, or no longer in the library.
///
/// Rings `gathered_awaited` too where somebody waits on one of them.
fn ask(
    pool: &Pool,
    service: &MetamuseConfig,
    kind: GatheredKind,
    uids: &[String],
) -> Result<Vec<String>, GatheredError> {
    let mut answers: Vec<(String, Gathered)> = Vec::with_capacity(uids.len());
    let mut whole = Vec::new();
    match kind {
        GatheredKind::Artist => {
            let mut asked = Vec::with_capacity(uids.len());
            for uid in uids {
                let db = pool.get()?;
                let Some(id) = store::gathered_subject(&db.conn, kind, uid)? else {
                    whole.push(uid.clone());
                    continue;
                };
                match artist_info::subject(&db.conn, id)? {
                    Some(subject) if subject.who().may_be_asked() => {
                        asked.push((uid.clone(), subject))
                    }
                    // Various Artists and the like, who are nobody.
                    _ => answers.push((uid.clone(), Gathered::finished())),
                }
            }
            let who: Vec<Who> = asked.iter().map(|(_, subject)| subject.who()).collect();
            if !who.is_empty() {
                let found = metamuse::gathered_artists(service, &who)?;
                answers.extend(asked.iter().map(|(uid, _)| uid.clone()).zip(found));
            }
        }
        GatheredKind::Album => {
            let (mut asked, mut albums) = (Vec::new(), Vec::new());
            for uid in uids {
                let subject = {
                    let db = pool.get()?;
                    let Some(id) = store::gathered_subject(&db.conn, kind, uid)? else {
                        whole.push(uid.clone());
                        continue;
                    };
                    album_info::subject(&db.conn, id)?
                };
                match subject {
                    Some(subject) => {
                        asked.push(uid.clone());
                        // Reads a file, so with no connection held.
                        albums.push(subject.identified());
                    }
                    // By no artist.
                    None => answers.push((uid.clone(), Gathered::finished())),
                }
            }
            if !albums.is_empty() {
                let found = metamuse::gathered_albums(service, &albums)?;
                let found = found
                    .into_iter()
                    .zip(albums)
                    .map(|(found, album)| Gathered {
                        // Listed under what it was asked by until it is known.
                        mbid: found.mbid.or(album.release_group),
                        ..found
                    });
                answers.extend(asked.into_iter().zip(found));
            }
        }
    }
    let now = crate::clock::unix_secs();
    let db = pool.get()?;
    let tx =
        rusqlite::Transaction::new_unchecked(&db.conn, rusqlite::TransactionBehavior::Immediate)?;
    let follows = store::metamuse_position(&tx, &service.url)?.is_some();
    let (mut news, mut awaited, mut replaced) = (false, false, false);
    let mut portraits = false;
    for (uid, gathered) in answers {
        // Dated so as to fall due with others as finished as it is.
        let usual = if gathered.complete {
            FINISHED_AGAIN
        } else {
            UNFINISHED_AGAIN
        };
        let asked_at =
            now + again_after(&gathered, follows).as_secs() as i64 - usual.as_secs() as i64;
        if store::store_gathered(&tx, kind, &uid, &gathered, asked_at)? {
            news = true;
            portraits |= gathered.portrait.is_some();
            replaced |= super::keep_text(&tx, kind, &uid, &gathered, now)?;
            awaited |= WANTED.lock().0.contains_key(&(kind, uid.clone()));
        } else if gathered.complete {
            // Heard again, so a page need not ask for itself.
            replaced |= super::keep_text(&tx, kind, &uid, &gathered, now)?;
        }
        if gathered.complete {
            whole.push(uid);
        }
    }
    tx.commit().map_err(DbError::from)?;
    if news {
        crate::signal::gathered_written().bump();
    }
    if awaited {
        crate::signal::gathered_awaited().bump();
    }
    if replaced {
        artist_info::photo_replaced();
    }
    if portraits {
        artist_info::wake();
    }
    Ok(whole)
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    use super::*;

    /// A metamuse giving `answers` in turn, and the questions it was asked.
    fn metamuse(
        answers: Vec<serde_json::Value>,
    ) -> (
        MetamuseConfig,
        std::thread::JoinHandle<Vec<serde_json::Value>>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let asked = std::thread::spawn(move || {
            let mut asked = Vec::new();
            for answer in answers {
                let (mut socket, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(socket.try_clone().unwrap());
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line.trim().is_empty() {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':')
                        && name.eq_ignore_ascii_case("content-length")
                    {
                        length = value.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                asked.push(serde_json::from_slice(&body).unwrap());
                let answer = answer.to_string();
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{answer}",
                    answer.len()
                )
                .unwrap();
            }
            asked
        });
        (
            MetamuseConfig {
                url,
                key: String::new(),
            },
            asked,
        )
    }

    fn library() -> (tempfile::TempDir, Pool) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("koan.db");
        let db = crate::db::connection::Database::open(&path).unwrap();
        crate::db::schema::create_tables(&db.conn).unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO artists (id, name, uid, mbid) VALUES
                     (1, 'Low', 'low', 'mbid-low'), (2, 'Various Artists', 'va', NULL);
                 INSERT INTO albums (id, title, artist_id, uid) VALUES (1, 'Trust', 1, 'trust');",
            )
            .unwrap();
        (dir, Pool::new(path))
    }

    fn found(entity: serde_json::Value, retry: Option<u64>) -> serde_json::Value {
        serde_json::json!({ "data": { "found": [{ "retryAfterMs": retry, "entity": entity }] } })
    }

    fn review() -> serde_json::Value {
        serde_json::json!({
            "reviews": [{ "publication": "Q", "url": "https://q" }],
            "controversies": [],
        })
    }

    #[test]
    fn the_library_is_asked_about_and_the_answers_kept() {
        let (_dir, pool) = library();
        let (service, asked) = metamuse(vec![
            found(serde_json::Value::Null, None),
            found(review(), Some(5000)),
        ]);
        assert_eq!(ask_the_next(&pool, &service).unwrap(), Some(PACE));
        // Nobody is asked about who is nobody.
        let asked = asked.join().unwrap();
        assert_eq!(
            asked[0]["variables"]["about"],
            serde_json::json!([{ "mbid": "mbid-low" }])
        );
        assert_eq!(asked[0]["variables"]["wait"], 0);
        assert_eq!(asked[1]["variables"]["about"][0]["title"], "Trust");

        let db = pool.get().unwrap();
        let held = |kind, uid| store::gathered_of(&db.conn, kind, uid).unwrap().unwrap();
        for uid in ["low", "va"] {
            assert_eq!(held(GatheredKind::Artist, uid), Gathered::finished());
        }
        let trust = held(GatheredKind::Album, "trust");
        assert_eq!((trust.reviews.len(), trust.complete), (1, false));
        // Nothing is due again so soon, so metamuse, now gone, is not asked.
        let rest = ask_the_next(&pool, &service).unwrap().unwrap();
        assert!(rest > UNFINISHED_AGAIN / 2, "{rest:?}");
    }

    /// One nobody can be asked about, or that metamuse refuses, does not hold
    /// up the rest of the library.
    #[test]
    fn what_cannot_be_asked_about_is_passed_over() {
        let (_dir, pool) = library();
        let db = pool.get().unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO albums (id, title, uid) VALUES (2, 'By nobody', 'by-nobody');
                 INSERT INTO artists (id, name, uid) VALUES (3, printf('%.600c', 'x'), 'long');",
            )
            .unwrap();
        let refused = serde_json::json!({ "errors": [{ "message": "no" }] });
        let (service, asked) = metamuse(vec![refused, found(review(), None)]);
        ask_the_next(&pool, &service).unwrap();
        let asked = asked.join().unwrap();
        assert_eq!(asked[0]["variables"]["about"].as_array().unwrap().len(), 1);
        assert_eq!(asked[1]["variables"]["about"].as_array().unwrap().len(), 1);
        let held = |kind, uid| store::gathered_of(&db.conn, kind, uid).unwrap();
        assert!(held(GatheredKind::Album, "trust").unwrap().complete);
        assert!(held(GatheredKind::Album, "by-nobody").unwrap().complete);
        // Asked about again in its turn, and not at once.
        assert!(ask_the_next(&pool, &service).unwrap().unwrap() > PACE);
    }

    #[test]
    fn what_is_wanted_is_asked_about_until_it_is_whole() {
        let (_dir, pool) = library();
        let (service, asked) = metamuse(vec![
            found(serde_json::Value::Null, Some(1000)),
            found(review(), None),
        ]);
        let ask = |uids: &[&str]| {
            let uids: Vec<String> = uids.iter().map(|u| (*u).to_owned()).collect();
            ask(&pool, &service, GatheredKind::Album, &uids).unwrap()
        };
        assert_eq!(ask(&["trust"]), [""; 0]);
        assert_eq!(ask(&["trust"]), ["trust"]);
        asked.join().unwrap();
        assert_eq!(ask(&["gone"]), ["gone"], "no longer in the library");
    }

    /// The biography and photograph are kept where a page reads them, and an
    /// unfinished answer that has neither leaves them there.
    #[test]
    fn the_text_and_photograph_are_kept_for_the_page() {
        let (_dir, pool) = library();
        let entity = serde_json::json!({
            "biographies": [
                { "text": " ", "source": "Wikipedia", "url": "https://w" },
                { "text": "A trio.", "source": "Discogs", "url": "https://d" },
            ],
            "images": [
                { "url": "https://a", "thumbnailUrl": null, "kind": "PHOTO",
                  "source": "Deezer", "credit": null, "licence": null },
                { "url": "https://b", "thumbnailUrl": "https://b/s", "kind": "PHOTO",
                  "source": "Wikimedia Commons", "credit": "P", "licence": "CC0" },
            ],
            "controversies": [],
        });
        let (service, asked) = metamuse(vec![
            found(entity, None),
            found(serde_json::Value::Null, Some(1000)),
        ]);
        for _ in 0..2 {
            ask(&pool, &service, GatheredKind::Artist, &["low".to_owned()]).unwrap();
            let held = artist_info::cached(&pool.get().unwrap().conn, 1)
                .unwrap()
                .unwrap();
            assert_eq!(held.bio.as_deref(), Some("A trio."));
            assert_eq!(held.bio_url.as_deref(), Some("https://d"));
            assert_eq!(held.image_url.as_deref(), Some("https://b/s"));
            assert_eq!(held.image_credit.as_deref(), Some("P · CC0"));
        }
        asked.join().unwrap();
    }

    /// Whom an artist asked about by name was taken for is kept with the answer.
    /// The library's own id is what the music is tagged with.
    #[test]
    fn a_match_by_name_gives_the_library_no_id() {
        let (_dir, pool) = library();
        let db = pool.get().unwrap();
        db.conn
            .execute("UPDATE artists SET mbid = NULL", [])
            .unwrap();
        let entity = serde_json::json!({ "mbid": "found", "controversies": [] });
        let (service, asked) = metamuse(vec![found(entity, None)]);
        ask(&pool, &service, GatheredKind::Artist, &["low".to_owned()]).unwrap();
        asked.join().unwrap();
        let mbid: Option<String> = db
            .conn
            .query_row("SELECT mbid FROM artists WHERE uid = 'low'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(mbid, None);
        let held = store::gathered_of(&db.conn, GatheredKind::Artist, "low").unwrap();
        assert_eq!(held.unwrap().mbid.as_deref(), Some("found"));
    }

    /// A lesser source that answers first does not displace what is held; it
    /// does once the better ones are known to have nothing.
    #[test]
    fn an_unfinished_answer_displaces_no_text() {
        let (_dir, pool) = library();
        let of = |entity: &str, text: &str, retry| {
            let texts = serde_json::json!([{ "text": text, "source": "S", "url": "https://s" }]);
            found(serde_json::json!({ entity: texts }), retry)
        };
        for (kind, uid, entity) in [
            (GatheredKind::Artist, "low", "biographies"),
            (GatheredKind::Album, "trust", "descriptions"),
        ] {
            let (service, asked) = metamuse(vec![
                of(entity, "held", None),
                of(entity, "lesser", Some(1000)),
                of(entity, "final", None),
            ]);
            for expected in ["held", "held", "final"] {
                ask(&pool, &service, kind, &[uid.to_owned()]).unwrap();
                let db = pool.get().unwrap();
                let text = match kind {
                    GatheredKind::Artist => artist_info::cached(&db.conn, 1).unwrap().unwrap().bio,
                    GatheredKind::Album => album_info::cached(&db.conn, 1).unwrap().unwrap().about,
                };
                assert_eq!(text.as_deref(), Some(expected), "{kind:?}");
            }
            asked.join().unwrap();
        }
    }

    #[test]
    fn a_page_closed_long_ago_is_no_longer_waited_for() {
        let mut wanted = Wanted::default();
        let now = Instant::now();
        let low = (GatheredKind::Artist, "low".to_owned());
        wanted.add(low.clone(), now);
        assert_eq!(wanted.current(now), [low]);
        assert_eq!(wanted.current(now + WANTED_FOR), []);
        for n in 0..MOST_WANTED + 10 {
            wanted.add((GatheredKind::Artist, n.to_string()), now);
        }
        assert_eq!(wanted.current(now).len(), MOST_WANTED);
    }

    fn page(changed: serde_json::Value, position: &str, more: bool) -> serde_json::Value {
        serde_json::json!({ "data": { "changes": {
            "changed": changed, "position": position, "more": more,
        } } })
    }

    fn due(pool: &Pool, kind: GatheredKind) -> Vec<String> {
        let now = crate::clock::unix_secs();
        let ago = |d: Duration| now - d.as_secs() as i64;
        let conn = &pool.get().unwrap().conn;
        store::gathered_due(conn, kind, ago(UNFINISHED_AGAIN), ago(FINISHED_AGAIN), 9).unwrap()
    }

    /// Everything is asked about once the position is taken, and from then on
    /// what is listed, by whichever of its names.
    #[test]
    fn what_is_listed_is_asked_about_again() {
        let (_dir, pool) = library();
        let certain = |id: &str| serde_json::json!({ "mbid": id, "unavailable": [] });
        let (service, asked) = metamuse(vec![
            page(serde_json::json!([]), "p1", false),
            found(certain("MBID-low"), None),
            found(certain("rg-trust"), None),
            page(
                serde_json::json!([
                    { "kind": "ARTIST", "mbid": "somebody-else" },
                    { "kind": "ALBUM", "mbid": "rg-trust" },
                ]),
                "p2",
                true,
            ),
            page(
                serde_json::json!([{ "kind": "ARTIST", "asked": { "name": " LOW " } }]),
                "p3",
                false,
            ),
        ]);
        assert_eq!(follow(&pool, &service).unwrap(), FOLLOW);
        ask_the_next(&pool, &service).unwrap();
        assert!(due(&pool, GatheredKind::Artist).is_empty());
        assert!(due(&pool, GatheredKind::Album).is_empty());

        follow(&pool, &service).unwrap();
        let asked = asked.join().unwrap();
        assert_eq!(asked[0]["variables"]["after"], serde_json::Value::Null);
        assert_eq!(asked[3]["variables"]["after"], "p1");
        assert_eq!(asked[4]["variables"]["after"], "p2");
        assert_eq!(due(&pool, GatheredKind::Album), ["trust"]);
        assert_eq!(due(&pool, GatheredKind::Artist), ["low"]);
        let at = store::metamuse_position(&pool.get().unwrap().conn, &service.url).unwrap();
        assert_eq!(at.as_deref(), Some("p3"));
    }

    #[test]
    fn an_unknown_position_begins_again_and_no_list_is_done_without() {
        let (_dir, pool) = library();
        let entity = serde_json::json!({ "unavailable": [] });
        let refusal = |why: &str, code: Option<&str>| {
            serde_json::json!({ "data": null, "errors": [
                { "message": why, "extensions": { "code": code } },
            ] })
        };
        let (service, asked) = metamuse(vec![
            page(serde_json::json!([]), "p1", false),
            found(entity.clone(), None),
            refusal("no", Some("POSITION_UNKNOWN")),
            page(serde_json::json!([]), "q1", false),
            found(entity, None),
            refusal("listing changes failed; try again", None),
            refusal("Unknown field \"changes\" on type \"Query\".", None),
        ]);
        let low = || ask(&pool, &service, GatheredKind::Artist, &["low".to_owned()]).unwrap();
        follow(&pool, &service).unwrap();
        low();
        assert!(!due(&pool, GatheredKind::Artist).contains(&"low".to_owned()));
        follow(&pool, &service).unwrap();
        assert!(due(&pool, GatheredKind::Artist).contains(&"low".to_owned()));
        low();
        // A fault of its own costs neither the position nor another pass.
        assert!(follow(&pool, &service).is_err());
        assert!(!due(&pool, GatheredKind::Artist).contains(&"low".to_owned()));
        let at = store::metamuse_position(&pool.get().unwrap().conn, &service.url).unwrap();
        assert_eq!(at.as_deref(), Some("q1"));
        // An older metamuse in its place, which will not say what changed.
        assert_eq!(follow(&pool, &service).unwrap(), NO_LIST);
        assert!(due(&pool, GatheredKind::Artist).contains(&"low".to_owned()));
        let at = store::metamuse_position(&pool.get().unwrap().conn, &service.url).unwrap();
        assert_eq!(at, None);
        assert_eq!(
            asked.join().unwrap()[3]["variables"]["after"],
            serde_json::Value::Null
        );
    }

    #[test]
    fn what_the_list_leaves_out_is_asked_about_in_time() {
        let answer = |standing, complete, certain| Gathered {
            standing,
            complete,
            certain,
            ..Default::default()
        };
        for (standing, complete, certain, listed, unlisted) in [
            (
                Standing::Pending,
                false,
                false,
                UNFINISHED_AGAIN,
                UNFINISHED_AGAIN,
            ),
            (
                Standing::Partial,
                false,
                false,
                PARTIAL_AGAIN,
                UNFINISHED_AGAIN,
            ),
            (
                Standing::Ready,
                true,
                false,
                UNCERTAIN_AGAIN,
                UNCERTAIN_AGAIN,
            ),
            (
                Standing::Unknown,
                true,
                false,
                UNKNOWN_AGAIN,
                FINISHED_AGAIN,
            ),
            (Standing::Ready, true, true, LISTED_AGAIN, FINISHED_AGAIN),
        ] {
            let answer = answer(standing, complete, certain);
            assert_eq!(again_after(&answer, true), listed, "{standing:?}");
            assert_eq!(again_after(&answer, false), unlisted, "{standing:?}");
        }
    }
}
