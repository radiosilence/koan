//! Pictures of artists, kept once somebody has looked at them, so that they
//! open at once, offline, and after their site has dropped them.
//!
//! The database knows what is kept, how large it is and when it was last seen.
//! Past the limit, what was seen longest ago goes. The bytes are in a `Store`:
//! a folder, or what a server puts in its place.
//!
//! They are kept smaller than their sites send them (`shrink`). Whoever looks at
//! one first is not made to wait for that, and has it as it came.

mod ahead;
#[cfg(not(any(target_os = "ios", target_os = "tvos", target_os = "android")))]
mod shrink;
/// A phone or a television has them small from its server, or keeps them as they
/// came.
#[cfg(any(target_os = "ios", target_os = "tvos", target_os = "android"))]
mod shrink {
    pub(super) fn may(_: &[u8]) -> bool {
        false
    }
    pub(super) fn shrink(_: &[u8]) -> Option<Vec<u8>> {
        None
    }
}

use std::collections::{HashMap, HashSet};
use std::io::{self, ErrorKind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError, RwLock};

use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

use super::GatheredError;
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
    /// Whether it is worth waiting for a write.
    fn quick(&self) -> bool {
        true
    }
    /// The picture, where it is at hand without reading.
    fn near(&self, _key: &str) -> Option<Vec<u8>> {
        None
    }
    /// Have one at hand, whether or not it comes to be written.
    fn hold(&self, _key: &str, _bytes: &[u8]) {}
    /// `None` where there is no such picture.
    fn read(&self, key: &str) -> io::Result<Option<Vec<u8>>>;
    /// `NotConnected` where it was not even tried.
    fn write(&self, key: &str, bytes: &[u8]) -> io::Result<()>;
    /// No error where there was none.
    fn remove(&self, key: &str) -> io::Result<()>;
    /// The keys of all that is there.
    fn list(&self) -> io::Result<Vec<String>>;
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

    fn list(&self) -> io::Result<Vec<String>> {
        let mut keys = Vec::new();
        let shelves = match std::fs::read_dir(&self.0) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(keys),
            shelves => shelves?,
        };
        for shelf in shelves {
            let shelf = shelf?;
            if shelf.file_type()?.is_dir() {
                for picture in std::fs::read_dir(shelf.path())? {
                    keys.extend(picture?.file_name().into_string().ok());
                }
            }
        }
        Ok(keys)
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

static SERVES: AtomicBool = AtomicBool::new(false);

/// This process is a server's: it has a server's room for them, and keeps them
/// before they are looked at.
pub fn serve() {
    if !SERVES.swap(true, Ordering::Relaxed) {
        ahead::start();
    }
}

fn limit() -> u64 {
    let unsaid = if SERVES.load(Ordering::Relaxed) {
        SERVER_LIMIT
    } else {
        DEVICE_LIMIT
    };
    Config::cached().pictures.max_bytes.unwrap_or(unsaid)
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

/// The one being written, which is recorded and not yet there.
static WRITING: Mutex<Option<String>> = Mutex::new(None);

struct Writing;

impl Writing {
    fn begin(key: &str) -> Self {
        *Self::now() = Some(key.to_owned());
        Self
    }

    fn now() -> MutexGuard<'static, Option<String>> {
        WRITING.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is(key: &str) -> bool {
        Self::now().as_deref() == Some(key)
    }
}

impl Drop for Writing {
    fn drop(&mut self) {
        *Self::now() = None;
    }
}

/// The picture at `url`, by `fetch` where it is not kept.
pub(super) fn picture(pool: &Pool, url: &str, fetch: impl FnOnce() -> Outcome) -> Outcome {
    picture_in(pool, &store(), limit(), url, fetch)
}

fn picture_in(
    pool: &Pool,
    store: &Arc<dyn Store>,
    limit: u64,
    url: &str,
    fetch: impl FnOnce() -> Outcome,
) -> Outcome {
    let key = key(url);
    let asked = || ASKED.lock().unwrap_or_else(PoisonError::into_inner);
    let mine = asked().entry(key.clone()).or_default().clone();
    let mut missing = false;
    let outcome = mine
        .get_or_init(|| {
            if let Some(bytes) = store.near(&key) {
                if let Ok(Some((_, seen))) = row(pool, &key) {
                    touch(pool, &key, seen);
                }
                return Ok(Some(bytes));
            }
            match kept(pool, &**store, &key) {
                Ok(Some(bytes)) => return Ok(Some(bytes)),
                Ok(None) => missing = true,
                // It may well be there, so it is not written again.
                Err(e) => log::warn!("a kept picture: {e}"),
            }
            let fetched = fetch();
            if let Ok(Some(bytes)) = &fetched {
                store.hold(&key, bytes);
            }
            fetched
        })
        .clone();
    // Not keeping one costs a fetch the next time, and nothing now.
    if missing && let Ok(Some(bytes)) = &outcome {
        let quick = store.quick();
        if quick
            && let Err(e) = keep(
                pool,
                &**store,
                limit,
                &key,
                crate::clock::unix_secs(),
                bytes,
            )
        {
            log::warn!("keeping a picture: {e}");
        }
        if !quick || shrink::may(bytes) {
            keep_later(Later {
                database: pool.path().to_owned(),
                store: store.clone(),
                limit,
                key: key.clone(),
                bytes: bytes.clone(),
                kept: quick,
            });
        }
    }
    let mut asked = asked();
    if asked.get(&key).is_some_and(|now| Arc::ptr_eq(now, &mine)) {
        asked.remove(&key);
    }
    outcome
}

/// One to make small and write, which nobody waits for.
struct Later {
    database: PathBuf,
    store: Arc<dyn Store>,
    limit: u64,
    key: String,
    bytes: Vec<u8>,
    /// As it came, it is there already.
    kept: bool,
}

/// The most bytes that wait to be written. What would go past it is not kept
/// this time, or stays as it came.
const MOST_LATER: usize = 64 << 20;

/// The size of each one waiting, by its key.
static WAITING: LazyLock<Mutex<HashMap<String, usize>>> = LazyLock::new(Mutex::default);

fn keep_later(later: Later) {
    static WRITER: LazyLock<Option<Sender<Later>>> = LazyLock::new(|| {
        let (tx, rx) = channel::<Later>();
        std::thread::Builder::new()
            .name("koan-keep".into())
            .spawn(move || {
                let mut pool: Option<Pool> = None;
                for later in rx {
                    let pool = match pool.take().filter(|p| p.path() == later.database) {
                        Some(open) => pool.insert(open),
                        None => pool.insert(Pool::new(later.database.clone())),
                    };
                    if let Err(e) = keep_small(pool, &later) {
                        log::warn!("keeping a picture: {e}");
                    }
                    waiting().remove(&later.key);
                }
            })
            .inspect_err(|e| log::warn!("could not start keeping pictures: {e}"))
            .ok()
            .map(|_| tx)
    });
    let Some(writer) = &*WRITER else { return };
    {
        let mut waiting = waiting();
        if waiting.contains_key(&later.key) {
            return;
        }
        if waiting.values().sum::<usize>() + later.bytes.len() > MOST_LATER {
            log::debug!("too many pictures to keep at once");
            return;
        }
        waiting.insert(later.key.clone(), later.bytes.len());
    }
    // The writer never ends.
    let _ = writer.send(later);
}

fn waiting() -> MutexGuard<'static, HashMap<String, usize>> {
    WAITING.lock().unwrap_or_else(PoisonError::into_inner)
}

fn keep_small(pool: &Pool, later: &Later) -> Result<(), KeepError> {
    // There was no room for it, or it has been let go since.
    if later.kept && row(pool, &later.key)?.is_none() {
        return Ok(());
    }
    let small = shrink::shrink(&later.bytes);
    if later.kept {
        return match small {
            Some(small) => replace(pool, &*later.store, &later.key, &small),
            None => Ok(()),
        };
    }
    if let Some(small) = &small {
        // Whoever asks from now on has the small one.
        later.store.hold(&later.key, small);
    }
    keep(
        pool,
        &*later.store,
        later.limit,
        &later.key,
        crate::clock::unix_secs(),
        small.as_ref().unwrap_or(&later.bytes),
    )
}

/// Put `small` in place of a picture that is kept. It is written before its size
/// is recorded: until then `kept` knows it for whole by what it says itself, and
/// the picture is to be had throughout.
fn replace(pool: &Pool, store: &dyn Store, key: &str, small: &[u8]) -> Result<(), KeepError> {
    let _room = ROOM.lock().unwrap_or_else(PoisonError::into_inner);
    let Some((size, _)) = row(pool, key)? else {
        return Ok(());
    };
    store.write(key, small)?;
    resize(pool, key, size, small.len())
}

/// It was recorded as `was` bytes, and is `now`.
fn resize(pool: &Pool, key: &str, was: i64, now: usize) -> Result<(), KeepError> {
    pool.get()?.conn.execute(
        "UPDATE kept_pictures SET size = ?3 WHERE key = ?1 AND size = ?2",
        params![key, was, now as i64],
    )?;
    Ok(())
}

/// Whether it is a WebP, as `shrink` makes them, with nothing cut off.
fn is_whole_webp(bytes: &[u8]) -> bool {
    crate::index::folder_art::image_mime(bytes) == Some("image/webp")
        && bytes[4..8] == (bytes.len() as u32 - 8).to_le_bytes()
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

/// The size of a kept picture, and when it was last seen.
fn row(pool: &Pool, key: &str) -> Result<Option<(i64, i64)>, KeepError> {
    let db = pool.get()?;
    db.conn.execute_batch(TABLE)?;
    Ok(db
        .conn
        .prepare_cached("SELECT size, seen_at FROM kept_pictures WHERE key = ?1")?
        .query_row([key], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?)
}

/// It is seen now, and was at `seen`. Failing costs only its place in the order.
fn touch(pool: &Pool, key: &str, seen: i64) {
    let now = crate::clock::unix_secs();
    if now - seen <= SEEN_EVERY {
        return;
    }
    let touched = pool.get().map_err(KeepError::from).and_then(|db| {
        Ok(db.conn.execute(
            "UPDATE kept_pictures SET seen_at = ?2 WHERE key = ?1",
            params![key, now],
        )?)
    });
    if let Err(e) = touched {
        log::debug!("a kept picture was seen: {e}");
    }
}

fn kept(pool: &Pool, store: &dyn Store, key: &str) -> Result<Option<Vec<u8>>, KeepError> {
    let Some((size, seen)) = row(pool, key)? else {
        return Ok(None);
    };
    // With no connection held: a bucket is a round trip away. One cut short, as
    // by a power cut, is none. One made small since its size was recorded is not
    // cut short.
    let bytes = store
        .read(key)?
        .filter(|b| b.len() as i64 == size || is_whole_webp(b));
    if let Some(bytes) = &bytes {
        if bytes.len() as i64 != size {
            resize(pool, key, size, bytes.len())?;
        }
        touch(pool, key, seen);
    } else if Writing::is(key) {
        return Err(io::Error::new(ErrorKind::WouldBlock, "it is being written").into());
    } else {
        forget(pool, key)?;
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
    let _writing = Writing::begin(key);
    // Recorded first, so that nothing is ever stored that is not counted.
    let too_many = {
        let db = pool.get()?;
        db.conn.execute_batch(TABLE)?;
        db.conn.execute(
            "INSERT INTO kept_pictures (key, size, seen_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (key) DO UPDATE SET size = excluded.size,
                 seen_at = MAX(seen_at, excluded.seen_at)",
            params![key, bytes.len() as i64, seen_at],
        )?;
        over(&db.conn, limit, key)?
    };
    if let Err(e) = store.write(key, bytes) {
        // Counted, it would push out what is there. Where some of it may be there
        // and cannot be cleared, it is the first to go instead.
        if e.kind() == ErrorKind::NotConnected || store.remove(key).is_ok() {
            forget(pool, key)?;
        } else {
            pool.get()?
                .conn
                .execute("UPDATE kept_pictures SET seen_at = 0 WHERE key = ?1", [key])?;
        }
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

/// Make the record and the store agree. They part where the store was cleared
/// or is a new one, and where the process ended while it wrote. The store is
/// this server's own: what is there under a picture's name and not on record is
/// removed.
fn reconcile(pool: &Pool, store: &dyn Store) -> Result<(), KeepError> {
    let recorded = keys(pool)?;
    // It may be written before the store has been read through.
    let writing = Writing::now().clone();
    let there: HashSet<String> = store.list()?.into_iter().filter(|k| is_key(k)).collect();
    let gone: Vec<&String> = recorded
        .difference(&there)
        .filter(|key| !Writing::is(key) && writing.as_ref() != Some(key))
        .collect();
    for key in &gone {
        forget(pool, key)?;
    }
    let mut strays = 0;
    for key in there.difference(&recorded) {
        let _room = ROOM.lock().unwrap_or_else(PoisonError::into_inner);
        // Written since the record was read, it is no stray.
        if row(pool, key)?.is_none() {
            store.remove(key)?;
            strays += 1;
        }
    }
    if !gone.is_empty() || strays > 0 {
        log::info!(
            "pictures: {} on record were not there, and {strays} there were not on record",
            gone.len()
        );
    }
    Ok(())
}

fn is_key(name: &str) -> bool {
    name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Keep the picture at `url` as one nobody has seen, made small, and wait until
/// it is written. False where there is no picture there; the outer error is the
/// store's or the database's.
fn keep_ahead(
    pool: &Pool,
    store: &dyn Store,
    limit: u64,
    url: &str,
    fetch: impl FnOnce() -> Result<Option<Vec<u8>>, GatheredError>,
) -> Result<Result<bool, GatheredError>, KeepError> {
    let key = key(url);
    if row(pool, &key)?.is_some() {
        return Ok(Ok(true));
    }
    let bytes = match fetch() {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Ok(Ok(false)),
        Err(e) => return Ok(Err(e)),
    };
    let bytes = shrink::shrink(&bytes).unwrap_or(bytes);
    keep(pool, store, limit, &key, 0, &bytes)?;
    Ok(Ok(true))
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

/// The most let go to make room for one.
const MOST_GONE: usize = 200;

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
        && gone.len() < MOST_GONE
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
        folder: Folder,
        store: Arc<dyn Store>,
    }

    impl Kept {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("koan.db");
            let db = crate::db::connection::Database::open(&path).unwrap();
            crate::db::schema::create_tables(&db.conn).unwrap();
            Self {
                folder: Folder(dir.path().join("pictures")),
                store: Arc::new(Folder(dir.path().join("pictures"))),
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
            picture_in(&self.pool, &self.store, limit, &self.url(name), || {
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
        std::fs::write(kept.folder.path(&key(&kept.url("a"))), b"a").unwrap();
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
                Ok(())
            }
            fn list(&self) -> io::Result<Vec<String>> {
                Ok(Vec::new())
            }
        }
        let kept = Kept::new();
        let full: Arc<dyn Store> = Arc::new(Full);
        let shown = picture_in(&kept.pool, &full, 99, &kept.url("a"), || Ok(Some(vec![1])));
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
                    let asked = picture_in(&kept.pool, &kept.store, 99, "https://slow", || {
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

    /// Whoever looks at one waits for its site, and not for a slow store.
    #[test]
    fn nobody_waits_for_a_slow_store() {
        struct Slow {
            open: Mutex<std::sync::mpsc::Receiver<()>>,
            written: std::sync::mpsc::Sender<String>,
        }
        impl Store for Slow {
            fn quick(&self) -> bool {
                false
            }
            fn read(&self, _: &str) -> io::Result<Option<Vec<u8>>> {
                Ok(None)
            }
            fn write(&self, key: &str, _: &[u8]) -> io::Result<()> {
                self.open.lock().unwrap().recv().unwrap();
                self.written.send(key.into()).unwrap();
                Ok(())
            }
            fn remove(&self, _: &str) -> io::Result<()> {
                Ok(())
            }
            fn list(&self) -> io::Result<Vec<String>> {
                Ok(Vec::new())
            }
        }
        let (open, opened) = std::sync::mpsc::channel();
        let (written, writes) = std::sync::mpsc::channel();
        let slow: Arc<dyn Store> = Arc::new(Slow {
            open: Mutex::new(opened),
            written,
        });
        let kept = Kept::new();
        let url = kept.url("a");
        let shown = picture_in(&kept.pool, &slow, 99, &url, || Ok(Some(vec![1])));
        assert_eq!(shown, Ok(Some(vec![1])));
        assert!(writes.try_recv().is_err());
        open.send(()).unwrap();
        let wait = std::time::Duration::from_secs(20);
        assert_eq!(writes.recv_timeout(wait).unwrap(), key(&url));
    }

    /// Whoever looks first has it as it came, and it is kept small.
    #[test]
    fn a_photograph_is_shown_as_it_came_and_kept_small() {
        struct Watched(Folder, std::sync::mpsc::Sender<usize>, bool);
        impl Store for Watched {
            fn quick(&self) -> bool {
                self.2
            }
            fn read(&self, key: &str) -> io::Result<Option<Vec<u8>>> {
                self.0.read(key)
            }
            fn write(&self, key: &str, bytes: &[u8]) -> io::Result<()> {
                self.0.write(key, bytes)?;
                self.1.send(bytes.len()).unwrap();
                Ok(())
            }
            fn remove(&self, key: &str) -> io::Result<()> {
                self.0.remove(key)
            }
            fn list(&self) -> io::Result<Vec<String>> {
                self.0.list()
            }
        }
        let came = shrink::tests::photograph();
        for quick in [false, true] {
            let kept = Kept::new();
            let (written, writes) = std::sync::mpsc::channel();
            let folder = Folder(kept.dir.path().join("pictures"));
            let store: Arc<dyn Store> = Arc::new(Watched(folder, written, quick));
            let url = kept.url("a");
            let shown = picture_in(&kept.pool, &store, 1 << 20, &url, || Ok(Some(came.clone())));
            assert_eq!(shown, Ok(Some(came.clone())));
            let wait = std::time::Duration::from_secs(20);
            if quick {
                assert_eq!(writes.recv_timeout(wait).unwrap(), came.len());
            }
            let small = writes.recv_timeout(wait).unwrap();
            assert!(small < came.len());
            // Until the writer is done with it.
            while waiting().contains_key(&key(&url)) {
                std::thread::yield_now();
            }
            let again = picture_in(&kept.pool, &store, 1 << 20, &url, || Err(down()));
            assert_eq!(again.unwrap().unwrap().len(), small);
            assert_eq!(total(&kept.pool).unwrap(), (1, small as u64));
        }
    }

    /// Asked for at any moment while the small one takes its place, or after the
    /// process stopped there, it is to be had with its site down.
    #[test]
    fn it_is_to_be_had_while_it_is_made_small() {
        struct Asked<'a>(&'a Kept, std::cell::Cell<u32>);
        // SAFETY: used by this test's thread alone.
        unsafe impl Sync for Asked<'_> {}
        unsafe impl Send for Asked<'_> {}
        impl Store for Asked<'_> {
            fn read(&self, key: &str) -> io::Result<Option<Vec<u8>>> {
                self.0.folder.read(key)
            }
            fn write(&self, key: &str, bytes: &[u8]) -> io::Result<()> {
                assert!(self.0.ask(1 << 20, "a", None).is_ok());
                self.0.folder.write(key, bytes)?;
                assert_eq!(self.0.ask(1 << 20, "a", None), Ok(Some(bytes.to_vec())));
                self.1.set(self.1.get() + 1);
                Ok(())
            }
            fn remove(&self, key: &str) -> io::Result<()> {
                self.0.folder.remove(key)
            }
            fn list(&self) -> io::Result<Vec<String>> {
                self.0.folder.list()
            }
        }
        let kept = Kept::new();
        let a = key(&kept.url("a"));
        let came = shrink::tests::photograph();
        let small = shrink::shrink(&came).unwrap();
        keep(&kept.pool, &kept.folder, 1 << 20, &a, 1, &came).unwrap();
        let store = Asked(&kept, std::cell::Cell::new(0));
        replace(&kept.pool, &store, &a, &small).unwrap();
        assert_eq!(store.1.get(), 1);
        assert_eq!(total(&kept.pool).unwrap(), (1, small.len() as u64));

        // Stopped with the file written and its size not recorded.
        resize(&kept.pool, &a, small.len() as i64, came.len()).unwrap();
        assert_eq!(kept.ask(1 << 20, "a", None), Ok(Some(small.clone())));
        assert_eq!(total(&kept.pool).unwrap(), (1, small.len() as u64));

        // One let go meanwhile is not brought back.
        forget(&kept.pool, &a).unwrap();
        kept.folder.remove(&a).unwrap();
        replace(&kept.pool, &kept.folder, &a, &small).unwrap();
        assert_eq!(kept.folder.read(&a).unwrap(), None);
    }

    /// It is kept as it came, and nothing is done with it the next time.
    #[test]
    fn one_that_is_refused_is_tried_once() {
        struct Slow(Folder, std::sync::mpsc::Sender<Vec<u8>>);
        impl Store for Slow {
            fn quick(&self) -> bool {
                false
            }
            fn read(&self, key: &str) -> io::Result<Option<Vec<u8>>> {
                self.0.read(key)
            }
            fn write(&self, key: &str, bytes: &[u8]) -> io::Result<()> {
                self.0.write(key, bytes)?;
                self.1.send(bytes.to_vec()).unwrap();
                Ok(())
            }
            fn remove(&self, key: &str) -> io::Result<()> {
                self.0.remove(key)
            }
            fn list(&self) -> io::Result<Vec<String>> {
                self.0.list()
            }
        }
        let came = shrink::tests::swelling();
        let kept = Kept::new();
        let url = kept.url("a");
        let (written, writes) = std::sync::mpsc::channel();
        let folder = Folder(kept.dir.path().join("pictures"));
        let store: Arc<dyn Store> = Arc::new(Slow(folder, written));
        let ask = |site: Outcome| picture_in(&kept.pool, &store, 1 << 20, &url, || site);
        assert_eq!(ask(Ok(Some(came.clone()))), Ok(Some(came.clone())));
        let wait = std::time::Duration::from_secs(20);
        assert_eq!(writes.recv_timeout(wait).unwrap(), came);
        while waiting().contains_key(&key(&url)) {
            std::thread::yield_now();
        }
        assert_eq!(ask(Err(down())), Ok(Some(came)));
        assert!(waiting().get(&key(&url)).is_none());
        assert!(writes.try_recv().is_err());
    }

    /// What may have been written in part stays counted, and goes first.
    #[test]
    fn one_that_failed_and_cannot_be_cleared_goes_first() {
        struct Down;
        impl Store for Down {
            fn read(&self, _: &str) -> io::Result<Option<Vec<u8>>> {
                Err(ErrorKind::TimedOut.into())
            }
            fn write(&self, _: &str, _: &[u8]) -> io::Result<()> {
                Err(ErrorKind::TimedOut.into())
            }
            fn remove(&self, _: &str) -> io::Result<()> {
                Err(ErrorKind::TimedOut.into())
            }
            fn list(&self) -> io::Result<Vec<String>> {
                Err(ErrorKind::TimedOut.into())
            }
        }
        let kept = Kept::new();
        assert!(keep(&kept.pool, &Down, 99, "k", 5, b"abc").is_err());
        assert_eq!(row(&kept.pool, "k").unwrap(), Some((3, 0)));
    }

    #[test]
    fn the_record_and_the_store_are_made_to_agree() {
        let kept = Kept::new();
        for name in ["a", "b"] {
            kept.ask(99, name, Some(b"abc")).unwrap();
        }
        let (a, b, stray) = (key(&kept.url("a")), key(&kept.url("b")), key("stray"));
        kept.store.remove(&a).unwrap();
        kept.store.write(&stray, b"abc").unwrap();
        kept.store.write("somebody's", b"abc").unwrap();
        reconcile(&kept.pool, &*kept.store).unwrap();
        assert_eq!(keys(&kept.pool).unwrap(), HashSet::from([b.clone()]));
        let mut there = kept.store.list().unwrap();
        there.sort();
        let mut left = vec![b, "somebody's".to_owned()];
        left.sort();
        assert_eq!(there, left);
    }

    /// One being written is asked for from its site, and its record stays.
    #[test]
    fn one_being_written_keeps_its_record() {
        let kept = Kept::new();
        kept.ask(99, "a", Some(b"abc")).unwrap();
        let a = key(&kept.url("a"));
        kept.store.remove(&a).unwrap();
        // As whatever writes does, which keeps the other tests from writing.
        let _room = ROOM.lock().unwrap_or_else(PoisonError::into_inner);
        let writing = Writing::begin(&a);
        kept.ask(99, "a", Some(b"abc")).unwrap();
        assert!(row(&kept.pool, &a).unwrap().is_some());
        assert_eq!(kept.store.read(&a).unwrap(), None, "not written twice");
        drop(writing);
    }
}
