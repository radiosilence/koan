//! Keeping pictures before anybody looks at them, so that a gallery is whole
//! the first time it is opened. For a server that gathers (`super::fill`): the
//! small rendition of each, and the one that heads the page full size.
//!
//! Each is written before the next is fetched, at half of what the line can take.
//! They count as never seen, so they are the first to go where room is needed,
//! and they stop well short of the limit. One that no answer has named for a
//! while is let go here too.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::PoisonError;
use std::time::{Duration, Instant};

use rusqlite::params;

use super::super::{GatheredError, MAX_BYTES, from_source, held_addresses};
use super::{
    KeepError, ROOM, Store, keep_ahead, key, keys, limit, reconcile, remove, store, total,
};
use crate::db::pool::Pool;
use crate::index::folder_art::image_mime;

/// How long a site that refused is left alone.
const REFUSED: Duration = Duration::from_secs(60 * 60);
/// How long an address that failed is, where its site goes on answering.
const FAILED: Duration = Duration::from_secs(6 * 60 * 60);
/// How many have to fail in a row for it to be the site that does.
const STRIKES: u32 = 3;
/// Between one pass over the library and the next, where there was no more to do.
const AGAIN: Duration = Duration::from_secs(15 * 60);
/// The library is read and asked about first.
const AFTER_START: Duration = Duration::from_secs(60);
/// How often the store is compared with the record of it.
const RECONCILE: Duration = Duration::from_secs(24 * 60 * 60);
/// How long a picture is kept that no answer names, in seconds: an answer can
/// lack for a day what it had before, and a site may not have it any more.
const UNNAMED_FOR: i64 = 7 * 24 * 60 * 60;
/// The most of those removed in one pass.
const MOST_UNNAMED: usize = 200;

/// Made where it is first needed, as `kept_pictures` is.
const UNNAMED: &str = "
    CREATE TABLE IF NOT EXISTS unnamed_pictures (
        key    TEXT PRIMARY KEY,
        since  INTEGER NOT NULL
    ) WITHOUT ROWID;
";

#[derive(Clone, Copy)]
struct Times {
    /// Between one request to a site and the next.
    pace: Duration,
    /// How long a pass goes on before the library is read afresh.
    pass: Duration,
}

const TIMES: Times = Times {
    pace: Duration::from_secs(1),
    pass: Duration::from_secs(15 * 60),
};

/// What is known of the sites since this process started.
#[derive(Default)]
struct Sites {
    /// Those not to be asked until then.
    resting: BTreeMap<String, Instant>,
    /// How many addresses of each have failed in a row.
    strikes: HashMap<String, u32>,
    /// Addresses not to be tried until then.
    failed: HashMap<String, Instant>,
    /// Addresses with no picture at them.
    empty: HashSet<String>,
}

#[derive(Debug, PartialEq, Eq)]
struct Passed {
    new: usize,
    /// It ran out of time, not of pictures.
    more: bool,
}

pub(super) fn start() {
    let spawned = std::thread::Builder::new()
        .name("koan-pictures".into())
        .spawn(|| {
            crate::qos::set_current(crate::qos::Qos::Background);
            run(crate::db::pool::shared())
        });
    if let Err(e) = spawned {
        log::warn!("could not start keeping pictures ahead: {e}");
    }
}

fn run(pool: &Pool) {
    let mut sites = Sites::default();
    let mut reconciled: Option<Instant> = None;
    // A source could send anything.
    let picture = |bytes: &Vec<u8>| image_mime(bytes).is_some();
    let fetch = |url: &str| Ok(Some(from_source(url, true)?).filter(picture));
    std::thread::sleep(AFTER_START);
    loop {
        let passed = if may_go_on() {
            let store = store();
            let agreed = if reconciled.is_none_or(|at| at.elapsed() > RECONCILE) {
                reconcile(pool, &*store).inspect(|()| reconciled = Some(Instant::now()))
            } else {
                Ok(())
            };
            agreed.and_then(|()| pass(pool, &*store, &limit, TIMES, &mut sites, fetch))
        } else {
            Ok(Passed {
                new: 0,
                more: false,
            })
        };
        let more = match passed {
            Ok(Passed { new, more }) => {
                if new > 0 {
                    let (count, bytes) = total(pool).unwrap_or_default();
                    log::info!(
                        "pictures: {new} kept ahead, {count} in all, {} MB",
                        bytes / 1_000_000
                    );
                }
                more
            }
            Err(e) => {
                log::warn!("keeping pictures ahead: {e}");
                false
            }
        };
        if !more {
            std::thread::sleep(AGAIN);
        }
    }
}

fn may_go_on() -> bool {
    super::super::fill::asks() && crate::artist_info::may_walk()
}

/// Whether one more leaves room for what people open.
fn has_room(pool: &Pool, limit: u64) -> Result<bool, KeepError> {
    let (_, bytes) = total(pool)?;
    Ok(bytes + MAX_BYTES < limit / 5 * 4)
}

/// Remove those of `kept` that have gone unnamed for long enough.
fn let_go(
    pool: &Pool,
    store: &dyn Store,
    kept: &HashSet<String>,
    named: &HashSet<String>,
    now: i64,
) -> Result<(), KeepError> {
    let long_gone: Vec<String> = {
        let db = pool.get()?;
        db.conn.execute_batch(UNNAMED)?;
        let tx = db.conn.unchecked_transaction()?;
        let known: Vec<(String, i64)> = tx
            .prepare("SELECT key, since FROM unnamed_pictures")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut long_gone = Vec::new();
        let mut known_keys = HashSet::new();
        for (key, since) in known {
            if named.contains(&key) || !kept.contains(&key) {
                tx.execute("DELETE FROM unnamed_pictures WHERE key = ?1", [&key])?;
                continue;
            }
            if now - since > UNNAMED_FOR && long_gone.len() < MOST_UNNAMED {
                long_gone.push(key.clone());
            }
            known_keys.insert(key);
        }
        for key in kept.difference(named) {
            if !known_keys.contains(key) {
                tx.execute(
                    "INSERT INTO unnamed_pictures (key, since) VALUES (?1, ?2)",
                    params![key, now],
                )?;
            }
        }
        tx.commit()?;
        long_gone
    };
    for key in long_gone {
        // For each alone: what people open is written in between.
        let _room = ROOM.lock().unwrap_or_else(PoisonError::into_inner);
        remove(pool, store, std::slice::from_ref(&key))?;
    }
    Ok(())
}

/// Keep what is missing until there is no more, no room, no site that answers
/// or no time.
fn pass(
    pool: &Pool,
    store: &dyn Store,
    limit: &dyn Fn() -> u64,
    times: Times,
    sites: &mut Sites,
    fetch: impl Fn(&str) -> Result<Option<Vec<u8>>, GatheredError>,
) -> Result<Passed, KeepError> {
    let ends = Instant::now() + times.pass;
    // Before what is named: one kept in between is then no matter.
    let mut kept = keys(pool)?;
    let held = held_addresses(&pool.get()?.conn)?;
    let named: HashSet<String> = held.every.iter().map(|url| key(url)).collect();
    if !named.is_empty()
        && let Err(e) = let_go(pool, store, &kept, &named, crate::clock::unix_secs())
    {
        log::warn!("removing pictures that nothing names: {e}");
    }
    sites.resting.retain(|_, until| *until > Instant::now());
    sites.failed.retain(|_, until| *until > Instant::now());

    // Each site has a queue of its own, so that a slow or refusing one holds
    // up nothing but itself.
    let mut queues: BTreeMap<String, (Instant, VecDeque<String>)> = BTreeMap::new();
    for url in held.ahead {
        let Some(site) = site(&url) else { continue };
        if sites.resting.contains_key(&site)
            || sites.failed.contains_key(&url)
            || sites.empty.contains(&url)
            || !kept.insert(key(&url))
        {
            continue;
        }
        queues
            .entry(site)
            .or_insert_with(|| (Instant::now(), VecDeque::new()))
            .1
            .push_back(url);
    }

    let mut new = 0;
    loop {
        let next = queues.iter().min_by_key(|(_, (at, _))| *at);
        let Some((site, at)) = next.map(|(site, (at, _))| (site.clone(), *at)) else {
            return Ok(Passed { new, more: false });
        };
        if at.max(Instant::now()) >= ends {
            return Ok(Passed { new, more: true });
        }
        std::thread::sleep(at.saturating_duration_since(Instant::now()));
        let limit = limit();
        if !has_room(pool, limit)? || (cfg!(not(test)) && !may_go_on()) {
            return Ok(Passed { new, more: false });
        }
        let Some(url) = queues.get_mut(&site).and_then(|(_, urls)| urls.pop_front()) else {
            queues.remove(&site);
            continue;
        };
        let began = Instant::now();
        let kept = keep_ahead(pool, store, limit, &url, || fetch(&url))?;
        // A server may be on a home's line: half of it at most.
        let took = began.elapsed();
        for (other, (at, _)) in &mut queues {
            let rest = if *other == site {
                took.max(times.pace)
            } else {
                took
            };
            *at = (*at).max(Instant::now() + rest);
        }
        let says = match &kept {
            Ok(true) => None,
            Ok(false) => Some(Says::Empty),
            Err(e) => Some(says(e)),
        };
        match says {
            None => {
                new += 1;
                sites.strikes.remove(&site);
            }
            Some(Says::Empty) => {
                sites.empty.insert(url);
                sites.strikes.remove(&site);
            }
            Some(refused) => {
                sites.failed.insert(url, Instant::now() + FAILED);
                let strikes = sites.strikes.entry(site.clone()).or_default();
                *strikes += 1;
                if refused == Says::Refused || *strikes >= STRIKES {
                    if let Err(e) = kept {
                        log::info!("pictures: {site} is left alone for an hour: {e}");
                    }
                    sites.strikes.remove(&site);
                    queues.remove(&site);
                    sites.resting.insert(site, Instant::now() + REFUSED);
                }
            }
        }
    }
}

fn site(url: &str) -> Option<String> {
    reqwest::Url::parse(url).ok()?.host_str().map(str::to_owned)
}

/// What a failure says.
#[derive(Debug, PartialEq, Eq)]
enum Says {
    /// There is no picture there.
    Empty,
    /// It may be the address or the site.
    Failed,
    /// The site wants to be left alone.
    Refused,
}

fn says(e: &GatheredError) -> Says {
    match e {
        GatheredError::TooLarge => Says::Empty,
        GatheredError::Http(e) => e
            .status()
            .map_or(Says::Failed, |status| says_status(status.as_u16())),
        _ => Says::Failed,
    }
}

fn says_status(status: u16) -> Says {
    match status {
        429 | 503 => Says::Refused,
        // An object store answers 403 for one that is not there.
        401 | 403 | 408 => Says::Failed,
        400..500 => Says::Empty,
        _ => Says::Failed,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::super::Folder;
    use super::*;
    use crate::db::queries::gathered::{self as rows, GatheredKind};
    use crate::remote::metamuse::{Gathered, GatheredPicture};

    fn picture(site: &str, name: &str) -> GatheredPicture {
        GatheredPicture {
            url: format!("https://{site}/{name}-large"),
            thumbnail_url: Some(format!("https://{site}/{name}")),
            width: None,
            height: None,
            credit: None,
            licence: None,
            source: site.into(),
        }
    }

    fn library(pictures: Vec<GatheredPicture>) -> (tempfile::TempDir, Pool, Folder) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("koan.db");
        let db = crate::db::connection::Database::open(&path).unwrap();
        crate::db::schema::create_tables(&db.conn).unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO artists (id, name, uid) VALUES (1, 'Low', 'low');
                 INSERT INTO artist_info (artist_id, image_url, fetched_at)
                     VALUES (1, 'https://a/head-large', 1);",
            )
            .unwrap();
        gather(&db.conn, pictures);
        let store = Folder(dir.path().join("pictures"));
        (dir, Pool::new(path), store)
    }

    fn gather(conn: &rusqlite::Connection, pictures: Vec<GatheredPicture>) {
        let answer = Gathered {
            pictures,
            complete: true,
            ..Default::default()
        };
        rows::store_gathered(conn, GatheredKind::Artist, "low", &answer, 1).unwrap();
    }

    const PLENTY: u64 = 1 << 30;
    const AT_ONCE: Times = Times {
        pace: Duration::ZERO,
        pass: Duration::from_secs(60),
    };

    fn go(
        (_, pool, store): &(tempfile::TempDir, Pool, Folder),
        limit: u64,
        sites: &mut Sites,
        fetch: impl Fn(&str) -> Result<Option<Vec<u8>>, GatheredError>,
    ) -> usize {
        let passed = pass(pool, store, &|| limit, AT_ONCE, sites, fetch).unwrap();
        assert!(!passed.more);
        passed.new
    }

    #[test]
    fn the_small_ones_are_kept_and_the_head_picture_whole() {
        let library = library(vec![picture("a", "one"), picture("a", "head")]);
        let asked = RefCell::new(Vec::new());
        let fetch = |url: &str| {
            asked.borrow_mut().push(url.to_owned());
            Ok(Some(vec![1]))
        };
        let mut sites = Sites::default();
        assert_eq!(go(&library, PLENTY, &mut sites, fetch), 3);
        assert_eq!(go(&library, PLENTY, &mut sites, fetch), 0, "kept already");
        let mut asked = asked.into_inner();
        asked.sort();
        assert_eq!(
            asked,
            ["https://a/head", "https://a/head-large", "https://a/one"]
        );
        // As never seen, so the first to go.
        let db = library.1.get().unwrap();
        let seen: i64 = db
            .conn
            .query_row("SELECT MAX(seen_at) FROM kept_pictures", [], |r| r.get(0))
            .unwrap();
        assert_eq!(seen, 0);
    }

    #[test]
    fn a_site_that_fails_is_left_alone_and_the_others_are_not() {
        let names = ["1", "2", "3", "4", "5"];
        let mut pictures: Vec<_> = names.iter().map(|name| picture("a", name)).collect();
        pictures.extend([picture("b", "one"), picture("b", "two")]);
        let library = library(pictures);
        let asked = RefCell::new(0);
        let fetch = |url: &str| {
            if url.starts_with("https://a/") {
                *asked.borrow_mut() += 1;
                return Err(GatheredError::Constrained);
            }
            Ok((!url.ends_with("two")).then(|| vec![1]))
        };
        let mut sites = Sites::default();
        assert_eq!(go(&library, PLENTY, &mut sites, fetch), 1);
        assert_eq!(go(&library, PLENTY, &mut sites, fetch), 0);
        assert_eq!(asked.into_inner(), STRIKES);
        assert_eq!(sites.empty.len(), 1, "one that is no picture");
    }

    /// Its site answers for the rest, in this pass and the next.
    #[test]
    fn one_that_always_fails_holds_up_no_other() {
        let library = library(vec![picture("a", "bad"), picture("a", "one")]);
        let asked = RefCell::new(0);
        let fetch = |url: &str| {
            if url.ends_with("bad") {
                *asked.borrow_mut() += 1;
                return Err(GatheredError::Constrained);
            }
            Ok(Some(vec![1]))
        };
        let mut sites = Sites::default();
        assert_eq!(go(&library, PLENTY, &mut sites, fetch), 1);
        assert_eq!(go(&library, PLENTY, &mut sites, fetch), 0);
        assert_eq!(asked.into_inner(), 1);
        assert!(sites.resting.is_empty());
    }

    #[test]
    fn a_pass_ends_in_time_and_says_there_is_more() {
        let (_dir, pool, store) = library(vec![picture("a", "one"), picture("a", "two")]);
        let times = Times {
            pace: Duration::from_secs(60),
            pass: Duration::from_secs(30),
        };
        let fetch = |_: &str| Ok(Some(vec![1]));
        let passed = pass(
            &pool,
            &store,
            &|| PLENTY,
            times,
            &mut Sites::default(),
            fetch,
        );
        assert_eq!(passed.unwrap(), Passed { new: 1, more: true });
    }

    #[test]
    fn what_goes_unnamed_for_long_enough_is_let_go() {
        let (_dir, pool, store) = library(vec![picture("a", "one")]);
        for name in ["one", "two"] {
            let url = format!("https://a/{name}");
            keep_ahead(&pool, &store, PLENTY, &url, || Ok(Some(vec![1])))
                .unwrap()
                .unwrap();
        }
        let (one, two) = (key("https://a/one"), key("https://a/two"));
        let go = |named: &[&String], now: i64| {
            let named = named.iter().map(|key| (*key).clone()).collect();
            let_go(&pool, &store, &keys(&pool).unwrap(), &named, now).unwrap();
            keys(&pool).unwrap().len()
        };
        assert_eq!(go(&[&one], 1), 2, "it may be named again");
        assert_eq!(go(&[&one, &two], 2), 2);
        assert_eq!(go(&[&one], 3 + UNNAMED_FOR), 2, "unnamed only since now");
        assert_eq!(go(&[&one], 4 + 2 * UNNAMED_FOR), 1);
        assert_eq!(store.read(&two).unwrap(), None);
        assert!(store.read(&one).unwrap().is_some());
    }

    /// With room for a few, each artist has one before any has more.
    #[test]
    fn it_goes_over_the_library_in_rounds() {
        let library = library(vec![picture("a", "low-1"), picture("a", "head")]);
        let conn = &library.1.get().unwrap().conn;
        conn.execute(
            "INSERT INTO artists (id, name, uid) VALUES (2, 'Burial', 'burial')",
            [],
        )
        .unwrap();
        let pictures = (0..8).map(|n| picture("a", &format!("burial-{n}")));
        let answer = Gathered {
            pictures: pictures.collect(),
            complete: true,
            ..Default::default()
        };
        rows::store_gathered(conn, GatheredKind::Artist, "burial", &answer, 1).unwrap();
        let ahead = held_addresses(conn).unwrap().ahead;
        let at = |name: &str| {
            let url = format!("https://a/{name}");
            ahead.iter().position(|a| *a == url).unwrap()
        };
        assert_eq!([at("burial-0"), at("head")], [0, 1]);
        assert!(
            at("low-1") < at("burial-6"),
            "what is seen on opening first"
        );
        assert_eq!(at("head-large"), ahead.len() - 1);
        assert_eq!(ahead.len(), 11);
    }

    #[test]
    fn it_stops_short_of_the_limit() {
        let library = library(vec![picture("a", "one"), picture("a", "two")]);
        let fetch = |_: &str| Ok(Some(vec![0; 1000]));
        let limit = (MAX_BYTES + 500) / 4 * 5;
        assert_eq!(go(&library, limit, &mut Sites::default(), fetch), 1);
    }

    #[test]
    fn a_site_is_told_from_an_address() {
        for (status, said) in [
            (404, Says::Empty),
            (410, Says::Empty),
            (403, Says::Failed),
            (500, Says::Failed),
            (429, Says::Refused),
            (503, Says::Refused),
        ] {
            assert_eq!(says_status(status), said, "{status}");
        }
    }
}
