use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use crate::db::connection::Database;
use crate::db::queries::{self, TrackMeta};
use crate::remote::client::{
    SubsonicAlbum, SubsonicAlbumFull, SubsonicArtist, SubsonicClient, SubsonicError, SubsonicSong,
};

use rusqlite::params;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SyncError {
    #[error("subsonic error: {0}")]
    Subsonic(#[from] super::client::SubsonicError),
    #[error("db error: {0}")]
    Db(#[from] crate::db::connection::DbError),
    /// Stopped by [`cancel`]: the device signed out of the server, or in to
    /// another. What was written stays; nothing is recorded as synced.
    #[error("the sync was cancelled")]
    Cancelled,
}

/// A server and an account on it, as syncs are told apart: by address
/// without a trailing slash, and by username without ASCII case, as servers
/// and `helpers::same_account` compare them.
pub(crate) type Account = (String, String);

fn account(url: &str, username: &str) -> Account {
    (
        url.trim_end_matches('/').to_owned(),
        username.to_ascii_lowercase(),
    )
}

/// The syncs running or waiting to run, by the account each is of.
static RUNNING: parking_lot::Mutex<Vec<(Account, Arc<AtomicBool>)>> =
    parking_lot::Mutex::new(Vec::new());

/// Accounts left by [`cancel`] and not signed in to again: a sync of one that
/// starts afterwards, from a client made before, stops at once.
static LEFT: parking_lot::Mutex<Vec<Account>> = parking_lot::Mutex::new(Vec::new());

/// A sync's place in [`RUNNING`], held for as long as it runs.
pub(crate) struct Running {
    pub(crate) cancel: Arc<AtomicBool>,
}

impl Running {
    pub(crate) fn enter(url: &str, username: &str) -> Self {
        let of = account(url, username);
        let left = LEFT.lock().contains(&of);
        if left {
            log::warn!(
                "not syncing {} as {}: this device left it and has not signed in again",
                of.0,
                of.1
            );
        }
        let cancel = Arc::new(AtomicBool::new(left));
        RUNNING.lock().push((of, cancel.clone()));
        Self { cancel }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        RUNNING
            .lock()
            .retain(|(_, cancel)| !Arc::ptr_eq(cancel, &self.cancel));
    }
}

/// Stop every sync of `username` at `url`, running or waiting for its turn,
/// and any that starts until [`resume`] is called for it. Each stops at its
/// next page or step and returns [`SyncError::Cancelled`].
pub fn cancel(url: &str, username: &str) {
    let of = account(url, username);
    {
        let mut left = LEFT.lock();
        if !left.contains(&of) {
            left.push(of.clone());
        }
    }
    for (_, cancel) in RUNNING.lock().iter().filter(|(running, _)| *running == of) {
        cancel.store(true, Ordering::Relaxed);
    }
}

/// Let syncs of `username` at `url` run again: it is being signed in to.
pub fn resume(url: &str, username: &str) {
    let of = account(url, username);
    LEFT.lock().retain(|left| *left != of);
}

/// The accounts left, as they are now: to put back with [`restore_left`]
/// when the sign-in or sign-out that changed them is not kept after all.
pub(crate) fn left_now() -> Vec<Account> {
    LEFT.lock().clone()
}

pub(crate) fn restore_left(left: Vec<Account>) {
    *LEFT.lock() = left;
}

/// What a walk reports its progress to, and reads to know it should stop.
#[derive(Clone, Copy)]
struct Watch<'a> {
    progress: &'a (dyn Fn(SyncProgress) + Sync),
    cancel: &'a AtomicBool,
    claim: &'a Claim,
}

/// A walk's hold on its server's row, kept in `library_cursor` while
/// `library_version` is empty, where nothing reads it as a version.
///
/// `SYNCING` keeps one process to a sync at a time, and the CLI and the app
/// can each run one over the same database. Two walks written into each other
/// may leave the rows one fetched before the library moved over the rows the
/// other fetched after, so neither may say the copy is of any version. Each
/// takes the claim when it starts and checks it with every write: finding
/// another's there, or a version another recorded, it leaves the row with
/// neither, which the other finds in its turn.
#[derive(Debug, Clone)]
pub struct Claim {
    url: String,
    token: String,
}

impl Claim {
    fn take(
        db: &Database,
        url: &str,
        username: &str,
    ) -> Result<Self, crate::db::connection::DbError> {
        let claim = Self {
            url: url.to_owned(),
            token: format!("walk:{}", uuid::Uuid::now_v7()),
        };
        db.conn.execute(
            "INSERT INTO remote_servers (url, username, library_cursor)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(url) DO UPDATE SET library_version = NULL, library_cursor = ?3",
            params![url, username, claim.token],
        )?;
        Ok(claim)
    }

    /// Before a write, in its transaction: if another sync has been here,
    /// the copy is of no version, whichever of them ends last.
    fn check(&self, db: &Database) -> Result<(), crate::db::connection::DbError> {
        db.conn.execute(
            "UPDATE remote_servers SET library_version = NULL, library_cursor = NULL
              WHERE url = ?1 AND library_cursor IS NOT ?2",
            params![self.url, self.token],
        )?;
        Ok(())
    }

    /// Give the claim up for what the walk left: the library as of `version`,
    /// and exactly as of `cursor` if there is one. Whether it was still held.
    fn settle(
        &self,
        db: &Database,
        version: i64,
        cursor: Option<&str>,
    ) -> Result<bool, crate::db::connection::DbError> {
        let settled = db.conn.execute(
            "UPDATE remote_servers SET library_version = ?3, library_cursor = ?4
              WHERE url = ?1 AND library_cursor = ?2",
            params![self.url, self.token, version, cursor],
        )?;
        Ok(settled > 0)
    }
}

fn check(cancel: &AtomicBool) -> Result<(), SyncError> {
    if cancel.load(Ordering::Relaxed) {
        Err(SyncError::Cancelled)
    } else {
        Ok(())
    }
}

#[derive(Debug, Default)]
pub struct SyncResult {
    pub artists_synced: usize,
    pub albums_synced: usize,
    pub tracks_synced: usize,
    /// Albums whose details could not be fetched. Non-zero leaves the
    /// library's version unrecorded, so the next sync walks it again.
    pub albums_failed: usize,
    /// Pages of songs that could not be fetched, on the bulk path. Counts
    /// against completeness the same way.
    pub pages_failed: usize,
    /// Tracks the server listed that could not be written. Counts against
    /// completeness the same way.
    pub tracks_failed: usize,
    /// Albums and artists whose own details could not be written. The walk
    /// is still complete, but its copy is not an exact one, so no version is
    /// recorded for `koanChanges` to be asked since: the server would never
    /// send them again.
    pub metadata_failed: usize,
    /// Tracks removed because the server no longer has them.
    pub tracks_removed: usize,
    /// The walk's hold on the server's row, for [`record_walk`].
    pub claim: Option<Claim>,
    /// How long the finishing steps took, for the log and for measuring.
    pub finishing: Finishing,
}

/// The steps after the walk: asking about albums the listing left out,
/// removing what the server deleted, and the planner's statistics.
#[derive(Debug, Default, Clone, Copy)]
pub struct Finishing {
    pub confirm: std::time::Duration,
    pub vanished: std::time::Duration,
    pub optimize: std::time::Duration,
}

impl SyncResult {
    /// Whether the run covered everything it set out to.
    pub fn is_complete(&self) -> bool {
        self.albums_failed == 0 && self.pages_failed == 0 && self.tracks_failed == 0
    }
}

/// Get the last sync timestamp for a remote server, if any.
pub fn get_last_sync(
    db: &Database,
    url: &str,
) -> Result<Option<i64>, crate::db::connection::DbError> {
    let result = db.conn.query_row(
        "SELECT last_sync FROM remote_servers WHERE url = ?1",
        params![url],
        |row| row.get::<_, Option<i64>>(0),
    );
    match result {
        Ok(ts) => Ok(ts),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// The library version, as the server gave it, that the last complete walk
/// was of. See `helpers::sync_remote`.
pub fn library_version(db: &Database, url: &str) -> Option<i64> {
    db.conn
        .query_row(
            "SELECT library_version FROM remote_servers WHERE url = ?1",
            params![url],
            |row| row.get::<_, Option<i64>>(0),
        )
        .ok()
        .flatten()
}

/// Record that the library as of `version` has been walked in full.
pub fn set_library_version(
    db: &Database,
    url: &str,
    username: &str,
    version: i64,
) -> Result<(), crate::db::connection::DbError> {
    db.conn.execute(
        "INSERT INTO remote_servers (url, username, library_version)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(url) DO UPDATE SET library_version = ?3",
        params![url, username, version],
    )?;
    Ok(())
}

/// The version of a koan server's library this copy is an exact one of, to
/// ask for what changed since. None once `library_version` is cleared, which
/// is how everything that needs the library walked again says so.
pub fn library_cursor(db: &Database, url: &str) -> Option<String> {
    db.conn
        .query_row(
            "SELECT library_cursor FROM remote_servers
              WHERE url = ?1 AND library_version IS NOT NULL",
            params![url],
            |row| row.get::<_, Option<String>>(0),
        )
        .ok()
        .flatten()
}

fn set_library_cursor(db: &Database, url: &str, cursor: &str) -> rusqlite::Result<()> {
    db.conn.execute(
        "UPDATE remote_servers SET library_cursor = ?2 WHERE url = ?1",
        params![url, cursor],
    )?;
    Ok(())
}

/// Update (or insert) the last sync timestamp for a remote server.
pub fn update_last_sync(
    db: &Database,
    url: &str,
    username: &str,
    timestamp: i64,
) -> Result<(), crate::db::connection::DbError> {
    db.conn.execute(
        "INSERT INTO remote_servers (url, username, last_sync)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(url) DO UPDATE SET last_sync = ?3",
        params![url, username, timestamp],
    )?;
    Ok(())
}

/// Bring this copy of a koan server's library up to date with what changed
/// since the last sync, without walking it. `None` when that cannot be done,
/// or cannot be shown to have worked, and the library has to be walked: no
/// version is held to ask about, the server does not know it, or this copy
/// would not come out holding as many songs as the server.
///
/// The whole answer lands in one transaction with the version it brings the
/// copy to. Interrupted at any point, nothing has changed and the next sync
/// asks the same question; asked twice, the second finds nothing to do.
///
/// Albums are written before removals are made, so a song the server gave a
/// new id takes the row of the old one, with its favourites, playlist places,
/// history and download, as in a walk.
pub fn sync_changes(
    db: &Database,
    client: &SubsonicClient,
    server_url: &str,
    username: &str,
    progress: &(dyn Fn(SyncProgress) + Sync),
    cancel: &AtomicBool,
) -> Result<Option<SyncResult>, SyncError> {
    use crate::db::connection::DbError;
    let Some(since) = library_cursor(db, server_url) else {
        return Ok(None);
    };
    let started = crate::clock::unix_secs();
    let changes = client.koan_changes(Some(&since));
    crate::remote::refusal::observe(client.auth(), &changes);
    let changes = changes?;
    check(cancel)?;
    if changes.full {
        log::info!("the server cannot say what changed since the last sync; walking its library");
        return Ok(None);
    }
    // An empty library is far likelier to be a server fault than the truth,
    // and a walk removes nothing on the strength of one either.
    if changes.songs == 0 {
        log::warn!("the server says it has no songs; not removing any on its word");
        return Ok(None);
    }

    let mut result = SyncResult::default();
    let tx = queries::write_transaction(&db.conn).map_err(DbError::from)?;
    // Another process may have started a walk, or finished a sync, since the
    // question was asked. What changed since then is not what changed since
    // the copy now here.
    if library_cursor(db, server_url).as_ref() != Some(&since) {
        log::info!("the library was synced elsewhere meanwhile; walking it instead");
        return Ok(None);
    }
    let gone: Vec<String> = changes.removed.into_iter().map(|r| r.id).collect();
    let mut live = queries::remote_entry_ids(&db.conn).map_err(DbError::from)?;
    let held: HashSet<&String> = gone.iter().filter(|id| live.contains(*id)).collect();
    result.tracks_removed = held.len();
    for id in &gone {
        live.remove(id);
    }
    // Every id the server has, before any song is written: one held already
    // is an entry of its own, never an old id of the song being written.
    live.extend(
        changes
            .album
            .iter()
            .flat_map(|a| a.song.iter().map(|s| s.id.clone())),
    );
    write_albums_within(db, client, &changes.album, &mut result, &mut live)?;
    // Before anything is removed: a song that was not written under its new id
    // has not taken its old row over, and removing the old id would delete it.
    if result.tracks_failed > 0 {
        log::warn!(
            "{} changed songs were not written; walking the library instead",
            result.tracks_failed
        );
        return Ok(None);
    }
    result.albums_synced = changes.album.len();
    progress(SyncProgress {
        phase: SyncPhase::Tracks,
        done: result.tracks_synced as u64,
        total: Some(result.tracks_synced as u64),
    });
    let downloads = if gone.is_empty() {
        Vec::new()
    } else {
        still_open(db)?;
        queries::remove_named_remote(&db.conn, &gone, &live)?
    };
    let (enriched, failed) = enrich_artists(db, &changes.artist)?;
    result.artists_synced = enriched;
    result.metadata_failed += failed;
    if result.metadata_failed > 0 {
        log::warn!(
            "details of {} changed albums and artists were not written; \
             walking the library instead",
            result.metadata_failed
        );
        return Ok(None);
    }
    if !changes.album.is_empty() {
        still_open(db)?;
        queries::fill_album_dates(&db.conn).map_err(DbError::from)?;
    }

    let holds = queries::remote_entry_ids(&db.conn)
        .map_err(DbError::from)?
        .len() as u64;
    if holds != changes.songs {
        log::warn!(
            "this copy would hold {holds} songs to the server's {}; walking the library instead",
            changes.songs,
        );
        return Ok(None);
    }
    check(cancel)?;
    still_open(db)?;
    set_library_cursor(db, server_url, &changes.version).map_err(DbError::from)?;
    // The date this copy is now as of, for a sync that has only that to go by.
    if let Some(modified) = changes.last_modified {
        still_open(db)?;
        set_library_version(db, server_url, username, modified)?;
    }
    still_open(db)?;
    update_last_sync(db, server_url, username, started)?;
    tx.commit().map_err(DbError::from)?;

    // Only once the rows naming them are gone for good.
    queries::delete_downloads(&downloads);
    if result.albums_synced + result.artists_synced + result.tracks_removed > 0 {
        queries::library_written();
    }
    log::info!(
        "library brought up to date: {} albums, {} tracks, {} removed",
        result.albums_synced,
        result.tracks_synced,
        result.tracks_removed,
    );
    Ok(Some(result))
}

/// Record what the complete walk just finished left: the library as of
/// `version`, the date `getIndexes` gave ahead of it, and, if it is an exact
/// copy of what the server had at `before`, asked for ahead of it too, that
/// version, so the next sync can ask what changed since. Nothing if another
/// sync wrote into this one: see [`Claim`].
pub fn record_walk(
    db: &Database,
    client: &SubsonicClient,
    walked: &SyncResult,
    version: i64,
    before: Option<&str>,
) -> Result<(), crate::db::connection::DbError> {
    let Some(claim) = &walked.claim else {
        return Ok(());
    };
    let exact = before.filter(|before| walked.metadata_failed == 0 && is_exact(db, client, before));
    if !claim.settle(db, version, exact)? {
        log::info!("another sync ran during the walk; the next one walks the library again");
    }
    Ok(())
}

/// Whether this copy holds the library as the server had it at `before`.
///
/// A walk pages by offset, so a song deleted under it hides another that
/// nothing will name again, and is caught by the server having moved; any
/// other shortfall, by this copy not holding as many songs. The next sync
/// then walks again, or goes by `getIndexes`.
fn is_exact(db: &Database, client: &SubsonicClient, before: &str) -> bool {
    let now = match client.koan_changes(Some(before)) {
        Ok(now) => now,
        Err(e) => {
            log::debug!("could not check the walk against the server: {e}");
            return false;
        }
    };
    let holds = match queries::remote_entry_ids(&db.conn) {
        Ok(ids) => ids.len() as u64,
        Err(e) => {
            log::warn!("could not count what the walk left: {e}");
            return false;
        }
    };
    let exact = !now.full && now.version == before && holds == now.songs;
    if !exact {
        log::info!(
            "the library moved during the walk, or came out at {holds} songs to the server's {}; \
             the next sync goes by its date",
            now.songs
        );
    }
    exact
}

/// Which part of a sync is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncPhase {
    /// Paging through the server's album list.
    Albums,
    /// Fetching and writing tracks. The long part.
    Tracks,
    /// Recording artist metadata.
    Artists,
    /// Relinking, recording the watermark, optimising the database.
    Finishing,
}

/// How far a sync has got. `done` and `total` count albums in the `Albums`
/// phase and tracks in the `Tracks` phase; `total` is `None` where the server
/// gives no way to know it in advance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncProgress {
    pub phase: SyncPhase,
    pub done: u64,
    pub total: Option<u64>,
}

/// Albums and songs per list request. 500 is the most `getAlbumList2` allows.
const PAGE_SIZE: u32 = 500;

/// Song pages in flight at once during a sync. Each is a 500-song query, far
/// heavier for the server than the single records [`super::lanes::LANES`]
/// counts; four hides most of a mobile link's latency without asking much of
/// the server.
const FETCH_LANES: usize = 4;

/// Attempts at one song page before it counts as failed.
const PAGE_ATTEMPTS: u32 = 3;

/// Pull the Navidrome/Subsonic library into the local DB.
///
/// The album list is always walked in `alphabeticalByName` order: it is the one
/// ordering stable under concurrent server-side inserts, so an offset walk can
/// never skip an album that was added between two pages.
///
/// Then it pages through every song with an empty `search3` query — about a
/// hundred requests for fifty thousand tracks — and joins them to the album
/// list. Fetching each album on its own costs one round trip per album, which
/// on a phone is minutes; a server that does not answer an empty query gets
/// that walk instead. Listing everything is what lets a sync see a track the
/// server deleted from an album, or a file it gave a new id.
///
/// Whether to walk at all is the caller's: see `helpers::sync_remote`, which
/// asks the server whether its library moved first.
///
/// `last_sync` only advances when everything was fetched.
///
/// Deduplication happens in `upsert_track`, which merges a server's copy of a
/// track onto the local row for it instead of creating a duplicate.
///
/// `cancel` is read between pages and between the steps after them; set, the
/// walk stops there with [`SyncError::Cancelled`].
pub fn sync_library(
    db: &Database,
    client: &SubsonicClient,
    server_url: &str,
    username: &str,
    progress: &(dyn Fn(SyncProgress) + Sync),
    cancel: &AtomicBool,
) -> Result<SyncResult, SyncError> {
    let mut result = SyncResult::default();
    log::info!("syncing the library from {server_url}");

    let sync_start = crate::clock::unix_secs();

    let albums = list_albums(client, progress, cancel)?;

    // A walk stopped part way leaves a copy of no version of the server's
    // library: one entry can hold another's row until the other is reached.
    // Nothing is to be built on it, so what it was a copy of is forgotten
    // before the first page is written.
    let claim = Claim::take(db, server_url, username)?;

    let expected: u64 = albums
        .iter()
        .filter_map(|a| a.song_count)
        .map(|n| n.max(0) as u64)
        .sum();

    let mut song_ids: HashSet<String> = HashSet::new();
    let mut total = (expected > 0).then_some(expected);
    if total.is_none() {
        total = client.song_count().ok().flatten();
    }
    let walked = !albums.is_empty()
        && sync_all_songs(
            db,
            client,
            &albums,
            total,
            &mut result,
            &mut song_ids,
            &Watch {
                progress,
                cancel,
                claim: &claim,
            },
        )?;
    if !walked {
        let all: Vec<&SubsonicAlbum> = albums.iter().collect();
        sync_by_album(
            db,
            client,
            &all,
            total,
            &mut result,
            &mut song_ids,
            &Watch {
                progress,
                cancel,
                claim: &claim,
            },
        )?;
    }

    check(cancel)?;
    // Artist rows are created by track upserts, which carry no MusicBrainz id
    // or sort name. Applied last, because the rows do not exist until their
    // tracks have been written.
    let artists = client.get_artists()?;
    result.artists_synced = artists.len();
    progress(SyncProgress {
        phase: SyncPhase::Artists,
        done: 0,
        total: Some(artists.len() as u64),
    });
    write_artists(db, &claim, &artists, &mut result);

    check(cancel)?;
    progress(SyncProgress {
        phase: SyncPhase::Finishing,
        done: 0,
        total: None,
    });

    // Albums this library holds that the listing left out are asked about,
    // a few at a time; see `confirm_missing_albums`. One the server still answers for
    // means the album listing came up short — an album deleted mid-walk shifts
    // the next page — and the songs of an album nobody listed were never
    // fetched, so nothing can be concluded about its tracks this time.
    let mut live_albums: std::collections::HashSet<String> =
        albums.iter().map(|a| a.id.clone()).collect();
    let step = std::time::Instant::now();
    if result.is_complete() && !live_albums.is_empty() {
        confirm_missing_albums(db, client, &mut live_albums, cancel);
    }
    result.finishing.confirm = step.elapsed();
    check(cancel)?;
    let albums_short = live_albums.len() > albums.len();

    // What the server deleted or renumbered: an album gone from the list, or a
    // track gone from an album. An empty listing is far likelier to be a server
    // fault than an empty library, and would unlink every file. So is one
    // shorter than the count the server gave: a track deleted mid-walk shifts a
    // later page by one, and the track it pushes out of view is not gone.
    let listed_everything = !albums_short && total.is_none_or(|n| song_ids.len() as u64 >= n);
    let live_tracks =
        (result.is_complete() && !song_ids.is_empty() && listed_everything).then_some(&song_ids);
    let step = std::time::Instant::now();
    if result.is_complete() && !live_albums.is_empty() {
        claim.check(db)?;
        match queries::remove_vanished_remote(&db.conn, live_tracks, Some(&live_albums)) {
            Ok(0) => {}
            Ok(n) => {
                result.tracks_removed = n;
                log::info!("{n} tracks the server no longer has; removed");
            }
            Err(e) => log::warn!("failed to remove tracks the server deleted: {e}"),
        }
        // Again after: a sync that ended between the two may have recorded a
        // version this listing is older than.
        claim.check(db)?;
    }

    result.finishing.vanished = step.elapsed();

    // An album first written from a song alone — one added to the server
    // after the listing was read — had no date, and a later sync leaves its
    // unchanged tracks alone.
    match queries::fill_album_dates(&db.conn) {
        Ok(0) => {}
        Ok(n) => log::info!("{n} undated albums dated from their tracks"),
        Err(e) => log::warn!("failed to date undated albums: {e}"),
    }

    if result.is_complete() {
        update_last_sync(db, server_url, username, sync_start)?;
    } else {
        log::warn!(
            "{} album(s) and {} page(s) failed to fetch and {} track(s) failed to write — the next sync walks the library again",
            result.albums_failed,
            result.pages_failed,
            result.tracks_failed,
        );
    }

    log::info!(
        "sync complete: {} artists, {} albums, {} tracks, {} albums and {} tracks failed",
        result.artists_synced,
        result.albums_synced,
        result.tracks_synced,
        result.albums_failed,
        result.tracks_failed,
    );

    let step = std::time::Instant::now();
    db.optimize();
    result.claim = Some(claim);
    result.finishing.optimize = step.elapsed();
    log::info!(
        "sync finishing: missing albums confirmed in {:?}, deletions in {:?}, statistics in {:?}",
        result.finishing.confirm,
        result.finishing.vanished,
        result.finishing.optimize,
    );

    Ok(result)
}

/// Ask the server about each album this library holds that the listing left
/// out, keeping any it still answers for. The listing is an offset walk: an
/// album deleted from an earlier page mid-walk shifts the next page by one, and
/// the album pushed off the boundary is missing from the list without being
/// gone. Only "not found" confirms a deletion; any other failure keeps it.
fn confirm_missing_albums(
    db: &Database,
    client: &SubsonicClient,
    live: &mut HashSet<String>,
    cancel: &AtomicBool,
) {
    let held: Vec<String> = db
        .conn
        .prepare(
            "SELECT DISTINCT al.remote_id FROM albums al JOIN tracks t ON t.album_id = al.id
              WHERE al.remote_id IS NOT NULL AND t.path IS NULL AND t.remote_id IS NOT NULL",
        )
        .and_then(|mut stmt| {
            stmt.query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()
        })
        .unwrap_or_default();
    let missing: Vec<String> = held.into_iter().filter(|id| !live.contains(id)).collect();
    if missing.is_empty() {
        return;
    }
    // Each answer is a round trip, so several are asked at once, in the
    // lanes one server gets: a server that deleted a few hundred records
    // answers in a few seconds rather than a few hundred round trips.
    let kept = still_held(&missing, cancel, |id| client.get_album(id).map(|_| ()));
    live.extend(kept);
}

/// Which of `missing` the server still answers for, asking about each in
/// lanes. Only "not found" confirms a deletion: any other failure keeps the
/// album, and so does one left unasked because the sync was cancelled.
fn still_held(
    missing: &[String],
    cancel: &AtomicBool,
    get_album: impl Fn(&str) -> Result<(), SubsonicError> + Sync,
) -> Vec<String> {
    let answers = super::lanes::in_lanes(missing, cancel, |id| get_album(id));
    missing
        .iter()
        .zip(answers)
        .filter_map(|(id, answer)| match answer {
            Some(Err(SubsonicError::Api { code: 70, .. })) => None,
            Some(Ok(())) => {
                log::info!("album {id} was missing from the listing but still exists");
                Some(id.clone())
            }
            Some(Err(e)) => {
                log::warn!("could not confirm album {id} was deleted ({e}); keeping it");
                Some(id.clone())
            }
            None => Some(id.clone()),
        })
        .collect()
}

/// Every album on the server, once each.
fn list_albums(
    client: &SubsonicClient,
    progress: &(dyn Fn(SyncProgress) + Sync),
    cancel: &AtomicBool,
) -> Result<Vec<SubsonicAlbum>, SyncError> {
    let mut albums = Vec::new();
    // Guards against an album appearing on two pages when the server-side list
    // shifts under the offset walk.
    let mut seen: HashSet<String> = HashSet::new();
    let mut offset = 0u32;
    loop {
        check(cancel)?;
        let page = client.get_album_list("alphabeticalByName", PAGE_SIZE, offset)?;
        let count = page.len() as u32;
        offset += count;
        albums.extend(page.into_iter().filter(|a| seen.insert(a.id.clone())));
        progress(SyncProgress {
            phase: SyncPhase::Albums,
            done: albums.len() as u64,
            total: None,
        });
        if count < PAGE_SIZE {
            return Ok(albums);
        }
    }
}

/// Page through every song with an empty `search3` query, joined to the album
/// list, one transaction per page.
///
/// Returns `false`, having written nothing, when the server does not list
/// songs that way — older servers answer an empty query with nothing, or with
/// an error. The caller then walks the albums one at a time.
fn sync_all_songs(
    db: &Database,
    client: &SubsonicClient,
    albums: &[SubsonicAlbum],
    total: Option<u64>,
    result: &mut SyncResult,
    song_ids: &mut HashSet<String>,
    watch: &Watch,
) -> Result<bool, SyncError> {
    let Watch {
        progress,
        cancel,
        claim,
    } = *watch;
    check(cancel)?;
    let first = match client.all_songs_page(PAGE_SIZE, 0) {
        Ok(songs) if !songs.is_empty() => songs,
        Ok(_) => {
            log::info!("server lists no songs for an empty search; syncing album by album");
            return Ok(false);
        }
        Err(e) => {
            log::info!("server refused an empty search ({e}); syncing album by album");
            return Ok(false);
        }
    };

    let by_id: HashMap<&str, &SubsonicAlbum> = albums.iter().map(|a| (a.id.as_str(), a)).collect();
    let mut albums_seen: HashSet<String> = HashSet::new();
    let mut write = |songs: Vec<SubsonicSong>,
                     result: &mut SyncResult,
                     song_ids: &mut HashSet<String>|
     -> Result<(), SyncError> {
        check(cancel)?;
        let batch = group_by_album(songs, &by_id);
        albums_seen.extend(batch.iter().map(|a| a.id.clone()));
        write_albums(db, client, claim, &batch, result, song_ids)?;
        progress(SyncProgress {
            phase: SyncPhase::Tracks,
            done: song_ids.len() as u64,
            total,
        });
        Ok(())
    };

    let short = (first.len() as u32) < PAGE_SIZE;
    write(first, result, song_ids)?;

    if !short {
        // Pages are fetched on a few lanes and written here, in whatever order
        // they arrive — each is a whole transaction on its own, and the
        // database has one writer however many are fetching. The lanes are
        // threads rather than rayon tasks because they spend their time
        // waiting on the network, not the CPU.
        let next = AtomicU32::new(PAGE_SIZE);
        // The offset of the first page that came back short. Nothing past it
        // is worth asking for.
        let end = AtomicU32::new(u32::MAX);
        let (tx, rx) = std::sync::mpsc::sync_channel(FETCH_LANES);
        let failed = std::thread::scope(|scope| -> Result<usize, SyncError> {
            for _ in 0..FETCH_LANES {
                let tx = tx.clone();
                let (next, end) = (&next, &end);
                scope.spawn(move || {
                    loop {
                        let offset = next.fetch_add(PAGE_SIZE, Ordering::Relaxed);
                        if offset >= end.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
                            return;
                        }
                        let page = fetch_page(client, offset);
                        // A page that failed after its retries ends the walk
                        // too: the server is likely gone, and asking on for
                        // ever would never finish. The run is then incomplete
                        // and the next sync walks it again.
                        if page
                            .as_ref()
                            .map_or(true, |songs| (songs.len() as u32) < PAGE_SIZE)
                        {
                            end.fetch_min(offset, Ordering::Relaxed);
                        }
                        if tx.send((offset, page)).is_err() {
                            return;
                        }
                    }
                });
            }
            drop(tx);

            let mut failed = 0;
            for (offset, page) in rx {
                match page {
                    Ok(songs) => write(songs, result, song_ids)?,
                    Err(e) => {
                        log::warn!("failed to fetch songs from offset {offset}: {e}");
                        failed += 1;
                    }
                }
            }
            Ok(failed)
        })?;
        result.pages_failed += failed;
    }

    result.albums_synced += albums_seen.len();
    Ok(true)
}

/// One page of songs, retried a couple of times: a failed page is a hole in
/// the library until the next sync, so it is worth a second ask.
fn fetch_page(
    client: &SubsonicClient,
    offset: u32,
) -> Result<Vec<SubsonicSong>, super::client::SubsonicError> {
    let mut attempt = 1;
    loop {
        match client.all_songs_page(PAGE_SIZE, offset) {
            Ok(songs) => return Ok(songs),
            Err(e) if attempt >= PAGE_ATTEMPTS => return Err(e),
            Err(e) => {
                log::debug!("songs from offset {offset}, attempt {attempt}: {e}");
                std::thread::sleep(std::time::Duration::from_millis(250 * attempt as u64));
                attempt += 1;
            }
        }
    }
}

/// A page of songs as the albums they belong to, each carrying the metadata
/// the album list gave for it.
///
/// A song whose album is not in the list — added after the list was read — is
/// written under what the song itself says about its album.
fn group_by_album(
    songs: Vec<SubsonicSong>,
    albums: &HashMap<&str, &SubsonicAlbum>,
) -> Vec<SubsonicAlbumFull> {
    let mut grouped: Vec<SubsonicAlbumFull> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for song in songs {
        let Some(album_id) = song.album_id.clone() else {
            log::warn!("song {} has no album id; skipped", song.id);
            continue;
        };
        let i = *index.entry(album_id.clone()).or_insert_with(|| {
            grouped.push(match albums.get(album_id.as_str()) {
                Some(album) => SubsonicAlbumFull {
                    id: album.id.clone(),
                    name: album.name.clone(),
                    artist: album.artist.clone(),
                    artist_id: album.artist_id.clone(),
                    year: album.year,
                    genre: album.genre.clone(),
                    song_count: album.song_count,
                    created: album.created.clone(),
                    music_brainz_id: album.music_brainz_id.clone(),
                    sort_name: album.sort_name.clone(),
                    record_labels: album.record_labels.clone(),
                    release_types: album.release_types.clone(),
                    original_release_date: album.original_release_date.clone(),
                    song: Vec::new(),
                },
                None => SubsonicAlbumFull {
                    id: album_id,
                    name: song.album.clone().unwrap_or_default(),
                    artist: song.artist.clone(),
                    artist_id: song.artist_id.clone(),
                    year: song.year,
                    genre: song.genre.clone(),
                    song_count: None,
                    created: None,
                    music_brainz_id: None,
                    sort_name: None,
                    record_labels: Vec::new(),
                    release_types: Vec::new(),
                    original_release_date: None,
                    song: Vec::new(),
                },
            });
            grouped.len() - 1
        });
        grouped[i].song.push(song);
    }
    grouped
}

/// Albums to write per transaction on the per-album path. Small enough that
/// progress moves often, large enough that the fetches overlap.
const ALBUM_BATCH: usize = 100;

/// Fetch each album on its own and write them a batch at a time, for a server
/// that cannot list songs in bulk.
fn sync_by_album(
    db: &Database,
    client: &SubsonicClient,
    albums: &[&SubsonicAlbum],
    total: Option<u64>,
    result: &mut SyncResult,
    song_ids: &mut HashSet<String>,
    watch: &Watch,
) -> Result<(), SyncError> {
    let Watch {
        progress,
        cancel,
        claim,
    } = *watch;
    for batch in albums.chunks(ALBUM_BATCH) {
        check(cancel)?;
        let failures = AtomicUsize::new(0);
        // In the lanes one server gets, not the shared pool a library scan
        // uses: these wait on the network.
        let fetched: Vec<SubsonicAlbumFull> =
            super::lanes::in_lanes(batch, cancel, |album| client.get_album(&album.id))
                .into_iter()
                .zip(batch)
                .filter_map(|(answer, album)| match answer? {
                    Ok(full) => Some(full),
                    Err(e) => {
                        log::warn!("failed to fetch album {}: {}", album.id, e);
                        failures.fetch_add(1, Ordering::Relaxed);
                        None
                    }
                })
                .collect();
        result.albums_failed += failures.into_inner();
        result.albums_synced += fetched.len();

        write_albums(db, client, claim, &fetched, result, song_ids)?;
        progress(SyncProgress {
            phase: SyncPhase::Tracks,
            done: song_ids.len() as u64,
            total,
        });
        log::info!(
            "synced {} albums ({} tracks) so far...",
            result.albums_synced,
            result.tracks_synced
        );
    }
    Ok(())
}

/// Record what the server knows about each artist.
///
/// Best-effort: a library that synced its tracks fine should not fail because
/// one artist row could not be updated.
fn write_artists(
    db: &Database,
    claim: &Claim,
    artists: &[SubsonicArtist],
    result: &mut SyncResult,
) {
    let written = || -> Result<(usize, usize), crate::db::connection::DbError> {
        let tx = queries::write_transaction(&db.conn)?;
        claim.check(db)?;
        let enriched = enrich_artists(db, artists)?;
        tx.commit()?;
        Ok(enriched)
    };
    let (enriched, failed) = match written() {
        Ok(written) => written,
        Err(e) => {
            log::warn!("failed to record artist metadata: {e}");
            result.artists_synced = 0;
            result.metadata_failed += artists.len();
            return;
        }
    };
    if enriched > 0 {
        queries::library_written();
    }
    result.artists_synced = enriched;
    result.metadata_failed += failed;
    log::info!("recorded metadata for {enriched} artists");
}

/// That the transaction the caller began is still open. An error SQLite
/// cannot undo a statement for, a full disk or a failed read among them, ends
/// the whole of it, and whatever is written next lands on its own: so asked
/// before each write that follows one whose error was not returned.
fn still_open(db: &Database) -> Result<(), crate::db::connection::DbError> {
    if db.conn.is_autocommit() {
        return Err(crate::db::connection::DbError::TransactionLost);
    }
    Ok(())
}

/// [`write_artists`], in the caller's transaction. How many were recorded,
/// and how many could not be. Fails only when the transaction is lost.
fn enrich_artists(
    db: &Database,
    artists: &[SubsonicArtist],
) -> Result<(usize, usize), crate::db::connection::DbError> {
    let mut enriched = 0;
    for artist in artists {
        still_open(db)?;
        match queries::enrich_remote_artist(
            &db.conn,
            &artist.id,
            artist.music_brainz_id.as_deref(),
            artist.sort_name.as_deref(),
        ) {
            Ok(()) => enriched += 1,
            Err(e) => log::warn!(
                "failed to record artist metadata for {}: {}",
                artist.name,
                e
            ),
        }
    }
    still_open(db)?;
    Ok((enriched, artists.len() - enriched))
}

/// Write one batch of fetched albums in a single transaction.
fn write_albums(
    db: &Database,
    client: &SubsonicClient,
    claim: &Claim,
    albums: &[SubsonicAlbumFull],
    result: &mut SyncResult,
    song_ids: &mut HashSet<String>,
) -> Result<(), SyncError> {
    use crate::db::connection::DbError;
    let tx = queries::write_transaction(&db.conn).map_err(DbError::from)?;
    claim.check(db)?;
    write_albums_within(db, client, albums, result, song_ids)?;
    tx.commit().map_err(DbError::from)?;
    queries::library_written();

    Ok(())
}

/// [`write_albums`], in the caller's transaction. What could not be
/// written is counted in `result`; fails only when the transaction is lost,
/// with nothing written after it.
fn write_albums_within(
    db: &Database,
    client: &SubsonicClient,
    albums: &[SubsonicAlbumFull],
    result: &mut SyncResult,
    song_ids: &mut HashSet<String>,
) -> Result<(), crate::db::connection::DbError> {
    for album in albums {
        let artist_name = album.artist.as_deref().unwrap_or("Unknown Artist");
        let release_types =
            crate::helpers::release_types(album.release_types.iter().map(String::as_str));
        let original_date = album.original_release_date.as_ref().and_then(|d| d.text());

        for song in &album.song {
            still_open(db)?;
            song_ids.insert(song.id.clone());
            let meta = TrackMeta {
                title: song.title.clone(),
                artist: song
                    .artist
                    .clone()
                    .unwrap_or_else(|| artist_name.to_string()),
                album_artist: album.artist.clone(),
                album: album.name.clone(),
                date: album.year.map(|y| y.to_string()),
                disc: song.disc_number,
                disc_total: None,
                track_number: song.track,
                genre: song.genre.clone().or_else(|| album.genre.clone()),
                label: None,
                release_types: release_types.clone(),
                original_date: original_date.clone(),
                duration_ms: song.duration.map(|d| d * 1000),
                codec: song.codec.clone().or_else(|| song.suffix.clone()),
                // OpenSubsonic servers report these; a plain Subsonic one
                // leaves them out and the track keeps no quality figures.
                //
                // Zero means "not applicable", not "zero" — Navidrome reports
                // bitDepth 0 for every lossy file. Storing it would render an
                // MP3 as 0-bit, which is worse than saying nothing.
                sample_rate: positive(song.sampling_rate),
                bit_depth: positive(song.bit_depth),
                channels: positive(song.channel_count),
                bitrate: song.bit_rate,
                size_bytes: None,
                mtime: None,
                path: None,
                server_path: song.path.clone(),
                source: "remote".to_string(),
                remote_id: Some(song.id.clone()),
                remote_url: Some(client.stream_url_template(&song.id)),
                album_remote_id: Some(album.id.clone()),
                artist_remote_id: album.artist_id.clone(),
                mbid: song.music_brainz_id.clone(),
                album_mbid: album.music_brainz_id.clone(),
                album_added_at: album.created.clone(),
                credits: song.credits(),
            };

            match queries::upsert_synced_track(&db.conn, &meta, song_ids) {
                Ok(_) => result.tracks_synced += 1,
                Err(e) => {
                    result.tracks_failed += 1;
                    log::warn!("failed to insert remote track {}: {}", song.title, e);
                }
            }
        }

        // The album row is created through its tracks, so it only ever sees
        // what a file's tags say. Track totals, the label and the MusicBrainz
        // id belong to the release, and came back in the same response.
        still_open(db)?;
        if let Err(e) = queries::enrich_remote_album(
            &db.conn,
            &album.id,
            album.music_brainz_id.as_deref(),
            album.sort_name.as_deref(),
            album.song_count,
            album
                .record_labels
                .iter()
                .map(|l| l.name.as_str())
                .find(|l| !l.is_empty()),
        ) {
            result.metadata_failed += 1;
            log::warn!("failed to record album metadata for {}: {}", album.name, e);
        }
    }
    still_open(db)
}

/// Treat a non-positive figure as absent. None of sample rate, bit depth or
/// channel count has a meaningful zero.
fn positive(value: Option<i32>) -> Option<i32> {
    value.filter(|v| *v > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// More albums than lanes: each is asked once, "not found" confirms a
    /// deletion, and every other answer keeps the album.
    #[test]
    fn missing_albums_are_confirmed_in_lanes_and_kept_unless_not_found() {
        let missing: Vec<String> = (0..12).map(|i| format!("al-{i}")).collect();
        let asked = std::sync::Mutex::new(Vec::new());
        let kept = still_held(&missing, &AtomicBool::new(false), |id| {
            asked.lock().unwrap().push(id.to_owned());
            let n: usize = id[3..].parse().unwrap();
            match n % 3 {
                0 => Err(SubsonicError::Api {
                    code: 70,
                    message: "not found".into(),
                }),
                1 => Ok(()),
                _ => Err(SubsonicError::BadResponse),
            }
        });
        let mut asked = asked.into_inner().unwrap();
        asked.sort();
        let mut all = missing.clone();
        all.sort();
        assert_eq!(asked, all, "each asked once");
        let expected: Vec<String> = (0..12)
            .filter(|n| n % 3 != 0)
            .map(|n| format!("al-{n}"))
            .collect();
        assert_eq!(kept, expected, "in the order held");
    }

    /// A cancel mid-flight asks nothing more, and nothing unasked counts as
    /// deleted.
    #[test]
    fn a_cancelled_confirmation_keeps_what_it_did_not_ask() {
        let missing: Vec<String> = (0..40).map(|i| format!("al-{i}")).collect();
        let cancel = AtomicBool::new(false);
        let asked = std::sync::atomic::AtomicUsize::new(0);
        let kept = still_held(&missing, &cancel, |_| {
            asked.fetch_add(1, Ordering::SeqCst);
            cancel.store(true, Ordering::SeqCst);
            Err(SubsonicError::Api {
                code: 70,
                message: "not found".into(),
            })
        });
        let asked = asked.into_inner();
        assert!(asked < missing.len(), "asked all {asked} after the cancel");
        assert_eq!(kept.len(), missing.len() - asked, "the unasked are kept");
    }

    // --- Sync → DB integration tests ---

    use crate::db::connection::Database;
    use crate::db::queries;
    use std::sync::{Arc, Mutex};

    fn test_db() -> (Database, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("sync_test.db")).unwrap();
        (db, dir)
    }

    /// Build a TrackMeta matching how sync_library constructs them from SubsonicSong data.
    fn remote_track_meta(remote_id: &str, title: &str, artist: &str, album: &str) -> TrackMeta {
        TrackMeta {
            title: title.into(),
            artist: artist.into(),
            album_artist: Some(artist.into()),
            album: album.into(),
            date: Some("2024".into()),
            disc: Some(1),
            disc_total: None,
            track_number: Some(1),
            genre: Some("Electronic".into()),
            label: None,
            release_types: None,
            original_date: None,
            duration_ms: Some(240_000),
            codec: Some("FLAC".into()),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            channels: Some(2),
            bitrate: Some(1000),
            size_bytes: None,
            mtime: None,
            path: None,
            server_path: None,
            source: "remote".into(),
            remote_id: Some(remote_id.into()),
            remote_url: Some(format!("https://example.com/stream?id={}", remote_id)),
            album_remote_id: Some(format!("album-of-{remote_id}")),
            artist_remote_id: Some(format!("artist-of-{remote_id}")),
            mbid: Some(format!("mbid-of-{remote_id}")),
            album_mbid: None,
            album_added_at: None,
            credits: Default::default(),
        }
    }

    /// Navidrome reports bitDepth 0 for every lossy file. Keeping it would
    /// render an MP3 as 0-bit; absent is the honest answer.
    #[test]
    fn a_zero_quality_figure_is_treated_as_absent() {
        assert_eq!(positive(Some(0)), None);
        assert_eq!(positive(Some(16)), Some(16));
        assert_eq!(positive(None), None);
    }

    /// Albums as a server's `getAlbum` sends them, written as a sync writes
    /// them, each with one song.
    fn write_server_albums(db: &Database, albums: &[serde_json::Value]) {
        let client = SubsonicClient::new("http://localhost:4533", "u", "p");
        let albums: Vec<SubsonicAlbumFull> = albums
            .iter()
            .map(|a| serde_json::from_value(a.clone()).unwrap())
            .collect();
        let mut result = SyncResult::default();
        let claim = Claim::take(db, "http://localhost", "u").unwrap();
        write_albums(
            db,
            &client,
            &claim,
            &albums,
            &mut result,
            &mut HashSet::new(),
        )
        .unwrap();
        assert_eq!(result.tracks_failed, 0);
    }

    fn server_album(id: &str, name: &str, dates: serde_json::Value) -> serde_json::Value {
        let mut album = serde_json::json!({
            "id": id,
            "name": name,
            "artist": "Pink Floyd",
            "artistId": "ar-floyd",
            "song": [{"id": format!("s-{id}"), "title": format!("{name} 1"), "albumId": id,
                      "track": 1, "suffix": "flac"}],
        });
        album
            .as_object_mut()
            .unwrap()
            .extend(dates.as_object().unwrap().clone());
        album
    }

    fn album_dates(db: &Database) -> Vec<(String, Option<String>)> {
        let artist: i64 = db
            .conn
            .query_row(
                "SELECT id FROM artists WHERE name = 'Pink Floyd'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        queries::albums_for_artist(&db.conn, artist)
            .unwrap()
            .into_iter()
            .map(|a| (a.title, a.date))
            .collect()
    }

    /// An album is dated by its original release where the server names it,
    /// by its year otherwise, and an artist's records come in that order.
    #[test]
    fn a_synced_album_is_dated_by_its_original_release() {
        let (db, _dir) = test_db();
        write_server_albums(
            &db,
            &[
                // A reissue: released 2016, first released 1971.
                server_album(
                    "al-meddle",
                    "Meddle",
                    serde_json::json!({"year": 2016,
                        "originalReleaseDate": {"year": 1971, "month": 10, "day": 30}}),
                ),
                // Only an original date.
                server_album(
                    "al-piper",
                    "Piper",
                    serde_json::json!({"originalReleaseDate": {"year": 1967}}),
                ),
                // Only a release date, given in full.
                server_album(
                    "al-wall",
                    "The Wall",
                    serde_json::json!({"year": 1979,
                        "releaseDate": {"year": 1979, "month": 11, "day": 30}}),
                ),
                server_album(
                    "al-ahm",
                    "Atom Heart Mother",
                    serde_json::json!({"year": 1970}),
                ),
            ],
        );
        assert_eq!(
            album_dates(&db),
            vec![
                ("Piper".into(), Some("1967".into())),
                ("Atom Heart Mother".into(), Some("1970".into())),
                ("Meddle".into(), Some("1971-10-30".into())),
                ("The Wall".into(), Some("1979".into())),
            ]
        );
    }

    /// A song whose album the listing lacked — one added to the server
    /// mid-sync — is written without a date. The next sync's listing names
    /// the year, and the album found by the server's id takes it.
    #[test]
    fn an_album_first_written_without_a_year_takes_the_next_syncs() {
        let (db, _dir) = test_db();
        write_server_albums(
            &db,
            &[server_album("al-wall", "The Wall", serde_json::json!({}))],
        );
        assert_eq!(album_dates(&db), vec![("The Wall".into(), None)]);

        write_server_albums(
            &db,
            &[server_album(
                "al-wall",
                "The Wall",
                serde_json::json!({"year": 1979}),
            )],
        );
        assert_eq!(
            album_dates(&db),
            vec![("The Wall".into(), Some("1979".into()))]
        );
    }

    fn album_codec(db: &Database, title: &str) -> Option<String> {
        db.conn
            .query_row("SELECT codec FROM albums WHERE title = ?1", [title], |r| {
                r.get(0)
            })
            .unwrap()
    }

    fn songs_in(id: &str, suffixes: &[&str]) -> serde_json::Value {
        let songs: Vec<_> = suffixes
            .iter()
            .enumerate()
            .map(|(i, suffix)| {
                serde_json::json!({"id": format!("s-{i}"), "title": format!("Track {i}"),
                                   "albumId": id, "track": i + 1, "suffix": suffix})
            })
            .collect();
        serde_json::json!({
            "id": id,
            "name": "Calling The Vultures",
            "artist": "Enduser",
            "artistId": "ar-enduser",
            "song": songs,
        })
    }

    /// The server's files replaced in another format: the tracks are found
    /// by the server's album id, and the album takes their new codec too.
    #[test]
    fn an_album_replaced_in_another_format_takes_its_tracks_codec() {
        let (db, _dir) = test_db();
        write_server_albums(&db, &[songs_in("al-vultures", &["mp3", "mp3"])]);
        assert_eq!(
            album_codec(&db, "Calling The Vultures").as_deref(),
            Some("MP3")
        );

        write_server_albums(&db, &[songs_in("al-vultures", &["flac", "flac"])]);
        assert_eq!(
            album_codec(&db, "Calling The Vultures").as_deref(),
            Some("FLAC")
        );
    }

    /// A library an earlier build left with codecs spelt as the server spelt
    /// them, and an album in its old format, is put right without its tracks
    /// changing; a codec counts as one however it was spelt.
    #[test]
    fn codecs_an_earlier_build_left_are_settled() {
        let (db, _dir) = test_db();
        write_server_albums(
            &db,
            &[songs_in(
                "al-vultures",
                &["flac", "flac", "flac", "flac", "mp3", "mp3", "mp3"],
            )],
        );
        for sql in [
            "UPDATE albums SET codec = 'mp3'",
            "UPDATE remote_entries SET codec = LOWER(codec)",
            "UPDATE tracks SET codec = LOWER(codec)",
            "UPDATE tracks SET codec = 'FLAC' WHERE title IN ('Track 0', 'Track 1')",
        ] {
            db.conn.execute(sql, []).unwrap();
        }
        assert_eq!(queries::settle_codecs(&db.conn).unwrap(), 1);
        assert_eq!(
            album_codec(&db, "Calling The Vultures").as_deref(),
            Some("FLAC")
        );
        let misspelt: i64 = db
            .conn
            .query_row(
                "SELECT (SELECT COUNT(*) FROM tracks WHERE codec NOT IN ('FLAC', 'MP3'))
                      + (SELECT COUNT(*) FROM remote_entries WHERE codec NOT IN ('FLAC', 'MP3'))",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(misspelt, 0);
        assert_eq!(queries::settle_codecs(&db.conn).unwrap(), 0);
    }

    /// A library an earlier build left with an undated album whose tracks are
    /// dated is filled without the tracks changing.
    #[test]
    fn an_undated_album_with_dated_tracks_is_filled() {
        let (db, _dir) = test_db();
        write_server_albums(
            &db,
            &[
                server_album("al-wall", "The Wall", serde_json::json!({"year": 1979})),
                server_album(
                    "al-meddle",
                    "Meddle",
                    serde_json::json!({"year": 2016,
                        "originalReleaseDate": {"year": 1971, "month": 10, "day": 30}}),
                ),
            ],
        );
        db.conn
            .execute("UPDATE albums SET date = NULL", [])
            .unwrap();
        assert_eq!(queries::fill_album_dates(&db.conn).unwrap(), 2);
        assert_eq!(
            album_dates(&db),
            vec![
                ("Meddle".into(), Some("1971-10-30".into())),
                ("The Wall".into(), Some("1979".into())),
            ]
        );
        assert_eq!(queries::fill_album_dates(&db.conn).unwrap(), 0);
    }

    /// The album row is created through its tracks, so it only ever sees what
    /// a file's tags say. Track totals, the label and the MusicBrainz id are
    /// properties of the release and arrive in the same response.
    #[test]
    fn album_metadata_from_the_server_is_recorded() {
        let (db, _dir) = test_db();

        let meta = remote_track_meta("remote-300", "Anguish", "Sleep", "Volume One");
        queries::upsert_track(&db.conn, &meta).unwrap();

        queries::enrich_remote_album(
            &db.conn,
            "album-of-remote-300",
            Some("mb-album-1"),
            Some("volume one"),
            Some(6),
            Some("Off The Disk"),
        )
        .unwrap();

        let row: (Option<String>, Option<String>, Option<i32>, Option<String>) = db
            .conn
            .query_row(
                "SELECT mbid, sort_name, total_tracks, label FROM albums WHERE title = 'Volume One'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(row.0.as_deref(), Some("mb-album-1"));
        assert_eq!(row.1.as_deref(), Some("volume one"));
        assert_eq!(row.2, Some(6));
        assert_eq!(row.3.as_deref(), Some("Off The Disk"));
    }

    /// Enrichment fills blanks. A locally-scanned album whose tags named a
    /// label must keep it, rather than have the server's answer written over.
    #[test]
    fn server_metadata_does_not_overwrite_what_tags_said() {
        let (db, _dir) = test_db();

        let mut meta = remote_track_meta("remote-301", "Dopesmoker", "Sleep", "Dopesmoker");
        meta.label = Some("From The Tags".into());
        queries::upsert_track(&db.conn, &meta).unwrap();

        queries::enrich_remote_album(
            &db.conn,
            "album-of-remote-301",
            None,
            None,
            None,
            Some("From The Server"),
        )
        .unwrap();

        let label: Option<String> = db
            .conn
            .query_row(
                "SELECT label FROM albums WHERE title = 'Dopesmoker'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(label.as_deref(), Some("From The Tags"));
    }

    /// Artists existed only as a side effect of a track upsert, so nothing
    /// ever wrote their MusicBrainz id or sort name.
    #[test]
    fn artist_metadata_from_the_server_is_recorded() {
        let (db, _dir) = test_db();

        let meta = remote_track_meta("remote-302", "Holy Mountain", "Sleep", "Holy Mountain");
        queries::upsert_track(&db.conn, &meta).unwrap();

        queries::enrich_remote_artist(
            &db.conn,
            "artist-of-remote-302",
            Some("mb-artist-1"),
            Some("sleep"),
        )
        .unwrap();

        let row: (Option<String>, Option<String>) = db
            .conn
            .query_row(
                "SELECT mbid, sort_name FROM artists WHERE name = 'Sleep'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(row.0.as_deref(), Some("mb-artist-1"));
        assert_eq!(row.1.as_deref(), Some("sleep"));
    }

    /// The recording id travels with the track.
    #[test]
    fn a_synced_track_keeps_its_musicbrainz_id() {
        let (db, _dir) = test_db();

        let meta = remote_track_meta("remote-303", "Aquarian", "Sleep", "Dopesmoker");
        let id = queries::upsert_track(&db.conn, &meta).unwrap();

        let mbid: Option<String> = db
            .conn
            .query_row("SELECT mbid FROM tracks WHERE id = ?1", [id], |r| r.get(0))
            .unwrap();
        assert_eq!(mbid.as_deref(), Some("mbid-of-remote-303"));
    }

    /// A remote track carries the quality figures an OpenSubsonic server
    /// reports. Without them the format badge has nothing to show, which is
    /// what every remote-only track in a synced library used to look like.
    #[test]
    fn a_synced_track_keeps_its_quality_figures() {
        let (db, _dir) = test_db();

        let meta = remote_track_meta("remote-200", "Anguish", "Sleep", "Volume One");
        let id = queries::upsert_track(&db.conn, &meta).unwrap();

        let row = queries::get_track_row(&db.conn, id).unwrap().unwrap();
        assert_eq!(row.sample_rate, Some(44100));
        assert_eq!(row.bit_depth, Some(16));
        assert_eq!(row.channels, Some(2));
    }

    /// The server keys stars, shares and cover art off album and artist ids,
    /// so a sync that only kept the track's left the library unable to refer
    /// to either — every album row came back with a null remote_id.
    #[test]
    fn a_sync_records_the_album_and_artist_ids_too() {
        let (db, _dir) = test_db();

        let meta = remote_track_meta("remote-100", "Enter", "Russian Circles", "Enter");
        queries::upsert_track(&db.conn, &meta).unwrap();

        let album: Option<String> = db
            .conn
            .query_row(
                "SELECT remote_id FROM albums WHERE title = 'Enter'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(album.as_deref(), Some("album-of-remote-100"));

        let artist: Option<String> = db
            .conn
            .query_row(
                "SELECT remote_id FROM artists WHERE name = 'Russian Circles'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(artist.as_deref(), Some("artist-of-remote-100"));
    }

    #[test]
    fn sync_upserts_tracks_to_database() {
        let (db, _dir) = test_db();

        let meta = remote_track_meta("remote-001", "Vordhosbn", "Aphex Twin", "Drukqs");
        let track_id = queries::upsert_track(&db.conn, &meta).unwrap();
        assert!(track_id > 0, "upsert should return a valid track ID");

        // Verify the track exists with correct remote_id.
        let row = queries::get_track_row(&db.conn, track_id)
            .unwrap()
            .expect("track should exist in DB");
        assert_eq!(row.title, "Vordhosbn");
        assert_eq!(row.artist_name, "Aphex Twin");
        assert_eq!(row.album_title, "Drukqs");
        assert_eq!(row.remote_id.as_deref(), Some("remote-001"));
        assert_eq!(row.source, "remote");
    }

    // --- sync_library against a stub Subsonic server ---

    /// Minimal Subsonic server: serves getArtists, getAlbumList2 and getAlbum
    /// so `sync_library` can be driven end to end without a real Navidrome.
    struct StubServer {
        addr: std::net::SocketAddr,
        shutdown: Arc<std::sync::atomic::AtomicBool>,
    }

    type Hook = Mutex<Option<Box<dyn FnOnce() + Send>>>;

    fn run(hook: &Hook) {
        let hook = hook.lock().unwrap().take();
        if let Some(hook) = hook {
            hook();
        }
    }

    #[derive(Default)]
    struct StubState {
        /// Album (id, name, created) in the order the server lists them.
        albums: Mutex<Vec<(String, String, String)>>,
        /// Album ids whose getAlbum call fails with a 500.
        failing: Mutex<HashSet<String>>,
        /// Album ids left out of the album list while still existing, as an
        /// offset walk does when a deletion shifts a page.
        unlisted: Mutex<HashSet<String>>,
        /// Prepended to the album list once the first list page has been served,
        /// modelling a server-side insert landing mid-pagination.
        insert_after_first_page: Mutex<Option<(String, String, String)>>,
        list_pages_served: AtomicUsize,
        list_types: Mutex<Vec<String>>,
        album_calls: Mutex<Vec<String>>,
        /// Answer an empty `search3` with every album's song, as an
        /// OpenSubsonic server does. Off, it answers with nothing, as older
        /// servers do.
        lists_songs: bool,
        /// `songOffset`s asked for.
        song_pages: Mutex<Vec<usize>>,
        /// Song pages that fail with a 500, by offset.
        failing_song_pages: Mutex<HashSet<usize>>,
        /// `getIndexes`'s `lastModified`; `None` answers without one.
        library_modified: Mutex<Option<i64>>,
        /// Added to every answer, as a server across the internet.
        latency: Duration,
        /// Answer as a koan server offering `koanHistory`, with this many
        /// plays, and with `playlists` playlists of `playlist_songs` songs.
        koan: bool,
        plays: usize,
        playlists: usize,
        playlist_songs: usize,
        /// Offer `koanChanges`, answering for the library at this version.
        tells: bool,
        version: Mutex<String>,
        /// The answer since any other version, but for its `version` and
        /// `songs`; `None` says the library has to be walked.
        delta: Mutex<Option<String>>,
        /// `songs` to answer with, when not how many there are.
        songs: Mutex<Option<usize>>,
        /// The version moves on with every album listing.
        busy: bool,
        /// `koanChanges` answers with a 503.
        changes_down: AtomicBool,
        /// What `getOpenSubsonicExtensions` answers with instead of a list.
        extensions_status: Mutex<Option<u16>>,
        /// Run once each, with the answer made and not yet sent: what another
        /// process does while this one waits.
        on_changes: Hook,
        on_songs: Hook,
        on_artists: Hook,
    }

    impl StubServer {
        fn start(state: Arc<StubState>) -> Self {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let addr = listener.local_addr().unwrap();
            let shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));

            let stop = shutdown.clone();
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            // BSD sockets inherit O_NONBLOCK from the listener.
                            let _ = stream.set_nonblocking(false);
                            let state = state.clone();
                            std::thread::spawn(move || handle(stream, state));
                        }
                        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(std::time::Duration::from_millis(2));
                        }
                        Err(_) => break,
                    }
                }
            });

            Self { addr, shutdown }
        }

        fn url(&self) -> String {
            format!("http://{}", self.addr)
        }
    }

    impl Drop for StubServer {
        fn drop(&mut self) {
            self.shutdown.store(true, Ordering::Relaxed);
        }
    }

    /// Serve requests on one connection until the peer closes it. Keep-alive
    /// matters here: reqwest pools connections, and a server that hangs up after
    /// every response makes parallel fetches fail on reused sockets.
    fn handle(mut stream: std::net::TcpStream, state: Arc<StubState>) {
        use std::io::{BufRead, Write};

        let Ok(peek) = stream.try_clone() else { return };
        let mut reader = std::io::BufReader::new(peek);

        loop {
            let mut request_line = String::new();
            if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
                return;
            }
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap_or(0) > 0 {
                if line == "\r\n" || line == "\n" {
                    break;
                }
                line.clear();
            }

            let target = request_line.split_whitespace().nth(1).unwrap_or("/");
            let (path, query) = target.split_once('?').unwrap_or((target, ""));
            let params: std::collections::HashMap<&str, &str> = query
                .split('&')
                .filter_map(|kv| kv.split_once('='))
                .collect();

            let (status, body) = respond(&state, path, &params);
            if !state.latency.is_zero() {
                std::thread::sleep(state.latency);
            }

            let write = write!(
                stream,
                "HTTP/1.1 {} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                status,
                body.len()
            )
            .and_then(|()| stream.write_all(body.as_bytes()))
            .and_then(|()| stream.flush());
            if write.is_err() {
                return;
            }
        }
    }

    fn respond(
        state: &Arc<StubState>,
        path: &str,
        params: &std::collections::HashMap<&str, &str>,
    ) -> (u16, String) {
        match path.rsplit('/').next().unwrap_or("") {
            "getArtists" => {
                run(&state.on_artists);
                (
                    200,
                    r#"{"subsonic-response":{"status":"ok","artists":{"index":[{"artist":[{"id":"ar1","name":"Stub Artist"}]}]}}}"#.to_string(),
                )
            }
            "getAlbumList2" => {
                state
                    .list_types
                    .lock()
                    .unwrap()
                    .push(params.get("type").copied().unwrap_or("").to_string());
                let offset: usize = params
                    .get("offset")
                    .and_then(|o| o.parse().ok())
                    .unwrap_or(0);
                if state.busy {
                    state.version.lock().unwrap().push('+');
                }
                let size: usize = params
                    .get("size")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(500);

                let albums = state.albums.lock().unwrap();
                let unlisted = state.unlisted.lock().unwrap();
                let slice: Vec<String> = albums
                    .iter()
                    .filter(|(id, _, _)| !unlisted.contains(id))
                    .skip(offset)
                    .take(size)
                    .map(|(id, name, created)| {
                        format!(
                            r#"{{"id":"{}","name":"{}","artist":"Stub Artist","created":"{}","songCount":1}}"#,
                            id, name, created
                        )
                    })
                    .collect();
                drop(albums);
                drop(unlisted);

                if state.list_pages_served.fetch_add(1, Ordering::SeqCst) == 0
                    && let Some(new_album) = state.insert_after_first_page.lock().unwrap().take()
                {
                    state.albums.lock().unwrap().insert(0, new_album);
                }

                (
                    200,
                    format!(
                        r#"{{"subsonic-response":{{"status":"ok","albumList2":{{"album":[{}]}}}}}}"#,
                        slice.join(",")
                    ),
                )
            }
            "getIndexes" => match *state.library_modified.lock().unwrap() {
                Some(at) => (
                    200,
                    format!(
                        r#"{{"subsonic-response":{{"status":"ok","indexes":{{"lastModified":{at}}}}}}}"#
                    ),
                ),
                None => (200, r#"{"subsonic-response":{"status":"ok"}}"#.to_string()),
            },
            "search3" => {
                let offset: usize = params
                    .get("songOffset")
                    .and_then(|o| o.parse().ok())
                    .unwrap_or(0);
                let size: usize = params
                    .get("songCount")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(20);
                state.song_pages.lock().unwrap().push(offset);
                if state.failing_song_pages.lock().unwrap().contains(&offset) {
                    return (500, r#"{"error":"boom"}"#.to_string());
                }
                let songs: Vec<String> = if state.lists_songs {
                    state
                        .albums
                        .lock()
                        .unwrap()
                        .iter()
                        .skip(offset)
                        .take(size)
                        .map(|(id, name, _)| {
                            format!(
                                r#"{{"id":"s{id}","title":"Song {id}","albumId":"{id}","album":"{name}","track":1,"suffix":"flac"}}"#
                            )
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                run(&state.on_songs);
                (
                    200,
                    format!(
                        r#"{{"subsonic-response":{{"status":"ok","searchResult3":{{"song":[{}]}}}}}}"#,
                        songs.join(",")
                    ),
                )
            }
            "ping" if state.koan || state.tells => (
                200,
                r#"{"subsonic-response":{"status":"ok","type":"koan","openSubsonic":true}}"#
                    .to_string(),
            ),
            "getOpenSubsonicExtensions" if state.extensions_status.lock().unwrap().is_some() => (
                state.extensions_status.lock().unwrap().unwrap(),
                "{}".to_string(),
            ),
            "getOpenSubsonicExtensions" if state.koan || state.tells => (
                200,
                format!(
                    r#"{{"subsonic-response":{{"status":"ok","openSubsonicExtensions":[{{"name":"{}","versions":[1]}}]}}}}"#,
                    if state.tells {
                        crate::remote::profile::CHANGES
                    } else {
                        crate::remote::profile::HISTORY
                    }
                ),
            ),
            "koanChanges" if state.changes_down.load(Ordering::Relaxed) => (503, "{}".to_string()),
            "koanChanges" if state.tells => {
                let modified = state.library_modified.lock().unwrap().unwrap_or(0);
                let version = state.version.lock().unwrap().clone();
                let songs = state
                    .songs
                    .lock()
                    .unwrap()
                    .unwrap_or_else(|| state.albums.lock().unwrap().len());
                let rest = match params.get("since") {
                    Some(since) if *since == version => Some(String::new()),
                    Some(_) => state.delta.lock().unwrap().clone(),
                    None => None,
                };
                let (full, rest) = match rest {
                    Some(rest) => (false, rest),
                    None => (true, String::new()),
                };
                if params.contains_key("since") {
                    run(&state.on_changes);
                }
                (
                    200,
                    format!(
                        r#"{{"subsonic-response":{{"status":"ok","koanChanges":{{"version":"{version}","full":{full},"lastModified":{modified},"songs":{songs}{rest}}}}}}}"#
                    ),
                )
            }
            "getStarred2" if state.koan => (
                200,
                r#"{"subsonic-response":{"status":"ok","starred2":{}}}"#.to_string(),
            ),
            "getPlaylists" if state.koan => {
                let lists: Vec<String> = (0..state.playlists)
                    .map(|i| {
                        format!(
                            r#"{{"id":"p{i}","name":"Playlist {i}","owner":"u","songCount":{},"changed":"2024-01-15T10:30:00Z"}}"#,
                            state.playlist_songs
                        )
                    })
                    .collect();
                (
                    200,
                    format!(
                        r#"{{"subsonic-response":{{"status":"ok","playlists":{{"playlist":[{}]}}}}}}"#,
                        lists.join(",")
                    ),
                )
            }
            "getPlaylist" if state.koan => {
                let id = params.get("id").copied().unwrap_or("");
                let i: usize = id.trim_start_matches('p').parse().unwrap_or(0);
                let albums = state.albums.lock().unwrap();
                let entries: Vec<String> = (0..state.playlist_songs)
                    .map(|j| {
                        let (album, _, _) = &albums[(i * state.playlist_songs + j) % albums.len()];
                        format!(r#"{{"id":"s{album}","title":"Song {album}"}}"#)
                    })
                    .collect();
                (
                    200,
                    format!(
                        r#"{{"subsonic-response":{{"status":"ok","playlist":{{"id":"{id}","name":"Playlist {i}","owner":"u","songCount":{},"changed":"2024-01-15T10:30:00Z","entry":[{}]}}}}}}"#,
                        entries.len(),
                        entries.join(",")
                    ),
                )
            }
            "koanHistory" if state.koan => {
                let since = params.get("since").copied().unwrap_or("0.0");
                let after: usize = since.split('.').next().unwrap_or("0").parse().unwrap_or(0);
                let count: usize = params
                    .get("count")
                    .and_then(|c| c.parse().ok())
                    .unwrap_or(500);
                let end = (after + count).min(state.plays);
                let albums = state.albums.lock().unwrap();
                let plays: Vec<String> = (after + 1..=end)
                    .map(|seq| {
                        let (album, _, _) = &albums[seq % albums.len()];
                        format!(
                            r#"{{"id":"s{album}","seq":{seq},"played":{},"listenedMs":180000}}"#,
                            1_700_000_000_000i64 + seq as i64 * 200_000
                        )
                    })
                    .collect();
                (
                    200,
                    format!(
                        r#"{{"subsonic-response":{{"status":"ok","koanHistory":{{"cursor":"{end}.0","more":{},"play":[{}]}}}}}}"#,
                        end < state.plays,
                        plays.join(",")
                    ),
                )
            }
            "getAlbum" => {
                let id = params.get("id").copied().unwrap_or("");
                state.album_calls.lock().unwrap().push(id.to_string());
                if state.failing.lock().unwrap().contains(id) {
                    (500, r#"{"error":"boom"}"#.to_string())
                } else if !state.albums.lock().unwrap().iter().any(|(a, _, _)| a == id) {
                    (
                        200,
                        r#"{"subsonic-response":{"status":"failed","error":{"code":70,"message":"not found"}}}"#
                            .to_string(),
                    )
                } else {
                    (
                        200,
                        format!(
                            r#"{{"subsonic-response":{{"status":"ok","album":{{"id":"{id}","name":"{name}","artist":"Stub Artist","song":[{{"id":"s{id}","title":"Song {id}","track":1,"suffix":"flac"}}]}}}}}}"#,
                            name = state
                                .albums
                                .lock()
                                .unwrap()
                                .iter()
                                .find(|(a, _, _)| a == id)
                                .map_or_else(|| format!("Album {id}"), |(_, n, _)| n.clone())
                        ),
                    )
                }
            }
            _ => (404, "{}".to_string()),
        }
    }

    fn stub_albums(n: usize) -> Vec<(String, String, String)> {
        (0..n)
            .map(|i| {
                (
                    format!("a{:04}", i),
                    format!("Album {:04}", i),
                    "2024-01-15T10:30:00Z".to_string(),
                )
            })
            .collect()
    }

    /// How long the finishing steps take on a library the size of the one
    /// that showed them slow: a first sync, an unchanged one, and one after the
    /// server deleted a thousand records, each answer 20 ms away. Prints the
    /// figures; run by hand with
    /// `cargo test -p koan-core --release --lib finishing_on_a_large_library -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn finishing_on_a_large_library() {
        let (db, _dir) = test_db();
        let state = Arc::new(StubState {
            albums: Mutex::new(stub_albums(52_000)),
            lists_songs: true,
            // A phone reaching its server over the internet.
            latency: Duration::from_millis(20),
            ..Default::default()
        });
        let server = StubServer::start(state.clone());
        let client = SubsonicClient::new(&server.url(), "u", "p");
        let run = |label: &str| {
            let started = std::time::Instant::now();
            let r = sync_library(
                &db,
                &client,
                &server.url(),
                "u",
                &|_| {},
                &AtomicBool::new(false),
            )
            .unwrap();
            println!(
                "{label}: {:?} in all; finishing: confirm {:?}, vanished {:?}, optimize {:?}; {} removed",
                started.elapsed(),
                r.finishing.confirm,
                r.finishing.vanished,
                r.finishing.optimize,
                r.tracks_removed,
            );
        };
        run("first sync");
        run("unchanged");
        state.albums.lock().unwrap().truncate(51_000);
        run("1000 records deleted");
    }

    /// A fresh sign-in to a koan server the size of the one that showed the
    /// last phase slow, each answer 20 ms away: the walk, then every step the
    /// apps show as finishing. Prints the figures; run by hand with
    /// `cargo test -p koan-core --release --lib fresh_sign_in_on_a_large_library -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn fresh_sign_in_on_a_large_library() {
        let (db, _dir) = test_db();
        let state = Arc::new(StubState {
            albums: Mutex::new(stub_albums(52_000)),
            lists_songs: true,
            latency: Duration::from_millis(20),
            koan: true,
            plays: 20_000,
            playlists: 200,
            playlist_songs: 50,
            ..Default::default()
        });
        let server = StubServer::start(state.clone());
        let client = SubsonicClient::new(&server.url(), "u", "p");
        let started = std::time::Instant::now();
        let synced = crate::helpers::sync_remote(
            &db,
            &client,
            crate::helpers::Walk::Always,
            &server.url(),
            "u",
            &|_| {},
        )
        .unwrap();
        let (f, a) = (synced.library.finishing, synced.after);
        println!(
            "fresh sign-in: {:?} in all; library closing: confirm {:?}, deletions {:?}, statistics {:?}; \
             after: favourites {:?}, playlists {:?} ({} pulled), history {:?} ({} plays), EQ {:?}",
            started.elapsed(),
            f.confirm,
            f.vanished,
            f.optimize,
            a.favourites,
            a.playlists,
            synced.playlists.pulled,
            a.history,
            synced.history.adopted,
            a.dsp,
        );
    }

    #[test]
    fn failed_album_fetch_does_not_advance_last_sync_and_next_sync_retries() {
        let (db, _dir) = test_db();
        let state = Arc::new(StubState {
            albums: Mutex::new(stub_albums(4)),
            failing: Mutex::new(["a0002".to_string()].into_iter().collect()),
            ..Default::default()
        });
        let server = StubServer::start(state.clone());
        let client = SubsonicClient::new(&server.url(), "u", "p");

        let first = sync_library(
            &db,
            &client,
            &server.url(),
            "u",
            &|_| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(first.albums_failed, 1, "the failing album must be counted");
        assert_eq!(first.albums_synced, 3);
        assert!(!first.is_complete());
        assert_eq!(
            get_last_sync(&db, &server.url()).unwrap(),
            None,
            "an incomplete sync must not advance last_sync"
        );

        // Second run: the album now succeeds and is picked up because the sync
        // still has no watermark to skip past.
        state.failing.lock().unwrap().clear();
        state.album_calls.lock().unwrap().clear();
        let second = sync_library(
            &db,
            &client,
            &server.url(),
            "u",
            &|_| {},
            &AtomicBool::new(false),
        )
        .unwrap();

        assert!(
            state
                .album_calls
                .lock()
                .unwrap()
                .contains(&"a0002".to_string()),
            "the previously failed album must be retried"
        );
        assert_eq!(second.albums_failed, 0);
        assert!(second.is_complete());
        assert!(
            get_last_sync(&db, &server.url()).unwrap().is_some(),
            "a clean sync advances last_sync"
        );
    }

    #[test]
    fn album_inserted_mid_pagination_is_not_fetched_twice_or_skipped() {
        // 600 albums forces a second list page; a server-side insert between
        // pages shifts the offset window, which without de-dup replays the
        // page boundary and, with `newest` ordering, can drop albums entirely.
        let (db, _dir) = test_db();
        let state = Arc::new(StubState {
            albums: Mutex::new(stub_albums(600)),
            insert_after_first_page: Mutex::new(Some((
                "aNEW".to_string(),
                "AAA Brand New".to_string(),
                "2024-06-01T00:00:00Z".to_string(),
            ))),
            ..Default::default()
        });
        let server = StubServer::start(state.clone());
        let client = SubsonicClient::new(&server.url(), "u", "p");

        let result = sync_library(
            &db,
            &client,
            &server.url(),
            "u",
            &|_| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(result.albums_failed, 0);

        let calls = state.album_calls.lock().unwrap().clone();
        let unique: HashSet<&String> = calls.iter().collect();
        assert_eq!(
            calls.len(),
            unique.len(),
            "no album may be fetched twice after the window shifts"
        );

        // Every album present before the shift must still have been fetched.
        for i in 0..600 {
            let id = format!("a{:04}", i);
            assert!(unique.contains(&id), "album {} was skipped", id);
        }

        let types = state.list_types.lock().unwrap().clone();
        assert!(
            types.iter().all(|t| t == "alphabeticalByName"),
            "the paginated walk must use a stable ordering, got {:?}",
            types
        );
    }

    #[test]
    fn a_full_sync_relinks_files_whose_server_id_changed() {
        let (db, _dir) = test_db();
        let file = TrackMeta {
            date: None,
            disc: None,
            disc_total: None,
            path: Some("/music/song.flac".into()),
            source: "local".into(),
            album_remote_id: None,
            artist_remote_id: None,
            mbid: None,
            ..remote_track_meta("s-before-rescan", "Song a0000", "Stub Artist", "Album 0000")
        };
        queries::upsert_track(&db.conn, &file).unwrap();

        let state = Arc::new(StubState {
            albums: Mutex::new(stub_albums(1)),
            ..Default::default()
        });
        let server = StubServer::start(state);
        let client = SubsonicClient::new(&server.url(), "u", "p");
        sync_library(
            &db,
            &client,
            &server.url(),
            "u",
            &|_| {},
            &AtomicBool::new(false),
        )
        .unwrap();

        let rows: Vec<(Option<String>, Option<String>)> = db
            .conn
            .prepare("SELECT path, remote_id FROM tracks WHERE title = 'Song a0000'")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            rows,
            vec![(Some("/music/song.flac".into()), Some("sa0000".into()))],
            "the file takes the server's current id, and the recording is listed once"
        );
    }

    #[test]
    fn a_full_sync_folds_server_rows_whose_id_vanished() {
        let (db, _dir) = test_db();
        let ghost = TrackMeta {
            date: None,
            disc: None,
            disc_total: None,
            album_remote_id: None,
            artist_remote_id: None,
            mbid: None,
            ..remote_track_meta("s-before-rescan", "Song a0000", "Stub Artist", "Album 0000")
        };
        let ghost_id = queries::upsert_track(&db.conn, &ghost).unwrap();
        queries::add_favourite(&db.conn, queries::LOCAL_USER, ghost_id).unwrap();

        let state = Arc::new(StubState {
            albums: Mutex::new(stub_albums(1)),
            ..Default::default()
        });
        let server = StubServer::start(state);
        let client = SubsonicClient::new(&server.url(), "u", "p");
        sync_library(
            &db,
            &client,
            &server.url(),
            "u",
            &|_| {},
            &AtomicBool::new(false),
        )
        .unwrap();

        let rows: Vec<(i64, String)> = db
            .conn
            .prepare("SELECT id, remote_id FROM tracks WHERE title = 'Song a0000'")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            rows,
            vec![(ghost_id, "sa0000".to_string())],
            "the dead row takes the live id"
        );
        assert_eq!(
            queries::load_favourites(&db.conn, queries::LOCAL_USER).unwrap(),
            HashSet::from([ghost_id]),
            "the favourite follows"
        );
    }

    /// koan's own syncs walk the library only when the server says it moved;
    /// one that was asked for walks it regardless.
    #[test]
    fn a_library_that_has_not_moved_is_not_walked_again() {
        use crate::helpers::{Walk, sync_remote};
        let (db, _dir) = test_db();
        let state = Arc::new(StubState {
            albums: Mutex::new(stub_albums(3)),
            library_modified: Mutex::new(Some(1_000)),
            ..Default::default()
        });
        let server = StubServer::start(state.clone());
        let client = SubsonicClient::new(&server.url(), "u", "p");
        let walks = || state.list_types.lock().unwrap().len();
        let sync = |walk| sync_remote(&db, &client, walk, &server.url(), "u", &|_| {}).unwrap();

        sync(Walk::IfChanged);
        let first = walks();
        assert!(first > 0, "nothing recorded, so walked");

        sync(Walk::IfChanged);
        assert_eq!(walks(), first, "unchanged, so not walked");

        sync(Walk::Always);
        let asked = walks();
        assert!(asked > first, "asked for, so walked");

        *state.library_modified.lock().unwrap() = Some(2_000);
        sync(Walk::IfChanged);
        assert!(walks() > asked, "moved, so walked");
    }

    /// A sync that finds the library unchanged still says when it was last
    /// known to match the server's.
    #[test]
    fn an_unchanged_library_is_still_synced_as_of_now() {
        use crate::helpers::{Walk, sync_remote};
        let (db, _dir) = test_db();
        let state = Arc::new(StubState {
            albums: Mutex::new(stub_albums(3)),
            library_modified: Mutex::new(Some(1_000)),
            ..Default::default()
        });
        let server = StubServer::start(state.clone());
        let client = SubsonicClient::new(&server.url(), "u", "p");
        sync_remote(&db, &client, Walk::IfChanged, &server.url(), "u", &|_| {}).unwrap();
        let walks = state.list_types.lock().unwrap().len();

        update_last_sync(&db, &server.url(), "u", 1).unwrap();
        sync_remote(&db, &client, Walk::IfChanged, &server.url(), "u", &|_| {}).unwrap();
        assert_eq!(
            state.list_types.lock().unwrap().len(),
            walks,
            "unchanged, so not walked"
        );
        assert!(get_last_sync(&db, &server.url()).unwrap().unwrap() > 1);
    }

    /// A library synced from a server offering `koanChanges`, and what a test
    /// does to it.
    struct Told {
        db: Database,
        _dir: tempfile::TempDir,
        state: Arc<StubState>,
        server: StubServer,
        client: SubsonicClient,
    }

    impl Told {
        /// Three albums of a song each, walked at version `v1`.
        fn synced(state: StubState) -> Self {
            let (db, dir) = test_db();
            let state = Arc::new(StubState {
                albums: Mutex::new(stub_albums(3)),
                library_modified: Mutex::new(Some(1_000)),
                lists_songs: true,
                tells: true,
                version: Mutex::new("v1".into()),
                ..state
            });
            let server = StubServer::start(state.clone());
            let client = SubsonicClient::new(&server.url(), "u", "p");
            let told = Self {
                db,
                _dir: dir,
                state,
                server,
                client,
            };
            told.sync().unwrap();
            told
        }

        fn sync(&self) -> Result<crate::helpers::Synced, SyncError> {
            self.sync_as(crate::helpers::Walk::IfChanged)
        }

        /// The same database as another process opens it.
        fn elsewhere(&self) -> Database {
            Database::open(std::path::Path::new(self.db.conn.path().unwrap())).unwrap()
        }

        fn sync_as(&self, walk: crate::helpers::Walk) -> Result<crate::helpers::Synced, SyncError> {
            crate::helpers::sync_remote(
                &self.db,
                &self.client,
                walk,
                &self.server.url(),
                "u",
                &|_| {},
            )
        }

        /// The server's library moves to `version`, `delta` being what it
        /// says changed.
        fn moves(&self, version: &str, delta: Option<&str>) {
            *self.state.version.lock().unwrap() = version.into();
            *self.state.delta.lock().unwrap() = delta.map(str::to_owned);
            *self.state.library_modified.lock().unwrap() = Some(2_000);
        }

        fn walks(&self) -> usize {
            self.state.list_types.lock().unwrap().len()
        }

        fn cursor(&self) -> Option<String> {
            library_cursor(&self.db, &self.server.url())
        }

        fn held(&self) -> Vec<String> {
            let mut ids: Vec<String> = queries::remote_entry_ids(&self.db.conn)
                .unwrap()
                .into_iter()
                .collect();
            ids.sort();
            ids
        }

        fn track(&self, remote_id: &str) -> i64 {
            self.db
                .conn
                .query_row(
                    "SELECT id FROM tracks WHERE remote_id = ?1",
                    [remote_id],
                    |r| r.get(0),
                )
                .unwrap()
        }
    }

    /// The `album` of a delta: `album`, holding songs of these ids.
    fn album_delta(album: &str, name: &str, songs: &[&str]) -> String {
        let songs: Vec<String> = songs
            .iter()
            .enumerate()
            .map(|(i, id)| {
                format!(
                    r#"{{"id":"{id}","title":"Song {i} of {album}","track":{},"suffix":"flac"}}"#,
                    i + 1
                )
            })
            .collect();
        format!(
            r#","album":[{{"id":"{album}","name":"{name}","artist":"Stub Artist","song":[{}]}}]"#,
            songs.join(",")
        )
    }

    /// One album added costs one request, not a walk.
    #[test]
    fn an_album_added_is_fetched_without_a_walk() {
        let told = Told::synced(StubState::default());
        assert_eq!(told.cursor().as_deref(), Some("v1"));
        let walks = told.walks();

        told.state.albums.lock().unwrap().push((
            "a0003".into(),
            "Album 0003".into(),
            "2024-01-15T10:30:00Z".into(),
        ));
        told.moves("v2", Some(&album_delta("a0003", "Album 0003", &["sa0003"])));
        let synced = told.sync().unwrap();

        assert_eq!(told.walks(), walks, "not walked");
        assert_eq!(told.held(), ["sa0000", "sa0001", "sa0002", "sa0003"]);
        assert_eq!(synced.library.tracks_synced, 1);
        assert_eq!(told.cursor().as_deref(), Some("v2"));

        told.sync().unwrap();
        assert_eq!(told.walks(), walks, "nor again");
        assert_eq!(told.held().len(), 4);
    }

    /// A song removed goes with its download; the rest keep everything.
    #[test]
    fn a_song_removed_takes_nothing_else_with_it() {
        let told = Told::synced(StubState::default());
        let (kept, gone) = (told.track("sa0000"), told.track("sa0001"));
        let files = tempfile::tempdir().unwrap();
        for (id, name) in [(kept, "kept"), (gone, "gone")] {
            let path = files.path().join(name);
            std::fs::write(&path, b"x").unwrap();
            queries::set_cached_path(&told.db.conn, id, path.to_str().unwrap()).unwrap();
        }
        queries::add_favourite(&told.db.conn, queries::LOCAL_USER, kept).unwrap();

        told.state.albums.lock().unwrap().remove(1);
        told.moves("v2", Some(r#","removed":[{"id":"sa0001"}]"#));
        let walks = told.walks();
        told.sync().unwrap();

        assert_eq!(told.walks(), walks);
        assert_eq!(told.held(), ["sa0000", "sa0002"]);
        assert_eq!(told.track("sa0000"), kept);
        assert!(files.path().join("kept").exists());
        assert!(!files.path().join("gone").exists());
        assert_eq!(
            queries::load_favourites(&told.db.conn, queries::LOCAL_USER).unwrap(),
            HashSet::from([kept])
        );
        assert!(
            queries::list_albums(&told.db.conn, &Default::default())
                .unwrap()
                .iter()
                .all(|a| a.title != "Album 0001"),
            "an album left empty goes"
        );
    }

    /// A song the server gave a new id is the same track here.
    #[test]
    fn a_song_renumbered_keeps_its_favourite_and_download() {
        let told = Told::synced(StubState::default());
        let track = told.track("sa0001");
        let files = tempfile::tempdir().unwrap();
        let path = files.path().join("a");
        std::fs::write(&path, b"x").unwrap();
        queries::set_cached_path(&told.db.conn, track, path.to_str().unwrap()).unwrap();
        queries::add_favourite(&told.db.conn, queries::LOCAL_USER, track).unwrap();

        told.moves(
            "v2",
            Some(
                r#","album":[{"id":"a0001","name":"Album 0001","artist":"Stub Artist","song":[{"id":"new","title":"Song a0001","track":1,"suffix":"flac"}]}],"removed":[{"id":"sa0001"}]"#,
            ),
        );
        let walks = told.walks();
        told.sync().unwrap();

        assert_eq!(told.walks(), walks);
        assert_eq!(told.track("new"), track);
        assert!(path.exists());
        assert_eq!(
            queries::load_favourites(&told.db.conn, queries::LOCAL_USER).unwrap(),
            HashSet::from([track])
        );
    }

    /// The server saying it cannot tell is a walk, whatever `getIndexes`
    /// says, and leaves a version to ask since.
    #[test]
    fn a_version_the_server_does_not_know_is_a_walk() {
        let told = Told::synced(StubState::default());
        let walks = told.walks();
        told.moves("v9", None);
        *told.state.library_modified.lock().unwrap() = Some(1_000);
        told.sync().unwrap();
        assert!(told.walks() > walks);
        assert_eq!(told.cursor().as_deref(), Some("v9"));
    }

    /// An answer that would not leave as many songs as the server has is not
    /// applied, its removals included, nor any download deleted for it.
    #[test]
    fn an_answer_that_does_not_add_up_changes_nothing() {
        let told = Told::synced(StubState::default());
        let gone = told.track("sa0001");
        let files = tempfile::tempdir().unwrap();
        let path = files.path().join("a");
        std::fs::write(&path, b"x").unwrap();
        queries::set_cached_path(&told.db.conn, gone, path.to_str().unwrap()).unwrap();

        told.moves("v2", Some(r#","removed":[{"id":"sa0001"}]"#));
        let applied = sync_changes(
            &told.db,
            &told.client,
            &told.server.url(),
            "u",
            &|_| {},
            &AtomicBool::new(false),
        )
        .unwrap();

        assert!(applied.is_none(), "left to a walk");
        assert_eq!(told.held(), ["sa0000", "sa0001", "sa0002"]);
        assert_eq!(told.track("sa0001"), gone);
        assert!(path.exists());
        assert_eq!(told.cursor().as_deref(), Some("v1"));
    }

    /// Stopped after its rows are written, a sync of what changed leaves the
    /// library and the version as they were, and the next one does it all.
    #[test]
    fn an_answer_part_applied_is_applied_again_whole() {
        let told = Told::synced(StubState::default());
        told.state.albums.lock().unwrap().push((
            "a0003".into(),
            "Album 0003".into(),
            "2024-01-15T10:30:00Z".into(),
        ));
        told.moves("v2", Some(&album_delta("a0003", "Album 0003", &["sa0003"])));
        let stop = AtomicBool::new(false);
        let stopped = sync_changes(
            &told.db,
            &told.client,
            &told.server.url(),
            "u",
            &|_| stop.store(true, Ordering::Relaxed),
            &stop,
        );
        assert!(matches!(stopped, Err(SyncError::Cancelled)));
        assert_eq!(told.held(), ["sa0000", "sa0001", "sa0002"]);
        assert_eq!(told.cursor().as_deref(), Some("v1"));

        told.sync().unwrap();
        assert_eq!(told.held().len(), 4);
        assert_eq!(told.cursor().as_deref(), Some("v2"));
    }

    /// A server with no songs is taken for a fault, as in a walk.
    #[test]
    fn an_empty_library_removes_nothing() {
        let told = Told::synced(StubState::default());
        told.state.albums.lock().unwrap().clear();
        told.moves(
            "v2",
            Some(r#","removed":[{"id":"sa0000"},{"id":"sa0001"},{"id":"sa0002"}]"#),
        );
        let _ = told.sync();
        assert_eq!(told.held().len(), 3);
    }

    /// A walk that stops part way is walked again, not built on.
    #[test]
    fn a_walk_that_failed_leaves_no_version() {
        let told = Told::synced(StubState::default());
        told.moves("v2", None);
        told.state.failing_song_pages.lock().unwrap().insert(0);
        told.state.failing.lock().unwrap().insert("a0001".into());
        assert!(!told.sync().unwrap().library.is_complete());
        assert_eq!(told.cursor(), None);

        told.state.failing_song_pages.lock().unwrap().clear();
        told.state.failing.lock().unwrap().clear();
        let walks = told.walks();
        told.sync().unwrap();
        assert!(told.walks() > walks);
        assert_eq!(told.cursor().as_deref(), Some("v2"));
    }

    /// Where no version can be recorded, because the songs never agree or the
    /// library never stands still for a walk, the library's date decides, as
    /// for any other server: one that has not moved is not walked.
    #[test]
    fn without_a_version_an_unchanged_library_is_not_walked() {
        for state in [
            StubState {
                songs: Mutex::new(Some(7)),
                ..Default::default()
            },
            StubState {
                busy: true,
                ..Default::default()
            },
        ] {
            let told = Told::synced(state);
            assert_eq!(told.cursor(), None);
            let walks = told.walks();
            told.sync().unwrap();
            told.sync().unwrap();
            assert_eq!(told.walks(), walks);

            *told.state.library_modified.lock().unwrap() = Some(3_000);
            told.sync().unwrap();
            assert!(told.walks() > walks, "moved, so walked");
        }
    }

    /// With `koanChanges` out of reach, a copy brought up to date by it is not
    /// walked for a library that has not moved since.
    #[test]
    fn a_copy_up_to_date_is_not_walked_while_changes_are_out_of_reach() {
        let told = Told::synced(StubState::default());
        told.state.albums.lock().unwrap().push((
            "a0003".into(),
            "Album 0003".into(),
            "2024-01-15T10:30:00Z".into(),
        ));
        told.moves("v2", Some(&album_delta("a0003", "Album 0003", &["sa0003"])));
        told.sync().unwrap();
        let walks = told.walks();

        told.state.changes_down.store(true, Ordering::Relaxed);
        told.sync().unwrap();
        assert_eq!(told.walks(), walks);
        assert_eq!(told.cursor().as_deref(), Some("v2"));
    }

    /// An answer this library will not take is left to a walk, so what
    /// follows the library in a sync still runs.
    #[test]
    fn an_answer_the_database_refuses_is_left_to_a_walk() {
        let told = Told::synced(StubState::default());
        told.db
            .conn
            .execute_batch(
                "CREATE TRIGGER refuses BEFORE DELETE ON remote_entries
                 BEGIN SELECT RAISE(ABORT, 'no'); END;",
            )
            .unwrap();
        told.state.albums.lock().unwrap().remove(1);
        told.moves("v2", Some(r#","removed":[{"id":"sa0001"}]"#));
        let walks = told.walks();
        told.sync().unwrap();
        assert!(told.walks() > walks);
        assert_eq!(told.held().len(), 3);
    }

    /// Out of disk part way through, SQLite may end the transaction itself,
    /// and what is written after that lands on its own. Run out at each point
    /// in turn: a renumbered song keeps its row and all that hangs off it,
    /// and the version stays the one the library is at.
    #[test]
    fn running_out_of_disk_part_way_loses_nothing() {
        let fat = "x".repeat(60_000);
        // Ends the path, and credits the song to as many artists as fill
        // pages of their own.
        let artists: Vec<String> = (0..400)
            .map(|i| format!(r#"{{"id":"c{i}","name":"Credited {i}"}}"#))
            .collect();
        let credited = format!(r#"p","artists":[{}],"x":""#, artists.join(","));
        let song = |path: &str, sort_name: &str, artist_sort: &str| {
            format!(
                r#","album":[{{"id":"a0001","name":"Album 0001","artist":"Stub Artist","artistId":"ar1","sortName":"{sort_name}","song":[{{"id":"new","title":"Song a0001","track":1,"suffix":"flac","path":"{path}"}}]}}],"artist":[{{"id":"ar1","name":"Stub Artist","sortName":"{artist_sort}"}}],"removed":[{{"id":"sa0001"}}]"#
            )
        };
        let (mut stopped, mut applied, mut lost) = (0, 0, 0);
        for (what, delta) in [
            ("song", song(&fat, "", "")),
            ("album", song("", &fat, "")),
            ("artist", song("", "", &fat)),
            ("credits", song(&credited, "", "")),
        ] {
            let rooms = if what == "credits" { 0..60 } else { 0..12 };
            for room in rooms.chain([2_000]) {
                let told = Told::synced(StubState::default());
                let conn = &told.db.conn;
                let track = told.track("sa0001");
                let files = tempfile::tempdir().unwrap();
                let file = files.path().join("a");
                std::fs::write(&file, b"x").unwrap();
                queries::set_cached_path(conn, track, file.to_str().unwrap()).unwrap();
                queries::add_favourite(conn, queries::LOCAL_USER, track).unwrap();
                queries::record_play(conn, queries::LOCAL_USER, track, None).unwrap();
                let list =
                    queries::create_playlist(conn, queries::LOCAL_USER, "Mix", None).unwrap();
                queries::add_tracks(conn, list, &[track]).unwrap();

                conn.execute_batch("VACUUM").unwrap();
                let pages: i64 = conn
                    .query_row("PRAGMA page_count", [], |r| r.get(0))
                    .unwrap();
                conn.query_row(
                    &format!("PRAGMA max_page_count = {}", pages + room),
                    [],
                    |_| Ok(()),
                )
                .unwrap();
                told.moves("v2", Some(&delta));
                let done = sync_changes(
                    &told.db,
                    &told.client,
                    &told.server.url(),
                    "u",
                    &|_| {},
                    &AtomicBool::new(false),
                );

                lost += usize::from(matches!(
                    done,
                    Err(SyncError::Db(
                        crate::db::connection::DbError::TransactionLost
                    ))
                ));
                let at = format!("{what}, {room} pages of room: {done:?}");
                let id = if matches!(done, Ok(Some(_))) {
                    applied += 1;
                    assert_eq!(told.cursor().as_deref(), Some("v2"), "{at}");
                    "new"
                } else {
                    stopped += 1;
                    assert_eq!(told.cursor().as_deref(), Some("v1"), "{at}");
                    "sa0001"
                };
                assert_eq!(
                    told.held(),
                    {
                        let mut ids = [id, "sa0000", "sa0002"];
                        ids.sort();
                        ids
                    },
                    "{at}"
                );
                assert_eq!(told.track(id), track, "{at}");
                assert_eq!(
                    queries::load_favourites(conn, queries::LOCAL_USER).unwrap(),
                    HashSet::from([track]),
                    "{at}"
                );
                assert_eq!(
                    queries::play_count(conn, queries::LOCAL_USER, track).unwrap(),
                    1,
                    "{at}"
                );
                let entries: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM playlist_tracks WHERE track_id = ?1",
                        [track],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert_eq!(entries, 1, "{at}");
                assert!(file.exists(), "{at}");
            }
        }
        assert!(
            stopped > 0 && applied > 0 && lost > 0,
            "{stopped} stopped, {lost} of them with the transaction gone, {applied} applied"
        );
    }

    /// What an album or an artist is beyond its songs, not written, is not
    /// lost behind a version that says it was: a walk is left to fetch it.
    #[test]
    fn metadata_not_written_leaves_the_version_behind() {
        for (table, delta) in [
            (
                "albums",
                r#","album":[{"id":"a0001","name":"Album 0001","artist":"Stub Artist","sortName":"bad","song":[{"id":"sa0001","title":"Song a0001","track":1,"suffix":"flac"}]}]"#,
            ),
            (
                "artists",
                r#","artist":[{"id":"ar1","name":"Stub Artist","sortName":"bad"}]"#,
            ),
        ] {
            let told = Told::synced(StubState::default());
            told.db
                .conn
                .execute_batch(&format!(
                    "UPDATE artists SET remote_id = 'ar1' WHERE name = 'Stub Artist';
                     CREATE TRIGGER refuses BEFORE UPDATE ON {table} WHEN NEW.sort_name = 'bad'
                     BEGIN SELECT RAISE(ABORT, 'no'); END;"
                ))
                .unwrap();
            told.moves("v2", Some(delta));
            let applied = sync_changes(
                &told.db,
                &told.client,
                &told.server.url(),
                "u",
                &|_| {},
                &AtomicBool::new(false),
            )
            .unwrap();
            assert!(applied.is_none(), "{table}: left to a walk");
            assert_eq!(told.cursor().as_deref(), Some("v1"), "{table}");
        }
    }

    /// Nor does a walk that could not write it leave a version. The library's
    /// date it does, so one that cannot be written is not walked for ever.
    #[test]
    fn a_walk_that_could_not_write_an_artist_leaves_no_version() {
        let told = Told::synced(StubState::default());
        told.db
            .conn
            .execute_batch(
                "UPDATE artists SET remote_id = 'ar1' WHERE name = 'Stub Artist';
                 CREATE TRIGGER refuses BEFORE UPDATE OF sort_name ON artists
                 BEGIN SELECT RAISE(ABORT, 'no'); END;",
            )
            .unwrap();
        told.moves("v2", None);
        let synced = told.sync().unwrap();
        assert_eq!(synced.library.artists_synced, 0);
        assert_eq!(told.cursor(), None);

        let walks = told.walks();
        told.sync().unwrap();
        assert_eq!(told.walks(), walks);
    }

    /// A pull goes by the library's date for nothing: with no version to ask
    /// since, or no answer, it walks.
    #[test]
    fn a_pull_that_learns_nothing_walks() {
        use crate::helpers::Walk;
        let told = Told::synced(StubState {
            songs: Mutex::new(Some(7)),
            ..Default::default()
        });
        assert_eq!(told.cursor(), None);
        let walks = told.walks();
        told.sync().unwrap();
        assert_eq!(told.walks(), walks, "koan's own goes by the date");
        told.sync_as(Walk::Refresh).unwrap();
        assert!(told.walks() > walks, "no version to ask since");

        let told = Told::synced(StubState::default());
        told.state.changes_down.store(true, Ordering::Relaxed);
        let walks = told.walks();
        told.sync().unwrap();
        assert_eq!(told.walks(), walks, "koan's own goes by the date");
        told.sync_as(Walk::Refresh).unwrap();
        assert!(told.walks() > walks, "no answer");
    }

    /// A server that did not say which extensions it offers is asked what
    /// changed since a version it gave.
    #[test]
    fn a_server_whose_extensions_are_unknown_is_asked_since_its_version() {
        use crate::helpers::{Walk, sync_remote};
        use crate::remote::profile::CHANGES;
        let told = Told::synced(StubState::default());
        *told.state.extensions_status.lock().unwrap() = Some(503);
        let walks = told.walks();
        // Credentials not probed yet.
        let client = SubsonicClient::new(&told.server.url(), "u", "another");
        sync_remote(
            &told.db,
            &client,
            Walk::Refresh,
            &told.server.url(),
            "u",
            &|_| {},
        )
        .unwrap();
        assert_eq!(told.walks(), walks);
        assert_eq!(told.cursor().as_deref(), Some("v1"));

        assert!(client.profile().unwrap().may_offer(CHANGES));

        // One that has no such endpoint has answered: it offers none.
        for status in [404, 501] {
            *told.state.extensions_status.lock().unwrap() = Some(status);
            assert!(!client.profile().unwrap().may_offer(CHANGES), "{status}");
        }
    }

    /// Another process starts a walk while this one waits to hear what
    /// changed: what it hears is not applied over the walk's rows.
    #[test]
    fn a_walk_started_elsewhere_stops_what_changed_being_applied() {
        let told = Told::synced(StubState::default());
        told.state.albums.lock().unwrap().push((
            "a0003".into(),
            "Album 0003".into(),
            "2024-01-15T10:30:00Z".into(),
        ));
        told.moves("v2", Some(&album_delta("a0003", "Album 0003", &["sa0003"])));
        let other = told.elsewhere();
        *told.state.on_changes.lock().unwrap() = Some(Box::new(move || {
            other
                .conn
                .execute(
                    "UPDATE remote_servers SET library_version = NULL, library_cursor = NULL",
                    [],
                )
                .unwrap();
        }));
        let applied = sync_changes(
            &told.db,
            &told.client,
            &told.server.url(),
            "u",
            &|_| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(applied.is_none());
        assert_eq!(told.held().len(), 3);
        assert_eq!(told.cursor(), None);
    }

    /// A walk fetches a page, and before it is written another process walks
    /// a library that has since moved and records its version. The page is
    /// then written over it, so the version goes.
    #[test]
    fn a_stale_page_written_over_another_walk_takes_its_version() {
        let told = Told::synced(StubState::default());
        let (other, state) = (told.elsewhere(), told.state.clone());
        let (url, auth) = (told.server.url(), told.client.auth().clone());
        *told.state.on_songs.lock().unwrap() = Some(Box::new(move || {
            state.albums.lock().unwrap()[1].1 = "Renamed".into();
            *state.version.lock().unwrap() = "v2".into();
            *state.library_modified.lock().unwrap() = Some(2_000);
            crate::helpers::sync_remote(
                &other,
                &SubsonicClient::from_auth(auth),
                crate::helpers::Walk::Always,
                &url,
                "u",
                &|_| {},
            )
            .unwrap();
            assert_eq!(library_cursor(&other, &url).as_deref(), Some("v2"));
        }));
        sync_library(
            &told.db,
            &told.client,
            &told.server.url(),
            "u",
            &|_| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(told.cursor(), None);
        assert_eq!(library_version(&told.db, &told.server.url()), None);

        told.sync().unwrap();
        assert_eq!(told.cursor().as_deref(), Some("v2"), "walked again, alone");
    }

    /// The other way about: another process writes what it fetched earlier
    /// while this one walks, which then does not call the copy exact.
    #[test]
    fn a_walk_another_wrote_into_leaves_no_version() {
        let told = Told::synced(StubState::default());
        let before = StubServer::start(Arc::new(StubState {
            albums: Mutex::new(stub_albums(3)),
            lists_songs: true,
            ..Default::default()
        }));
        told.state.albums.lock().unwrap()[1].1 = "Renamed".into();
        told.moves("v2", None);
        let (other, url) = (told.elsewhere(), told.server.url());
        *told.state.on_artists.lock().unwrap() = Some(Box::new(move || {
            sync_library(
                &other,
                &SubsonicClient::new(&before.url(), "u", "p"),
                &url,
                "u",
                &|_| {},
                &AtomicBool::new(false),
            )
            .unwrap();
        }));
        told.sync().unwrap();
        assert_eq!(told.cursor(), None);

        told.sync().unwrap();
        assert_eq!(told.cursor().as_deref(), Some("v2"), "walked again, alone");
    }

    /// A sync asked for in another process while this one walks waits for it,
    /// and then asks what changed since the version it recorded.
    #[test]
    fn two_processes_told_to_sync_walk_once_between_them() {
        let told = Told::synced(StubState::default());
        told.moves("v2", None);
        let walks = told.walks();
        let ready = told._dir.path().join("ready");
        let child = child_process("sync_child", &told, &ready);
        let started = Arc::new(Mutex::new(None));
        let kept = started.clone();
        *told.state.on_songs.lock().unwrap() = Some(Box::new(move || {
            *kept.lock().unwrap() = Some(spawn_until(child, &ready));
            // From saying so to asking is a few statements.
            std::thread::sleep(Duration::from_secs(2));
        }));
        told.sync_as(crate::helpers::Walk::Always).unwrap();
        let mut child = started.lock().unwrap().take().unwrap();
        assert!(child.wait().unwrap().success());
        assert_eq!(told.walks(), walks + 1);
        assert_eq!(told.cursor().as_deref(), Some("v2"));
    }

    #[test]
    #[ignore = "run by two_processes_told_to_sync_walk_once_between_them"]
    fn sync_child() {
        let var = |name| std::env::var(name).unwrap();
        let db = Database::open(std::path::Path::new(&var("SYNC_DB"))).unwrap();
        let url = var("SYNC_URL");
        let client = SubsonicClient::new(&url, "u", "p");
        std::fs::write(var("SYNC_READY"), "").unwrap();
        crate::helpers::sync_remote(
            &db,
            &client,
            crate::helpers::Walk::Always,
            &url,
            "u",
            &|_| {},
        )
        .unwrap();
        assert_eq!(library_cursor(&db, &url).as_deref(), Some("v2"));
    }

    /// This test binary, to run one ignored test over `told`'s library.
    fn child_process(test: &str, told: &Told, ready: &std::path::Path) -> std::process::Command {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", "--ignored", "--quiet"])
            .arg(format!("remote::sync::tests::{test}"))
            .env("KOAN_CONFIG_DIR", told._dir.path())
            .env("SYNC_DB", told.db.conn.path().unwrap())
            .env("SYNC_URL", told.server.url())
            .env("SYNC_READY", ready);
        child
    }

    fn spawn_until(
        mut child: std::process::Command,
        ready: &std::path::Path,
    ) -> std::process::Child {
        let mut child = child.spawn().unwrap();
        while !ready.exists() {
            assert!(child.try_wait().unwrap().is_none(), "ended early");
            std::thread::sleep(Duration::from_millis(10));
        }
        child
    }

    /// What changed is not applied between two pages of another process's
    /// walk.
    #[test]
    fn nothing_is_applied_between_the_pages_of_another_walk() {
        let told = Told::synced(StubState::default());
        told.moves("v2", Some(""));
        let (other, url) = (told.elsewhere(), told.server.url());
        let client = SubsonicClient::from_auth(told.client.auth().clone());
        let applied = Arc::new(Mutex::new(None));
        let seen = applied.clone();
        *told.state.on_songs.lock().unwrap() = Some(Box::new(move || {
            let changes =
                sync_changes(&other, &client, &url, "u", &|_| {}, &AtomicBool::new(false)).unwrap();
            *seen.lock().unwrap() = Some(changes.is_some());
        }));
        told.sync_as(crate::helpers::Walk::Always).unwrap();
        assert_eq!(*applied.lock().unwrap(), Some(false));
        assert_eq!(told.cursor().as_deref(), Some("v2"));
    }

    /// An answer says the sign-in is good, as any other does.
    #[test]
    fn an_answer_clears_a_refused_sign_in() {
        let told = Told::synced(StubState::default());
        let auth = told.client.auth();
        crate::remote::refusal::observe_error(
            auth,
            &crate::remote::client::SubsonicError::Api {
                code: 40,
                message: "wrong password".into(),
            },
        );
        assert!(crate::remote::refusal::refused(auth));
        told.sync().unwrap();
        assert!(!crate::remote::refusal::refused(auth));
    }

    /// Whatever asks for a walk by clearing the library's date also drops the
    /// version.
    #[test]
    fn clearing_the_date_drops_the_version() {
        let told = Told::synced(StubState::default());
        told.db
            .conn
            .execute("UPDATE remote_servers SET library_version = NULL", [])
            .unwrap();
        assert_eq!(told.cursor(), None);
    }

    /// A listing pulled to refresh it walks a server that cannot say what
    /// changed, whatever date it gives, and asks one that can.
    #[test]
    fn a_pull_walks_only_where_the_server_cannot_say() {
        use crate::helpers::{Walk, sync_remote};
        for tells in [false, true] {
            let (db, _dir) = test_db();
            let state = Arc::new(StubState {
                albums: Mutex::new(stub_albums(3)),
                library_modified: Mutex::new(Some(1_000)),
                lists_songs: true,
                tells,
                version: Mutex::new("v1".into()),
                ..Default::default()
            });
            let server = StubServer::start(state.clone());
            let client = SubsonicClient::new(&server.url(), "u", "p");
            let walks = || state.list_types.lock().unwrap().len();
            let sync = |walk| sync_remote(&db, &client, walk, &server.url(), "u", &|_| {}).unwrap();
            sync(Walk::Always);
            let first = walks();
            sync(Walk::Refresh);
            assert_eq!(walks() > first, !tells, "offers koanChanges: {tells}");
        }
    }

    /// A server that gives no version is walked every time.
    #[test]
    fn a_server_without_a_library_version_is_always_walked() {
        use crate::helpers::{Walk, sync_remote};
        let (db, _dir) = test_db();
        let state = Arc::new(StubState {
            albums: Mutex::new(stub_albums(3)),
            ..Default::default()
        });
        let server = StubServer::start(state.clone());
        let client = SubsonicClient::new(&server.url(), "u", "p");
        let walks = || state.list_types.lock().unwrap().len();

        sync_remote(&db, &client, Walk::IfChanged, &server.url(), "u", &|_| {}).unwrap();
        let first = walks();
        sync_remote(&db, &client, Walk::IfChanged, &server.url(), "u", &|_| {}).unwrap();
        assert!(walks() > first);
    }

    /// Signing out stops a sync of that server where it is and records
    /// nothing as synced; a sync of another server carries on.
    #[test]
    fn a_cancelled_sync_stops_and_records_nothing() {
        use crate::helpers::{Walk, sync_remote};
        let (db, _dir) = test_db();
        let state = Arc::new(StubState {
            albums: Mutex::new(stub_albums(3)),
            lists_songs: true,
            ..Default::default()
        });
        let server = StubServer::start(state.clone());
        let client = SubsonicClient::new(&server.url(), "u", "p");
        let tracks = || -> i64 {
            db.conn
                .query_row("SELECT COUNT(*) FROM tracks", [], |r| r.get(0))
                .unwrap()
        };
        let pages = || state.song_pages.lock().unwrap().len();

        let signed_out = format!("{}/", server.url());
        let cancelled = sync_remote(&db, &client, Walk::Always, &server.url(), "u", &|_| {
            cancel(&signed_out, "U")
        });
        assert!(matches!(cancelled, Err(SyncError::Cancelled)));
        assert_eq!(pages(), 0, "no page asked for after the cancel");
        assert_eq!(tracks(), 0);
        assert_eq!(get_last_sync(&db, &server.url()).unwrap(), None);

        let later = sync_remote(&db, &client, Walk::Always, &server.url(), "u", &|_| {});
        assert!(
            matches!(later, Err(SyncError::Cancelled)),
            "a sync started after leaving the server stops too"
        );
        assert_eq!(pages(), 0);
        assert!(
            !Running::enter(&server.url(), "another")
                .cancel
                .load(Ordering::Relaxed),
            "another account on the server is not the one left"
        );

        resume(&server.url(), "u");
        let other = sync_remote(&db, &client, Walk::Always, &server.url(), "u", &|_| {
            cancel("http://elsewhere.invalid", "u")
        })
        .unwrap();
        assert!(other.library.is_complete());
        assert_eq!(tracks(), 3);
    }

    /// Signing out leaves the device as a new install: the server's tracks,
    /// the account's favourites, history and playlists, the downloads and the
    /// sync record go; local files and playlists read from files stay, and
    /// nothing in the cache is adopted for the next server's tracks.
    #[test]
    fn signing_out_leaves_a_new_install() {
        use crate::helpers::{Walk, adopt_cached_files, forget_server, sync_remote};
        let (db, dir) = test_db();
        let mut cfg = crate::config::Config::default();
        cfg.remote.cache_dir = Some(dir.path().join("cache"));
        let cache = cfg.cache_dir();
        let titles = || -> Vec<String> {
            db.conn
                .prepare("SELECT title FROM tracks ORDER BY title")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };

        let mut local = queries::sample_meta("Local Song", "Local Artist", "Local Album");
        local.path = Some("/music/Local Song.flac".into());
        queries::upsert_track(&db.conn, &local).unwrap();

        let first = StubServer::start(Arc::new(StubState {
            albums: Mutex::new(stub_albums(2)),
            lists_songs: true,
            library_modified: Mutex::new(Some(1_000)),
            ..Default::default()
        }));
        let client = SubsonicClient::new(&first.url(), "u", "p");
        sync_remote(&db, &client, Walk::Always, &first.url(), "u", &|_| {}).unwrap();
        let downloaded: i64 = db
            .conn
            .query_row(
                "SELECT id FROM tracks WHERE remote_id = 'sa0000'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let file = cache.join("Stub Artist/Album 0000/01. Song a0000.flac");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"fLaC").unwrap();
        queries::set_cached_path(&db.conn, downloaded, &file.to_string_lossy()).unwrap();
        std::fs::write(cache.join("unrecorded.flac"), b"fLaC").unwrap();
        queries::add_favourite(&db.conn, queries::LOCAL_USER, downloaded).unwrap();
        let local_id: i64 = db
            .conn
            .query_row("SELECT id FROM tracks WHERE remote_id IS NULL", [], |r| {
                r.get(0)
            })
            .unwrap();
        queries::add_favourite(&db.conn, queries::LOCAL_USER, local_id).unwrap();
        db.conn
            .execute_batch(&format!(
                "INSERT INTO playlists (name, remote_id) VALUES ('Mix', 'pl-1');
                 INSERT INTO playlists (name) VALUES ('Made Here');
                 INSERT INTO playlists (name, source_path) VALUES ('From File', '/music/a.m3u');
                 INSERT INTO play_history (track_id, played_at) VALUES ({local_id}, 1);"
            ))
            .unwrap();
        assert_eq!(titles().len(), 3);

        forget_server(&db, &cfg).unwrap();
        assert_eq!(titles(), vec!["Local Song"], "local files stay");
        assert_eq!(
            std::fs::read_dir(&cache).unwrap().count(),
            0,
            "no download of the last server's is left"
        );
        let playlists: Vec<String> = db
            .conn
            .prepare("SELECT name FROM playlists")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(playlists, vec!["From File"]);
        let plays: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM play_history", [], |r| r.get(0))
            .unwrap();
        assert_eq!(plays, 0);
        assert!(
            queries::load_favourites(&db.conn, queries::LOCAL_USER)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            library_version(&db, &first.url()),
            None,
            "coming back walks the library afresh"
        );

        let second = StubServer::start(Arc::new(StubState {
            albums: Mutex::new(vec![(
                "b0000".into(),
                "Other Album".into(),
                "2024-01-15T10:30:00Z".into(),
            )]),
            lists_songs: true,
            ..Default::default()
        }));
        let client = SubsonicClient::new(&second.url(), "u", "p");
        let synced =
            sync_remote(&db, &client, Walk::IfChanged, &second.url(), "u", &|_| {}).unwrap();
        assert!(synced.library.is_complete());
        assert_eq!(titles(), vec!["Local Song", "Song b0000"]);
        assert_eq!(adopt_cached_files(&db, &cache).unwrap(), 0);
    }

    /// An album missing from the listing is removed only once the server says
    /// it is gone.
    #[test]
    fn an_album_left_out_of_the_listing_is_removed_only_when_gone() {
        let (db, _dir) = test_db();
        let state = Arc::new(StubState {
            albums: Mutex::new(stub_albums(3)),
            ..Default::default()
        });
        let server = StubServer::start(state.clone());
        let client = SubsonicClient::new(&server.url(), "u", "p");
        sync_library(
            &db,
            &client,
            &server.url(),
            "u",
            &|_| {},
            &AtomicBool::new(false),
        )
        .unwrap();

        state.unlisted.lock().unwrap().insert("a0001".into());
        let shifted = sync_library(
            &db,
            &client,
            &server.url(),
            "u",
            &|_| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(shifted.tracks_removed, 0, "still there, only unlisted");

        state
            .albums
            .lock()
            .unwrap()
            .retain(|(id, _, _)| id != "a0001");
        let deleted = sync_library(
            &db,
            &client,
            &server.url(),
            "u",
            &|_| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(deleted.tracks_removed, 1);
    }

    /// A server that lists songs for an empty query is synced in pages of
    /// songs, not one request per album.
    #[test]
    fn a_full_sync_pages_songs_instead_of_fetching_each_album() {
        let (db, _dir) = test_db();
        let state = Arc::new(StubState {
            albums: Mutex::new(stub_albums(1_234)),
            lists_songs: true,
            ..Default::default()
        });
        let server = StubServer::start(state.clone());
        let client = SubsonicClient::new(&server.url(), "u", "p");

        let seen = Mutex::new(Vec::new());
        let result = sync_library(
            &db,
            &client,
            &server.url(),
            "u",
            &|p| seen.lock().unwrap().push(p),
            &AtomicBool::new(false),
        )
        .unwrap();

        assert!(state.album_calls.lock().unwrap().is_empty(), "no getAlbum");
        let mut pages = state.song_pages.lock().unwrap().clone();
        pages.sort();
        pages.dedup();
        assert_eq!(pages[..3], [0, 500, 1000]);
        assert_eq!(result.tracks_synced, 1_234);
        assert_eq!(result.albums_synced, 1_234);
        assert!(result.is_complete());
        assert!(get_last_sync(&db, &server.url()).unwrap().is_some());

        let album: (Option<String>, Option<i32>) = db
            .conn
            .query_row(
                "SELECT al.remote_id, al.total_tracks FROM albums al WHERE al.title = 'Album 0007'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            album,
            (Some("a0007".into()), Some(1)),
            "album metadata comes from the list"
        );

        let seen = seen.into_inner().unwrap();
        let tracks: Vec<&SyncProgress> = seen
            .iter()
            .filter(|p| p.phase == SyncPhase::Tracks)
            .collect();
        assert!(tracks.len() >= 3, "progress at least per page");
        assert!(tracks.iter().all(|p| p.total == Some(1_234)));
        assert_eq!(tracks.last().unwrap().done, 1_234);
        assert_eq!(seen.last().unwrap().phase, SyncPhase::Finishing);
    }

    /// Older servers answer an empty query with nothing. The album walk is
    /// what they get instead.
    #[test]
    fn a_server_that_lists_no_songs_is_synced_album_by_album() {
        let (db, _dir) = test_db();
        let state = Arc::new(StubState {
            albums: Mutex::new(stub_albums(3)),
            ..Default::default()
        });
        let server = StubServer::start(state.clone());
        let client = SubsonicClient::new(&server.url(), "u", "p");

        let result = sync_library(
            &db,
            &client,
            &server.url(),
            "u",
            &|_| {},
            &AtomicBool::new(false),
        )
        .unwrap();

        assert_eq!(state.song_pages.lock().unwrap().clone(), vec![0]);
        assert_eq!(state.album_calls.lock().unwrap().len(), 3);
        assert_eq!(result.tracks_synced, 3);
        assert!(result.is_complete());
    }

    /// A page lost to the network leaves the run incomplete, so the watermark
    /// stays put and the next sync walks the library again.
    #[test]
    fn a_failed_song_page_does_not_advance_last_sync() {
        let (db, _dir) = test_db();
        let state = Arc::new(StubState {
            albums: Mutex::new(stub_albums(1_200)),
            lists_songs: true,
            failing_song_pages: Mutex::new([500].into_iter().collect()),
            ..Default::default()
        });
        let server = StubServer::start(state.clone());
        let client = SubsonicClient::new(&server.url(), "u", "p");

        let result = sync_library(
            &db,
            &client,
            &server.url(),
            "u",
            &|_| {},
            &AtomicBool::new(false),
        )
        .unwrap();

        assert_eq!(result.pages_failed, 1);
        assert!(!result.is_complete());
        assert_eq!(get_last_sync(&db, &server.url()).unwrap(), None);
        let retries = state
            .song_pages
            .lock()
            .unwrap()
            .iter()
            .filter(|&&o| o == 500)
            .count();
        assert_eq!(retries as u32, PAGE_ATTEMPTS);
    }

    #[test]
    fn sync_deduplicates_by_remote_id() {
        let (db, _dir) = test_db();

        // First upsert.
        let meta1 = remote_track_meta("remote-dup", "Original Title", "Artist A", "Album X");
        let id1 = queries::upsert_track(&db.conn, &meta1).unwrap();

        // Second upsert with same remote_id but different metadata.
        let meta2 = remote_track_meta("remote-dup", "Updated Title", "Artist A", "Album X");
        let id2 = queries::upsert_track(&db.conn, &meta2).unwrap();

        // Should be the same row (dedup by remote_id).
        assert_eq!(id1, id2, "same remote_id should resolve to same track row");

        // Verify the metadata was updated.
        let row = queries::get_track_row(&db.conn, id2)
            .unwrap()
            .expect("track should exist");
        assert_eq!(row.title, "Updated Title");
        assert_eq!(row.remote_id.as_deref(), Some("remote-dup"));

        // Verify only one track exists.
        let stats = queries::library_stats(&db.conn).unwrap();
        assert_eq!(
            stats.total_tracks, 1,
            "should have exactly 1 track after dedup"
        );
    }

    /// A koan server once published row ids and now publishes UUIDs; any
    /// server that rescans can renumber. A re-sync keeps the row, and with it
    /// the history and the favourite, rather than adding a second copy.
    #[test]
    fn resyncing_a_track_under_a_new_server_id_keeps_one_row() {
        let (db, _dir) = test_db();
        let before = remote_track_meta("46215", "Archangel", "Burial", "Untrue");
        let row = queries::upsert_synced_track(&db.conn, &before, &HashSet::from(["46215".into()]))
            .unwrap();
        queries::add_favourite(&db.conn, queries::LOCAL_USER, row).unwrap();

        let uid = "0199a0b2-7c4e-7d3a-9f1b-2c3d4e5f6a7b";
        let after = remote_track_meta(uid, "Archangel", "Burial", "Untrue");
        let again =
            queries::upsert_synced_track(&db.conn, &after, &HashSet::from([uid.into()])).unwrap();

        assert_eq!(again, row, "the same row, not a second copy");
        assert_eq!(queries::library_stats(&db.conn).unwrap().total_tracks, 1);
        let (remote_id, album, artist): (String, String, String) = db
            .conn
            .query_row(
                "SELECT t.remote_id, al.remote_id, ar.remote_id FROM tracks t
                 JOIN albums al ON al.id = t.album_id JOIN artists ar ON ar.id = t.artist_id",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(remote_id, uid);
        assert_eq!(album, format!("album-of-{uid}"));
        assert_eq!(artist, format!("artist-of-{uid}"));
        let adopted: String = db
            .conn
            .query_row("SELECT uid FROM tracks WHERE id = ?1", [row], |r| r.get(0))
            .unwrap();
        assert_eq!(adopted, uid, "the row takes the server's uid");
        let favourites = queries::load_favourites(&db.conn, queries::LOCAL_USER).unwrap();
        assert_eq!(
            favourites,
            HashSet::from([row]),
            "the favourite stays with the row"
        );
    }

    /// Two entries a server lists with the same tags are two tracks, however
    /// alike: the second is not taken for the first under an old id.
    #[test]
    fn identical_entries_in_one_sync_stay_two_rows() {
        let (db, _dir) = test_db();
        let mut seen = HashSet::new();
        for id in ["dup-1", "dup-2"] {
            seen.insert(id.to_string());
            queries::upsert_synced_track(
                &db.conn,
                &remote_track_meta(id, "Archangel", "Burial", "Untrue"),
                &seen,
            )
            .unwrap();
        }
        assert_eq!(queries::library_stats(&db.conn).unwrap().total_tracks, 2);
    }
}
