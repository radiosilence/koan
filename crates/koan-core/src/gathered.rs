//! What metamuse has gathered about an artist or album: reviews, pictures,
//! controversies, and the text and photograph their pages open with, which are
//! kept on as `artist_info` and `album_info`.
//!
//! A koan server asks metamuse about its whole library ahead of time (`fill`)
//! and keeps the answers (`queries::gathered`). A device signed in to it holds
//! a copy, brought up to date as the server says there is more (`follow`), and
//! a page is drawn from that. Where the copy has nothing, or not all, the
//! server is asked for that one: it answers at once with what it holds, looks
//! for the rest, and what it finds comes as any other change.
//!
//! Music no such server holds is asked about as its page opens and kept
//! nowhere: through the server where it keeps metamuse (`koanGathered`), else
//! of this device's own.

pub mod fill;
pub mod pictures;

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use rusqlite::Connection;
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::config::Config;
use crate::db::connection::DbError;
use crate::db::pool::Pool;
use crate::db::queries::gathered::{self as store, GatheredKind};
use crate::remote::client::{SubsonicClient, SubsonicError};
use crate::remote::metamuse::{
    self, About, Controversy, Gathered, GatheredPicture, MetamuseError, Review,
};
use crate::remote::photo;
use crate::{album_info, artist_info};

/// How long one question waits for sources that have not answered.
pub const PATIENCE: Duration = Duration::from_secs(6);
const MAX_PICTURES: usize = 24;
/// The most characters of a quotation.
const QUOTED: usize = 200;
/// The most a picture may be. Smaller renditions are asked for where a source
/// has them.
const MAX_BYTES: u64 = 16 << 20;

#[derive(Debug, Error)]
pub enum GatheredError {
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("database error: {0}")]
    Pool(#[from] DbError),
    #[error("metamuse: {0}")]
    Metamuse(#[from] MetamuseError),
    #[error("server: {0}")]
    Server(#[from] SubsonicError),
    #[error("picture: {0}")]
    Http(#[from] reqwest::Error),
    #[error("picture: {0}")]
    Io(#[from] std::io::Error),
    #[error("the network is metered, or the device is saving power")]
    Constrained,
    #[error("a picture of more than {MAX_BYTES} bytes")]
    TooLarge,
    /// As whoever asked for it first was told.
    #[error("{0}")]
    Picture(String),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Found {
    pub reviews: Vec<Review>,
    pub pictures: Vec<Picture>,
    pub controversies: Vec<Controversy>,
    /// False while sources have yet to answer: asking again brings the rest.
    pub complete: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    /// What `picture` takes, the same from one run to the next.
    pub id: i64,
    /// The original, at its source.
    pub url: String,
    /// The original's width in pixels, where the source says.
    pub width: Option<u32>,
    /// Its width over its height, where the source says.
    pub aspect: Option<f32>,
    /// The one that heads the artist's page.
    pub heading: bool,
    /// Who made it and under what licence, or whose site it is from.
    pub credit: String,
}

/// Pictures of the artist, the one that heads their page first, and what
/// controversies are written up.
pub fn artist(pool: &Pool, artist_id: i64) -> Result<Found, GatheredError> {
    if let Some(gathered) = kept(pool, GatheredKind::Artist, artist_id)? {
        keep_text_unread(pool, GatheredKind::Artist, artist_id, &gathered)?;
        let held = artist_info::cached(&pool.get()?.conn, artist_id)?;
        let heading = held.and_then(|held| held.image_url);
        let of = match server() {
            // Whether it has them is asked once one is wanted.
            Server::Keeps(_) | Server::Unknown => {
                store::gathered_uid(&pool.get()?.conn, GatheredKind::Artist, artist_id, true)?
            }
            Server::None => None,
        };
        return Ok(found(gathered, heading.as_deref(), of.as_deref()));
    }
    let subject = artist_info::subject(&pool.get()?.conn, artist_id)?;
    let Some(subject) = subject else {
        return Ok(nothing());
    };
    let gathered = ask(&About::Artist(subject.who()))?;
    // Read after the answer: on a first visit the photograph is found while
    // this waits.
    let held = artist_info::cached(&pool.get()?.conn, artist_id)?;
    let heading = held.and_then(|held| held.image_url);
    Ok(found(gathered, heading.as_deref(), None))
}

/// Reviews of the album. Its cover is the library's own, so no pictures.
pub fn album(pool: &Pool, album_id: i64) -> Result<Found, GatheredError> {
    if let Some(gathered) = kept(pool, GatheredKind::Album, album_id)? {
        keep_text_unread(pool, GatheredKind::Album, album_id, &gathered)?;
        let mut found = found(gathered, None, None);
        found.pictures.clear();
        return Ok(found);
    }
    let subject = album_info::subject(&pool.get()?.conn, album_id)?;
    let Some(subject) = subject else {
        return Ok(nothing());
    };
    let mut found = found(ask(&About::Album(&subject.identified()))?, None, None);
    found.pictures.clear();
    Ok(found)
}

/// Keep what `gathered` has of the text and photograph where pages read them,
/// for every artist or album `uid` names here. True where `photo_replaced` is
/// to be said once this is committed.
fn keep_text(
    conn: &rusqlite::Connection,
    kind: GatheredKind,
    uid: &str,
    gathered: &Gathered,
    now: i64,
) -> Result<bool, GatheredError> {
    let mut replaced = false;
    for id in store::gathered_subjects(conn, kind, uid)? {
        match kind {
            GatheredKind::Artist => {
                replaced |= artist_info::keep_gathered(conn, id, gathered, now)?;
            }
            GatheredKind::Album => album_info::keep_gathered(conn, id, gathered, now)?,
        }
    }
    Ok(replaced)
}

/// As `keep_text`, for a page with no text: the answer came before the library
/// had the artist or album, or before a lookup that found nothing.
fn keep_text_unread(
    pool: &Pool,
    kind: GatheredKind,
    id: i64,
    gathered: &Gathered,
) -> Result<(), GatheredError> {
    let db = pool.get()?;
    let now = crate::clock::unix_secs();
    let wants = |held: Option<bool>| match held {
        None => true,
        Some(has_text) => !has_text && gathered.text.is_some(),
    };
    match kind {
        GatheredKind::Artist => {
            let held = artist_info::cached(&db.conn, id)?;
            if wants(held.map(|held| held.bio.is_some()))
                && artist_info::keep_gathered(&db.conn, id, gathered, now)?
            {
                artist_info::photo_replaced();
            }
        }
        GatheredKind::Album => {
            let held = album_info::cached(&db.conn, id)?;
            if wants(held.map(|held| held.about.is_some())) {
                album_info::keep_gathered(&db.conn, id, gathered, now)?;
            }
        }
    }
    Ok(())
}

/// How this device stands to the server it is signed in to.
enum Server {
    /// It keeps what it gathers for its devices.
    Keeps(std::sync::Arc<SubsonicClient>),
    /// It has not answered since the app started.
    Unknown,
    /// There is none, or it does not.
    None,
}

fn server() -> Server {
    if let Some(server) = metamuse::keeper() {
        let feeds = crate::remote::profile::probed(server.auth())
            .is_some_and(|p| p.offers(crate::remote::profile::GATHERED_FEED));
        return if feeds {
            Server::Keeps(server)
        } else {
            Server::None
        };
    }
    let cfg = Config::cached();
    let unknown = cfg.remote.enabled
        && crate::helpers::subsonic_client(&cfg)
            .is_some_and(|client| crate::remote::profile::probed(client.auth()).is_none());
    if unknown {
        Server::Unknown
    } else {
        Server::None
    }
}

/// Whether this machine can be told any more about this one than it holds: it
/// asks a metamuse, or this one is of a server that passes on what it gathers,
/// or has yet to say whether it does, and has not said all there is.
pub fn may_come(pool: &Pool, kind: GatheredKind, id: i64) -> Result<bool, GatheredError> {
    if fill::asks() {
        return Ok(true);
    }
    if matches!(server(), Server::None) {
        return Ok(false);
    }
    awaited(&pool.get()?.conn, kind, id)
}

/// Whether the server this one is a copy of has more to say of it. Not where
/// it is this machine's alone.
fn awaited(conn: &Connection, kind: GatheredKind, id: i64) -> Result<bool, GatheredError> {
    let Some(uid) = store::gathered_uid(conn, kind, id, true)? else {
        return Ok(false);
    };
    let held = store::gathered_of(conn, kind, &uid)?;
    Ok(!held.is_some_and(|held| held.complete))
}

/// What this copy, or else the server it is of, holds. `None` for music that is
/// not from a server keeping it, and where this machine is not that server.
fn kept(pool: &Pool, kind: GatheredKind, id: i64) -> Result<Option<Gathered>, GatheredError> {
    let server = server();
    let remote = !matches!(server, Server::None);
    let Some(uid) = store::gathered_uid(&pool.get()?.conn, kind, id, remote)? else {
        return Ok(None);
    };
    let held = store::gathered_of(&pool.get()?.conn, kind, &uid)?;
    let server = match server {
        Server::None => return Ok(held.filter(|held| held.complete)),
        // It may have more once it answers.
        Server::Unknown => return Ok(Some(held.unwrap_or_default())),
        Server::Keeps(server) => server,
    };
    if let Some(held) = &held
        && held.complete
    {
        return Ok(Some(held.clone()));
    }
    match (server.koan_gathered_of(&uid), held) {
        // Not this one, as when the copy is behind the server's library.
        (Err(SubsonicError::Api { .. }), None) => Ok(None),
        (Err(e), None) => Err(e.into()),
        (Err(_), Some(held)) => Ok(Some(held)),
        // The copy may be ahead: it was brought up to date meanwhile.
        (Ok(now), Some(held)) if now.is_empty() && !now.complete => Ok(Some(held)),
        (Ok(now), _) => {
            // Where the copy missed it, as when what it was asked by changed
            // here after the server had asked again.
            if now.complete {
                let db = pool.get()?;
                let tx = crate::db::queries::write_transaction(&db.conn)?;
                let at = crate::clock::unix_secs();
                store::store_gathered(&tx, kind, &uid, &now, at)?;
                let replaced = keep_text(&tx, kind, &uid, &now, at)?;
                tx.commit()?;
                if replaced {
                    artist_info::photo_replaced();
                }
            }
            Ok(Some(now))
        }
    }
}

/// What this machine's own database holds about one of its own, for a server's
/// pages: at once, and asking nobody.
pub fn held(pool: &Pool, kind: GatheredKind, id: i64) -> Result<Found, GatheredError> {
    let db = pool.get()?;
    let Some(uid) = store::gathered_uid(&db.conn, kind, id, false)? else {
        return Ok(nothing());
    };
    let gathered = store::gathered_of(&db.conn, kind, &uid)?.unwrap_or_default();
    let heading = match kind {
        GatheredKind::Artist => artist_info::cached(&db.conn, id)?.and_then(|info| info.image_url),
        GatheredKind::Album => None,
    };
    let mut found = found(gathered, heading.as_deref(), None);
    if kind == GatheredKind::Album {
        found.pictures.clear();
    }
    Ok(found)
}

/// Have this one asked about ahead of the rest where its answer is not whole:
/// somebody has its page open on this server.
pub fn want(pool: &Pool, kind: GatheredKind, id: i64) -> Result<(), GatheredError> {
    if fill::asks()
        && let Some(uid) = store::gathered_uid(&pool.get()?.conn, kind, id, false)?
    {
        fill::want(kind, &uid);
    }
    Ok(())
}

/// Have what is gathered about this one asked for again, for somebody who has
/// just had it looked up afresh. What is held is shown meanwhile.
pub fn look_again(pool: &Pool, kind: GatheredKind, id: i64) -> Result<(), GatheredError> {
    let db = pool.get()?;
    for remote in [false, true] {
        if let Some(uid) = store::gathered_uid(&db.conn, kind, id, remote)? {
            store::unsettle_gathered(&db.conn, kind, &uid)?;
            if !remote && fill::asks() {
                fill::want(kind, &uid);
            }
        }
    }
    Ok(())
}

/// Tells one answer about an artist or album from the next: see `wait`.
pub fn mark(pool: &Pool, kind: GatheredKind, id: i64) -> Result<i64, GatheredError> {
    let db = pool.get()?;
    let remote = !matches!(server(), Server::None);
    Ok(match store::gathered_uid(&db.conn, kind, id, remote)? {
        Some(uid) => store::gathered_seq(&db.conn, kind, &uid)?,
        None => 0,
    })
}

/// Return once there is news of this one since `mark` gave `seen`, or after
/// `at_most`. Changes to others are not news.
pub fn wait(
    pool: &Pool,
    kind: GatheredKind,
    id: i64,
    seen: i64,
    at_most: Duration,
) -> Result<(), GatheredError> {
    let written = crate::signal::gathered_written();
    let until = Instant::now() + at_most;
    loop {
        // Before the mark is read, so that a write after it rings.
        let generation = written.generation();
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() || mark(pool, kind, id)? != seen {
            return Ok(());
        }
        written.wait_until(generation, left);
    }
}

/// Whether this front end shows any of it. One that does not is not sent it.
static SHOWN: AtomicBool = AtomicBool::new(false);

/// Said by a front end that shows what is gathered, before it links.
pub fn show() {
    SHOWN.store(true, Ordering::Relaxed);
}

pub(crate) fn shown() -> bool {
    SHOWN.load(Ordering::Relaxed)
}

/// Bring this copy of what `client`'s server gathered to `version`, where the
/// server says it is. True when anything was read.
///
/// Each page is kept with the position it ends on, so one cut short goes on
/// from there.
pub fn follow(
    pool: &Pool,
    client: &SubsonicClient,
    url: &str,
    username: &str,
    version: &str,
) -> Result<bool, GatheredError> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut since = store::gathered_cursor(&pool.get()?.conn, url)?;
    if since.as_deref() == Some(version) {
        return Ok(false);
    }
    let mut any = false;
    loop {
        // Goes on from here once it may.
        if crate::remote::covers::constrained() {
            return Err(GatheredError::Constrained);
        }
        let page = client.koan_gathered_changes(since.as_deref())?;
        let now = crate::clock::unix_secs();
        let mut replaced = false;
        {
            let db = pool.get()?;
            let tx = crate::db::queries::write_transaction(&db.conn)?;
            for entry in &page.entry {
                // A kind from a later server is passed over.
                if let Some(kind) = GatheredKind::parse(&entry.kind) {
                    any |= store::store_gathered(&tx, kind, &entry.id, &entry.gathered, now)?;
                    replaced |= keep_text(&tx, kind, &entry.id, &entry.gathered, now)?;
                }
            }
            store::set_gathered_cursor(&tx, url, username, page.version.as_deref())?;
            tx.commit()?;
        }
        if !page.entry.is_empty() {
            crate::signal::gathered_written().bump();
        }
        if replaced {
            artist_info::photo_replaced();
        }
        if !page.more || page.version == since {
            return Ok(any);
        }
        since = page.version;
    }
}

/// Where the server last said it is, until this copy is there too, and whether
/// a thread is bringing it there.
static AHEAD: Mutex<(Option<String>, bool)> = Mutex::new((None, false));

/// After a page could not be read, the next try, and longer each time. Past
/// the last it is left until the server says more or the device links again.
const TRY_AGAIN: [Duration; 5] = [
    Duration::from_secs(5),
    Duration::from_secs(30),
    Duration::from_secs(2 * 60),
    Duration::from_secs(10 * 60),
    Duration::from_secs(30 * 60),
];

/// `follow`, of the server this device is signed in to.
pub(crate) fn follow_in_background(version: String) {
    AHEAD.lock().unwrap_or_else(|e| e.into_inner()).0 = Some(version);
    catch_up();
}

/// Go on with what a metered network or a failure left unread, if anything.
pub(crate) fn catch_up() {
    {
        let mut ahead = AHEAD.lock().unwrap_or_else(|e| e.into_inner());
        if ahead.0.is_none() || ahead.1 || crate::remote::covers::constrained() {
            return;
        }
        ahead.1 = true;
    }
    let spawned = std::thread::Builder::new()
        .name("koan-gathered".into())
        .spawn(|| {
            crate::qos::set_current(crate::qos::Qos::Background);
            read_what_is_ahead();
        });
    if let Err(e) = spawned {
        log::warn!("reading what the server gathered: {e}");
        AHEAD.lock().unwrap_or_else(|e| e.into_inner()).1 = false;
    }
}

fn read_what_is_ahead() {
    let mut tries = TRY_AGAIN.iter();
    loop {
        let version = {
            let mut ahead = AHEAD.lock().unwrap_or_else(|e| e.into_inner());
            let Some(version) = ahead.0.clone() else {
                ahead.1 = false;
                return;
            };
            version
        };
        let cfg = Config::cached();
        let read = match crate::helpers::subsonic_client(&cfg) {
            Some(client) => follow(
                crate::db::pool::shared(),
                &client,
                &cfg.remote.url,
                &cfg.remote.username,
                &version,
            ),
            // Signed out: there is nothing to be behind.
            None => Ok(false),
        };
        let rest = match read {
            Ok(_) => {
                tries = TRY_AGAIN.iter();
                let mut ahead = AHEAD.lock().unwrap_or_else(|e| e.into_inner());
                // Unless it has said more since.
                if ahead.0.as_ref() == Some(&version) {
                    ahead.0 = None;
                }
                continue;
            }
            Err(GatheredError::Constrained) => None,
            Err(e) => {
                log::info!("reading what the server gathered: {e}");
                tries.next()
            }
        };
        let Some(rest) = rest else {
            AHEAD.lock().unwrap_or_else(|e| e.into_inner()).1 = false;
            // The network may have been let go between the two.
            if !crate::remote::covers::constrained() && tries.len() > 0 {
                catch_up();
            }
            return;
        };
        std::thread::sleep(*rest);
    }
}

/// A score printed as stars, in halves of one: three and a half out of four.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stars {
    pub halves: u8,
    pub of: u8,
}

/// Where a review can be read, if anywhere: metamuse gives the Wikipedia
/// article that names it where it was only printed.
pub fn review_url(url: &str) -> Option<&str> {
    let host = url.split_once("://")?.1.split('/').next()?;
    (host != "wikipedia.org" && !host.ends_with(".wikipedia.org")).then_some(url)
}

/// A score as stars where it is out of four or five, as those are printed;
/// any other, a grade or marks out of ten or a hundred, stays as it was given.
pub fn stars(rating: &str) -> Option<Stars> {
    let (score, best) = rating.split_once('/')?;
    let (score, best): (f32, f32) = (score.trim().parse().ok()?, best.trim().parse().ok()?);
    let halves = score * 2.0;
    if !(best == 4.0 || best == 5.0) || !(0.0..=best).contains(&score) || halves.fract() != 0.0 {
        return None;
    }
    Some(Stars {
        halves: halves as u8,
        of: best as u8,
    })
}

/// In quotation marks of its own, whatever it came with. One too long for a
/// poster ends at a sentence, or failing that at a word. One taken from the
/// middle of a sentence says so.
pub fn quotation(words: &str) -> String {
    let bare = words.trim().trim_matches(['"', '“', '”']);
    let open = if bare.starts_with(char::is_lowercase) {
        "“…"
    } else {
        "“"
    };
    let Some((most, _)) = bare.char_indices().nth(QUOTED) else {
        return format!("{open}{bare}”");
    };
    let opening = &bare[..most];
    let sentence = opening
        .rmatch_indices(['.', '!', '?'])
        .map(|(at, _)| at + 1)
        .find(|end| bare[*end..].starts_with(char::is_whitespace));
    if let Some(end) = sentence.filter(|end| *end > most / 4) {
        return format!("{open}{}”", &bare[..end]);
    }
    let word = opening.rfind(char::is_whitespace).unwrap_or(most);
    let cut = opening[..word].trim_end_matches(|c: char| !c.is_alphanumeric());
    format!("{open}{cut}…”")
}

fn nothing() -> Found {
    Found {
        complete: true,
        ..Default::default()
    }
}

/// Nothing where there is no metamuse, or the server that keeps it does not
/// pass this on.
fn ask(about: &About) -> Result<Gathered, GatheredError> {
    if let Some(server) = metamuse::keeper() {
        return if crate::remote::profile::probed(server.auth())
            .is_some_and(|p| p.offers(crate::remote::profile::GATHERED))
        {
            Ok(server.koan_gathered(about)?)
        } else {
            Ok(Gathered::finished())
        };
    }
    let own = &Config::cached().metamuse;
    if !own.is_set() {
        return Ok(Gathered::finished());
    }
    Ok(metamuse::gathered(own, about, PATIENCE)?)
}

/// What an address says of which picture it is, whoever gave it out: Commons
/// adds a query of its own, and a rendition's width before the file's name.
fn identity(url: &str) -> &str {
    let url = url.split('?').next().unwrap_or(url);
    if !url.contains(".wikimedia.org/") {
        return url;
    }
    let name = url.rsplit('/').next().unwrap_or(url);
    match name.split_once("px-") {
        Some((width, name)) if width.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => name,
    }
}

/// `gathered` as a page shows it, `heading` being where its own picture is, and
/// `of` the artist's id at the server that keeps it, if one does.
fn found(gathered: Gathered, heading: Option<&str>, of: Option<&str>) -> Found {
    let mut known = PICTURES.lock().unwrap_or_else(|e| e.into_inner());
    let mut pictures: Vec<Picture> = listed(gathered.pictures)
        .map(|p| {
            let id = picture_id(p.small());
            let at = Address {
                small: p.small().to_owned(),
                large: p.large(),
                of: of.map(str::to_owned),
            };
            known.insert(id, at);
            Picture {
                id,
                // A background's are its proportions alone.
                width: p.width.filter(|w| *w > 16).and_then(|w| w.try_into().ok()),
                aspect: match (p.width, p.height) {
                    (Some(w), Some(h)) if w > 0 && h > 0 => Some(w as f32 / h as f32),
                    _ => None,
                },
                heading: heading.is_some_and(|heading| heads(&p, heading)),
                credit: p.credited(),
                url: p.url,
            }
        })
        .collect();
    pictures.sort_by_key(|p| !p.heading);
    let linked = |url: &str| url.starts_with("https://") || url.starts_with("http://");
    Found {
        reviews: gathered
            .reviews
            .into_iter()
            .filter(|r| linked(&r.url))
            .collect(),
        pictures,
        controversies: gathered
            .controversies
            .into_iter()
            .filter(|c| linked(&c.url) && !c.text.trim().is_empty())
            .collect(),
        complete: gathered.complete,
    }
}

fn listed(pictures: Vec<GatheredPicture>) -> impl Iterator<Item = GatheredPicture> {
    let mut seen = HashSet::new();
    let mut small = HashSet::new();
    pictures
        .into_iter()
        .filter(|p| p.small().starts_with("https://") && p.url.starts_with("https://"))
        .filter(move |p| seen.insert(p.url.clone()))
        // An id is made from the rendition's address, so two sources of one
        // rendition would share it.
        .filter(move |p| small.insert(p.small().to_owned()))
        .take(MAX_PICTURES)
}

/// Whether it is the photograph at `heading`.
fn heads(p: &GatheredPicture, heading: &str) -> bool {
    let heading = identity(heading);
    heading == identity(p.small()) || heading == identity(&p.url)
}

/// Where the pictures of every artist are.
#[derive(Default)]
struct Held {
    /// Those to keep before they are asked for, in rounds over the library since
    /// there is not room for all: each artist has one before any has more.
    ahead: Vec<String>,
    /// All that may be asked for.
    every: Vec<String>,
}

/// How many of an artist's pictures their page shows before it is scrolled.
const OPENING: usize = 6;

fn held_addresses(conn: &rusqlite::Connection) -> Result<Held, DbError> {
    let mut held = Held::default();
    let [mut first, mut opening, mut rest, mut whole] = [const { Vec::new() }; 4];
    store::each_artist(conn, |gathered, here, heading| {
        let heads = |p: &GatheredPicture| heading.as_deref().is_some_and(|at| heads(p, at));
        let mut pictures: Vec<_> = listed(gathered.pictures).collect();
        // As the page has them.
        pictures.sort_by_key(|p| !heads(p));
        for (n, p) in pictures.iter().enumerate() {
            held.every.extend([p.small().to_owned(), p.large()]);
            if !here {
                continue;
            }
            let round = match n {
                0 => &mut first,
                1..OPENING => &mut opening,
                _ => &mut rest,
            };
            round.push(p.small().to_owned());
            // As large as twenty small ones.
            if heads(p) {
                whole.push(p.large());
            }
        }
    })?;
    held.ahead = [first, opening, rest, whole].concat();
    Ok(held)
}

/// Where a picture is.
#[derive(Debug, Clone)]
struct Address {
    small: String,
    large: String,
    /// The artist it was listed for, by the id of the server to have it from.
    of: Option<String>,
}

/// Where each picture given out is, by its id: an app asks by number and never
/// for an address of its own.
static PICTURES: LazyLock<Mutex<HashMap<i64, Address>>> = LazyLock::new(Mutex::default);

fn picture_id(url: &str) -> i64 {
    let digest = Sha256::digest(url.as_bytes());
    digest
        .iter()
        .take(8)
        .fold(0, |id, byte| (id << 8) | i64::from(*byte))
}

/// Over https alone, redirects included, and with time for a large picture on
/// a slow line.
static CLIENT: LazyLock<reqwest::blocking::Client> = LazyLock::new(|| {
    reqwest::blocking::Client::builder()
        .user_agent(photo::USER_AGENT)
        .https_only(true)
        .timeout(Duration::from_secs(60))
        .build()
        .expect("a client with no certificates of its own")
});

/// The picture's bytes, `whole` or as the small rendition: as they were kept,
/// else from the server that keeps them, else from its source. `None` for one
/// not given out since the process started, and for what is no picture. May hit
/// the network.
pub fn picture(pool: &Pool, id: i64, whole: bool) -> Result<Option<Vec<u8>>, GatheredError> {
    let at = PICTURES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&id)
        .cloned();
    let Some(at) = at else {
        return Ok(None);
    };
    let url = if whole { &at.large } else { &at.small };
    let fetch = || -> Result<Option<Vec<u8>>, GatheredError> {
        let kept = match (metamuse::keeper(), &at.of) {
            (Some(server), Some(of))
                if crate::remote::profile::probed(server.auth())
                    .is_some_and(|p| p.offers(crate::remote::profile::PICTURES)) =>
            {
                match server.koan_picture(of, id, whole) {
                    // It lists this one no longer, or could not have it itself.
                    Err(SubsonicError::Api { .. } | SubsonicError::Unavailable(_)) => None,
                    answer => answer?,
                }
            }
            _ => None,
        };
        let bytes = match kept {
            Some(bytes) => Some(bytes),
            None => Some(from_source(url, whole)?),
        };
        // A source could send anything.
        Ok(bytes.filter(|bytes| crate::index::folder_art::image_mime(bytes).is_some()))
    };
    pictures::picture(pool, url, || fetch().map_err(|e| e.to_string()))
        .map_err(GatheredError::Picture)
}

fn from_source(url: &str, whole: bool) -> Result<Vec<u8>, GatheredError> {
    // A page waits on the small one, which is small.
    let patience = Duration::from_secs(if whole { 60 } else { 15 });
    let answer = CLIENT
        .get(url)
        .timeout(patience)
        .send()?
        .error_for_status()?;
    let mut bytes = Vec::new();
    answer.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(GatheredError::TooLarge);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(url: &str, small: Option<&str>) -> GatheredPicture {
        GatheredPicture {
            url: url.into(),
            thumbnail_url: small.map(String::from),
            width: Some(6000),
            height: Some(4000),
            source: "Wikimedia Commons".into(),
            credit: Some("A. Person".into()),
            licence: Some("CC BY 2.0".into()),
        }
    }

    #[test]
    fn the_heading_picture_leads_and_repeats_and_unsafe_addresses_are_left_out() {
        let gathered = Gathered {
            pictures: vec![
                at("https://i/a.jpg", Some("https://i/960px-a.jpg")),
                at("https://i/head.jpg", Some("https://i/head-small.jpg")),
                at("https://i/a.jpg", None),
                at("http://i/b.jpg", None),
                at("file:///etc/passwd", None),
            ],
            ..Gathered::finished()
        };
        let found = found(gathered, Some("https://i/head-small.jpg"), Some("low"));
        let [head, picture] = &found.pictures[..] else {
            panic!("{:?}", found.pictures);
        };
        assert!(head.heading && !picture.heading);
        assert_eq!(picture.url, "https://i/a.jpg");
        assert_eq!((picture.width, picture.aspect), (Some(6000), Some(1.5)));
        assert_eq!(picture.credit, "A. Person · CC BY 2.0");
        assert_eq!(picture.id, picture_id("https://i/960px-a.jpg"));
        let known = PICTURES.lock().unwrap();
        assert_eq!(known[&picture.id].large, "https://i/3840px-a.jpg");
        assert_eq!(known[&picture.id].of.as_deref(), Some("low"));
    }

    #[test]
    fn sources_of_one_rendition_are_one_picture() {
        let gathered = Gathered {
            pictures: vec![
                at("https://i/a.jpg", Some("https://i/960px-a.jpg")),
                at("https://i/a.jpg?from=b", Some("https://i/960px-a.jpg")),
            ],
            ..Gathered::finished()
        };
        assert_eq!(found(gathered, None, None).pictures.len(), 1);
    }

    #[test]
    fn a_commons_picture_is_known_by_its_file_whatever_its_address() {
        let stored = "https://thumb.wikimedia.org/a/a1/X.jpg/960px-X.jpg?utm_source=commons";
        assert_eq!(identity(stored), "X.jpg");
        assert_eq!(identity("https://upload.wikimedia.org/a/a1/X.jpg"), "X.jpg");
        // Deezer's differ only before the name.
        let deezer = "https://cdn-images.dzcdn.net/images/artist/0d/500x500-0.jpg";
        assert_eq!(identity(deezer), deezer);
    }

    /// Looked up again, an answer that was finished is unfinished until the
    /// next, which is then news even where it says the same.
    #[test]
    fn what_is_looked_at_again_is_asked_about_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("koan.db");
        let db = crate::db::connection::Database::open(&path).unwrap();
        crate::db::schema::create_tables(&db.conn).unwrap();
        db.conn
            .execute(
                "INSERT INTO artists (id, name, uid) VALUES (1, 'Low', 'low')",
                [],
            )
            .unwrap();
        let pool = Pool::new(path);
        let kind = GatheredKind::Artist;
        let answer = Gathered {
            pictures: vec![at("https://i/a.jpg", None)],
            ..Gathered::finished()
        };
        let now = crate::clock::unix_secs();
        store::store_gathered(&db.conn, kind, "low", &answer, now).unwrap();
        assert_eq!(
            store::gathered_due(&db.conn, kind, now - 9, now - 9, 9).unwrap(),
            [""; 0]
        );

        look_again(&pool, kind, 1).unwrap();
        let held = store::gathered_of(&db.conn, kind, "low").unwrap().unwrap();
        assert!(held.says_the_same(&answer) && !held.complete);
        assert_eq!(
            store::gathered_due(&db.conn, kind, now - 9, now - 9, 9).unwrap(),
            ["low"]
        );
        assert!(store::store_gathered(&db.conn, kind, "low", &answer, now).unwrap());
    }

    #[test]
    fn a_server_is_waited_for_until_it_has_said_all_of_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::connection::Database::open(&dir.path().join("koan.db")).unwrap();
        crate::db::schema::create_tables(&db.conn).unwrap();
        db.conn
            .execute(
                "INSERT INTO artists (id, name, uid, remote_id)
                 VALUES (1, 'Low', 'here', 'there'), (2, 'Duster', 'mine', NULL)",
                [],
            )
            .unwrap();
        let kind = GatheredKind::Artist;
        assert!(awaited(&db.conn, kind, 1).unwrap());
        assert!(!awaited(&db.conn, kind, 2).unwrap());
        store::store_gathered(&db.conn, kind, "there", &Gathered::finished(), 1).unwrap();
        assert!(!awaited(&db.conn, kind, 1).unwrap());
    }

    #[test]
    fn a_review_leads_to_itself_and_not_to_the_article_naming_it() {
        let zine = "https://zine.example/r?from=en.wikipedia.org";
        assert_eq!(review_url(zine), Some(zine));
        let archived = "https://web.archive.org/web/2004/http://zine.example/";
        assert_eq!(review_url(archived), Some(archived));
        assert_eq!(review_url("https://en.wikipedia.org/wiki/Low"), None);
        assert_eq!(review_url(""), None);
    }

    #[test]
    fn stars_are_for_scores_printed_as_stars() {
        assert_eq!(stars("4/5"), Some(Stars { halves: 8, of: 5 }));
        assert_eq!(stars("3.5/4"), Some(Stars { halves: 7, of: 4 }));
        assert_eq!(stars("0/5"), Some(Stars { halves: 0, of: 5 }));
        for as_given in ["8.1/10", "B+", "6/5", "4.2/5", "85/100", "NaN/5"] {
            assert_eq!(stars(as_given), None, "{as_given}");
        }
    }

    #[test]
    fn a_quotation_is_marked_once() {
        assert_eq!(quotation(" \"Well good\" "), "“Well good”");
        assert_eq!(quotation("Well good"), "“Well good”");
        assert_eq!(quotation("is well good"), "“…is well good”");
    }

    #[test]
    fn a_long_quotation_ends_at_a_sentence_or_a_word() {
        let sentence = "It is brimming with genuine emotion, and with rather more words than that.";
        let long = format!("{sentence} {}", "é and ".repeat(60));
        assert_eq!(quotation(&long), format!("“{sentence}”"));
        let run_on = quotation(&"énorme, ".repeat(60));
        assert!(run_on.ends_with("énorme…”"), "{run_on}");
        assert!(run_on.chars().count() <= QUOTED + 4);
    }

    #[test]
    fn a_picture_nobody_was_given_is_not_fetched() {
        let pool = Pool::new("/nonexistent/koan.db".into());
        assert!(picture(&pool, 1, true).unwrap().is_none());
    }
}
