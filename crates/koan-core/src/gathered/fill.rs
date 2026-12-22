//! Keeping what metamuse gathers about every artist and album in the library,
//! ahead of anybody opening their page (`queries::gathered`). For a server.
//!
//! What somebody is waiting for is asked about first, a few at a time and
//! again every few seconds until it is whole. The rest is asked about in the
//! largest questions metamuse takes, which it answers after those of people.

use std::collections::HashMap;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use super::GatheredError;
use crate::config::{Config, MetamuseConfig};
use crate::db::connection::DbError;
use crate::db::pool::Pool;
use crate::db::queries::gathered::{self as store, GatheredKind};
use crate::remote::metamuse::{self, Gathered, Who};
use crate::signal::Wake;
use crate::{album_info, artist_info};

/// What metamuse had not finished with is asked about again after this. It
/// takes the best part of a day over a library new to it.
const UNFINISHED_AGAIN: Duration = Duration::from_secs(15 * 60);
/// It does not say when a finished answer has since been bettered.
const FINISHED_AGAIN: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// Between one large question and the next.
const PACE: Duration = Duration::from_secs(1);
/// After metamuse failed to answer.
const AFTER_FAILURE: Duration = Duration::from_secs(10 * 60);

/// How often what somebody waits for is asked about, and for how long.
const WANTED_AGAIN: Duration = Duration::from_secs(3);
const WANTED_FOR: Duration = Duration::from_secs(2 * 60);
/// The most of it in one question: metamuse takes a larger one for a library
/// being read, and answers it last.
const WANTED_AT_ONCE: usize = 8;
/// The most waited for together. The rest is reached in its turn.
const MOST_WANTED: usize = 256;

static WAKE: LazyLock<Wake> = LazyLock::new(Wake::new);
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
    WAKE.bump();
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
}

fn run(pool: &Pool) {
    if let Err(e) = pool
        .get()
        .and_then(|db| store::begin_gathered_era(&db.conn))
    {
        log::warn!("gathering from metamuse: {e}");
    }
    let mut rest_until = Instant::now();
    loop {
        let seen = WAKE.generation();
        let service = Config::cached().metamuse.clone();
        // A server that leaves it to another has none of its own to ask.
        if !service.is_set() || metamuse::keeper().is_some() {
            WAKE.wait_until(seen, UNFINISHED_AGAIN);
            continue;
        }
        let wanted = WANTED.lock().current(Instant::now());
        for kind in [GatheredKind::Artist, GatheredKind::Album] {
            let uids: Vec<String> = wanted
                .iter()
                .filter(|(k, _)| *k == kind)
                .map(|(_, uid)| uid.clone())
                .collect();
            for uids in uids.chunks(WANTED_AT_ONCE) {
                match ask(pool, &service, kind, uids) {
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
        if Instant::now() >= rest_until {
            rest_until = Instant::now()
                + match ask_the_next(pool, &service) {
                    Ok(true) => PACE,
                    Ok(false) => UNFINISHED_AGAIN,
                    Err(e) => {
                        log::info!("gathering from metamuse: {e}");
                        AFTER_FAILURE
                    }
                };
        }
        let rest = rest_until.saturating_duration_since(Instant::now());
        let waiting = !WANTED.lock().0.is_empty();
        WAKE.wait_until(
            seen,
            if waiting {
                rest.min(WANTED_AGAIN)
            } else {
                rest
            },
        );
    }
}

/// Ask about as many of those due as one question of each kind holds. False
/// when none is.
fn ask_the_next(pool: &Pool, service: &MetamuseConfig) -> Result<bool, GatheredError> {
    let now = crate::clock::unix_secs();
    let mut any = false;
    for kind in [GatheredKind::Artist, GatheredKind::Album] {
        let due = store::gathered_due(
            &pool.get()?.conn,
            kind,
            now - UNFINISHED_AGAIN.as_secs() as i64,
            now - FINISHED_AGAIN.as_secs() as i64,
            metamuse::MOST_REFS,
        )?;
        if !due.is_empty() {
            any = true;
            ask(pool, service, kind, &due)?;
        }
    }
    if !any {
        store::prune_gathered(&pool.get()?.conn)?;
    }
    Ok(any)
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
                    Some(subject) => asked.push((uid.clone(), subject)),
                    // Various Artists and the like, who are nobody.
                    None => answers.push((uid.clone(), Gathered::finished())),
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
                    match store::gathered_subject(&db.conn, kind, uid)? {
                        Some(id) => album_info::subject(&db.conn, id)?,
                        None => None,
                    }
                };
                match subject {
                    Some(subject) => {
                        asked.push(uid.clone());
                        // Reads a file, so with no connection held.
                        albums.push(subject.identified());
                    }
                    None => whole.push(uid.clone()),
                }
            }
            if !albums.is_empty() {
                let found = metamuse::gathered_albums(service, &albums)?;
                answers.extend(asked.into_iter().zip(found));
            }
        }
    }
    let now = crate::clock::unix_secs();
    let db = pool.get()?;
    let tx =
        rusqlite::Transaction::new_unchecked(&db.conn, rusqlite::TransactionBehavior::Immediate)?;
    let (mut news, mut awaited) = (false, false);
    for (uid, gathered) in answers {
        if store::store_gathered(&tx, kind, &uid, &gathered, now)? {
            news = true;
            awaited |= WANTED.lock().0.contains_key(&(kind, uid.clone()));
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
        assert!(ask_the_next(&pool, &service).unwrap());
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
        assert!(!ask_the_next(&pool, &service).unwrap());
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
}
