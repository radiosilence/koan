//! What has been written about an album: its Wikipedia article's opening,
//! else its Last.fm wiki, else its Discogs notes (`sift::about`).
//!
//! The article is found by identity, as an artist's is: the album's
//! MusicBrainz release group, and the Wikidata item naming it. Picard and
//! sift write the release group into the files, so it is read from one of
//! them, and Wikidata answers for fifty albums in one request; MusicBrainz,
//! which allows one request a second, is asked only for an album whose files
//! do not carry it. Last.fm is asked where `lastfm.api_key` is set and
//! Discogs where `discogs.token` is.
//!
//! What was found is cached per album, misses included, and looked up ahead
//! of time: the walk runs on the artist walk's thread after it (`artist_info`),
//! so the two never ask MusicBrainz at once. An album synced from a koan
//! server offering `koanAlbumInfo` is asked of the server.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};
use sift::about::{Album, DiscogsId, Item, Sources};
use thiserror::Error;

use crate::artist_info::{self, Ended};
use crate::db::connection::DbError;
use crate::db::pool::Pool;
use crate::remote::client::{SubsonicClient, SubsonicError};
use crate::remote::musicbrainz::{self, MusicBrainzError, ReleaseLinks};

/// How long what was found holds, and how long a miss or a server's answer
/// does, before it is looked up again.
const REFRESH_AFTER_SECS: i64 = 90 * 24 * 60 * 60;
const ASK_AGAIN_AFTER_SECS: i64 = 30 * 24 * 60 * 60;
const SERVED_AGAIN_AFTER_SECS: i64 = 7 * 24 * 60 * 60;
/// Lookups failing in a row that end a walk.
const FAILURES: u32 = 3;

const USER_AGENT: &str = concat!(
    "koan/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/radiosilence/koan)"
);

#[derive(Debug, Error)]
pub enum AlbumInfoError {
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("database error: {0}")]
    Pool(#[from] DbError),
    #[error("musicbrainz: {0}")]
    MusicBrainz(#[from] MusicBrainzError),
    #[error("{0}")]
    Source(#[from] sift::about::AboutError),
    #[error("server: {0}")]
    Server(#[from] SubsonicError),
    #[error("starting the lookup: {0}")]
    Runtime(#[from] std::io::Error),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AlbumInfo {
    pub about: Option<String>,
    /// The page the text is from.
    pub url: Option<String>,
    /// Whose page it is: "Wikipedia", "Last.fm" or "Discogs".
    pub source: Option<String>,
    pub fetched_at: i64,
}

impl AlbumInfo {
    fn is_stale(&self, now: i64, served: bool) -> bool {
        let holds = if served {
            SERVED_AGAIN_AFTER_SECS
        } else if self.about.is_none() {
            ASK_AGAIN_AFTER_SECS
        } else {
            REFRESH_AFTER_SECS
        };
        now - self.fetched_at > holds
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

/// The cache while it is fresh, otherwise the server or the network, stored
/// for next time. `None` for an album not in the library.
///
/// A lookup that failed is not remembered as a miss; a stale answer is given
/// instead, if there is one. Takes the pool, as `artist_info::fetch` does, so
/// that no connection is held while the network answers.
pub fn fetch(pool: &Pool, album_id: i64) -> Result<Option<AlbumInfo>, AlbumInfoError> {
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
        && !held.is_stale(now, served.is_some())
    {
        return Ok(Some(held.clone()));
    }
    let Some(subject) = subject else {
        return Ok(None);
    };
    if let Some((client, id)) = &served {
        match from_server(client, id, now) {
            Ok(info) => {
                store(&pool.get()?.conn, album_id, &info)?;
                return Ok(Some(info));
            }
            // Resolved here instead, as a device on its own would.
            Err(e) => log::info!("album info for {album_id} from the server: {e}"),
        }
    }
    let mut musicbrainz = MusicBrainz::default();
    let found = Lookup::new().and_then(|lookup| {
        let ids = subject.ids(&mut musicbrainz)?;
        let item = match &ids.release_group {
            Some(group) => lookup.items(&[group])?.remove(group).unwrap_or_default(),
            None => Item::default(),
        };
        lookup.about(&subject, ids, item, &mut musicbrainz, now)
    });
    match found {
        Ok(info) => {
            store(&pool.get()?.conn, album_id, &info)?;
            Ok(Some(info))
        }
        Err(e) => {
            log::warn!("album info for {album_id}: {e}");
            match held {
                Some(held) => Ok(Some(held)),
                None => Err(e),
            }
        }
    }
}

fn from_server(client: &SubsonicClient, id: &str, now: i64) -> Result<AlbumInfo, AlbumInfoError> {
    let answer = client.get_album_info2(id)?;
    let about = answer.notes.filter(|n| !n.trim().is_empty());
    Ok(AlbumInfo {
        url: answer.koan_notes_url.filter(|_| about.is_some()),
        source: answer.koan_notes_source.filter(|_| about.is_some()),
        about,
        fetched_at: now,
    })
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

// --- Looking up ------------------------------------------------------------

/// What a lookup needs from the database, read before it goes to the network.
struct Subject {
    title: String,
    artist: String,
    /// The MusicBrainz release.
    release: Option<String>,
    /// One of the album's files on this device.
    file: Option<PathBuf>,
}

fn subject(conn: &Connection, album_id: i64) -> rusqlite::Result<Option<Subject>> {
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

/// What identifies an album to the sources.
#[derive(Debug, Default, Clone, PartialEq)]
struct Ids {
    release_group: Option<String>,
    discogs: Option<u64>,
    /// MusicBrainz has been asked, so there is no more to learn from it.
    asked: bool,
}

impl Subject {
    /// From the file's tags, and from MusicBrainz where they lack the
    /// release group.
    fn ids(&self, musicbrainz: &mut MusicBrainz) -> Result<Ids, AlbumInfoError> {
        let tagged = self
            .file
            .as_deref()
            .map(crate::index::metadata::album_ids)
            .unwrap_or_default();
        let mut ids = Ids {
            release_group: tagged.release_group,
            discogs: tagged.discogs_release,
            asked: false,
        };
        if ids.release_group.is_none()
            && let Some(release) = &self.release
        {
            ids.learn(musicbrainz.links(release)?);
        }
        Ok(ids)
    }
}

impl Ids {
    fn learn(&mut self, links: ReleaseLinks) {
        self.asked = true;
        self.release_group = self.release_group.take().or(links.release_group);
        self.discogs = self.discogs.or(links.discogs_release);
    }
}

/// MusicBrainz through one walk: left alone after refusing three albums
/// running, so that an outage there does not hold up the albums that need
/// nothing of it.
#[derive(Default)]
struct MusicBrainz {
    failures: u32,
}

impl MusicBrainz {
    fn links(&mut self, release: &str) -> Result<ReleaseLinks, MusicBrainzError> {
        if self.failures >= FAILURES {
            return Err(MusicBrainzError::RateLimited);
        }
        let http = musicbrainz::default_client();
        artist_info::throttle();
        match artist_info::when_busy(|| musicbrainz::release_links(&http, release)) {
            Ok(links) => {
                self.failures = 0;
                Ok(links)
            }
            // A release deleted from MusicBrainz leads nowhere.
            Err(MusicBrainzError::NotFound) => Ok(ReleaseLinks::default()),
            Err(e) => {
                self.failures += 1;
                Err(e)
            }
        }
    }
}

/// `sift::about`, which is async, driven by the thread that asks: the
/// runtime has no threads of its own, and is kept because its connections
/// and the sources' pacing live with it.
struct Lookup {
    runtime: tokio::runtime::Runtime,
    sources: Sources,
    lastfm_key: String,
    discogs_token: String,
}

impl Lookup {
    fn new() -> Result<Arc<Self>, AlbumInfoError> {
        static HELD: Mutex<Option<Arc<Lookup>>> = Mutex::new(None);
        let cfg = crate::config::Config::cached();
        let (lastfm_key, discogs_token) = (cfg.lastfm.api_key.trim(), cfg.discogs.token.trim());
        let mut held = HELD.lock();
        if let Some(lookup) = held
            .as_ref()
            .filter(|l| l.lastfm_key == lastfm_key && l.discogs_token == discogs_token)
        {
            return Ok(lookup.clone());
        }
        let lookup = Arc::new(Self {
            runtime: tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?,
            sources: Sources::new(USER_AGENT)
                .with_lastfm(lastfm_key)
                .with_discogs(discogs_token),
            lastfm_key: lastfm_key.into(),
            discogs_token: discogs_token.into(),
        });
        *held = Some(lookup.clone());
        Ok(lookup)
    }

    fn items(&self, groups: &[&str]) -> Result<HashMap<String, Item>, AlbumInfoError> {
        Ok(self.runtime.block_on(self.sources.items(groups))?)
    }

    /// What the sources say, empty when none says anything. A failure where
    /// one that could not be asked might have.
    fn about(
        &self,
        subject: &Subject,
        mut ids: Ids,
        item: Item,
        musicbrainz: &mut MusicBrainz,
        now: i64,
    ) -> Result<AlbumInfo, AlbumInfoError> {
        let known = item.discogs_master.is_some() || ids.discogs.is_some();
        let found = self.runtime.block_on(self.sources.about(&Album {
            item,
            artist: &subject.artist,
            title: &subject.title,
            discogs: ids.discogs.map(DiscogsId::Release),
        }));
        let mut about = found.about;
        for problem in found.problems {
            if about.is_none() && problem.is_transient() {
                return Err(problem.into());
            }
            log::warn!("album info for {}: {problem}", subject.title);
        }
        // MusicBrainz knows the Discogs release, which is worth a request
        // only where nothing else had anything and Discogs can be asked.
        if about.is_none()
            && !known
            && !ids.asked
            && !self.discogs_token.is_empty()
            && let Some(release) = &subject.release
        {
            ids.learn(musicbrainz.links(release)?);
            if let Some(id) = ids.discogs {
                about = self
                    .runtime
                    .block_on(self.sources.discogs(DiscogsId::Release(id)))?;
            }
        }
        Ok(match about {
            Some(about) => AlbumInfo {
                about: Some(about.text),
                url: Some(about.url),
                source: Some(about.source.name().into()),
                fetched_at: now,
            },
            None => AlbumInfo {
                fetched_at: now,
                ..Default::default()
            },
        })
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
                 OR i.fetched_at < CASE WHEN i.about IS NULL THEN ?2 ELSE ?3 END)
          ORDER BY al.added_at DESC, al.id DESC",
    )?;
    stmt.query_map(
        params![
            skip_remote,
            now - ASK_AGAIN_AFTER_SECS,
            now - REFRESH_AFTER_SECS
        ],
        |row| row.get(0),
    )?
    .collect()
}

/// Looks up every album due one, fifty to a Wikidata request.
pub(crate) fn walk(pool: &Pool) -> Ended {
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
    let mut musicbrainz = MusicBrainz::default();
    let mut failures = 0;
    for batch in due.chunks(sift::about::BATCH) {
        match look_up_ahead(pool, batch, &mut musicbrainz, &mut failures) {
            Ok(Ended::Through) => {}
            Ok(ended) => return ended,
            Err(e) => {
                log::info!("album info: {e}");
                return Ended::Failed;
            }
        }
    }
    log::info!("album info: walked {} albums", due.len());
    Ended::Through
}

fn look_up_ahead(
    pool: &Pool,
    albums: &[i64],
    musicbrainz: &mut MusicBrainz,
    failures: &mut u32,
) -> Result<Ended, AlbumInfoError> {
    let mut subjects = Vec::with_capacity(albums.len());
    for &album_id in albums {
        if !artist_info::may_walk() {
            return Ok(Ended::NotNow);
        }
        let subject = subject(&pool.get()?.conn, album_id)?;
        let Some(subject) = subject else { continue };
        match subject.ids(musicbrainz) {
            Ok(ids) => subjects.push((album_id, subject, ids)),
            // Still due, so the next walk asks again.
            Err(e) => log::info!("album info for {album_id}: {e}"),
        }
    }
    let lookup = Lookup::new()?;
    let groups: Vec<&str> = subjects
        .iter()
        .filter_map(|(_, _, ids)| ids.release_group.as_deref())
        .collect();
    let items = lookup.items(&groups)?;
    for (album_id, subject, ids) in subjects {
        if !artist_info::may_walk() {
            return Ok(Ended::NotNow);
        }
        let item = ids
            .release_group
            .as_ref()
            .and_then(|group| items.get(group))
            .cloned()
            .unwrap_or_default();
        let now = crate::clock::unix_secs();
        match lookup.about(&subject, ids, item, musicbrainz, now) {
            Ok(info) => {
                *failures = 0;
                store(&pool.get()?.conn, album_id, &info)?;
            }
            // MusicBrainz keeps its own count.
            Err(e @ AlbumInfoError::MusicBrainz(_)) => {
                log::info!("album info for {album_id}: {e}");
            }
            Err(e) => {
                log::info!("album info for {album_id}: {e}");
                *failures += 1;
                if *failures >= FAILURES {
                    return Ok(Ended::Failed);
                }
            }
        }
    }
    Ok(Ended::Through)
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
    fn the_walk_takes_new_and_stale_albums_newest_first() {
        let (_dir, pool) = test_pool();
        let db = pool.get().unwrap();
        let conn = &db.conn;
        let now = 1_000 * 24 * 60 * 60;
        let days = |n: i64| now - n * 24 * 60 * 60;
        let old = album(conn, "Never looked up", 1);
        let new = album(conn, "Just added", 9);
        let fresh = album(conn, "Found lately", 5);
        store(conn, fresh, &written(days(80))).unwrap();
        let stale = album(conn, "Found long ago", 4);
        store(conn, stale, &written(days(100))).unwrap();
        let missed = album(conn, "Missed lately", 3);
        store(conn, missed, &miss(days(20))).unwrap();
        let again = album(conn, "Missed a while ago", 2);
        store(conn, again, &miss(days(40))).unwrap();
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

    #[test]
    fn musicbrainz_adds_to_what_the_tags_say() {
        let mut ids = Ids {
            release_group: Some("tagged".into()),
            ..Default::default()
        };
        ids.learn(ReleaseLinks {
            release_group: Some("other".into()),
            discogs_release: Some(7),
        });
        assert_eq!(ids.release_group.as_deref(), Some("tagged"));
        assert_eq!(ids.discogs, Some(7));
    }

    #[test]
    fn an_unavailable_musicbrainz_is_left_alone() {
        let mut musicbrainz = MusicBrainz { failures: FAILURES };
        // Answered without a request: there is no network in a test.
        assert!(matches!(
            musicbrainz.links("x"),
            Err(MusicBrainzError::RateLimited)
        ));
    }
}
