//! Index maintenance: rebuilding, counting and forgetting what a folder or the server put in the library.

use std::path::Path;

use crate::db::connection::Database;
use crate::db::queries;

/// What a library rebuild re-reads.
#[derive(Debug, Clone, Copy, Default)]
pub struct RebuildSummary {
    pub tracks: u64,
    pub albums: u64,
    pub artists: u64,
}

/// Read the whole library again from its sources.
///
/// What each file and server entry said is forgotten, so the next scan reads
/// every file and the next sync walks the whole server, and every track,
/// album and artist takes what its sources say now. The rows themselves stay,
/// and each source takes its own back by path or server id, so play history,
/// playlists, favourites and lyrics are kept. A row nothing claims again goes:
/// a file's when the scan of its folder finds it missing, a server entry's
/// when a complete sync does not list it.
pub fn rebuild_index(db: &Database) -> Result<RebuildSummary, crate::db::connection::DbError> {
    let count = |sql: &str| -> u64 {
        db.conn
            .query_row(sql, [], |r| r.get::<_, i64>(0))
            .unwrap_or(0) as u64
    };
    // A scan under way would re-read files into what this clears: it is
    // stopped, and the delete waits for its last commit.
    crate::index::lane::cancel_all();
    let _lane = crate::index::lane::wait();
    let summary = RebuildSummary {
        tracks: count("SELECT COUNT(*) FROM tracks"),
        albums: count("SELECT COUNT(*) FROM albums"),
        artists: count("SELECT COUNT(*) FROM artists"),
    };

    db.conn.execute_batch(
        "BEGIN;
         DELETE FROM local_files;
         DELETE FROM remote_entries;
         DELETE FROM scan_cache;
         UPDATE remote_servers SET library_version = NULL;
         COMMIT;",
    )?;
    Ok(summary)
}

/// How many tracks came from this folder.
///
/// The trailing separator matters: without it `/Volumes/Music` also counts
/// `/Volumes/Music Backup`.
pub fn tracks_under(db: &Database, folder: &Path) -> u64 {
    let (lower, upper) = queries::folder_prefix_range(&crate::index::spelling::on_disk(folder));
    db.conn
        .query_row(
            "SELECT COUNT(*) FROM tracks WHERE path >= ?1 AND path < ?2",
            [&lower, &upper],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0) as u64
}

/// Write `~/Music` into the config as a library folder for someone whose
/// library came from it while it was the default.
///
/// koan once indexed `~/Music` when no folder was set; it no longer does. Run
/// at startup, before anything reads the folders, so a library indexed from
/// there keeps its folder. Does nothing when the files or `KOAN_*` already
/// name the folders (an empty list included), or when nothing in the index
/// came from there. Returns whether it wrote the folder.
pub fn keep_former_default_folder(db: &Database) -> bool {
    if std::env::var_os("KOAN_LIBRARY__FOLDERS").is_some()
        || crate::config::Config::set_in_files("library.folders")
    {
        return false;
    }
    let folder = crate::config::former_default_folder();
    if tracks_under(db, &folder) == 0 {
        return false;
    }
    match crate::config::Config::persist(|cfg| cfg.library.folders = vec![folder.clone()]) {
        Ok(()) => {
            log::info!("kept {} as a library folder", folder.display());
            true
        }
        Err(e) => {
            log::warn!(
                "could not keep {} as a library folder: {e}",
                folder.display()
            );
            false
        }
    }
}

/// How many tracks the server accounts for.
pub fn tracks_from_server(db: &Database) -> u64 {
    db.conn
        .query_row(
            "SELECT COUNT(*) FROM tracks WHERE remote_id IS NOT NULL",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0) as u64
}

/// Forget every track under a folder.
///
/// Removing a folder from the library should remove what it put there —
/// otherwise the library keeps showing records whose files it will never look
/// at again, and there is no way back to an empty library short of clearing the
/// whole index.
///
/// A track that also exists on the server keeps its row and loses only its local
/// path: it is still playable, just by download rather than from disk.
///
/// Albums and artists left holding nothing go too, or the browser fills with
/// empty shelves.
pub fn forget_folder(db: &Database, folder: &Path) -> Result<u64, crate::db::connection::DbError> {
    // Rows are keyed by the disk's spelling; a folder named the other way would forget nothing.
    let given = folder;
    let folder = &crate::index::spelling::on_disk(folder);
    let (lower, upper) = queries::folder_prefix_range(folder);
    // A scan of it underway would index again what this forgets: stop it, and
    // let it finish committing before anything goes.
    crate::index::lane::cancel_under(folder);
    let _lane = crate::index::lane::wait();

    let tx = crate::db::queries::write_transaction(&db.conn)?;
    if given != folder {
        queries::sources::respell_folder(&tx, given, folder)?;
    }
    // The folder's files, and the tracks a rebuilt index has not yet re-read
    // from it.
    let tracks: Vec<i64> = {
        let mut stmt = tx.prepare(
            "SELECT track_id FROM local_files WHERE path >= ?1 AND path < ?2
             UNION
             SELECT t.id FROM tracks t WHERE t.path >= ?1 AND t.path < ?2
                AND NOT EXISTS (SELECT 1 FROM local_files f WHERE f.track_id = t.id)",
        )?;
        let rows = stmt.query_map([&lower, &upper], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    // A track also on the server keeps its row, minus the file.
    queries::sources::forget_tracks(&tx, &tracks, queries::sources::Forget::Demote)?;
    tx.commit()?;
    Ok(tracks.len() as u64)
}

/// Forget everything that only existed on the server.
///
/// Signing out should leave the library with what is actually on this machine.
/// A track held both locally and remotely keeps its row and loses the server's
/// copy; one that only ever came from the server goes.
pub fn forget_remote(db: &Database) -> Result<u64, crate::db::connection::DbError> {
    let tx = crate::db::queries::write_transaction(&db.conn)?;
    let ids: Vec<String> = {
        let mut stmt = tx.prepare("SELECT remote_id FROM remote_entries")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut removed = 0;
    for id in &ids {
        let track: i64 = tx.query_row(
            "SELECT track_id FROM remote_entries WHERE remote_id = ?1",
            [id],
            |r| r.get(0),
        )?;
        queries::sources::remove(&tx, queries::sources::Kind::Remote, id)?;
        let kept: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM tracks WHERE id = ?1)",
            [track],
            |r| r.get(0),
        )?;
        removed += u64::from(!kept);
    }
    // What waited for this server, and how far its history and the
    // account's EQ profiles were read. The profiles themselves stay. Its
    // playlists lost the entries whose tracks went, yet still carry the stamp
    // of the server copy they matched: without it the next sync pulls them
    // whole again, rather than reading them as unchanged and leaving them
    // empty.
    forget_account_state(&tx)?;
    tx.execute(
        "UPDATE playlists SET remote_changed = NULL WHERE remote_id IS NOT NULL",
        [],
    )?;
    tx.commit()?;
    crate::remote::covers::forget(&crate::config::Config::cached());
    Ok(removed)
}

/// How many times a sign-out, or a sign-in as another account, has forgotten
/// the last server.
static REPLACED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Read before and after a sign-in: a change means the library was replaced,
/// and the queue and transfers from the last server should go as they do at
/// sign-out.
pub fn libraries_replaced() -> u64 {
    REPLACED.load(std::sync::atomic::Ordering::Relaxed)
}

/// Forget everything this device holds for the server it was signed in to,
/// so it is as a new install: what `forget_remote` forgets, and the
/// account's favourites, ratings, play history, playlists and saved queue,
/// which the server keeps and the next sign-in pulls again; what it
/// gathered about its artists and albums; what was
/// recorded about syncing it; and every download, since the cache holds that
/// server's files and no others. Local files and their tracks stay, as do
/// playlists read from files in the library folders, EQ profiles and this
/// device's settings. Returns the number of tracks removed.
pub fn forget_server(
    db: &Database,
    cfg: &crate::config::Config,
) -> Result<u64, crate::db::connection::DbError> {
    let removed = forget_remote(db)?;
    let tx = crate::db::queries::write_transaction(&db.conn)?;
    tx.execute_batch(&format!(
        "DELETE FROM favourites WHERE user_id = {user};
         DELETE FROM favourite_albums WHERE user_id = {user};
         DELETE FROM favourite_artists WHERE user_id = {user};
         DELETE FROM track_ratings WHERE user_id = {user};
         DELETE FROM album_ratings WHERE user_id = {user};
         DELETE FROM artist_ratings WHERE user_id = {user};
         DELETE FROM bookmarks WHERE user_id = {user};
         DELETE FROM play_history;
         DELETE FROM play_history_forgotten;
         DELETE FROM playlists WHERE source_path IS NULL;
         DELETE FROM playback_state;
         UPDATE playback_position SET cursor_id = NULL, position_ms = 0, was_playing = 0;
         DELETE FROM remote_servers;",
        user = crate::db::queries::LOCAL_USER
    ))?;
    tx.commit()?;
    // That of the library that stays is of this machine's own metamuse.
    crate::db::queries::gathered::prune_gathered(&db.conn, i64::MAX)?;
    super::clear_download_cache(db, cfg);
    crate::player::history::changed();
    REPLACED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    log::info!("forgot the server's library and account: {removed} track(s)");
    Ok(removed)
}

/// Drop what waited for the account signed in to, and how far its history and
/// EQ profiles were read. The plays, forgettings and hearts name its ids and
/// its account, so they mean nothing to another: a clear meant for one
/// account's history must never run against the next one's. The cursors are
/// kept per server, not per account, so another account on the same server
/// would start reading where this one stopped.
pub fn forget_account_state(conn: &rusqlite::Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "DELETE FROM history_outbox;
         DELETE FROM favourite_outbox;
         DELETE FROM favourite_server_stars;
         UPDATE remote_servers SET history_cursor = NULL;
         DELETE FROM dsp_synced;
         DELETE FROM dsp_sync_cursor;",
    )
}

#[cfg(test)]
mod rebuild_tests {
    use super::*;
    use crate::config::Config;
    use crate::db::queries::sample_meta;
    use crate::helpers::*;
    use crate::player::state::ItemState;
    use std::path::PathBuf;

    fn test_db() -> Database {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "on").unwrap();
        crate::db::schema::create_tables(&conn).unwrap();
        Database { conn }
    }

    /// A library indexed from `~/Music` while it was the default.
    fn indexed_from_music(db: &Database) {
        let mut meta = sample_meta("Song", "Artist", "Album");
        let file = crate::config::former_default_folder().join("Artist/Album/Song.flac");
        meta.path = Some(file.to_string_lossy().into_owned());
        queries::upsert_track(&db.conn, &meta).unwrap();
    }

    #[test]
    fn a_library_from_the_former_default_keeps_its_folder() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        crate::config::set_config_dir(dir.path());
        let db = test_db();
        indexed_from_music(&db);

        assert!(keep_former_default_folder(&db));
        let local = std::fs::read_to_string(crate::config::config_local_file_path()).unwrap();
        assert!(
            local.contains("folders"),
            "a machine's path, in the local file: {local}"
        );
        assert!(!crate::config::config_file_path().exists());
        assert_eq!(
            Config::load().unwrap().library.folders,
            vec![crate::config::former_default_folder()]
        );
        assert!(!keep_former_default_folder(&db), "once");
    }

    #[test]
    fn nothing_is_chosen_for_someone_who_never_indexed_the_former_default() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        crate::config::set_config_dir(dir.path());
        let db = test_db();
        let mut meta = sample_meta("Song", "Artist", "Album");
        meta.path = Some("/Volumes/Music/Artist/Album/Song.flac".into());
        queries::upsert_track(&db.conn, &meta).unwrap();

        assert!(!keep_former_default_folder(&db));
        assert!(Config::load().unwrap().library.folders.is_empty());
        assert!(!crate::config::config_local_file_path().exists());
    }

    #[test]
    fn folders_already_named_are_left_alone() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        crate::config::set_config_dir(dir.path());
        let db = test_db();
        indexed_from_music(&db);
        // Emptied on purpose: an empty list is a choice too.
        std::fs::write(
            crate::config::config_local_file_path(),
            "[library]\nfolders = []\n",
        )
        .unwrap();

        assert!(!keep_former_default_folder(&db));
        assert!(Config::load().unwrap().library.folders.is_empty());
    }

    #[test]
    fn cached_paths_follow_a_moved_cache_directory() {
        let old = tempfile::tempdir().unwrap();
        let new = tempfile::tempdir().unwrap();
        let db = test_db();

        let mut rows = Vec::new();
        for name in ["moved", "gone", "current"] {
            let mut meta = sample_meta(name, "Artist", "Album");
            meta.source = "remote".into();
            meta.path = None;
            meta.remote_id = Some(name.into());
            let id = queries::upsert_track(&db.conn, &meta).unwrap();
            let tail = format!("Artist/Album/{name}.flac");
            // Every copy now lives under the new directory except "gone".
            if name != "gone" {
                let file = new.path().join(&tail);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(&file, b"audio").unwrap();
            }
            let stored = if name == "current" {
                new.path()
            } else {
                old.path()
            }
            .join(&tail);
            queries::set_cached_path(&db.conn, id, &stored.to_string_lossy()).unwrap();
            rows.push((id, tail));
        }

        assert_eq!(relocate_cached_paths(&db, new.path()).unwrap(), 1);

        let cached = |id: i64| -> String {
            db.conn
                .query_row("SELECT cached_path FROM tracks WHERE id = ?1", [id], |r| {
                    r.get(0)
                })
                .unwrap()
        };
        let expect = |root: &Path, tail: &str| root.join(tail).to_string_lossy().into_owned();
        assert_eq!(
            cached(rows[0].0),
            expect(new.path(), &rows[0].1),
            "re-rooted"
        );
        assert_eq!(
            cached(rows[1].0),
            expect(old.path(), &rows[1].1),
            "no file, left alone"
        );
        assert_eq!(
            cached(rows[2].0),
            expect(new.path(), &rows[2].1),
            "already current"
        );
        assert_eq!(
            relocate_cached_paths(&db, new.path()).unwrap(),
            0,
            "idempotent"
        );
    }

    #[test]
    fn queueing_a_track_whose_file_is_in_the_cache_records_it() {
        let dir = tempfile::tempdir().unwrap();
        let db = test_db();
        let mut cfg = Config::default();
        cfg.remote.cache_dir = Some(dir.path().to_path_buf());
        let id = remote_track(&db, "Raised by Evil", "Therapy Session");
        db.conn
            .execute(
                "UPDATE tracks SET remote_url = 'https://music.example/stream' WHERE id = ?1",
                [id],
            )
            .unwrap();
        let file = cache_file(&db, dir.path(), id, 4096);

        let on_disk = || queries::sources_for_tracks(&db.conn, &[id]).unwrap()[&id].1;
        assert!(!on_disk(), "unrecorded, the file reads as absent");

        let track = queries::get_track_row(&db.conn, id).unwrap().unwrap();
        let items = playlist_items_with(&db, &cfg, &[track]);
        assert_eq!(items[0].path, file);
        assert_eq!(items[0].state, ItemState::Ready);
        assert!(on_disk());
        assert_eq!(
            queries::cached_paths_for(&db.conn, &[id]).unwrap(),
            vec![file.to_string_lossy().into_owned()],
            "visible to eviction"
        );
    }

    fn artists(db: &Database) -> Vec<String> {
        db.conn
            .prepare("SELECT name FROM artists ORDER BY name")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    /// A server's track on `album`, filed under `album_artist`.
    fn served(title: &str, artist: &str, album_artist: &str, album: &str) -> queries::TrackMeta {
        queries::TrackMeta {
            album_artist: Some(album_artist.into()),
            path: None,
            source: "remote".into(),
            remote_id: Some(format!("song-{title}")),
            album_remote_id: Some(format!("album-{album}")),
            ..sample_meta(title, artist, album)
        }
    }

    #[test]
    fn signing_out_leaves_no_artist_behind() {
        let db = test_db();
        for meta in [
            served("One", "Guest", "Compiler", "Mixed"),
            served("Two", "Another", "Compiler", "Mixed"),
            served("Three", "Solo", "Solo", "Alone"),
        ] {
            queries::upsert_track(&db.conn, &meta).unwrap();
        }
        assert_eq!(artists(&db), ["Another", "Compiler", "Guest", "Solo"]);

        forget_remote(&db).unwrap();
        assert_eq!(artists(&db), Vec::<String>::new());
    }

    #[test]
    fn an_album_found_by_the_servers_id_makes_no_artist_for_the_name_it_is_not_under() {
        let db = test_db();
        queries::upsert_track(&db.conn, &served("One", "Guest", "A & B", "Joint")).unwrap();
        queries::upsert_track(&db.conn, &served("Two", "Guest", "A, B", "Joint")).unwrap();
        assert_eq!(artists(&db), ["A & B", "Guest"]);
    }

    #[test]
    fn folding_an_album_into_another_drops_the_artist_it_was_under() {
        let db = test_db();
        for meta in [
            served("One", "Guest", "A & B", "Joint"),
            served("Two", "Guest", "A, B", "Split"),
        ] {
            queries::upsert_track(&db.conn, &meta).unwrap();
        }
        let album = |title: &str| -> i64 {
            db.conn
                .query_row("SELECT id FROM albums WHERE title = ?1", [title], |r| {
                    r.get(0)
                })
                .unwrap()
        };
        queries::merge_albums(&db.conn, album("Joint"), album("Split")).unwrap();
        assert_eq!(artists(&db), ["A & B", "Guest"]);
    }

    #[test]
    fn artists_an_earlier_build_stranded_are_dropped_and_no_others() {
        let db = test_db();
        queries::upsert_track(&db.conn, &served("One", "Guest", "Compiler", "Mixed")).unwrap();
        queries::get_or_create_artist(&db.conn, "Ghost", None).unwrap();

        assert_eq!(queries::prune_stranded_artists(&db.conn).unwrap(), 1);
        assert_eq!(artists(&db), ["Compiler", "Guest"]);
        assert_eq!(queries::prune_stranded_artists(&db.conn).unwrap(), 0);
    }

    #[test]
    fn a_queue_finds_its_tracks_again_by_uid_after_a_forget_and_a_sync() {
        let db = test_db();
        let night = remote_track(&db, "Night Wire", "Glass Fire");
        let morning = remote_track(&db, "Morning", "Station");
        let uid =
            |id| queries::uids_for(&db.conn, queries::UidKind::Track, [id]).unwrap()[&id].clone();
        let (night_uid, morning_uid) = (uid(night), uid(morning));
        // The night track queued twice: both copies are found again.
        let rows = queries::tracks_by_ids(&db.conn, &[night, morning, night]).unwrap();
        let state = crate::player::state::SharedPlayerState::new();
        state.add_items(playlist_items_for_tracks(&db, &rows));
        let queued = |title: &str| {
            state
                .queue_uids()
                .into_iter()
                .find(|(id, ..)| state.get_item(*id).is_some_and(|i| i.title == title))
                .unwrap()
        };
        let night_item = queued("Night Wire").0;
        assert_eq!(queued("Night Wire").2, night_uid, "queued under its uid");
        assert!(
            queue_relinks(&db, &state).is_empty(),
            "nothing to do while rows last"
        );
        assert_eq!(state.queue_uids().len(), 3, "every copy carries its uid");

        forget_remote(&db).unwrap();
        let links = queue_relinks(&db, &state);
        assert_eq!(links.len(), 3);
        assert!(
            links.iter().all(|(_, row)| row.is_none()),
            "unlinked, not left naming nothing"
        );
        state.relink(&links);
        assert_eq!(state.get_item(night_item).unwrap().db_id, None);

        // Synced again in another order: the morning track takes the row id
        // the night one had, and each adopts the server's uid it had before.
        let morning_again = remote_track(&db, "Morning", "Station");
        let night_again = remote_track(&db, "Night Wire", "Glass Fire");
        assert_eq!(morning_again, night, "SQLite reused the row id");
        for (id, uid) in [(morning_again, &morning_uid), (night_again, &night_uid)] {
            db.conn
                .execute(
                    "UPDATE tracks SET uid = ?1 WHERE id = ?2",
                    rusqlite::params![uid, id],
                )
                .unwrap();
        }
        state.relink(&queue_relinks(&db, &state));
        let item = state.get_item(night_item).unwrap();
        assert_eq!(
            item.db_id,
            Some(night_again),
            "the night track, not its old row id"
        );
        let (copies, _) = state.snapshot_playlist();
        assert!(
            copies
                .iter()
                .filter(|i| i.title == "Night Wire")
                .all(|i| i.db_id == Some(night_again)),
            "both copies"
        );
        assert!(queue_relinks(&db, &state).is_empty(), "settled");
    }

    fn remote_track(db: &Database, title: &str, album: &str) -> i64 {
        let mut meta = sample_meta(title, "Technical Itch", album);
        meta.source = "remote".into();
        meta.path = None;
        meta.remote_id = Some(format!("{album}/{title}"));
        queries::upsert_track(&db.conn, &meta).unwrap()
    }

    fn cache_file(db: &Database, dir: &Path, id: i64, bytes: usize) -> PathBuf {
        let track = queries::get_track_row(&db.conn, id).unwrap().unwrap();
        let date = queries::queue_item_extras(&db.conn, &[id]).unwrap()[&id]
            .album_date
            .clone();
        let file = cache_path_for_track(dir, &track, date.as_deref());
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, vec![0u8; bytes]).unwrap();
        file
    }

    #[test]
    fn unrecorded_cache_files_are_matched_to_their_tracks() {
        let dir = tempfile::tempdir().unwrap();
        let db = test_db();
        let lost = remote_track(&db, "Raised by Evil", "Therapy Session");
        let kept = remote_track(&db, "Death Jazz", "Therapy Session");
        let lost_file = cache_file(&db, dir.path(), lost, 4096);
        let kept_file = cache_file(&db, dir.path(), kept, 4096);
        queries::set_cached_path(&db.conn, kept, &kept_file.to_string_lossy()).unwrap();
        let stray = dir.path().join("Nobody/Nothing/01. Nobody - Nothing.opus");
        std::fs::create_dir_all(stray.parent().unwrap()).unwrap();
        std::fs::write(&stray, vec![0u8; 4096]).unwrap();

        assert_eq!(adopt_cached_files(&db, dir.path()).unwrap(), 1);
        assert_eq!(
            queries::cached_paths_for(&db.conn, &[lost]).unwrap(),
            vec![lost_file.to_string_lossy().into_owned()]
        );
        assert!(stray.exists(), "a file no track lays out to is left alone");
        assert_eq!(
            adopt_cached_files(&db, dir.path()).unwrap(),
            0,
            "idempotent"
        );
    }

    #[test]
    fn downloads_gone_from_disk_are_forgotten_and_their_pins_owed_again() {
        let dir = tempfile::tempdir().unwrap();
        let db = test_db();
        let kept = remote_track(&db, "Starbase One", "Volume 01");
        let gone = remote_track(&db, "Amental", "Volume 01");
        let gone_pinned = remote_track(&db, "Fast & Bulbous", "Volume 01");
        for id in [kept, gone, gone_pinned] {
            let file = cache_file(&db, dir.path(), id, 4096);
            queries::set_cached_path(&db.conn, id, &file.to_string_lossy()).unwrap();
        }
        queries::pin_cached(&db.conn, &[gone_pinned]).unwrap();
        for id in [gone, gone_pinned] {
            for path in queries::cached_paths_for(&db.conn, &[id]).unwrap() {
                std::fs::remove_file(path).unwrap();
            }
        }

        assert_eq!(forget_missing_downloads(&db, None).unwrap(), 2);
        assert_eq!(
            queries::cached_paths_for(&db.conn, &[kept]).unwrap().len(),
            1
        );
        assert!(
            queries::cached_paths_for(&db.conn, &[gone, gone_pinned])
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            queries::owed_downloads(&db.conn).unwrap(),
            vec![gone_pinned],
            "the pin stays, so its file is fetched again"
        );
        assert_eq!(
            forget_missing_downloads(&db, None).unwrap(),
            0,
            "idempotent"
        );
    }

    #[test]
    fn pins_move_out_of_the_cache_and_back_when_unpinned() {
        let cache = tempfile::tempdir().unwrap();
        let pins = tempfile::tempdir().unwrap();
        let db = test_db();
        let pinned = remote_track(&db, "Automatic Truth", "News of the World EP");
        let fetched = remote_track(&db, "Amen HQ", "News of the World EP");
        for id in [pinned, fetched] {
            let file = cache_file(&db, cache.path(), id, 4096);
            queries::set_cached_path(&db.conn, id, &file.to_string_lossy()).unwrap();
        }
        queries::pin_cached(&db.conn, &[pinned]).unwrap();
        let was = PathBuf::from(&queries::cached_paths_for(&db.conn, &[pinned]).unwrap()[0]);

        let moved = place_downloads_between(&db, cache.path(), pins.path(), None);
        assert_eq!(moved.len(), 1, "only the pin moves");
        let now = PathBuf::from(&queries::cached_paths_for(&db.conn, &[pinned]).unwrap()[0]);
        assert!(now.starts_with(pins.path()) && now.is_file());
        assert_eq!(
            now.strip_prefix(pins.path()),
            was.strip_prefix(cache.path())
        );
        assert!(!was.exists(), "the old place is emptied");
        assert!(
            PathBuf::from(&queries::cached_paths_for(&db.conn, &[fetched]).unwrap()[0])
                .starts_with(cache.path()),
            "a download fetched to play stays in the cache"
        );
        assert!(place_downloads_between(&db, cache.path(), pins.path(), None).is_empty());

        queries::unpin(&db.conn, &[pinned]).unwrap();
        let back = place_downloads_between(&db, cache.path(), pins.path(), Some(&[pinned]));
        assert_eq!(back.len(), 1);
        assert_eq!(
            PathBuf::from(&queries::cached_paths_for(&db.conn, &[pinned]).unwrap()[0]),
            was,
            "unpinned, it goes back to the cache, where eviction may take it"
        );
        assert!(was.is_file());
    }

    #[test]
    fn a_queue_item_whose_file_went_is_fetched_again() {
        // The cache directory is the configuration's, which other tests move.
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // Under the cache: only a download is fetched again.
        let cache = Config::cached().cache_dir();
        std::fs::create_dir_all(&cache).unwrap();
        let dir = tempfile::tempdir_in(&cache).unwrap();
        let db = test_db();
        let id = remote_track(&db, "Starbase One", "Volume 01");
        let file = cache_file(&db, dir.path(), id, 4096);
        queries::set_cached_path(&db.conn, id, &file.to_string_lossy()).unwrap();
        let rows = queries::tracks_by_ids(&db.conn, &[id]).unwrap();
        let state = crate::player::state::SharedPlayerState::new();
        state.add_items(playlist_items_for_tracks(&db, &rows));
        let item = state.queue_uids()[0].0;
        assert!(
            state.item_source_on_disk(item).is_some(),
            "ready from its download"
        );

        std::fs::remove_file(&file).unwrap();
        assert!(state.item_source_on_disk(item).is_none());
        assert_eq!(
            state.item_state(item),
            Some(ItemState::Pending),
            "to be fetched again"
        );
    }

    #[test]
    fn a_download_filed_under_the_track_artist_is_still_adopted() {
        let dir = tempfile::tempdir().unwrap();
        let db = test_db();
        let mut meta = sample_meta("Night Wire", "Technical Itch", "Collected");
        meta.album_artist = Some("Various Artists".into());
        meta.source = "remote".into();
        meta.path = None;
        meta.remote_id = Some("collected/night".into());
        let id = queries::upsert_track(&db.conn, &meta).unwrap();
        let track = queries::get_track_row(&db.conn, id).unwrap().unwrap();
        let date = queries::queue_item_extras(&db.conn, &[id]).unwrap()[&id]
            .album_date
            .clone();
        let current = cache_path_for_track(dir.path(), &track, date.as_deref());
        let legacy = dir.path().join(
            current
                .strip_prefix(dir.path().join("Various Artists"))
                .map(|rest| Path::new("Technical Itch").join(rest))
                .unwrap(),
        );
        std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        std::fs::write(&legacy, vec![0u8; 4096]).unwrap();

        assert_eq!(adopt_cached_files(&db, dir.path()).unwrap(), 1);
        assert_eq!(
            queries::cached_paths_for(&db.conn, &[id]).unwrap(),
            vec![legacy.to_string_lossy().into_owned()]
        );
    }

    #[test]
    fn a_file_two_tracks_record_is_counted_and_evicted_once() {
        let dir = tempfile::tempdir().unwrap();
        let db = test_db();
        let a = remote_track(&db, "Raised by Evil", "Therapy Session");
        let b = remote_track(&db, "Death Jazz", "Therapy Session");
        let shared = cache_file(&db, dir.path(), a, 6000);
        let other = cache_file(&db, dir.path(), b, 6000);
        let edition = remote_track(&db, "Raised by Evil (edition)", "Therapy Session");
        for (id, file) in [(a, &shared), (edition, &shared), (b, &other)] {
            queries::set_cached_path(&db.conn, id, &file.to_string_lossy()).unwrap();
        }
        assert_eq!(queries::total_cache_size(&db.conn).unwrap(), 12_000);

        // The edition sharing the kept file keeps it too.
        let mut cfg = Config::default();
        cfg.remote.cache_dir = Some(dir.path().to_path_buf());
        cfg.remote.cache_limit = Some("1".into());
        let freed = evict_cache(&db, &cfg, &[a].into_iter().collect(), false);
        assert_eq!(freed.downloads, 6000);
        assert!(shared.exists());
        assert!(!other.exists());

        // Without the keep, the shared file goes once and both rows forget it.
        let freed = evict_cache(&db, &cfg, &Default::default(), false);
        assert_eq!(freed.downloads, 6000);
        assert!(!shared.exists());
        assert!(
            queries::cached_paths_for(&db.conn, &[a, edition])
                .unwrap()
                .is_empty()
        );
        assert_eq!(queries::total_cache_size(&db.conn).unwrap(), 0);
    }

    #[test]
    fn clearing_one_download_leaves_the_others_and_the_library_alone() {
        let dir = tempfile::tempdir().unwrap();
        let db = test_db();

        let mut cached = Vec::new();
        for name in ["one", "two"] {
            let mut meta = sample_meta(name, "Artist", "Album");
            meta.source = "remote".into();
            meta.path = None;
            meta.remote_id = Some(name.into());
            let id = queries::upsert_track(&db.conn, &meta).unwrap();
            let file = dir.path().join(format!("{name}.opus"));
            std::fs::write(&file, vec![0u8; 2048]).unwrap();
            queries::set_cached_path(&db.conn, id, &file.to_string_lossy()).unwrap();
            cached.push((id, file));
        }

        let cleared = clear_downloads_for(&db, &[cached[0].0]);
        assert_eq!(cleared.files, 1);
        assert_eq!(cleared.bytes, 2048);
        assert!(!cached[0].1.exists(), "the copy asked for is gone");
        assert!(cached[1].1.exists(), "the other one is untouched");

        // The row survives — a remote track is still in the library, it just
        // has to be fetched again.
        assert_eq!(queries::library_stats(&db.conn).unwrap().remote_tracks, 2);
        assert_eq!(queries::library_stats(&db.conn).unwrap().cached_tracks, 1);
        assert!(
            queries::cached_paths_for(&db.conn, &[cached[0].0])
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn clearing_a_download_that_is_already_gone_is_not_a_failure() {
        let db = test_db();
        let mut meta = sample_meta("ghost", "Artist", "Album");
        meta.source = "remote".into();
        meta.path = None;
        meta.remote_id = Some("ghost".into());
        let id = queries::upsert_track(&db.conn, &meta).unwrap();
        queries::set_cached_path(&db.conn, id, "/nowhere/at/all.opus").unwrap();

        let cleared = clear_downloads_for(&db, &[id]);
        assert_eq!(cleared.files, 0, "nothing was there to remove");
        // Forgotten regardless: the row claimed a copy that does not exist.
        assert!(
            queries::cached_paths_for(&db.conn, &[id])
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn sweeping_removes_half_finished_downloads_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache");
        std::fs::create_dir_all(cache.join("Artist")).unwrap();

        let finished = cache.join("Artist/whole.opus");
        let half = cache.join("Artist/half.opus.part");
        std::fs::write(&finished, vec![0u8; 1024]).unwrap();
        std::fs::write(&half, vec![0u8; 4096]).unwrap();

        let cfg = Config {
            remote: crate::config::RemoteConfig {
                cache_dir: Some(cache.clone()),
                ..Default::default()
            },
            ..Default::default()
        };

        let swept = sweep_partial_downloads(&cfg);
        assert_eq!(swept.files, 1);
        assert_eq!(swept.bytes, 4096);
        assert!(!half.exists(), "the unfinished one is gone");
        assert!(finished.exists(), "a downloaded track is not touched");
    }

    /// The figure Settings shows and what a clear reports are one walk of
    /// one directory, so they cannot disagree.
    #[test]
    fn the_cache_is_measured_as_a_clear_counts_it() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache");
        std::fs::create_dir_all(cache.join("Artist/Album")).unwrap();
        std::fs::write(cache.join("Artist/Album/01.flac"), vec![0u8; 3000]).unwrap();
        std::fs::write(cache.join("Artist/Album/02.flac"), vec![0u8; 5000]).unwrap();
        let cfg = Config {
            remote: crate::config::RemoteConfig {
                cache_dir: Some(cache.clone()),
                ..Default::default()
            },
            ..Default::default()
        };
        let db = Database::open(&dir.path().join("koan.db")).unwrap();
        assert_eq!(measure_cache(&cfg), 8000);
        let cleared = clear_download_cache(&db, &cfg);
        assert_eq!((cleared.files, cleared.bytes), (2, 8000));
        assert_eq!(measure_cache(&cfg), 0, "nothing left to count");
    }

    #[test]
    fn sweeping_an_empty_cache_is_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Config {
            remote: crate::config::RemoteConfig {
                cache_dir: Some(dir.path().join("nothing-here")),
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(sweep_partial_downloads(&cfg).files, 0);
    }

    #[test]
    fn clearing_no_tracks_does_nothing() {
        let db = test_db();
        assert_eq!(clear_downloads_for(&db, &[]).files, 0);
    }

    #[test]
    fn a_rebuild_re_reads_the_library_into_the_rows_it_has() {
        let db = test_db();
        let mut meta = sample_meta("Windowlicker", "Aphex Twin", "Windowlicker EP");
        meta.path = Some("/music/windowlicker.flac".into());
        let track_id = queries::upsert_track(&db.conn, &meta).unwrap();

        queries::toggle_favourite(&db.conn, crate::db::queries::LOCAL_USER, track_id).unwrap();
        db.conn
            .execute(
                "INSERT INTO lyrics_cache (track_id, source, content, fetched_at)
                 VALUES (?1, 'test', 'la la la', 0)",
                [track_id],
            )
            .unwrap();

        let summary = rebuild_index(&db).unwrap();
        assert_eq!(summary.tracks, 1);
        assert_eq!(summary.albums, 1);
        let count = |sql: &str| -> i64 { db.conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(
            count("SELECT COUNT(*) FROM local_files"),
            0,
            "every file is read again"
        );

        // The scan reads the file again and takes its row back.
        assert_eq!(queries::upsert_track(&db.conn, &meta).unwrap(), track_id);
        assert_eq!(count("SELECT COUNT(*) FROM tracks"), 1);
        assert_eq!(count("SELECT COUNT(*) FROM favourites"), 1);
        assert_eq!(count("SELECT COUNT(*) FROM lyrics_cache"), 1);
    }

    #[test]
    fn a_rebuilt_file_that_is_gone_goes_with_its_folder_scan() {
        let db = test_db();
        let tmp = tempfile::tempdir().unwrap();
        let mut meta = sample_meta("Windowlicker", "Aphex Twin", "Windowlicker");
        meta.path = Some(tmp.path().join("gone.flac").to_string_lossy().into_owned());
        queries::upsert_track(&db.conn, &meta).unwrap();
        rebuild_index(&db).unwrap();

        queries::remove_stale_tracks(&db.conn, tmp.path(), false).unwrap();
        let tracks: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM tracks", [], |r| r.get(0))
            .unwrap();
        assert_eq!(tracks, 0);
    }

    #[test]
    fn rebuilding_an_empty_library_is_not_an_error() {
        let db = test_db();
        let summary = rebuild_index(&db).unwrap();
        assert_eq!(summary.tracks, 0);
    }
}
