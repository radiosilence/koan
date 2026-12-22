//! Deciding whether to walk the remote server, and walking it.

use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::db::connection::Database;
use crate::remote::client::SubsonicClient;
use crate::remote::sync::SyncError;

use super::*;

/// Everything a sync is.
#[derive(Debug, Default)]
pub struct Synced {
    pub library: crate::remote::sync::SyncResult,
    pub favourites: FavouriteSync,
    pub playlists: crate::playlists::PlaylistSync,
    pub history: crate::remote::history::HistorySync,
    pub dsp: crate::remote::dsp_sync::DspSync,
    /// How long each step after the library took.
    pub after: AfterLibrary,
}

/// The steps a sync runs once the library is walked, timed: what the apps
/// show as its last phase. The library's own closing steps are timed in
/// `SyncResult::finishing`.
#[derive(Debug, Default, Clone, Copy)]
pub struct AfterLibrary {
    pub favourites: std::time::Duration,
    pub playlists: std::time::Duration,
    pub history: std::time::Duration,
    pub dsp: std::time::Duration,
}

/// Whether a sync walks the server's library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Walk {
    /// Somebody asked: walk it, whatever the server says.
    Always,
    /// On koan's own account — a server saying something changed, a timer, a
    /// favourite on another device: fetch what changed where the server can
    /// say (`koanChanges`), and elsewhere walk it only if the server's library
    /// has moved since the last complete walk.
    IfChanged,
    /// A listing pulled to refresh it: fetch what changed where the server
    /// says, and walk it wherever that is not learned, since somebody asked
    /// and the date a server gives may not move with its library.
    Refresh,
}

/// Held by a sync for as long as it runs. One at a time: an automatic sync
/// still reconciling favourites when a sync was asked for wrote under it, and
/// each fought the other for the write lock. The second waits for the first,
/// and then has little left to do.
static SYNCING: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

/// Wait for the sync running, if any, to finish, and keep any other from
/// starting until the guard is dropped.
pub(crate) fn hold_syncs() -> parking_lot::MutexGuard<'static, ()> {
    SYNCING.lock()
}

/// How long a sync waits for another process to finish one. Longer than any
/// sync that has only changes to fetch; a walk of a large library may outlast
/// it, and then an automatic sync leaves it to its next trigger and one asked
/// for says why it did not run.
const WAIT: Duration = Duration::from_secs(60);

/// The right to sync the library in a database, held by one process at a
/// time: an exclusive lock on `sync.lock` beside it, as `try_watch_lock` holds
/// `watch.lock`. The app and the CLI share a database, and two walks at once
/// would each write rows fetched before the library moved over the other's.
/// The system drops the lock when the process ends, however it ends.
///
/// `SYNCING` is taken first, so one process never waits for itself.
pub(crate) struct LibraryHold {
    file: Option<File>,
    /// Whether nothing else can be syncing. Not so where the lock could not be
    /// asked for, as on a filesystem without them.
    sole: bool,
}

impl LibraryHold {
    /// Take it, waiting up to `limit` while another process has it.
    pub(crate) fn take(
        db: &Database,
        cancel: &AtomicBool,
        limit: Duration,
    ) -> Result<Self, SyncError> {
        let Some(path) = lock_path(db) else {
            return Ok(Self {
                file: None,
                sole: true,
            });
        };
        let unavailable = |e: std::io::Error| {
            log::warn!("could not lock the library to sync it: {e}");
            Self {
                file: None,
                sole: false,
            }
        };
        let file = match File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)
        {
            Ok(file) => file,
            Err(e) => return Ok(unavailable(e)),
        };
        let deadline = Instant::now() + limit;
        // Tried again rather than blocked on: a blocked thread could be
        // neither cancelled nor timed. Only while another process is syncing.
        loop {
            match file.try_lock() {
                Ok(()) => {
                    return Ok(Self {
                        file: Some(file),
                        sole: true,
                    });
                }
                Err(std::fs::TryLockError::Error(e)) => return Ok(unavailable(e)),
                Err(std::fs::TryLockError::WouldBlock) => {}
            }
            if cancel.load(Ordering::Relaxed) {
                return Err(SyncError::Cancelled);
            }
            if Instant::now() >= deadline {
                return Err(SyncError::Busy);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Leave word that a walk of `url` finished, for a sync waiting its turn.
    fn note_walk(&self, url: &str) {
        let Some(mut file) = self.file.as_ref() else {
            return;
        };
        let noted = file
            .set_len(0)
            .and_then(|()| file.seek(SeekFrom::Start(0)))
            .and_then(|_| write!(file, "{}\n{url}", uuid::Uuid::now_v7()));
        if let Err(e) = noted {
            log::debug!("could not note the walk: {e}");
        }
    }
}

/// `None` where one process alone can have the database open: in memory, and
/// on iOS and tvOS, which also end an app suspended with a file locked.
fn lock_path(db: &Database) -> Option<PathBuf> {
    if cfg!(any(target_os = "ios", target_os = "tvos")) {
        return None;
    }
    let path = db.conn.path().filter(|p| !p.is_empty())?;
    Some(Path::new(path).with_file_name("sync.lock"))
}

/// The last walk [`LibraryHold::note_walk`] left word of.
fn last_walk(db: &Database) -> Option<String> {
    std::fs::read_to_string(lock_path(db)?).ok()
}

/// Settle the codecs an earlier build left (`queries::settle_codecs`), once
/// per library: a marker beside the database records that it ran. A database
/// without a file, as in tests, is settled every time.
fn settle_codecs_once(db: &Database) {
    let marker = db
        .conn
        .path()
        .filter(|p| !p.is_empty())
        .map(|p| std::path::PathBuf::from(format!("{p}-codecs-settled")));
    if marker.as_ref().is_some_and(|m| m.exists()) {
        return;
    }
    match crate::db::queries::settle_codecs(&db.conn) {
        Ok(n) => {
            if n > 0 {
                log::info!("{n} albums given the codec their tracks are in");
            }
            if let Some(marker) = marker
                && let Err(e) = std::fs::write(&marker, "")
            {
                log::warn!("failed to record that codecs were settled: {e}");
            }
        }
        Err(e) => log::warn!("failed to settle codecs: {e}"),
    }
}

/// Pull the library, then reconcile favourites and playlists.
///
/// One function because there are four callers — the app, the CLI, the GraphQL
/// job and koan's own auto-sync — and each must sync the same things.
///
/// The library comes first: favourites and playlists both name tracks by the
/// server's ids, and neither can find a track the library has not seen yet.
/// Walking it is most of a sync's cost — fifty thousand tracks written for
/// every walk — so `Walk::IfChanged` asks the server first: a koan server for
/// what changed (`sync_changes`), any other for the library's version. That is
/// read before the walk, so a change landing mid-walk leaves it newer than
/// what is recorded, and the next sync walks again. Favourites and playlists
/// are a request or two each, and are reconciled every time.
///
/// One process syncs a library at a time (`LibraryHold`). Another waits for it,
/// for up to `WAIT` and then gives up with `SyncError::Busy`.
///
/// Signing out, or in as another account, stops it with
/// `SyncError::Cancelled`, whether it is running or still waiting for the
/// one before it: see `remote::sync::cancel`.
pub fn sync_remote(
    db: &Database,
    client: &SubsonicClient,
    walk: Walk,
    url: &str,
    username: &str,
    progress: &(dyn Fn(crate::remote::sync::SyncProgress) + Sync),
) -> Result<Synced, crate::remote::sync::SyncError> {
    use crate::remote::sync;
    let running = sync::Running::enter(url, username);
    let walked_before = last_walk(db);
    let cancelled = || {
        if running.cancel.load(std::sync::atomic::Ordering::Relaxed) {
            Err(sync::SyncError::Cancelled)
        } else {
            Ok(())
        }
    };
    let _one_at_a_time = SYNCING.lock();
    cancelled()?;
    let hold = LibraryHold::take(db, &running.cancel, WAIT)?;
    // A walk that ended while this sync waited is the one asked for: what is
    // left is what changed since.
    let walked = last_walk(db);
    let walk = if walk == Walk::Always
        && walked != walked_before
        && walked.is_some_and(|w| w.lines().nth(1) == Some(url))
    {
        Walk::Refresh
    } else {
        walk
    };
    settle_codecs_once(db);

    // A server that has not said is asked as if it had: only one that can
    // tell gives a version to ask since. A copy another process may be writing
    // to is of no version, so it is synced as from a server that cannot.
    let tells = hold.sole
        && crate::remote::profile::for_auth(client.auth())
            .is_none_or(|p| p.may_offer(crate::remote::profile::CHANGES));
    // Whether to go by the version `getIndexes` gives: not once the server
    // has been asked what changed and only a walk will do, and never for a
    // pull, which walks unless it learns what changed.
    let mut by_version = matches!(walk, Walk::IfChanged);
    let changed = if walk != Walk::Always && tells && sync::library_cursor(db, url).is_some() {
        match sync::sync_changes(db, client, url, username, progress, &running.cancel) {
            Ok(changed) => {
                by_version = false;
                changed
            }
            // Asked for something it could not answer just now: as for a
            // server that cannot.
            Err(sync::SyncError::Subsonic(e)) => {
                log::warn!("could not read what changed in the library: {e}");
                None
            }
            // Rolled back, and kept from stopping every later sync there too.
            Err(sync::SyncError::Db(e)) => {
                log::warn!("could not apply what changed in the library: {e}");
                by_version = false;
                None
            }
            Err(e @ (SyncError::Cancelled | SyncError::Busy)) => return Err(e),
        }
    } else {
        None
    };
    let walks = changed.is_none();
    let library = match changed {
        Some(library) => library,
        None => walk_library(
            db, client, by_version, tells, url, username, progress, &running,
        )?,
    };
    if walks && library.tracks_synced > 0 && sync::library_cursor(db, url).is_some() {
        hold.note_walk(url);
    }
    cancelled()?;
    // The apps show all of these as the sync's last phase, so each is timed:
    // a slow finish in the log says which step it was.
    let step = std::time::Instant::now();
    let favourites =
        reconcile_favourites(db, client).map_err(crate::db::connection::DbError::from)?;
    let favourites_took = step.elapsed();
    cancelled()?;
    let step = std::time::Instant::now();
    let playlists = crate::playlists::reconcile_playlists(db, client, url, username);
    let playlists_took = step.elapsed();
    cancelled()?;
    let step = std::time::Instant::now();
    let history = crate::remote::history::reconcile(db, client, url, username);
    let history_took = step.elapsed();
    cancelled()?;
    // The cover preload wakes before the EQ's round trips, not after them.
    crate::remote::covers::synced();
    crate::artist_info::wake();
    let step = std::time::Instant::now();
    let dsp = crate::remote::dsp_sync::reconcile(db, client, url);
    let after = AfterLibrary {
        favourites: favourites_took,
        playlists: playlists_took,
        history: history_took,
        dsp: step.elapsed(),
    };
    log::info!(
        "sync after the library: favourites {:?}, playlists {:?}, history {:?}, EQ {:?}",
        after.favourites,
        after.playlists,
        after.history,
        after.dsp
    );
    Ok(Synced {
        library,
        favourites,
        playlists,
        history,
        dsp,
        after,
    })
}

/// Walk the server's library, unless `by_version` and it has not moved since
/// the last complete walk. `tells` is false where the server is
/// known not to offer `koanChanges`.
#[allow(clippy::too_many_arguments)]
fn walk_library(
    db: &Database,
    client: &SubsonicClient,
    by_version: bool,
    tells: bool,
    url: &str,
    username: &str,
    progress: &(dyn Fn(crate::remote::sync::SyncProgress) + Sync),
    running: &crate::remote::sync::Running,
) -> Result<crate::remote::sync::SyncResult, crate::remote::sync::SyncError> {
    use crate::remote::sync;
    let walked = sync::library_version(db, url);
    let modified = client.library_modified(walked);
    crate::remote::refusal::observe(client.auth(), &modified);
    let version = modified
        .inspect_err(|e| log::debug!("library version unavailable: {e}"))
        .ok()
        .flatten();
    if by_version && version.is_some() && version == walked {
        log::info!("library unchanged on the server; not walked");
        let now = crate::clock::unix_secs();
        sync::update_last_sync(db, url, username, now)?;
        return Ok(sync::SyncResult::default());
    }
    // Worth asking only of a server that answered the last request.
    let before = if tells && version.is_some() {
        client
            .koan_changes(None)
            .inspect_err(|e| log::debug!("library changes unavailable: {e}"))
            .ok()
    } else {
        None
    };
    let library = sync::sync_library(db, client, url, username, progress, &running.cancel)
        .inspect_err(|e| {
            if let sync::SyncError::Subsonic(e) = e {
                crate::remote::refusal::observe_error(client.auth(), e);
            }
        })?;
    if library.is_complete()
        && let Some(version) = version
    {
        sync::set_library_version(db, url, username, version)?;
        if library.metadata_failed == 0
            && let Some(before) = before
        {
            sync::record_exact_walk(db, client, url, &before.version);
        }
    }
    Ok(library)
}
