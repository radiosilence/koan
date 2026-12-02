//! Playlists beyond the database: keeping them in step with the server, and
//! writing them out as files.
//!
//! The database module owns what a playlist *is*. This owns what happens to it
//! next — which is either a Subsonic call or an M3U8 on disk.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::config::Config;
use crate::db::connection::{Database, DbError};
use crate::db::queries;
use crate::helpers::subsonic_client;
use crate::player::commands::PlayerCommand;
use crate::player::state::{QueueItemId, SharedPlayerState};
use crate::remote::client::{SubsonicClient, SubsonicError, SubsonicPlaylist};

/// Each playlist's earlier states, for undo and redo.
///
/// The queue keeps its own (`player::undo`); this is the same for playlists,
/// held by whoever edits them. An edit records the playlist as it was first;
/// undoing puts that back exactly, entry ids included, so a queue following
/// the playlist stays locked to it. Per playlist, so undoing in one never
/// reaches into another, and in memory: it lasts the session, as the queue's
/// does.
#[derive(Default)]
pub struct PlaylistHistory {
    steps: parking_lot::Mutex<HashMap<i64, Steps>>,
}

#[derive(Default)]
struct Steps {
    undo: Vec<Step>,
    redo: Vec<Step>,
}

/// A playlist's entries as they were, and whether the edit was a shuffle,
/// so the shuffles on top can be counted.
struct Step {
    entries: Vec<(i64, i64)>,
    shuffle: bool,
}

/// How many edits back a playlist can go, as the queue's history.
const HISTORY_DEPTH: usize = 100;

/// A playlist as it was before an edit, recorded once the edit has landed.
pub struct Before {
    id: i64,
    entries: Vec<(i64, i64)>,
    shuffle: bool,
}

impl PlaylistHistory {
    /// The playlist as it is now, taken before an edit.
    pub fn before(conn: &rusqlite::Connection, id: i64) -> Result<Before, DbError> {
        Ok(Before {
            id,
            entries: queries::entry_snapshot(conn, id)?,
            shuffle: false,
        })
    }

    /// Make `change` to playlist `id` and record it for undo. The playlist as
    /// it was is read in the same transaction as the change, so no other
    /// writer's edit can fall between the two and be undone with this one. A
    /// change that fails is rolled back and never recorded.
    pub fn edit<T, E: From<DbError> + From<rusqlite::Error>>(
        &self,
        conn: &rusqlite::Connection,
        id: i64,
        change: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        self.edit_as(conn, id, false, change)
    }

    /// `edit`, saying whether the change is a shuffle of the playlist's order.
    pub fn edit_as<T, E: From<DbError> + From<rusqlite::Error>>(
        &self,
        conn: &rusqlite::Connection,
        id: i64,
        shuffle: bool,
        change: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        let (before, out) = queries::atomically(conn, || {
            let before = Before {
                shuffle,
                ..Self::before(conn, id)?
            };
            Ok::<_, E>((before, change()?))
        })?;
        self.record(before);
        Ok(out)
    }

    /// After an edit has landed: the playlist as it was before. An edit that
    /// failed is never recorded, so undo has nothing to step over. A new edit
    /// forgets what had been undone.
    pub fn record(&self, before: Before) {
        let mut steps = self.steps.lock();
        let steps = steps.entry(before.id).or_default();
        steps.undo.push(Step {
            entries: before.entries,
            shuffle: before.shuffle,
        });
        if steps.undo.len() > HISTORY_DEPTH {
            steps.undo.remove(0);
        }
        steps.redo.clear();
    }

    /// How many shuffles undo would take back from playlist `id` before
    /// reaching any other edit.
    pub fn shuffles_on_top(&self, id: i64) -> u32 {
        self.steps.lock().get(&id).map_or(0, |steps| {
            steps.undo.iter().rev().take_while(|s| s.shuffle).count() as u32
        })
    }

    /// Back one edit. Whether there was one.
    pub fn undo(&self, conn: &rusqlite::Connection, id: i64) -> Result<bool, DbError> {
        self.step(conn, id, true)
    }

    /// Forward one undone edit. Whether there was one.
    pub fn redo(&self, conn: &rusqlite::Connection, id: i64) -> Result<bool, DbError> {
        self.step(conn, id, false)
    }

    fn step(&self, conn: &rusqlite::Connection, id: i64, back: bool) -> Result<bool, DbError> {
        let mut all = self.steps.lock();
        let steps = all.entry(id).or_default();
        let target = if back {
            steps.undo.pop()
        } else {
            steps.redo.pop()
        };
        let Some(target) = target else {
            return Ok(false);
        };
        let restored = queries::atomically(conn, || {
            let now = queries::entry_snapshot(conn, id)?;
            queries::restore_entries(conn, id, &target.entries)?;
            Ok::<_, DbError>(now)
        });
        let now = match restored {
            Ok(now) => now,
            Err(e) => {
                // Nothing moved, so the step stays where it was.
                if back {
                    steps.undo.push(target)
                } else {
                    steps.redo.push(target)
                }
                return Err(e);
            }
        };
        // Undoing a shuffle leaves a shuffle to redo, and back again.
        let now = Step {
            entries: now,
            shuffle: target.shuffle,
        };
        if back {
            steps.redo.push(now)
        } else {
            steps.undo.push(now)
        }
        Ok(true)
    }
}

#[cfg(test)]
mod history_tests {
    use super::*;
    use crate::db::queries::{LOCAL_USER, sample_meta, upsert_track};

    #[test]
    fn undo_and_redo_walk_a_playlists_edits() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "on").unwrap();
        crate::db::schema::create_tables(&conn).unwrap();
        let (a, b) = (
            upsert_track(&conn, &sample_meta("A", "Artist", "X")).unwrap(),
            upsert_track(&conn, &sample_meta("B", "Artist", "X")).unwrap(),
        );
        let id = queries::create_playlist(&conn, LOCAL_USER, "Mix", None).unwrap();
        let history = PlaylistHistory::default();

        let before = PlaylistHistory::before(&conn, id).unwrap();
        queries::add_tracks(&conn, id, &[a, b]).unwrap();
        history.record(before);
        let full = queries::entry_snapshot(&conn, id).unwrap();
        let before = PlaylistHistory::before(&conn, id).unwrap();
        queries::remove_entries(&conn, id, &[full[0].0]).unwrap();
        history.record(before);

        assert!(history.undo(&conn, id).unwrap());
        assert_eq!(queries::entry_snapshot(&conn, id).unwrap(), full);
        assert!(history.undo(&conn, id).unwrap());
        assert!(queries::entry_snapshot(&conn, id).unwrap().is_empty());
        assert!(!history.undo(&conn, id).unwrap(), "nothing further back");

        assert!(history.redo(&conn, id).unwrap());
        assert_eq!(queries::entry_snapshot(&conn, id).unwrap(), full);
    }

    #[test]
    fn shuffles_on_top_count_until_another_edit() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "on").unwrap();
        crate::db::schema::create_tables(&conn).unwrap();
        let (a, b) = (
            upsert_track(&conn, &sample_meta("A", "Artist", "X")).unwrap(),
            upsert_track(&conn, &sample_meta("B", "Artist", "X")).unwrap(),
        );
        let id = queries::create_playlist(&conn, LOCAL_USER, "Mix", None).unwrap();
        let history = PlaylistHistory::default();
        let swap = || -> Result<(), DbError> {
            let mut order: Vec<i64> = queries::entry_snapshot(&conn, id)?
                .into_iter()
                .map(|e| e.0)
                .collect();
            order.reverse();
            queries::reorder_entries(&conn, id, &order)
        };

        history
            .edit(&conn, id, || queries::add_tracks(&conn, id, &[a, b]))
            .unwrap();
        assert_eq!(history.shuffles_on_top(id), 0);
        history.edit_as(&conn, id, true, swap).unwrap();
        history.edit_as(&conn, id, true, swap).unwrap();
        assert_eq!(history.shuffles_on_top(id), 2);

        history.undo(&conn, id).unwrap();
        assert_eq!(history.shuffles_on_top(id), 1);
        history.redo(&conn, id).unwrap();
        assert_eq!(
            history.shuffles_on_top(id),
            2,
            "a redone shuffle counts again"
        );

        history.edit(&conn, id, swap).unwrap();
        assert_eq!(history.shuffles_on_top(id), 0, "another edit on top");
    }

    #[test]
    fn an_edit_that_fails_is_rolled_back_and_not_recorded() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "on").unwrap();
        crate::db::schema::create_tables(&conn).unwrap();
        let a = upsert_track(&conn, &sample_meta("A", "Artist", "X")).unwrap();
        let id = queries::create_playlist(&conn, LOCAL_USER, "Mix", None).unwrap();
        let history = PlaylistHistory::default();

        let failed = history.edit(&conn, id, || {
            queries::add_tracks(&conn, id, &[a])?;
            queries::add_tracks(&conn, id, &[a + 100])
        });
        assert!(matches!(failed, Err(DbError::MissingTracks(_))));
        assert!(queries::entry_snapshot(&conn, id).unwrap().is_empty());
        assert!(!history.undo(&conn, id).unwrap(), "nothing was recorded");

        history
            .edit(&conn, id, || queries::add_tracks(&conn, id, &[a]))
            .unwrap();
        assert!(history.undo(&conn, id).unwrap());
        assert!(queries::entry_snapshot(&conn, id).unwrap().is_empty());
    }
}

/// The queue, and the playlist or record it is still exactly.
///
/// While the two match, the queue *follows* a playlist: an edit there is an
/// edit here, quietly. The moment you rearrange the queue yourself or add to
/// it, they stop matching and the playlist becomes a document you are editing
/// rather than the thing you are listening to.
///
/// A record cannot be edited, so locking to one buys no following — only the
/// ability to say what you are listening to, which is worth saying.
///
/// Derived rather than tracked: there is no flag to keep in sync, nothing to
/// persist and nothing to migrate, and it cannot get stuck, because a queue
/// that stops matching stops being locked and one that happens to match again
/// is locked again. Playing a playlist shuffled scrambles the order on purpose,
/// so that queue is not locked.
pub fn queue_lock(db: &Database, state: &SharedPlayerState) -> Option<QueueLock> {
    let (items, _) = state.snapshot_playlist();
    if items.is_empty() {
        return None;
    }

    // Every item has to have come from the same playlist. One that did not —
    // played next, dropped in — is the queue having diverged.
    let entry_ids: Vec<i64> = items.iter().filter_map(|i| i.playlist_entry_id).collect();
    if entry_ids.len() == items.len()
        && let Ok(Some(playlist_id)) = queries::playlist_of_entry(&db.conn, entry_ids[0])
        && queries::playlist_entry_ids(&db.conn, playlist_id).is_ok_and(|ids| ids == entry_ids)
    {
        return Some(QueueLock::Playlist(playlist_id));
    }

    // A record needs no provenance of its own: an album *is* an ordered set of
    // tracks in the library, so the queue being that album is a question about
    // the tracks it holds. Which means this works for a queue restored from a
    // previous session, where nothing remembers where it came from.
    let track_ids: Vec<i64> = items.iter().filter_map(|i| i.db_id).collect();
    if track_ids.len() != items.len() {
        return None;
    }
    let album_id = queries::get_track_row(&db.conn, track_ids[0])
        .ok()
        .flatten()?
        .album_id?;
    let album: Vec<i64> = queries::tracks_for_album(&db.conn, album_id)
        .ok()?
        .into_iter()
        .map(|t| t.id)
        .collect();
    (album == track_ids).then_some(QueueLock::Album(album_id))
}

/// What the queue still is, when it is still something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueLock {
    Playlist(i64),
    Album(i64),
}

/// What a reconciliation did.
#[derive(Debug, Default, Clone, Copy)]
pub struct PlaylistSync {
    /// Playlists taken from the server, new or updated.
    pub pulled: usize,
    /// Playlists sent to the server, new or updated.
    pub pushed: usize,
}

/// Whether the queue is still exactly this playlist.
pub fn locked_to(db: &Database, state: &SharedPlayerState, playlist_id: i64) -> bool {
    queue_lock(db, state) == Some(QueueLock::Playlist(playlist_id))
}

/// Make the queue follow a playlist that has just been edited.
///
/// Only when the queue was still exactly that playlist beforehand —
/// `was_locked` is read *before* the edit lands, because afterwards the two
/// no longer match and every queue would look diverged.
///
/// The edit is applied to the queue rather than the queue being rebuilt
/// from the playlist: entries that survived keep their queue items, and
/// with them their ids, what has played, what is mid-download and what the
/// cursor is pointing at.
pub fn follow_edit(
    db: &Database,
    state: &SharedPlayerState,
    playlist_id: i64,
    was_locked: bool,
    send: &dyn Fn(PlayerCommand),
) {
    if !was_locked {
        return;
    }
    let Ok(entries) = queries::playlist_entries(&db.conn, playlist_id) else {
        return;
    };
    let (items, _) = state.snapshot_playlist();
    let mut cmds = Vec::new();

    // Queue items whose entry has gone from the playlist.
    let live: std::collections::HashSet<i64> = entries.iter().map(|e| e.id).collect();
    let doomed: Vec<QueueItemId> = items
        .iter()
        .filter(|i| i.playlist_entry_id.is_none_or(|e| !live.contains(&e)))
        .map(|i| i.id)
        .collect();
    if !doomed.is_empty() {
        cmds.push(PlayerCommand::RemoveFromPlaylistBatch(doomed.clone()));
    }

    // Entries the queue has never seen.
    let known: HashMap<i64, QueueItemId> = items
        .iter()
        .filter_map(|i| i.playlist_entry_id.map(|e| (e, i.id)))
        .collect();
    let missing: Vec<&queries::PlaylistEntry> = entries
        .iter()
        .filter(|e| !known.contains_key(&e.id))
        .collect();
    let mut added = HashMap::new();
    // The queue's order once the removals and additions have landed.
    let mut landed: Vec<QueueItemId> = items
        .iter()
        .map(|i| i.id)
        .filter(|id| !doomed.contains(id))
        .collect();
    if !missing.is_empty() {
        let track_ids: Vec<i64> = missing.iter().map(|e| e.track.id).collect();
        let rows = queries::tracks_by_ids(&db.conn, &track_ids).unwrap_or_default();
        let mut new_items = crate::helpers::playlist_items_for_tracks(db, &rows);
        for (item, entry) in new_items.iter_mut().zip(&missing) {
            item.playlist_entry_id = Some(entry.id);
            added.insert(entry.id, item.id);
        }
        if !new_items.is_empty() {
            landed.extend(new_items.iter().map(|i| i.id));
            cmds.push(PlayerCommand::AddToPlaylist(new_items));
        }
    }

    // Then the order, which is what puts the new arrivals in their places —
    // they were appended, because that is the only thing an add can do.
    let order: Vec<QueueItemId> = entries
        .iter()
        .filter_map(|e| known.get(&e.id).or_else(|| added.get(&e.id)).copied())
        .collect();
    if !order.is_empty() && order != landed {
        cmds.push(PlayerCommand::ReorderPlaylist(order));
    }

    // One playlist edit is one step of the queue's undo.
    if cmds.is_empty() {
        return;
    }
    send(PlayerCommand::BeginUndoBatch);
    for cmd in cmds {
        send(cmd);
    }
    send(PlayerCommand::EndUndoBatch);
}

/// Reconcile playlists with the server, both directions.
///
/// Unlike favourites, a playlist has an order, so this is not a union. Each
/// side's change is judged against its own record: the server's `changed`
/// against the stamp it had at the last sync, the local `changed_at` against
/// the one that sync covered. Only one side moved: that side wins. Both moved:
/// last writer wins on `changed`. Neither: nothing is fetched at all. A pull
/// whose local copy is edited or pushed between the decision and the store
/// is left for the next sync to weigh again.
///
/// Playlists that have never been to the server are created there. Ones the
/// server no longer has are dropped locally: deleting a playlist on Navidrome
/// and having it reappear on the next sync would make deletion impossible.
/// Missing from the listing is not enough for that, since a listing can come
/// back short or empty: the server is asked for each one, and only one it
/// answers "not found" for (error 70) is dropped. Playlists tied to another
/// server or account are first made local again, so signing in somewhere else
/// never reads them as deleted.
///
/// A server copy can name songs the library does not have — ones a library
/// sync has not reached, or ones the server lists in no album. The local copy
/// holds the rest; a push puts those songs back where they were (see
/// [`keep_unknown`]), so koan never deletes on the server an entry it could
/// not show, and the songs fill in here once the library has them (see
/// [`fill_missing_songs`]).
pub fn reconcile_playlists(
    db: &Database,
    client: &SubsonicClient,
    url: &str,
    username: &str,
) -> PlaylistSync {
    let mut out = PlaylistSync::default();
    let account = account_key(url, username);

    // Read before the listing: a reorder made or sent after this point is
    // newer than the listing's order, which is then not adopted.
    let order_generation = ORDER_GENERATION.load(Ordering::Acquire);
    let remote = match client.get_playlists() {
        Ok(lists) => lists,
        Err(e) => {
            log::warn!("could not fetch playlists from the server: {e}");
            return out;
        }
    };

    match queries::detach_playlists_from_other_accounts(&db.conn, &account) {
        Ok(0) => {}
        Ok(n) => log::info!("{n} playlists belonged to another server; keeping them as local"),
        Err(e) => {
            log::warn!("could not check which server playlists belong to: {e}");
            return out;
        }
    }

    // Only playlists this user owns are ours to write back. A public playlist
    // belonging to someone else is still worth having locally, but pushing our
    // copy of it would be editing their playlist.
    let mut seen_remote_ids = Vec::new();

    let mut pulls = Vec::new();
    for summary in &remote {
        seen_remote_ids.push(summary.id.clone());
        let local = match queries::playlist_by_remote_id(&db.conn, &summary.id) {
            Ok(local) => local,
            Err(e) => {
                log::warn!("could not look up playlist {}: {e}", summary.name);
                continue;
            }
        };
        // A read-only playlist (a smart one on the server) is pulled and
        // never pushed, whoever owns it.
        let ours = !summary.readonly
            && summary
                .owner
                .as_deref()
                .is_none_or(|owner| owner == username);

        if let Some(local) = &local {
            let server_moved = summary.changed.as_deref() != local.remote_changed.as_deref();
            let local_moved = ours && local.unsynced();
            if local_moved
                && (!server_moved || newer(&local.changed_at, summary.changed.as_deref()))
            {
                if push(db, client, &account, local.id).is_ok() {
                    out.pushed += 1;
                }
                continue;
            }
            if !server_moved && !local_moved {
                continue;
            }
        }

        pulls.push((summary, local));
    }

    // Fetched in the lanes one server gets, then stored in the listing's
    // order, a chunk at a time: a phone holds a chunk or two of songs, not
    // every playlist's, and a playlist is stored soon after the decision to
    // pull it. The next chunk is fetched while this one is stored, so the
    // network is not left idle meanwhile.
    let fetch = |chunk: &[(&SubsonicPlaylist, Option<queries::PlaylistRow>)]| {
        let ids: Vec<&str> = chunk.iter().map(|(s, _)| s.id.as_str()).collect();
        crate::remote::lanes::in_lanes(&ids, &AtomicBool::new(false), |id| client.get_playlist(id))
    };
    let chunks: Vec<_> = pulls.chunks(PULL_CHUNK).collect();
    std::thread::scope(|scope| {
        let mut next = chunks.first().map(|&c| scope.spawn(move || fetch(c)));
        for (n, chunk) in chunks.iter().enumerate() {
            let fetched = match next.take().map(|fetching| fetching.join()) {
                Some(Ok(fetched)) => fetched,
                Some(Err(panic)) => std::panic::resume_unwind(panic),
                None => Vec::new(),
            };
            next = chunks.get(n + 1).map(|&c| scope.spawn(move || fetch(c)));
            store_chunk(db, &account, chunk, fetched, &mut out);
        }
    });

    // A playlist we hold a server id for that the server no longer lists was
    // deleted there.
    let held = match queries::list_playlists(&db.conn, queries::LOCAL_USER) {
        Ok(lists) => lists,
        Err(e) => {
            log::warn!("could not list playlists to check for deletions: {e}");
            Vec::new()
        }
    };
    for local in &held {
        let Some(remote_id) = local.remote_id.as_deref() else {
            continue;
        };
        if seen_remote_ids.iter().any(|seen| seen == remote_id) {
            continue;
        }
        match client.get_playlist(remote_id) {
            Err(SubsonicError::Api { code: 70, .. }) => {
                if let Err(e) = queries::delete_playlist(&db.conn, local.id) {
                    log::warn!("could not delete playlist {}: {e}", local.name);
                }
            }
            Ok(_) => log::info!(
                "playlist {} was missing from the listing but still exists",
                local.name
            ),
            Err(e) => log::warn!(
                "could not confirm playlist {} was deleted ({e}); keeping it",
                local.name
            ),
        }
    }

    for local in
        queries::playlists_without_remote(&db.conn, queries::LOCAL_USER).unwrap_or_default()
    {
        if push(db, client, &account, local.id).is_ok() {
            out.pushed += 1;
        }
    }

    sync_order(db, client, &remote, order_generation);
    fill_missing_songs(db);
    out
}

/// A reorder made here that the server has not had yet. In memory: a reorder
/// made offline and then a restart before the next sync gives way to the
/// server's order, as an edit from another device would.
static ORDER_UNSENT: AtomicBool = AtomicBool::new(false);

/// A server being left: the reorder not yet sent is dropped with the
/// playlists it names, so the next account's order is adopted, not
/// overwritten.
pub(crate) fn forget_unsent_order() {
    let _lane = ORDER_LANE.lock();
    ORDER_UNSENT.store(false, Ordering::Relaxed);
}

/// Held while a reorder is written, while a sync adopts the server's order,
/// and while a send reads the order and settles, never across a request: a
/// reorder waits only for the database, never for the network.
static ORDER_LANE: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

/// Held across a send's request, so two sends land in the order they were
/// made. Only another send waits on it.
static SEND_LANE: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

/// A send is on its way to the server: a sync does not adopt a listing
/// meanwhile, since the server may not have the order yet.
static ORDER_SENDING: AtomicBool = AtomicBool::new(false);

/// Moved by every reorder written here and every send. A sync adopts the
/// server's listing only if this has not moved since the listing was asked
/// for: otherwise the listing predates an order this device has since made
/// or sent, and adopting it would undo that until the next sync.
static ORDER_GENERATION: AtomicU64 = AtomicU64::new(0);

/// The sidebar's order and the server's, on a server that keeps one
/// (`koanPlaylistOrder`): a reorder not yet sent is sent, otherwise the
/// listing's order is adopted. Playlists either side lacks keep their places.
fn sync_order(
    db: &Database,
    client: &SubsonicClient,
    listing: &[SubsonicPlaylist],
    listed_at: u64,
) {
    let keeps_order = crate::remote::profile::for_auth(client.auth())
        .is_some_and(|p| p.offers(crate::remote::profile::PLAYLIST_ORDER));
    if !keeps_order {
        return;
    }
    let lane = ORDER_LANE.lock();
    if ORDER_UNSENT.load(Ordering::Relaxed) {
        drop(lane);
        send_order(db, client);
        return;
    }
    if ORDER_SENDING.load(Ordering::Relaxed)
        || ORDER_GENERATION.load(Ordering::Acquire) != listed_at
    {
        return;
    }
    let order: Vec<String> = listing.iter().map(|p| p.id.clone()).collect();
    match queries::adopt_server_playlist_order(&db.conn, &order) {
        Ok(true) => queries::library_written(),
        Ok(false) => {}
        Err(e) => log::warn!("could not adopt the server's playlist order: {e}"),
    }
}

/// Send the sidebar's order as it stands, if a reorder has not been sent:
/// read under [`ORDER_LANE`], sent under [`SEND_LANE`] alone, so a reorder
/// or a sync never waits for the request. A failure leaves it unsent for
/// the next sync.
fn send_order(db: &Database, client: &SubsonicClient) {
    let _send = SEND_LANE.lock();
    let ids = {
        let _lane = ORDER_LANE.lock();
        if !ORDER_UNSENT.swap(false, Ordering::Relaxed) {
            return;
        }
        ORDER_SENDING.store(true, Ordering::Relaxed);
        queries::remote_playlist_order(&db.conn)
    };
    let sent = ids
        .map_err(|e| e.to_string())
        .and_then(|ids| client.set_playlist_order(&ids).map_err(|e| e.to_string()));
    let _lane = ORDER_LANE.lock();
    ORDER_SENDING.store(false, Ordering::Relaxed);
    match sent {
        Ok(()) => {
            ORDER_GENERATION.fetch_add(1, Ordering::AcqRel);
        }
        Err(e) => {
            log::warn!("could not send the playlist order to the server: {e}");
            ORDER_UNSENT.store(true, Ordering::Relaxed);
        }
    }
}

/// Set where the playlists sit in the sidebar, in the order given, and send
/// it to a server that keeps the account's order. What every app's reorder
/// goes through.
pub fn reorder(db: &Database, ids: &[i64]) -> Result<(), DbError> {
    {
        // Marked unsent with the write, under the lane: a sync taking the
        // lane after it sends this order rather than adopting the server's.
        let _lane = ORDER_LANE.lock();
        ORDER_UNSENT.store(true, Ordering::Relaxed);
        ORDER_GENERATION.fetch_add(1, Ordering::AcqRel);
        queries::reorder_playlists(&db.conn, ids)?;
    }
    push_order();
    Ok(())
}

/// A server setting `user`'s playlist order from a client's list. When this
/// server is itself signed in upstream as that account, the order is marked
/// unsent with its write, under the lane, and sent on, so a sync of this
/// server's own never adopts the upstream order over it.
pub fn set_account_order(db: &Database, user: i64, ids: &[i64]) -> Result<(), DbError> {
    let upstream = matches!(queries::auth::is_local_user(&db.conn, user), Ok(true));
    {
        let _lane = ORDER_LANE.lock();
        if upstream {
            ORDER_UNSENT.store(true, Ordering::Relaxed);
            ORDER_GENERATION.fetch_add(1, Ordering::AcqRel);
        }
        queries::set_account_playlist_order(&db.conn, user, ids)?;
    }
    if upstream {
        push_order();
    }
    Ok(())
}

/// Send the sidebar's order to the server in the background, if it keeps one.
/// The send reads the order when it goes, so a burst of reorders sends the
/// last.
pub fn push_order() {
    let cfg = Config::cached();
    // Signed out, a reorder is this device's alone: the account's order is
    // adopted at the next sign-in rather than overwritten by it.
    let Some(client) = cfg.remote.enabled.then(|| subsonic_client(&cfg)).flatten() else {
        ORDER_UNSENT.store(false, Ordering::Relaxed);
        return;
    };
    ORDER_UNSENT.store(true, Ordering::Relaxed);
    std::thread::Builder::new()
        .name("koan-playlist-order".into())
        .spawn(move || {
            let keeps_order = crate::remote::profile::for_auth(client.auth())
                .is_some_and(|p| p.offers(crate::remote::profile::PLAYLIST_ORDER));
            if !keeps_order {
                return;
            }
            let Ok(db) = crate::db::pool::shared().get() else {
                return;
            };
            send_order(&db, &client);
        })
        .ok();
}

/// Stores a chunk of pulled playlists in the listing's order: each one as
/// the server has it, unless it changed here since the pull was decided.
fn store_chunk(
    db: &Database,
    account: &str,
    chunk: &[(&SubsonicPlaylist, Option<queries::PlaylistRow>)],
    fetched: Vec<Option<Result<crate::remote::client::SubsonicPlaylistFull, SubsonicError>>>,
    out: &mut PlaylistSync,
) {
    for ((summary, local), full) in chunk.iter().zip(fetched) {
        let Some(full) = full else { continue };
        let (summary, local) = (*summary, local.as_ref());
        let full = match full {
            Ok(full) => full,
            Err(e) => {
                log::warn!("could not fetch playlist {}: {e}", summary.id);
                continue;
            }
        };

        let remote_song_ids: Vec<String> = full.entry.iter().map(|s| s.id.clone()).collect();
        let track_ids = match queries::track_ids_for_remote_ids(&db.conn, &remote_song_ids) {
            Ok(ids) => ids,
            Err(e) => {
                log::warn!("could not read playlist {}: {e}", summary.name);
                continue;
            }
        };
        let unknown = track_ids.iter().filter(|t| t.is_none()).count();
        if unknown > 0 {
            log::info!(
                "playlist {}: {unknown} of {} songs are not in the library; \
             they stay on the server",
                summary.name,
                track_ids.len()
            );
        }
        let record = queries::ServerSongs::from_lookup(remote_song_ids, &track_ids);
        let track_ids: Vec<i64> = track_ids.into_iter().flatten().collect();

        // A push in flight records what it did only once the server has
        // answered: one of this playlist (`push_lock`), or one creating a
        // playlist there that this listing may already hold (`CREATING`),
        // is waited for, so the check below sees what it wrote.
        let lock = match local {
            Some(local) => push_lock(local.id),
            None => CREATING.clone(),
        };
        let _push = lock.lock();
        // All of it or none: a copy renamed but not refilled, or refilled but
        // not marked synced, would push back as an edit nobody made.
        let stored = queries::atomically(&db.conn, || {
            // Edited here, made here from another listing, or pushed (which
            // moves the synced stamp, not the revision) since it was
            // decided to pull it: the next sync weighs it again rather than
            // writing over the edit.
            let now = queries::playlist_by_remote_id(&db.conn, &summary.id)?;
            if !as_decided(now.as_ref(), local) {
                return Ok(false);
            }
            let id = match local {
                Some(local) => local.id,
                None => queries::create_playlist(
                    &db.conn,
                    queries::LOCAL_USER,
                    &summary.name,
                    summary.comment.as_deref(),
                )?,
            };
            queries::rename_playlist(&db.conn, id, &summary.name)?;
            queries::set_playlist_readonly(&db.conn, id, summary.readonly)?;
            queries::set_playlist_remote(
                &db.conn,
                id,
                &summary.id,
                summary.owner.as_deref(),
                summary.public,
                account,
            )?;
            queries::merge_server_tracks(&db.conn, id, &track_ids)?;
            queries::set_playlist_server_songs(&db.conn, id, &record)?;
            // The rename stamped the local copy as changed; this is the
            // server's copy, so what is here now is what the server has.
            queries::mark_playlist_synced(&db.conn, id, summary.changed.as_deref(), None)?;
            Ok::<_, DbError>(true)
        });
        match stored {
            Ok(true) => out.pulled += 1,
            Ok(false) => log::info!(
                "playlist {} changed while syncing; left for the next sync",
                summary.name
            ),
            Err(e) => log::warn!("could not store playlist {}: {e}", summary.name),
        }
    }
}

/// Whether a playlist's row is still as it was when its pull was decided:
/// the same row, not edited here (`revision`), not pushed (`synced_revision`,
/// `remote_changed`). A pull that finds it moved is left for the next sync.
fn as_decided(now: Option<&queries::PlaylistRow>, decided: Option<&queries::PlaylistRow>) -> bool {
    let seen = |p: &queries::PlaylistRow| {
        (
            p.id,
            p.revision,
            p.synced_revision,
            p.remote_changed.clone(),
        )
    };
    now.map(seen) == decided.map(seen)
}

/// Playlists fetched and stored together: a few rounds of the lanes.
const PULL_CHUNK: usize = crate::remote::lanes::LANES * 4;

/// Put the songs a server copy named that the library lacked into their
/// places once the library has them.
///
/// The record (see [`queries::ServerSongs`]) is the server's copy as of the
/// last pull or push; a playlist whose copy has moved on either side since is
/// pulled or pushed afresh, which records again. So this needs no request:
/// what the server holds is already known, only the library has changed.
///
/// A playlist edited here since is left alone: the edit is what its next push
/// sends, and the push records afresh. The check is made under the push lock
/// and in the write transaction, so no edit or push lands between it and the
/// refill.
fn fill_missing_songs(db: &Database) {
    let ids = match queries::playlists_missing_songs(&db.conn) {
        Ok(ids) => ids,
        Err(e) => {
            log::warn!("could not read the playlists missing songs: {e}");
            return;
        }
    };
    for id in ids {
        let lock = push_lock(id);
        let _held = lock.lock();
        let filled = queries::atomically(&db.conn, || -> Result<(), DbError> {
            let synced = queries::get_playlist(&db.conn, id)?.is_some_and(|p| !p.unsynced());
            let Some(record) = queries::playlist_server_songs(&db.conn, id)?.filter(|_| synced)
            else {
                return Ok(());
            };
            let track_ids = queries::track_ids_for_remote_ids(&db.conn, &record.songs)?;
            let now = queries::ServerSongs::from_lookup(record.songs.clone(), &track_ids);
            let still: HashSet<&str> = now.missing.iter().map(String::as_str).collect();
            if record.missing.iter().any(|s| !still.contains(s.as_str())) {
                let track_ids: Vec<i64> = track_ids.into_iter().flatten().collect();
                queries::merge_server_tracks(&db.conn, id, &track_ids)?;
            }
            if now != record {
                queries::set_playlist_server_songs(&db.conn, id, &now)?;
            }
            Ok(())
        });
        if let Err(e) = filled {
            log::warn!("could not fill in playlist {id}: {e}");
        }
    }
}

/// What a playlist's `remote_id` is relative to: one account on one server.
fn account_key(url: &str, username: &str) -> String {
    format!("{username}@{}", url.trim_end_matches('/'))
}

/// One lock per playlist, held for the length of a push.
///
/// Pushes are fired from every edit, and two in flight at once would race: both
/// could see no server id and create two playlists there, or land out of
/// order and leave the server holding the older contents. Held, each push
/// reads the row only once the one before it has written its answer back.
fn push_lock(id: i64) -> std::sync::Arc<parking_lot::Mutex<()>> {
    static LOCKS: std::sync::OnceLock<
        parking_lot::Mutex<std::collections::HashMap<i64, std::sync::Arc<parking_lot::Mutex<()>>>>,
    > = std::sync::OnceLock::new();
    LOCKS
        .get_or_init(Default::default)
        .lock()
        .entry(id)
        .or_default()
        .clone()
}

/// Held by a push that creates a playlist on the server, from before the
/// create until its server id is recorded here. A sync whose listing already
/// holds that playlist, with no local copy known for it yet, waits for it
/// rather than pulling it in as a second copy.
static CREATING: std::sync::LazyLock<std::sync::Arc<parking_lot::Mutex<()>>> =
    std::sync::LazyLock::new(Default::default);

/// Send a playlist's name and contents to the server, in order.
///
/// `createPlaylist` with a `playlistId` replaces the contents wholesale, which
/// is the only Subsonic call that can express a reorder — so a push is always
/// the whole list rather than a diff.
fn push(db: &Database, client: &SubsonicClient, account: &str, id: i64) -> Result<(), ()> {
    let lock = push_lock(id);
    let _held = lock.lock();
    // A server id from another account names someone else's playlist here.
    if queries::detach_playlists_from_other_accounts(&db.conn, account).is_err() {
        return Err(());
    }

    let Ok(Some(local)) = queries::get_playlist(&db.conn, id) else {
        return Err(());
    };
    // A smart playlist here, or a read-only one there: neither side's copy
    // is for the other to overwrite.
    if local.readonly {
        return Err(());
    }
    let remote_id = local.remote_id.as_deref();
    // Taken after this playlist's own lock, as a sync takes either alone.
    let creating = CREATING.clone();
    let _creating = remote_id.is_none().then(|| creating.lock());
    let song_ids = match queries::remote_ids_for_playlist(&db.conn, id) {
        Ok(ids) => ids,
        Err(e) => {
            log::warn!("could not read playlist '{}' to push it: {e}", local.name);
            return Err(());
        }
    };

    // A playlist made entirely of local files has nothing the server could
    // point at. Creating an empty one there would be worse than not creating
    // it, and emptying one there is only right when it is empty here too.
    if song_ids.is_empty() && (remote_id.is_none() || local.track_count > 0) {
        if remote_id.is_some() {
            log::warn!(
                "playlist '{}' holds nothing the server has; not emptying the server's copy",
                local.name
            );
        }
        return Err(());
    }

    // The push replaces the server's copy wholesale, so a song there that
    // this copy never held would be deleted by it without anyone having
    // chosen to. That is one the library does not know, or one it learnt of
    // after this copy was pulled without it. Those go back in where they were.
    let record = match queries::playlist_server_songs(&db.conn, id) {
        Ok(record) => record.unwrap_or_default(),
        Err(e) => {
            log::warn!("could not read playlist '{}' to push it: {e}", local.name);
            return Err(());
        }
    };
    let held: HashSet<String> = song_ids.iter().cloned().collect();
    let never_held: HashSet<&str> = record
        .missing
        .iter()
        .filter(|s| !held.contains(*s))
        .map(String::as_str)
        .collect();
    let song_ids = match remote_id {
        None => song_ids,
        Some(remote_id) => {
            let server = client
                .get_playlist(remote_id)
                .map_err(|e| e.to_string())
                .and_then(|full| {
                    let ids: Vec<String> = full.entry.into_iter().map(|s| s.id).collect();
                    let known = queries::track_ids_for_remote_ids(&db.conn, &ids)
                        .map_err(|e| e.to_string())?;
                    Ok((ids, known))
                });
            match server {
                Ok((ids, known)) => {
                    let known: Vec<bool> = ids
                        .iter()
                        .zip(&known)
                        .map(|(id, track)| track.is_some() && !never_held.contains(id.as_str()))
                        .collect();
                    keep_unknown(&ids, &known, song_ids)
                }
                Err(e) => {
                    log::warn!(
                        "could not read playlist '{}' on the server before pushing: {e}",
                        local.name
                    );
                    return Err(());
                }
            }
        }
    };

    // The name has to travel on its own. Navidrome's `createPlaylist` with a
    // `playlistId` replaces the songs and ignores the `name` it is handed, so a
    // rename pushed that way changes nothing. `updatePlaylist` is the call that
    // carries metadata; `createPlaylist` is the one that carries order. A push
    // needs both.
    if let Some(remote_id) = remote_id
        && let Err(e) = client.update_playlist(
            remote_id,
            Some(&local.name),
            local.comment.as_deref(),
            Some(local.public),
        )
    {
        log::warn!(
            "could not rename playlist '{}' on the server: {e}",
            local.name
        );
    }

    match client.create_playlist(remote_id, &local.name, &song_ids) {
        Ok(created) => {
            let new_id = created
                .as_ref()
                .map(|c| c.playlist.id.clone())
                .or_else(|| remote_id.map(str::to_string));
            if let Some(new_id) = new_id {
                let changed = created.as_ref().and_then(|c| c.playlist.changed.clone());
                let owner = created.as_ref().and_then(|c| c.playlist.owner.clone());
                let recorded = queries::atomically(&db.conn, || {
                    queries::set_playlist_remote(
                        &db.conn,
                        id,
                        &new_id,
                        owner.as_deref(),
                        local.public,
                        account,
                    )?;
                    queries::set_playlist_server_songs(
                        &db.conn,
                        id,
                        &queries::ServerSongs {
                            missing: song_ids
                                .iter()
                                .filter(|s| !held.contains(*s))
                                .cloned()
                                .collect(),
                            songs: song_ids.clone(),
                        },
                    )?;
                    queries::mark_playlist_synced(
                        &db.conn,
                        id,
                        changed.as_deref(),
                        Some(local.revision),
                    )
                });
                if let Err(e) = recorded {
                    log::warn!(
                        "playlist '{}' was pushed but its server id was not recorded: {e}",
                        local.name
                    );
                    return Err(());
                }
            }
            Ok(())
        }
        Err(e) => {
            log::warn!(
                "could not push playlist '{}' to the server: {e}",
                local.name
            );
            Err(())
        }
    }
}

/// `local`, the song ids a push sends, with the songs of the server's copy
/// `server` that the library does not know (`known` false) put back: each
/// after the nearest song before it on the server that `local` still holds,
/// or first when there is none. The library never held them, so no edit here
/// can have removed them.
fn keep_unknown(server: &[String], known: &[bool], local: Vec<String>) -> Vec<String> {
    let mut after: HashMap<&str, Vec<String>> = HashMap::new();
    let mut head = Vec::new();
    let mut anchor: Option<&str> = None;
    for (id, &known) in server.iter().zip(known) {
        if known {
            if local.iter().any(|l| l == id) {
                anchor = Some(id);
            }
        } else {
            match anchor {
                Some(a) => after.entry(a).or_default().push(id.clone()),
                None => head.push(id.clone()),
            }
        }
    }
    let mut out = head;
    for id in local {
        let follow = after.remove(id.as_str());
        out.push(id);
        out.extend(follow.into_iter().flatten());
    }
    out
}

/// Whether `local` was changed after the server's copy was.
///
/// Only consulted when both sides changed since the last sync. Both are
/// ISO 8601 in UTC — SQLite's `datetime('now')` on our side, the server's own
/// stamp on theirs — near enough that comparing the digits works, once
/// SQLite's space is made a `T`. A server that sends no timestamp at all
/// cannot be shown to be newer, so ours wins and the push settles it.
fn newer(local: &str, remote: Option<&str>) -> bool {
    let Some(remote) = remote else { return true };
    let normalise = |s: &str| s.replace(' ', "T").trim_end_matches('Z').to_string();
    normalise(local) > normalise(remote)
}

/// Push a playlist to the server in the background, if there is one.
///
/// Fire and forget on its own thread, the way favourites are: the local copy is
/// already written, and a slow server should not hold up the edit that caused
/// this. A failure leaves the local copy unsynced, which is exactly what
/// [`reconcile_playlists`] resolves on the next sync.
///
/// The thread takes its own connection rather than borrowing the caller's:
/// a `rusqlite::Connection` is not `Sync`, and the answer has to be written
/// back — the new server id — so it needs one of its own.
pub fn push_to_remote(id: i64) {
    let cfg = Config::cached();
    if !cfg.remote.enabled {
        return;
    }
    let Some(client) = subsonic_client(&cfg) else {
        return;
    };
    let account = account_key(&cfg.remote.url, &cfg.remote.username);
    std::thread::Builder::new()
        .name("koan-playlist-sync".into())
        .spawn(move || {
            crate::qos::set_current(crate::qos::Qos::Utility);
            let Ok(db) = crate::db::pool::shared().get() else {
                return;
            };
            let Ok(Some(list)) = queries::get_playlist(&db.conn, id) else {
                return;
            };
            // The upstream server has one account, and it is the local user's.
            if !matches!(
                queries::auth::is_local_user(&db.conn, list.user_id),
                Ok(true)
            ) {
                return;
            }
            let _ = push(&db, &client, &account, id);
        })
        .ok();
}

/// Delete a playlist on the server. Nothing to do for one that never went.
pub fn delete_on_remote(remote_id: String) {
    let cfg = Config::cached();
    if !cfg.remote.enabled {
        return;
    }
    let Some(client) = subsonic_client(&cfg) else {
        return;
    };
    std::thread::Builder::new()
        .name("koan-playlist-sync".into())
        .spawn(move || {
            if let Err(e) = client.delete_playlist(&remote_id) {
                log::warn!("could not delete playlist {remote_id} on the server: {e}");
            }
        })
        .ok();
}

/// What an export wrote, and what it could not.
#[derive(Debug, Default, Clone, Copy)]
pub struct ExportSummary {
    pub written: usize,
    /// Tracks with no file on this machine. A playlist file is a list of
    /// paths, and a remote track that has never been downloaded has none.
    pub skipped: usize,
}

/// Write a playlist as an extended M3U8.
///
/// Absolute paths, UTF-8, `#EXTINF` per entry — the format every player still
/// reads. Remote tracks that have not been downloaded are left out rather than
/// written as stream URLs: a Subsonic stream URL carries the credentials that
/// authorise it, and a playlist file is something people mail to each other.
pub fn export_m3u8(
    db: &Database,
    playlist_id: i64,
    dest: &Path,
) -> Result<ExportSummary, std::io::Error> {
    let name = queries::get_playlist(&db.conn, playlist_id)
        .ok()
        .flatten()
        .map(|p| p.name)
        .unwrap_or_default();
    let tracks = queries::playlist_tracks(&db.conn, playlist_id).unwrap_or_default();

    let mut out = ExportSummary::default();
    let mut file = std::fs::File::create(dest)?;
    writeln!(file, "#EXTM3U")?;
    if !name.is_empty() {
        writeln!(file, "#PLAYLIST:{name}")?;
    }

    for track in &tracks {
        let path = track
            .path
            .as_deref()
            .or(track.cached_path.as_deref())
            .map(PathBuf::from)
            .filter(|p| p.exists());
        let Some(path) = path else {
            out.skipped += 1;
            continue;
        };
        let seconds = track.duration_ms.unwrap_or(0) / 1000;
        writeln!(
            file,
            "#EXTINF:{seconds},{} - {}",
            track.artist_name, track.title
        )?;
        writeln!(file, "{}", path.display())?;
        out.written += 1;
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::queries::{TrackMeta, upsert_track};

    /// A pull is stored only over the row it was decided on: an edit here or
    /// a push since leaves it for the next sync.
    #[test]
    fn a_pull_is_deferred_when_the_playlist_moved_since_it_was_decided() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("koan.db")).unwrap();
        let id = queries::create_playlist(&db.conn, queries::LOCAL_USER, "Mix", None).unwrap();
        queries::mark_playlist_synced(&db.conn, id, Some("2026-01-01T00:00:00Z"), None).unwrap();
        let read = || queries::get_playlist(&db.conn, id).unwrap();
        let decided = read();
        assert!(as_decided(read().as_ref(), decided.as_ref()), "unchanged");

        // Pushed from here: the synced stamps move, not the revision.
        queries::mark_playlist_synced(&db.conn, id, Some("2026-01-02T00:00:00Z"), None).unwrap();
        assert!(
            !as_decided(read().as_ref(), decided.as_ref()),
            "a push since"
        );

        // Edited here.
        let decided = read();
        queries::rename_playlist(&db.conn, id, "Mix 2").unwrap();
        assert!(
            !as_decided(read().as_ref(), decided.as_ref()),
            "an edit since"
        );

        // Made here from another listing while this one was fetched.
        assert!(!as_decided(read().as_ref(), None), "made since");
        assert!(as_decided(None, None), "still absent");
    }

    fn meta(title: &str, path: &Path) -> TrackMeta {
        TrackMeta {
            title: title.into(),
            artist: "Artist".into(),
            album_artist: Some("Artist".into()),
            album: "Album".into(),
            date: None,
            disc: None,
            disc_total: None,
            track_number: None,
            genre: None,
            label: None,
            release_types: None,
            original_date: None,
            duration_ms: Some(185_000),
            codec: Some("FLAC".into()),
            sample_rate: None,
            bit_depth: None,
            channels: None,
            bitrate: None,
            size_bytes: None,
            mtime: None,
            path: Some(path.to_string_lossy().into_owned()),
            server_path: None,
            source: "local".into(),
            remote_id: None,
            remote_url: None,
            album_remote_id: None,
            artist_remote_id: None,
            mbid: None,
            album_mbid: None,
            album_added_at: None,
            credits: Default::default(),
        }
    }

    /// The queue is locked while it is still exactly the playlist, and stops
    /// being the moment it is not. Everything else about following follows from
    /// this one answer.
    #[test]
    fn a_queue_is_locked_only_while_it_is_still_the_playlist() {
        use crate::player::state::{ItemState, PlaylistItem, QueueItemId, SharedPlayerState};

        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("koan.db")).unwrap();
        let a = upsert_track(&db.conn, &meta("A", &dir.path().join("a.flac"))).unwrap();
        let b = upsert_track(&db.conn, &meta("B", &dir.path().join("b.flac"))).unwrap();

        let id =
            queries::create_playlist(&db.conn, crate::db::queries::LOCAL_USER, "Evening", None)
                .unwrap();
        let entries = queries::add_tracks(&db.conn, id, &[a, b]).unwrap();

        let state = SharedPlayerState::new();
        let queued = |entry: Option<i64>| PlaylistItem {
            uid: None,
            id: QueueItemId::new(),
            db_id: Some(a),
            playlist_entry_id: entry,
            path: dir.path().join("a.flac"),
            title: "A".into(),
            artist: "Artist".into(),
            album_artist: "Artist".into(),
            album: "Album".into(),
            year: None,
            codec: None,
            track_number: None,
            disc: None,
            duration_ms: None,
            state: ItemState::Ready,
            played: false,
        };

        assert_eq!(
            queue_lock(&db, &state),
            None,
            "an empty queue is not locked"
        );

        state.add_items(vec![queued(Some(entries[0])), queued(Some(entries[1]))]);
        assert_eq!(
            queue_lock(&db, &state),
            Some(QueueLock::Playlist(id)),
            "the queue is the playlist"
        );

        // Something that never came from the playlist — played next, dropped
        // in.
        state.add_items(vec![queued(None)]);
        assert_eq!(queue_lock(&db, &state), None);
    }

    /// Reordering the queue by hand ends the lock, which is the whole point of
    /// deriving it: there is no flag anyone has to remember to clear.
    #[test]
    fn rearranging_the_queue_ends_the_lock() {
        use crate::player::state::{ItemState, PlaylistItem, QueueItemId, SharedPlayerState};

        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("koan.db")).unwrap();
        let a = upsert_track(&db.conn, &meta("A", &dir.path().join("a.flac"))).unwrap();
        let b = upsert_track(&db.conn, &meta("B", &dir.path().join("b.flac"))).unwrap();
        let id =
            queries::create_playlist(&db.conn, crate::db::queries::LOCAL_USER, "Evening", None)
                .unwrap();
        let entries = queries::add_tracks(&db.conn, id, &[a, b]).unwrap();

        let state = SharedPlayerState::new();
        let items: Vec<PlaylistItem> = entries
            .iter()
            .map(|entry| PlaylistItem {
                uid: None,
                id: QueueItemId::new(),
                db_id: Some(a),
                playlist_entry_id: Some(*entry),
                path: dir.path().join("a.flac"),
                title: "A".into(),
                artist: "Artist".into(),
                album_artist: "Artist".into(),
                album: "Album".into(),
                year: None,
                codec: None,
                track_number: None,
                disc: None,
                duration_ms: None,
                state: ItemState::Ready,
                played: false,
            })
            .collect();
        let ids: Vec<QueueItemId> = items.iter().map(|i| i.id).collect();
        state.add_items(items);
        assert_eq!(queue_lock(&db, &state), Some(QueueLock::Playlist(id)));

        state.reorder_to(&[ids[1], ids[0]]);
        assert_eq!(
            queue_lock(&db, &state),
            None,
            "same tracks, different order — no longer the playlist"
        );

        // And the playlist catching up locks it again. Nothing had to be reset.
        queries::reorder_entries(&db.conn, id, &[entries[1], entries[0]]).unwrap();
        assert_eq!(queue_lock(&db, &state), Some(QueueLock::Playlist(id)));
    }

    /// One playlist edit followed by the queue is one step of the queue's undo,
    /// and a removal that leaves the order as it was sends no reorder.
    #[test]
    fn following_an_edit_is_one_undo_step() {
        use crate::player::state::{ItemState, PlaylistItem, QueueItemId, SharedPlayerState};

        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("koan.db")).unwrap();
        let a = upsert_track(&db.conn, &meta("A", &dir.path().join("a.flac"))).unwrap();
        let b = upsert_track(&db.conn, &meta("B", &dir.path().join("b.flac"))).unwrap();
        let c = upsert_track(&db.conn, &meta("C", &dir.path().join("c.flac"))).unwrap();
        let id =
            queries::create_playlist(&db.conn, crate::db::queries::LOCAL_USER, "Evening", None)
                .unwrap();
        let entries = queries::add_tracks(&db.conn, id, &[a, b, c]).unwrap();

        let state = SharedPlayerState::new();
        let items: Vec<PlaylistItem> = entries
            .iter()
            .map(|entry| PlaylistItem {
                uid: None,
                id: QueueItemId::new(),
                db_id: Some(a),
                playlist_entry_id: Some(*entry),
                path: dir.path().join("a.flac"),
                title: "A".into(),
                artist: "Artist".into(),
                album_artist: "Artist".into(),
                album: "Album".into(),
                year: None,
                codec: None,
                track_number: None,
                disc: None,
                duration_ms: None,
                state: ItemState::Ready,
                played: false,
            })
            .collect();
        let ids: Vec<QueueItemId> = items.iter().map(|i| i.id).collect();
        state.add_items(items);

        let follow = |was_locked| {
            let sent = std::cell::RefCell::new(Vec::new());
            follow_edit(&db, &state, id, was_locked, &|cmd| {
                sent.borrow_mut().push(cmd)
            });
            sent.into_inner()
        };

        assert!(follow(true).is_empty(), "nothing changed, nothing sent");

        queries::remove_entries(&db.conn, id, &[entries[1]]).unwrap();
        let sent = follow(true);
        assert!(
            matches!(
                sent.as_slice(),
                [
                    PlayerCommand::BeginUndoBatch,
                    PlayerCommand::RemoveFromPlaylistBatch(gone),
                    PlayerCommand::EndUndoBatch,
                ] if gone == &[ids[1]]
            ),
            "{sent:?}"
        );

        state.remove_item(ids[1]);
        queries::reorder_entries(&db.conn, id, &[entries[2], entries[0]]).unwrap();
        let sent = follow(true);
        assert!(
            matches!(
                sent.as_slice(),
                [
                    PlayerCommand::BeginUndoBatch,
                    PlayerCommand::ReorderPlaylist(order),
                    PlayerCommand::EndUndoBatch,
                ] if order == &[ids[2], ids[0]]
            ),
            "{sent:?}"
        );
    }

    /// A record needs no provenance: it *is* an ordered set of tracks, so the
    /// queue being that record is a question about what the queue holds. Which
    /// is why it survives a relaunch, where nothing remembers what was played.
    #[test]
    fn a_queue_holding_exactly_one_record_is_locked_to_it() {
        use crate::player::state::{ItemState, PlaylistItem, QueueItemId, SharedPlayerState};

        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("koan.db")).unwrap();
        let a = upsert_track(&db.conn, &meta("A", &dir.path().join("a.flac"))).unwrap();
        let b = upsert_track(&db.conn, &meta("B", &dir.path().join("b.flac"))).unwrap();
        let album_id = queries::get_track_row(&db.conn, a)
            .unwrap()
            .unwrap()
            .album_id
            .unwrap();

        let state = SharedPlayerState::new();
        let queued = |track: i64| PlaylistItem {
            uid: None,
            id: QueueItemId::new(),
            db_id: Some(track),
            playlist_entry_id: None,
            path: dir.path().join("a.flac"),
            title: "A".into(),
            artist: "Artist".into(),
            album_artist: "Artist".into(),
            album: "Album".into(),
            year: None,
            codec: None,
            track_number: None,
            disc: None,
            duration_ms: None,
            state: ItemState::Ready,
            played: false,
        };

        state.add_items(vec![queued(a)]);
        assert_eq!(
            queue_lock(&db, &state),
            None,
            "half a record is not the record"
        );

        state.add_items(vec![queued(b)]);
        assert_eq!(queue_lock(&db, &state), Some(QueueLock::Album(album_id)));
    }

    #[test]
    fn export_writes_what_is_on_disk_and_counts_what_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("koan.db")).unwrap();

        let present = dir.path().join("here.flac");
        std::fs::write(&present, b"x").unwrap();
        let here = upsert_track(&db.conn, &meta("Here", &present)).unwrap();
        let gone = upsert_track(&db.conn, &meta("Gone", &dir.path().join("gone.flac"))).unwrap();

        let id =
            queries::create_playlist(&db.conn, crate::db::queries::LOCAL_USER, "Evening", None)
                .unwrap();
        queries::add_tracks(&db.conn, id, &[here, gone]).unwrap();

        let dest = dir.path().join("evening.m3u8");
        let summary = export_m3u8(&db, id, &dest).unwrap();
        assert_eq!((summary.written, summary.skipped), (1, 1));

        let written = std::fs::read_to_string(&dest).unwrap();
        assert!(written.starts_with("#EXTM3U\n#PLAYLIST:Evening\n"));
        assert!(written.contains("#EXTINF:185,Artist - Here"));
        assert!(written.contains(&present.display().to_string()));
        assert!(!written.contains("gone.flac"));
    }

    /// A Subsonic server holding playlists and nothing else, one request per
    /// connection. Each `changed` is a counter, so every write moves it.
    #[derive(Default)]
    struct Server {
        lists: Vec<(String, Vec<String>, u32)>,
        fetches: usize,
        creates_without_id: usize,
        /// `getPlaylists` answers with none, as a server answering wrongly.
        hide_listing: bool,
        /// Lists `koanPlaylistOrder`, as a kōan server keeping the order.
        keeps_order: bool,
    }

    fn serve(server: std::sync::Arc<parking_lot::Mutex<Server>>) -> String {
        use std::io::{BufRead, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let server = server.clone();
                std::thread::spawn(move || {
                    let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                    let mut request = String::new();
                    reader.read_line(&mut request).unwrap();
                    let mut line = String::new();
                    while reader.read_line(&mut line).unwrap_or(0) > 2 {
                        line.clear();
                    }
                    let target = request.split_whitespace().nth(1).unwrap_or("");
                    let (path, query) = target.split_once('?').unwrap_or((target, ""));
                    let params: Vec<(&str, &str)> = query
                        .split('&')
                        .filter_map(|kv| kv.split_once('='))
                        .collect();
                    let param = |k: &str| params.iter().find(|(n, _)| *n == k).map(|(_, v)| *v);
                    let body = respond(&server, path.rsplit('/').next().unwrap(), &params, param);
                    let mut stream = stream;
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                });
            }
        });
        url
    }

    fn respond<'a>(
        server: &parking_lot::Mutex<Server>,
        endpoint: &str,
        params: &[(&str, &'a str)],
        param: impl Fn(&str) -> Option<&'a str>,
    ) -> String {
        let summary = |(id, songs, changed): &(String, Vec<String>, u32)| {
            format!(
                r#""id":"{id}","name":"{id}","owner":"u","songCount":{},"changed":"{changed}""#,
                songs.len()
            )
        };
        let full = |list: &(String, Vec<String>, u32)| {
            let entries: Vec<String> = list
                .1
                .iter()
                .map(|s| format!(r#"{{"id":"{s}","title":"{s}"}}"#))
                .collect();
            format!(r#"{{{},"entry":[{}]}}"#, summary(list), entries.join(","))
        };
        let ok = |inner: String| format!(r#"{{"subsonic-response":{{"status":"ok"{inner}}}}}"#);
        match endpoint {
            "getPlaylists" => {
                let server = server.lock();
                let lists: Vec<String> = server
                    .lists
                    .iter()
                    .filter(|_| !server.hide_listing)
                    .map(|l| format!("{{{}}}", summary(l)))
                    .collect();
                ok(format!(
                    r#","playlists":{{"playlist":[{}]}}"#,
                    lists.join(",")
                ))
            }
            "getPlaylist" => {
                let mut server = server.lock();
                server.fetches += 1;
                match server
                    .lists
                    .iter()
                    .find(|l| Some(l.0.as_str()) == param("id"))
                {
                    Some(list) => ok(format!(r#","playlist":{}"#, full(list))),
                    None => r#"{"subsonic-response":{"status":"failed","error":{"code":70,"message":"not found"}}}"#.to_string(),
                }
            }
            "createPlaylist" => {
                let songs: Vec<String> = params
                    .iter()
                    .filter(|(k, _)| *k == "songId")
                    .map(|(_, v)| v.to_string())
                    .collect();
                // Wide enough for two pushes to overlap if nothing stops them.
                std::thread::sleep(std::time::Duration::from_millis(50));
                let mut server = server.lock();
                let id = match param("playlistId") {
                    Some(id) => id.to_string(),
                    None => {
                        server.creates_without_id += 1;
                        format!("p{}", server.lists.len() + 1)
                    }
                };
                server.lists.retain(|l| l.0 != id);
                let changed = server.lists.iter().map(|l| l.2).max().unwrap_or(0) + 100;
                server.lists.push((id, songs, changed));
                ok(format!(
                    r#","playlist":{}"#,
                    full(server.lists.last().unwrap())
                ))
            }
            "ping" if server.lock().keeps_order => {
                ok(r#","type":"koan","openSubsonic":true"#.into())
            }
            "getOpenSubsonicExtensions" if server.lock().keeps_order => ok(format!(
                r#","openSubsonicExtensions":[{{"name":"{}","versions":[1]}}]"#,
                crate::remote::profile::PLAYLIST_ORDER
            )),
            _ => ok(String::new()),
        }
    }

    /// The order tests move the process-wide marks and generation.
    static ORDER_TESTS: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

    /// A send waiting on a server that does not answer holds the send lane,
    /// never the one a reorder writes and a sync adopts under.
    #[test]
    fn a_send_does_not_hold_the_order_lane() {
        let _order = ORDER_TESTS.lock();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("koan.db");
        drop(Database::open(&path).unwrap());
        // Accepts the connection and never answers.
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", silent.local_addr().unwrap());
        ORDER_UNSENT.store(true, Ordering::Relaxed);
        let send = std::thread::spawn(move || {
            let db = Database::open(&path).unwrap();
            send_order(&db, &SubsonicClient::new(&url, "u", "pw"));
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !ORDER_SENDING.load(Ordering::Relaxed) {
            assert!(
                std::time::Instant::now() < deadline,
                "the send never started"
            );
            std::thread::yield_now();
        }
        assert!(
            ORDER_LANE
                .try_lock_for(std::time::Duration::from_secs(1))
                .is_some(),
            "a reorder would have waited for the request"
        );
        assert!(
            SEND_LANE.try_lock().is_none(),
            "the send holds its own lane"
        );
        // The send fails once the server goes, and is left for the next
        // sync; the next test starts with nothing unsent.
        drop(silent);
        send.join().unwrap();
        ORDER_UNSENT.store(false, Ordering::Relaxed);
    }

    /// While a send is on its way, a sync does not adopt the server's
    /// listing, which may not have the order yet.
    #[test]
    fn a_sync_does_not_adopt_during_a_send() {
        let _order = ORDER_TESTS.lock();
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("koan.db")).unwrap();
        let server = std::sync::Arc::new(parking_lot::Mutex::new(Server {
            lists: vec![("p1".into(), Vec::new(), 1), ("p2".into(), Vec::new(), 1)],
            keeps_order: true,
            ..Default::default()
        }));
        let url = serve(server.clone());
        let client = SubsonicClient::new(&url, "u", "pw");
        reconcile_playlists(&db, &client, &url, "u");
        let id = |r: &str| {
            queries::playlist_by_remote_id(&db.conn, r)
                .unwrap()
                .unwrap()
                .id
        };
        let (p1, p2) = (id("p1"), id("p2"));
        queries::reorder_playlists(&db.conn, &[p2, p1]).unwrap();
        let listing = client.get_playlists().unwrap();
        let listed_at = ORDER_GENERATION.load(Ordering::Acquire);
        ORDER_SENDING.store(true, Ordering::Relaxed);
        sync_order(&db, &client, &listing, listed_at);
        ORDER_SENDING.store(false, Ordering::Relaxed);
        let order: Vec<i64> = queries::list_playlists(&db.conn, queries::LOCAL_USER)
            .unwrap()
            .iter()
            .map(|p| p.id)
            .collect();
        assert_eq!(order, [p2, p1], "the order on its way stands");
    }

    /// A reorder left unsent when a server is left is not sent to the next
    /// account: its order is adopted.
    #[test]
    fn an_order_unsent_when_leaving_is_not_sent_to_the_next_account() {
        let _order = ORDER_TESTS.lock();
        ORDER_UNSENT.store(true, Ordering::Relaxed);
        forget_unsent_order();
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("koan.db")).unwrap();
        let server = std::sync::Arc::new(parking_lot::Mutex::new(Server {
            lists: vec![("p1".into(), Vec::new(), 1), ("p2".into(), Vec::new(), 1)],
            keeps_order: true,
            ..Default::default()
        }));
        let url = serve(server.clone());
        let client = SubsonicClient::new(&url, "u", "pw");
        reconcile_playlists(&db, &client, &url, "u");
        let id = |r: &str| {
            queries::playlist_by_remote_id(&db.conn, r)
                .unwrap()
                .unwrap()
                .id
        };
        let order: Vec<i64> = queries::list_playlists(&db.conn, queries::LOCAL_USER)
            .unwrap()
            .iter()
            .map(|p| p.id)
            .collect();
        assert_eq!(
            order,
            [id("p1"), id("p2")],
            "the account's order is adopted"
        );
        assert!(!ORDER_UNSENT.load(Ordering::Relaxed));
    }

    /// A listing asked for before this device made or sent a reorder is
    /// older than that order, and is not adopted over it.
    #[test]
    fn a_listing_older_than_a_send_is_not_adopted() {
        let _order = ORDER_TESTS.lock();
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("koan.db")).unwrap();
        let server = std::sync::Arc::new(parking_lot::Mutex::new(Server {
            lists: vec![("p1".into(), Vec::new(), 1), ("p2".into(), Vec::new(), 1)],
            keeps_order: true,
            ..Default::default()
        }));
        let url = serve(server.clone());
        let client = SubsonicClient::new(&url, "u", "pw");
        reconcile_playlists(&db, &client, &url, "u");
        let id = |r: &str| {
            queries::playlist_by_remote_id(&db.conn, r)
                .unwrap()
                .unwrap()
                .id
        };
        let (p1, p2) = (id("p1"), id("p2"));
        let order = || -> Vec<i64> {
            queries::list_playlists(&db.conn, queries::LOCAL_USER)
                .unwrap()
                .iter()
                .map(|p| p.id)
                .collect()
        };

        // The listing is read, then this device reorders and the order goes
        // out before the sync gets to adopting it.
        let listed_at = ORDER_GENERATION.load(Ordering::Acquire);
        let stale = client.get_playlists().unwrap();
        queries::reorder_playlists(&db.conn, &[p2, p1]).unwrap();
        ORDER_GENERATION.fetch_add(1, Ordering::AcqRel);
        sync_order(&db, &client, &stale, listed_at);
        assert_eq!(order(), [p2, p1], "the newer order stands");

        sync_order(
            &db,
            &client,
            &stale,
            ORDER_GENERATION.load(Ordering::Acquire),
        );
        assert_eq!(order(), [p1, p2], "a listing newer than it is adopted");
    }

    #[test]
    fn a_sync_adopts_the_servers_playlist_order_around_local_ones() {
        let _order = ORDER_TESTS.lock();
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("koan.db")).unwrap();
        let server = std::sync::Arc::new(parking_lot::Mutex::new(Server {
            lists: vec![("p1".into(), Vec::new(), 1), ("p2".into(), Vec::new(), 1)],
            keeps_order: true,
            ..Default::default()
        }));
        let url = serve(server.clone());
        let client = SubsonicClient::new(&url, "u", "pw");
        reconcile_playlists(&db, &client, &url, "u");
        let id = |r: &str| {
            queries::playlist_by_remote_id(&db.conn, r)
                .unwrap()
                .unwrap()
                .id
        };
        let (p1, p2) = (id("p1"), id("p2"));
        let here = queries::create_playlist(&db.conn, queries::LOCAL_USER, "Here", None).unwrap();
        queries::reorder_playlists(&db.conn, &[p1, here, p2]).unwrap();

        server.lock().lists.reverse();
        reconcile_playlists(&db, &client, &url, "u");
        let order: Vec<i64> = queries::list_playlists(&db.conn, queries::LOCAL_USER)
            .unwrap()
            .iter()
            .map(|p| p.id)
            .collect();
        assert_eq!(order, [p2, here, p1]);
    }

    fn remote_meta(title: &str, remote_id: &str) -> TrackMeta {
        TrackMeta {
            path: None,
            source: "remote".into(),
            remote_id: Some(remote_id.into()),
            album: title.into(),
            ..meta(title, Path::new(""))
        }
    }

    fn entries(db: &Database, id: i64) -> Vec<(i64, i64)> {
        queries::playlist_entries(&db.conn, id)
            .unwrap()
            .into_iter()
            .map(|e| (e.id, e.track.id))
            .collect()
    }

    #[test]
    fn a_sync_keeps_local_only_entries_and_fetches_nothing_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("koan.db")).unwrap();
        let r1 = upsert_track(&db.conn, &remote_meta("One", "s1")).unwrap();
        let r2 = upsert_track(&db.conn, &remote_meta("Two", "s2")).unwrap();
        let local = upsert_track(&db.conn, &meta("Here", &dir.path().join("l.flac"))).unwrap();

        let server = std::sync::Arc::new(parking_lot::Mutex::new(Server {
            lists: vec![("p1".into(), vec!["s1".into(), "s2".into()], 1)],
            ..Default::default()
        }));
        let url = serve(server.clone());
        let client = SubsonicClient::new(&url, "u", "pw");

        let first = reconcile_playlists(&db, &client, &url, "u");
        assert_eq!(first.pulled, 1);
        let id = queries::playlist_by_remote_id(&db.conn, "p1")
            .unwrap()
            .unwrap()
            .id;
        assert_eq!(
            entries(&db, id).iter().map(|e| e.1).collect::<Vec<_>>(),
            [r1, r2]
        );

        // A local file joins; the push carries only what the server can name.
        queries::add_tracks(&db.conn, id, &[local]).unwrap();
        let second = reconcile_playlists(&db, &client, &url, "u");
        assert_eq!((second.pushed, second.pulled), (1, 0));
        assert_eq!(server.lock().lists[0].1, ["s1", "s2"]);

        let before = entries(&db, id);
        assert_eq!(before.len(), 3);
        let fetches = server.lock().fetches;
        let third = reconcile_playlists(&db, &client, &url, "u");
        assert_eq!((third.pushed, third.pulled), (0, 0));
        assert_eq!(
            server.lock().fetches,
            fetches,
            "nothing moved, nothing fetched"
        );
        assert_eq!(entries(&db, id), before);

        // An edit on the server comes down without the local file or the
        // surviving entry's id.
        {
            let mut server = server.lock();
            server.lists[0].1 = vec!["s2".into()];
            server.lists[0].2 += 1;
        }
        let fourth = reconcile_playlists(&db, &client, &url, "u");
        assert_eq!(fourth.pulled, 1);
        assert_eq!(entries(&db, id), [before[1], before[2]]);
    }

    /// Forgetting the server takes its tracks out of every playlist; signing
    /// back in and syncing the library brings them back, and the playlists
    /// are pulled whole again even though the server's copies never changed.
    #[test]
    fn a_forgotten_server_refills_its_playlists_on_the_next_sync() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("koan.db")).unwrap();
        upsert_track(&db.conn, &remote_meta("One", "s1")).unwrap();
        upsert_track(&db.conn, &remote_meta("Two", "s2")).unwrap();

        let server = std::sync::Arc::new(parking_lot::Mutex::new(Server {
            lists: vec![("p1".into(), vec!["s1".into(), "s2".into()], 1)],
            ..Default::default()
        }));
        let url = serve(server.clone());
        let client = SubsonicClient::new(&url, "u", "pw");
        reconcile_playlists(&db, &client, &url, "u");
        let id = queries::playlist_by_remote_id(&db.conn, "p1")
            .unwrap()
            .unwrap()
            .id;
        assert_eq!(entries(&db, id).len(), 2);

        crate::helpers::forget_remote(&db).unwrap();
        assert!(entries(&db, id).is_empty());

        let r1 = upsert_track(&db.conn, &remote_meta("One", "s1")).unwrap();
        let r2 = upsert_track(&db.conn, &remote_meta("Two", "s2")).unwrap();
        let sync = reconcile_playlists(&db, &client, &url, "u");
        assert_eq!((sync.pulled, sync.pushed), (1, 0));
        assert_eq!(
            entries(&db, id).iter().map(|e| e.1).collect::<Vec<_>>(),
            [r1, r2]
        );
        assert_eq!(
            server.lock().lists[0].1,
            ["s1", "s2"],
            "the server copy is untouched"
        );
    }

    /// A song on the server's copy that the library does not have is left
    /// out of the local copy and put back, in place, by every push: nothing
    /// here could have removed it.
    #[test]
    fn a_server_song_the_library_lacks_is_never_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("koan.db")).unwrap();
        let r1 = upsert_track(&db.conn, &remote_meta("One", "s1")).unwrap();
        let r2 = upsert_track(&db.conn, &remote_meta("Two", "s2")).unwrap();

        let server = std::sync::Arc::new(parking_lot::Mutex::new(Server {
            lists: vec![("p1".into(), vec!["s1".into(), "s9".into()], 1)],
            ..Default::default()
        }));
        let url = serve(server.clone());
        let client = SubsonicClient::new(&url, "u", "pw");
        assert_eq!(reconcile_playlists(&db, &client, &url, "u").pulled, 1);
        let id = queries::playlist_by_remote_id(&db.conn, "p1")
            .unwrap()
            .unwrap()
            .id;
        assert_eq!(
            entries(&db, id).iter().map(|e| e.1).collect::<Vec<_>>(),
            [r1]
        );

        queries::add_tracks(&db.conn, id, &[r2]).unwrap();
        assert!(push(&db, &client, &account_key(&url, "u"), id).is_ok());
        assert_eq!(server.lock().lists[0].1, ["s1", "s9", "s2"]);

        // The library catches up, and the server's copy comes down whole.
        let r9 = upsert_track(&db.conn, &remote_meta("Nine", "s9")).unwrap();
        server.lock().lists[0].2 += 1;
        assert_eq!(reconcile_playlists(&db, &client, &url, "u").pulled, 1);
        assert_eq!(
            entries(&db, id).iter().map(|e| e.1).collect::<Vec<_>>(),
            [r1, r9, r2]
        );
    }

    fn missing(db: &Database, id: i64) -> Option<Vec<String>> {
        queries::playlist_server_songs(&db.conn, id)
            .unwrap()
            .map(|r| r.missing)
    }

    /// Songs a pulled playlist named before the library had them fill in, in
    /// the server's order, on the sync after the library gains them, without
    /// the server being asked for the playlist again.
    #[test]
    fn songs_the_library_lacked_fill_in_when_they_arrive() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("koan.db")).unwrap();
        let r1 = upsert_track(&db.conn, &remote_meta("One", "s1")).unwrap();
        let r2 = upsert_track(&db.conn, &remote_meta("Two", "s2")).unwrap();

        let server = std::sync::Arc::new(parking_lot::Mutex::new(Server {
            lists: vec![(
                "p1".into(),
                vec!["s1".into(), "s9".into(), "s2".into(), "s8".into()],
                1,
            )],
            ..Default::default()
        }));
        let url = serve(server.clone());
        let client = SubsonicClient::new(&url, "u", "pw");
        assert_eq!(reconcile_playlists(&db, &client, &url, "u").pulled, 1);
        let id = queries::playlist_by_remote_id(&db.conn, "p1")
            .unwrap()
            .unwrap()
            .id;
        let before = entries(&db, id);
        assert_eq!(before.iter().map(|e| e.1).collect::<Vec<_>>(), [r1, r2]);
        assert_eq!(missing(&db, id).unwrap(), ["s9", "s8"]);

        // One of the two arrives: it goes in its place, the entries already
        // there keep theirs, and the other is still missing.
        let r9 = upsert_track(&db.conn, &remote_meta("Nine", "s9")).unwrap();
        let fetches = server.lock().fetches;
        let sync = reconcile_playlists(&db, &client, &url, "u");
        assert_eq!((sync.pulled, sync.pushed), (0, 0));
        let now = entries(&db, id);
        assert_eq!(now.iter().map(|e| e.1).collect::<Vec<_>>(), [r1, r9, r2]);
        assert_eq!((now[0], now[2]), (before[0], before[1]));
        assert_eq!(missing(&db, id).unwrap(), ["s8"]);

        let r8 = upsert_track(&db.conn, &remote_meta("Eight", "s8")).unwrap();
        reconcile_playlists(&db, &client, &url, "u");
        assert_eq!(
            entries(&db, id).iter().map(|e| e.1).collect::<Vec<_>>(),
            [r1, r9, r2, r8]
        );
        assert_eq!(missing(&db, id), None);
        assert_eq!(server.lock().fetches, fetches, "the server was not asked");

        // Filling in took the server's copy, which is no edit to push.
        let sync = reconcile_playlists(&db, &client, &url, "u");
        assert_eq!((sync.pulled, sync.pushed), (0, 0));
        assert!(
            !queries::get_playlist(&db.conn, id)
                .unwrap()
                .unwrap()
                .unsynced()
        );
    }

    /// An edit on the server replaces what is missing with what its new copy
    /// lacks.
    #[test]
    fn a_server_edit_replaces_the_missing_songs() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("koan.db")).unwrap();
        let r1 = upsert_track(&db.conn, &remote_meta("One", "s1")).unwrap();

        let server = std::sync::Arc::new(parking_lot::Mutex::new(Server {
            lists: vec![("p1".into(), vec!["s1".into(), "s9".into()], 1)],
            ..Default::default()
        }));
        let url = serve(server.clone());
        let client = SubsonicClient::new(&url, "u", "pw");
        reconcile_playlists(&db, &client, &url, "u");
        let id = queries::playlist_by_remote_id(&db.conn, "p1")
            .unwrap()
            .unwrap()
            .id;
        assert_eq!(missing(&db, id).unwrap(), ["s9"]);

        {
            let mut server = server.lock();
            server.lists[0].1 = vec!["s8".into(), "s1".into()];
            server.lists[0].2 += 1;
        }
        assert_eq!(reconcile_playlists(&db, &client, &url, "u").pulled, 1);
        assert_eq!(missing(&db, id).unwrap(), ["s8"]);

        // The song only the old copy named is not wanted any more.
        upsert_track(&db.conn, &remote_meta("Nine", "s9")).unwrap();
        reconcile_playlists(&db, &client, &url, "u");
        assert_eq!(
            entries(&db, id).iter().map(|e| e.1).collect::<Vec<_>>(),
            [r1]
        );

        {
            let mut server = server.lock();
            server.lists[0].1 = vec!["s1".into()];
            server.lists[0].2 += 1;
        }
        reconcile_playlists(&db, &client, &url, "u");
        assert_eq!(missing(&db, id), None);
    }

    /// A playlist edited here before its missing songs arrive keeps the edit,
    /// and the push neither drops those songs from the server nor stops them
    /// filling in here.
    #[test]
    fn a_local_edit_keeps_the_missing_songs() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("koan.db")).unwrap();
        let r1 = upsert_track(&db.conn, &remote_meta("One", "s1")).unwrap();
        let r2 = upsert_track(&db.conn, &remote_meta("Two", "s2")).unwrap();

        let server = std::sync::Arc::new(parking_lot::Mutex::new(Server {
            lists: vec![("p1".into(), vec!["s1".into(), "s9".into()], 1)],
            ..Default::default()
        }));
        let url = serve(server.clone());
        let client = SubsonicClient::new(&url, "u", "pw");
        reconcile_playlists(&db, &client, &url, "u");
        let id = queries::playlist_by_remote_id(&db.conn, "p1")
            .unwrap()
            .unwrap()
            .id;
        queries::add_tracks(&db.conn, id, &[r2]).unwrap();

        let r9 = upsert_track(&db.conn, &remote_meta("Nine", "s9")).unwrap();
        assert_eq!(reconcile_playlists(&db, &client, &url, "u").pushed, 1);
        assert_eq!(server.lock().lists[0].1, ["s1", "s9", "s2"]);
        assert_eq!(
            entries(&db, id).iter().map(|e| e.1).collect::<Vec<_>>(),
            [r1, r9, r2]
        );
        assert_eq!(missing(&db, id), None);
    }

    /// A missing song added here by hand once the library has it is pushed
    /// once, not once for the server's copy and again for this one.
    #[test]
    fn a_missing_song_added_here_is_pushed_once() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("koan.db")).unwrap();
        upsert_track(&db.conn, &remote_meta("One", "s1")).unwrap();

        let server = std::sync::Arc::new(parking_lot::Mutex::new(Server {
            lists: vec![("p1".into(), vec!["s1".into(), "s9".into()], 1)],
            ..Default::default()
        }));
        let url = serve(server.clone());
        let client = SubsonicClient::new(&url, "u", "pw");
        reconcile_playlists(&db, &client, &url, "u");
        let id = queries::playlist_by_remote_id(&db.conn, "p1")
            .unwrap()
            .unwrap()
            .id;

        let r9 = upsert_track(&db.conn, &remote_meta("Nine", "s9")).unwrap();
        queries::add_tracks(&db.conn, id, &[r9]).unwrap();
        assert_eq!(reconcile_playlists(&db, &client, &url, "u").pushed, 1);
        assert_eq!(server.lock().lists[0].1, ["s1", "s9"]);
        assert_eq!(missing(&db, id), None);
    }

    #[test]
    fn unknown_songs_go_back_after_the_song_before_them() {
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let server = ids(&["x", "a", "y", "b", "z", "c"]);
        let known = [false, true, false, true, false, true];
        // `b` removed and `d` added here: `z` follows `a`, the nearest
        // survivor before it.
        assert_eq!(
            keep_unknown(&server, &known, ids(&["c", "a", "d"])),
            ids(&["x", "c", "a", "y", "z", "d"])
        );
        assert_eq!(
            keep_unknown(&server, &known, Vec::new()),
            ids(&["x", "y", "z"])
        );
    }

    /// A copy holding entries none of which the server can name is not
    /// pushed as an empty list over the server's. One emptied on purpose is.
    #[test]
    fn only_an_empty_playlist_empties_the_server_copy() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("koan.db")).unwrap();
        upsert_track(&db.conn, &remote_meta("One", "s1")).unwrap();
        let local = upsert_track(&db.conn, &meta("Here", &dir.path().join("l.flac"))).unwrap();

        let server = std::sync::Arc::new(parking_lot::Mutex::new(Server {
            lists: vec![("p1".into(), vec!["s1".into()], 1)],
            ..Default::default()
        }));
        let url = serve(server.clone());
        let client = SubsonicClient::new(&url, "u", "pw");
        let account = account_key(&url, "u");
        reconcile_playlists(&db, &client, &url, "u");
        let id = queries::playlist_by_remote_id(&db.conn, "p1")
            .unwrap()
            .unwrap()
            .id;

        let only = entries(&db, id);
        queries::add_tracks(&db.conn, id, &[local]).unwrap();
        queries::remove_entries(&db.conn, id, &[only[0].0]).unwrap();
        assert!(push(&db, &client, &account, id).is_err());
        assert_eq!(server.lock().lists[0].1, ["s1"]);

        let rest = entries(&db, id);
        queries::remove_entries(&db.conn, id, &[rest[0].0]).unwrap();
        assert!(push(&db, &client, &account, id).is_ok());
        assert!(server.lock().lists[0].1.is_empty());
    }

    /// A playlist missing from the listing is deleted here only once the
    /// server says it does not have it: a listing that comes back empty
    /// deletes nothing.
    #[test]
    fn only_a_playlist_the_server_says_is_gone_is_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("koan.db")).unwrap();
        upsert_track(&db.conn, &remote_meta("One", "s1")).unwrap();

        let server = std::sync::Arc::new(parking_lot::Mutex::new(Server {
            lists: vec![
                ("p1".into(), vec!["s1".into()], 1),
                ("p2".into(), vec!["s1".into()], 2),
            ],
            ..Default::default()
        }));
        let url = serve(server.clone());
        let client = SubsonicClient::new(&url, "u", "pw");
        reconcile_playlists(&db, &client, &url, "u");
        let held = || {
            queries::list_playlists(&db.conn, queries::LOCAL_USER)
                .unwrap()
                .len()
        };
        assert_eq!(held(), 2);

        server.lock().hide_listing = true;
        reconcile_playlists(&db, &client, &url, "u");
        assert_eq!(held(), 2, "nothing deleted on an empty listing");

        {
            let mut server = server.lock();
            server.hide_listing = false;
            server.lists.remove(0);
        }
        reconcile_playlists(&db, &client, &url, "u");
        assert_eq!(held(), 1, "one deleted on the server is deleted here");
    }

    #[test]
    fn another_account_keeps_the_playlists_and_pushes_them_as_new() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("koan.db")).unwrap();
        let r1 = upsert_track(&db.conn, &remote_meta("One", "s1")).unwrap();
        let id = queries::create_playlist(&db.conn, queries::LOCAL_USER, "Road", None).unwrap();
        queries::add_tracks(&db.conn, id, &[r1]).unwrap();
        queries::set_playlist_remote(&db.conn, id, "old-1", Some("u"), false, "u@http://old")
            .unwrap();

        let server = std::sync::Arc::new(parking_lot::Mutex::new(Server::default()));
        let url = serve(server.clone());
        let client = SubsonicClient::new(&url, "u", "pw");
        let sync = reconcile_playlists(&db, &client, &url, "u");

        let list = queries::get_playlist(&db.conn, id).unwrap().expect("kept");
        assert_eq!(list.track_count, 1);
        assert_eq!(sync.pushed, 1);
        assert_eq!(list.remote_id.as_deref(), Some("p1"));
    }

    #[test]
    fn concurrent_pushes_create_one_server_playlist() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("koan.db");
        let db = Database::open(&path).unwrap();
        let r1 = upsert_track(&db.conn, &remote_meta("One", "s1")).unwrap();
        let id = queries::create_playlist(&db.conn, queries::LOCAL_USER, "Road", None).unwrap();
        queries::add_tracks(&db.conn, id, &[r1]).unwrap();

        let server = std::sync::Arc::new(parking_lot::Mutex::new(Server::default()));
        let url = serve(server.clone());
        let pushes: Vec<_> = (0..2)
            .map(|_| {
                let (path, url) = (path.clone(), url.clone());
                std::thread::spawn(move || {
                    let db = Database::open(&path).unwrap();
                    let client = SubsonicClient::new(&url, "u", "pw");
                    push(&db, &client, &account_key(&url, "u"), id)
                })
            })
            .collect();
        for p in pushes {
            p.join().unwrap().unwrap();
        }
        assert_eq!(server.lock().creates_without_id, 1);
        assert_eq!(server.lock().lists.len(), 1);
    }
}
