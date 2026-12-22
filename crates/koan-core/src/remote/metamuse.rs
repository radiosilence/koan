//! metamuse, a metadata service that has already gathered what is written about
//! artists and albums: <https://github.com/radiosilence/metamuse>.
//!
//! Asked by MusicBrainz id where there is one, and otherwise by name with the
//! titles of the artist's records, by which it tells apart artists of one name.
//!
//! A koan server offering `koanMetamuse` holds the address and key for every
//! device signed in to it, and asks on their behalf, so neither leaves it.
//! `[metamuse]` on a device is for one with no such server.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::json;
use thiserror::Error;

use crate::config::{Config, ConfigError, MetamuseConfig};
use crate::remote::client::{SubsonicAuth, SubsonicClient, SubsonicError};

/// The longest metamuse is asked to hold a request while its sources answer.
const HOLD: Duration = Duration::from_secs(8);

/// Records named with an artist: as many as metamuse reads.
pub const MAX_ALBUMS: usize = 3;

/// The source of descriptions metamuse puts before every other.
pub const BEST_SOURCE: &str = "Wikipedia";
/// The source of photographs said to be of the artist, with their licence.
const COMMONS: &str = "Wikimedia Commons";
/// The most characters metamuse takes in a name. It refuses the whole request
/// over a longer one.
const MAX_NAME: usize = 500;

const ARTIST: &str = "query($who: [ArtistRef!]!, $wait: Int!) {
  artists(refs: $who, waitMs: $wait) {
    retryAfterMs
    artist {
      mbid
      biographies { text source url }
      images { url thumbnailUrl kind source credit licence }
    }
  }
}";

const ALBUMS: &str = "query($which: [AlbumRef!]!, $wait: Int!) {
  albums(refs: $which, waitMs: $wait) {
    retryAfterMs
    album { descriptions { text source url } }
  }
}";

const GATHERED_ARTIST: &str = "query($about: [ArtistRef!]!, $wait: Int!) {
  found: artists(refs: $about, waitMs: $wait) {
    retryAfterMs
    entity: artist {
      images { url thumbnailUrl width height kind source credit licence }
      controversies { heading text source url }
    }
  }
}";

const GATHERED_ALBUM: &str = "query($about: [AlbumRef!]!, $wait: Int!) {
  found: albums(refs: $about, waitMs: $wait) {
    retryAfterMs
    entity: album {
      reviews { publication url rating author publishedAt excerpt text }
      controversies { heading text source url }
    }
  }
}";

/// `query`, having metamuse ask its sources again for what they were not asked
/// in the last ten minutes. Asked for only then, since one from before 0.4
/// refuses a question that mentions it.
fn afresh(query: &str) -> String {
    query.replace("waitMs: $wait", "waitMs: $wait, refresh: true")
}

#[derive(Debug, Error)]
pub enum MetamuseError {
    #[error("{0}")]
    Http(reqwest::Error),
    #[error("it needs a key, or the key is wrong")]
    Key,
    #[error("it refused the question: {0}")]
    Refused(String),
}

/// Without the address, which a server's accounts may not all see.
impl From<reqwest::Error> for MetamuseError {
    fn from(e: reqwest::Error) -> Self {
        Self::Http(e.without_url())
    }
}

/// Who is asked about.
#[derive(Debug, Clone, Copy)]
pub enum Who<'a> {
    Id(&'a str),
    Named {
        name: &'a str,
        /// Titles of records by them, the most telling first.
        albums: &'a [String],
    },
}

/// Whether metamuse takes this for a name.
fn takes(name: &str) -> bool {
    name.chars().count() <= MAX_NAME
}

impl Who<'_> {
    /// False for a name metamuse would refuse, and every other asked about
    /// with it.
    pub(crate) fn may_be_asked(&self) -> bool {
        match self {
            Who::Id(_) => true,
            Who::Named { name, .. } => takes(name),
        }
    }

    fn asked(&self) -> serde_json::Value {
        match self {
            Who::Id(mbid) => json!({ "mbid": mbid }),
            Who::Named { name, albums } => {
                let albums: Vec<&String> = albums
                    .iter()
                    .filter(|a| takes(a))
                    .take(MAX_ALBUMS)
                    .collect();
                json!({ "name": name, "albums": albums })
            }
        }
    }
}

/// What metamuse made of the question.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Answer {
    /// Who it took the artist to be, known before anything about them is.
    pub mbid: Option<String>,
    /// `None` unless it has both a biography and a photograph: a gap may be a
    /// source of its own that failed, which its answer does not say, and only
    /// looking elsewhere tells that from an artist nobody has written about.
    pub artist: Option<Artist>,
}

/// What metamuse has of an artist, for where nobody else is asked.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Known {
    pub mbid: Option<String>,
    pub bio: Option<String>,
    pub bio_url: Option<String>,
    pub image_url: Option<String>,
    pub image_credit: Option<String>,
    /// Sources have yet to answer, and one may better this.
    pub unfinished: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Artist {
    pub bio: String,
    pub bio_url: String,
    pub image_url: String,
    pub image_credit: Option<String>,
}

/// An album, by everything known of it. metamuse goes by the most exact.
#[derive(Debug, Clone, Default)]
pub struct Album {
    pub release_group: Option<String>,
    pub release: Option<String>,
    pub artist: String,
    pub title: String,
}

impl Album {
    /// As a koan server's endpoints take it.
    pub(crate) fn pairs(&self) -> Vec<(&'static str, String)> {
        let ids = [
            ("releaseGroup", &self.release_group),
            ("mbid", &self.release),
        ];
        let mut pairs = vec![
            ("artist", self.artist.clone()),
            ("title", self.title.clone()),
        ];
        pairs.extend(ids.into_iter().filter_map(|(k, id)| Some((k, id.clone()?))));
        pairs
    }

    fn asked(&self) -> serde_json::Value {
        let name = |name: &str| takes(name).then(|| name.to_owned());
        json!({
            "releaseGroupMbid": self.release_group,
            "releaseMbid": self.release,
            "artist": name(&self.artist),
            "title": name(&self.title),
        })
    }
}

/// What metamuse has of what is written about an album.
#[derive(Debug, Clone, PartialEq)]
pub enum Written {
    Text(Text),
    Nothing,
    /// Not known yet.
    Unfinished,
}

/// Who or what is asked about.
#[derive(Debug, Clone, Copy)]
pub enum About<'a> {
    Artist(Who<'a>),
    Album(&'a Album),
}

/// Everything beside the text a page opens with. Read alike from metamuse and
/// from a server passing it on.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Gathered {
    #[serde(rename = "review")]
    pub reviews: Vec<Review>,
    #[serde(rename = "picture")]
    pub pictures: Vec<GatheredPicture>,
    #[serde(rename = "controversy")]
    pub controversies: Vec<Controversy>,
    /// False while sources have yet to answer.
    pub complete: bool,
}

impl Gathered {
    pub fn finished() -> Self {
        Self {
            complete: true,
            ..Default::default()
        }
    }

    pub fn is_empty(&self) -> bool {
        self.reviews.is_empty() && self.pictures.is_empty() && self.controversies.is_empty()
    }

    /// Whether `other` holds the same, complete or not.
    pub fn says_the_same(&self, other: &Self) -> bool {
        self.reviews == other.reviews
            && self.pictures == other.pictures
            && self.controversies == other.controversies
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Review {
    pub publication: String,
    pub url: String,
    /// The verdict as printed: `B+`, `8/10`.
    pub rating: Option<String>,
    pub author: Option<String>,
    /// ISO 8601, as precisely as it is known.
    pub published_at: Option<String>,
    /// A few lines of it, where they may be given.
    pub excerpt: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Controversy {
    pub heading: String,
    pub text: String,
    pub source: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatheredPicture {
    pub url: String,
    pub thumbnail_url: Option<String>,
    /// The original's, where the source says.
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub source: String,
    pub credit: Option<String>,
    pub licence: Option<String>,
}

impl GatheredPicture {
    /// Where the smallest rendition worth showing is.
    pub fn small(&self) -> &str {
        self.thumbnail_url.as_deref().unwrap_or(&self.url)
    }

    /// Where to have it from to fill a screen. Commons keeps scans and
    /// camera files of tens of megabytes, and makes a 3840-pixel rendition of
    /// what is wider.
    pub fn large(&self) -> String {
        match &self.thumbnail_url {
            Some(small) if self.width.is_some_and(|w| w > 3840) && small.contains("/960px-") => {
                small.replace("/960px-", "/3840px-")
            }
            _ => self.url.clone(),
        }
    }

    pub fn credited(&self) -> String {
        let named = [&self.credit, &self.licence];
        let named: Vec<&str> = named.into_iter().flatten().map(String::as_str).collect();
        if named.is_empty() {
            self.source.clone()
        } else {
            named.join(" · ")
        }
    }
}

/// The most of a review given in full that is shown.
const EXCERPT: usize = 400;

fn excerpt(text: &str) -> String {
    let text = text.trim();
    match text.char_indices().nth(EXCERPT) {
        None => text.to_owned(),
        Some((end, _)) => {
            let cut = &text[..end];
            let cut = cut.rsplit_once(char::is_whitespace).map_or(cut, |(c, _)| c);
            format!("{cut}…")
        }
    }
}

#[derive(Deserialize)]
struct GatheredAnswer {
    found: Vec<GatheredLookup>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GatheredLookup {
    retry_after_ms: Option<u64>,
    entity: Option<GatheredEntity>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct GatheredEntity {
    reviews: Vec<WholeReview>,
    images: Vec<Image>,
    controversies: Vec<Controversy>,
}

#[derive(Deserialize)]
struct WholeReview {
    #[serde(flatten)]
    review: Review,
    text: Option<String>,
}

#[derive(Deserialize)]
struct Response<T> {
    data: Option<T>,
    #[serde(default)]
    errors: Vec<Refusal>,
}

#[derive(Deserialize)]
struct Refusal {
    message: String,
}

#[derive(Deserialize)]
struct Artists {
    artists: Vec<Lookup>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Lookup {
    /// Absent once metamuse has nothing further to find.
    retry_after_ms: Option<u64>,
    artist: Option<Found>,
}

#[derive(Deserialize)]
struct Found {
    mbid: String,
    biographies: Vec<Text>,
    images: Vec<Image>,
}

/// Something written, and the page it is from.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Text {
    pub text: String,
    pub source: String,
    pub url: String,
}

#[derive(Deserialize)]
struct Albums {
    albums: Vec<AlbumLookup>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AlbumLookup {
    /// As `Lookup`'s.
    retry_after_ms: Option<u64>,
    album: Option<FoundAlbum>,
}

#[derive(Deserialize)]
struct FoundAlbum {
    descriptions: Vec<Text>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Image {
    #[serde(default)]
    width: Option<i64>,
    #[serde(default)]
    height: Option<i64>,
    url: String,
    thumbnail_url: Option<String>,
    kind: String,
    source: String,
    credit: Option<String>,
    licence: Option<String>,
}

/// The artist's biography and photograph, waited for up to `patience` while
/// metamuse is still finding them. With `refresh` its sources are asked again,
/// and what it held before they answer is not given.
pub fn artist(
    service: &MetamuseConfig,
    who: Who,
    patience: Duration,
    refresh: bool,
) -> Result<Answer, MetamuseError> {
    let who = who.asked();
    let mut known = Answer::default();
    let mut query = if refresh {
        afresh(ARTIST)
    } else {
        ARTIST.to_owned()
    };
    let until = Instant::now() + patience;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        let answer = ask::<Artists>(
            service,
            &json!({ "query": query, "variables": {
                "who": [who],
                "wait": u64::try_from(left.min(HOLD).as_millis()).unwrap_or(0),
            } }),
        );
        let answer = match answer {
            Ok(answer) => answer,
            // Who it is was the harder half, and does not change.
            Err(e) if known.mbid.is_some() => {
                log::info!("metamuse, asked again: {e}");
                return Ok(known);
            }
            Err(e) => return Err(e),
        };
        // Said once; metamuse is then looking.
        ARTIST.clone_into(&mut query);
        let Some(lookup) = answer.artists.into_iter().next() else {
            return Ok(known);
        };
        if let Some(found) = lookup.artist {
            // Who a name was taken for is asked again too.
            if !refresh || lookup.retry_after_ms.is_none() {
                known.mbid = Some(found.mbid.clone());
                known.artist = read(found);
            }
        }
        let Some(pause) = lookup.retry_after_ms.map(Duration::from_millis) else {
            return Ok(known);
        };
        if known.artist.is_some() {
            return Ok(known);
        }
        let pause = pause.max(Duration::from_secs(1));
        if Instant::now() + pause >= until {
            return Ok(known);
        }
        std::thread::sleep(pause);
    }
}

/// Everything metamuse has of the artist, waited for up to `patience` while
/// its sources have yet to answer and it lacks what it prefers to any other.
/// `refresh` as for `artist`: nothing is given before they have all answered.
pub fn known(
    service: &MetamuseConfig,
    who: Who,
    patience: Duration,
    refresh: bool,
) -> Result<Known, MetamuseError> {
    let who = who.asked();
    let mut query = if refresh {
        afresh(ARTIST)
    } else {
        ARTIST.to_owned()
    };
    let until = Instant::now() + patience;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        let answer = ask::<Artists>(
            service,
            &json!({ "query": query, "variables": {
                "who": [who],
                "wait": u64::try_from(left.min(HOLD).as_millis()).unwrap_or(0),
            } }),
        )?;
        ARTIST.clone_into(&mut query);
        let Some(lookup) = answer.artists.into_iter().next() else {
            return Ok(Known::default());
        };
        let retry = lookup.retry_after_ms.map(Duration::from_millis);
        let (known, best) = lookup.artist.map(read_known).unwrap_or_default();
        let Some(retry) = retry else {
            return Ok(known);
        };
        if best && !refresh {
            return Ok(known);
        }
        let pause = retry.max(Duration::from_secs(1));
        if Instant::now() + pause >= until {
            let known = if refresh { Known::default() } else { known };
            return Ok(Known {
                unfinished: true,
                ..known
            });
        }
        std::thread::sleep(pause);
    }
}

/// The first biography, by metamuse's order of preference, and a photograph:
/// the one Wikidata names for the artist before any other. True where neither
/// can be bettered.
fn read_known(found: Found) -> (Known, bool) {
    let bio = found
        .biographies
        .into_iter()
        .find(|t| !t.text.trim().is_empty());
    let mut photos: Vec<Image> = found
        .images
        .into_iter()
        .filter(|i| i.kind == "PHOTO")
        .collect();
    photos.sort_by_key(|i| i.source != COMMONS);
    let photo = photos.into_iter().next();
    let best = bio.as_ref().is_some_and(|t| t.source == BEST_SOURCE)
        && photo.as_ref().is_some_and(|i| i.source == COMMONS);
    let mut known = Known {
        mbid: Some(found.mbid),
        ..Default::default()
    };
    if let Some(bio) = bio {
        known.bio = Some(bio.text);
        known.bio_url = Some(bio.url).filter(|url| !url.is_empty());
    }
    if let Some(photo) = photo {
        known.image_credit = credit(photo.credit, photo.licence).or(Some(photo.source));
        known.image_url = Some(photo.thumbnail_url.unwrap_or(photo.url));
    }
    (known, best)
}

/// What metamuse has gathered beside the text, asked once and held for up to
/// `wait` while its sources answer.
pub fn gathered(
    service: &MetamuseConfig,
    about: &About,
    wait: Duration,
) -> Result<Gathered, MetamuseError> {
    let (query, about) = match about {
        About::Artist(who) => (GATHERED_ARTIST, who.asked()),
        About::Album(album) => (GATHERED_ALBUM, album.asked()),
    };
    let found = gathered_page(service, query, &[about], wait)?;
    Ok(found.into_iter().next().unwrap_or_else(Gathered::finished))
}

/// As `gathered`, about up to `MOST_REFS` artists, in order and not waited for.
pub fn gathered_artists(
    service: &MetamuseConfig,
    who: &[Who],
) -> Result<Vec<Gathered>, MetamuseError> {
    let about: Vec<_> = who.iter().map(Who::asked).collect();
    gathered_page(service, GATHERED_ARTIST, &about, Duration::ZERO)
}

/// As `gathered_artists`, about albums.
pub fn gathered_albums(
    service: &MetamuseConfig,
    albums: &[Album],
) -> Result<Vec<Gathered>, MetamuseError> {
    let about: Vec<_> = albums.iter().map(Album::asked).collect();
    gathered_page(service, GATHERED_ALBUM, &about, Duration::ZERO)
}

/// The most artists or albums metamuse takes in one question.
pub const MOST_REFS: usize = 100;

fn gathered_page(
    service: &MetamuseConfig,
    query: &str,
    about: &[serde_json::Value],
    wait: Duration,
) -> Result<Vec<Gathered>, MetamuseError> {
    let answer = ask::<GatheredAnswer>(
        service,
        &json!({ "query": query, "variables": {
            "about": about,
            "wait": u64::try_from(wait.min(HOLD).as_millis()).unwrap_or(0),
        } }),
    )?;
    Ok(answer.found.into_iter().map(read_gathered).collect())
}

fn read_gathered(lookup: GatheredLookup) -> Gathered {
    let entity = lookup.entity.unwrap_or_default();
    Gathered {
        reviews: entity
            .reviews
            .into_iter()
            .map(|WholeReview { review, text }| Review {
                excerpt: review.excerpt.or(text).map(|t| excerpt(&t)),
                ..review
            })
            .collect(),
        // Neither logos nor banners, which are lettering.
        pictures: entity
            .images
            .into_iter()
            .filter(|i| i.kind == "PHOTO" || i.kind == "BACKGROUND")
            .map(|i| GatheredPicture {
                url: i.url,
                thumbnail_url: i.thumbnail_url,
                width: i.width.or((i.kind == "BACKGROUND").then_some(16)),
                height: i.height.or((i.kind == "BACKGROUND").then_some(9)),
                source: i.source,
                credit: i.credit,
                licence: i.licence,
            })
            .collect(),
        controversies: entity.controversies,
        complete: lookup.retry_after_ms.is_none(),
    }
}

/// As `albums`, for one.
pub fn album(
    service: &MetamuseConfig,
    album: Album,
    patience: Duration,
    refresh: bool,
) -> Result<Written, MetamuseError> {
    let written = albums(service, &[album], patience, refresh, || true)?;
    Ok(written.into_iter().next().unwrap_or(Written::Unfinished))
}

/// What is written about each album, in order, waited for up to `patience` and
/// for as long as `go_on` says to. With `refresh`, as for `artist`.
pub fn albums(
    service: &MetamuseConfig,
    albums: &[Album],
    patience: Duration,
    refresh: bool,
    go_on: impl Fn() -> bool,
) -> Result<Vec<Written>, MetamuseError> {
    let mut written = vec![Written::Unfinished; albums.len()];
    let mut left: Vec<usize> = (0..albums.len()).collect();
    let until = Instant::now() + patience;
    let mut answered = false;
    let mut query = if refresh {
        afresh(ALBUMS)
    } else {
        ALBUMS.to_owned()
    };
    while !left.is_empty() && go_on() {
        let which: Vec<_> = left
            .iter()
            .filter_map(|&i| albums.get(i))
            .map(Album::asked)
            .collect();
        let wait = until.saturating_duration_since(Instant::now()).min(HOLD);
        let answer = ask::<Albums>(
            service,
            &json!({ "query": query, "variables": {
                "which": which,
                "wait": u64::try_from(wait.as_millis()).unwrap_or(0),
            } }),
        );
        let answer = match answer {
            Ok(answer) => answer,
            // What it said before still holds.
            Err(e) if answered => {
                log::info!("metamuse, asked again: {e}");
                break;
            }
            Err(e) => return Err(e),
        };
        answered = true;
        ALBUMS.clone_into(&mut query);
        let mut pause: Option<Duration> = None;
        let mut still = Vec::new();
        for (i, lookup) in left.iter().copied().zip(answer.albums) {
            let retry = lookup.retry_after_ms.map(Duration::from_millis);
            match (read_album(lookup, refresh), retry) {
                (Written::Unfinished, retry) => {
                    pause = pause.max(retry);
                    still.push(i);
                }
                (known, _) => {
                    if let Some(slot) = written.get_mut(i) {
                        *slot = known;
                    }
                }
            }
        }
        left = still;
        let pause = pause.unwrap_or_default().max(Duration::from_secs(1));
        if left.is_empty() || Instant::now() + pause >= until {
            break;
        }
        std::thread::sleep(pause);
    }
    Ok(written)
}

/// The first text, by metamuse's order of preference. Until it has heard from
/// every source a better one may come, though none is put before Wikipedia, and
/// with `refresh` even that may be what it held before.
fn read_album(lookup: AlbumLookup, refresh: bool) -> Written {
    let text = lookup.album.and_then(|a| {
        a.descriptions
            .into_iter()
            .find(|t| !t.text.trim().is_empty())
    });
    match text {
        Some(text)
            if lookup.retry_after_ms.is_none() || (text.source == BEST_SOURCE && !refresh) =>
        {
            Written::Text(text)
        }
        None if lookup.retry_after_ms.is_none() => Written::Nothing,
        _ => Written::Unfinished,
    }
}

/// Where metamuse is set up, for this device to show.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Setting {
    /// Empty when there is none, or when it is not this account's to see.
    pub url: String,
    pub connected: bool,
    /// Held by the signed-in server, for every device.
    pub on_server: bool,
    /// Whether it can be changed from here: on a server, by an admin.
    pub may_change: bool,
    /// Whether nothing else is asked. `None` on a server too old to say, which
    /// asks elsewhere where metamuse falls short.
    pub only: Option<bool>,
}

#[derive(Debug, Error)]
pub enum SetError {
    #[error("Could not use metamuse at {url}: {why}.")]
    Unusable { url: String, why: MetamuseError },
    #[error("metamuse is set up in the machine's environment, and can only be changed there.")]
    Environment,
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Server(#[from] SubsonicError),
}

/// The signed-in server, where it keeps metamuse for its devices. It is then
/// the only one asked, whatever this device's own configuration says, so what
/// is shown and changed is what is used.
pub fn keeper() -> Option<std::sync::Arc<SubsonicClient>> {
    let cfg = Config::cached();
    if !cfg.remote.enabled {
        return None;
    }
    let client = crate::helpers::subsonic_client(&cfg)?;
    crate::remote::profile::probed(client.auth())
        .is_some_and(|p| p.offers(crate::remote::profile::METAMUSE))
        .then_some(client)
}

pub fn setting() -> Result<Setting, SetError> {
    if let Some(server) = keeper() {
        let held = server.koan_metamuse()?;
        return Ok(Setting {
            url: held.url.unwrap_or_default(),
            connected: held.connected,
            on_server: true,
            may_change: held.may_change,
            only: held.only,
        });
    }
    let held = &Config::cached().metamuse;
    Ok(Setting {
        url: held.url.trim().to_owned(),
        connected: held.is_set(),
        on_server: false,
        may_change: true,
        only: Some(held.only),
    })
}

/// The server last asked whether it keeps to metamuse, what it is taken to
/// have said, and when it was asked.
static KEEPS_TO_IT: parking_lot::Mutex<Option<(SubsonicAuth, bool, Instant)>> =
    parking_lot::Mutex::new(None);
/// How long that answer is gone by.
const SAID_FOR: Duration = Duration::from_secs(60);

/// Whether artists are looked up nowhere but at metamuse: as the signed-in
/// server says, where it keeps metamuse, and otherwise as this device is set.
///
/// True as well while the server has not been heard from, since what it wants
/// is then unknown. Asks the server at most once a minute.
pub fn only() -> bool {
    only_since(SAID_FOR)
}

/// `only`, going by an answer the server gave no longer ago than `within`.
pub fn only_since(within: Duration) -> bool {
    let cfg = Config::cached();
    let own = cfg.metamuse.is_only();
    if !cfg.remote.enabled {
        return own;
    }
    let Some(server) = crate::helpers::subsonic_client(&cfg) else {
        return own;
    };
    match crate::remote::profile::probed(server.auth()) {
        None => return true,
        Some(profile) if profile.extensions_unread => return true,
        Some(profile) if !profile.offers(crate::remote::profile::METAMUSE) => return own,
        Some(_) => {}
    }
    let last = KEEPS_TO_IT
        .lock()
        .clone()
        .filter(|(of, _, _)| of == server.auth());
    if let Some((_, only, at)) = &last
        && at.elapsed() < within
    {
        return *only;
    }
    let only = match server.koan_metamuse() {
        Ok(held) => held.connected && held.only.unwrap_or(false),
        Err(e) => {
            log::info!("asking the server about metamuse: {e}");
            last.is_none_or(|(_, only, _)| only)
        }
    };
    // A failure too: a server out of reach would be waited for every time.
    *KEEPS_TO_IT.lock() = Some((server.auth().clone(), only, Instant::now()));
    only
}

/// Has nothing but metamuse asked, or no longer: by the server and its devices
/// where it keeps metamuse, and otherwise by this one.
pub fn set_only(only: bool) -> Result<(), SetError> {
    match keeper() {
        Some(server) => server.koan_metamuse_only(only)?,
        None => set_only_here(only)?,
    }
    *KEEPS_TO_IT.lock() = None;
    Ok(())
}

pub fn set_only_here(only: bool) -> Result<(), SetError> {
    if std::env::var_os("KOAN_METAMUSE__ONLY").is_some() {
        return Err(SetError::Environment);
    }
    Config::persist(|cfg| cfg.metamuse.only = only)?;
    Ok(())
}

/// Keeps `url` and `key`, on the server where it keeps them and otherwise on
/// this machine. An empty `url` forgets both.
pub fn set(url: &str, key: &str) -> Result<(), SetError> {
    let Some(server) = keeper() else {
        return set_here(url, key);
    };
    if url.trim().is_empty() {
        server.koan_metamuse_disconnect()?;
    } else {
        server.koan_metamuse_connect(url, key)?;
    }
    *KEEPS_TO_IT.lock() = None;
    Ok(())
}

/// Keeps `url` and `key` on this machine, once metamuse has answered there.
pub fn set_here(url: &str, key: &str) -> Result<(), SetError> {
    if std::env::var_os("KOAN_METAMUSE__URL").is_some() {
        return Err(SetError::Environment);
    }
    let held = std::env::var("KOAN_METAMUSE__KEY").ok();
    let mut wanted = wanted(url, key, held.as_deref())?;
    if wanted.is_set() {
        check(&wanted).map_err(|why| SetError::Unusable {
            url: wanted.url.clone(),
            why,
        })?;
    }
    if held.is_some() {
        wanted.key.clear();
    }
    Config::persist(|cfg| {
        cfg.metamuse = MetamuseConfig {
            only: cfg.metamuse.only,
            ..wanted
        }
    })?;
    Ok(())
}

/// What lookups would use, given `url` and `key`. `held` is a key from the
/// environment, which is used over any saved one.
fn wanted(url: &str, key: &str, held: Option<&str>) -> Result<MetamuseConfig, SetError> {
    let (url, key) = (url.trim().trim_end_matches('/'), key.trim());
    if url.is_empty() {
        return Ok(MetamuseConfig::default());
    }
    let key = match held.map(str::trim) {
        Some(held) if !key.is_empty() && key != held => return Err(SetError::Environment),
        Some(held) => held,
        None => key,
    };
    let scheme = if url.contains("://") { "" } else { "https://" };
    Ok(MetamuseConfig {
        url: format!("{scheme}{url}"),
        key: key.to_owned(),
        ..Default::default()
    })
}

/// Whether metamuse is at this address and takes this key.
pub fn check(service: &MetamuseConfig) -> Result<(), MetamuseError> {
    #[derive(Deserialize)]
    struct Schema {
        #[serde(rename = "__type")]
        lookup: Option<serde_json::Value>,
    }
    let schema: Schema = ask(
        service,
        &json!({ "query": "{ __type(name: \"ArtistLookup\") { name } }" }),
    )?;
    schema
        .lookup
        .map(|_| ())
        .ok_or_else(|| MetamuseError::Refused("this address is another GraphQL service".into()))
}

fn ask<T: serde::de::DeserializeOwned>(
    service: &MetamuseConfig,
    body: &serde_json::Value,
) -> Result<T, MetamuseError> {
    let address = format!("{}/graphql", service.url.trim().trim_end_matches('/'));
    let mut request = client().post(address).json(body);
    let key = service.key.trim();
    if !key.is_empty() {
        request = request.bearer_auth(key);
    }
    let response = request.send()?;
    if matches!(
        response.status(),
        reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN
    ) {
        return Err(MetamuseError::Key);
    }
    let response: Response<T> = response.error_for_status()?.json()?;
    match response.data {
        Some(data) => Ok(data),
        None => Err(MetamuseError::Refused(
            response
                .errors
                .into_iter()
                .next()
                .map_or_else(|| "it gave no answer".into(), |e| e.message),
        )),
    }
}

fn client() -> reqwest::blocking::Client {
    static CLIENT: std::sync::LazyLock<reqwest::blocking::Client> =
        std::sync::LazyLock::new(|| {
            reqwest::blocking::Client::builder()
                .user_agent(concat!("koan/", env!("CARGO_PKG_VERSION")))
                .connect_timeout(Duration::from_secs(5))
                .timeout(Duration::from_secs(15))
                .build()
                .unwrap_or_else(|_| reqwest::blocking::Client::new())
        });
    CLIENT.clone()
}

/// The opening of the Wikipedia article and the first photograph from Commons,
/// which is the one Wikidata names for the artist: what the pages say they
/// show, each with the credit its licence asks for.
fn read(found: Found) -> Option<Artist> {
    let bio = found
        .biographies
        .into_iter()
        .find(|t| t.source == "Wikipedia" && !t.text.trim().is_empty())?;
    let photo = found
        .images
        .into_iter()
        .find(|i| i.kind == "PHOTO" && i.source == COMMONS)?;
    Some(Artist {
        bio: bio.text,
        bio_url: bio.url,
        image_url: photo.thumbnail_url.unwrap_or(photo.url),
        image_credit: credit(photo.credit, photo.licence),
    })
}

fn credit(author: Option<String>, licence: Option<String>) -> Option<String> {
    match (author, licence) {
        (Some(author), Some(licence)) => Some(format!("{author} · {licence}")),
        (author, licence) => author.or(licence),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    /// Answers one request for each of `replies`, and hands back what was sent.
    fn serve(replies: Vec<(u16, String)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let served = std::thread::spawn(move || {
            replies
                .into_iter()
                .map(|(status, body)| {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut head = String::new();
                    let mut length = 0;
                    loop {
                        let mut line = String::new();
                        reader.read_line(&mut line).unwrap();
                        if line.trim().is_empty() {
                            break;
                        }
                        let lower = line.to_lowercase();
                        if let Some(n) = lower.strip_prefix("content-length:") {
                            length = n.trim().parse().unwrap();
                        }
                        head.push_str(&lower);
                    }
                    let mut sent = vec![0; length];
                    reader.read_exact(&mut sent).unwrap();
                    write!(
                        stream,
                        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .unwrap();
                    head + &String::from_utf8(sent).unwrap()
                })
                .collect()
        });
        (address, served)
    }

    fn lookup(retry: &str, biographies: &str, images: &str) -> String {
        format!(
            r#"{{"data":{{"artists":[{{"retryAfterMs":{retry},"artist":{{"mbid":"an-id","biographies":[{biographies}],"images":[{images}]}}}}]}}}}"#
        )
    }

    fn image(url: &str, kind: &str, source: &str) -> String {
        format!(
            r#"{{"url":"{url}","thumbnailUrl":"{url}?small","kind":"{kind}","source":"{source}","credit":"Ann","licence":"CC BY 3.0"}}"#
        )
    }

    const BIO: &str =
        r#"{"text":"A band.","source":"Wikipedia","url":"https://en.wikipedia.org/wiki/X"}"#;
    const PENDING: &str = r#"{"data":{"artists":[{"retryAfterMs":10,"artist":null}]}}"#;

    #[test]
    fn an_artist_still_being_looked_up_is_asked_for_again_with_the_key() {
        let images = [
            image("https://i/logo", "LOGO", "Wikimedia Commons"),
            image("https://i/uncredited", "PHOTO", "Deezer"),
            image("https://i/photo", "PHOTO", "Wikimedia Commons"),
        ]
        .join(",");
        let (url, served) = serve(vec![
            (200, PENDING.into()),
            (200, lookup("2000", BIO, &images)),
        ]);
        let service = MetamuseConfig {
            url: format!("{url}/"),
            key: "a-key".into(),
            ..Default::default()
        };
        assert_eq!(
            artist(
                &service,
                Who::Id("some-mbid"),
                Duration::from_secs(20),
                false
            )
            .unwrap(),
            Answer {
                mbid: Some("an-id".into()),
                artist: Some(Artist {
                    bio: "A band.".into(),
                    bio_url: "https://en.wikipedia.org/wiki/X".into(),
                    image_url: "https://i/photo?small".into(),
                    image_credit: Some("Ann · CC BY 3.0".into()),
                }),
            }
        );
        let sent = served.join().unwrap();
        assert!(sent[1].starts_with("post /graphql "));
        assert!(sent[1].contains("authorization: bearer a-key"));
        assert!(sent[1].contains("some-mbid"));
    }

    #[test]
    fn asked_alone_it_gives_what_it_has_once_every_source_has_answered() {
        let bio =
            r#"{"text":"A duo.","source":"Discogs","url":"https://www.discogs.com/artist/1"}"#;
        let deezer = image("https://i/deezer", "PHOTO", "Deezer");
        let (url, served) = serve(vec![
            (200, lookup("10", bio, "")),
            (200, lookup("null", bio, &deezer)),
            (200, lookup("60000", bio, &deezer)),
            (
                200,
                r#"{"data":{"artists":[{"retryAfterMs":null,"artist":null}]}}"#.into(),
            ),
        ]);
        let service = MetamuseConfig {
            url,
            ..Default::default()
        };
        let ask = || known(&service, Who::Id("x"), Duration::from_secs(20), false).unwrap();
        let found = ask();
        assert_eq!(found.bio.as_deref(), Some("A duo."));
        assert_eq!(found.image_url.as_deref(), Some("https://i/deezer?small"));
        assert!(!found.unfinished);
        let found = ask();
        assert_eq!(found.bio.as_deref(), Some("A duo."));
        assert!(found.unfinished, "a better one may come");
        assert_eq!(ask(), Known::default(), "nobody has heard of them");
        served.join().unwrap();
    }

    #[test]
    fn asked_alone_it_does_not_wait_for_what_cannot_be_bettered() {
        let images = [
            image("https://i/deezer", "PHOTO", "Deezer"),
            image("https://i/commons", "PHOTO", "Wikimedia Commons"),
        ]
        .join(",");
        let (url, served) = serve(vec![(200, lookup("60000", BIO, &images))]);
        let service = MetamuseConfig {
            url,
            ..Default::default()
        };
        let found = known(&service, Who::Id("x"), Duration::from_secs(20), false).unwrap();
        assert_eq!(found.image_url.as_deref(), Some("https://i/commons?small"));
        served.join().unwrap();
    }

    #[test]
    fn a_refresh_is_asked_for_once_and_waits_out_what_was_held() {
        let row = |retry: &str, text: &str| {
            let body = format!(
                r#"{{"data":{{"albums":[{{"retryAfterMs":{retry},"album":{{"descriptions":
                    [{{"text":"{text}","source":"Wikipedia","url":"u"}}]}}}}]}}}}"#
            );
            (200, body)
        };
        let (url, served) = serve(vec![row("10", "Old."), row("null", "New.")]);
        let service = MetamuseConfig {
            url,
            key: String::new(),
            ..Default::default()
        };
        let asked = Album {
            title: "One".into(),
            ..Default::default()
        };
        let written = album(&service, asked, Duration::from_secs(20), true).unwrap();
        assert!(matches!(written, Written::Text(text) if text.text == "New."));
        let sent = served.join().unwrap();
        assert!(sent[0].contains("refresh: true") && !sent[1].contains("refresh: true"));
    }

    #[test]
    fn only_the_albums_still_being_looked_up_are_asked_about_again() {
        let text = |source: &str| {
            format!(r#"{{"descriptions":[{{"text":"A record.","source":"{source}","url":"u"}}]}}"#)
        };
        let row =
            |retry: &str, album: &str| format!(r#"{{"retryAfterMs":{retry},"album":{album}}}"#);
        let reply = |rows: &[String]| {
            (
                200,
                format!(r#"{{"data":{{"albums":[{}]}}}}"#, rows.join(",")),
            )
        };
        let (url, served) = serve(vec![
            reply(&[
                row("10", &text("Wikipedia")),
                row("10", &text("Discogs")),
                row("null", "null"),
            ]),
            reply(&[row("null", &text("Discogs"))]),
        ]);
        let service = MetamuseConfig {
            url,
            key: String::new(),
            ..Default::default()
        };
        let too_long = "9".repeat(MAX_NAME + 1);
        let asked = ["One", "Two", &too_long].map(|title| Album {
            title: title.into(),
            ..Default::default()
        });
        let written = albums(&service, &asked, Duration::from_secs(20), false, || true).unwrap();
        let by = |source: &str| {
            Written::Text(Text {
                text: "A record.".into(),
                source: source.into(),
                url: "u".into(),
            })
        };
        assert_eq!(written, [by("Wikipedia"), by("Discogs"), Written::Nothing]);
        let sent = served.join().unwrap();
        assert!(!sent[0].contains(&too_long), "it would refuse them all");
        assert!(
            sent[1].contains("Two") && !sent[1].contains("One"),
            "{}",
            sent[1]
        );
    }

    #[test]
    fn an_answer_with_a_gap_is_no_answer() {
        let deezer = image("https://i/x", "PHOTO", "Deezer");
        for reply in [
            r#"{"data":{"artists":[{"retryAfterMs":null,"artist":null}]}}"#.into(),
            lookup("null", BIO, ""),
            lookup("null", BIO, &deezer),
            lookup(
                "null",
                "",
                &image("https://i/x", "PHOTO", "Wikimedia Commons"),
            ),
            // Longer than there is to wait.
            lookup("60000", BIO, ""),
        ] {
            let (url, served) = serve(vec![(200, reply)]);
            let service = MetamuseConfig {
                url,
                key: String::new(),
                ..Default::default()
            };
            let answer = artist(&service, Who::Id("x"), Duration::from_secs(5), false).unwrap();
            assert_eq!(answer.artist, None);
            served.join().unwrap();
        }
    }

    #[test]
    fn what_was_gathered_is_read_without_lettering_or_whole_reviews() {
        let long = "word ".repeat(200);
        let reply = format!(
            r#"{{"data":{{"found":[{{"retryAfterMs":1000,"entity":{{
                "reviews":[{{"publication":"Q","url":"https://q","rating":"5/5","author":null,
                             "publishedAt":"1997-07","excerpt":null,"text":"{long}"}}],
                "controversies":[{{"heading":"H","text":"T","source":"Wikipedia","url":"https://w"}}]
            }}}}]}}}}"#
        );
        let images = format!(
            r#"{{"data":{{"found":[{{"retryAfterMs":null,"entity":{{"images":[{},{}]}}}}]}}}}"#,
            image("https://i/a", "PHOTO", "Deezer"),
            image("https://i/b", "LOGO", "TheAudioDB"),
        );
        let (url, served) = serve(vec![(200, reply), (200, images)]);
        let service = MetamuseConfig {
            url,
            key: String::new(),
            ..Default::default()
        };
        let wait = Duration::from_secs(1);
        let album = Album::default();
        let got = gathered(&service, &About::Album(&album), wait).unwrap();
        assert!(!got.complete);
        assert_eq!(got.controversies.len(), 1);
        let shown = got.reviews[0].excerpt.as_deref().unwrap();
        assert!(shown.ends_with("word…") && shown.chars().count() <= EXCERPT + 1);
        let got = gathered(&service, &About::Artist(Who::Id("x")), wait).unwrap();
        assert!(got.complete);
        assert_eq!(got.pictures.len(), 1);
        served.join().unwrap();
    }

    #[test]
    fn a_name_goes_with_records_and_comes_back_as_an_id() {
        let (url, served) = serve(vec![(200, lookup("null", "", ""))]);
        let service = MetamuseConfig {
            url,
            key: String::new(),
            ..Default::default()
        };
        let albums = ["Trust", "Hey What", "Ones and Sixes", "C'mon"].map(String::from);
        let who = Who::Named {
            name: "Low",
            albums: &albums,
        };
        let answer = artist(&service, who, Duration::from_secs(5), false).unwrap();
        assert_eq!(answer.mbid.as_deref(), Some("an-id"));
        let sent = &served.join().unwrap()[0];
        assert!(sent.contains(r#""name":"Low""#), "{sent}");
        assert!(
            sent.contains("Ones and Sixes") && !sent.contains("C'mon"),
            "{sent}"
        );
    }

    #[test]
    fn a_refresh_does_not_take_who_was_held_for_a_name() {
        // Longer than there is to wait, so the held match is all there is.
        let (url, served) = serve(vec![(200, lookup("60000", BIO, ""))]);
        let service = MetamuseConfig {
            url,
            key: String::new(),
            ..Default::default()
        };
        let who = Who::Named {
            name: "Low",
            albums: &[],
        };
        let answer = artist(&service, who, Duration::from_secs(5), true).unwrap();
        assert_eq!((answer.mbid, answer.artist), (None, None));
        served.join().unwrap();
    }

    #[test]
    fn who_an_artist_is_outlasts_a_failure_to_say_more() {
        let (url, _served) = serve(vec![(200, lookup("10", "", "")), (502, "{}".into())]);
        let service = MetamuseConfig {
            url,
            key: String::new(),
            ..Default::default()
        };
        let answer = artist(&service, Who::Id("x"), Duration::from_secs(20), false).unwrap();
        assert_eq!(answer.mbid.as_deref(), Some("an-id"));
        assert_eq!(answer.artist, None);
    }

    #[test]
    fn a_failure_does_not_say_where_metamuse_is() {
        let (url, _served) = serve(vec![(500, "{}".into())]);
        let address = url.trim_start_matches("http://").to_owned();
        for url in [url, "http://127.0.0.1:1".into()] {
            let service = MetamuseConfig {
                url,
                key: String::new(),
                ..Default::default()
            };
            let said = check(&service).unwrap_err().to_string();
            assert!(
                !said.contains(&address) && !said.contains("127.0.0.1"),
                "{said}"
            );
        }
    }

    #[test]
    fn a_key_from_the_environment_is_the_one_tried() {
        let key = |typed, held| wanted("host/", typed, held).map(|w| (w.url, w.key));
        let with = |key: &str| ("https://host".to_owned(), key.to_owned());
        assert_eq!(key("typed", None).unwrap(), with("typed"));
        assert_eq!(key("", Some("held")).unwrap(), with("held"));
        assert_eq!(key("held", Some("held")).unwrap(), with("held"));
        assert!(matches!(
            key("typed", Some("held")),
            Err(SetError::Environment)
        ));
    }

    #[test]
    fn a_check_tells_a_wrong_key_from_another_service() {
        let (url, _served) = serve(vec![
            (401, "{}".into()),
            (200, r#"{"data":{"__type":null}}"#.into()),
            (200, r#"{"data":{"__type":{"name":"ArtistLookup"}}}"#.into()),
        ]);
        let service = MetamuseConfig {
            url,
            key: "nope".into(),
            ..Default::default()
        };
        assert!(matches!(check(&service), Err(MetamuseError::Key)));
        assert!(matches!(check(&service), Err(MetamuseError::Refused(_))));
        assert!(check(&service).is_ok());
    }
}
