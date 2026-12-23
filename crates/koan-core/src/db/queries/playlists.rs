//! Playlists: named, ordered lists of library tracks.
//!
//! A playlist holds what Subsonic holds — a name, a comment, an owner, a public
//! flag and an ordered list of songs — so one made here and one made on the
//! server are the same object and can be reconciled without inventing fields
//! the server has nowhere to put. The two exceptions are local by nature: where
//! a playlist sits in your sidebar, and whether you like to look at it grouped
//! by album.
//!
//! Order is stored as an explicit `position` rather than implied by rowid,
//! because the same track may appear twice and both copies have to keep their
//! place.

use std::collections::{HashMap, HashSet, VecDeque};

use rusqlite::{Connection, OptionalExtension, params};

use super::TrackRow;
use super::auth::resolve_user;
use crate::db::connection::DbError;

/// A playlist and what can be known about it without reading its tracks.
#[derive(Debug, Clone)]
pub struct PlaylistRow {
    pub id: i64,
    /// What every surface publishes as its id; see `queries::uids`.
    pub uid: String,
    pub name: String,
    pub comment: Option<String>,
    pub public: bool,
    /// The server's name for whoever owns it, or the owning account's.
    pub owner: Option<String>,
    /// The user it belongs to, resolved (see `queries::auth::resolve_user`).
    pub user_id: i64,
    pub remote_id: Option<String>,
    pub created_at: String,
    pub changed_at: String,
    /// Where it sits in the sidebar. Local only.
    pub sort_order: i64,
    /// Grouped by album, one row per track, or `None` to follow the default.
    /// Local only — a view preference is about this machine, not the playlist.
    pub grouped: Option<bool>,
    pub track_count: i64,
    pub duration_ms: i64,
    /// Bumped by every local edit.
    pub revision: i64,
    /// The `revision` the last push or pull covered.
    pub synced_revision: Option<i64>,
    /// The server's `changed` as of the last push or pull.
    pub remote_changed: Option<String>,
    /// A smart playlist's rules, as JSON (see `crate::smart`).
    pub rules: Option<String>,
    /// The file in a library folder it was read from. The file decides its
    /// name and what it holds, so neither is edited here.
    pub source_path: Option<String>,
    /// Its contents are not for editing: a smart playlist, one read from a
    /// file in the library, or one the server says is read-only.
    pub readonly: bool,
}

const SELECT: &str = "SELECT p.id, p.name, p.comment, p.public, COALESCE(p.owner, u.username),
            p.remote_id, p.created_at, p.changed_at, p.sort_order, p.grouped,
            COUNT(pt.track_id), COALESCE(SUM(t.duration_ms), 0), p.user_id,
            COALESCE(p.uid, CAST(p.id AS TEXT)), p.revision, p.synced_revision, p.remote_changed,
            p.rules, (p.readonly != 0 OR p.source_path IS NOT NULL), p.source_path
     FROM playlists p
     LEFT JOIN users u ON u.id = p.user_id
     LEFT JOIN playlist_tracks pt ON pt.playlist_id = p.id
     LEFT JOIN tracks t ON t.id = pt.track_id";

fn row_to_playlist(row: &rusqlite::Row) -> rusqlite::Result<PlaylistRow> {
    Ok(PlaylistRow {
        id: row.get(0)?,
        name: row.get(1)?,
        comment: row.get(2)?,
        public: row.get::<_, i64>(3)? != 0,
        owner: row.get(4)?,
        remote_id: row.get(5)?,
        created_at: row.get(6)?,
        changed_at: row.get(7)?,
        sort_order: row.get(8)?,
        grouped: row.get::<_, Option<i64>>(9)?.map(|g| g != 0),
        track_count: row.get(10)?,
        duration_ms: row.get(11)?,
        user_id: row.get(12)?,
        uid: row.get(13)?,
        revision: row.get(14)?,
        synced_revision: row.get(15)?,
        remote_changed: row.get(16)?,
        readonly: row.get::<_, Option<String>>(17)?.is_some() || row.get::<_, i64>(18)? != 0,
        rules: row.get(17)?,
        source_path: row.get(19)?,
    })
}

impl PlaylistRow {
    /// Whether `user` (resolved) may see it: their own, or anyone's public one.
    pub fn readable_by(&self, user: i64) -> bool {
        self.user_id == user || self.public
    }

    /// Whether `user` (resolved) may change it: their own only.
    pub fn editable_by(&self, user: i64) -> bool {
        self.user_id == user
    }

    /// Whether it has local edits the server has not had.
    pub fn unsynced(&self) -> bool {
        self.synced_revision != Some(self.revision)
    }
}

/// `user`'s playlists and everyone's public ones, in sidebar order.
pub fn list_playlists(conn: &Connection, user: i64) -> Result<Vec<PlaylistRow>, DbError> {
    let mut stmt = conn.prepare(&format!(
        "{SELECT} WHERE p.user_id = ?1 OR p.public = 1
         GROUP BY p.id ORDER BY p.sort_order, p.name COLLATE LIBRARY"
    ))?;
    let rows = stmt
        .query_map([resolve_user(conn, user)?], row_to_playlist)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub fn get_playlist(conn: &Connection, id: i64) -> Result<Option<PlaylistRow>, DbError> {
    let result = conn.query_row(
        &format!("{SELECT} WHERE p.id = ?1 GROUP BY p.id"),
        params![id],
        row_to_playlist,
    );
    match result {
        Ok(row) => Ok(Some(row)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub fn playlist_by_remote_id(
    conn: &Connection,
    remote_id: &str,
) -> Result<Option<PlaylistRow>, DbError> {
    let result = conn.query_row(
        &format!("{SELECT} WHERE p.remote_id = ?1 GROUP BY p.id"),
        params![remote_id],
        row_to_playlist,
    );
    match result {
        Ok(row) => Ok(Some(row)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Create an empty playlist of `user`'s and return its id.
///
/// New playlists go to the top of the sidebar: you just made it, so it is the
/// one you are about to use.
pub fn create_playlist(
    conn: &Connection,
    user: i64,
    name: &str,
    comment: Option<&str>,
) -> Result<i64, DbError> {
    let top: i64 = conn
        .query_row(
            "SELECT COALESCE(MIN(sort_order), 0) - 1 FROM playlists",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    conn.execute(
        "INSERT INTO playlists (name, comment, sort_order, user_id) VALUES (?1, ?2, ?3, ?4)",
        params![name, comment, top, resolve_user(conn, user)?],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn delete_playlist(conn: &Connection, id: i64) -> Result<bool, DbError> {
    Ok(conn.execute("DELETE FROM playlists WHERE id = ?1", params![id])? > 0)
}

pub fn rename_playlist(conn: &Connection, id: i64, name: &str) -> Result<bool, DbError> {
    Ok(conn.execute(
        "UPDATE playlists SET name = ?2, changed_at = datetime('now'), revision = revision + 1
         WHERE id = ?1",
        params![id, name],
    )? > 0)
}

/// Set the sidebar order from the ids in the order they should appear.
pub fn reorder_playlists(conn: &Connection, ids: &[i64]) -> Result<(), DbError> {
    super::atomically(conn, || {
        let mut update =
            conn.prepare_cached("UPDATE playlists SET sort_order = ?2 WHERE id = ?1")?;
        for (position, id) in ids.iter().enumerate() {
            update.execute(params![id, position as i64])?;
        }
        Ok(())
    })
}

/// `current` with the members `wanted` names put in `wanted`'s order, each
/// taking one of the places the named members held between them. The rest
/// keep their places, so a playlist the other side has not heard of stays
/// beside the neighbours it had. Names `current` lacks are ignored.
pub fn merge_order<T: Eq + std::hash::Hash + Clone>(current: &[T], wanted: &[T]) -> Vec<T> {
    let present: HashSet<&T> = current.iter().collect();
    let mut seen = HashSet::new();
    let named: Vec<&T> = wanted
        .iter()
        .filter(|item| present.contains(item) && seen.insert(*item))
        .collect();
    let mut named = named.into_iter();
    current
        .iter()
        .map(|item| match seen.contains(item) {
            true => named.next().expect("one named member per place").clone(),
            false => item.clone(),
        })
        .collect()
}

/// Set the order of `user`'s own playlists from `ids`, as [`merge_order`]
/// merges it: a server keeping an account's order. Ids of playlists the
/// account does not own are ignored, since their places are their owners'.
pub fn set_account_playlist_order(
    conn: &Connection,
    user: i64,
    ids: &[i64],
) -> Result<(), DbError> {
    super::atomically(conn, || {
        let owned: Vec<i64> = conn
            .prepare(
                "SELECT id FROM playlists WHERE user_id = ?1
                 ORDER BY sort_order, name COLLATE LIBRARY",
            )?
            .query_map([resolve_user(conn, user)?], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        reorder_playlists(conn, &merge_order(&owned, ids))
    })
}

/// Put this device's playlists in the order a server lists them, by their
/// server ids, as [`merge_order`] merges it. Whether anything moved.
pub fn adopt_server_playlist_order(
    conn: &Connection,
    remote_ids: &[String],
) -> Result<bool, DbError> {
    super::atomically(conn, || {
        let lists = list_playlists(conn, super::LOCAL_USER)?;
        let current: Vec<i64> = lists.iter().map(|p| p.id).collect();
        let by_remote: HashMap<&str, i64> = lists
            .iter()
            .filter_map(|p| Some((p.remote_id.as_deref()?, p.id)))
            .collect();
        let wanted: Vec<i64> = remote_ids
            .iter()
            .filter_map(|r| by_remote.get(r.as_str()).copied())
            .collect();
        let merged = merge_order(&current, &wanted);
        if merged == current {
            return Ok(false);
        }
        reorder_playlists(conn, &merged)?;
        Ok(true)
    })
}

/// This device's playlists that are on its server, by their server ids, in
/// sidebar order: what a reorder sends.
pub fn remote_playlist_order(conn: &Connection) -> Result<Vec<String>, DbError> {
    Ok(list_playlists(conn, super::LOCAL_USER)?
        .into_iter()
        .filter_map(|p| p.remote_id)
        .collect())
}

/// Remember how this playlist is looked at. `None` follows the app default.
pub fn set_playlist_grouped(
    conn: &Connection,
    id: i64,
    grouped: Option<bool>,
) -> Result<(), DbError> {
    conn.execute(
        "UPDATE playlists SET grouped = ?2 WHERE id = ?1",
        params![id, grouped.map(i64::from)],
    )?;
    Ok(())
}

/// Attach a server id, and the account on that server it belongs to.
pub fn set_playlist_remote(
    conn: &Connection,
    id: i64,
    remote_id: &str,
    owner: Option<&str>,
    public: bool,
    account: &str,
) -> Result<(), DbError> {
    conn.execute(
        "UPDATE playlists SET remote_id = ?2, owner = ?3, public = ?4, remote_account = ?5
         WHERE id = ?1",
        params![id, remote_id, owner, public as i64, account],
    )?;
    super::adopt_uid(conn, super::UidKind::Playlist, id, remote_id)?;
    Ok(())
}

/// Record whether the server will take edits to this playlist's contents
/// (OpenSubsonic's `readonly`: a smart playlist there).
pub fn set_playlist_readonly(conn: &Connection, id: i64, readonly: bool) -> Result<(), DbError> {
    conn.execute(
        "UPDATE playlists SET readonly = ?2 WHERE id = ?1",
        params![id, readonly as i64],
    )?;
    Ok(())
}

/// Record that the server and this copy agree: the server's `changed` stamp
/// as it now stands, and the local revision that was sent or received —
/// `None` for the current one. A push passes the revision it read before
/// sending, so an edit made while it was in flight still counts as unsynced.
pub fn mark_playlist_synced(
    conn: &Connection,
    id: i64,
    remote_changed: Option<&str>,
    revision: Option<i64>,
) -> Result<(), DbError> {
    conn.execute(
        "UPDATE playlists SET remote_changed = ?2, synced_revision = COALESCE(?3, revision)
         WHERE id = ?1",
        params![id, remote_changed, revision],
    )?;
    Ok(())
}

/// The server copy of a playlist whose songs the library does not all have:
/// its song ids in order, and those this copy never held. Pulled songs the
/// library lacked are left out of the local copy; once they arrive, this is
/// what puts them back in their places, and until then it is what tells a
/// push they were never removed here.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ServerSongs {
    pub songs: Vec<String>,
    pub missing: Vec<String>,
}

impl ServerSongs {
    /// The record for `songs`, given what each resolves to in the library
    /// (see [`track_ids_for_remote_ids`]).
    pub fn from_lookup(songs: Vec<String>, track_ids: &[Option<i64>]) -> Self {
        let missing = songs
            .iter()
            .zip(track_ids)
            .filter(|(_, t)| t.is_none())
            .map(|(s, _)| s.clone())
            .collect();
        Self { songs, missing }
    }
}

/// Record the server copy as it stands; nothing once no song is missing.
pub fn set_playlist_server_songs(
    conn: &Connection,
    id: i64,
    record: &ServerSongs,
) -> Result<(), DbError> {
    let record =
        (!record.missing.is_empty()).then(|| serde_json::to_string(record).unwrap_or_default());
    conn.execute(
        "UPDATE playlists SET server_songs = ?2 WHERE id = ?1",
        params![id, record],
    )?;
    Ok(())
}

/// What [`set_playlist_server_songs`] last recorded for a playlist.
pub fn playlist_server_songs(conn: &Connection, id: i64) -> Result<Option<ServerSongs>, DbError> {
    let record: Option<String> = conn
        .query_row(
            "SELECT server_songs FROM playlists WHERE id = ?1",
            params![id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    Ok(record.and_then(|r| serde_json::from_str(&r).ok()))
}

/// Playlists with a record of songs missing.
pub fn playlists_missing_songs(conn: &Connection) -> Result<Vec<i64>, DbError> {
    let mut stmt = conn.prepare("SELECT id FROM playlists WHERE server_songs IS NOT NULL")?;
    let rows = stmt
        .query_map([], |r| r.get(0))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Turn every playlist tied to a server account other than `account` back
/// into a local one, which the next sync pushes as new. A playlist with a
/// server id but no recorded account is taken to be `account`'s.
///
/// Without this, signing in somewhere else reads every playlist the old
/// server had as deleted on the new one.
pub fn detach_playlists_from_other_accounts(
    conn: &Connection,
    account: &str,
) -> Result<usize, DbError> {
    let detached = conn.execute(
        "UPDATE playlists SET remote_id = NULL, owner = NULL, remote_changed = NULL,
                synced_revision = NULL, remote_account = NULL, server_songs = NULL
         WHERE remote_id IS NOT NULL AND remote_account IS NOT NULL AND remote_account != ?1",
        params![account],
    )?;
    conn.execute(
        "UPDATE playlists SET remote_account = ?1
         WHERE remote_id IS NOT NULL AND remote_account IS NULL",
        params![account],
    )?;
    Ok(detached)
}

/// One entry: a place in a playlist, and the track sitting in it.
///
/// The id is the entry's, not the track's. It survives a reorder, and it is
/// what a queue item remembers — which is how the two copies of a song in one
/// playlist are told apart when one of them is playing.
#[derive(Debug, Clone)]
pub struct PlaylistEntry {
    pub id: i64,
    pub position: i64,
    pub track: TrackRow,
}

/// The entries of this playlist, in order, with their tracks.
pub fn playlist_entries(conn: &Connection, id: i64) -> Result<Vec<PlaylistEntry>, DbError> {
    let mut stmt = conn.prepare(
        "SELECT pt.id, pt.position,
                t.id, t.album_id, t.artist_id, a.name, aa.name, al.title,
                t.disc, t.track_number, t.title, t.duration_ms, t.path,
                t.codec, t.sample_rate, t.bit_depth, t.channels, t.bitrate,
                t.genre, t.source, t.remote_id, t.cached_path, al.artist_id
         FROM playlist_tracks pt
         JOIN tracks t ON t.id = pt.track_id
         LEFT JOIN artists a ON t.artist_id = a.id
         LEFT JOIN albums al ON t.album_id = al.id
         LEFT JOIN artists aa ON al.artist_id = aa.id
         WHERE pt.playlist_id = ?1
         ORDER BY pt.position",
    )?;
    let rows = stmt
        .query_map(params![id], |row| {
            Ok(PlaylistEntry {
                id: row.get(0)?,
                position: row.get(1)?,
                // The track's own columns start at 2; the mapper counts from
                // whatever offset it is given.
                track: super::tracks::row_to_track_row_at(row, 2)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// The entry ids of this playlist, in order. The cheap half of
/// [`playlist_entries`], for the times only identity and order matter.
pub fn playlist_entry_ids(conn: &Connection, id: i64) -> Result<Vec<i64>, DbError> {
    let mut stmt =
        conn.prepare("SELECT id FROM playlist_tracks WHERE playlist_id = ?1 ORDER BY position")?;
    let rows = stmt
        .query_map(params![id], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Which playlist an entry belongs to.
pub fn playlist_of_entry(conn: &Connection, entry_id: i64) -> Result<Option<i64>, DbError> {
    let found = conn
        .query_row(
            "SELECT playlist_id FROM playlist_tracks WHERE id = ?1",
            params![entry_id],
            |row| row.get(0),
        )
        .ok();
    Ok(found)
}

/// The track ids in this playlist, in order. Duplicates kept.
pub fn playlist_track_ids(conn: &Connection, id: i64) -> Result<Vec<i64>, DbError> {
    let mut stmt = conn
        .prepare("SELECT track_id FROM playlist_tracks WHERE playlist_id = ?1 ORDER BY position")?;
    let rows = stmt
        .query_map(params![id], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// The tracks in this playlist, in order, with full metadata.
pub fn playlist_tracks(conn: &Connection, id: i64) -> Result<Vec<TrackRow>, DbError> {
    playlist_tracks_part(conn, id, 0, None)
}

/// The tracks of a playlist from place `from` on, at most `limit` of them.
pub fn playlist_tracks_part(
    conn: &Connection,
    id: i64,
    from: u32,
    limit: Option<u32>,
) -> Result<Vec<TrackRow>, DbError> {
    let mut stmt = conn.prepare(
        "SELECT t.id, t.album_id, t.artist_id, a.name, aa.name, al.title,
                t.disc, t.track_number, t.title, t.duration_ms, t.path,
                t.codec, t.sample_rate, t.bit_depth, t.channels, t.bitrate,
                t.genre, t.source, t.remote_id, t.cached_path, al.artist_id
         FROM playlist_tracks pt
         JOIN tracks t ON t.id = pt.track_id
         LEFT JOIN artists a ON t.artist_id = a.id
         LEFT JOIN albums al ON t.album_id = al.id
         LEFT JOIN artists aa ON al.artist_id = aa.id
         WHERE pt.playlist_id = ?1
         ORDER BY pt.position
         LIMIT ?2 OFFSET ?3",
    )?;
    // A negative limit is none.
    let limit = limit.map_or(-1, i64::from);
    let rows = stmt
        .query_map(params![id, limit, from], super::tracks::row_to_track_row)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Append tracks to the end. Returns the new entries' ids.
///
/// A track id that names no track refuses the whole write with
/// [`DbError::MissingTracks`]: a playlist shorter than the person asked for,
/// reported as a success, is worse than an error they can see.
///
/// A track already in the playlist is added again rather than skipped: putting
/// a song in twice is a thing people do on purpose, and silently refusing it is
/// worse than the duplicate.
pub fn add_tracks(conn: &Connection, id: i64, track_ids: &[i64]) -> Result<Vec<i64>, DbError> {
    if track_ids.is_empty() {
        return Ok(Vec::new());
    }
    super::atomically(conn, || {
        let mut next: i64 = conn.query_row(
            "SELECT COALESCE(MAX(position), -1) + 1 FROM playlist_tracks WHERE playlist_id = ?1",
            params![id],
            |r| r.get(0),
        )?;
        let mut insert = conn.prepare_cached(INSERT_ENTRY)?;
        let mut added = Vec::new();
        let mut missing = Vec::new();
        for &track_id in track_ids {
            if insert.execute(params![id, next, track_id])? > 0 {
                next += 1;
                added.push(conn.last_insert_rowid());
            } else {
                missing.push(track_id);
            }
        }
        if !missing.is_empty() {
            return Err(DbError::MissingTracks(missing));
        }
        touch(conn, id)?;
        Ok(added)
    })
}

/// Insert one entry, unless its track has gone: a track that no longer exists
/// would fail the foreign key and take the whole edit down with it.
const INSERT_ENTRY: &str = "INSERT INTO playlist_tracks (playlist_id, position, track_id)
     SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM tracks WHERE id = ?3)";

/// Positions are unique per playlist, so they cannot be rewritten in place
/// without colliding on the way through. Entries are first moved to negative
/// positions, out of the way of anything the table holds, then flipped back.
const FLIP_NEGATIVE_POSITIONS: &str = "UPDATE playlist_tracks SET position = -position - 1
     WHERE playlist_id = ?1 AND position < 0";

/// Put the entries in this order. Ids are kept, so nothing holding a reference
/// to an entry loses it because the playlist was rearranged.
///
/// Entries not named keep their order relative to each other, after the named
/// ones: a caller reordering a list that has since grown loses nothing. An id
/// named twice, or naming no entry of this playlist, is ignored.
pub fn reorder_entries(conn: &Connection, id: i64, entry_ids: &[i64]) -> Result<(), DbError> {
    super::atomically(conn, || {
        let current: Vec<i64> = conn
            .prepare_cached(
                "SELECT id FROM playlist_tracks WHERE playlist_id = ?1 ORDER BY position",
            )?
            .query_map(params![id], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let present: HashSet<i64> = current.iter().copied().collect();
        let mut placed = HashSet::new();
        let mut order: Vec<i64> = entry_ids
            .iter()
            .copied()
            .filter(|e| present.contains(e) && placed.insert(*e))
            .collect();
        order.extend(current.into_iter().filter(|e| !placed.contains(e)));
        let mut update = conn.prepare_cached(
            "UPDATE playlist_tracks SET position = ?3 WHERE id = ?1 AND playlist_id = ?2",
        )?;
        for (position, entry) in order.iter().enumerate() {
            update.execute(params![entry, id, -(position as i64) - 1])?;
        }
        conn.execute(FLIP_NEGATIVE_POSITIONS, params![id])?;
        touch(conn, id)
    })
}

/// `order` with the entries `moving` names lifted out and put back, in the
/// order they had, just before `before`: at the end when `before` is `None`,
/// and before the first entry after it that stays when it is itself moving.
/// `None` when `before` names no entry of `order`. Every other entry keeps its place, so a caller
/// that lists only some of the entries (offline, those with a file here)
/// moves them among the rest without disturbing what it does not show.
pub fn spliced(order: &[i64], moving: &[i64], before: Option<i64>) -> Option<Vec<i64>> {
    let from = match before {
        Some(b) => Some(order.iter().position(|e| *e == b)?),
        None => None,
    };
    let lifted: HashSet<i64> = moving.iter().copied().collect();
    let moved: Vec<i64> = order
        .iter()
        .copied()
        .filter(|e| lifted.contains(e))
        .collect();
    let mut kept: Vec<i64> = order
        .iter()
        .copied()
        .filter(|e| !lifted.contains(e))
        .collect();
    let at = from
        .and_then(|from| order[from..].iter().find(|e| !lifted.contains(e)))
        .and_then(|anchor| kept.iter().position(|e| e == anchor))
        .unwrap_or(kept.len());
    kept.splice(at..at, moved);
    Some(kept)
}

/// Moves the entries `moving` names to just before the entry `before` (the
/// end when `None`), among all of the playlist's entries: see `spliced`.
/// `MissingEntry` when `before` is no longer in the playlist, and the
/// caller's transaction, an add before it included, rolls back.
pub fn move_entries(
    conn: &Connection,
    id: i64,
    moving: &[i64],
    before: Option<i64>,
) -> Result<(), DbError> {
    super::atomically(conn, || {
        let order: Vec<i64> = playlist_entries(conn, id)?
            .into_iter()
            .map(|e| e.id)
            .collect();
        let order = spliced(&order, moving, before)
            .ok_or_else(|| DbError::MissingEntry(before.unwrap_or_default()))?;
        reorder_entries(conn, id, &order)
    })
}

/// Drop entries by id. Everything after them closes up.
pub fn remove_entries(conn: &Connection, id: i64, entry_ids: &[i64]) -> Result<usize, DbError> {
    super::atomically(conn, || {
        let mut delete =
            conn.prepare_cached("DELETE FROM playlist_tracks WHERE id = ?1 AND playlist_id = ?2")?;
        let mut removed = 0;
        for entry in entry_ids {
            removed += delete.execute(params![entry, id])?;
        }
        if removed > 0 {
            renumber(conn, id)?;
            touch(conn, id)?;
        }
        Ok(removed)
    })
}

/// Close the gaps left by a removal, keeping the order and the ids.
fn renumber(conn: &Connection, id: i64) -> Result<(), DbError> {
    super::atomically(conn, || {
        let order: Vec<i64> = conn
            .prepare_cached(
                "SELECT id FROM playlist_tracks WHERE playlist_id = ?1 ORDER BY position",
            )?
            .query_map(params![id], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let mut update =
            conn.prepare_cached("UPDATE playlist_tracks SET position = ?2 WHERE id = ?1")?;
        for (position, entry) in order.iter().enumerate() {
            update.execute(params![entry, -(position as i64) - 1])?;
        }
        conn.execute(FLIP_NEGATIVE_POSITIONS, params![id])?;
        Ok(())
    })
}

/// Replace the whole contents in one go.
///
/// Entry ids do not survive this, so it is only for the case where they cannot
/// mean anything anyway: the server handing over its copy of the playlist,
/// which knows nothing about them. Editing goes through [`reorder_entries`] and
/// [`remove_entries`].
///
/// Positions are rewritten from zero, so nothing depends on what was there
/// before. Refuses, as [`add_tracks`] does, when a track id names no track.
pub fn set_playlist_tracks(conn: &Connection, id: i64, track_ids: &[i64]) -> Result<(), DbError> {
    super::atomically(conn, || {
        conn.execute(
            "DELETE FROM playlist_tracks WHERE playlist_id = ?1",
            params![id],
        )?;
        let mut insert = conn.prepare_cached(INSERT_ENTRY)?;
        let mut next = 0i64;
        let mut missing = Vec::new();
        for &track_id in track_ids {
            if insert.execute(params![id, next, track_id])? > 0 {
                next += 1;
            } else {
                missing.push(track_id);
            }
        }
        if !missing.is_empty() {
            return Err(DbError::MissingTracks(missing));
        }
        touch(conn, id)
    })
}

/// Make the playlist hold exactly these tracks, in this order, keeping the
/// ids of entries whose track stays. Whether anything changed: a list that
/// already matches writes nothing and is not marked changed.
///
/// What a smart playlist's evaluation goes through, so a queue following it
/// keeps the items whose tracks are still selected.
pub(crate) fn replace_entries(
    conn: &Connection,
    id: i64,
    track_ids: &[i64],
) -> Result<bool, DbError> {
    super::atomically(conn, || {
        let existing = positioned_entries(conn, id)?;
        if existing.iter().map(|e| e.1).eq(track_ids.iter().copied()) {
            return Ok(false);
        }
        let mut spare: HashMap<i64, VecDeque<i64>> = HashMap::new();
        for &(entry, track, _) in &existing {
            spare.entry(track).or_default().push_back(entry);
        }
        let merged: Vec<(Option<i64>, i64)> = track_ids
            .iter()
            .map(|&t| (spare.get_mut(&t).and_then(|q| q.pop_front()), t))
            .collect();
        write_order(conn, id, &existing, spare.into_values().flatten(), &merged)?;
        touch(conn, id)?;
        Ok(true)
    })
}

/// A playlist's entries in order: id, track and stored position.
fn positioned_entries(conn: &Connection, id: i64) -> Result<Vec<(i64, i64, i64)>, DbError> {
    let mut stmt = conn.prepare_cached(
        "SELECT id, track_id, position FROM playlist_tracks WHERE playlist_id = ?1
         ORDER BY position",
    )?;
    let rows = stmt.query_map(params![id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Delete `gone`, then lay `merged` out at positions 0.., each an existing
/// entry or a track to insert. Only entries whose position changes are
/// written: one track added to a long playlist moves nothing ahead of it.
/// Every entry the playlist keeps must be in `merged`, so the positions an
/// unmoved entry holds are its own.
fn write_order(
    conn: &Connection,
    id: i64,
    existing: &[(i64, i64, i64)],
    gone: impl IntoIterator<Item = i64>,
    merged: &[(Option<i64>, i64)],
) -> Result<(), DbError> {
    let mut delete = conn.prepare_cached("DELETE FROM playlist_tracks WHERE id = ?1")?;
    for entry in gone {
        delete.execute(params![entry])?;
    }
    let was: HashMap<i64, i64> = existing.iter().map(|&(e, _, p)| (e, p)).collect();
    let mut update =
        conn.prepare_cached("UPDATE playlist_tracks SET position = ?2 WHERE id = ?1")?;
    let mut insert = conn.prepare_cached(INSERT_ENTRY)?;
    for (position, (entry, track)) in merged.iter().enumerate() {
        let position = position as i64;
        match entry {
            Some(entry) if was.get(entry) == Some(&position) => {}
            Some(entry) => {
                update.execute(params![entry, -position - 1])?;
            }
            None => {
                insert.execute(params![id, -position - 1, track])?;
            }
        }
    }
    conn.execute(FLIP_NEGATIVE_POSITIONS, params![id])?;
    Ok(())
}

/// A playlist's entries, in order: each one's id and its track. What an undo
/// puts back — see [`restore_entries`].
pub fn entry_snapshot(conn: &Connection, id: i64) -> Result<Vec<(i64, i64)>, DbError> {
    let mut stmt = conn.prepare_cached(
        "SELECT id, track_id FROM playlist_tracks WHERE playlist_id = ?1 ORDER BY position",
    )?;
    let rows = stmt.query_map(params![id], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Put a playlist back exactly as an [`entry_snapshot`] found it.
///
/// Unlike [`set_playlist_tracks`], entries keep their ids, so a queue
/// following the playlist stays locked to it through an undo. An id another
/// playlist has taken since is given a new one; a track gone from the library
/// is left out, as adding it would be refused.
pub fn restore_entries(conn: &Connection, id: i64, entries: &[(i64, i64)]) -> Result<(), DbError> {
    super::atomically(conn, || {
        conn.execute(
            "DELETE FROM playlist_tracks WHERE playlist_id = ?1",
            params![id],
        )?;
        let mut insert = conn.prepare_cached(
            "INSERT INTO playlist_tracks (id, playlist_id, position, track_id)
             SELECT CASE WHEN EXISTS (SELECT 1 FROM playlist_tracks WHERE id = ?1) THEN NULL ELSE ?1 END,
                    ?2, ?3, ?4
             WHERE EXISTS (SELECT 1 FROM tracks WHERE id = ?4)",
        )?;
        let mut next = 0i64;
        for (entry_id, track_id) in entries {
            if insert.execute(params![entry_id, id, next, track_id])? > 0 {
                next += 1;
            }
        }
        touch(conn, id)
    })
}

/// Take the server's copy of the contents, keeping what only this copy can hold.
///
/// Entries whose track has no server id never went to the server, so its copy
/// cannot mention them; they stay, at their old positions as near as the new
/// length allows. Entries for tracks still present keep their ids, so a queue
/// following the playlist stays locked to it. Does not mark the playlist
/// changed: this is the server's copy, not an edit.
pub fn merge_server_tracks(
    conn: &Connection,
    id: i64,
    server_track_ids: &[i64],
) -> Result<(), DbError> {
    super::atomically(conn, || {
        merge_server_tracks_inner(conn, id, server_track_ids)
    })
}

fn merge_server_tracks_inner(
    conn: &Connection,
    id: i64,
    server_track_ids: &[i64],
) -> Result<(), DbError> {
    let existing: Vec<(i64, i64, i64, bool)> = {
        let mut stmt = conn.prepare(
            "SELECT pt.id, pt.track_id, pt.position, t.remote_id IS NULL FROM playlist_tracks pt
             JOIN tracks t ON t.id = pt.track_id
             WHERE pt.playlist_id = ?1 ORDER BY pt.position",
        )?;
        stmt.query_map(params![id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<Result<Vec<_>, _>>()?
    };

    // Each local-only entry at its old index, the server's tracks filling the
    // places between in order; past the end of those, at the end.
    let mut merged: Vec<(Option<i64>, i64)> = Vec::with_capacity(server_track_ids.len());
    let mut server = server_track_ids.iter();
    for (index, &(entry, track, _, local_only)) in existing.iter().enumerate() {
        if !local_only {
            continue;
        }
        while merged.len() < index {
            let Some(&t) = server.next() else { break };
            merged.push((None, t));
        }
        merged.push((Some(entry), track));
    }
    merged.extend(server.map(|&t| (None, t)));

    let mut spare: HashMap<i64, VecDeque<i64>> = HashMap::new();
    for &(entry, track, _, local_only) in &existing {
        if !local_only {
            spare.entry(track).or_default().push_back(entry);
        }
    }
    for (entry, track) in merged.iter_mut().filter(|(e, _)| e.is_none()) {
        *entry = spare.get_mut(track).and_then(|q| q.pop_front());
    }
    let existing: Vec<(i64, i64, i64)> = existing.iter().map(|&(e, t, p, _)| (e, t, p)).collect();
    write_order(conn, id, &existing, spare.into_values().flatten(), &merged)
}

/// Up to four covers for the playlist's tile, one per album.
///
/// Album ids, because art is stored and cached per record: naming a track here
/// asks for the same sleeve under a second key, which is a second round trip on
/// a remote library and a second copy on disk — and it hides the record from
/// whatever the caller knows about albums whose art is really the server's
/// placeholder. Distinct albums, in playlist order: four copies of the same
/// sleeve is not a mosaic.
pub fn playlist_cover_album_ids(conn: &Connection, id: i64) -> Result<Vec<i64>, DbError> {
    let mut stmt = conn.prepare(
        "SELECT MIN(pt.position), t.album_id
         FROM playlist_tracks pt
         JOIN tracks t ON t.id = pt.track_id
         WHERE pt.playlist_id = ?1 AND t.album_id IS NOT NULL
         GROUP BY t.album_id
         ORDER BY MIN(pt.position)
         LIMIT 4",
    )?;
    let rows = stmt
        .query_map(params![id], |row| row.get::<_, i64>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// `user`'s playlists that have never been pushed to a server. Smart ones
/// and ones read from files are never pushed: the server would hold a copy
/// that nothing keeps up to date.
pub fn playlists_without_remote(conn: &Connection, user: i64) -> Result<Vec<PlaylistRow>, DbError> {
    let mut stmt = conn.prepare(&format!(
        "{SELECT} WHERE p.remote_id IS NULL AND p.user_id = ?1 AND p.rules IS NULL
           AND p.source_path IS NULL
         GROUP BY p.id ORDER BY p.sort_order"
    ))?;
    let rows = stmt
        .query_map([resolve_user(conn, user)?], row_to_playlist)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Local track ids for a list of the server's song ids, in the order given.
///
/// `None` where the library has never seen that song — a playlist can name
/// tracks a partial sync has not reached yet, and dropping them silently would
/// reorder everything after them.
pub fn track_ids_for_remote_ids(
    conn: &Connection,
    remote_ids: &[String],
) -> Result<Vec<Option<i64>>, DbError> {
    let mut stmt = conn.prepare("SELECT id FROM tracks WHERE remote_id = ?1")?;
    let mut out = Vec::with_capacity(remote_ids.len());
    for remote_id in remote_ids {
        out.push(
            stmt.query_row(params![remote_id], |row| row.get::<_, i64>(0))
                .optional()?,
        );
    }
    Ok(out)
}

/// The server's song ids for a playlist's tracks, in order, skipping any the
/// server does not know about.
pub fn remote_ids_for_playlist(conn: &Connection, id: i64) -> Result<Vec<String>, DbError> {
    let mut stmt = conn.prepare(
        "SELECT t.remote_id FROM playlist_tracks pt
         JOIN tracks t ON t.id = pt.track_id
         WHERE pt.playlist_id = ?1 AND t.remote_id IS NOT NULL
         ORDER BY pt.position",
    )?;
    let rows = stmt
        .query_map(params![id], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Mark the playlist as changed now. Callers that rewrite the track list go
/// through this so the reconciler can tell whose copy is newer.
fn touch(conn: &Connection, id: i64) -> Result<(), DbError> {
    conn.execute(
        "UPDATE playlists SET changed_at = datetime('now'), revision = revision + 1 WHERE id = ?1",
        params![id],
    )?;
    Ok(())
}

/// Who can see these playlists, by username: their owner, when none of them
/// is public and one account owns them all. `None` when anyone could.
pub fn private_owner(conn: &Connection, playlists: &[i64]) -> Result<Option<String>, DbError> {
    let mut stmt = conn.prepare_cached(
        "SELECT p.public, u.username FROM playlists p LEFT JOIN users u ON u.id = p.user_id
         WHERE p.id IN (SELECT value FROM json_each(?1))",
    )?;
    let rows: Vec<(bool, Option<String>)> = stmt
        .query_map([super::json_list(playlists)], |r| {
            Ok((r.get::<_, i64>(0)? != 0, r.get(1)?))
        })?
        .collect::<Result<_, _>>()?;
    if rows.iter().any(|(public, _)| *public) {
        return Ok(None);
    }
    let mut owners = rows.into_iter().map(|(_, owner)| owner);
    let Some(Some(first)) = owners.next() else {
        return Ok(None);
    };
    Ok(owners
        .all(|o| o.as_deref() == Some(first.as_str()))
        .then_some(first))
}

#[cfg(test)]
mod splice_tests {
    use super::spliced;

    #[test]
    fn moved_entries_land_before_the_anchor_in_their_order() {
        let order = [1, 2, 3, 4, 5];
        assert_eq!(spliced(&order, &[4, 2], Some(1)).unwrap(), [2, 4, 1, 3, 5]);
        assert_eq!(spliced(&order, &[1], None).unwrap(), [2, 3, 4, 5, 1]);
        assert_eq!(
            spliced(&order, &[1], Some(99)),
            None,
            "an anchor gone is no place"
        );
    }

    /// The caller saw 1, 3 and 5 (2 and 4 have no file here) and dragged 5
    /// before 3: the hidden entries keep their places.
    #[test]
    fn hidden_entries_keep_their_places() {
        assert_eq!(
            spliced(&[1, 2, 3, 4, 5], &[5], Some(3)).unwrap(),
            [1, 2, 5, 3, 4]
        );
    }

    /// An anchor that is itself moving means the first entry after it that
    /// stays.
    #[test]
    fn an_anchor_among_the_moved_is_the_next_that_stays() {
        assert_eq!(
            spliced(&[1, 2, 3, 4], &[2, 3], Some(2)).unwrap(),
            [1, 2, 3, 4]
        );
        assert_eq!(
            spliced(&[1, 2, 3, 4], &[3, 4], Some(3)).unwrap(),
            [1, 2, 3, 4]
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::queries::LOCAL_USER;
    use crate::db::queries::{sample_meta, upsert_track};

    fn test_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "on").unwrap();
        crate::db::schema::create_tables(&conn).unwrap();
        conn
    }

    fn track(conn: &Connection, title: &str, album: &str) -> i64 {
        upsert_track(conn, &sample_meta(title, "Artist", album)).unwrap()
    }

    /// Placing before an entry another device has removed writes nothing,
    /// and an add in the same transaction goes back with it.
    #[test]
    fn a_place_that_is_gone_rolls_the_edit_back() {
        let conn = test_conn();
        let id = create_playlist(&conn, LOCAL_USER, "P", None).unwrap();
        let (a, b, c) = (
            track(&conn, "a", "x"),
            track(&conn, "b", "x"),
            track(&conn, "c", "x"),
        );
        let first = add_tracks(&conn, id, &[a, b]).unwrap();
        let order = || -> Vec<i64> {
            playlist_entries(&conn, id)
                .unwrap()
                .iter()
                .map(|e| e.id)
                .collect()
        };
        let gone = first[1];
        remove_entries(&conn, id, &[gone]).unwrap();
        assert!(matches!(
            move_entries(&conn, id, &[first[0]], Some(gone)),
            Err(DbError::MissingEntry(e)) if e == gone
        ));
        let inserted: Result<(), DbError> = crate::db::queries::atomically(&conn, || {
            let added = add_tracks(&conn, id, &[c])?;
            move_entries(&conn, id, &added, Some(gone))
        });
        assert!(inserted.is_err());
        assert_eq!(order(), [first[0]], "the add went back with the place");
    }

    /// Edits are their own transaction, and nest inside a caller's: rolling
    /// the caller back takes the edit with it.
    #[test]
    fn an_edit_inside_a_callers_transaction_rolls_back_with_it() {
        let conn = test_conn();
        let (a, b) = (track(&conn, "A", "X"), track(&conn, "B", "X"));
        let id = create_playlist(&conn, LOCAL_USER, "Mix", None).unwrap();
        add_tracks(&conn, id, &[a]).unwrap();
        assert!(conn.is_autocommit(), "committed on its own");

        let tx = conn.unchecked_transaction().unwrap();
        add_tracks(&tx, id, &[b]).unwrap();
        let entries = playlist_entry_ids(&tx, id).unwrap();
        reorder_entries(&tx, id, &[entries[1], entries[0]]).unwrap();
        assert_eq!(playlist_track_ids(&tx, id).unwrap(), [b, a]);
        drop(tx);

        assert_eq!(playlist_track_ids(&conn, id).unwrap(), [a]);
    }

    fn remote_track(conn: &Connection, title: &str) -> i64 {
        let mut meta = sample_meta(title, "Artist", "Server");
        meta.path = None;
        meta.source = "remote".into();
        meta.remote_id = Some(format!("song-{title}"));
        meta.album_remote_id = Some("album-server".into());
        upsert_track(conn, &meta).unwrap()
    }

    #[test]
    fn a_merge_keeps_local_entries_in_place_and_entry_ids() {
        let conn = test_conn();
        let (r1, r2, r3) = (
            remote_track(&conn, "R1"),
            remote_track(&conn, "R2"),
            remote_track(&conn, "R3"),
        );
        let (l1, l2) = (track(&conn, "L1", "X"), track(&conn, "L2", "X"));
        let id = create_playlist(&conn, LOCAL_USER, "Mix", None).unwrap();
        add_tracks(&conn, id, &[r1, l1, r2, l2]).unwrap();
        let before = playlist_entry_ids(&conn, id).unwrap();

        // The server reordered, dropped r1 and gained r3.
        merge_server_tracks(&conn, id, &[r2, r3]).unwrap();
        assert_eq!(playlist_track_ids(&conn, id).unwrap(), [r2, l1, r3, l2]);
        let after = playlist_entry_ids(&conn, id).unwrap();
        assert_eq!(after[0], before[2], "r2 keeps its entry");
        assert_eq!(after[1], before[1], "l1 keeps its entry");
        assert_eq!(after[3], before[3], "l2 keeps its entry");

        // A list shorter than the local entries' old places puts them last.
        merge_server_tracks(&conn, id, &[]).unwrap();
        assert_eq!(playlist_track_ids(&conn, id).unwrap(), [l1, l2]);
    }

    #[test]
    fn replacing_with_one_more_track_writes_only_that_entry() {
        let conn = test_conn();
        let tracks: Vec<i64> = (0..50)
            .map(|n| track(&conn, &format!("T{n}"), "X"))
            .collect();
        let id = create_playlist(&conn, LOCAL_USER, "Smart", None).unwrap();
        add_tracks(&conn, id, &tracks[..49]).unwrap();
        let before = conn.total_changes();
        assert!(replace_entries(&conn, id, &tracks).unwrap());
        // The insert, its flip from a negative position, and the touch.
        assert!(
            conn.total_changes() - before <= 3,
            "{} rows written",
            conn.total_changes() - before
        );
        assert_eq!(playlist_track_ids(&conn, id).unwrap(), tracks);
    }

    #[test]
    fn create_add_and_read_back_in_order() {
        let conn = test_conn();
        let a = track(&conn, "One", "Album");
        let b = track(&conn, "Two", "Album");
        let id = create_playlist(&conn, LOCAL_USER, "Evening", None).unwrap();

        assert_eq!(add_tracks(&conn, id, &[b, a]).unwrap().len(), 2);
        assert_eq!(playlist_track_ids(&conn, id).unwrap(), vec![b, a]);

        let row = get_playlist(&conn, id).unwrap().unwrap();
        assert_eq!(row.name, "Evening");
        assert_eq!(row.track_count, 2);
        assert_eq!(row.duration_ms, 480_000);
    }

    #[test]
    fn restore_puts_entries_back_with_their_ids() {
        let conn = test_conn();
        let (a, b, c) = (
            track(&conn, "A", "X"),
            track(&conn, "B", "X"),
            track(&conn, "C", "X"),
        );
        let id = create_playlist(&conn, LOCAL_USER, "Mix", None).unwrap();
        add_tracks(&conn, id, &[a, b, c]).unwrap();
        let before = entry_snapshot(&conn, id).unwrap();
        assert_eq!(
            before.iter().map(|e| e.1).collect::<Vec<_>>(),
            vec![a, b, c]
        );

        remove_entries(&conn, id, &[before[1].0]).unwrap();
        reorder_entries(&conn, id, &[before[2].0, before[0].0]).unwrap();
        restore_entries(&conn, id, &before).unwrap();

        assert_eq!(entry_snapshot(&conn, id).unwrap(), before);
    }

    #[test]
    fn the_same_track_can_appear_twice() {
        let conn = test_conn();
        let a = track(&conn, "One", "Album");
        let id = create_playlist(&conn, LOCAL_USER, "Repeat", None).unwrap();

        add_tracks(&conn, id, &[a, a]).unwrap();
        assert_eq!(playlist_track_ids(&conn, id).unwrap(), vec![a, a]);
        assert_eq!(playlist_tracks(&conn, id).unwrap().len(), 2);
    }

    #[test]
    fn entry_ids_survive_a_reorder() {
        let conn = test_conn();
        let a = track(&conn, "One", "Album");
        let b = track(&conn, "Two", "Album");
        let id = create_playlist(&conn, LOCAL_USER, "Mix", None).unwrap();
        let made = add_tracks(&conn, id, &[a, b]).unwrap();

        reorder_entries(&conn, id, &[made[1], made[0]]).unwrap();

        let entries = playlist_entries(&conn, id).unwrap();
        assert_eq!(
            entries.iter().map(|e| e.id).collect::<Vec<_>>(),
            vec![made[1], made[0]],
            "the rows swapped places and kept their identities"
        );
        assert_eq!(
            entries.iter().map(|e| e.position).collect::<Vec<_>>(),
            vec![0, 1],
            "positions are renumbered from zero"
        );
    }

    /// A reorder sent against the list as it was before an add landed names
    /// only the old entries. The new one goes after them rather than colliding
    /// with the position the reorder gave one of them.
    #[test]
    fn a_reorder_of_a_stale_list_keeps_the_entries_it_does_not_name() {
        let conn = test_conn();
        let (a, b, c) = (
            track(&conn, "One", "Album"),
            track(&conn, "Two", "Album"),
            track(&conn, "Three", "Album"),
        );
        let id = create_playlist(&conn, LOCAL_USER, "Mix", None).unwrap();
        let made = add_tracks(&conn, id, &[a, b]).unwrap();
        let added = add_tracks(&conn, id, &[c]).unwrap();

        reorder_entries(&conn, id, &[made[1], made[0], made[1], 9999]).unwrap();

        let entries = playlist_entries(&conn, id).unwrap();
        assert_eq!(
            entries.iter().map(|e| e.id).collect::<Vec<_>>(),
            vec![made[1], made[0], added[0]],
        );
        assert_eq!(
            entries.iter().map(|e| e.position).collect::<Vec<_>>(),
            vec![0, 1, 2],
        );
    }

    /// The case the whole entry id exists for: a queue item pointing at one of
    /// two copies of the same track has to keep pointing at that one.
    #[test]
    fn the_two_copies_of_a_track_are_different_entries() {
        let conn = test_conn();
        let a = track(&conn, "One", "Album");
        let b = track(&conn, "Two", "Album");
        let id = create_playlist(&conn, LOCAL_USER, "Repeat", None).unwrap();
        let made = add_tracks(&conn, id, &[a, b, a]).unwrap();
        assert_eq!(made.len(), 3);
        assert_ne!(made[0], made[2], "same track, different rows");

        // Move the second copy to the front; the first copy stays where it is.
        reorder_entries(&conn, id, &[made[2], made[0], made[1]]).unwrap();
        let entries = playlist_entries(&conn, id).unwrap();
        assert_eq!(entries[0].id, made[2]);
        assert_eq!(entries[0].track.id, a);
        assert_eq!(entries[1].id, made[0]);
    }

    #[test]
    fn removing_an_entry_closes_the_gap_and_leaves_the_rest_alone() {
        let conn = test_conn();
        let a = track(&conn, "One", "Album");
        let b = track(&conn, "Two", "Album");
        let c = track(&conn, "Three", "Album");
        let id = create_playlist(&conn, LOCAL_USER, "Mix", None).unwrap();
        let made = add_tracks(&conn, id, &[a, b, c]).unwrap();

        assert_eq!(remove_entries(&conn, id, &[made[1]]).unwrap(), 1);

        let entries = playlist_entries(&conn, id).unwrap();
        assert_eq!(
            entries
                .iter()
                .map(|e| (e.id, e.position))
                .collect::<Vec<_>>(),
            vec![(made[0], 0), (made[2], 1)],
            "the survivors keep their ids and close up"
        );
    }

    #[test]
    fn setting_the_tracks_rewrites_positions() {
        let conn = test_conn();
        let a = track(&conn, "One", "Album");
        let b = track(&conn, "Two", "Album");
        let c = track(&conn, "Three", "Album");
        let id = create_playlist(&conn, LOCAL_USER, "Mix", None).unwrap();
        add_tracks(&conn, id, &[a, b, c]).unwrap();

        set_playlist_tracks(&conn, id, &[c, a]).unwrap();
        assert_eq!(playlist_track_ids(&conn, id).unwrap(), vec![c, a]);
    }

    #[test]
    fn a_track_that_no_longer_exists_refuses_the_write() {
        let conn = test_conn();
        let a = track(&conn, "One", "Album");
        let b = track(&conn, "Two", "Album");
        let id = create_playlist(&conn, LOCAL_USER, "Mix", None).unwrap();
        add_tracks(&conn, id, &[a]).unwrap();

        assert!(matches!(
            add_tracks(&conn, id, &[b, 9999]),
            Err(DbError::MissingTracks(ids)) if ids == [9999]
        ));
        assert_eq!(playlist_track_ids(&conn, id).unwrap(), vec![a]);

        assert!(matches!(
            set_playlist_tracks(&conn, id, &[b, 9998]),
            Err(DbError::MissingTracks(ids)) if ids == [9998]
        ));
        assert_eq!(playlist_track_ids(&conn, id).unwrap(), vec![a]);
    }

    #[test]
    fn deleting_a_playlist_takes_its_members_with_it() {
        let conn = test_conn();
        let a = track(&conn, "One", "Album");
        let id = create_playlist(&conn, LOCAL_USER, "Doomed", None).unwrap();
        add_tracks(&conn, id, &[a]).unwrap();

        assert!(delete_playlist(&conn, id).unwrap());
        assert!(!delete_playlist(&conn, id).unwrap());
        let left: i64 = conn
            .query_row("SELECT COUNT(*) FROM playlist_tracks", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn deleting_a_track_removes_it_from_every_playlist() {
        let conn = test_conn();
        let a = track(&conn, "One", "Album");
        let b = track(&conn, "Two", "Album");
        let id = create_playlist(&conn, LOCAL_USER, "Mix", None).unwrap();
        add_tracks(&conn, id, &[a, b]).unwrap();

        conn.execute("DELETE FROM tracks WHERE id = ?1", params![a])
            .unwrap();
        assert_eq!(playlist_track_ids(&conn, id).unwrap(), vec![b]);
    }

    #[test]
    fn covers_are_one_per_album_in_playlist_order() {
        let conn = test_conn();
        let a1 = track(&conn, "A1", "First");
        let a2 = track(&conn, "A2", "First");
        let b1 = track(&conn, "B1", "Second");
        let id = create_playlist(&conn, LOCAL_USER, "Mix", None).unwrap();
        add_tracks(&conn, id, &[a1, a2, b1]).unwrap();

        let album_of = |track_id: i64| {
            conn.query_row(
                "SELECT album_id FROM tracks WHERE id = ?1",
                params![track_id],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
        };
        assert_eq!(
            playlist_cover_album_ids(&conn, id).unwrap(),
            vec![album_of(a1), album_of(b1)]
        );
    }

    #[test]
    fn sidebar_order_is_what_reorder_was_given() {
        let conn = test_conn();
        let a = create_playlist(&conn, LOCAL_USER, "A", None).unwrap();
        let b = create_playlist(&conn, LOCAL_USER, "B", None).unwrap();
        let c = create_playlist(&conn, LOCAL_USER, "C", None).unwrap();

        reorder_playlists(&conn, &[c, a, b]).unwrap();
        let order: Vec<i64> = list_playlists(&conn, LOCAL_USER)
            .unwrap()
            .iter()
            .map(|p| p.id)
            .collect();
        assert_eq!(order, vec![c, a, b]);
    }

    #[test]
    fn a_merged_order_keeps_the_unnamed_where_they_were() {
        assert_eq!(merge_order(&[1, 2, 3, 4], &[4, 2]), [1, 4, 3, 2]);
        assert_eq!(merge_order(&[1, 2, 3], &[3, 2, 1]), [3, 2, 1]);
        assert_eq!(merge_order(&[1, 2, 3], &[9, 3, 3, 1]), [3, 2, 1]);
        assert_eq!(merge_order::<i64>(&[1, 2], &[]), [1, 2]);
    }

    #[test]
    fn an_account_orders_only_its_own_playlists() {
        use crate::auth::Role;
        let conn = test_conn();
        let me = super::super::auth::create_user(&conn, "me", "pw", Role::User).unwrap();
        let them = super::super::auth::create_user(&conn, "them", "pw", Role::User).unwrap();
        let a = create_playlist(&conn, me, "A", None).unwrap();
        let b = create_playlist(&conn, me, "B", None).unwrap();
        let c = create_playlist(&conn, me, "C", None).unwrap();
        let theirs = create_playlist(&conn, them, "T", None).unwrap();
        reorder_playlists(&conn, &[theirs]).unwrap();
        let before = get_playlist(&conn, theirs).unwrap().unwrap().sort_order;

        set_account_playlist_order(&conn, me, &[theirs, b, a]).unwrap();
        let mine: Vec<i64> = list_playlists(&conn, me)
            .unwrap()
            .iter()
            .filter(|p| p.user_id == me)
            .map(|p| p.id)
            .collect();
        // C was named by no one and keeps the first place it held.
        assert_eq!(mine, [c, b, a]);
        assert_eq!(
            get_playlist(&conn, theirs).unwrap().unwrap().sort_order,
            before
        );
    }

    #[test]
    fn a_device_adopts_the_servers_order_around_its_local_playlists() {
        let conn = test_conn();
        let a = create_playlist(&conn, LOCAL_USER, "A", None).unwrap();
        let local = create_playlist(&conn, LOCAL_USER, "Local", None).unwrap();
        let b = create_playlist(&conn, LOCAL_USER, "B", None).unwrap();
        reorder_playlists(&conn, &[a, local, b]).unwrap();
        for (id, remote) in [(a, "ra"), (b, "rb")] {
            set_playlist_remote(&conn, id, remote, None, false, "acct").unwrap();
        }
        assert_eq!(remote_playlist_order(&conn).unwrap(), ["ra", "rb"]);

        let order = ["rb".to_string(), "unknown".into(), "ra".into()];
        assert!(adopt_server_playlist_order(&conn, &order).unwrap());
        let ids: Vec<i64> = list_playlists(&conn, LOCAL_USER)
            .unwrap()
            .iter()
            .map(|p| p.id)
            .collect();
        assert_eq!(ids, [b, local, a]);
        assert!(
            !adopt_server_playlist_order(&conn, &order).unwrap(),
            "nothing moved"
        );
    }

    #[test]
    fn the_view_preference_survives_a_round_trip() {
        let conn = test_conn();
        let id = create_playlist(&conn, LOCAL_USER, "Mix", None).unwrap();
        assert_eq!(get_playlist(&conn, id).unwrap().unwrap().grouped, None);

        set_playlist_grouped(&conn, id, Some(true)).unwrap();
        assert_eq!(
            get_playlist(&conn, id).unwrap().unwrap().grouped,
            Some(true)
        );
        set_playlist_grouped(&conn, id, None).unwrap();
        assert_eq!(get_playlist(&conn, id).unwrap().unwrap().grouped, None);
    }

    #[test]
    fn private_playlists_of_one_owner_are_that_owners_alone() {
        let conn = test_conn();
        let user = |name: &str| {
            crate::db::queries::auth::create_user(&conn, name, "password", crate::auth::Role::User)
                .unwrap()
        };
        let (jo, kim) = (user("jo"), user("kim"));
        let a = create_playlist(&conn, jo, "A", None).unwrap();
        let b = create_playlist(&conn, jo, "B", None).unwrap();
        let theirs = create_playlist(&conn, kim, "C", None).unwrap();
        assert_eq!(private_owner(&conn, &[a, b]).unwrap(), Some("jo".into()));
        assert_eq!(private_owner(&conn, &[a, theirs]).unwrap(), None);
        conn.execute("UPDATE playlists SET public = 1 WHERE id = ?1", [b])
            .unwrap();
        assert_eq!(private_owner(&conn, &[a, b]).unwrap(), None);
    }
}
