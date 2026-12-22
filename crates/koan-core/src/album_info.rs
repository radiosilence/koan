//! What has been written about an album, as metamuse has gathered it
//! (`remote::metamuse`): its Wikipedia article's opening, or what the next
//! best source says.
//!
//! The album is asked for by its MusicBrainz release group, which Picard and
//! sift write into the files and is read from one of them; else by its release;
//! else by artist and title, where metamuse answers only for a whole match.
//!
//! What was found is cached per album, misses included. Where this machine has
//! a metamuse of its own, as a server does, albums are looked up ahead of time:
//! the walk runs on the artist walk's thread after it (`artist_info`). An album
//! synced from a koan server offering `koanAlbumInfo` is asked of the server.
//! With no metamuse anywhere, albums have nothing written about them.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};
use thiserror::Error;

use crate::artist_info::{self, Ended};
use crate::config::Config;
use crate::db::connection::DbError;
use crate::db::pool::Pool;
use crate::remote::client::{STILL_LOOKING, SubsonicAlbumInfo, SubsonicClient, SubsonicError};
use crate::remote::metamuse::{self, MetamuseError, Written};

/// How long the best answer there is holds. metamuse keeps its own and
/// replaces them as its sources improve, so asking it again is cheap.
const ASK_AGAIN_AFTER_SECS: i64 = 7 * DAY;
/// How long anything else does, a miss included. A source of metamuse's may
/// have been down, which its answer does not say, and a server may gain a
/// metamuse, or reach the album in its own walk, at any time.
const ASK_FOR_BETTER_AFTER_SECS: i64 = DAY;
const DAY: i64 = 24 * 60 * 60;

/// How long metamuse is waited for with somebody at the page.
const PATIENCE: Duration = Duration::from_secs(6);
/// How long a refresh is, in all: every source is asked again, some of them
/// one after another.
const REFRESH_PATIENCE: Duration = Duration::from_secs(60);
/// Albums the walk asks about at once, and how long it gives them. metamuse
/// spends a few seconds of MusicBrainz's time on each it has not met.
const BATCH: usize = 50;
const WALK_PATIENCE: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Error)]
pub enum AlbumInfoError {
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("database error: {0}")]
    Pool(#[from] DbError),
    #[error("metamuse: {0}")]
    Metamuse(#[from] MetamuseError),
    #[error("metamuse is still looking")]
    Unfinished,
    #[error("server: {0}")]
    Server(#[from] SubsonicError),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AlbumInfo {
    pub about: Option<String>,
    /// The page the text is from.
    pub url: Option<String>,
    /// Whose page it is, as "Wikipedia".
    pub source: Option<String>,
    pub fetched_at: i64,
}

impl AlbumInfo {
    fn is_stale(&self, now: i64) -> bool {
        let holds = if self.source.as_deref() == Some(metamuse::BEST_SOURCE) {
            ASK_AGAIN_AFTER_SECS
        } else {
            ASK_FOR_BETTER_AFTER_SECS
        };
        now - self.fetched_at > holds
    }

    fn from_server(answer: SubsonicAlbumInfo, now: i64) -> Self {
        let about = answer.notes.filter(|n| !n.trim().is_empty());
        Self {
            url: answer.koan_notes_url.filter(|_| about.is_some()),
            source: answer.koan_notes_source.filter(|_| about.is_some()),
            about,
            fetched_at: now,
        }
    }

    /// `None` while metamuse is still looking.
    pub fn from_metamuse(written: Written, now: i64) -> Option<Self> {
        let text = match written {
            Written::Unfinished => return None,
            Written::Nothing => None,
            Written::Text(text) => Some(text),
        };
        let (about, url, source) = match text {
            Some(text) => (Some(text.text), Some(text.url), Some(text.source)),
            None => (None, None, None),
        };
        Some(Self {
            about,
            url,
            source,
            fetched_at: now,
        })
    }
}

/// What the database holds, without touching the network.
pub fn cached(conn: &Connection, album_id: i64) -> rusqlite::Result<Option<AlbumInfo>> {
    conn.query_row(
        "SELECT about, url, source, fetched_at FROM album_info WHERE album_id = ?1",
        params![album_id],
        |row| {
            Ok(AlbumInfo {
                about: row.get(0)?,
                url: row.get(1)?,
                source: row.get(2)?,
                fetched_at: row.get(3)?,
            })
        },
    )
    .optional()
}

/// The cache while it is fresh, otherwise the server or metamuse, stored for
/// next time. `None` for an album not in the library, or with nobody to ask.
///
/// A lookup that failed, or has not finished, is not remembered as a miss; a
/// stale answer is given instead, if there is one. Takes the pool, as
/// `artist_info::fetch` does, so that no connection is held while the network
/// answers.
pub fn fetch(pool: &Pool, album_id: i64) -> Result<Option<AlbumInfo>, AlbumInfoError> {
    look(pool, album_id, false)
}

/// Has the album looked up again whatever is held, by the server and metamuse
/// too, for somebody who asked for it. An error leaves what is held.
pub fn refresh(pool: &Pool, album_id: i64) -> Result<Option<AlbumInfo>, AlbumInfoError> {
    let until = std::time::Instant::now() + REFRESH_PATIENCE;
    loop {
        match look(pool, album_id, true) {
            // metamuse starts no source over that it has just asked, so asking
            // again only waits for the rest.
            Err(
                AlbumInfoError::Unfinished
                | AlbumInfoError::Server(SubsonicError::Api {
                    code: STILL_LOOKING,
                    ..
                }),
            ) if std::time::Instant::now() < until => std::thread::sleep(Duration::from_secs(1)),
            answer => return answer,
        }
    }
}

/// `refresh` for a client of this server, which asks again itself while the
/// answer is that metamuse is still looking.
pub fn refresh_once(pool: &Pool, album_id: i64) -> Result<Option<AlbumInfo>, AlbumInfoError> {
    look(pool, album_id, true)
}

fn look(pool: &Pool, album_id: i64, refresh: bool) -> Result<Option<AlbumInfo>, AlbumInfoError> {
    let now = crate::clock::unix_secs();
    let (held, subject, served) = {
        let db = pool.get()?;
        (
            cached(&db.conn, album_id)?,
            subject(&db.conn, album_id)?,
            served(&db.conn, album_id)?,
        )
    };
    if let Some(held) = &held
        && !refresh
        && !held.is_stale(now)
    {
        return Ok(Some(held.clone()));
    }
    let Some(subject) = subject else {
        return Ok(None);
    };
    if let Some((client, id)) = &served {
        match client.get_album_info2(id, refresh) {
            Ok(answer) if answer.koan_asked == Some(false) => return Ok(held),
            Ok(answer) => {
                let info = AlbumInfo::from_server(answer, now);
                return keep_found(pool, album_id, held.as_ref(), info).map(Some);
            }
            Err(e) if refresh => return Err(e.into()),
            // Asked of metamuse instead, as for an album only this device has.
            Err(e) => log::info!("album info for {album_id} from the server: {e}"),
        }
    }
    match look_up(subject, now, refresh) {
        Ok(Some(info)) => keep_found(pool, album_id, held.as_ref(), info).map(Some),
        Ok(None) => Ok(held),
        Err(e) => {
            log::info!("album info for {album_id}: {e}");
            match held {
                Some(held) if !refresh => Ok(Some(held)),
                _ => Err(e),
            }
        }
    }
}

/// The signed-in server, where its metamuse can be asked about albums: one that
/// keeps metamuse without `koanAlbumInfo` answers for artists alone.
fn keeper() -> Option<Arc<SubsonicClient>> {
    artist_info::serving_client(crate::remote::profile::ALBUM_INFO).and(metamuse::keeper())
}

/// From the server's metamuse, or this device's where no server keeps one.
/// `None` where there is none.
fn look_up(subject: Subject, now: i64, refresh: bool) -> Result<Option<AlbumInfo>, AlbumInfoError> {
    let own = &Config::cached().metamuse;
    if let Some(server) = keeper() {
        let answer = server.koan_metamuse_album(&subject.identified(), refresh)?;
        return Ok(Some(AlbumInfo::from_server(answer, now)));
    }
    if !own.is_set() {
        return Ok(None);
    }
    let written = metamuse::album(own, subject.identified(), PATIENCE, refresh)?;
    AlbumInfo::from_metamuse(written, now)
        .map(Some)
        .ok_or(AlbumInfoError::Unfinished)
}

/// The client and the server's id for an album the signed-in server looks up
/// itself: one synced from a koan server offering `koanAlbumInfo`.
fn served(
    conn: &Connection,
    album_id: i64,
) -> rusqlite::Result<Option<(Arc<SubsonicClient>, String)>> {
    let Some(client) = artist_info::serving_client(crate::remote::profile::ALBUM_INFO) else {
        return Ok(None);
    };
    let remote_id: Option<String> = conn
        .query_row(
            "SELECT remote_id FROM albums WHERE id = ?1",
            params![album_id],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    Ok(remote_id.filter(|id| !id.is_empty()).map(|id| (client, id)))
}

fn store(conn: &Connection, album_id: i64, info: &AlbumInfo) -> rusqlite::Result<()> {
    // Nothing for an album that left the library during its lookup.
    conn.execute(
        "INSERT INTO album_info (album_id, about, url, source, fetched_at)
         SELECT id, ?2, ?3, ?4, ?5 FROM albums WHERE id = ?1
         ON CONFLICT(album_id) DO UPDATE SET
             about = excluded.about, url = excluded.url,
             source = excluded.source, fetched_at = excluded.fetched_at",
        params![album_id, info.about, info.url, info.source, info.fetched_at],
    )?;
    Ok(())
}

/// Store `info`, found by a lookup that began with `held`, unless what was
/// gathered was finished with meanwhile, which is the later word. Gives what is
/// then held.
fn keep_found(
    pool: &Pool,
    album_id: i64,
    held: Option<&AlbumInfo>,
    info: AlbumInfo,
) -> Result<AlbumInfo, AlbumInfoError> {
    let db = pool.get()?;
    let tx = crate::db::queries::write_transaction(&db.conn)?;
    if let Some(later) = cached(&tx, album_id)?
        && Some(&later) != held
        && later.fetched_at >= info.fetched_at
    {
        return Ok(later);
    }
    store(&tx, album_id, &info)?;
    tx.commit()?;
    Ok(info)
}

/// Keep the description among what was gathered. The last word stands as it is,
/// none included. An unfinished answer replaces none that is held, since a
/// better source may yet answer, and a lookup is still due.
pub(crate) fn keep_gathered(
    conn: &Connection,
    album_id: i64,
    gathered: &metamuse::Gathered,
    now: i64,
) -> rusqlite::Result<()> {
    let last_word = gathered.is_the_last_word();
    let may_replace =
        gathered.complete || cached(conn, album_id)?.is_none_or(|held| held.about.is_none());
    if !last_word && (gathered.text.is_none() || !may_replace) {
        return Ok(());
    }
    let text = gathered.text.as_ref();
    let info = AlbumInfo {
        about: text.map(|t| t.text.clone()),
        url: text.map(|t| t.url.clone()),
        source: text.map(|t| t.source.clone()),
        fetched_at: if gathered.complete { now } else { 0 },
    };
    store(conn, album_id, &info)
}

// --- Looking up ------------------------------------------------------------

/// What a lookup needs from the database, read before it goes to the network.
pub(crate) struct Subject {
    title: String,
    artist: String,
    /// The MusicBrainz release.
    release: Option<String>,
    /// One of the album's files on this device.
    file: Option<PathBuf>,
}

pub(crate) fn subject(conn: &Connection, album_id: i64) -> rusqlite::Result<Option<Subject>> {
    conn.query_row(
        "SELECT al.title, a.name, al.mbid,
                (SELECT t.path FROM tracks t
                  WHERE t.album_id = al.id AND t.path IS NOT NULL LIMIT 1)
           FROM albums al JOIN artists a ON a.id = al.artist_id
          WHERE al.id = ?1",
        params![album_id],
        |row| {
            Ok(Subject {
                title: row.get(0)?,
                artist: row.get(1)?,
                release: row
                    .get::<_, Option<String>>(2)?
                    .filter(|mbid| !mbid.is_empty()),
                file: row.get::<_, Option<String>>(3)?.map(PathBuf::from),
            })
        },
    )
    .optional()
}

impl Subject {
    /// With the release group in the file's tags, which are read for it.
    pub(crate) fn identified(self) -> metamuse::Album {
        metamuse::Album {
            release_group: self
                .file
                .as_deref()
                .and_then(crate::index::metadata::release_group),
            release: self.release,
            artist: self.artist,
            title: self.title,
        }
    }
}

// --- The walk ----------------------------------------------------------------

/// The albums due a lookup, the most recently added first. `skip_remote`
/// leaves out those synced from a server.
fn due(conn: &Connection, now: i64, skip_remote: bool) -> rusqlite::Result<Vec<i64>> {
    let mut stmt = conn.prepare(
        "SELECT al.id FROM albums al
           LEFT JOIN album_info i ON i.album_id = al.id
          WHERE (?1 = 0 OR al.remote_id IS NULL)
            AND (i.album_id IS NULL
                 OR i.fetched_at < ?2
                 OR (i.source IS NOT ?3 AND i.fetched_at < ?4))
          ORDER BY al.added_at DESC, al.id DESC",
    )?;
    stmt.query_map(
        params![
            skip_remote,
            now - ASK_AGAIN_AFTER_SECS,
            metamuse::BEST_SOURCE,
            now - ASK_FOR_BETTER_AFTER_SECS
        ],
        |row| row.get(0),
    )?
    .collect()
}

/// Looks up every album due one, where this machine has a metamuse of its own.
/// One kept by a server is asked as pages are opened: the server walks what it
/// holds itself, or has them come with all else it gathers.
pub(crate) fn walk(pool: &Pool) -> Ended {
    let service = &Config::cached().metamuse;
    if !service.is_set() || keeper().is_some() || crate::gathered::fill::gathers() {
        return Ended::Through;
    }
    let skip_remote = artist_info::leaves_remote(crate::remote::profile::ALBUM_INFO);
    let due = match pool
        .get()
        .map_err(AlbumInfoError::from)
        .and_then(|db| Ok(due(&db.conn, crate::clock::unix_secs(), skip_remote)?))
    {
        Ok(due) => due,
        Err(e) => {
            log::warn!("album info: {e}");
            return Ended::Failed;
        }
    };
    if due.is_empty() {
        return Ended::Through;
    }
    log::info!("album info: {} albums to look up", due.len());
    let mut unfinished = 0;
    for batch in due.chunks(BATCH) {
        let looked_up = look_up_ahead(pool, service, batch);
        // Cut short, which leaves albums unfinished without anything wrong.
        if !artist_info::may_walk() {
            return Ended::NotNow;
        }
        match looked_up {
            // None of them: metamuse, or what it asks, is having trouble.
            Ok(left) if left == batch.len() => return Ended::Failed,
            Ok(left) => unfinished += left,
            Err(e) => {
                log::info!("album info: {e}");
                return Ended::Failed;
            }
        }
    }
    log::info!(
        "album info: walked {} albums, {unfinished} still being looked up",
        due.len()
    );
    if unfinished > 0 {
        // Asked about again in an hour rather than tomorrow.
        return Ended::Failed;
    }
    Ended::Through
}

/// How many of `albums` metamuse had not finished with, which stay due.
fn look_up_ahead(
    pool: &Pool,
    service: &crate::config::MetamuseConfig,
    albums: &[i64],
) -> Result<usize, AlbumInfoError> {
    let mut ids = Vec::with_capacity(albums.len());
    let mut asked = Vec::with_capacity(albums.len());
    for &album_id in albums {
        let subject = subject(&pool.get()?.conn, album_id)?;
        // Gone since the walk began.
        let Some(subject) = subject else { continue };
        ids.push(album_id);
        asked.push(subject.identified());
    }
    let written = metamuse::albums(service, &asked, WALK_PATIENCE, false, artist_info::may_walk)?;
    let now = crate::clock::unix_secs();
    let mut left = 0;
    for (album_id, written) in ids.into_iter().zip(written) {
        match AlbumInfo::from_metamuse(written, now) {
            Some(info) => store(&pool.get()?.conn, album_id, &info)?,
            None => left += 1,
        }
    }
    Ok(left)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::queries::get_or_create_artist;

    fn test_pool() -> (tempfile::TempDir, Pool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = Pool::new(dir.path().join("koan.db"));
        (dir, pool)
    }

    fn album(conn: &Connection, title: &str, added_at: i64) -> i64 {
        let artist = get_or_create_artist(conn, "Glass Candy", None).unwrap();
        conn.execute(
            "INSERT INTO albums (title, artist_id, added_at) VALUES (?1, ?2, ?3)",
            params![title, artist, added_at],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn written(at: i64) -> AlbumInfo {
        AlbumInfo {
            about: Some("The second album.".into()),
            url: Some("https://en.wikipedia.org/wiki/Beatbox".into()),
            source: Some("Wikipedia".into()),
            fetched_at: at,
        }
    }

    fn miss(at: i64) -> AlbumInfo {
        AlbumInfo {
            fetched_at: at,
            ..Default::default()
        }
    }

    #[test]
    fn a_fresh_answer_is_served_from_the_cache() {
        let (_dir, pool) = test_pool();
        let now = crate::clock::unix_secs();
        let (found, missed) = {
            let db = pool.get().unwrap();
            let (found, missed) = (album(&db.conn, "Beatbox", 1), album(&db.conn, "Demo", 2));
            store(&db.conn, found, &written(now)).unwrap();
            store(&db.conn, missed, &miss(now)).unwrap();
            (found, missed)
        };
        // No network in a test: a fresh row must be answered without one.
        assert_eq!(fetch(&pool, found).unwrap(), Some(written(now)));
        assert_eq!(fetch(&pool, missed).unwrap(), Some(miss(now)));
        assert_eq!(fetch(&pool, missed + 1).unwrap(), None);
    }

    #[test]
    fn anything_but_the_best_source_is_asked_about_again_the_next_day() {
        let next_best = AlbumInfo {
            source: Some("Bandcamp".into()),
            ..written(0)
        };
        assert!(miss(0).is_stale(2 * DAY));
        assert!(next_best.is_stale(2 * DAY));
        assert!(!written(0).is_stale(2 * DAY));
        assert!(written(0).is_stale(8 * DAY));
    }

    #[test]
    fn an_unfinished_answer_is_not_a_miss() {
        assert_eq!(AlbumInfo::from_metamuse(Written::Unfinished, 1), None);
        assert_eq!(AlbumInfo::from_metamuse(Written::Nothing, 1), Some(miss(1)));
    }

    #[test]
    fn the_walk_takes_new_and_stale_albums_newest_first() {
        let (_dir, pool) = test_pool();
        let db = pool.get().unwrap();
        let conn = &db.conn;
        let now = 1_000 * 24 * 60 * 60;
        let days = |n: i64| now - n * 24 * 60 * 60;
        let old = album(conn, "Never looked up", 1);
        let new = album(conn, "Just added", 9);
        let fresh = album(conn, "Found lately", 5);
        store(conn, fresh, &written(days(6))).unwrap();
        let stale = album(conn, "Found long ago", 4);
        store(conn, stale, &written(days(8))).unwrap();
        let missed = album(conn, "Missed lately", 3);
        store(conn, missed, &miss(now - 60)).unwrap();
        let again = album(conn, "Missed a while ago", 2);
        store(conn, again, &miss(days(2))).unwrap();
        assert_eq!(due(conn, now, false).unwrap(), [new, stale, again, old]);

        conn.execute(
            "UPDATE albums SET remote_id = 'r' WHERE id IN (?1, ?2)",
            params![new, again],
        )
        .unwrap();
        assert_eq!(due(conn, now, true).unwrap(), [stale, old]);
    }

    #[test]
    fn an_album_leaving_the_library_takes_its_info() {
        let (_dir, pool) = test_pool();
        let db = pool.get().unwrap();
        let id = album(&db.conn, "Beatbox", 1);
        store(&db.conn, id, &written(1)).unwrap();
        db.conn
            .execute("DELETE FROM albums WHERE id = ?1", params![id])
            .unwrap();
        assert_eq!(cached(&db.conn, id).unwrap(), None);
        // A lookup that ends after the album has gone stores nothing.
        store(&db.conn, id, &written(1)).unwrap();
        assert_eq!(cached(&db.conn, id).unwrap(), None);
    }
}
