//! Deciding whether to walk the remote server, and walking it.

use crate::db::connection::Database;
use crate::remote::client::SubsonicClient;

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

/// Take `sync.lock` beside the database for a sync: `Some(None)` where another
/// process has it, or it cannot be had, as on a filesystem without locks.
/// `None` where one process alone can have the database open: in memory, and
/// on iOS and tvOS, which also end an app suspended with a file locked.
fn lock_library(db: &Database) -> Option<Option<std::fs::File>> {
    if cfg!(any(target_os = "ios", target_os = "tvos")) {
        return None;
    }
    let path = db.conn.path().filter(|p| !p.is_empty())?;
    Some(
        try_lock_beside(path.as_ref(), "sync.lock").unwrap_or_else(|e| {
            log::warn!("could not lock the library to sync it: {e}");
            None
        }),
    )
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
/// Another process may be syncing the same database. This one does not wait
/// for it: it syncs by the library's date, and records no version, since
/// neither copy is then known to be exact.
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
    let cancelled = || {
        if running.cancel.load(std::sync::atomic::Ordering::Relaxed) {
            Err(sync::SyncError::Cancelled)
        } else {
            Ok(())
        }
    };
    let _one_at_a_time = SYNCING.lock();
    cancelled()?;
    let lock = lock_library(db);
    let sole = !matches!(lock, Some(None));
    settle_codecs_once(db);

    // A server whose extension list could not be read is asked as if it had
    // said: only one that can tell gives a version to ask since. One that did
    // not answer at all is not, which would only wait on it again, nor is any
    // while another process may be syncing.
    let tells = sole
        && crate::remote::profile::for_sync(client)
            .is_some_and(|p| p.may_offer(crate::remote::profile::CHANGES));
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
            Err(e @ sync::SyncError::Cancelled) => return Err(e),
        }
    } else {
        None
    };
    let library = match changed {
        Some(library) => library,
        None => walk_library(
            db, client, by_version, tells, sole, url, username, progress, &running,
        )?,
    };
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
    // A day's grace: the server may have told of what this has yet to sync.
    let day_ago = crate::clock::unix_secs() - 24 * 60 * 60;
    crate::db::queries::gathered::prune_gathered(&db.conn, day_ago)?;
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

/// Bring this copy of the library to `version`, where the server says its own
/// is. False when it was there already, which asks the server nothing.
///
/// What changed is fetched alone. Where songs did, the rest of a sync follows:
/// favourites and playlists name songs, and a playlist the server fills by
/// rules moves with them.
pub fn follow_library(
    db: &Database,
    client: &SubsonicClient,
    version: &str,
    url: &str,
    username: &str,
) -> Result<bool, crate::remote::sync::SyncError> {
    use crate::remote::sync;
    {
        let running = sync::Running::enter(url, username);
        let _one_at_a_time = SYNCING.lock();
        // Read after waiting: the sync before this one may have brought it.
        let held = sync::library_cursor(db, url);
        if held.as_deref() == Some(version) {
            return Ok(false);
        }
        let lock = lock_library(db);
        if held.is_some()
            && !matches!(lock, Some(None))
            && let Ok(Some(done)) =
                sync::sync_changes(db, client, url, username, &|_| {}, &running.cancel)
            && done.tracks_synced + done.tracks_removed == 0
        {
            return Ok(done.albums_synced + done.artists_synced > 0);
        }
    }
    // Whatever could not be learned or applied above is met again here, and
    // dealt with as in any sync.
    sync_remote(db, client, Walk::IfChanged, url, username, &|_| {}).map(|_| true)
}

/// Walk the server's library, unless `by_version` and it has not moved since
/// the last complete walk. `tells` is false where the server is known not to
/// offer `koanChanges`, and `sole` where another process may be syncing too.
#[allow(clippy::too_many_arguments)]
fn walk_library(
    db: &Database,
    client: &SubsonicClient,
    by_version: bool,
    tells: bool,
    sole: bool,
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
    let library = sync::walk(db, client, url, username, progress, &running.cancel, sole)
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
