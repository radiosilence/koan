//! The library as a release left it, kept while the desktop app runs builds
//! from main.
//!
//! A build from main may migrate the library past what the latest release
//! understands, and nothing migrates it back. So a copy is made as the app
//! moves to a build from main, and put back when it returns to a release and
//! the library has been migrated since. Where it has not, the release reads
//! the library as it is and nothing is put back.
//!
//! The command line, the terminal UI and a server may share the library, so
//! it is replaced only while no other process has it open, held against any
//! that would open it, and inside one transaction. The library it replaces
//! is kept beside the copy.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};

use super::connection::{Database, DbError, configure};

#[derive(Debug, thiserror::Error)]
pub enum PutBackError {
    #[error(
        "no copy of the library was kept from a release, so an earlier version may not be able to open it"
    )]
    NoCopy,
    #[error(
        "the library has to be put back as it was, and another kōan has it open. Quit the terminal UI, the command line and any kōan server on this computer, and go back again"
    )]
    InUse,
    #[error("the library could not be put back: {0}")]
    Db(#[from] DbError),
}

impl From<rusqlite::Error> for PutBackError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.into())
    }
}

/// How long another process is given to let go of the library.
const WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// Where a library's copies are kept.
pub struct ReleaseCopy {
    library: PathBuf,
    /// As a release left it.
    copy: PathBuf,
    /// As a build from main left it, replaced by the copy.
    replaced: PathBuf,
}

impl ReleaseCopy {
    /// The copies of `library`, in `dir`.
    pub fn new(library: &Path, dir: &Path) -> Self {
        Self {
            library: library.into(),
            copy: dir.join("library-release.db"),
            replaced: dir.join("library-main.db"),
        }
    }

    /// Copies the library, replacing an earlier copy. Other connections may
    /// go on using it.
    pub fn keep(&self) -> Result<(), DbError> {
        if !self.library.exists() {
            self.forget();
            return Ok(());
        }
        let db = Database::open_existing(&self.library)?;
        copy_into(&db.conn, &self.copy)
    }

    /// Deletes the copy: a release that has opened the library since has no
    /// use for it, and by the next move to main it would be out of date.
    pub fn forget(&self) {
        if self.copy.exists()
            && let Err(e) = std::fs::remove_file(&self.copy)
        {
            log::warn!("the library's copy could not be removed: {e}");
        }
    }

    /// Whether the library has been migrated since it was copied.
    fn migrated(&self) -> Result<bool, PutBackError> {
        if !self.copy.exists() {
            return Err(PutBackError::NoCopy);
        }
        let copy = Connection::open_with_flags(&self.copy, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let library = Connection::open_with_flags(&self.library, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        library.busy_timeout(WAIT)?;
        Ok(versions(&copy)? != versions(&library)?)
    }

    /// Whether this version reads the library as it is, migrating it if it is
    /// older.
    pub fn readable(&self) -> Result<bool, PutBackError> {
        if !self.library.exists() {
            return Ok(true);
        }
        let library = Connection::open_with_flags(&self.library, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        library.busy_timeout(WAIT)?;
        let (library, accounts) = versions(&library)?;
        Ok(library <= super::schema::SCHEMA_VERSION && accounts <= koan_auth::schema::VERSION)
    }

    /// Whether `put_back` has what it needs, asked while the app still has
    /// the library open.
    pub fn check(&self) -> Result<(), PutBackError> {
        self.migrated().map(drop)
    }

    /// Puts the copy back if the library has been migrated since, with this
    /// process holding no connection to it. `true` if it was.
    pub fn put_back(&self) -> Result<bool, PutBackError> {
        if !self.migrated()? {
            return Ok(false);
        }
        let copy = Connection::open_with_flags(&self.copy, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let mut library = Connection::open(&self.library)?;
        configure(&library)?;
        hold(&library)?;
        copy_into(&library, &self.replaced)?;
        let covers = Covers::read(&library)?;
        {
            let backup = rusqlite::backup::Backup::new(&copy, &mut library)?;
            // Every page in one step is one transaction, which an
            // interruption rolls back.
            match backup.step(-1)? {
                rusqlite::backup::StepResult::Done => {}
                _ => return Err(PutBackError::InUse),
            }
        }
        // The library is put back by now, so going back goes on without it.
        if let Err(e) = covers.evict(&library) {
            log::warn!("covers kept for the library replaced may show: {e}");
        }
        Ok(true)
    }
}

/// The records a library holds that a cover may be kept for under its row id.
/// The copy hands the same ids out again to other records, so whoever keeps
/// covers by them is told to forget these.
struct Covers {
    records: Vec<(String, i64)>,
    /// The last eviction announced, which the copy's own count is behind.
    announced: i64,
}

impl Covers {
    fn read(library: &Connection) -> rusqlite::Result<Self> {
        let records = library
            .prepare("SELECT 'album', id FROM albums UNION ALL SELECT 'artist', id FROM artists")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Self {
            records,
            announced: Self::announced(library)?,
        })
    }

    fn announced(library: &Connection) -> rusqlite::Result<i64> {
        library.query_row(
            "SELECT COALESCE(MAX(seq), 0) FROM sqlite_sequence WHERE name = 'art_evictions'",
            [],
            |r| r.get(0),
        )
    }

    fn evict(&self, library: &Connection) -> rusqlite::Result<()> {
        let tx = library.unchecked_transaction()?;
        let after = self.announced.max(Self::announced(&tx)?);
        {
            let mut evict =
                tx.prepare("INSERT INTO art_evictions (seq, kind, id) VALUES (?1, ?2, ?3)")?;
            for (seq, (kind, id)) in (after + 1..).zip(&self.records) {
                evict.execute(rusqlite::params![seq, kind, id])?;
            }
        }
        tx.commit()
    }
}

/// Takes the library for this connection alone until it closes. Leaving WAL
/// needs every other connection gone, idle ones included, which a lock taken
/// within WAL would not notice.
fn hold(library: &Connection) -> Result<(), PutBackError> {
    library.busy_timeout(WAIT)?;
    let alone = || -> rusqlite::Result<String> {
        library.query_row("PRAGMA locking_mode = EXCLUSIVE", [], |_| Ok(()))?;
        let mode = library.query_row("PRAGMA journal_mode = DELETE", [], |r| r.get(0))?;
        // In this locking mode the lock a write takes is kept.
        library.execute_batch("BEGIN EXCLUSIVE; COMMIT")?;
        Ok(mode)
    };
    match alone() {
        Ok(mode) if mode == "delete" => Ok(()),
        Ok(_) => Err(PutBackError::InUse),
        Err(rusqlite::Error::SqliteFailure(e, _))
            if matches!(
                e.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            ) =>
        {
            Err(PutBackError::InUse)
        }
        Err(e) => Err(e.into()),
    }
}

/// The versions an older build may refuse: the library's, and that of the
/// account tables in it.
fn versions(conn: &Connection) -> rusqlite::Result<(i64, i64)> {
    let library = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    Ok((library, koan_auth::schema::version(conn)?))
}

/// The database `conn` is open on, whole, at `to`. It holds the accounts'
/// secrets as the library does, so only its owner may read it.
fn copy_into(conn: &Connection, to: &Path) -> Result<(), DbError> {
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let part = to.with_extension("db.part");
    let _ = std::fs::remove_file(&part);
    let mut made = std::fs::OpenOptions::new();
    made.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        made.mode(0o600);
    }
    // SQLite writes into a file that is there and empty.
    let file = made.open(&part)?;
    let done = (|| {
        conn.execute("VACUUM INTO ?1", [part.to_string_lossy()])?;
        file.sync_all()?;
        std::fs::rename(&part, to)?;
        Ok(())
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::schema::SCHEMA_VERSION;

    struct Library {
        _dir: tempfile::TempDir,
        path: PathBuf,
        copies: ReleaseCopy,
    }

    impl Library {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("koan.db");
            Database::open(&path).unwrap();
            let copies = ReleaseCopy::new(&path, &dir.path().join("state"));
            let library = Self {
                _dir: dir,
                path,
                copies,
            };
            library.add("from a release");
            library
        }

        fn add(&self, artist: &str) {
            let db = Database::open_existing(&self.path).unwrap();
            db.conn
                .execute("INSERT INTO artists (name) VALUES (?1)", [artist])
                .unwrap();
        }

        /// As a build from main with a newer schema leaves it.
        fn migrate(&self) {
            let db = Database::open_existing(&self.path).unwrap();
            db.conn.execute_batch("CREATE TABLE from_main (x)").unwrap();
            db.conn
                .pragma_update(None, "user_version", SCHEMA_VERSION + 1)
                .unwrap();
        }

        fn artists(path: &Path) -> Vec<String> {
            let db = Database::open_existing(path).unwrap();
            let mut rows = db
                .conn
                .prepare("SELECT name FROM artists ORDER BY id")
                .unwrap();
            let names = rows.query_map([], |r| r.get(0)).unwrap();
            names.map(Result::unwrap).collect()
        }
    }

    #[test]
    fn a_library_not_migrated_since_is_left_as_it_is() {
        let library = Library::new();
        library.copies.keep().unwrap();
        library.add("from main");
        // Nothing is replaced, so another process having it open is no matter.
        let _open = Database::open(&library.path).unwrap();
        assert!(!library.copies.put_back().unwrap());
        assert_eq!(
            Library::artists(&library.path),
            ["from a release", "from main"]
        );
    }

    #[test]
    fn a_migrated_library_is_put_back_and_the_one_replaced_kept() {
        let library = Library::new();
        library.copies.keep().unwrap();
        library.add("from main");
        library.migrate();
        assert!(
            Database::open(&library.path).is_err(),
            "a release refuses it"
        );

        library.copies.check().unwrap();
        assert!(library.copies.put_back().unwrap());

        Database::open(&library.path).expect("a release opens it");
        assert_eq!(Library::artists(&library.path), ["from a release"]);
        assert_eq!(
            Library::artists(&library.copies.replaced),
            ["from a release", "from main"]
        );
    }

    /// Covers are kept by row id, which the copy hands out again: every mark
    /// a cache can hold, none included, is told of the replaced records.
    #[test]
    fn covers_of_the_library_replaced_are_forgotten() {
        let library = Library::new();
        library.copies.keep().unwrap();
        library.add("from main");
        library.add("deleted on main");
        let db = Database::open_existing(&library.path).unwrap();
        db.conn
            .execute("DELETE FROM artists WHERE name = 'deleted on main'", [])
            .unwrap();
        let id: i64 = db
            .conn
            .query_row("SELECT id FROM artists WHERE name = 'from main'", [], |r| {
                r.get(0)
            })
            .unwrap();
        drop(db);
        library.migrate();
        assert!(library.copies.put_back().unwrap());
        let db = Database::open(&library.path).unwrap();
        for mark in [0, 1] {
            let gone = crate::db::queries::art_evictions_since(&db.conn, mark).unwrap();
            assert!(
                gone.purge || gone.named.contains(&("artist".into(), id)),
                "{mark}: {gone:?}"
            );
        }
    }

    #[test]
    fn a_version_reads_what_it_or_an_older_one_left() {
        let library = Library::new();
        assert!(library.copies.readable().unwrap());
        library.migrate();
        assert!(!library.copies.readable().unwrap());
    }

    #[test]
    fn newer_account_tables_alone_put_it_back() {
        let library = Library::new();
        library.copies.keep().unwrap();
        let db = Database::open_existing(&library.path).unwrap();
        db.conn
            .execute("UPDATE koan_auth_schema SET version = version + 1", [])
            .unwrap();
        drop(db);
        assert!(library.copies.put_back().unwrap());
        Database::open(&library.path).expect("a release opens it");
    }

    #[test]
    fn a_library_open_elsewhere_is_not_replaced() {
        let library = Library::new();
        library.copies.keep().unwrap();
        library.migrate();
        // Open and idle, as a server or the terminal UI between queries is.
        let open = Database::open_existing(&library.path).unwrap();
        assert!(matches!(
            library.copies.put_back(),
            Err(PutBackError::InUse)
        ));
        let version: i64 = open
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION + 1);
        drop(open);
        assert!(library.copies.put_back().unwrap());
    }

    #[test]
    fn without_a_copy_it_refuses() {
        let library = Library::new();
        assert!(matches!(library.copies.check(), Err(PutBackError::NoCopy)));
        library.migrate();
        assert!(matches!(
            library.copies.put_back(),
            Err(PutBackError::NoCopy)
        ));
        library.copies.keep().unwrap();
        library.copies.forget();
        assert!(matches!(library.copies.check(), Err(PutBackError::NoCopy)));
    }

    #[cfg(unix)]
    #[test]
    fn only_its_owner_reads_the_copy() {
        use std::os::unix::fs::PermissionsExt as _;
        let library = Library::new();
        library.copies.keep().unwrap();
        let mode = std::fs::metadata(&library.copies.copy)
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
