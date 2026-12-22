//! An artist's biography and photograph.
//!
//! Resolved by identity rather than by name alone: the artist's MusicBrainz id, the
//! Wikidata item MusicBrainz links it to, and from there the Wikipedia article
//! and the Commons image. A name search picks the wrong one of several bands
//! sharing a name, and a biography of the wrong band is worse than none.
//!
//! What was found is cached per artist, so a page draws from the database and
//! never waits on the network, and refreshed after a month. A miss is cached
//! for a week: the id may resolve, or the article appear, by then. Nothing
//! here holds a database connection across a network call.
//!
//! An artist synced from a koan server offering `koanArtistInfo` is asked of
//! the server, which resolves its whole library ahead of time; the device
//! resolves it itself only when the server cannot be reached. Everything else
//! is resolved here, by metamuse where this device or its server has one and
//! otherwise, or when it fails, at MusicBrainz and Wikimedia. Those two are
//! left alone where metamuse is to be the only one asked (`metamuse::only`):
//! what it has not found yet is then asked for again later. Ahead of time too: the walk (`start`) goes through the
//! library's artists that have a MusicBrainz id, newest first, at a pace
//! MusicBrainz and Wikimedia allow, and keeps each photograph on disk.

use std::path::PathBuf;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};
use thiserror::Error;

use crate::db::connection::DbError;
use crate::db::pool::Pool;
use crate::db::queries::{library_written, prune_stranded_artists};
use crate::remote::client::{STILL_LOOKING, SubsonicClient, SubsonicError};
use crate::remote::metamuse;
use crate::remote::musicbrainz::{self, MusicBrainzError};
use crate::remote::wikimedia::{self, WikimediaError};

const REFRESH_AFTER_SECS: i64 = 30 * 24 * 60 * 60;
/// How long a lookup that lacks the text or the photograph, or a server's
/// answer, holds before it is asked again.
const ASK_AGAIN_AFTER_SECS: i64 = 7 * 24 * 60 * 60;

/// Wide enough for a header at 2×, and one of Commons' standard thumbnail
/// widths: it refuses others.
const IMAGE_WIDTH: u32 = 960;

/// How long a page waits for metamuse where there is nobody else to ask.
const ALONE_PATIENCE: Duration = Duration::from_secs(15);
/// As long, for somebody who had every source asked again, some of them one
/// after another.
const REFRESH_PATIENCE: Duration = Duration::from_secs(60);
/// How long what a server gave holds where it lacks something: the server may
/// have had more since, and is cheap to ask.
const SERVED_GAP_SECS: i64 = 24 * 60 * 60;
/// How soon what metamuse was still adding to is asked for again.
const UNFINISHED_SECS: i64 = 60 * 60;

#[derive(Debug, Error)]
pub enum ArtistInfoError {
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("database error: {0}")]
    Pool(#[from] DbError),
    #[error("musicbrainz: {0}")]
    MusicBrainz(#[from] MusicBrainzError),
    #[error("wikimedia: {0}")]
    Wikimedia(#[from] WikimediaError),
    #[error("server: {0}")]
    Server(#[from] SubsonicError),
    /// A refresh that found nothing where something is held: more likely a
    /// source that did not answer than an artist nobody writes about any more.
    #[error("nothing found in place of what is held")]
    Nothing,
    #[error("metamuse: {0}")]
    Metamuse(#[from] metamuse::MetamuseError),
    /// Said by nobody's sources yet, so nothing is known to be missing.
    #[error("metamuse is still looking")]
    Unfinished,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtistInfo {
    pub bio: Option<String>,
    /// The article the biography is the opening of.
    pub bio_url: Option<String>,
    pub image_url: Option<String>,
    /// Photographer and licence, as the image's licence asks.
    pub image_credit: Option<String>,
    pub fetched_at: i64,
}

/// The site a biography is from, for its credit to name.
pub fn site(url: &str) -> &str {
    let host = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = host.split('/').next().unwrap_or(host);
    let host = host.strip_prefix("www.").unwrap_or(host);
    match host {
        "discogs.com" => "Discogs",
        "theaudiodb.com" => "TheAudioDB",
        _ if host.ends_with("wikipedia.org") => "Wikipedia",
        _ => host,
    }
}

impl ArtistInfo {
    /// Whether the lookup found nothing to show.
    pub fn is_empty(&self) -> bool {
        self.bio.is_none() && self.image_url.is_none()
    }

    /// Whether this would take away the text `held` has, or all of it.
    fn lacks(&self, held: Option<&Self>) -> bool {
        held.is_some_and(|held| {
            (held.bio.is_some() && self.bio.is_none()) || (self.is_empty() && !held.is_empty())
        })
    }

    fn is_whole(&self) -> bool {
        self.bio.is_some() && self.image_url.is_some()
    }

    /// `served` is whether a server is who would be asked.
    fn holds(&self, served: bool) -> i64 {
        match (self.is_whole(), served) {
            (true, false) => REFRESH_AFTER_SECS,
            (true, true) | (false, false) => ASK_AGAIN_AFTER_SECS,
            (false, true) => SERVED_GAP_SECS,
        }
    }

    fn is_stale(&self, now: i64, served: bool) -> bool {
        now - self.fetched_at > self.holds(served)
    }

    /// With what this lacks taken from `held`: a source that did not answer
    /// looks the same as one with nothing.
    fn or(mut self, held: Option<&Self>) -> Self {
        let Some(held) = held else { return self };
        if self.bio.is_none() {
            self.bio.clone_from(&held.bio);
            self.bio_url.clone_from(&held.bio_url);
        }
        if self.image_url.is_none() {
            self.image_url.clone_from(&held.image_url);
            self.image_credit.clone_from(&held.image_credit);
        }
        self
    }
}

/// What the database holds, without touching the network.
pub fn cached(conn: &Connection, artist_id: i64) -> rusqlite::Result<Option<ArtistInfo>> {
    conn.query_row(
        "SELECT bio, bio_url, image_url, image_credit, fetched_at
           FROM artist_info WHERE artist_id = ?1",
        params![artist_id],
        |row| {
            Ok(ArtistInfo {
                bio: row.get(0)?,
                bio_url: row.get(1)?,
                image_url: row.get(2)?,
                image_credit: row.get(3)?,
                fetched_at: row.get(4)?,
            })
        },
    )
    .optional()
}

/// The cache while it is fresh, otherwise the server or the network, stored
/// for next time.
///
/// A network failure is not remembered as a miss — it says nothing about the
/// artist — so a stale answer is served instead, if there is one.
///
/// Takes the pool rather than a connection: the lookups take seconds, mostly
/// waiting on MusicBrainz's rate limit, and a connection held through them is
/// one every other reader goes without.
pub fn fetch(pool: &Pool, artist_id: i64) -> Result<Option<ArtistInfo>, ArtistInfoError> {
    look(pool, artist_id, Look::Stale, Asker::Page)
}

/// Looks the artist up again whatever is held, for somebody who asked for it.
/// What is held stays where that fails.
pub fn refresh(pool: &Pool, artist_id: i64) -> Result<Option<ArtistInfo>, ArtistInfoError> {
    look(pool, artist_id, Look::Afresh, Asker::Page)
}

/// `refresh` for a client of this server, as `fetch_by_id` is `fetch`.
pub fn refresh_by_id(pool: &Pool, artist_id: i64) -> Result<Option<ArtistInfo>, ArtistInfoError> {
    look(pool, artist_id, Look::Afresh, Asker::Client)
}

/// `fetch` for a client of this server (`getArtistInfo2`): by MusicBrainz id
/// only, never a name search, since the answer goes out as resolved by id.
pub fn fetch_by_id(pool: &Pool, artist_id: i64) -> Result<Option<ArtistInfo>, ArtistInfoError> {
    look(pool, artist_id, Look::Stale, Asker::Client)
}

/// Who asks, which decides how far a lookup goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asker {
    /// A page: a name search as the last resort, and a stale answer rather
    /// than a failure.
    Page,
    /// A client of this server: by id only, and a stale answer rather than
    /// a failure.
    Client,
    /// The walk: by id only, and a failure is said, so the walk can tell the
    /// network is down.
    Walk,
}

/// When an artist is looked up, and what is believed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Look {
    /// Once what is held is stale.
    Stale,
    /// Now, and not at metamuse: the address held is dead, and it may hold the
    /// same one.
    PastMetamuse,
    /// Now, with metamuse and the server asking again too.
    Afresh,
}

/// `fetch`, as `when` says and as far as `asker` allows.
fn look(
    pool: &Pool,
    artist_id: i64,
    when: Look,
    asker: Asker,
) -> Result<Option<ArtistInfo>, ArtistInfoError> {
    let now = crate::clock::unix_secs();
    let (held, subject, served) = {
        let db = pool.get()?;
        (
            cached(&db.conn, artist_id)?,
            subject(&db.conn, artist_id)?,
            served(&db.conn, artist_id)?,
        )
    };
    // A miss found by id alone (the walk's, a client's) leaves a page its
    // name search while the artist's id is still unknown.
    let searchable = asker == Asker::Page
        && held.as_ref().is_some_and(ArtistInfo::is_empty)
        && subject.as_ref().is_some_and(|s| s.mbid.is_none());
    if let Some(held) = &held
        && when == Look::Stale
        && !searchable
        && !held.is_stale(now, served.is_some() || metamuse::keeper().is_some())
    {
        return Ok(Some(held.clone()));
    }

    if let Some((client, id)) = &served {
        match from_server(client, id, now, when == Look::Afresh) {
            Ok(info) => {
                keep_found(pool, artist_id, held.as_ref(), &info)?;
                return Ok(Some(info));
            }
            Err(ArtistInfoError::Server(e)) if still_looking(&e) && metamuse::only() => {
                return match held {
                    Some(held) if asker != Asker::Walk && when == Look::Stale => Ok(Some(held)),
                    _ => Err(ArtistInfoError::Unfinished),
                };
            }
            // Resolved here instead, as a device on its own would.
            Err(e) => log::info!("artist info for {artist_id} from the server: {e}"),
        }
    }

    let Some(subject) = subject else {
        return Ok(held);
    };

    let found = if metamuse::only() {
        // An address that is dead is one metamuse's sources may have replaced.
        match look_up_alone(&subject, now, asker, when != Look::Stale) {
            // A server that no longer keeps to metamuse leaves gaps for others
            // to fill.
            Ok((info, _))
                if !info.is_whole()
                    && metamuse::keeper().is_some()
                    && !metamuse::only_since(Duration::ZERO) =>
            {
                look_up_anywhere(&subject, now, asker, when)
            }
            Ok((info, mbid)) if when == Look::Stale => Ok((info.or(held.as_ref()), mbid)),
            found => found,
        }
    } else {
        look_up_anywhere(&subject, now, asker, when)
    };
    if let Ok((_, Some(mbid))) = &found
        && subject.mbid.is_none()
    {
        pool.get()?.conn.execute(
            "UPDATE artists SET mbid = COALESCE(mbid, ?1) WHERE id = ?2",
            params![mbid, artist_id],
        )?;
    }
    match found {
        Ok((info, _)) if when == Look::Afresh && info.lacks(held.as_ref()) => {
            Err(ArtistInfoError::Nothing)
        }
        Ok((info, _)) => {
            keep_found(pool, artist_id, held.as_ref(), &info)?;
            Ok(Some(info))
        }
        Err(e) => {
            if matches!(e, ArtistInfoError::Unfinished) {
                log::debug!("artist info for {artist_id}: {e}");
            } else {
                log::warn!("artist info for {artist_id}: {e}");
            }
            match held {
                Some(held)
                    if asker != Asker::Walk
                        && when != Look::Afresh
                        && !(when == Look::PastMetamuse
                            && matches!(e, ArtistInfoError::Unfinished)) =>
                {
                    Ok(Some(held))
                }
                _ => Err(e),
            }
        }
    }
}

/// The server's answer for the artist it calls `id`, as this device stores it.
fn from_server(
    client: &SubsonicClient,
    id: &str,
    now: i64,
    refresh: bool,
) -> Result<ArtistInfo, ArtistInfoError> {
    let answer = patiently(refresh, || client.get_artist_info2(id, refresh))?;
    let bio = answer.biography.filter(|b| !b.trim().is_empty());
    Ok(ArtistInfo {
        bio_url: answer.koan_bio_url.filter(|_| bio.is_some()),
        bio,
        // Where the photograph came from, standing for it: it is fetched
        // from the server (`image`).
        image_url: answer
            .large_image_url
            .filter(|u| answer.koan_image && !u.is_empty()),
        image_credit: answer.koan_image_credit.filter(|_| answer.koan_image),
        fetched_at: now,
    })
}

fn still_looking(e: &SubsonicError) -> bool {
    matches!(
        e,
        SubsonicError::Api {
            code: STILL_LOOKING,
            ..
        }
    )
}

/// The server's answer, asked for again while its metamuse is still looking.
/// Each time the server waits a few seconds for it before saying so.
fn patiently<T>(
    refresh: bool,
    ask: impl Fn() -> Result<T, SubsonicError>,
) -> Result<T, SubsonicError> {
    let until = Instant::now()
        + if refresh {
            REFRESH_PATIENCE
        } else {
            ALONE_PATIENCE
        };
    loop {
        match ask() {
            Err(e) if still_looking(&e) && Instant::now() < until => {
                std::thread::sleep(Duration::from_secs(1));
            }
            answer => return answer,
        }
    }
}

/// The client and the server's id for an artist the signed-in server
/// resolves itself: one synced from a koan server offering `koanArtistInfo`.
fn served(
    conn: &Connection,
    artist_id: i64,
) -> rusqlite::Result<Option<(std::sync::Arc<SubsonicClient>, String)>> {
    let Some(client) = serving_client(crate::remote::profile::ARTIST_INFO) else {
        return Ok(None);
    };
    let remote_id: Option<String> = conn
        .query_row(
            "SELECT remote_id FROM artists WHERE id = ?1",
            params![artist_id],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    Ok(remote_id.filter(|id| !id.is_empty()).map(|id| (client, id)))
}

/// The signed-in server, where it offers `extension`.
pub(crate) fn serving_client(extension: &str) -> Option<std::sync::Arc<SubsonicClient>> {
    let cfg = crate::config::Config::cached();
    if !cfg.remote.enabled {
        return None;
    }
    let client = crate::helpers::subsonic_client(&cfg)?;
    crate::remote::profile::probed(client.auth())
        .is_some_and(|p| p.offers(extension))
        .then_some(client)
}

/// Whether a walk leaves what was synced from the signed-in server to it:
/// where it offers `extension`, and until it is known whether it does.
pub(crate) fn leaves_remote(extension: &str) -> bool {
    let cfg = crate::config::Config::cached();
    cfg.remote.enabled
        && crate::helpers::subsonic_client(&cfg).is_none_or(|client| {
            crate::remote::profile::probed(client.auth()).is_none_or(|p| p.offers(extension))
        })
}

/// How long after a lookup a refused photo address is not looked up again.
const RELOOK_AFTER_REFUSAL_SECS: i64 = 24 * 60 * 60;

/// The photograph's bytes: from the signed-in server for an artist it
/// resolves, otherwise as kept on disk, otherwise downloaded and kept. No
/// connection is held while it downloads.
///
/// A stored address Commons refuses (it serves only its standard thumbnail
/// widths, and files are renamed) is looked up again, and the new one
/// downloaded; at most once a day, so an address the lookup still names is
/// not looked up on every request.
pub fn image(pool: &Pool, artist_id: i64) -> Result<Option<Vec<u8>>, ArtistInfoError> {
    let (held, served, uid) = {
        let db = pool.get()?;
        (
            cached(&db.conn, artist_id)?,
            served(&db.conn, artist_id)?,
            uid(&db.conn, artist_id)?,
        )
    };
    let address = held.as_ref().and_then(|info| info.image_url.clone());
    if let Some((client, id)) = &served {
        if let (Some(uid), Some(url)) = (&uid, &address)
            && let Some(kept) = kept(uid, url)
        {
            return Ok(Some(kept));
        }
        match client.koan_artist_image(id) {
            Ok(Some(bytes)) => {
                if let (Some(uid), Some(url)) = (&uid, &address) {
                    keep(uid, url, &bytes);
                }
                return Ok(Some(bytes));
            }
            // The server has none after all: the page gives its box back
            // until the server is next asked.
            Ok(None) => {
                pool.get()?.conn.execute(
                    "UPDATE artist_info SET image_url = NULL, image_credit = NULL
                      WHERE artist_id = ?1",
                    params![artist_id],
                )?;
                return Ok(None);
            }
            Err(e) => log::info!("artist {artist_id}'s photo from the server: {e}"),
        }
    }
    let looked_up = held.as_ref().map_or(0, |info| info.fetched_at);
    let Some(url) = held
        .and_then(|info| info.image_url)
        .filter(|u| !u.is_empty())
    else {
        return Ok(None);
    };
    if let Some(uid) = &uid
        && let Some(kept) = kept(uid, &url)
    {
        return Ok(Some(kept));
    }
    let http = wikimedia::client();
    // Looked up again at most once a day: a lookup that found the same
    // refused address, or none newer, is not repeated on every request.
    let recent = crate::clock::unix_secs() - looked_up < RELOOK_AFTER_REFUSAL_SECS;
    // A refused address with nothing to replace it is no photo: the page
    // gives its box back, and nobody asks again this session.
    let (url, bytes) = match wikimedia::download(&http, &url) {
        Err(e) if e.refused() && recent => {
            log::debug!("artist {artist_id}'s photo was refused ({e}); looked up within the day");
            return Ok(None);
        }
        Err(e) if e.refused() => {
            log::info!("artist {artist_id}'s photo was refused ({e}); looking it up again");
            let fresh = look(pool, artist_id, Look::PastMetamuse, Asker::Page);
            let now = crate::clock::unix_secs();
            if matches!(fresh, Err(ArtistInfoError::Unfinished)) {
                // metamuse will have the answer before the day is out.
                touch(
                    pool,
                    artist_id,
                    now - RELOOK_AFTER_REFUSAL_SECS + UNFINISHED_SECS,
                );
                return Ok(None);
            }
            // Marked as looked up whatever the lookup did (throttled, offline,
            // nothing found, which store nothing), so the daily bound holds.
            touch(pool, artist_id, now);
            match fresh?.and_then(|info| info.image_url) {
                Some(fresh) if fresh != url => {
                    let bytes = wikimedia::download(&http, &fresh)?;
                    (fresh, bytes)
                }
                Some(_) | None => return Ok(None),
            }
        }
        found => (url, found?),
    };
    if let Some(uid) = &uid {
        keep(uid, &url, &bytes);
    }
    Ok(Some(bytes))
}

/// Moves an artist's info's lookup time to `at`, where it has a row.
fn touch(pool: &Pool, artist_id: i64, at: i64) {
    if let Ok(db) = pool.get()
        && let Err(e) = db.conn.execute(
            "UPDATE artist_info SET fetched_at = ?1 WHERE artist_id = ?2",
            params![at, artist_id],
        )
    {
        log::warn!("artist {artist_id}'s info: {e}");
    }
}

fn uid(conn: &Connection, artist_id: i64) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        "SELECT uid FROM artists WHERE id = ?1",
        params![artist_id],
        |row| row.get(0),
    )
    .optional()
    .map(Option::flatten)
}

// --- Photographs on disk ---------------------------------------------------

/// Where photographs are kept: one directory per artist, by uid, holding the
/// photograph at the address last looked up, named for that address.
fn photos() -> PathBuf {
    crate::places::cache().join("artists")
}

fn photo_path(uid: &str, url: &str) -> PathBuf {
    photos()
        .join(uid)
        .join(format!("{:x}", md5::compute(url.as_bytes())))
}

/// The photograph kept for the artist at `url`.
pub fn kept(uid: &str, url: &str) -> Option<Vec<u8>> {
    std::fs::read(photo_path(uid, url)).ok()
}

/// Keeps the photograph at `url` as the artist's only one.
fn keep(uid: &str, url: &str, bytes: &[u8]) {
    let path = photo_path(uid, url);
    let Some(dir) = path.parent() else { return };
    if let Ok(read) = std::fs::read_dir(dir) {
        for entry in read.flatten() {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    let partial = path.with_extension("part");
    let written = std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(&partial, bytes))
        .and_then(|()| std::fs::rename(&partial, &path));
    if let Err(e) = written {
        log::warn!("keeping {uid}'s photo: {e}");
    }
}

/// Removes the photographs of artists no longer in the library.
fn sweep_photos(conn: &Connection) {
    let Ok(read) = std::fs::read_dir(photos()) else {
        return;
    };
    let mut gone = conn
        .prepare_cached("SELECT 1 FROM artists WHERE uid = ?1")
        .ok();
    for entry in read.flatten() {
        let name = entry.file_name();
        let Some(uid) = name.to_str() else { continue };
        let known = gone
            .as_mut()
            .is_none_or(|q| q.exists(params![uid]).unwrap_or(true));
        if !known {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

// --- The walk ----------------------------------------------------------------

/// Has the walk look again for the albums nothing was found for and the
/// artists something is missing of: there is somewhere new to ask.
pub fn ask_misses_again(pool: &Pool) -> Result<(), ArtistInfoError> {
    pool.get()?.conn.execute_batch(
        "UPDATE artist_info SET fetched_at = 0 WHERE bio IS NULL OR image_url IS NULL;
         UPDATE album_info SET fetched_at = 0 WHERE about IS NULL;",
    )?;
    wake();
    Ok(())
}

/// How far the walk has got through the artists it found to look up, while
/// it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Walk {
    pub done: u64,
    pub total: u64,
}

static PROGRESS: Mutex<Option<Walk>> = Mutex::new(None);
static STARTED: AtomicBool = AtomicBool::new(false);
/// Rung when the library changes, so the walk looks for new artists, and when
/// the network stops being constrained.
static WAKE: LazyLock<crate::signal::Wake> = LazyLock::new(crate::signal::Wake::new);

/// Between one artist and the next: the lookups themselves keep to
/// MusicBrainz's one request a second, and this leaves the pace well inside
/// Wikimedia's guidance for a client that names itself.
const PACE: Duration = Duration::from_secs(1);
/// How long the library must rest before a walk starts: a scan writes in
/// bursts, and each would otherwise start a walk of its own.
const SETTLE: Duration = Duration::from_secs(10);
/// How often the walk looks again with nothing rung, for what went stale.
const INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
/// How long a walk that kept failing waits before trying again.
const AFTER_FAILURE: Duration = Duration::from_secs(60 * 60);
/// Failures in a row that end a walk: the network is down, or a service is
/// refusing.
const FAILURES: u32 = 3;

/// The walk's progress while it runs; `None` otherwise.
pub fn progress() -> Option<Walk> {
    *PROGRESS.lock()
}

/// Something the walk waits on changed: the library's artists, or whether
/// the network is constrained.
pub fn wake() {
    if STARTED.load(Ordering::Relaxed) {
        WAKE.bump();
    }
}

fn set_progress(progress: Option<Walk>) {
    let mut held = PROGRESS.lock();
    if *held != progress {
        *held = progress;
        drop(held);
        crate::signal::engine_changed().bump();
    }
}

/// Starts the walk's thread, once per process. It sleeps until the library
/// changes, or a day passes.
pub fn start() {
    if STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    std::thread::Builder::new()
        .name("koan-artist-info".into())
        .spawn(|| {
            crate::qos::set_current(crate::qos::Qos::Background);
            run()
        })
        .ok();
}

/// Why a walk ended.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Ended {
    /// Everything found was looked up, or nothing needed it.
    Through,
    /// The app went quiet, or the network is constrained.
    NotNow,
    /// Lookups kept failing.
    Failed,
    /// metamuse was still looking, or could not be asked and nobody else may
    /// be. Asked about again in an hour, or once what it is asked with changes.
    Later,
}

fn run() {
    loop {
        crate::quiet::wait_until_awake();
        let generation = WAKE.generation();
        let mut again = INTERVAL;
        let ended = match walk(crate::db::pool::shared()) {
            artists @ (Ended::Through | Ended::Later) => {
                let albums = crate::album_info::walk(crate::db::pool::shared());
                // Something new in the library still rings, as does a change to
                // where metamuse is.
                if artists == Ended::Later || albums == Ended::Failed {
                    again = AFTER_FAILURE;
                }
                match albums {
                    Ended::Failed => Ended::Through,
                    ended => ended,
                }
            }
            ended => ended,
        };
        match ended {
            // Not woken early by the library: the next walk would only fail
            // again.
            Ended::Failed => {
                std::thread::sleep(AFTER_FAILURE);
                continue;
            }
            // Quiet: back to waiting for the app to wake.
            Ended::NotNow if !crate::remote::covers::constrained() => continue,
            Ended::NotNow | Ended::Through | Ended::Later => {}
        }
        let mut seen = WAKE.wait_until(generation, again);
        // Rung: wait for the library to rest.
        while seen != generation {
            let rang = seen;
            seen = WAKE.wait_until(rang, SETTLE);
            if seen == rang {
                break;
            }
        }
    }
}

pub(crate) fn may_walk() -> bool {
    crate::quiet::awake() && !crate::remote::covers::constrained()
}

/// Looks up every artist due a lookup, newest first.
fn walk(pool: &Pool) -> Ended {
    if !may_walk() {
        return Ended::NotNow;
    }
    let skip_remote = leaves_remote(crate::remote::profile::ARTIST_INFO);
    let due = match pool.get() {
        Ok(db) => {
            match prune_stranded_artists(&db.conn) {
                Ok(0) => {}
                Ok(gone) => {
                    log::info!("{gone} artists with nothing in the library dropped");
                    // The library's counts include them.
                    library_written();
                    crate::signal::engine_changed().bump();
                }
                Err(e) => log::warn!("dropping artists with nothing in the library: {e}"),
            }
            match due(&db.conn, crate::clock::unix_secs(), skip_remote) {
                Ok(due) => due,
                Err(e) => {
                    log::warn!("artist info: {e}");
                    return Ended::Failed;
                }
            }
        }
        Err(e) => {
            log::warn!("artist info: {e}");
            return Ended::Failed;
        }
    };
    if due.is_empty() {
        if let Ok(db) = pool.get() {
            sweep_photos(&db.conn);
        }
        return Ended::Through;
    }
    let total = due.len() as u64;
    let started = Instant::now();
    log::info!("artist info: {total} artists to look up");
    set_progress(Some(Walk { done: 0, total }));
    let mut failures = 0;
    let mut unfinished = false;
    let mut ended = Ended::Through;
    for (done, artist_id) in due.into_iter().enumerate() {
        if !may_walk() {
            ended = Ended::NotNow;
            break;
        }
        // Gone since the walk began, as a whole library is at a sign-out.
        match in_library(pool, artist_id) {
            Ok(false) => continue,
            Ok(true) => {}
            Err(e) => log::warn!("artist info for {artist_id}: {e}"),
        }
        match look_up_ahead(pool, artist_id) {
            Ok(()) => failures = 0,
            Err(ArtistInfoError::Unfinished) => {
                failures = 0;
                unfinished = true;
            }
            Err(e) => {
                log::info!("artist info for {artist_id}: {e}");
                failures += 1;
                if failures >= FAILURES {
                    ended = if metamuse::only() {
                        Ended::Later
                    } else {
                        Ended::Failed
                    };
                    break;
                }
            }
        }
        set_progress(Some(Walk {
            done: done as u64 + 1,
            total,
        }));
        std::thread::sleep(PACE);
    }
    log::info!(
        "artist info: walked {total} artists in {:.0} s ({ended:?})",
        started.elapsed().as_secs_f64()
    );
    if ended == Ended::Through
        && let Ok(db) = pool.get()
    {
        sweep_photos(&db.conn);
    }
    set_progress(None);
    if ended == Ended::Through && unfinished {
        return Ended::Later;
    }
    ended
}

fn in_library(pool: &Pool, artist_id: i64) -> Result<bool, ArtistInfoError> {
    Ok(pool.get()?.conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM artists WHERE id = ?1)",
        params![artist_id],
        |row| row.get(0),
    )?)
}

/// One artist, as the walk looks them up: by id alone, the photograph kept,
/// and a miss stored even where the artist is not one to look up, so the next
/// walk passes them by.
fn look_up_ahead(pool: &Pool, artist_id: i64) -> Result<(), ArtistInfoError> {
    let info = look(pool, artist_id, Look::Stale, Asker::Walk)?;
    let Some(info) = info else {
        store(
            &pool.get()?.conn,
            artist_id,
            &ArtistInfo {
                fetched_at: crate::clock::unix_secs(),
                ..Default::default()
            },
        )?;
        return Ok(());
    };
    let Some(url) = info.image_url.filter(|u| !u.is_empty()) else {
        return Ok(());
    };
    let Some(uid) = uid(&pool.get()?.conn, artist_id)? else {
        return Ok(());
    };
    if kept(&uid, &url).is_none() {
        match wikimedia::download(&wikimedia::client(), &url) {
            Ok(bytes) => keep(&uid, &url, &bytes),
            // Looked up again when a page asks for it (`image`).
            Err(e) if e.refused() => log::debug!("artist {artist_id}'s photo was refused: {e}"),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// The artists due a lookup, the most recently added first: those with a
/// MusicBrainz id of their own or on one of their records, never looked up,
/// or looked up long enough ago. `skip_remote` leaves out artists synced from
/// a server.
fn due(conn: &Connection, now: i64, skip_remote: bool) -> rusqlite::Result<Vec<i64>> {
    let mut stmt = conn.prepare(
        "SELECT a.id FROM artists a
           LEFT JOIN albums al ON al.artist_id = a.id
           LEFT JOIN artist_info i ON i.artist_id = a.id
          WHERE (?1 = 0 OR a.remote_id IS NULL)
            AND (i.artist_id IS NULL
                 OR i.fetched_at < CASE WHEN i.bio IS NULL OR i.image_url IS NULL
                                        THEN ?2 ELSE ?3 END)
          GROUP BY a.id
         HAVING COALESCE(a.mbid, '') <> '' OR MAX(al.mbid) IS NOT NULL
          ORDER BY MAX(al.added_at) DESC, a.id DESC",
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

/// What a lookup needs from the database, read before it goes to the network.
pub(crate) struct Subject {
    name: String,
    mbid: Option<String>,
    /// One of the artist's releases, for finding their id through its credits.
    release: Option<String>,
    /// Titles of their records, the most telling first, where they have no id
    /// of their own. A release's may lead nowhere.
    albums: Vec<String>,
}

impl Subject {
    pub(crate) fn who(&self) -> metamuse::Who<'_> {
        match &self.mbid {
            Some(mbid) => metamuse::Who::Id(mbid),
            None => metamuse::Who::Named {
                name: &self.name,
                albums: &self.albums,
            },
        }
    }
}

/// `None` when the artist is not one this can look up at all.
pub(crate) fn subject(conn: &Connection, artist_id: i64) -> rusqlite::Result<Option<Subject>> {
    let Some((name, mbid)) = conn
        .query_row(
            "SELECT name, mbid FROM artists WHERE id = ?1",
            params![artist_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
        )
        .optional()?
        // An empty id is no id: resolve one rather than look "" up.
        .map(|(name, mbid)| (name, mbid.filter(|m| !m.is_empty())))
    else {
        return Ok(None);
    };
    if is_placeholder_name(&name) {
        return Ok(None);
    }
    let release = match mbid {
        Some(_) => None,
        None => conn
            .query_row(
                "SELECT mbid FROM albums WHERE artist_id = ?1 AND mbid IS NOT NULL LIMIT 1",
                params![artist_id],
                |row| row.get(0),
            )
            .optional()?,
    };
    // A title in brackets is often one MusicBrainz lists without them, and a
    // long title is shared with fewer other artists.
    let albums = if mbid.is_some() {
        Vec::new()
    } else {
        conn.prepare_cached(
            "SELECT DISTINCT title FROM albums WHERE artist_id = ?1 AND TRIM(title) <> ''
              ORDER BY INSTR(title, '(') + INSTR(title, '[') > 0, LENGTH(title) DESC, title
              LIMIT ?2",
        )?
        .query_map(params![artist_id, metamuse::MAX_ALBUMS as i64], |row| {
            row.get(0)
        })?
        .collect::<Result<_, _>>()?
    };
    Ok(Some(Subject {
        name,
        mbid,
        release,
        albums,
    }))
}

/// `look_up`, waiting for metamuse as long as whoever asks can.
fn look_up_anywhere(
    subject: &Subject,
    now: i64,
    asker: Asker,
    when: Look,
) -> Result<(ArtistInfo, Option<String>), ArtistInfoError> {
    let patience = (when != Look::PastMetamuse).then_some(match asker {
        // Somebody is waiting, an app with its own time limit among them, and
        // the lookup from here is still to come.
        Asker::Page | Asker::Client => Duration::from_secs(6),
        Asker::Walk => Duration::from_secs(30),
    });
    look_up(
        subject,
        now,
        asker == Asker::Page,
        patience,
        when == Look::Afresh,
    )
}

/// The network half: what was found, with every field empty when nothing
/// was, and the MusicBrainz id it resolved. `patience` is how long metamuse is
/// waited for, or `None` not to ask it.
fn look_up(
    subject: &Subject,
    now: i64,
    by_name: bool,
    patience: Option<Duration>,
    refresh: bool,
) -> Result<(ArtistInfo, Option<String>), ArtistInfoError> {
    let mb = musicbrainz::default_client();
    let mut mbid = match &subject.mbid {
        Some(mbid) => Some(mbid.clone()),
        None => by_release(&mb, subject)?,
    };

    let mut info = ArtistInfo {
        fetched_at: now,
        ..Default::default()
    };
    let who = match &mbid {
        Some(mbid) => Some(metamuse::Who::Id(mbid)),
        None => by_name.then_some(metamuse::Who::Named {
            name: &subject.name,
            albums: &subject.albums,
        }),
    };
    if let Some((who, patience)) = who.zip(patience) {
        let answer = ask_metamuse(who, patience, refresh);
        mbid = mbid.or(answer.mbid);
        if let (Some(found), Some(_)) = (answer.artist, &mbid) {
            info.bio = Some(found.bio);
            info.bio_url = Some(found.bio_url).filter(|url| !url.is_empty());
            info.image_url = Some(found.image_url);
            info.image_credit = found.image_credit;
            return Ok((info, mbid));
        }
    }
    if mbid.is_none() && by_name {
        mbid = by_search(&mb, &subject.name)?;
    }
    let Some(mbid) = mbid else {
        return Ok((info, None));
    };
    throttle();
    let Some(qid) = when_busy(|| musicbrainz::wikidata_id(&mb, &mbid))? else {
        return Ok((info, Some(mbid)));
    };

    let wm = wikimedia::client();
    let entity = wikimedia::entity(&wm, &qid)?;
    if let Some(article) = &entity.article
        && let Some(intro) = wikimedia::intro(&wm, article)?
    {
        info.bio = Some(intro.text);
        info.bio_url = Some(intro.url).filter(|url| !url.is_empty());
    }
    // A vector file is a logo or a diagram, never a photograph.
    if let Some(file) = entity
        .image
        .as_ref()
        .filter(|f| !f.to_lowercase().ends_with(".svg"))
        && let Some(image) = wikimedia::image(&wm, file, IMAGE_WIDTH)?
    {
        info.image_url = Some(image.url);
        info.image_credit = image.credit;
    }
    Ok((info, Some(mbid)))
}

/// `look_up` with metamuse alone: the server's, or this device's where no
/// server keeps one. By name too, whoever asks, where there are titles of
/// theirs to tell them by.
fn look_up_alone(
    subject: &Subject,
    now: i64,
    asker: Asker,
    refresh: bool,
) -> Result<(ArtistInfo, Option<String>), ArtistInfoError> {
    let mut info = ArtistInfo {
        fetched_at: now,
        ..Default::default()
    };
    let who = subject.who();
    if let metamuse::Who::Named { albums, .. } = who
        && albums.is_empty()
        && asker != Asker::Page
    {
        return Ok((info, None));
    }
    let known = if let Some(server) = metamuse::keeper() {
        match patiently(refresh, || server.koan_metamuse_artist(who, refresh)) {
            Ok(answer) => known_to_keeper(answer),
            Err(e) if still_looking(&e) => return Err(ArtistInfoError::Unfinished),
            Err(e) => return Err(e.into()),
        }
    } else {
        let own = &crate::config::Config::cached().metamuse;
        if !own.is_set() {
            // The server is to say, and has not been heard from.
            return Err(ArtistInfoError::Unfinished);
        }
        let patience = match asker {
            Asker::Page if refresh => REFRESH_PATIENCE,
            Asker::Page => ALONE_PATIENCE,
            Asker::Client => Duration::from_secs(6),
            Asker::Walk => Duration::from_secs(30),
        };
        metamuse::known(own, who, patience, refresh)?
    };
    info.bio = known.bio;
    info.bio_url = known.bio_url;
    info.image_url = known.image_url;
    info.image_credit = known.image_credit;
    if known.unfinished {
        if info.is_empty() {
            return Err(ArtistInfoError::Unfinished);
        }
        info.fetched_at = now - info.holds(false) + UNFINISHED_SECS;
    }
    Ok((info, known.mbid))
}

fn known_to_keeper(answer: crate::remote::client::SubsonicArtistInfo) -> metamuse::Known {
    let filled = |text: Option<String>| text.filter(|t| !t.trim().is_empty());
    let bio = filled(answer.biography);
    let image_url = filled(answer.large_image_url);
    metamuse::Known {
        mbid: filled(answer.music_brainz_id),
        bio_url: filled(answer.koan_bio_url).filter(|_| bio.is_some()),
        image_credit: answer.koan_image_credit.filter(|_| image_url.is_some()),
        bio,
        image_url,
        unfinished: false,
    }
}

/// The server's metamuse, or this device's where no server keeps one. Nothing
/// where there is none, or it failed: the artist is then looked up from here.
fn ask_metamuse(who: metamuse::Who, patience: Duration, refresh: bool) -> metamuse::Answer {
    let own = &crate::config::Config::cached().metamuse;
    let answer = if let Some(server) = metamuse::keeper() {
        server
            .koan_metamuse_artist(who, refresh)
            .map(from_keeper)
            .map_err(|e| e.to_string())
    } else if own.is_set() {
        metamuse::artist(own, who, patience, refresh).map_err(|e| e.to_string())
    } else {
        return metamuse::Answer::default();
    };
    answer.unwrap_or_else(|e| {
        log::info!("metamuse, for {who:?}: {e}; looking it up from here");
        metamuse::Answer::default()
    })
}

fn from_keeper(answer: crate::remote::client::SubsonicArtistInfo) -> metamuse::Answer {
    let filled = |text: Option<String>| text.filter(|t| !t.trim().is_empty());
    let artist = filled(answer.biography)
        .zip(filled(answer.large_image_url))
        .map(|(bio, image_url)| metamuse::Artist {
            bio,
            bio_url: answer.koan_bio_url.unwrap_or_default(),
            image_url,
            image_credit: answer.koan_image_credit,
        });
    metamuse::Answer {
        mbid: filled(answer.music_brainz_id),
        artist,
    }
}

/// The artist's MusicBrainz id through one of their releases: an album synced
/// from a server, or scanned from tags that carry `MUSICBRAINZ_ALBUMID`, names
/// its artists by id, so there is nothing to guess.
fn by_release(
    mb: &reqwest::blocking::Client,
    subject: &Subject,
) -> Result<Option<String>, ArtistInfoError> {
    let Some(release) = &subject.release else {
        return Ok(None);
    };
    throttle();
    let credits = when_busy(|| musicbrainz::release_artists(mb, release))?;
    Ok(credited(&credits, &subject.name))
}

/// The artist's MusicBrainz id by name: the last resort, where only an exact,
/// unique match is taken.
fn by_search(
    mb: &reqwest::blocking::Client,
    name: &str,
) -> Result<Option<String>, ArtistInfoError> {
    throttle();
    let results = when_busy(|| musicbrainz::search_artist(mb, name, 5))?;
    let mut exact = results
        .into_iter()
        .filter(|r| r.score >= 95 && same_name(&r.name, name));
    Ok(match (exact.next(), exact.next()) {
        (Some(only), None) => Some(only.mbid),
        _ => None,
    })
}

/// The credit on a release that is this artist: by name, or the only one.
fn credited(credits: &[(String, String)], name: &str) -> Option<String> {
    let only = match credits {
        [only] => Some(only),
        _ => None,
    };
    credits
        .iter()
        .find(|(credit, _)| same_name(credit, name))
        .or(only)
        .map(|(_, mbid)| mbid.clone())
}

/// Names as the sources spell them. MusicBrainz writes typographic hyphens and
/// apostrophes where tags almost always carry the ASCII ones: "At the Drive‐In".
fn same_name(a: &str, b: &str) -> bool {
    fn fold(name: &str) -> String {
        name.chars()
            .map(|c| match c {
                '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
                '\u{2018}' | '\u{2019}' | '\u{02BC}' => '\'',
                '\u{201C}' | '\u{201D}' => '"',
                c => c,
            })
            .flat_map(char::to_lowercase)
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }
    fold(a) == fold(b)
}

fn is_placeholder_name(name: &str) -> bool {
    ["various artists", "unknown artist", "[unknown]"]
        .iter()
        .any(|p| name.eq_ignore_ascii_case(p))
}

/// `store`, having every window let go of the photograph it holds for the
/// artist where this names another.
fn keep_found(
    pool: &Pool,
    artist_id: i64,
    held: Option<&ArtistInfo>,
    info: &ArtistInfo,
) -> Result<(), ArtistInfoError> {
    let db = pool.get()?;
    store(&db.conn, artist_id, info)?;
    let before = held.and_then(|h| h.image_url.as_ref());
    if before.is_some() && before != info.image_url.as_ref() {
        db.conn.execute(
            "INSERT INTO art_evictions (kind, id) VALUES ('artist', ?1)",
            params![artist_id],
        )?;
        library_written();
        crate::signal::engine_changed().bump();
    }
    Ok(())
}

fn store(conn: &Connection, artist_id: i64, info: &ArtistInfo) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO artist_info (artist_id, bio, bio_url, image_url, image_credit, fetched_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(artist_id) DO UPDATE SET
             bio = excluded.bio, bio_url = excluded.bio_url,
             image_url = excluded.image_url, image_credit = excluded.image_credit,
             fetched_at = excluded.fetched_at",
        params![
            artist_id,
            info.bio,
            info.bio_url,
            info.image_url,
            info.image_credit,
            info.fetched_at
        ],
    )?;
    Ok(())
}

/// One MusicBrainz request, asked again after 2 s and then 4 s while
/// MusicBrainz answers that it is busy (503), as it often is for seconds at a
/// time: a page opened then would otherwise show nothing until its next
/// visit. Only the request that was refused is repeated, not the look-up
/// around it.
fn when_busy<T>(request: impl Fn() -> Result<T, MusicBrainzError>) -> Result<T, MusicBrainzError> {
    let mut answer = request();
    for wait in [2, 4] {
        if !matches!(answer, Err(MusicBrainzError::RateLimited)) {
            break;
        }
        std::thread::sleep(Duration::from_secs(wait));
        throttle();
        answer = request();
    }
    answer
}

/// MusicBrainz allows one request a second per client, and paging through
/// artists quickly would otherwise exceed it.
fn throttle() {
    static LAST: LazyLock<parking_lot::Mutex<Option<Instant>>> =
        LazyLock::new(|| parking_lot::Mutex::new(None));
    let mut last = LAST.lock();
    if let Some(at) = *last {
        let wait = Duration::from_secs(1).saturating_sub(at.elapsed());
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
    }
    *last = Some(Instant::now());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::queries::get_or_create_artist;

    fn test_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "on").unwrap();
        crate::db::schema::create_tables(&conn).unwrap();
        conn
    }

    fn test_pool() -> (tempfile::TempDir, Pool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = Pool::new(dir.path().join("koan.db"));
        (dir, pool)
    }

    #[test]
    fn a_fresh_answer_is_served_from_the_cache() {
        let (_dir, pool) = test_pool();
        let conn = pool.get().unwrap();
        let conn = &conn.conn;
        let id = get_or_create_artist(conn, "Glass Candy", None).unwrap();
        let info = ArtistInfo {
            bio: Some("An American electronic music duo.".into()),
            fetched_at: crate::clock::unix_secs(),
            ..Default::default()
        };
        store(conn, id, &info).unwrap();

        // No network in a test: a fresh row must be answered without one.
        assert_eq!(fetch(&pool, id).unwrap(), Some(info));
    }

    #[test]
    fn another_photograph_has_the_one_held_let_go() {
        let (_dir, pool) = test_pool();
        let id = get_or_create_artist(&pool.get().unwrap().conn, "Glass Candy", None).unwrap();
        let with = |url: &str| ArtistInfo {
            image_url: Some(url.into()),
            ..Default::default()
        };
        let let_go = || {
            crate::db::queries::art_evictions_since(&pool.get().unwrap().conn, 0)
                .unwrap()
                .named
        };
        let first = with("https://example.org/a.jpg");
        keep_found(&pool, id, None, &first).unwrap();
        keep_found(&pool, id, Some(&first), &first).unwrap();
        assert!(let_go().is_empty());
        keep_found(&pool, id, Some(&first), &with("https://example.org/b.jpg")).unwrap();
        assert_eq!(let_go(), [("artist".to_string(), id)]);
    }

    #[test]
    fn a_refresh_does_not_take_away_what_is_held() {
        let text = ArtistInfo {
            bio: Some("A duo.".into()),
            ..Default::default()
        };
        let photo = ArtistInfo {
            image_url: Some("https://example.org/a.jpg".into()),
            ..Default::default()
        };
        let nothing = ArtistInfo::default();
        assert!(nothing.lacks(Some(&text)));
        assert!(nothing.lacks(Some(&photo)));
        assert!(photo.lacks(Some(&text)));
        assert!(!text.lacks(Some(&photo)));
        assert!(!nothing.lacks(Some(&nothing)));
        assert!(!nothing.lacks(None));
    }

    #[test]
    fn a_biography_is_credited_to_the_site_it_is_from() {
        assert_eq!(
            site("https://en.wikipedia.org/wiki/Low_(band)"),
            "Wikipedia"
        );
        assert_eq!(site("https://www.discogs.com/artist/1"), "Discogs");
        assert_eq!(site("https://low.bandcamp.com/"), "low.bandcamp.com");
    }

    #[test]
    fn placeholder_artists_are_never_looked_up() {
        let (_dir, pool) = test_pool();
        let id = get_or_create_artist(&pool.get().unwrap().conn, "Various Artists", None).unwrap();
        assert_eq!(fetch(&pool, id).unwrap(), None);
    }

    #[test]
    fn the_credit_is_found_by_name_or_by_being_the_only_one() {
        let credits = vec![
            ("Ida No".to_string(), "a".to_string()),
            ("Johnny Jewel".to_string(), "b".to_string()),
        ];
        assert_eq!(credited(&credits, "johnny jewel").as_deref(), Some("b"));
        assert_eq!(credited(&credits, "Glass Candy"), None);
        let solo = vec![(
            "Glass Candy & The Shattered Theatre".to_string(),
            "c".to_string(),
        )];
        assert_eq!(credited(&solo, "Glass Candy").as_deref(), Some("c"));
    }

    #[test]
    fn names_match_across_typographic_punctuation() {
        assert!(same_name("At the Drive\u{2010}In", "At the Drive-In"));
        assert!(same_name("Can\u{2019}t Maintain", "can't  maintain"));
        assert!(!same_name("Azure Ray", "Ray Charles"));
    }

    #[test]
    fn a_gap_is_filled_from_what_is_held() {
        let held = ArtistInfo {
            bio: Some("A band.".into()),
            bio_url: Some("https://w".into()),
            image_url: Some("https://old".into()),
            ..Default::default()
        };
        let found = ArtistInfo {
            image_url: Some("https://new".into()),
            fetched_at: 9,
            ..Default::default()
        }
        .or(Some(&held));
        assert_eq!(found.bio, held.bio);
        assert_eq!(found.bio_url, held.bio_url);
        assert_eq!(found.image_url.as_deref(), Some("https://new"));
        assert_eq!(found.fetched_at, 9);
    }

    #[test]
    fn staleness_is_a_month_for_a_find_and_a_week_otherwise() {
        let info = ArtistInfo {
            fetched_at: 0,
            ..Default::default()
        };
        assert!(info.is_empty());
        assert!(!info.is_stale(ASK_AGAIN_AFTER_SECS, false));
        assert!(info.is_stale(ASK_AGAIN_AFTER_SECS + 1, false));
        let half = ArtistInfo {
            bio: Some("A band.".into()),
            ..info
        };
        assert!(half.is_stale(ASK_AGAIN_AFTER_SECS + 1, false));
        assert!(half.is_stale(SERVED_GAP_SECS + 1, true));
        let found = ArtistInfo {
            image_url: Some("https://i".into()),
            ..half
        };
        assert!(!found.is_stale(REFRESH_AFTER_SECS, false));
        assert!(found.is_stale(REFRESH_AFTER_SECS + 1, false));
        assert!(found.is_stale(ASK_AGAIN_AFTER_SECS + 1, true));
    }

    #[test]
    fn the_walk_takes_artists_with_ids_newest_first_and_passes_fresh_ones_by() {
        let conn = test_db();
        let artist = |name: &str, mbid: Option<&str>| {
            let id = get_or_create_artist(&conn, name, None).unwrap();
            conn.execute(
                "UPDATE artists SET mbid = ?1 WHERE id = ?2",
                params![mbid, id],
            )
            .unwrap();
            id
        };
        let album = |artist: i64, title: &str, mbid: Option<&str>, added: &str| {
            conn.execute(
                "INSERT INTO albums (title, artist_id, mbid, added_at) VALUES (?1, ?2, ?3, ?4)",
                params![title, artist, mbid, added],
            )
            .unwrap();
        };
        let old = artist("Glass Candy", Some("mb-old"));
        album(old, "B/E/A/T/B/O/X", None, "2020-01-01");
        let new = artist("Chromatics", None);
        album(new, "Night Drive", Some("rel-new"), "2024-01-01");
        let nameless = artist("Desire", None);
        album(nameless, "II", None, "2025-01-01");
        let empty = artist("Farah", Some(""));
        album(empty, "Farah", None, "2025-06-01");
        let fresh = artist("Symmetry", Some("mb-fresh"));
        album(fresh, "Themes", None, "2023-01-01");

        let now = crate::clock::unix_secs();
        store(
            &conn,
            fresh,
            &ArtistInfo {
                bio: Some("A side project.".into()),
                image_url: Some("https://i".into()),
                fetched_at: now,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(due(&conn, now, false).unwrap(), vec![new, old]);

        // A miss holds for a week, a find for a month.
        store(
            &conn,
            new,
            &ArtistInfo {
                fetched_at: now - ASK_AGAIN_AFTER_SECS - 1,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(due(&conn, now, false).unwrap(), vec![new, old]);
        assert_eq!(
            due(&conn, now + REFRESH_AFTER_SECS + 1, false).unwrap(),
            vec![new, fresh, old]
        );

        conn.execute(
            "UPDATE artists SET remote_id = 'r' WHERE id = ?1",
            params![old],
        )
        .unwrap();
        assert_eq!(due(&conn, now, true).unwrap(), vec![new]);
    }

    #[test]
    fn an_artist_leaving_the_library_takes_its_info() {
        let conn = test_db();
        let id = get_or_create_artist(&conn, "Glass Candy", None).unwrap();
        store(
            &conn,
            id,
            &ArtistInfo {
                fetched_at: crate::clock::unix_secs(),
                ..Default::default()
            },
        )
        .unwrap();
        conn.execute("DELETE FROM artists WHERE id = ?1", params![id])
            .unwrap();
        assert_eq!(cached(&conn, id).unwrap(), None);
    }
}
