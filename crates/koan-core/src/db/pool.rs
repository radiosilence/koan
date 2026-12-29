//! Database connections, opened once and kept.
//!
//! Opening one costs a permissions syscall, a schema check and a WAL
//! checkpoint before a single row comes back, and while downloads are writing
//! the checkpoint contends with them.
//!
//! A pool rather than one shared connection, because rusqlite's `Connection` is
//! `Send` but not `Sync`: sharing one means a mutex, and a mutex means every
//! read waits for every other. SQLite in WAL mode reads concurrently across
//! connections, so the way to keep that is to have several and hand them out.
//!
//! A connection is opened only when every existing one is busy, so the pool
//! grows to whatever concurrency actually happens. What it *keeps* is capped:
//! queueing a thousand tracks runs as many transfers at once as
//! `download_workers` allows and no more, but a burst wider than the cap should
//! not leave a thousand connections parked for the rest of the session, each
//! holding its own page cache. Past the cap a returned connection is closed
//! rather than kept.

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::connection::{Database, DbError};

pub struct Pool {
    path: PathBuf,
    idle: parking_lot::Mutex<Vec<Database>>,
    keep: usize,
    /// Whether the schema has been applied in this process.
    schema: AtomicBool,
    /// Held while applying it, so two threads arriving at once do it once.
    applying: parking_lot::Mutex<()>,
    /// Connections opened so far.
    opened: AtomicUsize,
}

/// How many idle connections to hold on to.
///
/// Comfortably more than the concurrency anything here actually reaches — a
/// handful of front-end reads alongside the configured download workers — so
/// the steady state never opens one, while a burst still cannot park hundreds.
const KEEP_IDLE: usize = 32;

/// The process's pool for the default library.
///
/// One database, opened once, shared by everything that reads it: the front
/// ends, the downloader, the background tasks. Callers with their own path —
/// tests, mostly — build their own.
pub fn shared() -> &'static Pool {
    static POOL: std::sync::OnceLock<Pool> = std::sync::OnceLock::new();
    POOL.get_or_init(|| Pool::new(shared_path()))
}

#[cfg(not(test))]
fn shared_path() -> PathBuf {
    crate::config::db_path()
}

/// A file of the test process's own. The configuration directory is whichever
/// test's is set as the pool is first used, and is deleted with that test.
#[cfg(test)]
fn shared_path() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("koan-test-shared-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("koan.db")
}

/// Run when a connection finds the database migrated past this build. A
/// server sets it to stop serving; an app leaves it unset and the error
/// reaches whatever asked.
static OUTDATED: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>> = std::sync::OnceLock::new();

/// What to do once the database is found migrated past this build, as it is
/// when a newer koan sharing it has upgraded it. Set once.
pub fn on_outdated(f: impl Fn() + Send + Sync + 'static) {
    let _ = OUTDATED.set(Box::new(f));
}

/// Whether this build still understands the database `conn` reads, checked
/// each time a connection is handed out.
///
/// Read from the database rather than cached: the migration that ends it is
/// another process's, and its commit reaches this one through the file and
/// nothing else. `user_version` is an integer in the header page, which a
/// read already holds in cache, so this is a few microseconds.
pub fn understood(conn: &rusqlite::Connection) -> Result<(), DbError> {
    let found: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if found <= super::schema::SCHEMA_VERSION {
        return Ok(());
    }
    log::error!("the database is at schema version {found}: a newer koan has upgraded it");
    if let Some(f) = OUTDATED.get() {
        f();
    }
    Err(DbError::Outdated(found))
}

impl Pool {
    /// The schema must already be applied — see [`Pool::get`].
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            idle: parking_lot::Mutex::new(Vec::new()),
            keep: KEEP_IDLE,
            schema: AtomicBool::new(false),
            applying: parking_lot::Mutex::new(()),
            opened: AtomicUsize::new(0),
        }
    }

    /// Apply the schema, once, before handing out the first connection.
    ///
    /// So the pool is safe as the only way anything reaches the database.
    /// Pooled connections open with `open_existing`, which does no DDL — fine
    /// for a running app that opened the library at startup, and wrong for a
    /// one-shot command on a machine that has never run koan. Doing it here
    /// rather than relying on a caller having done it first removes the
    /// invariant instead of documenting it.
    fn ensure_schema(&self) -> Result<(), DbError> {
        if self.schema.load(Ordering::Acquire) {
            return Ok(());
        }
        let _applying = self.applying.lock();
        if self.schema.load(Ordering::Acquire) {
            return Ok(());
        }
        Database::open(&self.path)?;
        self.schema.store(true, Ordering::Release);
        Ok(())
    }

    /// Borrow a connection, opening one only if none are free.
    ///
    /// `open_existing`, so this never re-runs the DDL or checkpoints: the
    /// schema is applied once at startup, before any pool exists.
    pub fn get(&self) -> Result<Handle<'_>, DbError> {
        Ok(Handle {
            db: Some(self.take()?),
            pool: self,
        })
    }

    /// A connection the caller holds by value and hands back with
    /// [`Pool::put_back`], for one that has to outlive a borrow of the pool —
    /// moved onto a blocking task, say. One never handed back is closed when
    /// dropped.
    pub fn take(&self) -> Result<Database, DbError> {
        self.ensure_schema()?;
        let pooled = self.idle.lock().pop();
        let db = match pooled {
            Some(db) => db,
            None => {
                self.opened.fetch_add(1, Ordering::Relaxed);
                Database::open_existing(&self.path)?
            }
        };
        understood(&db.conn)?;
        Ok(db)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// How many connections this pool has opened.
    pub fn opened(&self) -> usize {
        self.opened.load(Ordering::Relaxed)
    }

    /// Return a connection for the next borrower, or close it.
    ///
    /// One still inside a transaction — a COMMIT that failed, a panic caught
    /// by whoever held it — is closed, which rolls it back: pooled, the next
    /// borrower would inherit its write lock and lose its own writes with it.
    /// The busy timeout is set again, since `without_waiting` lowers it.
    pub fn put_back(&self, db: Database) {
        if !db.conn.is_autocommit() {
            log::warn!("a connection came back inside a transaction; closing it");
            return;
        }
        if let Err(e) = db.conn.busy_timeout(super::connection::BUSY_TIMEOUT) {
            log::warn!("resetting a pooled connection's busy timeout: {e}");
            return;
        }
        let mut idle = self.idle.lock();
        if idle.len() < self.keep {
            idle.push(db);
        }
        // Otherwise it closes here, which is the point of the cap.
    }
}

/// A borrowed connection, returned to the pool when it goes out of scope.
///
/// Derefs to `Database`, so callers reach `.conn` as on an owned connection.
pub struct Handle<'a> {
    db: Option<Database>,
    pool: &'a Pool,
}

impl Deref for Handle<'_> {
    type Target = Database;

    fn deref(&self) -> &Database {
        self.db.as_ref().expect("a handle holds its connection")
    }
}

impl Drop for Handle<'_> {
    fn drop(&mut self) {
        if let Some(db) = self.db.take() {
            self.pool.put_back(db);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pool over an empty directory — nothing has opened this database, which
    /// is the state a one-shot command starts from.
    fn pool() -> (tempfile::TempDir, Pool) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("koan.db");
        (dir, Pool::new(path))
    }

    #[test]
    fn the_first_connection_applies_the_schema() {
        // A one-shot command on a machine that has never run koan reaches the
        // database through here and nowhere else.
        let (_dir, pool) = pool();
        let db = pool.get().unwrap();
        let tracks: i64 = db
            .conn
            .query_row("SELECT count(*) FROM tracks", [], |r| r.get(0))
            .expect("the schema should be there");
        assert_eq!(tracks, 0);
    }

    #[test]
    fn a_connection_comes_back_and_is_reused() {
        let (_dir, pool) = pool();
        {
            let db = pool.get().unwrap();
            db.conn.execute_batch("SELECT 1").unwrap();
        }
        assert_eq!(pool.idle.lock().len(), 1, "returned on drop");
        {
            let _db = pool.get().unwrap();
            assert_eq!(pool.idle.lock().len(), 0, "handed back out");
        }
        assert_eq!(pool.idle.lock().len(), 1);
    }

    #[test]
    fn concurrent_borrowers_get_their_own() {
        let (_dir, pool) = pool();
        let first = pool.get().unwrap();
        let second = pool.get().unwrap();
        first.conn.execute_batch("SELECT 1").unwrap();
        second.conn.execute_batch("SELECT 1").unwrap();
        drop(first);
        drop(second);
        assert_eq!(pool.idle.lock().len(), 2, "both kept for next time");
    }

    #[test]
    fn idle_connections_are_capped() {
        // A burst wider than the cap must not park connections for the rest of
        // the session.
        let (_dir, mut pool) = pool();
        pool.keep = 2;
        let handles: Vec<_> = (0..6).map(|_| pool.get().unwrap()).collect();
        assert_eq!(pool.idle.lock().len(), 0, "all of them are out");
        drop(handles);
        assert_eq!(pool.idle.lock().len(), 2, "the rest closed on return");
    }

    #[test]
    fn a_connection_inside_a_transaction_is_not_pooled() {
        let (_dir, pool) = pool();
        {
            let db = pool.get().unwrap();
            db.conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        }
        assert_eq!(pool.idle.lock().len(), 0, "closed, not kept");
        // The lock went with it: another connection can write.
        let db = pool.get().unwrap();
        db.conn
            .busy_timeout(std::time::Duration::ZERO)
            .and_then(|()| db.conn.execute_batch("BEGIN IMMEDIATE; COMMIT"))
            .expect("the closed connection's write lock was released");
    }

    #[test]
    fn a_pooled_connection_waits_for_the_write_lock_again() {
        let (_dir, pool) = pool();
        {
            let db = pool.get().unwrap();
            db.conn.busy_timeout(std::time::Duration::ZERO).unwrap();
        }
        let db = pool.get().unwrap();
        let ms: i64 = db
            .conn
            .query_row("PRAGMA busy_timeout", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            ms,
            super::super::connection::BUSY_TIMEOUT.as_millis() as i64
        );
    }

    #[test]
    fn a_pooled_connection_sees_what_another_wrote() {
        // WAL readers are per-connection snapshots; a stale one would serve a
        // library that is missing whatever just landed.
        let (_dir, pool) = pool();
        {
            let db = pool.get().unwrap();
            db.conn
                .execute_batch("CREATE TABLE probe (v INTEGER); INSERT INTO probe VALUES (7)")
                .unwrap();
        }
        let db = pool.get().unwrap();
        let v: i64 = db
            .conn
            .query_row("SELECT v FROM probe", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, 7);
    }
}

#[cfg(test)]
mod outdated_tests {
    use super::*;

    /// A connection handed out after another process migrated the database
    /// past this build is refused, pooled or new.
    #[test]
    fn a_database_migrated_past_this_build_is_refused_at_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("koan.db");
        let pool = Pool::new(path.clone());
        drop(pool.get().unwrap());
        let newer = rusqlite::Connection::open(&path).unwrap();
        newer
            .pragma_update(None, "user_version", crate::db::schema::SCHEMA_VERSION + 1)
            .unwrap();
        assert!(matches!(pool.take(), Err(DbError::Outdated(_))), "pooled");
        assert!(matches!(pool.take(), Err(DbError::Outdated(_))), "new");
    }
}
