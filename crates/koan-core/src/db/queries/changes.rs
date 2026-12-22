//! What changed in the library since a client last asked: the log behind
//! `koanChanges`, by which a synced copy is brought up to date without
//! walking all of it.
//!
//! Triggers write the log, so a change is in it however the row was written.
//! An entry names a row by its uid and says only that something about it
//! moved; what it is now is read when a client asks. A track named whose uid
//! no longer names one has been removed, so one deleted and added again under
//! the same uid is not.
//!
//! Its `kind` is the row's, and how far the change reaches: a `song` or an
//! `artist-detail` is sent alone, where a `track`, an `album` or an `artist`
//! takes with it the albums whose other songs are published differently for
//! it.
//!
//! Every entry carries a random `mark`. A version is an entry's `seq` with
//! its mark, so one from a database since restored from a backup, or
//! replaced, matches nothing here even where the numbers have come round
//! again.

use rusqlite::{Connection, OptionalExtension, params};

use super::json_list;
use crate::db::connection::DbError;

/// Entries kept. A client further behind walks the library.
const KEPT: i64 = 50_000;

/// The most songs one answer names. Past it a walk, which is paged, is
/// cheaper for both sides.
const MOST_SONGS: usize = 5_000;

/// What a server publishes of each kind of row, by how far a change to it
/// reaches; see koan-server's `subsonic/convert.rs`. A column missing here
/// changes unseen.
const PUBLISHED: [Published; 5] = [
    // An album's genres and credits come of its songs', and a client reads
    // the songs that name no genre by their album's.
    Published {
        table: "tracks",
        kind: "track",
        trigger: "tracks",
        columns: &["uid", "album_id", "artist_id", "genre", "credits"],
    },
    // Of the song and nothing else.
    Published {
        table: "tracks",
        kind: "song",
        trigger: "songs",
        columns: &[
            "disc",
            "track_number",
            "title",
            "duration_ms",
            "codec",
            "sample_rate",
            "bit_depth",
            "channels",
            "bitrate",
            "path",
            "mbid",
        ],
    },
    // A client keeps an album's facts with each of its songs.
    Published {
        table: "albums",
        kind: "album",
        trigger: "albums",
        columns: &[
            "uid",
            "title",
            "artist_id",
            "date",
            "label",
            "added_at",
            "mbid",
            "sort_name",
            "release_types",
        ],
    },
    // Named by every song and album of theirs.
    Published {
        table: "artists",
        kind: "artist",
        trigger: "artists",
        columns: &["uid", "name"],
    },
    // Listed with the artist alone.
    Published {
        table: "artists",
        kind: ARTIST_DETAIL,
        trigger: "artist_details",
        columns: &["mbid", "sort_name"],
    },
];

/// The kind of an entry for what only an artist's own row carries.
const ARTIST_DETAIL: &str = "artist-detail";

struct Published {
    table: &'static str,
    kind: &'static str,
    /// What its triggers' names start with.
    trigger: &'static str,
    columns: &'static [&'static str],
}

/// Drop the log's triggers, ahead of an upgrade's migrations: a column one of
/// them names could not be dropped, and what a migration rewrites is not news
/// to log a row at a time.
pub(crate) fn stop_change_log(conn: &Connection) -> rusqlite::Result<()> {
    super::gathered::unwatch_gathered(conn)?;
    conn.execute_batch(
        &[
            "library_changes_kept",
            "tracks_added",
            "tracks_changed",
            "songs_changed",
            "albums_added",
            "albums_changed",
            "artists_added",
            "artists_changed",
            "artist_details_changed",
            "tracks_renamed_uid",
            "tracks_left_album",
            "tracks_removed",
        ]
        .map(|name| format!("DROP TRIGGER IF EXISTS {name};"))
        .concat(),
    )
}

/// Make the log and its triggers, and start it afresh. Run by every upgrade,
/// after its migrations: they change rows with no trigger in place, so no
/// version from before one holds.
pub(crate) fn restart_change_log(conn: &Connection) -> rusqlite::Result<()> {
    stop_change_log(conn)?;
    conn.execute_batch(&format!(
        "CREATE TABLE IF NOT EXISTS library_changes (
             seq   INTEGER PRIMARY KEY,
             kind  TEXT NOT NULL,
             uid   TEXT NOT NULL,
             mark  TEXT NOT NULL DEFAULT (lower(hex(randomblob(8))))
         );
         CREATE TRIGGER library_changes_kept AFTER INSERT ON library_changes
             WHEN NEW.seq % 1000 = 0
             BEGIN DELETE FROM library_changes WHERE seq <= NEW.seq - {KEPT}; END;"
    ))?;
    for table in ["tracks", "albums", "artists"] {
        let kind = table.trim_end_matches('s');
        conn.execute_batch(&format!(
            "CREATE TRIGGER {table}_added AFTER INSERT ON {table} WHEN NEW.uid IS NOT NULL
                 BEGIN INSERT INTO library_changes (kind, uid) VALUES ('{kind}', NEW.uid); END;"
        ))?;
    }
    for Published {
        table,
        kind,
        trigger,
        columns,
    } in PUBLISHED
    {
        let moved: Vec<String> = columns
            .iter()
            .map(|c| format!("OLD.{c} IS NOT NEW.{c}"))
            .collect();
        conn.execute_batch(&format!(
            "CREATE TRIGGER {trigger}_changed AFTER UPDATE OF {columns} ON {table}
                 WHEN NEW.uid IS NOT NULL AND ({moved})
                 BEGIN INSERT INTO library_changes (kind, uid) VALUES ('{kind}', NEW.uid); END;",
            columns = columns.join(", "),
            moved = moved.join(" OR "),
        ))?;
    }
    // The album a track leaves is published differently without it: its
    // genres, and the credits its other songs carry.
    conn.execute_batch(
        "CREATE TRIGGER tracks_renamed_uid AFTER UPDATE OF uid ON tracks
             WHEN OLD.uid IS NOT NULL AND OLD.uid IS NOT NEW.uid
             BEGIN INSERT INTO library_changes (kind, uid) VALUES ('track', OLD.uid); END;
         CREATE TRIGGER tracks_left_album AFTER UPDATE OF album_id ON tracks
             WHEN OLD.album_id IS NOT NEW.album_id
             BEGIN INSERT INTO library_changes (kind, uid)
                   SELECT 'album', uid FROM albums WHERE id = OLD.album_id AND uid IS NOT NULL; END;
         CREATE TRIGGER tracks_removed AFTER DELETE ON tracks
             BEGIN INSERT INTO library_changes (kind, uid)
                   SELECT 'track', OLD.uid WHERE OLD.uid IS NOT NULL
                   UNION ALL
                   SELECT 'album', uid FROM albums WHERE id = OLD.album_id AND uid IS NOT NULL; END;
         DELETE FROM library_changes;
         INSERT INTO library_changes (kind, uid) VALUES ('upgrade', '');",
    )
}

/// A point in the library's changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangePoint {
    pub seq: i64,
    pub mark: String,
}

/// The library's latest change.
pub fn latest_change(conn: &Connection) -> Result<ChangePoint, DbError> {
    Ok(conn
        .prepare_cached("SELECT seq, mark FROM library_changes ORDER BY seq DESC LIMIT 1")?
        .query_row([], |r| {
            Ok(ChangePoint {
                seq: r.get(0)?,
                mark: r.get(1)?,
            })
        })?)
}

/// Whether anything a page shows changed after `since`: a song, an album or an
/// artist's name, rather than only what is kept of an artist beside them. True
/// where the log no longer reaches back to it.
pub fn shown_since(conn: &Connection, since: &ChangePoint) -> Result<bool, DbError> {
    Ok(conn
        .prepare_cached(
            "SELECT NOT EXISTS (SELECT 1 FROM library_changes WHERE seq = ?1 AND mark = ?2)
                 OR EXISTS (SELECT 1 FROM library_changes WHERE seq > ?1 AND kind <> ?3)",
        )?
        .query_row(params![since.seq, since.mark, ARTIST_DETAIL], |r| r.get(0))?)
}

/// What to send a client to bring its copy up to date.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct LibraryChanges {
    /// Albums to send whole: changed themselves, or a track or an artist of
    /// theirs was in a way their other songs are published differently for.
    pub albums: Vec<i64>,
    /// Songs to send without the rest of their album, none of them on one of
    /// `albums`.
    pub songs: Vec<i64>,
    /// Artists changed.
    pub artists: Vec<i64>,
    /// The uids of tracks no longer in the library.
    pub removed: Vec<String>,
}

/// What changed after `since`. `None` when that cannot be told, because the
/// log does not reach back to it or never held it, or when it is too much for
/// one answer: the client then walks the library.
///
/// Several reads: run in a transaction with whatever reads the rows named, or
/// a write between them is half seen.
pub fn library_changes(
    conn: &Connection,
    since: &ChangePoint,
) -> Result<Option<LibraryChanges>, DbError> {
    let known = conn
        .prepare_cached("SELECT 1 FROM library_changes WHERE seq = ?1 AND mark = ?2")?
        .query_row(params![since.seq, since.mark], |_| Ok(()))
        .optional()?;
    if known.is_none() {
        return Ok(None);
    }
    let named = |sql: &str| -> rusqlite::Result<Vec<i64>> {
        conn.prepare_cached(sql)?
            .query_map([since.seq], |r| r.get(0))?
            .collect()
    };
    let removed: Vec<String> = conn
        .prepare_cached(
            "SELECT DISTINCT c.uid FROM library_changes c
              WHERE c.seq > ?1 AND c.kind = 'track' AND NOT EXISTS
                    (SELECT 1 FROM tracks t WHERE t.uid = c.uid AND t.album_id IS NOT NULL)",
        )?
        .query_map([since.seq], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let renamed = named(
        "SELECT id FROM artists WHERE uid IN
             (SELECT uid FROM library_changes WHERE seq > ?1 AND kind = 'artist')",
    )?;
    let artists = named(&format!(
        "SELECT id FROM artists WHERE uid IN
             (SELECT uid FROM library_changes
               WHERE seq > ?1 AND kind IN ('artist', '{ARTIST_DETAIL}'))"
    ))?;
    let mut albums = named(
        "SELECT id FROM albums WHERE uid IN
             (SELECT uid FROM library_changes WHERE seq > ?1 AND kind = 'album')
         UNION
         SELECT album_id FROM tracks WHERE album_id IS NOT NULL AND uid IN
             (SELECT uid FROM library_changes WHERE seq > ?1 AND kind = 'track')",
    )?;
    // A song names its artists and its album's, so a new name for one is a
    // change to every album they are on.
    let theirs: Vec<i64> = conn
        .prepare_cached(
            "WITH changed(id) AS MATERIALIZED (SELECT value FROM json_each(?1))
             SELECT id FROM albums WHERE artist_id IN changed
             UNION SELECT album_id FROM album_credits WHERE artist_id IN changed
             UNION SELECT album_id FROM tracks
                    WHERE artist_id IN changed AND album_id IS NOT NULL
             UNION SELECT t.album_id FROM track_credits c JOIN tracks t ON t.id = c.track_id
                    WHERE c.artist_id IN changed AND t.album_id IS NOT NULL",
        )?
        .query_map([json_list(&renamed)], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    albums.extend(theirs);
    albums.sort_unstable();
    albums.dedup();
    let songs: Vec<i64> = conn
        .prepare_cached(
            "SELECT id FROM tracks
              WHERE uid IN (SELECT uid FROM library_changes WHERE seq > ?1 AND kind = 'song')
                AND album_id IS NOT NULL
                AND album_id NOT IN (SELECT value FROM json_each(?2))",
        )?
        .query_map(params![since.seq, json_list(&albums)], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let on_albums: i64 = conn
        .prepare_cached(
            "SELECT COUNT(*) FROM tracks WHERE album_id IN (SELECT value FROM json_each(?1))",
        )?
        .query_row([json_list(&albums)], |r| r.get(0))?;
    if on_albums as usize + songs.len() + removed.len() > MOST_SONGS {
        return Ok(None);
    }
    Ok(Some(LibraryChanges {
        albums,
        songs,
        artists,
        removed,
    }))
}

/// How many songs a client that is up to date holds: every track on an album.
pub fn published_songs(conn: &Connection) -> Result<i64, DbError> {
    Ok(conn
        .prepare_cached("SELECT COUNT(*) FROM tracks WHERE album_id IS NOT NULL")?
        .query_row([], |r| r.get(0))?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::queries::sources::Forget;
    use crate::db::queries::{self, UidKind, sample_meta, uids_for, upsert_track};

    fn test_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "on").unwrap();
        crate::db::schema::create_tables(&conn).unwrap();
        conn
    }

    fn add(conn: &Connection, title: &str, album: &str) -> i64 {
        let mut meta = sample_meta(title, "Burial", album);
        meta.path = Some(format!("/music/{album}/{title}.flac"));
        upsert_track(conn, &meta).unwrap()
    }

    fn album_of(conn: &Connection, track: i64) -> i64 {
        conn.query_row("SELECT album_id FROM tracks WHERE id = ?1", [track], |r| {
            r.get(0)
        })
        .unwrap()
    }

    fn since(conn: &Connection, at: &ChangePoint) -> LibraryChanges {
        library_changes(conn, at).unwrap().unwrap()
    }

    #[test]
    fn additions_edits_and_removals_are_told_apart() {
        let conn = test_db();
        let kept = add(&conn, "Archangel", "Untrue");
        let gone = add(&conn, "Near Dark", "Untrue");
        let at = latest_change(&conn).unwrap();
        assert_eq!(since(&conn, &at), LibraryChanges::default());

        let new = add(&conn, "Distant Lights", "Burial");
        assert_eq!(since(&conn, &at).albums, [album_of(&conn, new)]);

        let at = latest_change(&conn).unwrap();
        let uid = uids_for(&conn, UidKind::Track, [gone]).unwrap()[&gone].clone();
        queries::sources::forget_tracks(&conn, &[gone], Forget::Delete).unwrap();
        let changes = since(&conn, &at);
        assert_eq!(changes.removed, [uid]);
        assert_eq!(
            changes.albums,
            [album_of(&conn, kept)],
            "the album it left, which is published without it"
        );

        let at = latest_change(&conn).unwrap();
        conn.execute(
            "UPDATE artists SET sort_name = 'burial' WHERE name = 'Burial'",
            [],
        )
        .unwrap();
        let changes = since(&conn, &at);
        assert_eq!(changes.artists.len(), 1);
        assert_eq!(changes.albums, [0; 0], "no song or album says it");
        assert!(!shown_since(&conn, &at).unwrap());

        conn.execute(
            "UPDATE artists SET name = 'William Bevan' WHERE name = 'Burial'",
            [],
        )
        .unwrap();
        let changes = since(&conn, &at);
        assert_eq!(changes.artists.len(), 1);
        assert_eq!(changes.albums.len(), 2, "every album of theirs");
        assert!(shown_since(&conn, &at).unwrap());
    }

    /// What is a song's own is sent without its album; what its album's other
    /// songs are published by is sent with them.
    #[test]
    fn an_edit_takes_with_it_only_what_it_changes() {
        let conn = test_db();
        let song = add(&conn, "Archangel", "Untrue");
        add(&conn, "Near Dark", "Untrue");
        let other = add(&conn, "Distant Lights", "Burial");
        let edit = |sql: &str, id: i64| {
            conn.execute(&format!("UPDATE tracks SET {sql} WHERE id = ?1"), [id])
                .unwrap();
        };

        let at = latest_change(&conn).unwrap();
        edit("title = 'Archangel (Edit)', bitrate = 9", song);
        let changes = since(&conn, &at);
        assert_eq!(changes.songs, [song]);
        assert_eq!(changes.albums, [0; 0]);
        assert_eq!(changes.artists, [0; 0]);

        edit("genre = 'Garage'", song);
        edit("track_number = 7", other);
        let changes = since(&conn, &at);
        assert_eq!(changes.albums, [album_of(&conn, song)]);
        assert_eq!(changes.songs, [other], "the other went with its album");
    }

    /// Downloads, plays and a write that changes nothing are not the
    /// library's news.
    #[test]
    fn what_is_not_published_is_not_logged() {
        let conn = test_db();
        let track = add(&conn, "Archangel", "Untrue");
        let at = latest_change(&conn).unwrap();
        queries::set_cached_path(&conn, track, "/cache/a.flac").unwrap();
        queries::pin_cached(&conn, &[track]).unwrap();
        conn.execute("UPDATE tracks SET title = title, mtime = 9", [])
            .unwrap();
        add(&conn, "Archangel", "Untrue");
        assert_eq!(latest_change(&conn).unwrap(), at);
    }

    #[test]
    fn a_track_deleted_and_added_again_under_its_uid_is_not_removed() {
        let conn = test_db();
        let track = add(&conn, "Archangel", "Untrue");
        add(&conn, "Near Dark", "Untrue");
        let uid = uids_for(&conn, UidKind::Track, [track]).unwrap()[&track].clone();
        let at = latest_change(&conn).unwrap();
        queries::sources::forget_tracks(&conn, &[track], Forget::Delete).unwrap();
        let again = add(&conn, "Archangel", "Untrue");
        conn.execute(
            "UPDATE tracks SET uid = ?1 WHERE id = ?2",
            params![uid, again],
        )
        .unwrap();
        assert!(!since(&conn, &at).removed.contains(&uid));
    }

    /// A backup put back, or another database at the same address, reaches
    /// the same numbers by other changes.
    #[test]
    fn a_point_this_database_never_reached_is_unknown() {
        let conn = test_db();
        add(&conn, "Archangel", "Untrue");
        let at = latest_change(&conn).unwrap();
        let elsewhere = ChangePoint {
            mark: "0000000000000000".into(),
            ..at.clone()
        };
        assert_eq!(library_changes(&conn, &elsewhere).unwrap(), None);
        let ahead = ChangePoint {
            seq: at.seq + 100,
            ..at
        };
        assert_eq!(library_changes(&conn, &ahead).unwrap(), None);
    }

    /// An upgrade keeps every row and leaves no version from before it good.
    #[test]
    fn an_upgrade_starts_the_log_afresh() {
        let conn = test_db();
        let track = add(&conn, "Archangel", "Untrue");
        let at = latest_change(&conn).unwrap();
        conn.pragma_update(None, "user_version", 33).unwrap();
        crate::db::schema::create_tables(&conn).unwrap();
        assert_eq!(library_changes(&conn, &at).unwrap(), None);
        assert_eq!(published_songs(&conn).unwrap(), 1);

        let at = latest_change(&conn).unwrap();
        conn.execute("UPDATE tracks SET title = 'Other' WHERE id = ?1", [track])
            .unwrap();
        assert_eq!(since(&conn, &at).songs, [track]);
    }

    #[test]
    fn the_log_is_bounded_and_a_point_before_it_is_unknown() {
        let conn = test_db();
        let at = latest_change(&conn).unwrap();
        conn.execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1)
             INSERT INTO library_changes (kind, uid) SELECT 'track', 'x' || i FROM n",
            [KEPT + 2_000],
        )
        .unwrap();
        let held: i64 = conn
            .query_row("SELECT COUNT(*) FROM library_changes", [], |r| r.get(0))
            .unwrap();
        assert!(held < KEPT + 1_000, "{held}");
        assert_eq!(library_changes(&conn, &at).unwrap(), None);
    }

    #[test]
    fn more_than_one_answer_holds_is_left_to_a_walk() {
        let conn = test_db();
        let at = latest_change(&conn).unwrap();
        conn.execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i <= ?1)
             INSERT INTO library_changes (kind, uid) SELECT 'track', 'x' || i FROM n",
            [MOST_SONGS as i64],
        )
        .unwrap();
        assert_eq!(library_changes(&conn, &at).unwrap(), None);
    }

    /// What the triggers cost an index of fifty thousand tracks, and one that
    /// writes the same rows again. Prints the figures; run by hand with
    /// `cargo test -p koan-core --release --lib cost_of_the_change_log -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn cost_of_the_change_log() {
        for (round, logged) in [true, false, true, false].into_iter().enumerate() {
            let dir = tempfile::tempdir().unwrap();
            let db = crate::db::connection::Database::open(&dir.path().join("k.db")).unwrap();
            crate::db::schema::create_tables(&db.conn).unwrap();
            if !logged {
                let triggers: Vec<String> = db
                    .conn
                    .prepare(
                        "SELECT name FROM sqlite_master
                          WHERE type = 'trigger' AND sql LIKE '%INTO library_changes%'",
                    )
                    .unwrap()
                    .query_map([], |r| r.get(0))
                    .unwrap()
                    .collect::<rusqlite::Result<_>>()
                    .unwrap();
                assert!(!triggers.is_empty());
                for name in triggers {
                    db.conn
                        .execute_batch(&format!("DROP TRIGGER {name}"))
                        .unwrap();
                }
            }
            let index = || {
                let started = std::time::Instant::now();
                for chunk in 0..50 {
                    let tx = queries::write_transaction(&db.conn).unwrap();
                    for i in chunk * 1000..(chunk + 1) * 1000 {
                        let mut meta = sample_meta(
                            &format!("Track {i}"),
                            &format!("Artist {}", i / 100),
                            &format!("Album {}", i / 10),
                        );
                        meta.track_number = Some(i % 10 + 1);
                        meta.path = Some(format!("/music/{}/{i}.flac", i / 10));
                        upsert_track(&db.conn, &meta).unwrap();
                    }
                    tx.commit().unwrap();
                }
                started.elapsed()
            };
            let entries = || latest_change(&db.conn).unwrap().seq;
            let first = index();
            let after_first = entries();
            let again = index();
            println!(
                "round {round}, log {}: index {first:?}, the same again {again:?}; \
                 entries {after_first} then {}",
                if logged { "on" } else { "off" },
                entries() - after_first,
            );
        }
    }
}
