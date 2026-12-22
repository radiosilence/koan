//! Pictures of artists, kept once somebody has looked at them, so that they
//! open at once, offline, and after their site has dropped them.
//!
//! The database knows what is kept, how large it is and when it was last seen.
//! Past the limit, what was seen longest ago goes. The bytes are in a `Store`:
//! a folder, or what a server puts in its place.

use std::collections::HashMap;
use std::io::{self, ErrorKind};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, PoisonError, RwLock};

use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

use crate::config::Config;
use crate::db::connection::DbError;
use crate::db::pool::Pool;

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

fn limit() -> u64 {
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

/// Those being fetched, so that everyone who asks for one waits on the first.
static FETCHING: LazyLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = LazyLock::new(Mutex::default);

/// The picture at `url`, by `fetch` where it is not kept.
pub(super) fn picture<E>(
    pool: &Pool,
    url: &str,
    fetch: impl FnOnce() -> Result<Option<Vec<u8>>, E>,
) -> Result<Option<Vec<u8>>, E> {
    picture_in(pool, &*store(), limit(), url, fetch)
}

fn picture_in<E>(
    pool: &Pool,
    store: &dyn Store,
    limit: u64,
    url: &str,
    fetch: impl FnOnce() -> Result<Option<Vec<u8>>, E>,
) -> Result<Option<Vec<u8>>, E> {
    let key = key(url);
    let fetching = || FETCHING.lock().unwrap_or_else(PoisonError::into_inner);
    let turn = fetching().entry(key.clone()).or_default().clone();
    let _turn = turn.lock().unwrap_or_else(PoisonError::into_inner);
    // Not keeping one costs a fetch the next time, and nothing now.
    let found = match kept(pool, store, &key) {
        Ok(Some(bytes)) => Ok(Some(bytes)),
        other => {
            if let Err(e) = other {
                log::warn!("a kept picture: {e}");
            }
            let fetched = fetch();
            if let Ok(Some(bytes)) = &fetched
                && let Err(e) = keep(pool, store, limit, &key, bytes)
            {
                log::warn!("keeping a picture: {e}");
            }
            fetched
        }
    };
    fetching().remove(&key);
    found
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
    let seen: Option<i64> = {
        let db = pool.get()?;
        db.conn.execute_batch(TABLE)?;
        db.conn
            .prepare_cached("SELECT seen_at FROM kept_pictures WHERE key = ?1")?
            .query_row([key], |r| r.get(0))
            .optional()?
    };
    let Some(seen) = seen else { return Ok(None) };
    // With no connection held: a bucket is a round trip away.
    let bytes = store.read(key)?;
    let db = pool.get()?;
    if bytes.is_none() {
        db.conn
            .execute("DELETE FROM kept_pictures WHERE key = ?1", [key])?;
    } else if now - seen > SEEN_EVERY {
        db.conn.execute(
            "UPDATE kept_pictures SET seen_at = ?2 WHERE key = ?1",
            params![key, now],
        )?;
    }
    Ok(bytes)
}

fn keep(
    pool: &Pool,
    store: &dyn Store,
    limit: u64,
    key: &str,
    bytes: &[u8],
) -> Result<(), KeepError> {
    if bytes.len() as u64 > limit {
        return Ok(());
    }
    // Recorded first, so that nothing is ever stored that is not counted.
    let too_many = {
        let db = pool.get()?;
        db.conn.execute_batch(TABLE)?;
        db.conn.execute(
            "INSERT OR REPLACE INTO kept_pictures (key, size, seen_at) VALUES (?1, ?2, ?3)",
            params![key, bytes.len() as i64, crate::clock::unix_secs()],
        )?;
        over(&db.conn, limit, key)?
    };
    store.write(key, bytes)?;
    for key in too_many {
        store.remove(&key)?;
        pool.get()?
            .conn
            .execute("DELETE FROM kept_pictures WHERE key = ?1", [key])?;
    }
    Ok(())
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

        /// `None` from the closure stands for a site that is not to be asked.
        fn ask(&self, limit: u64, url: &str, site: Option<&[u8]>) -> Result<Option<Vec<u8>>, ()> {
            picture_in(&self.pool, &self.store, limit, url, || {
                site.map(|bytes| Some(bytes.to_vec())).ok_or(())
            })
        }

        fn seen(&self, url: &str, at: i64) {
            let db = self.pool.get().unwrap();
            let changed = db.conn.execute(
                "UPDATE kept_pictures SET seen_at = ?2 WHERE key = ?1",
                params![key(url), at],
            );
            assert_eq!(changed.unwrap(), 1);
        }
    }

    #[test]
    fn one_looked_at_is_kept_and_one_that_failed_is_asked_for_again() {
        let kept = Kept::new();
        assert_eq!(kept.ask(99, "https://a", None), Err(()));
        assert_eq!(
            kept.ask(99, "https://a", Some(b"a")),
            Ok(Some(b"a".to_vec()))
        );
        assert_eq!(kept.ask(99, "https://a", None), Ok(Some(b"a".to_vec())));
        // The folder may be cleared at any time.
        std::fs::remove_dir_all(kept.dir.path().join("pictures")).unwrap();
        assert_eq!(kept.ask(99, "https://a", None), Err(()));
        assert_eq!(
            kept.ask(99, "https://a", Some(b"b")),
            Ok(Some(b"b".to_vec()))
        );
        assert!(FETCHING.lock().unwrap().get(&key("https://a")).is_none());
    }

    #[test]
    fn past_the_limit_what_was_seen_longest_ago_goes() {
        let kept = Kept::new();
        for url in ["https://a", "https://b"] {
            kept.ask(10, url, Some(b"12345")).unwrap();
        }
        kept.seen("https://a", 2);
        kept.seen("https://b", 1);
        // Looked at again, it is no longer the oldest.
        kept.ask(10, "https://b", None).unwrap();
        kept.ask(10, "https://c", Some(b"123")).unwrap();
        assert_eq!(kept.ask(10, "https://a", None), Err(()));
        assert!(kept.ask(10, "https://b", None).is_ok());
        assert!(kept.ask(10, "https://c", None).is_ok());
        // One larger than all of the room is shown and not kept.
        assert!(kept.ask(10, "https://d", Some(&[0; 11])).is_ok());
        assert_eq!(kept.ask(10, "https://d", None), Err(()));
        assert!(kept.ask(10, "https://b", None).is_ok());
    }
}
