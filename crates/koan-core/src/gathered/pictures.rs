//! Pictures of artists, kept once somebody has looked at them, so that they
//! open at once, offline, and after their site has dropped them.
//!
//! The database knows what is kept, how large it is and when it was last seen.
//! Past the limit, what was seen longest ago goes. The bytes are in a `Store`:
//! a folder, or what a server puts in its place.

pub(super) mod ahead;

use std::collections::{HashMap, HashSet};
use std::io::{self, ErrorKind};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, OnceLock, PoisonError, RwLock};

use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

use super::GatheredError;
use crate::config::Config;
use crate::db::connection::DbError;
use crate::db::pool::Pool;
use crate::index::folder_art::image_mime;

/// What a server keeps, and what a device does, where the configuration does
/// not say.
const SERVER_LIMIT: u64 = 5_000_000_000;
const DEVICE_LIMIT: u64 = 500_000_000;

/// How stale the time one was last seen may be, so that a page of pictures is
/// not a page of writes.
const SEEN_EVERY: i64 = 60 * 60;

/// Made where it is first needed, since a database already at this version is
/// given no new tables.
const TABLE: &str = "
    CREATE TABLE IF NOT EXISTS kept_pictures (
        key      TEXT PRIMARY KEY,
        size     INTEGER NOT NULL,
        seen_at  INTEGER NOT NULL
    ) WITHOUT ROWID;
";

/// Where the bytes are. Called from threads that may block.
pub trait Store: Send + Sync {
    /// `None` where there is no such picture.
    fn read(&self, key: &str) -> io::Result<Option<Vec<u8>>>;
    fn write(&self, key: &str, bytes: &[u8]) -> io::Result<()>;
    /// No error where there was none.
    fn remove(&self, key: &str) -> io::Result<()>;
}

pub struct Folder(pub PathBuf);

impl Folder {
    fn path(&self, key: &str) -> PathBuf {
        self.0.join(key.get(..2).unwrap_or(key)).join(key)
    }
}

impl Store for Folder {
    fn read(&self, key: &str) -> io::Result<Option<Vec<u8>>> {
        match std::fs::read(self.path(key)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn write(&self, key: &str, bytes: &[u8]) -> io::Result<()> {
        let path = self.path(key);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let partial = path.with_extension("part");
        std::fs::write(&partial, bytes)?;
        std::fs::rename(&partial, &path)
    }

    fn remove(&self, key: &str) -> io::Result<()> {
        match std::fs::remove_file(self.path(key)) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

static STORE: RwLock<Option<Arc<dyn Store>>> = RwLock::new(None);

/// Keep them in `store` from now on, and not in a folder.
pub fn keep_in(store: Arc<dyn Store>) {
    *STORE.write().unwrap_or_else(PoisonError::into_inner) = Some(store);
}

fn store() -> Arc<dyn Store> {
    let set = STORE.read().unwrap_or_else(PoisonError::into_inner).clone();
    set.unwrap_or_else(|| Arc::new(Folder(crate::places::cache().join("pictures"))))
}

/// The most they may take, in bytes.
pub fn limit() -> u64 {
    Config::cached()
        .pictures
        .max_bytes
        .unwrap_or(if super::fill::asks() {
            SERVER_LIMIT
        } else {
            DEVICE_LIMIT
        })
}

fn key(url: &str) -> String {
    let digest = Sha256::digest(url.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// What came of asking for one: the picture, that it is none, or why it could
/// not be had.
type Outcome = Result<Option<Vec<u8>>, String>;

/// Those being asked for, so that everyone who wants one shares one answer, a
/// failure included.
static ASKED: LazyLock<Mutex<HashMap<String, Arc<OnceLock<Outcome>>>>> =
    LazyLock::new(Mutex::default);

/// Held while the store is written to or cleared, so that what is counted is
/// what is there.
static ROOM: Mutex<()> = Mutex::new(());

/// The picture at `url`, by `fetch` where it is not kept.
pub(super) fn picture(pool: &Pool, url: &str, fetch: impl FnOnce() -> Outcome) -> Outcome {
    let now = crate::clock::unix_secs();
    picture_in(pool, &*store(), limit(), url, now, fetch)
}

fn picture_in(
    pool: &Pool,
    store: &dyn Store,
    limit: u64,
    url: &str,
    seen_at: i64,
    fetch: impl FnOnce() -> Outcome,
) -> Outcome {
    let key = key(url);
    let asked = || ASKED.lock().unwrap_or_else(PoisonError::into_inner);
    let mine = asked().entry(key.clone()).or_default().clone();
    let outcome = mine
        .get_or_init(|| look(pool, store, limit, &key, seen_at, fetch))
        .clone();
    let mut asked = asked();
    if asked.get(&key).is_some_and(|now| Arc::ptr_eq(now, &mine)) {
        asked.remove(&key);
    }
    outcome
}

/// Not keeping one costs a fetch the next time, and nothing now.
fn look(
    pool: &Pool,
    store: &dyn Store,
    limit: u64,
    key: &str,
    seen_at: i64,
    fetch: impl FnOnce() -> Outcome,
) -> Outcome {
    match kept(pool, store, key) {
        Ok(Some(bytes)) => Ok(Some(bytes)),
        Ok(None) => {
            let fetched = fetch();
            if let Ok(Some(bytes)) = &fetched
                && let Err(e) = keep(pool, store, limit, key, seen_at, bytes)
            {
                log::warn!("keeping a picture: {e}");
            }
            fetched
        }
        // It may well be there, so it is not written again.
        Err(e) => {
            log::warn!("a kept picture: {e}");
            fetch()
        }
    }
}

#[derive(Debug, thiserror::Error)]
enum KeepError {
    #[error("database error: {0}")]
    Pool(#[from] DbError),
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("{0}")]
    Store(#[from] io::Error),
}

fn kept(pool: &Pool, store: &dyn Store, key: &str) -> Result<Option<Vec<u8>>, KeepError> {
    let now = crate::clock::unix_secs();
    let row: Option<(i64, i64)> = {
        let db = pool.get()?;
        db.conn.execute_batch(TABLE)?;
        db.conn
            .prepare_cached("SELECT size, seen_at FROM kept_pictures WHERE key = ?1")?
            .query_row([key], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?
    };
    let Some((size, seen)) = row else {
        return Ok(None);
    };
    // With no connection held: a bucket is a round trip away. One cut short, as
    // by a power cut, is none.
    let bytes = store.read(key)?.filter(|b| b.len() as i64 == size);
    if bytes.is_none() {
        forget(pool, key)?;
    } else if now - seen > SEEN_EVERY {
        pool.get()?.conn.execute(
            "UPDATE kept_pictures SET seen_at = ?2 WHERE key = ?1",
            params![key, now],
        )?;
    }
    Ok(bytes)
}

fn forget(pool: &Pool, key: &str) -> Result<(), KeepError> {
    pool.get()?
        .conn
        .execute("DELETE FROM kept_pictures WHERE key = ?1", [key])?;
    Ok(())
}

fn keep(
    pool: &Pool,
    store: &dyn Store,
    limit: u64,
    key: &str,
    seen_at: i64,
    bytes: &[u8],
) -> Result<(), KeepError> {
    if bytes.len() as u64 > limit {
        return Ok(());
    }
    let _room = ROOM.lock().unwrap_or_else(PoisonError::into_inner);
    // Recorded first, so that nothing is ever stored that is not counted.
    let too_many = {
        let db = pool.get()?;
        db.conn.execute_batch(TABLE)?;
        db.conn.execute(
            "INSERT OR REPLACE INTO kept_pictures (key, size, seen_at) VALUES (?1, ?2, ?3)",
            params![key, bytes.len() as i64, seen_at],
        )?;
        over(&db.conn, limit, key)?
    };
    if let Err(e) = store.write(key, bytes) {
        // Counted, it would push out what is there.
        let _ = store.remove(key);
        forget(pool, key)?;
        return Err(e.into());
    }
    remove(pool, store, &too_many)
}

/// With `ROOM` held.
fn remove(pool: &Pool, store: &dyn Store, keys: &[String]) -> Result<(), KeepError> {
    for key in keys {
        store.remove(key)?;
        forget(pool, key)?;
    }
    Ok(())
}

fn let_go(pool: &Pool, store: &dyn Store, keys: &[String]) -> Result<(), KeepError> {
    let _room = ROOM.lock().unwrap_or_else(PoisonError::into_inner);
    remove(pool, store, keys)
}

/// Keep the picture at `url` as one nobody has seen. False where there is no
/// picture there; the outer error is the store's or the database's.
fn keep_ahead(
    pool: &Pool,
    store: &dyn Store,
    limit: u64,
    url: &str,
    fetch: impl FnOnce() -> Result<Option<Vec<u8>>, GatheredError>,
) -> Result<Result<bool, GatheredError>, KeepError> {
    let mut failure = None;
    let outcome = picture_in(pool, store, limit, url, 0, || {
        let picture = |bytes: &Vec<u8>| cfg!(test) || image_mime(bytes).is_some();
        fetch().map(|bytes| bytes.filter(picture)).map_err(|e| {
            let why = e.to_string();
            failure = Some(e);
            why
        })
    });
    Ok(match (failure, outcome) {
        (Some(e), _) => Err(e),
        // As whoever asked at the same moment was told.
        (None, Err(why)) => Err(GatheredError::Picture(why)),
        (None, Ok(None)) => Ok(false),
        (None, Ok(Some(_))) if keys(pool)?.contains(&key(url)) => Ok(true),
        (None, Ok(Some(_))) => return Err(io::Error::other("it could not be stored").into()),
    })
}

fn keys(pool: &Pool) -> Result<HashSet<String>, KeepError> {
    let db = pool.get()?;
    db.conn.execute_batch(TABLE)?;
    let mut keys = db.conn.prepare_cached("SELECT key FROM kept_pictures")?;
    let keys = keys.query_map([], |r| r.get(0))?;
    Ok(keys.collect::<rusqlite::Result<_>>()?)
}

/// How many are kept, and how many bytes they are.
pub fn total(pool: &Pool) -> Result<(u64, u64), DbError> {
    let db = pool.get()?;
    db.conn.execute_batch(TABLE)?;
    let sums = "SELECT COUNT(*), COALESCE(SUM(size), 0) FROM kept_pictures";
    let (count, bytes): (i64, i64) = db
        .conn
        .query_row(sums, [], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok((count.unsigned_abs(), bytes.unsigned_abs()))
}

/// Those to let go for the rest to fit in `limit`, never `newest`.
fn over(conn: &Connection, limit: u64, newest: &str) -> rusqlite::Result<Vec<String>> {
    let total: i64 = conn.query_row(
        "SELECT COALESCE(SUM(size), 0) FROM kept_pictures",
        [],
        |r| r.get(0),
    )?;
    let mut excess = total - i64::try_from(limit).unwrap_or(i64::MAX);
    let mut gone = Vec::new();
    if excess <= 0 {
        return Ok(gone);
    }
    let mut oldest =
        conn.prepare("SELECT key, size FROM kept_pictures WHERE key <> ?1 ORDER BY seen_at, key")?;
    let mut rows = oldest.query([newest])?;
    while excess > 0
        && let Some(row) = rows.next()?
    {
        gone.push(row.get(0)?);
        excess -= row.get::<_, i64>(1)?;
    }
    Ok(gone)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn down() -> String {
        "down".into()
    }

    struct Kept {
        dir: tempfile::TempDir,
        pool: Pool,
        store: Folder,
    }

    impl Kept {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("koan.db");
            let db = crate::db::connection::Database::open(&path).unwrap();
            crate::db::schema::create_tables(&db.conn).unwrap();
            Self {
                store: Folder(dir.path().join("pictures")),
                pool: Pool::new(path),
                dir,
            }
        }

        /// Its own to each test, since what is being asked for is the process's.
        fn url(&self, name: &str) -> String {
            format!("https://{}/{name}", self.dir.path().display())
        }

        /// Without a `site` it is not to be asked.
        fn ask(&self, limit: u64, name: &str, site: Option<&[u8]>) -> Outcome {
            let now = crate::clock::unix_secs();
            picture_in(&self.pool, &self.store, limit, &self.url(name), now, || {
                site.map(|bytes| Some(bytes.to_vec())).ok_or_else(down)
            })
        }

        fn seen(&self, name: &str, at: i64) {
            let db = self.pool.get().unwrap();
            let changed = db.conn.execute(
                "UPDATE kept_pictures SET seen_at = ?2 WHERE key = ?1",
                params![key(&self.url(name)), at],
            );
            assert_eq!(changed.unwrap(), 1);
        }
    }

    #[test]
    fn one_looked_at_is_kept_and_one_that_failed_is_asked_for_again() {
        let kept = Kept::new();
        assert_eq!(kept.ask(99, "a", None), Err(down()));
        assert_eq!(kept.ask(99, "a", Some(b"a")), Ok(Some(b"a".to_vec())));
        assert_eq!(kept.ask(99, "a", None), Ok(Some(b"a".to_vec())));
        // The folder may be cleared at any time.
        std::fs::remove_dir_all(kept.dir.path().join("pictures")).unwrap();
        assert_eq!(kept.ask(99, "a", None), Err(down()));
        assert_eq!(kept.ask(99, "a", Some(b"b")), Ok(Some(b"b".to_vec())));
        assert!(!ASKED.lock().unwrap().contains_key(&key(&kept.url("a"))));
    }

    #[test]
    fn past_the_limit_what_was_seen_longest_ago_goes() {
        let kept = Kept::new();
        for url in ["a", "b"] {
            kept.ask(10, url, Some(b"12345")).unwrap();
        }
        kept.seen("a", 2);
        kept.seen("b", 1);
        // Looked at again, it is no longer the oldest.
        kept.ask(10, "b", None).unwrap();
        kept.ask(10, "c", Some(b"123")).unwrap();
        assert_eq!(kept.ask(10, "a", None), Err(down()));
        assert!(kept.ask(10, "b", None).is_ok());
        assert!(kept.ask(10, "c", None).is_ok());
        // One larger than all of the room is shown and not kept.
        assert!(kept.ask(10, "d", Some(&[0; 11])).is_ok());
        assert_eq!(kept.ask(10, "d", None), Err(down()));
        assert!(kept.ask(10, "b", None).is_ok());
    }

    #[test]
    fn one_cut_short_is_fetched_again() {
        let kept = Kept::new();
        kept.ask(99, "a", Some(b"abc")).unwrap();
        std::fs::write(kept.store.path(&key(&kept.url("a"))), b"a").unwrap();
        assert_eq!(kept.ask(99, "a", None), Err(down()));
        kept.ask(99, "a", Some(b"abc")).unwrap();
        assert_eq!(kept.ask(99, "a", None), Ok(Some(b"abc".to_vec())));
    }

    /// One that cannot be written is shown, and takes no room from the others.
    #[test]
    fn a_store_that_is_full_counts_nothing() {
        struct Full;
        impl Store for Full {
            fn read(&self, _: &str) -> io::Result<Option<Vec<u8>>> {
                Ok(None)
            }
            fn write(&self, _: &str, _: &[u8]) -> io::Result<()> {
                Err(ErrorKind::StorageFull.into())
            }
            fn remove(&self, _: &str) -> io::Result<()> {
                Err(ErrorKind::StorageFull.into())
            }
        }
        let kept = Kept::new();
        let shown = picture_in(&kept.pool, &Full, 99, &kept.url("a"), 1, || {
            Ok(Some(vec![1]))
        });
        assert_eq!(shown, Ok(Some(vec![1])));
        let rows = kept.pool.get().unwrap().conn.query_row(
            "SELECT COUNT(*) FROM kept_pictures",
            [],
            |r| r.get::<_, i64>(0),
        );
        assert_eq!(rows.unwrap(), 0);
    }

    #[test]
    fn everyone_who_asks_at_once_shares_one_failure() {
        let kept = Kept::new();
        let fetches = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    let asked = picture_in(&kept.pool, &kept.store, 99, "https://slow", 1, || {
                        fetches.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        // Until the others are waiting, this one among them.
                        while Arc::strong_count(&ASKED.lock().unwrap()[&key("https://slow")]) < 5 {
                            std::thread::yield_now();
                        }
                        Err(down())
                    });
                    assert_eq!(asked, Err(down()));
                });
            }
        });
        assert_eq!(fetches.into_inner(), 1);
    }
}
