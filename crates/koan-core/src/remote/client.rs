use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

use serde::Deserialize;
use thiserror::Error;

use super::download::{self, DownloadError};

const API_VERSION: &str = "1.16.1";
const CLIENT_NAME: &str = "koan";
const PLAYBACK_REPORT_EXTENSION: &str = "playbackReport";
/// Marks a koan server's `getCoverArt` answer as its placeholder for a record
/// without art, which other Subsonic clients draw and koan's own replace.
pub const PLACEHOLDER_HEADER: &str = "x-koan-placeholder";
/// The images Navidrome answers `getCoverArt` with for a record that has no
/// art, by byte length and SHA-256: `album-placeholder.webp` (0.56 on, and
/// 0.54–0.55's), `artist-placeholder.webp`, and `placeholder.png` (0.50–0.53).
/// From 0.50 every release serves them unresized whatever `size` asks:
/// `GetOrPlaceholder` opens the file and returns it as is, and only playlist
/// art goes through the resizer. The length is checked first, so real art is
/// never hashed.
const NAVIDROME_PLACEHOLDERS: [(usize, [u8; 32]); 4] = [
    (
        69228,
        [
            0x27, 0x3a, 0x4d, 0xbd, 0x61, 0xdf, 0xbb, 0x0a, 0x12, 0xd5, 0xd8, 0xff, 0xe7, 0x80,
            0xeb, 0x7a, 0x3d, 0x4d, 0x00, 0x0b, 0xc9, 0x77, 0x1c, 0x54, 0x11, 0xcc, 0x70, 0xae,
            0x4d, 0xfa, 0x8a, 0x1f,
        ],
    ),
    (
        17464,
        [
            0xb5, 0x02, 0x97, 0x9c, 0x46, 0x4a, 0xb7, 0xa6, 0x1f, 0x79, 0xbf, 0xd8, 0x20, 0xe2,
            0x3b, 0x8d, 0xc3, 0xee, 0xb3, 0x60, 0x34, 0xb0, 0x72, 0x2f, 0x75, 0x88, 0x97, 0x2f,
            0xd9, 0xfa, 0x73, 0x92,
        ],
    ),
    (
        546,
        [
            0x52, 0x12, 0x59, 0xc6, 0x52, 0xaf, 0x6d, 0x43, 0xcb, 0x12, 0x48, 0x76, 0x10, 0x62,
            0x58, 0xd9, 0x3b, 0x6b, 0x6f, 0x7f, 0xbe, 0x7a, 0xd2, 0xc7, 0x3e, 0x83, 0x45, 0x87,
            0x5a, 0xfe, 0x4d, 0xcf,
        ],
    ),
    (
        300162,
        [
            0x6e, 0xe8, 0xf3, 0xc3, 0x79, 0x05, 0x0e, 0x52, 0xf8, 0xc5, 0xcd, 0xf7, 0xeb, 0x21,
            0x5f, 0x6d, 0x14, 0xc3, 0x8c, 0xc7, 0xc4, 0xd8, 0xc5, 0x90, 0x00, 0xd6, 0x19, 0xd7,
            0xa6, 0xa0, 0x78, 0x88,
        ],
    ),
];

/// Whether a `getCoverArt` answer is the server's stand-in for missing art
/// rather than the record's own: koan's header, Navidrome's placeholder bytes,
/// or `no-store` from a server that `navidrome` says is Navidrome, which from
/// 0.64 sends it on placeholders only. `no-store` from anything else says
/// nothing: a proxy may add it to every answer. `navidrome` is asked only for
/// an answer carrying `no-store`.
fn is_placeholder(
    headers: &reqwest::header::HeaderMap,
    body: &[u8],
    navidrome: impl FnOnce() -> bool,
) -> bool {
    use sha2::{Digest, Sha256};
    if headers.contains_key(PLACEHOLDER_HEADER) {
        return true;
    }
    let no_store = headers
        .get_all(reqwest::header::CACHE_CONTROL)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|d| d.trim().eq_ignore_ascii_case("no-store"));
    if no_store && navidrome() {
        return true;
    }
    NAVIDROME_PLACEHOLDERS
        .iter()
        .any(|(len, digest)| body.len() == *len && Sha256::digest(body).as_slice() == digest)
}

#[derive(Debug, Error)]
pub enum SubsonicError {
    #[error("http error: {0}")]
    Http(reqwest::Error),
    #[error("api error: {code} — {message}")]
    Api { code: i32, message: String },
    #[error("unexpected response format")]
    BadResponse,
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("download error: {0}")]
    Download(#[from] DownloadError),
    #[error("entropy source unavailable: {0}")]
    Entropy(#[from] getrandom::Error),
    /// Every cover slot stayed taken for as long as a fetch waits for one.
    #[error("too many cover fetches in flight")]
    Busy,
    /// The server could not answer now (a 5xx, or 429): says nothing of
    /// what it holds, and is worth asking again.
    #[error("the server could not answer ({0})")]
    Unavailable(u16),
}

/// The error of koan's own that says a server's metamuse is still looking.
pub const STILL_LOOKING: i32 = 46;

/// Has a server look an artist or album up again.
const REFRESH: (&str, &str) = ("refresh", "true");

/// `params`, without the `REFRESH` they end in unless `refresh`.
fn refreshing<'a>(params: &'a [(&'a str, &'a str)], refresh: bool) -> &'a [(&'a str, &'a str)] {
    match params {
        [params @ .., REFRESH] if !refresh => params,
        params => params,
    }
}

/// What a `getCoverArt` answer says before its body is read. An error
/// document, or a refusal such as a 404, is the server saying it has no art
/// (`BadResponse`); a 5xx or 429 is the server unable to say now
/// (`Unavailable`), which a caller asks again rather than remembering.
fn cover_answer(
    status: reqwest::StatusCode,
    headers: &reqwest::header::HeaderMap,
) -> Result<(), SubsonicError> {
    if status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err(SubsonicError::Unavailable(status.as_u16()));
    }
    let is_document = headers
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.contains("json") || ct.contains("xml"));
    if is_document || !status.is_success() {
        return Err(SubsonicError::BadResponse);
    }
    Ok(())
}

/// With the URL cut to its origin: every request is signed with the
/// account's credentials in its query, and the error's message would carry
/// them to wherever it is shown or logged. The origin stays, so a server
/// out of reach can be named.
impl From<reqwest::Error> for SubsonicError {
    fn from(e: reqwest::Error) -> Self {
        let origin = e.url().and_then(|u| {
            let mut origin = u.clone();
            origin.set_query(None);
            origin.set_fragment(None);
            origin.set_path("");
            origin.set_username("").ok()?;
            origin.set_password(None).ok()?;
            Some(origin)
        });
        let e = e.without_url();
        Self::Http(match origin {
            Some(origin) => e.with_url(origin),
            None => e,
        })
    }
}

/// A Subsonic server and the credentials that sign requests to it.
///
/// Kept separate from `SubsonicClient` because constructing that builds two
/// blocking `reqwest` clients, each carrying its own runtime — doing so from
/// inside a tokio runtime panics. A caller that only needs a signed URL, such
/// as koan's own Subsonic proxy, holds this instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubsonicAuth {
    pub base_url: String,
    /// Who the credential signs in as. Not sent with an API key, which names
    /// its account itself, but still what the account is known by locally.
    pub username: String,
    pub credential: Credential,
}

/// What signs each request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Credential {
    Password(String),
    /// OpenSubsonic's `apiKeyAuthentication`. What redeeming a koan invite
    /// gives.
    ApiKey(String),
}

impl SubsonicAuth {
    pub fn new(base_url: &str, username: &str, password: &str) -> Self {
        Self::with(
            base_url,
            username,
            Credential::Password(password.to_string()),
        )
    }

    pub fn with(base_url: &str, username: &str, credential: Credential) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            username: username.to_string(),
            credential,
        }
    }

    /// Build auth query params: `apiKey`, or u then p (HTTPS) or t and s; then
    /// v, c, f.
    ///
    /// Over HTTPS a password goes as `p=enc:<hex>`: a koan server checks
    /// accounts against an argon2 hash, which token auth cannot be checked
    /// against. Over plain HTTP that would expose the password, so the salted
    /// token is sent instead, as every Subsonic server accepts.
    fn params(&self) -> Result<HashMap<String, String>, SubsonicError> {
        let mut params = HashMap::new();
        match &self.credential {
            Credential::ApiKey(key) => {
                params.insert("apiKey".into(), key.clone());
            }
            Credential::Password(password) => {
                params.insert("u".into(), self.username.clone());
                if self.base_url.starts_with("https://") {
                    let hex: String = password.bytes().map(|b| format!("{b:02x}")).collect();
                    params.insert("p".into(), format!("enc:{hex}"));
                } else {
                    let salt = random_salt()?;
                    let token = format!("{:x}", md5::compute(format!("{password}{salt}")));
                    params.insert("t".into(), token);
                    params.insert("s".into(), salt);
                }
            }
        }
        params.insert("v".into(), API_VERSION.into());
        params.insert("c".into(), CLIENT_NAME.into());
        params.insert("f".into(), "json".into());
        Ok(params)
    }

    /// The auth params as a query string. Every value is URL-safe as built:
    /// API keys are base64url.
    pub fn query(&self) -> Result<String, SubsonicError> {
        Ok(self
            .params()?
            .iter()
            .map(|(k, v)| format!("{}={}", k, v))
            .collect::<Vec<_>>()
            .join("&"))
    }

    /// Build the streaming URL for a track (doesn't make a request).
    pub fn stream_url(&self, track_id: &str) -> Result<String, SubsonicError> {
        Ok(format!(
            "{}/rest/stream?id={}&{}",
            self.base_url,
            track_id,
            self.query()?
        ))
    }
}

/// Subsonic/Navidrome API client.
///
/// Holds two HTTP clients with different timeout semantics: `http` bounds a
/// whole JSON request, which is right for small API responses read in one go;
/// `downloader` bounds only connect and per-read stalls, so a large track on a
/// slow link is never cut off for taking too long overall. Both are replaced
/// when the network changes (`renew`): their pooled connections and resolved
/// addresses belong to the network they were made on.
pub struct SubsonicClient {
    auth: SubsonicAuth,
    connections: parking_lot::RwLock<Connections>,
    /// Whether the server is answering downloads, as the last of them found.
    outage: download::Outage,
    /// Whether the server offers `reportPlayback`, once it has said.
    playback_report: OnceLock<bool>,
}

/// What a playback report says the player is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackReportState {
    Playing,
    Paused,
    Stopped,
}

impl PlaybackReportState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Playing => "playing",
            Self::Paused => "paused",
            Self::Stopped => "stopped",
        }
    }
}

struct Connections {
    http: reqwest::blocking::Client,
    downloader: reqwest::blocking::Client,
    /// For requests a caller may cancel by dropping them.
    cancellable: reqwest::Client,
}

impl Connections {
    fn new() -> Self {
        Self {
            http: download::api_client().unwrap_or_else(|e| {
                log::warn!("falling back to default HTTP client: {}", e);
                reqwest::blocking::Client::new()
            }),
            downloader: download::download_client().unwrap_or_else(|e| {
                log::warn!("falling back to default download client: {}", e);
                reqwest::blocking::Client::new()
            }),
            cancellable: download::async_api_client().unwrap_or_else(|e| {
                log::warn!("falling back to default async HTTP client: {}", e);
                reqwest::Client::new()
            }),
        }
    }
}

/// The sizes covers are asked for and served at, square, in pixels. Every
/// client rounds what it draws up to one of these (`cover_bucket`) and the
/// server makes and keeps exactly these, so a cover read from a server's
/// disk once serves every app, and the server can make them ahead.
pub const COVER_SIZES: [u32; 4] = [150, 300, 600, 1200];

/// The smallest of `COVER_SIZES` at least `size`, or the largest.
pub fn cover_bucket(size: u32) -> u32 {
    COVER_SIZES
        .into_iter()
        .find(|s| *s >= size)
        .unwrap_or(COVER_SIZES[COVER_SIZES.len() - 1])
}

/// How many `getCoverArt` requests run at once, across every server, unless
/// the app sets otherwise. A flick through a remote album grid asks for every
/// tile it passes; past this the rest wait their turn. The phone apps keep
/// the default; the desktop app bounds its own fetches by what is on screen
/// and raises this to its ceiling (`set_cover_fetch_limit`).
const COVER_FETCHES: usize = 8;

static COVER_LIMIT: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(COVER_FETCHES);

/// How many cover requests may run at once from now on, at least one.
pub fn set_cover_fetch_limit(limit: usize) {
    COVER_LIMIT.store(limit.max(1), std::sync::atomic::Ordering::Relaxed);
}

/// How long a cover fetch waits for a slot before giving up. A fast scroll
/// queues fetches for tiles already gone, and a caller cancelling does not
/// stop a blocking one; giving up frees the thread, and the tiles still on
/// screen ask again, since a failed fetch is not remembered as no art.
const COVER_WAIT: std::time::Duration = std::time::Duration::from_millis(1500);

/// A slot among [`COVER_FETCHES`], given back when dropped. A page's fetches
/// are counted against the limit among themselves and never wait for
/// background work (the preload). Background work takes a slot only while no
/// page's cover is in flight, and its slots together stay under the limit.
struct CoverSlots {
    kind: Slot,
}

/// Whose a cover slot is.
#[derive(Clone, Copy)]
enum Slot {
    /// A page's blocking fetch, under the limit.
    Page,
    /// Work nobody is waiting on.
    Background,
    /// A page's cancellable fetch, bounded by its caller.
    Cancellable,
}

/// How long a bulk answer stops reading, between frames, while a page's
/// covers are in flight: long enough for a page's fetches to finish, short
/// of the downloads' client giving up on a stalled read.
const PAGE_PAUSE: std::time::Duration = std::time::Duration::from_secs(5);

/// The cover requests in flight: every one, the background ones among them,
/// which a page's fetch never waits for, and the cancellable ones, which
/// their caller bounds and which count against no limit.
struct Flight {
    all: usize,
    background: usize,
    cancellable: usize,
}

impl Flight {
    /// A page's requests, which background work waits for.
    fn foreground(&self) -> usize {
        self.all - self.background
    }

    /// A page's requests counted against the cover limit.
    fn limited(&self) -> usize {
        self.foreground() - self.cancellable
    }
}

static COVERS_IN_FLIGHT: parking_lot::Mutex<Flight> = parking_lot::Mutex::new(Flight {
    all: 0,
    background: 0,
    cancellable: 0,
});
static COVER_FREED: parking_lot::Condvar = parking_lot::Condvar::new();

impl CoverSlots {
    fn take() -> Result<Self, SubsonicError> {
        let deadline = std::time::Instant::now() + COVER_WAIT;
        let mut busy = COVERS_IN_FLIGHT.lock();
        let limit = || COVER_LIMIT.load(std::sync::atomic::Ordering::Relaxed);
        while busy.limited() >= limit() {
            if COVER_FREED.wait_until(&mut busy, deadline).timed_out() && busy.limited() >= limit()
            {
                return Err(SubsonicError::Busy);
            }
        }
        busy.all += 1;
        Ok(Self { kind: Slot::Page })
    }

    /// A background fetch's slot: once no page's cover is in flight and the
    /// background slots have room. `Busy` as soon as `go_on` says the work
    /// should stop, which it is asked each time a slot frees and each time
    /// what it reads changes (`wake_cover_waiters`).
    fn take_background(go_on: &dyn Fn() -> bool) -> Result<Self, SubsonicError> {
        let mut busy = COVERS_IN_FLIGHT.lock();
        let limit = || COVER_LIMIT.load(std::sync::atomic::Ordering::Relaxed);
        loop {
            if !go_on() {
                return Err(SubsonicError::Busy);
            }
            if busy.foreground() == 0 && busy.background < limit() {
                break;
            }
            COVER_FREED.wait(&mut busy);
        }
        busy.all += 1;
        busy.background += 1;
        Ok(Self {
            kind: Slot::Background,
        })
    }
}

/// Waits while a page's cover is in flight, up to `most`, for as long as
/// `go_on` holds: what a background stream does between frames, so a page's
/// covers have the connection to themselves.
fn give_way_to_pages(most: std::time::Duration, go_on: &dyn Fn() -> bool) {
    let deadline = std::time::Instant::now() + most;
    let mut busy = COVERS_IN_FLIGHT.lock();
    while busy.foreground() > 0 && go_on() {
        if COVER_FREED.wait_until(&mut busy, deadline).timed_out() {
            break;
        }
    }
}

/// Something background cover work asks before going on changed (the
/// preload stopped, the app went quiet, the network became constrained, the
/// configuration was written): every waiter looks again. Taken under the
/// lock, so a waiter between its check and its wait still hears it.
pub fn wake_cover_waiters() {
    drop(COVERS_IN_FLIGHT.lock());
    COVER_FREED.notify_all();
}

impl Drop for CoverSlots {
    fn drop(&mut self) {
        let mut busy = COVERS_IN_FLIGHT.lock();
        busy.all -= 1;
        match self.kind {
            Slot::Page => {}
            Slot::Background => busy.background -= 1,
            Slot::Cancellable => busy.cancellable -= 1,
        }
        drop(busy);
        // Every waiter: one taking a slot, and background work waiting for
        // no page's cover to be in flight.
        COVER_FREED.notify_all();
    }
}

/// A cover request the caller bounds itself, counted in flight so background
/// fetches wait for it, never refused and never counted against the limit a
/// blocking page fetch waits under.
struct CoverInFlight;

impl CoverInFlight {
    fn enter() -> CoverSlots {
        let mut busy = COVERS_IN_FLIGHT.lock();
        busy.all += 1;
        busy.cancellable += 1;
        CoverSlots {
            kind: Slot::Cancellable,
        }
    }
}

impl SubsonicClient {
    pub fn new(base_url: &str, username: &str, password: &str) -> Self {
        Self::from_auth(SubsonicAuth::new(base_url, username, password))
    }

    pub fn from_auth(auth: SubsonicAuth) -> Self {
        Self {
            auth,
            connections: parking_lot::RwLock::new(Connections::new()),
            outage: download::Outage::default(),
            playback_report: OnceLock::new(),
        }
    }

    /// Whether downloads from this server are waiting out an outage.
    pub fn outage(&self) -> &download::Outage {
        &self.outage
    }

    /// The network changed: start over with no pooled connections or cached
    /// addresses, and try the server now if it was not answering. A request
    /// already under way finishes on the connection it has.
    pub fn renew(&self) {
        // Built and dropped outside the lock: each blocking client starts, and
        // stops, a runtime of its own.
        let fresh = Connections::new();
        let stale = std::mem::replace(&mut *self.connections.write(), fresh);
        drop(stale);
        self.outage.retry_now();
    }

    fn http(&self) -> reqwest::blocking::Client {
        self.connections.read().http.clone()
    }

    fn downloader(&self) -> reqwest::blocking::Client {
        self.connections.read().downloader.clone()
    }

    fn auth_params(&self) -> Result<HashMap<String, String>, SubsonicError> {
        self.auth.params()
    }

    /// Make a GET request to a Subsonic API endpoint.
    fn get(&self, endpoint: &str) -> Result<SubsonicResponse, SubsonicError> {
        self.get_with_params(endpoint, &[])
    }

    fn get_with_params(
        &self,
        endpoint: &str,
        extra: &[(&str, &str)],
    ) -> Result<SubsonicResponse, SubsonicError> {
        let url = format!("{}/rest/{}", self.auth.base_url, endpoint);
        let mut params = self.auth_params()?;
        for (k, v) in extra {
            params.insert((*k).to_string(), (*v).to_string());
        }

        let resp: SubsonicResponseWrapper = self.http().get(&url).query(&params).send()?.json()?;
        resp.subsonic_response.ok()
    }

    /// As `get_with_params`, sent as a form POST (OpenSubsonic `formPost`): for
    /// endpoints that change something and take only POST, and for anything
    /// that must not sit in a URL.
    fn post_with_params(
        &self,
        endpoint: &str,
        extra: &[(&str, &str)],
    ) -> Result<SubsonicResponse, SubsonicError> {
        let url = format!("{}/rest/{}", self.auth.base_url, endpoint);
        let mut params = self.auth_params()?;
        for (k, v) in extra {
            params.insert((*k).to_string(), (*v).to_string());
        }
        let resp: SubsonicResponseWrapper = self.http().post(&url).form(&params).send()?.json()?;
        resp.subsonic_response.ok()
    }

    /// As `get_with_params`, for a parameter given more than once: Subsonic
    /// batches by repeating `id` and `time`.
    fn get_with_pairs(
        &self,
        endpoint: &str,
        pairs: &[(&str, String)],
    ) -> Result<SubsonicResponse, SubsonicError> {
        let url = format!("{}/rest/{}", self.auth.base_url, endpoint);
        let params = self.auth_params()?;
        let resp: SubsonicResponseWrapper = self
            .http()
            .get(&url)
            .query(&params)
            .query(pairs)
            .send()?
            .json()?;
        resp.subsonic_response.ok()
    }

    /// Detect a Subsonic error returned from an endpoint that should have sent
    /// binary data.
    ///
    /// Subsonic signals failure with HTTP 200 and a JSON or XML error body, so
    /// checking the status code proves nothing here — without this, an error
    /// response gets written to disk as if it were audio.
    fn reject_error_body(resp: &reqwest::blocking::Response) -> Result<(), SubsonicError> {
        cover_answer(resp.status(), resp.headers())
    }

    /// Fetch cover art bytes for a song or album ID.
    ///
    /// Returns the raw image rather than a parsed response — `getCoverArt`
    /// answers with image data, not JSON, so it can't go through `get()`.
    /// `size` requests a square thumbnail, rounded up to one of
    /// `COVER_SIZES`; omit it for the original. Empty
    /// when the record has no art: the server's placeholder is not passed on
    /// (see `is_placeholder`), so the caller draws its own.
    pub fn get_cover_art(&self, id: &str, size: Option<u32>) -> Result<Vec<u8>, SubsonicError> {
        let _slot = CoverSlots::take()?;
        self.cover_blocking(id, size)
    }

    /// `get_cover_art` for work nobody is waiting on (the preload): it waits
    /// for no page's cover to be in flight and for a background slot, then
    /// counts as background, so several run at once without waiting for
    /// each other, and a page's covers never wait for them. `Busy` when
    /// `go_on` stops the wait.
    pub fn get_cover_art_background(
        &self,
        id: &str,
        size: Option<u32>,
        go_on: &dyn Fn() -> bool,
    ) -> Result<Vec<u8>, SubsonicError> {
        let _slot = CoverSlots::take_background(go_on)?;
        self.cover_blocking(id, size)
    }

    /// Many records' covers at `size` in one `koanCovers` request, each
    /// handed to `each` as its frame arrives, in the order asked. `each`
    /// answers whether to read on: `false` stops there and drops the rest of
    /// the answer unread. Only for a
    /// server that offers the extension. Ids past `covers::BULK_MAX` are an
    /// error on the server's side; the caller asks in chunks. Background
    /// work: it takes a background slot as `get_cover_art_background` does,
    /// and stops reading between frames while a page's covers are in
    /// flight. `go_on` ends either wait.
    pub fn get_covers(
        &self,
        ids: &[String],
        size: u32,
        go_on: &dyn Fn() -> bool,
        each: &mut dyn FnMut(String, crate::remote::covers::BulkCover<Vec<u8>>) -> bool,
    ) -> Result<(), SubsonicError> {
        let _slot = CoverSlots::take_background(go_on)?;
        let url = format!("{}/rest/koanCovers", self.base_url());
        let mut form: Vec<(String, String)> = self.auth_params()?.into_iter().collect();
        form.push(("size".into(), cover_bucket(size).to_string()));
        form.extend(ids.iter().map(|id| ("id".into(), id.clone())));
        // The downloads' client: it gives up on a stall, not on a whole
        // answer that takes a while, which two hundred covers over a phone's
        // connection may.
        let mut resp = self.downloader().post(&url).form(&form).send()?;
        let status = resp.status();
        if status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(SubsonicError::Unavailable(status.as_u16()));
        }
        let streamed = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with(crate::remote::covers::BULK_TYPE));
        if !streamed {
            // A refusal is Subsonic's own document.
            let wrapper: SubsonicResponseWrapper = resp.json()?;
            return Err(wrapper
                .subsonic_response
                .error
                .map(|e| SubsonicError::Api {
                    code: e.code,
                    message: e.message,
                })
                .unwrap_or(SubsonicError::BadResponse));
        }
        while let Some((id, cover)) = crate::remote::covers::read_frame(&mut resp)? {
            if !each(id, cover) {
                break;
            }
            give_way_to_pages(PAGE_PAUSE, go_on);
        }
        Ok(())
    }

    fn cover_blocking(&self, id: &str, size: Option<u32>) -> Result<Vec<u8>, SubsonicError> {
        let url = format!("{}/rest/getCoverArt", self.base_url());
        let mut params = self.auth_params()?;
        params.insert("id".into(), id.to_string());
        if let Some(px) = size {
            params.insert("size".into(), cover_bucket(px).to_string());
        }
        let resp = self.http().get(&url).query(&params).send()?;
        Self::reject_error_body(&resp)?;
        let headers = resp.headers().clone();
        let body = resp.bytes()?;
        // This client's own server, as last probed: no config read, no
        // request.
        let navidrome = || {
            crate::remote::profile::probed(self.auth())
                .and_then(|p| p.kind)
                .is_some_and(|kind| kind.eq_ignore_ascii_case("navidrome"))
        };
        if is_placeholder(&headers, &body, navidrome) {
            return Ok(Vec::new());
        }
        Ok(body.to_vec())
    }

    /// `get_cover_art`, awaited: dropping the future cancels the request on
    /// its connection (over HTTP/2, the stream alone), so a cover scrolled out
    /// of view stops costing the server anything more. Not counted against
    /// `CoverSlots`: the caller bounds its own requests. Run it on a Tokio
    /// runtime.
    pub async fn get_cover_art_cancellable(
        &self,
        id: &str,
        size: Option<u32>,
    ) -> Result<Vec<u8>, SubsonicError> {
        let url = format!("{}/rest/getCoverArt", self.base_url());
        let mut params = self.auth_params()?;
        params.insert("id".into(), id.to_string());
        if let Some(px) = size {
            params.insert("size".into(), cover_bucket(px).to_string());
        }
        let client = self.connections.read().cancellable.clone();
        // Dropped with the future, so a cancelled request leaves the count.
        let _in_flight = CoverInFlight::enter();
        let resp = client.get(&url).query(&params).send().await?;
        cover_answer(resp.status(), resp.headers())?;
        let headers = resp.headers().clone();
        let body = resp.bytes().await?;
        let navidrome = || {
            crate::remote::profile::probed(self.auth())
                .and_then(|p| p.kind)
                .is_some_and(|kind| kind.eq_ignore_ascii_case("navidrome"))
        };
        if is_placeholder(&headers, &body, navidrome) {
            return Ok(Vec::new());
        }
        Ok(body.to_vec())
    }

    /// Ping the server — verify connection and credentials.
    pub fn ping(&self) -> Result<(), SubsonicError> {
        self.get("ping")?;
        Ok(())
    }

    /// Which server this is, by its OpenSubsonic `type`. One round trip.
    pub fn server_type(&self) -> Result<Option<String>, SubsonicError> {
        Ok(self.get("ping")?.server_type)
    }

    /// What this server says it is and which OpenSubsonic extensions it
    /// offers: `ping`, then `getOpenSubsonicExtensions` when it speaks
    /// OpenSubsonic. A server that does not has no extensions to list. A list
    /// that could not be read is marked so, and what `ping` said stands.
    pub fn profile(&self) -> Result<crate::remote::profile::ServerProfile, SubsonicError> {
        let ping = self.get("ping")?;
        let extensions = if ping.open_subsonic {
            self.extensions()
                .inspect_err(|e| log::info!("the server's extensions could not be read: {e}"))
                .ok()
        } else {
            Some(Vec::new())
        };
        Ok(crate::remote::profile::ServerProfile {
            kind: ping.server_type,
            version: ping.server_version,
            open_subsonic: ping.open_subsonic,
            extensions_unread: extensions.is_none(),
            extensions: extensions.unwrap_or_default(),
            url: ping.server_url,
        })
    }

    /// The extensions the server lists: none, from one that answers with no
    /// list. An error only where it could not answer now.
    pub(crate) fn extensions(&self) -> Result<Vec<(String, Vec<i64>)>, SubsonicError> {
        let url = format!("{}/rest/getOpenSubsonicExtensions", self.auth.base_url);
        let resp = self.http().get(&url).query(&self.auth_params()?).send()?;
        let status = resp.status();
        let unavailable =
            status.is_server_error() && status != reqwest::StatusCode::NOT_IMPLEMENTED;
        if unavailable || status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(SubsonicError::Unavailable(status.as_u16()));
        }
        Ok(
            serde_json::from_slice::<SubsonicResponseWrapper>(&resp.bytes()?)
                .ok()
                .and_then(|r| r.subsonic_response.ok().ok())
                .and_then(|r| r.open_subsonic_extensions)
                .unwrap_or_default()
                .into_iter()
                .map(|e| (e.name, e.versions))
                .collect(),
        )
    }

    /// Get all artists (indexed).
    pub fn get_artists(&self) -> Result<Vec<SubsonicArtist>, SubsonicError> {
        let resp = self.get("getArtists")?;
        let artists_data = resp.artists.ok_or(SubsonicError::BadResponse)?;
        let mut all = Vec::new();
        for index in artists_data.index {
            all.extend(index.artist);
        }
        Ok(all)
    }

    /// Get an album by ID, including its tracks.
    pub fn get_album(&self, id: &str) -> Result<SubsonicAlbumFull, SubsonicError> {
        let resp = self.get_with_params("getAlbum", &[("id", id)])?;
        resp.album.ok_or(SubsonicError::BadResponse)
    }

    /// Get a paginated list of albums.
    pub fn get_album_list(
        &self,
        list_type: &str,
        size: u32,
        offset: u32,
    ) -> Result<Vec<SubsonicAlbum>, SubsonicError> {
        let size_str = size.to_string();
        let offset_str = offset.to_string();
        let resp = self.get_with_params(
            "getAlbumList2",
            &[
                ("type", list_type),
                ("size", &size_str),
                ("offset", &offset_str),
            ],
        )?;
        Ok(resp.album_list2.map(|al| al.album).unwrap_or_default())
    }

    /// Build the streaming URL for a track (doesn't make a request).
    pub fn stream_url(&self, track_id: &str) -> Result<String, SubsonicError> {
        self.auth.stream_url(track_id)
    }

    /// Stream URL without auth params — safe for database storage.
    pub fn stream_url_template(&self, track_id: &str) -> String {
        format!("{}/rest/stream?id={}", self.auth.base_url, track_id)
    }

    /// Download a track to a local path.
    pub fn download(&self, track_id: &str, dest: &Path) -> Result<(), SubsonicError> {
        self.fetch_to_file("download", track_id, dest, None, |_, _| {})
    }

    /// Download a track with progress reporting.
    ///
    /// The callback receives `(bytes_downloaded, total_bytes)`; total is 0 when
    /// the server sends no Content-Length, and the count restarts from zero if
    /// an attempt is retried. `dest` only appears once the file is complete.
    ///
    /// A server that is not answering is waited out, however long that takes,
    /// until `cancelled` says the track is no longer wanted.
    pub fn download_with_progress(
        &self,
        track_id: &str,
        dest: &Path,
        cancelled: &dyn Fn() -> bool,
        on_progress: impl Fn(u64, u64),
    ) -> Result<(), SubsonicError> {
        let patience = download::Patience {
            outage: &self.outage,
            cancelled,
        };
        self.fetch_to_file("download", track_id, dest, Some(patience), on_progress)
    }

    /// Fetch a track through `/rest/stream` instead of `/rest/download`.
    ///
    /// `download` returns the untranscoded original and is what library sync
    /// wants from Navidrome. koan's own server implements only `stream`, so
    /// that is how the remote bridge pulls audio from a `koan serve` instance.
    pub fn stream_to_file(
        &self,
        track_id: &str,
        dest: &Path,
        on_progress: impl Fn(u64, u64),
    ) -> Result<(), SubsonicError> {
        self.fetch_to_file("stream", track_id, dest, None, on_progress)
    }

    fn fetch_to_file(
        &self,
        endpoint: &str,
        track_id: &str,
        dest: &Path,
        patience: Option<download::Patience<'_>>,
        on_progress: impl Fn(u64, u64),
    ) -> Result<(), SubsonicError> {
        let url = format!("{}/rest/{}", self.auth.base_url, endpoint);
        download::download_with_retries(
            dest,
            download::DEFAULT_ATTEMPTS,
            patience,
            || {
                // Fresh auth params per attempt — the salt must not be replayed.
                let mut params = self
                    .auth_params()
                    .map_err(|e| download::DownloadError::Request(e.to_string()))?;
                params.insert("id".into(), track_id.to_string());
                Ok(self.downloader().get(&url).query(&params))
            },
            on_progress,
        )?;
        Ok(())
    }

    /// One page of every song on the server, `size` from `offset`.
    ///
    /// An empty `search3` query lists the whole library on OpenSubsonic
    /// servers (Navidrome, koan). Older servers answer it with nothing or an
    /// error, which is the caller's cue to walk albums one at a time instead.
    pub fn all_songs_page(
        &self,
        size: u32,
        offset: u32,
    ) -> Result<Vec<SubsonicSong>, SubsonicError> {
        let size = size.to_string();
        let offset = offset.to_string();
        let resp = self.get_with_params(
            "search3",
            &[
                ("query", ""),
                ("artistCount", "0"),
                ("albumCount", "0"),
                ("songCount", &size),
                ("songOffset", &offset),
            ],
        )?;
        Ok(resp.search_result3.map(|r| r.song).unwrap_or_default())
    }

    /// How many songs the server says it has, from `getScanStatus`. `None`
    /// where the server does not count.
    pub fn song_count(&self) -> Result<Option<u64>, SubsonicError> {
        let resp = self.get("getScanStatus")?;
        Ok(resp.scan_status.and_then(|s| s.count))
    }

    /// When the server's library last changed, in milliseconds, as
    /// `getIndexes` reports it. Asked `since` the version last seen, so a
    /// library that has not moved answers with the timestamp alone. `None`
    /// where the server gives none.
    pub fn library_modified(&self, since: Option<i64>) -> Result<Option<i64>, SubsonicError> {
        let since = since.map(|v| v.to_string());
        let params: Vec<(&str, &str)> = since
            .as_deref()
            .map(|v| vec![("ifModifiedSince", v)])
            .unwrap_or_default();
        let resp = self.get_with_params("getIndexes", &params)?;
        Ok(resp.indexes.and_then(|i| i.last_modified))
    }

    /// What changed in a koan server's library after `since`, a version an
    /// earlier answer gave; without one, only the version it is at now.
    pub fn koan_changes(&self, since: Option<&str>) -> Result<KoanChanges, SubsonicError> {
        let params: Vec<(&str, &str)> = since.map(|v| ("since", v)).into_iter().collect();
        self.get_with_params("koanChanges", &params)?
            .koan_changes
            .ok_or(SubsonicError::BadResponse)
    }

    /// Search for tracks/albums/artists.
    pub fn search(&self, query: &str) -> Result<SubsonicSearchResult, SubsonicError> {
        let resp = self.get_with_params("search3", &[("query", query)])?;
        Ok(resp.search_result3.unwrap_or_default())
    }

    /// Scrobble a play that counts, dated to `heard_at_ms` (ms since the
    /// epoch the listen began).
    pub fn scrobble(&self, track_id: &str, heard_at_ms: u64) -> Result<(), SubsonicError> {
        let at = heard_at_ms.to_string();
        self.get_with_params(
            "scrobble",
            &[("id", track_id), ("submission", "true"), ("time", &at)],
        )?;
        Ok(())
    }

    /// Scrobble several plays in one request, `(track id, started at ms)`.
    pub fn scrobble_many(&self, plays: &[(&str, i64)]) -> Result<(), SubsonicError> {
        let mut pairs = vec![("submission", "true".to_owned())];
        for (id, at) in plays {
            pairs.push(("id", (*id).to_owned()));
            pairs.push(("time", at.to_string()));
        }
        self.get_with_pairs("scrobble", &pairs)?;
        Ok(())
    }

    /// Tell the server where playback of a track stands, so its Now Playing
    /// follows pauses, seeks and stops.
    ///
    /// Uses OpenSubsonic's `reportPlayback` where the server offers it, always
    /// with `ignoreScrobble`: koan decides what counts as a play and scrobbles
    /// it itself. Elsewhere only `playing` can be said, as a now-playing
    /// `scrobble` from `position` (seconds, as Navidrome reads it); a pause or
    /// a stop has no equivalent there and is not sent.
    pub fn report_playback(
        &self,
        track_id: &str,
        state: PlaybackReportState,
        position_ms: u64,
    ) -> Result<(), SubsonicError> {
        if self.supports_playback_report() {
            let position = position_ms.to_string();
            self.get_with_params(
                "reportPlayback",
                &[
                    ("mediaId", track_id),
                    ("mediaType", "song"),
                    ("positionMs", &position),
                    ("state", state.as_str()),
                    ("ignoreScrobble", "true"),
                ],
            )?;
            return Ok(());
        }
        if state == PlaybackReportState::Playing {
            let position = (position_ms / 1000).to_string();
            self.get_with_params(
                "scrobble",
                &[
                    ("id", track_id),
                    ("submission", "false"),
                    ("position", &position),
                ],
            )?;
        }
        Ok(())
    }

    /// Whether the server advertises the `playbackReport` extension. Asked
    /// once per client; any answer, including an error, is kept. Only a
    /// failure to reach the server at all is asked again next time.
    fn supports_playback_report(&self) -> bool {
        if let Some(&known) = self.playback_report.get() {
            return known;
        }
        let supported = match self.get("getOpenSubsonicExtensions") {
            Ok(resp) => resp.has_extension(PLAYBACK_REPORT_EXTENSION),
            Err(SubsonicError::Http(e)) if e.is_connect() || e.is_timeout() => return false,
            Err(_) => false,
        };
        *self.playback_report.get_or_init(|| supported)
    }

    /// Star (favourite) a track on the server.
    pub fn star(&self, track_id: &str) -> Result<(), SubsonicError> {
        self.get_with_params("star", &[("id", track_id)])?;
        Ok(())
    }

    /// Unstar (unfavourite) a track on the server.
    pub fn unstar(&self, track_id: &str) -> Result<(), SubsonicError> {
        self.get_with_params("unstar", &[("id", track_id)])?;
        Ok(())
    }

    /// Everything the server has starred: songs, albums and artists.
    ///
    /// Subsonic returns all three from one call, so asking for songs alone
    /// leaves a starred album invisible to us for no saving.
    pub fn get_starred_all(&self) -> Result<SubsonicStarred, SubsonicError> {
        let resp = self.get("getStarred2")?;
        Ok(resp.starred2.unwrap_or_default())
    }

    /// Star an album. Subsonic keys this off a different parameter to a song —
    /// `id` would be read as a track and silently star nothing.
    pub fn star_album(&self, album_id: &str) -> Result<(), SubsonicError> {
        self.get_with_params("star", &[("albumId", album_id)])?;
        Ok(())
    }

    pub fn unstar_album(&self, album_id: &str) -> Result<(), SubsonicError> {
        self.get_with_params("unstar", &[("albumId", album_id)])?;
        Ok(())
    }

    pub fn star_artist(&self, artist_id: &str) -> Result<(), SubsonicError> {
        self.get_with_params("star", &[("artistId", artist_id)])?;
        Ok(())
    }

    pub fn unstar_artist(&self, artist_id: &str) -> Result<(), SubsonicError> {
        self.get_with_params("unstar", &[("artistId", artist_id)])?;
        Ok(())
    }

    /// Create a sharing link for one or more resources (songs, albums, etc).
    /// Returns the created share including its ID which forms the public URL.
    pub fn create_share(
        &self,
        ids: &[&str],
        description: Option<&str>,
    ) -> Result<SubsonicShare, SubsonicError> {
        let url = format!("{}/rest/createShare", self.auth.base_url);
        let mut params = self.auth_params()?;
        if let Some(desc) = description {
            params.insert("description".into(), desc.to_string());
        }

        // Subsonic API takes `id` as a repeated param for multiple resources.
        let mut query: Vec<(String, String)> = params.into_iter().collect();
        for id in ids {
            query.push(("id".into(), (*id).to_string()));
        }

        let resp: SubsonicResponseWrapper = self.http().get(&url).query(&query).send()?.json()?;

        let inner = resp.subsonic_response;
        if inner.status != "ok" {
            if let Some(err) = inner.error {
                return Err(SubsonicError::Api {
                    code: err.code,
                    message: err.message,
                });
            }
            return Err(SubsonicError::BadResponse);
        }

        inner
            .shares
            .and_then(|s| s.share.into_iter().next())
            .ok_or(SubsonicError::BadResponse)
    }

    // --- Playlists ---------------------------------------------------------

    /// Every playlist the server will show this user, without their contents.
    pub fn get_playlists(&self) -> Result<Vec<SubsonicPlaylist>, SubsonicError> {
        let resp = self.get("getPlaylists")?;
        Ok(resp.playlists.map(|p| p.playlist).unwrap_or_default())
    }

    /// One playlist, with its songs in order.
    pub fn get_playlist(&self, id: &str) -> Result<SubsonicPlaylistFull, SubsonicError> {
        let resp = self.get_with_params("getPlaylist", &[("id", id)])?;
        resp.playlist.ok_or(SubsonicError::BadResponse)
    }

    /// Create a playlist, or replace an existing one's contents wholesale.
    ///
    /// `createPlaylist` is the only Subsonic call that can set a playlist's
    /// order: `updatePlaylist` appends and removes by index, which cannot
    /// express a reorder. Passing `playlist_id` turns this into "these songs,
    /// in this order, from now on", which is exactly what koan has after any
    /// edit — so every push takes this path and there is one way for the two
    /// sides to disagree instead of five.
    pub fn create_playlist(
        &self,
        playlist_id: Option<&str>,
        name: &str,
        song_ids: &[String],
    ) -> Result<Option<SubsonicPlaylistFull>, SubsonicError> {
        let url = format!("{}/rest/createPlaylist", self.auth.base_url);
        let mut params = self.auth_params()?;
        match playlist_id {
            Some(id) => {
                params.insert("playlistId".into(), id.to_string());
                // Navidrome keeps the stored name when updating, but a rename
                // that happened offline has to travel somehow.
                params.insert("name".into(), name.to_string());
            }
            None => {
                params.insert("name".into(), name.to_string());
            }
        }

        // Repeated `songId`, in order — that order is the playlist.
        let mut query: Vec<(String, String)> = params.into_iter().collect();
        for id in song_ids {
            query.push(("songId".into(), id.clone()));
        }

        let resp: SubsonicResponseWrapper = self.http().get(&url).query(&query).send()?.json()?;
        let inner = resp.subsonic_response;
        if inner.status != "ok" {
            if let Some(err) = inner.error {
                return Err(SubsonicError::Api {
                    code: err.code,
                    message: err.message,
                });
            }
            return Err(SubsonicError::BadResponse);
        }
        // Servers before 1.14.0 answer with an empty body, so an absent
        // playlist here is not an error — only a caller that needed the new id
        // has a problem, and it says so itself.
        Ok(inner.playlist)
    }

    /// Change what can be changed without touching the song list.
    pub fn update_playlist(
        &self,
        id: &str,
        name: Option<&str>,
        comment: Option<&str>,
        public: Option<bool>,
    ) -> Result<(), SubsonicError> {
        let mut extra: Vec<(&str, String)> = vec![("playlistId", id.to_string())];
        if let Some(name) = name {
            extra.push(("name", name.to_string()));
        }
        if let Some(comment) = comment {
            extra.push(("comment", comment.to_string()));
        }
        if let Some(public) = public {
            extra.push(("public", public.to_string()));
        }
        let borrowed: Vec<(&str, &str)> = extra.iter().map(|(k, v)| (*k, v.as_str())).collect();
        self.get_with_params("updatePlaylist", &borrowed)?;
        Ok(())
    }

    pub fn delete_playlist(&self, id: &str) -> Result<(), SubsonicError> {
        self.get_with_params("deletePlaylist", &[("id", id)])?;
        Ok(())
    }

    /// The account's playlists in this order (`koanPlaylistOrder`). The whole
    /// list each time, so two devices reordering at once settle on one of
    /// their lists rather than a mix of both.
    pub fn set_playlist_order(&self, ids: &[String]) -> Result<(), SubsonicError> {
        let url = format!("{}/rest/koanPlaylistOrder", self.auth.base_url);
        let mut form: Vec<(String, String)> = self.auth_params()?.into_iter().collect();
        form.extend(ids.iter().map(|id| ("id".to_string(), id.clone())));
        let resp: SubsonicResponseWrapper = self.http().post(&url).form(&form).send()?.json()?;
        resp.subsonic_response.ok()?;
        Ok(())
    }

    // -- Accounts: koan servers only, and only for an admin --

    pub fn koan_users(&self) -> Result<Vec<KoanUser>, SubsonicError> {
        Ok(self
            .get("koanUsers")?
            .users
            .map(|u| u.user)
            .unwrap_or_default())
    }

    /// `role` is `admin`, `user` or `readonly`.
    pub fn koan_create_user(
        &self,
        username: &str,
        role: &str,
    ) -> Result<KoanInvite, SubsonicError> {
        self.get_with_params("koanCreateUser", &[("username", username), ("role", role)])?
            .invite
            .ok_or(SubsonicError::BadResponse)
    }

    /// With `reset`, the account gets a new password, which comes back with the
    /// invite, and its devices sign out.
    pub fn koan_invite(&self, username: &str, reset: bool) -> Result<KoanInvite, SubsonicError> {
        let reset = if reset { "true" } else { "false" };
        self.get_with_params("koanInvite", &[("username", username), ("reset", reset)])?
            .invite
            .ok_or(SubsonicError::BadResponse)
    }

    /// Revoke the API key this client signs in with (`koanRevokeKey`). With
    /// `leaving`, the id of a device that is leaving the account, the server
    /// forgets it too; without, the key is one this device has replaced. Given
    /// up on sooner than another call: a sign-in may be waiting for it.
    pub fn koan_revoke_own_key(&self, leaving: Option<&str>) -> Result<(), SubsonicError> {
        const PATIENCE: std::time::Duration = std::time::Duration::from_secs(5);
        let url = format!("{}/rest/koanRevokeKey", self.auth.base_url);
        let mut ask = self.http().get(&url).query(&self.auth_params()?);
        if let Some(device) = leaving {
            ask = ask.query(&[("device", device)]);
        }
        let resp: SubsonicResponseWrapper = ask.timeout(PATIENCE).send()?.json()?;
        resp.subsonic_response.ok()?;
        Ok(())
    }

    /// The device waiting on pairing `pair`, an id or a code, and where it
    /// asked from (`koanPairInfo`).
    pub fn koan_pair_info(&self, pair: &str) -> Result<KoanPair, SubsonicError> {
        self.get_with_params("koanPairInfo", &[("pair", pair)])?
            .pair
            .ok_or(SubsonicError::BadResponse)
    }

    /// Sign the device waiting on `pair` in as this account, or with
    /// `decline`, turn it away (`koanPairApprove`). Answers with its name.
    pub fn koan_pair_approve(&self, pair: &str, decline: bool) -> Result<String, SubsonicError> {
        let decline = if decline { "true" } else { "false" };
        self.get_with_params("koanPairApprove", &[("pair", pair), ("decline", decline)])?
            .pair
            .map(|p| p.device)
            .ok_or(SubsonicError::BadResponse)
    }

    /// Give `username` a password (`koanSetUserPassword`): an admin's call for
    /// another account. Its devices sign out.
    pub fn koan_set_user_password(
        &self,
        username: &str,
        password: &str,
    ) -> Result<(), SubsonicError> {
        self.post_with_params(
            "koanSetUserPassword",
            &[("username", username), ("password", password)],
        )?;
        Ok(())
    }

    /// Change this account's own password, proving the current one. Every key
    /// the account had is revoked, this client's included, so the server
    /// answers with a new one named `device`.
    pub fn koan_change_own_password(
        &self,
        current: &str,
        password: &str,
        device: &str,
    ) -> Result<KoanJoined, SubsonicError> {
        self.post_with_params(
            "koanSetUserPassword",
            &[
                ("current", current),
                ("password", password),
                ("name", device),
            ],
        )?
        .join
        .ok_or(SubsonicError::BadResponse)
    }

    /// Where assistants connect to this server, and the page saying how: koan
    /// servers offering `koanMcp`.
    pub fn koan_mcp(&self) -> Result<KoanMcp, SubsonicError> {
        self.get("koanMcp")?.mcp.ok_or(SubsonicError::BadResponse)
    }

    // -- API keys: koan servers offering `koanApiKeys`, the account's own --

    pub fn koan_api_keys(&self) -> Result<Vec<KoanApiKey>, SubsonicError> {
        Ok(self
            .get("koanApiKeys")?
            .api_keys
            .map(|k| k.api_key)
            .unwrap_or_default())
    }

    /// A new key named `name`, with the key itself, which is never shown again.
    pub fn koan_create_api_key(&self, name: &str) -> Result<KoanApiKey, SubsonicError> {
        self.post_with_params("koanCreateApiKey", &[("name", name)])?
            .api_key
            .ok_or(SubsonicError::BadResponse)
    }

    pub fn koan_revoke_api_key(&self, id: i64) -> Result<(), SubsonicError> {
        self.post_with_params("koanRevokeApiKey", &[("id", &id.to_string())])?;
        Ok(())
    }

    // -- App passwords: koan servers offering `koanAppPasswords`, the account's own --

    pub fn koan_app_passwords(&self) -> Result<Vec<KoanAppPassword>, SubsonicError> {
        Ok(self
            .get("koanAppPasswords")?
            .app_passwords
            .map(|p| p.app_password)
            .unwrap_or_default())
    }

    /// A new app password named `name`, with the password itself, which is
    /// never shown again.
    pub fn koan_create_app_password(&self, name: &str) -> Result<KoanAppPassword, SubsonicError> {
        self.post_with_params("koanCreateAppPassword", &[("name", name)])?
            .app_password
            .ok_or(SubsonicError::BadResponse)
    }

    pub fn koan_revoke_app_password(&self, id: i64) -> Result<(), SubsonicError> {
        self.post_with_params("koanRevokeAppPassword", &[("id", &id.to_string())])?;
        Ok(())
    }

    pub fn koan_set_user_role(&self, username: &str, role: &str) -> Result<(), SubsonicError> {
        self.get_with_params("koanSetUserRole", &[("username", username), ("role", role)])?;
        Ok(())
    }

    pub fn koan_delete_user(&self, username: &str) -> Result<(), SubsonicError> {
        self.get_with_params("koanDeleteUser", &[("username", username)])?;
        Ok(())
    }

    /// Have the server hand `command` (a link command, as JSON) to the device
    /// `to` on this account: a koan extension, `koanDevices`.
    /// Ask the server to get `command` (JSON) to the device `to`. With `ack`,
    /// a server offering `koanAck` waits a moment for the device and says how
    /// it went; one that does not answers `None`.
    pub fn koan_command(
        &self,
        to: &str,
        command: &str,
        ack: Option<u64>,
    ) -> Result<Option<crate::remote::acks::AckOutcome>, SubsonicError> {
        let ack = ack.map(|a| a.to_string());
        let mut params = vec![("to", to), ("command", command)];
        if let Some(ack) = &ack {
            params.push(("ack", ack));
        }
        Ok(self.get_with_params("koanCommand", &params)?.koan_command)
    }

    // -- Play history: koan servers offering `koanHistory` --

    /// The account's plays and forgettings after `since`, at most `count` of
    /// each.
    pub fn koan_history(
        &self,
        since: crate::db::queries::HistoryCursor,
        count: u32,
    ) -> Result<KoanHistoryPage, SubsonicError> {
        self.get_with_params(
            "koanHistory",
            &[("since", &since.to_string()), ("count", &count.to_string())],
        )?
        .koan_history
        .ok_or(SubsonicError::BadResponse)
    }

    /// Forget these plays, `(track id, started at ms)`, for every device on
    /// the account.
    pub fn koan_forget_plays(&self, plays: &[(&str, i64)]) -> Result<(), SubsonicError> {
        let mut pairs = Vec::new();
        for (id, at) in plays {
            pairs.push(("id", (*id).to_owned()));
            pairs.push(("time", at.to_string()));
        }
        self.get_with_pairs("koanForgetPlays", &pairs)?;
        Ok(())
    }

    /// Forget every play up to `at_ms`, for every device on the account.
    pub fn koan_forget_plays_through(&self, at_ms: i64) -> Result<(), SubsonicError> {
        self.get_with_params("koanForgetPlays", &[("through", &at_ms.to_string())])?;
        Ok(())
    }

    // -- Scrobbling: koan servers offering `koanScrobbling` --

    /// Where the account's plays are forwarded.
    pub fn koan_scrobbling(&self) -> Result<KoanScrobbling, SubsonicError> {
        self.get("koanScrobbling")?
            .koan_scrobbling
            .ok_or(SubsonicError::BadResponse)
    }

    /// Connect the account's ListenBrainz with its user token, which the
    /// server checks with ListenBrainz before keeping.
    pub fn koan_scrobbling_connect(&self, token: &str) -> Result<KoanScrobbling, SubsonicError> {
        self.post_with_params("koanScrobblingConnect", &[("token", token)])?
            .koan_scrobbling
            .ok_or(SubsonicError::BadResponse)
    }

    pub fn koan_scrobbling_disconnect(&self) -> Result<KoanScrobbling, SubsonicError> {
        self.get("koanScrobblingDisconnect")?
            .koan_scrobbling
            .ok_or(SubsonicError::BadResponse)
    }

    // -- Artist info: koan servers offering `koanArtistInfo` --

    /// An artist's biography and photograph as the server resolved them.
    /// From a server offering `koanArtistInfo`, resolved by MusicBrainz id
    /// only and carrying koan's fields beside Subsonic's.
    ///
    /// `refresh` has a server offering `koanInfoRefresh` look the artist up
    /// again; another ignores it. So for the lookups below.
    pub fn get_artist_info2(
        &self,
        id: &str,
        refresh: bool,
    ) -> Result<SubsonicArtistInfo, SubsonicError> {
        Ok(self
            .get_with_params(
                "getArtistInfo2",
                refreshing(&[("id", id), REFRESH], refresh),
            )?
            .artist_info2
            .unwrap_or_default())
    }

    /// What has been written about an album, from a server offering
    /// `koanAlbumInfo`.
    pub fn get_album_info2(
        &self,
        id: &str,
        refresh: bool,
    ) -> Result<SubsonicAlbumInfo, SubsonicError> {
        Ok(self
            .get_with_params("getAlbumInfo2", refreshing(&[("id", id), REFRESH], refresh))?
            .album_info
            .unwrap_or_default())
    }

    // -- metamuse: koan servers offering `koanMetamuse` --

    pub fn koan_metamuse(&self) -> Result<KoanMetamuse, SubsonicError> {
        self.get("koanMetamuse")?
            .koan_metamuse
            .ok_or(SubsonicError::BadResponse)
    }

    /// Has the server use the metamuse at `url`, which it tries first.
    pub fn koan_metamuse_connect(&self, url: &str, key: &str) -> Result<(), SubsonicError> {
        self.post_with_params("koanMetamuseConnect", &[("url", url), ("key", key)])?;
        Ok(())
    }

    pub fn koan_metamuse_disconnect(&self) -> Result<(), SubsonicError> {
        self.post_with_params("koanMetamuseDisconnect", &[])?;
        Ok(())
    }

    /// What the server's metamuse says of an artist the server need not hold.
    pub fn koan_metamuse_artist(
        &self,
        who: crate::remote::metamuse::Who,
        refresh: bool,
    ) -> Result<SubsonicArtistInfo, SubsonicError> {
        use crate::remote::metamuse::Who;
        let mut pairs = match who {
            Who::Id(mbid) => vec![("mbid", mbid.to_owned())],
            Who::Named { name, albums } => std::iter::once(("name", name.to_owned()))
                .chain(albums.iter().map(|a| ("album", a.clone())))
                .collect(),
        };
        pairs.extend(refresh.then(|| (REFRESH.0, REFRESH.1.to_owned())));
        Ok(self
            .get_with_pairs("koanMetamuseArtist", &pairs)?
            .artist_info2
            .unwrap_or_default())
    }

    /// What the server's metamuse says of an album the server need not hold.
    pub fn koan_metamuse_album(
        &self,
        album: &crate::remote::metamuse::Album,
        refresh: bool,
    ) -> Result<SubsonicAlbumInfo, SubsonicError> {
        let mut pairs = album.pairs();
        pairs.extend(refresh.then(|| (REFRESH.0, REFRESH.1.to_owned())));
        Ok(self
            .get_with_pairs("koanMetamuseAlbum", &pairs)?
            .album_info
            .unwrap_or_default())
    }

    /// What else the server's metamuse has gathered of an artist or album the
    /// server need not hold (`koanGathered`).
    pub fn koan_gathered(
        &self,
        about: &crate::remote::metamuse::About,
    ) -> Result<crate::remote::metamuse::Gathered, SubsonicError> {
        use crate::remote::metamuse::{About, Who};
        let pairs = match about {
            About::Artist(Who::Id(mbid)) => vec![("mbid", (*mbid).to_owned())],
            About::Artist(Who::Named { name, albums }) => {
                let mut pairs = vec![("name", (*name).to_owned())];
                pairs.extend(albums.iter().map(|title| ("album", title.clone())));
                pairs
            }
            About::Album(album) => {
                let mut pairs = album.pairs();
                pairs.push(("of", "album".to_owned()));
                pairs
            }
        };
        self.get_with_pairs("koanGathered", &pairs)?
            .koan_gathered
            .ok_or(SubsonicError::BadResponse)
    }

    /// What the server gathered about its artists and albums after `since`, a
    /// position an earlier answer gave, or all of it, a page at a time
    /// (`koanGatheredChanges`).
    pub fn koan_gathered_changes(
        &self,
        since: Option<&str>,
    ) -> Result<KoanGatheredChanges, SubsonicError> {
        let params: Vec<(&str, &str)> = since.map(|v| ("since", v)).into_iter().collect();
        self.get_with_params("koanGatheredChanges", &params)?
            .koan_gathered_changes
            .ok_or(SubsonicError::BadResponse)
    }

    /// What the server holds about the artist or album with this id of its own,
    /// at once; where that is not whole it asks for the rest ahead of others
    /// (`koanGatheredOf`).
    pub fn koan_gathered_of(
        &self,
        id: &str,
    ) -> Result<crate::remote::metamuse::Gathered, SubsonicError> {
        self.get_with_params("koanGatheredOf", &[("id", id)])?
            .koan_gathered
            .ok_or(SubsonicError::BadResponse)
    }

    /// The artist's photograph as the server keeps it (`koanArtistImage`);
    /// `None` when the artist has none.
    pub fn koan_artist_image(&self, id: &str) -> Result<Option<Vec<u8>>, SubsonicError> {
        self.image(
            "koanArtistImage",
            &[("id", id)],
            super::download::API_TIMEOUT,
        )
    }

    /// One of the pictures of the artist with this id of the server's own
    /// (`koanPicture`); `None` where the server lists no such one.
    pub fn koan_picture(
        &self,
        artist: &str,
        picture: i64,
        whole: bool,
    ) -> Result<Option<Vec<u8>>, SubsonicError> {
        let asked = [
            ("id", artist),
            ("picture", &picture.to_string()),
            ("whole", &whole.to_string()),
        ];
        // The server may have to fetch it first, and a full-size one is large.
        let patience = if whole {
            std::time::Duration::from_secs(150)
        } else {
            super::download::API_TIMEOUT
        };
        self.image("koanPicture", &asked, patience)
    }

    fn image(
        &self,
        endpoint: &str,
        asked: &[(&str, &str)],
        patience: std::time::Duration,
    ) -> Result<Option<Vec<u8>>, SubsonicError> {
        let url = format!("{}/rest/{endpoint}", self.auth.base_url);
        let mut params = self.auth_params()?;
        params.extend(asked.iter().map(|(k, v)| ((*k).into(), (*v).into())));
        let ask = self.http().get(&url).query(&params);
        let resp = ask.timeout(patience).send()?;
        let status = resp.status();
        if status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(SubsonicError::Unavailable(status.as_u16()));
        }
        let image = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .is_some_and(|t| t.as_bytes().starts_with(b"image/"));
        if !image {
            let resp: SubsonicResponseWrapper = resp.json()?;
            return match resp.subsonic_response.ok() {
                Err(SubsonicError::Api { code: 70, .. }) => Ok(None),
                Err(e) => Err(e),
                Ok(_) => Err(SubsonicError::BadResponse),
            };
        }
        Ok(Some(resp.bytes()?.to_vec()))
    }

    // -- EQ profiles: koan servers offering `koanDspProfiles` --

    /// The account's profiles changed after revision `since`.
    pub fn koan_dsp_profiles(&self, since: i64) -> Result<KoanDspProfiles, SubsonicError> {
        self.get_with_params("koanDspProfiles", &[("since", &since.to_string())])?
            .koan_dsp_profiles
            .ok_or(SubsonicError::BadResponse)
    }

    /// Keep `doc` as profile `uid`'s, edited at `edited_at` (ms).
    pub fn koan_dsp_profile_save(
        &self,
        uid: &str,
        edited_at: i64,
        doc: &str,
    ) -> Result<KoanDspSaved, SubsonicError> {
        self.post_with_params(
            "koanDspProfileSave",
            &[
                ("uid", uid),
                ("editedAt", &edited_at.to_string()),
                ("doc", doc),
            ],
        )?
        .koan_dsp_saved
        .ok_or(SubsonicError::BadResponse)
    }

    pub fn koan_dsp_profile_delete(
        &self,
        uid: &str,
        edited_at: i64,
    ) -> Result<KoanDspSaved, SubsonicError> {
        self.post_with_params(
            "koanDspProfileDelete",
            &[("uid", uid), ("editedAt", &edited_at.to_string())],
        )?
        .koan_dsp_saved
        .ok_or(SubsonicError::BadResponse)
    }

    /// The account's profiles deleted in the last thirty days: servers
    /// offering `koanDspDeleted`.
    pub fn koan_dsp_deleted(&self) -> Result<Vec<KoanDspDeletedProfile>, SubsonicError> {
        Ok(self
            .get("koanDspDeleted")?
            .koan_dsp_deleted
            .map(|d| d.profile)
            .unwrap_or_default())
    }

    /// Save deleted profile `uid` again from the server's copy, as a new edit.
    pub fn koan_dsp_restore(&self, uid: &str) -> Result<KoanDspSaved, SubsonicError> {
        self.post_with_params("koanDspRestore", &[("uid", uid)])?
            .koan_dsp_saved
            .ok_or(SubsonicError::BadResponse)
    }

    /// Turn the AutoEQ suggestion for `output` down on every device.
    pub fn koan_dsp_dismiss(&self, output: &str) -> Result<(), SubsonicError> {
        self.post_with_params("koanDspDismiss", &[("output", output)])?;
        Ok(())
    }

    /// A file a profile names, by its SHA-256.
    pub fn koan_dsp_file(&self, sha256: &str) -> Result<Vec<u8>, SubsonicError> {
        let url = format!("{}/rest/koanDspFile", self.auth.base_url);
        let mut params = self.auth_params()?;
        params.insert("sha256".into(), sha256.into());
        let resp = self
            .http()
            .get(&url)
            .query(&params)
            .timeout(DSP_FILE_TIMEOUT)
            .send()?;
        let binary = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .is_some_and(|t| t.as_bytes().starts_with(b"application/octet-stream"));
        if !binary {
            let resp: SubsonicResponseWrapper = resp.json()?;
            resp.subsonic_response.ok()?;
            return Err(SubsonicError::BadResponse);
        }
        Ok(resp.bytes()?.to_vec())
    }

    /// Send a file a saved profile names and the server lacks.
    pub fn koan_dsp_upload(&self, sha256: &str, data: Vec<u8>) -> Result<(), SubsonicError> {
        let url = format!("{}/rest/koanDspFile", self.auth.base_url);
        let mut params = self.auth_params()?;
        params.insert("sha256".into(), sha256.into());
        let resp: SubsonicResponseWrapper = self
            .http()
            .post(&url)
            .query(&params)
            .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
            .body(data)
            .timeout(DSP_FILE_TIMEOUT)
            .send()?
            .json()?;
        resp.subsonic_response.ok()?;
        Ok(())
    }

    /// The account's saved play queue, `None` when there is none. `by_index`
    /// for a server listing `indexBasedQueue`.
    pub fn get_play_queue(&self, by_index: bool) -> Result<Option<SavedPlayQueue>, SubsonicError> {
        let resp = self.get(if by_index {
            "getPlayQueueByIndex"
        } else {
            "getPlayQueue"
        })?;
        Ok(resp.play_queue_by_index.or(resp.play_queue))
    }

    /// Replace the account's saved play queue with `song_ids`, `position_ms`
    /// into the entry at `current`, as the client `client`: what a later
    /// `get_play_queue` reports as `changedBy`. `form` posts it as a form, for
    /// a server listing `formPost`, since a long queue does not fit in a URL;
    /// otherwise it goes in the query. `by_index` for a server listing
    /// `indexBasedQueue`; otherwise the current entry goes by its song's id,
    /// which is ambiguous for a song queued twice.
    #[allow(clippy::too_many_arguments)]
    pub fn save_play_queue(
        &self,
        song_ids: &[String],
        current: Option<usize>,
        position_ms: u64,
        by_index: bool,
        form: bool,
        client: &str,
    ) -> Result<(), SubsonicError> {
        let endpoint = if by_index {
            "savePlayQueueByIndex"
        } else {
            "savePlayQueue"
        };
        let url = format!("{}/rest/{endpoint}", self.auth.base_url);
        let mut params = self.auth_params()?;
        params.insert("c".into(), client.to_string());
        let mut form_pairs: Vec<(String, String)> = params.into_iter().collect();
        form_pairs.extend(song_ids.iter().map(|id| ("id".to_string(), id.clone())));
        // With songs, a current one is required by index; the first will do
        // when none is known.
        if !song_ids.is_empty() {
            let at = current.filter(|at| *at < song_ids.len()).unwrap_or(0);
            form_pairs.push(if by_index {
                ("currentIndex".into(), at.to_string())
            } else {
                ("current".into(), song_ids[at].clone())
            });
            form_pairs.push(("position".into(), position_ms.to_string()));
        }
        let request = if form {
            let body = url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(&form_pairs)
                .finish();
            self.http()
                .post(&url)
                .header(
                    reqwest::header::CONTENT_TYPE,
                    "application/x-www-form-urlencoded",
                )
                .body(body)
        } else {
            self.http().get(&url).query(&form_pairs)
        };
        let resp: SubsonicResponseWrapper = request.send()?.json()?;
        resp.subsonic_response.ok().map(|_| ())
    }

    pub fn auth(&self) -> &SubsonicAuth {
        &self.auth
    }

    /// The configured server base URL (for constructing share links etc).
    pub fn base_url(&self) -> &str {
        &self.auth.base_url
    }
}

// --- Response types ---

#[derive(Debug, Deserialize)]
struct SubsonicResponseWrapper {
    #[serde(rename = "subsonic-response")]
    subsonic_response: SubsonicResponse,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubsonicResponse {
    status: String,
    /// The OpenSubsonic server name ("navidrome", "koan"); absent on servers
    /// that predate OpenSubsonic.
    #[serde(rename = "type")]
    server_type: Option<String>,
    server_version: Option<String>,
    /// koan's: the address the server is reached at, on `ping`.
    server_url: Option<String>,
    #[serde(default)]
    open_subsonic: bool,
    open_subsonic_extensions: Option<Vec<SubsonicExtension>>,
    error: Option<SubsonicApiError>,
    artists: Option<SubsonicArtists>,
    album: Option<SubsonicAlbumFull>,
    album_list2: Option<SubsonicAlbumList>,
    search_result3: Option<SubsonicSearchResult>,
    starred2: Option<SubsonicStarred>,
    shares: Option<SubsonicShares>,
    playlists: Option<SubsonicPlaylists>,
    playlist: Option<SubsonicPlaylistFull>,
    scan_status: Option<SubsonicScanStatus>,
    indexes: Option<SubsonicIndexes>,
    users: Option<KoanUsers>,
    api_keys: Option<KoanApiKeys>,
    api_key: Option<KoanApiKey>,
    app_passwords: Option<KoanAppPasswords>,
    app_password: Option<KoanAppPassword>,
    mcp: Option<KoanMcp>,
    invite: Option<KoanInvite>,
    join: Option<KoanJoined>,
    pair: Option<KoanPair>,
    koan_history: Option<KoanHistoryPage>,
    koan_changes: Option<KoanChanges>,
    play_queue: Option<SavedPlayQueue>,
    play_queue_by_index: Option<SavedPlayQueue>,
    koan_command: Option<crate::remote::acks::AckOutcome>,
    koan_scrobbling: Option<KoanScrobbling>,
    koan_gathered: Option<crate::remote::metamuse::Gathered>,
    koan_gathered_changes: Option<KoanGatheredChanges>,
    koan_metamuse: Option<KoanMetamuse>,
    koan_dsp_profiles: Option<KoanDspProfiles>,
    koan_dsp_saved: Option<KoanDspSaved>,
    koan_dsp_deleted: Option<KoanDspDeleted>,
    artist_info2: Option<SubsonicArtistInfo>,
    album_info: Option<SubsonicAlbumInfo>,
}

/// `getAlbumInfo2`'s answer. The `koan` fields come only from a server
/// offering `koanAlbumInfo`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubsonicAlbumInfo {
    pub notes: Option<String>,
    /// The page the notes are from, and whose it is.
    pub koan_notes_url: Option<String>,
    pub koan_notes_source: Option<String>,
    /// False where the server has nobody to ask, so that no notes says nothing.
    pub koan_asked: Option<bool>,
}

/// `getArtistInfo2`'s answer. The `koan` fields come only from a server
/// offering `koanArtistInfo`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubsonicArtistInfo {
    pub biography: Option<String>,
    pub music_brainz_id: Option<String>,
    pub large_image_url: Option<String>,
    /// The article the biography opens.
    pub koan_bio_url: Option<String>,
    /// Photographer and licence, as the photograph's licence asks.
    pub koan_image_credit: Option<String>,
    /// Whether `koanArtistImage` has a photograph for the artist.
    #[serde(default)]
    pub koan_image: bool,
    /// False where the server has no metamuse, so that nothing here says
    /// nothing of the artist. `None` from a server that does not say.
    pub koan_asked: Option<bool>,
}

/// The play queue the account saved on the server: `getPlayQueue` names the
/// current song by id, `getPlayQueueByIndex` by its place.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedPlayQueue {
    #[serde(default)]
    pub entry: Vec<SubsonicSong>,
    pub current: Option<String>,
    pub current_index: Option<usize>,
    #[serde(default)]
    pub position: u64,
    #[serde(default)]
    pub changed_by: String,
    pub changed: Option<String>,
}

impl SavedPlayQueue {
    /// The current entry's place, by index when the server gave one, else
    /// the first entry with the current song's id.
    pub fn current_at(&self) -> Option<usize> {
        self.current_index
            .filter(|at| *at < self.entry.len())
            .or_else(|| {
                let current = self.current.as_deref()?;
                self.entry.iter().position(|e| e.id == current)
            })
    }
}

/// How long a profile's file may take to move: up to 32 MiB on a slow
/// connection.
const DSP_FILE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(600);

/// The account's EQ profiles changed after a revision (`koanDspProfiles`).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct KoanDspProfiles {
    /// The revision to read from next.
    pub cursor: i64,
    #[serde(default)]
    pub profile: Vec<KoanDspProfile>,
    /// Outputs the account turned AutoEQ down for.
    #[serde(default)]
    pub dismissed: Vec<KoanDspDismissed>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KoanDspProfile {
    pub uid: String,
    pub rev: i64,
    pub edited_at: i64,
    /// `remote::dsp_sync::SyncDoc` as JSON; absent once deleted.
    pub doc: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct KoanDspDismissed {
    pub output: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct KoanDspDeleted {
    #[serde(default)]
    profile: Vec<KoanDspDeletedProfile>,
}

/// A profile deleted in the last thirty days, which the server keeps a copy
/// of (`koanDspDeleted`). Times are ms by the server's clock.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KoanDspDeletedProfile {
    pub uid: String,
    pub name: String,
    pub deleted_at: i64,
    pub expires_at: i64,
}

/// What a save or deletion did (`koanDspSaved`).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct KoanDspSaved {
    pub rev: i64,
    /// False when the server kept a copy edited later.
    pub stored: bool,
    /// Files the profile names that the server lacks, to send.
    #[serde(default)]
    pub missing: Vec<KoanDspMissing>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct KoanDspMissing {
    pub sha256: String,
}

/// The metamuse service a koan server asks (`koanMetamuse`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KoanMetamuse {
    #[serde(default)]
    pub connected: bool,
    /// Whether this account may change it. Only then is it told the address.
    #[serde(default)]
    pub may_change: bool,
    pub url: Option<String>,
}

/// The services a koan server forwards the account's plays to
/// (`koanScrobbling`).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct KoanScrobbling {
    #[serde(default)]
    pub service: Vec<KoanScrobbleService>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct KoanScrobbleService {
    /// `listenbrainz`.
    pub name: String,
    /// The account on the service.
    pub account: String,
    /// When it was connected, in ms since the epoch.
    pub connected: i64,
    /// Plays the service has not accepted yet.
    #[serde(default)]
    pub pending: i64,
    /// Why the service stopped accepting the token, while it does.
    pub error: Option<String>,
}

/// What changed in a koan server's library (`koanChanges`).
#[derive(Debug, Clone, Deserialize)]
pub struct KoanChanges {
    /// The library as of this answer, to ask again since.
    pub version: String,
    /// The server cannot say what changed since the version asked about, and
    /// names nothing: the library has to be walked.
    pub full: bool,
    /// How many songs the server has.
    pub songs: u64,
    /// The library's date as `getIndexes` gives it, no newer than this answer.
    #[serde(rename = "lastModified")]
    pub last_modified: Option<i64>,
    /// Every album something changed on, with all its songs.
    #[serde(default)]
    pub album: Vec<SubsonicAlbumFull>,
    #[serde(default)]
    pub artist: Vec<SubsonicArtist>,
    #[serde(default)]
    pub removed: Vec<KoanRemoved>,
}

/// A page of what a koan server gathered about its artists and albums
/// (`koanGatheredChanges`).
#[derive(Debug, Clone, Deserialize)]
pub struct KoanGatheredChanges {
    /// Where this page ends, to ask again since. Absent before anything is.
    pub version: Option<String>,
    /// There is another page.
    pub more: bool,
    #[serde(default)]
    pub entry: Vec<KoanGatheredEntry>,
}

/// All that is gathered about one artist or album.
#[derive(Debug, Clone, Deserialize)]
pub struct KoanGatheredEntry {
    pub id: String,
    /// `artist` or `album`.
    pub kind: String,
    #[serde(flatten)]
    pub gathered: crate::remote::metamuse::Gathered,
}

/// A song no longer in the library.
#[derive(Debug, Clone, Deserialize)]
pub struct KoanRemoved {
    pub id: String,
}

/// A page of a koan server's play history (`koanHistory`).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct KoanHistoryPage {
    /// Where the next page starts.
    pub cursor: String,
    #[serde(default)]
    pub more: bool,
    #[serde(default)]
    pub play: Vec<KoanPlay>,
    #[serde(default)]
    pub forgotten: Vec<KoanForgotten>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KoanPlay {
    /// The track's id.
    pub id: String,
    /// The play's place in the server's history.
    #[serde(default)]
    pub seq: Option<i64>,
    /// When it started, in ms since the epoch.
    pub played: i64,
    pub listened_ms: Option<i64>,
}

/// A play forgotten, or with no `id` every play up to `played`.
#[derive(Debug, Clone, Deserialize)]
pub struct KoanForgotten {
    pub id: Option<String>,
    pub played: i64,
}

/// A pairing a koan server holds, as `koanPairInfo` and `koanPairApprove`
/// describe it: the device, the id it links with (from servers that keep
/// it), the address it asked from, and whether that address is on a private
/// network.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KoanPair {
    pub device: String,
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    pub from: String,
    #[serde(default)]
    pub local: bool,
}

/// A koan server's MCP endpoint and its page on connecting an assistant.
#[derive(Debug, Clone, Deserialize)]
pub struct KoanMcp {
    pub url: String,
    pub connect: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct KoanApiKeys {
    #[serde(default)]
    api_key: Vec<KoanApiKey>,
}

/// One of the account's API keys, as `koanApiKeys` lists it; `key` is there
/// only in the answer to making one.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KoanApiKey {
    pub id: i64,
    pub name: String,
    /// ISO 8601.
    pub created: Option<String>,
    pub last_used: Option<String>,
    /// The key this client signs in with.
    #[serde(default)]
    pub current: bool,
    pub key: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct KoanAppPasswords {
    #[serde(default)]
    app_password: Vec<KoanAppPassword>,
}

/// One of the account's app passwords, as `koanAppPasswords` lists it;
/// `password` is there only in the answer to making one.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KoanAppPassword {
    pub id: i64,
    pub name: String,
    /// ISO 8601.
    pub created: Option<String>,
    pub last_used: Option<String>,
    pub password: Option<String>,
}

#[derive(Debug, Deserialize)]
struct KoanUsers {
    #[serde(default)]
    user: Vec<KoanUser>,
}

/// An account on a koan server, as its admins see it.
#[derive(Debug, Clone, Deserialize)]
pub struct KoanUser {
    pub username: String,
    pub role: String,
}

/// What a koan server hands back for an invite: the token the link carries,
/// and the password when one was just made. The link is built from the
/// address the client already reaches the server at.
#[derive(Debug, Clone, Deserialize)]
pub struct KoanInvite {
    pub username: String,
    pub token: String,
    pub password: Option<String>,
    /// A token for the QR code, lapsing in minutes. Absent from servers older
    /// than it.
    #[serde(rename = "qrToken")]
    pub qr_token: Option<String>,
}

/// An invite redeemed: the account it was for and the API key made for this
/// device.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KoanJoined {
    pub username: String,
    pub api_key: String,
}

/// Trade a koan invite token for an API key (`koanJoin`), naming the key for
/// `device`. Unauthenticated: the token is the credential.
pub fn redeem_invite(
    base_url: &str,
    token: &str,
    device: &str,
) -> Result<KoanJoined, SubsonicError> {
    let url = format!("{}/rest/koanJoin", base_url.trim_end_matches('/'));
    let resp: SubsonicResponseWrapper = download::api_client()?
        .get(&url)
        .query(&[
            ("invite", token),
            ("name", device),
            ("v", API_VERSION),
            ("c", CLIENT_NAME),
            ("f", "json"),
        ])
        .send()?
        .json()?;
    resp.subsonic_response
        .ok()?
        .join
        .ok_or(SubsonicError::BadResponse)
}

/// Whether the server at `base_url` lists `extension`, asked without
/// credentials: OpenSubsonic answers `getOpenSubsonicExtensions` to anyone, so
/// a client can learn what a server is before it sends a password to it.
pub fn offers_unsigned(base_url: &str, extension: &str) -> Result<bool, SubsonicError> {
    let url = format!(
        "{}/rest/getOpenSubsonicExtensions",
        base_url.trim_end_matches('/')
    );
    let resp: SubsonicResponseWrapper = download::api_client()?
        .get(&url)
        .query(&[("v", API_VERSION), ("c", CLIENT_NAME), ("f", "json")])
        .send()?
        .json()?;
    Ok(resp.subsonic_response.ok()?.has_extension(extension))
}

/// Trade an account's password for an API key named for `device`, which links
/// as `device_id` (`koanSignIn`). The password goes as `p=enc:`, over plain HTTP too: this
/// once, so that it is never sent again. Only for a server that offers
/// `profile::SIGN_IN`. `code` is the second factor of an account with
/// two-step sign-in; the server answers error 45 when one is wanted or wrong.
pub fn koan_sign_in(
    base_url: &str,
    username: &str,
    password: &str,
    code: Option<&str>,
    device: &str,
    device_id: &str,
) -> Result<KoanJoined, SubsonicError> {
    let url = format!("{}/rest/koanSignIn", base_url.trim_end_matches('/'));
    let hex: String = password.bytes().map(|b| format!("{b:02x}")).collect();
    let p = format!("enc:{hex}");
    let mut query = vec![
        ("u", username),
        ("p", &p),
        ("name", device),
        ("device", device_id),
        ("v", API_VERSION),
        ("c", CLIENT_NAME),
        ("f", "json"),
    ];
    if let Some(code) = code.map(str::trim).filter(|c| !c.is_empty()) {
        query.push(("code", code));
    }
    let resp: SubsonicResponseWrapper = download::api_client()?
        .get(&url)
        .query(&query)
        .send()?
        .json()?;
    resp.subsonic_response
        .ok()?
        .join
        .ok_or(SubsonicError::BadResponse)
}

impl SubsonicResponse {
    fn ok(self) -> Result<Self, SubsonicError> {
        if self.status == "ok" {
            return Ok(self);
        }
        Err(self
            .error
            .map_or(SubsonicError::BadResponse, |err| SubsonicError::Api {
                code: err.code,
                message: err.message,
            }))
    }

    fn has_extension(&self, name: &str) -> bool {
        self.open_subsonic_extensions
            .iter()
            .flatten()
            .any(|ext| ext.name == name)
    }
}

#[derive(Debug, Deserialize)]
struct SubsonicExtension {
    name: String,
    #[serde(default)]
    versions: Vec<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubsonicIndexes {
    last_modified: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct SubsonicScanStatus {
    count: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct SubsonicApiError {
    code: i32,
    message: String,
}

#[derive(Debug, Deserialize)]
struct SubsonicArtists {
    index: Vec<SubsonicArtistIndex>,
}

#[derive(Debug, Deserialize)]
struct SubsonicArtistIndex {
    artist: Vec<SubsonicArtist>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubsonicArtist {
    pub id: String,
    pub name: String,
    pub album_count: Option<i32>,
    // OpenSubsonic. Both arrive in `getArtists`, so keeping them costs no
    // extra request.
    #[serde(default, deserialize_with = "non_empty")]
    pub music_brainz_id: Option<String>,
    #[serde(default, deserialize_with = "non_empty")]
    pub sort_name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubsonicAlbum {
    pub id: String,
    pub name: String,
    pub artist: Option<String>,
    pub artist_id: Option<String>,
    pub song_count: Option<i32>,
    /// Seconds, summed over the album's songs.
    #[serde(default)]
    pub duration: Option<i64>,
    pub year: Option<i32>,
    #[serde(default, deserialize_with = "non_empty")]
    pub genre: Option<String>,
    pub created: Option<String>,
    // OpenSubsonic. All of these arrive in `getAlbumList2`, which the sync
    // already pages through.
    #[serde(default, deserialize_with = "non_empty")]
    pub music_brainz_id: Option<String>,
    #[serde(default, deserialize_with = "non_empty")]
    pub sort_name: Option<String>,
    #[serde(default)]
    pub record_labels: Vec<SubsonicName>,
    /// MusicBrainz release group types, primary first: `["album", "live"]`.
    #[serde(default)]
    pub release_types: Vec<String>,
    #[serde(default, deserialize_with = "item_date")]
    pub original_release_date: Option<ItemDate>,
}

/// OpenSubsonic's `ItemDate`: a date with as much of it as is known.
#[derive(Debug, Clone, Deserialize)]
pub struct ItemDate {
    pub year: Option<i64>,
    pub month: Option<i64>,
    pub day: Option<i64>,
}

/// An `ItemDate` the server may have sent in some other shape, as absent
/// rather than failing the album it came with.
fn item_date<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<ItemDate>, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(value).ok())
}

impl ItemDate {
    /// As tags write dates: `1979`, `1979-11` or `1979-11-30`. `None` without
    /// a year, which servers send as zeroes.
    pub fn text(&self) -> Option<String> {
        let year = self.year.filter(|y| *y > 0)?;
        Some(
            match (self.month.filter(|m| *m > 0), self.day.filter(|d| *d > 0)) {
                (Some(m), Some(d)) => format!("{year:04}-{m:02}-{d:02}"),
                (Some(m), None) => format!("{year:04}-{m:02}"),
                _ => format!("{year:04}"),
            },
        )
    }
}

/// A bare `{"name": "..."}` object. The server uses this shape for record
/// labels, genres and moods alike.
#[derive(Debug, Clone, Deserialize)]
pub struct SubsonicName {
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubsonicAlbumFull {
    pub id: String,
    pub name: String,
    pub artist: Option<String>,
    pub artist_id: Option<String>,
    pub year: Option<i32>,
    #[serde(default, deserialize_with = "non_empty")]
    pub genre: Option<String>,
    pub song_count: Option<i32>,
    pub created: Option<String>,
    #[serde(default, deserialize_with = "non_empty")]
    pub music_brainz_id: Option<String>,
    #[serde(default, deserialize_with = "non_empty")]
    pub sort_name: Option<String>,
    #[serde(default)]
    pub record_labels: Vec<SubsonicName>,
    /// MusicBrainz release group types, primary first: `["album", "live"]`.
    #[serde(default)]
    pub release_types: Vec<String>,
    #[serde(default, deserialize_with = "item_date")]
    pub original_release_date: Option<ItemDate>,
    #[serde(default)]
    pub song: Vec<SubsonicSong>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubsonicSong {
    pub id: String,
    pub title: String,
    pub album: Option<String>,
    pub artist: Option<String>,
    pub track: Option<i32>,
    pub disc_number: Option<i32>,
    pub year: Option<i32>,
    #[serde(default, deserialize_with = "non_empty")]
    pub genre: Option<String>,
    pub duration: Option<i64>,
    pub bit_rate: Option<i32>,
    pub suffix: Option<String>,
    pub content_type: Option<String>,
    /// Sent by a koan server only; a suffix cannot tell ALAC from AAC.
    #[serde(default, deserialize_with = "non_empty")]
    pub codec: Option<String>,
    pub album_id: Option<String>,
    pub artist_id: Option<String>,
    /// Where the server keeps the file, relative to its library folder. A
    /// koan server sends it to admin accounts only.
    #[serde(default, deserialize_with = "non_empty")]
    pub path: Option<String>,
    // OpenSubsonic. Absent on a plain Subsonic server, which is why they are
    // Options rather than defaults — a missing sample rate is not 0 Hz.
    pub sampling_rate: Option<i32>,
    pub bit_depth: Option<i32>,
    pub channel_count: Option<i32>,
    #[serde(default, deserialize_with = "non_empty")]
    pub music_brainz_id: Option<String>,
    /// OpenSubsonic: each artist the song's and its album's credits name.
    /// Servers send null or leave out fields here; neither costs the song.
    #[serde(default, deserialize_with = "null_as_empty")]
    pub artists: Vec<SubsonicArtistRef>,
    #[serde(default, deserialize_with = "null_as_empty")]
    pub album_artists: Vec<SubsonicArtistRef>,
}

/// An `ArtistID3` inside a song's `artists` or `albumArtists`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubsonicArtistRef {
    #[serde(default, deserialize_with = "non_empty")]
    pub id: Option<String>,
    #[serde(default, deserialize_with = "non_empty")]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "non_empty")]
    pub music_brainz_id: Option<String>,
}

impl SubsonicSong {
    /// The song's credits one by one, as OpenSubsonic servers send them.
    pub fn credits(&self) -> crate::db::queries::Credits {
        let list = |refs: &[SubsonicArtistRef]| {
            refs.iter()
                .filter_map(|r| Some((r, r.name.as_deref()?.trim())))
                .filter(|(_, name)| !name.is_empty())
                .map(|(r, name)| crate::db::queries::Credit {
                    name: name.to_string(),
                    mbid: r.music_brainz_id.clone(),
                    remote_id: r.id.clone(),
                })
                .collect()
        };
        crate::db::queries::Credits {
            artists: list(&self.artists),
            album_artists: list(&self.album_artists),
        }
    }
}

#[derive(Debug, Deserialize)]
struct SubsonicAlbumList {
    #[serde(default)]
    album: Vec<SubsonicAlbum>,
}

#[derive(Debug, Default, Deserialize)]
pub struct SubsonicSearchResult {
    #[serde(default)]
    pub artist: Vec<SubsonicArtist>,
    #[serde(default)]
    pub album: Vec<SubsonicAlbum>,
    #[serde(default)]
    pub song: Vec<SubsonicSong>,
}

#[derive(Debug, Default, Deserialize)]
pub struct SubsonicStarred {
    #[serde(default)]
    pub song: Vec<SubsonicSong>,
    #[serde(default)]
    pub album: Vec<SubsonicAlbum>,
    #[serde(default)]
    pub artist: Vec<SubsonicArtist>,
}

#[derive(Debug, Default, Deserialize)]
struct SubsonicPlaylists {
    #[serde(default)]
    playlist: Vec<SubsonicPlaylist>,
}

/// A playlist as the server describes it, without its songs.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubsonicPlaylist {
    pub id: String,
    pub name: String,
    pub comment: Option<String>,
    pub owner: Option<String>,
    #[serde(default)]
    pub public: bool,
    pub song_count: Option<i64>,
    pub duration: Option<i64>,
    pub created: Option<String>,
    pub changed: Option<String>,
    /// OpenSubsonic: the server takes no edits to its contents (a smart
    /// playlist).
    #[serde(default)]
    pub readonly: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubsonicPlaylistFull {
    #[serde(flatten)]
    pub playlist: SubsonicPlaylist,
    #[serde(default)]
    pub entry: Vec<SubsonicSong>,
}

#[derive(Debug, Deserialize)]
struct SubsonicShares {
    #[serde(default)]
    share: Vec<SubsonicShare>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubsonicShare {
    pub id: String,
    pub url: Option<String>,
    pub description: Option<String>,
    pub username: Option<String>,
    pub created: Option<String>,
    pub expires: Option<String>,
    pub visit_count: Option<i64>,
}

/// An empty string as absent. OpenSubsonic servers send every field they
/// support, empty where there is no value — koan's own sends
/// `musicBrainzId: ""` for an untagged track. Kept as `Some("")`, that id
/// would match every other untagged track: the MusicBrainz dedup would pair
/// unrelated tracks on it, scanning the whole table per insert to do so, and
/// album enrichment would write `""` over a missing id.
fn non_empty<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(Option::<String>::deserialize(d)?.filter(|s| !s.is_empty()))
}

fn null_as_empty<'de, D, T>(d: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Option::<Vec<T>>::deserialize(d)?.unwrap_or_default())
}

/// Generate a random hex salt string for Subsonic auth.
///
/// The salt goes on the wire next to `md5(password + salt)`, so it has to be
/// unpredictable — a clock- or counter-derived fallback would make the token
/// precomputable from a captured exchange. A request without OS entropy fails
/// rather than authenticating weakly.
fn random_salt() -> Result<String, getrandom::Error> {
    let mut buf = [0u8; 12];
    getrandom::fill(&mut buf)?;
    Ok(buf.iter().map(|b| format!("{:02x}", b)).collect())
}

#[cfg(test)]
mod tests {
    #[test]
    fn cover_sizes_round_up_to_a_bucket() {
        use super::cover_bucket;
        assert_eq!(cover_bucket(1), 150);
        assert_eq!(cover_bucket(300), 300);
        assert_eq!(cover_bucket(301), 600);
        assert_eq!(cover_bucket(1000), 1200);
        assert_eq!(cover_bucket(5000), 1200);
    }

    #[test]
    fn placeholders_are_told_by_header_or_by_navidromes_bytes() {
        use reqwest::header::{CACHE_CONTROL, HeaderMap, HeaderValue};
        let art = b"\x89PNG real sleeve";
        assert!(!super::is_placeholder(&HeaderMap::new(), art, || true));

        let mut cached = HeaderMap::new();
        cached.insert(CACHE_CONTROL, HeaderValue::from_static("public, no-cache"));
        assert!(!super::is_placeholder(&cached, art, || true));

        let mut no_store = HeaderMap::new();
        no_store.insert(CACHE_CONTROL, HeaderValue::from_static("No-Store"));
        assert!(super::is_placeholder(&no_store, art, || true));
        // From anything but Navidrome, a proxy's header on real art.
        assert!(!super::is_placeholder(&no_store, art, || false));

        let mut koan = HeaderMap::new();
        koan.insert(super::PLACEHOLDER_HEADER, HeaderValue::from_static("1"));
        assert!(super::is_placeholder(&koan, art, || false));

        // The length alone is not enough: same size, other bytes.
        let (len, _) = super::NAVIDROME_PLACEHOLDERS[1];
        assert!(!super::is_placeholder(
            &HeaderMap::new(),
            &vec![0; len],
            || true
        ));
    }

    #[test]
    fn a_song_with_null_or_nameless_credits_still_reads() {
        let song: SubsonicSong = serde_json::from_value(serde_json::json!({
            "id": "s1",
            "title": "Siilent",
            "artists": null,
            "albumArtists": [
                {"id": "ar1"},
                {"id": "ar2", "name": "Frànçois & the Atlas Mountains", "musicBrainzId": "63862e0f"}
            ]
        }))
        .unwrap();
        let credits = song.credits();
        assert!(credits.artists.is_empty());
        assert_eq!(credits.album_artists.len(), 1);
        assert_eq!(
            credits.album_artists[0].name,
            "Frànçois & the Atlas Mountains"
        );
        assert_eq!(credits.album_artists[0].remote_id.as_deref(), Some("ar2"));
    }

    use std::time::{Duration, Instant};

    use super::*;

    /// The cover slots are process-wide, and each of these tests needs all of
    /// them: run in parallel, one would starve the other.
    static COVER_SLOT_TESTS: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

    /// A background fetch waits while a page's cover is in flight, then
    /// takes a slot under the same limit; background fetches do not wait
    /// for each other, and a page's fetch never waits for them.
    #[test]
    fn background_cover_fetches_give_way_to_pages() {
        let _slots = COVER_SLOT_TESTS.lock();
        let go_on = || true;
        let page = CoverSlots::take().unwrap();
        let (sent, taken) = crossbeam_channel::bounded(1);
        std::thread::scope(|s| {
            s.spawn(|| {
                let slot = CoverSlots::take_background(&go_on).unwrap();
                sent.send(()).unwrap();
                drop(slot);
            });
            assert!(
                taken.recv_timeout(Duration::from_millis(50)).is_err(),
                "waits while a page's cover is in flight"
            );
            drop(page);
            taken.recv_timeout(Duration::from_secs(2)).unwrap();
        });
        // Background slots together stay under the limit, and a page's
        // fetches have the whole limit beside them.
        let background: Vec<_> = (0..COVER_FETCHES)
            .map(|_| CoverSlots::take_background(&go_on).unwrap())
            .collect();
        let pages: Vec<_> = (0..COVER_FETCHES)
            .map(|_| CoverSlots::take().expect("a page never waits for the preload"))
            .collect();
        assert!(matches!(CoverSlots::take(), Err(SubsonicError::Busy)));
        drop(pages);
        drop(background);
        let flight = COVERS_IN_FLIGHT.lock();
        assert_eq!(
            (flight.all, flight.background),
            (0, 0),
            "every slot given back"
        );
    }

    /// A background wait ends once the preload is stopped, though no slot
    /// frees: `stop` wakes it.
    #[test]
    fn stopping_the_preload_ends_a_background_wait() {
        let _slots = COVER_SLOT_TESTS.lock();
        let page = CoverSlots::take().unwrap();
        let go_on = || !crate::remote::covers::stopped();
        std::thread::scope(|s| {
            let waiting = s.spawn(|| CoverSlots::take_background(&go_on).map(drop));
            std::thread::sleep(Duration::from_millis(50));
            crate::remote::covers::stop();
            let started = Instant::now();
            assert!(matches!(waiting.join().unwrap(), Err(SubsonicError::Busy)));
            assert!(started.elapsed() < Duration::from_secs(1));
        });
        crate::remote::covers::resume();
        drop(page);
        assert_eq!(COVERS_IN_FLIGHT.lock().all, 0);
    }

    /// Cancellable requests, which their caller bounds, never make a
    /// blocking fetch wait or give up.
    #[test]
    fn cancellable_covers_leave_the_limit_alone() {
        let _slots = COVER_SLOT_TESTS.lock();
        let fling: Vec<_> = (0..COVER_FETCHES * 4)
            .map(|_| CoverInFlight::enter())
            .collect();
        let pages: Vec<_> = (0..COVER_FETCHES)
            .map(|_| CoverSlots::take().expect("not counted against the cancellable"))
            .collect();
        assert!(
            CoverSlots::take_background(&|| false).is_err(),
            "background work still waits for them"
        );
        drop(pages);
        drop(fling);
        let flight = COVERS_IN_FLIGHT.lock();
        assert_eq!(
            (flight.all, flight.background, flight.cancellable),
            (0, 0, 0)
        );
    }

    #[test]
    fn cover_fetches_are_bounded() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let _slots = COVER_SLOT_TESTS.lock();
        let (now, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        std::thread::scope(|s| {
            for _ in 0..COVER_FETCHES * 3 {
                s.spawn(|| {
                    let _slot = CoverSlots::take().unwrap();
                    let n = now.fetch_add(1, Ordering::SeqCst) + 1;
                    most.fetch_max(n, Ordering::SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    now.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        assert!(most.load(Ordering::SeqCst) <= COVER_FETCHES);
        assert_eq!(COVERS_IN_FLIGHT.lock().all, 0, "every slot given back");
    }

    #[test]
    fn a_cover_fetch_gives_up_when_no_slot_frees() {
        let _slots = COVER_SLOT_TESTS.lock();
        let held: Vec<_> = (0..COVER_FETCHES)
            .map(|_| CoverSlots::take().unwrap())
            .collect();
        let started = std::time::Instant::now();
        assert!(matches!(CoverSlots::take(), Err(SubsonicError::Busy)));
        assert!(started.elapsed() >= COVER_WAIT);
        drop(held);
        assert!(CoverSlots::take().is_ok(), "free again once given back");
    }

    #[test]
    fn a_network_change_tries_a_server_that_was_not_answering_now() {
        let client = SubsonicClient::new("http://192.168.1.10:4533", "koan", "pw");
        client.outage().down(
            Some(Duration::from_secs(60)),
            "Can't reach the server".into(),
        );

        let started = Instant::now();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(100));
                client.renew();
            });
            client.outage().hold();
        });
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "renewed: the next try is due now, not in a minute"
        );
        assert_eq!(
            client.outage().reason().as_deref(),
            Some("Can't reach the server"),
            "still down until a try answers"
        );
    }

    #[test]
    fn a_saved_play_queue_reads_by_index_or_by_id() {
        let parse = |json: &str| {
            serde_json::from_str::<SubsonicResponseWrapper>(json)
                .unwrap()
                .subsonic_response
        };
        let entries = r#"[{"id":"a","title":"A"},{"id":"b","title":"B"},{"id":"a","title":"A"}]"#;
        let by_index = parse(&format!(
            r#"{{"subsonic-response":{{"status":"ok","playQueueByIndex":{{"entry":{entries},"currentIndex":2,"position":1500,"changedBy":"koan d1"}}}}}}"#
        ));
        let q = by_index.play_queue_by_index.unwrap();
        assert_eq!(
            (q.current_at(), q.position, q.changed_by.as_str()),
            (Some(2), 1500, "koan d1")
        );

        // By id, the first entry with that song; a song not queued is none.
        let by_id = parse(&format!(
            r#"{{"subsonic-response":{{"status":"ok","playQueue":{{"entry":{entries},"current":"a"}}}}}}"#
        ));
        assert_eq!(by_id.play_queue.unwrap().current_at(), Some(0));
        let gone = parse(&format!(
            r#"{{"subsonic-response":{{"status":"ok","playQueue":{{"entry":{entries},"current":"z"}}}}}}"#
        ));
        assert_eq!(gone.play_queue.unwrap().current_at(), None);
    }

    fn response(json: &str) -> SubsonicResponse {
        serde_json::from_str::<SubsonicResponseWrapper>(json)
            .unwrap()
            .subsonic_response
    }

    #[test]
    fn http_errors_leave_the_signed_url_out() {
        // Nothing listens on port 1, so this fails to connect.
        let e = reqwest::blocking::get("http://127.0.0.1:1/rest/stream?u=owner&p=enc:736563726574")
            .unwrap_err();
        assert!(e.to_string().contains("enc:736563726574"));
        let shown = SubsonicError::from(e).to_string();
        assert!(!shown.contains("enc:"), "{shown}");
        let e = reqwest::blocking::get("http://127.0.0.1:1/rest/stream?p=enc:736563726574")
            .unwrap_err();
        assert!(!DownloadError::from(e).to_string().contains("enc:"));
    }

    #[test]
    fn playback_report_is_read_from_the_advertised_extensions() {
        let navidrome = response(
            r#"{"subsonic-response": {
                "status": "ok", "version": "1.16.1", "type": "navidrome",
                "openSubsonic": true,
                "openSubsonicExtensions": [
                    {"name": "transcodeOffset", "versions": [1]},
                    {"name": "playbackReport", "versions": [1]}
                ]
            }}"#,
        );
        assert!(navidrome.has_extension(PLAYBACK_REPORT_EXTENSION));

        let without = response(
            r#"{"subsonic-response": {
                "status": "ok", "version": "1.16.1",
                "openSubsonicExtensions": [{"name": "songLyrics", "versions": [1, 2]}]
            }}"#,
        );
        assert!(!without.has_extension(PLAYBACK_REPORT_EXTENSION));

        let plain = response(r#"{"subsonic-response": {"status": "ok", "version": "1.16.1"}}"#);
        assert!(!plain.has_extension(PLAYBACK_REPORT_EXTENSION));
    }

    // --- SubsonicSong deserialization ---

    #[test]
    fn test_deserialize_subsonic_song() {
        let json = r#"{
            "id": "42",
            "title": "Space Oddity",
            "album": "Space Oddity",
            "artist": "David Bowie",
            "track": 1,
            "discNumber": 1,
            "year": 1969,
            "genre": "Rock",
            "duration": 314,
            "bitRate": 320,
            "suffix": "mp3",
            "contentType": "audio/mpeg",
            "albumId": "7",
            "artistId": "3"
        }"#;

        let song: SubsonicSong = serde_json::from_str(json).unwrap();

        assert_eq!(song.id, "42");
        assert_eq!(song.title, "Space Oddity");
        assert_eq!(song.album.as_deref(), Some("Space Oddity"));
        assert_eq!(song.artist.as_deref(), Some("David Bowie"));
        assert_eq!(song.track, Some(1));
        assert_eq!(song.disc_number, Some(1));
        assert_eq!(song.year, Some(1969));
        assert_eq!(song.genre.as_deref(), Some("Rock"));
        assert_eq!(song.duration, Some(314));
        assert_eq!(song.bit_rate, Some(320));
        assert_eq!(song.suffix.as_deref(), Some("mp3"));
        assert_eq!(song.content_type.as_deref(), Some("audio/mpeg"));
        assert_eq!(song.album_id.as_deref(), Some("7"));
        assert_eq!(song.artist_id.as_deref(), Some("3"));
    }

    /// An OpenSubsonic server reports the figures that make a track's quality
    /// legible. Ignoring them left every remote-only track with no sample rate
    /// and no bit depth at all.
    #[test]
    fn opensubsonic_quality_fields_are_read() {
        let json = r#"{
            "id": "000XtGC7jsWEbOjDsZi4Xw",
            "title": "Anguish",
            "suffix": "flac",
            "bitRate": 913,
            "samplingRate": 44100,
            "bitDepth": 16,
            "channelCount": 2
        }"#;

        let song: SubsonicSong = serde_json::from_str(json).unwrap();

        assert_eq!(song.sampling_rate, Some(44100));
        assert_eq!(song.bit_depth, Some(16));
        assert_eq!(song.channel_count, Some(2));
    }

    /// A koan server names the codec, which the suffix cannot: ALAC and AAC
    /// are both m4a.
    #[test]
    fn a_koan_server_names_the_codec() {
        let json = r#"{"id": "1", "title": "Seawhite", "suffix": "m4a", "codec": "ALAC"}"#;
        let song: SubsonicSong = serde_json::from_str(json).unwrap();
        assert_eq!(song.codec.as_deref(), Some("ALAC"));

        let json = r#"{"id": "1", "title": "Seawhite", "suffix": "m4a"}"#;
        let song: SubsonicSong = serde_json::from_str(json).unwrap();
        assert_eq!(song.codec, None);
    }

    /// A plain Subsonic server omits them, and a missing sample rate is not
    /// 0 Hz — the fields have to stay absent rather than default.
    #[test]
    fn a_plain_subsonic_song_has_no_quality_figures() {
        let json = r#"{"id": "1", "title": "Track", "bitRate": 320}"#;
        let song: SubsonicSong = serde_json::from_str(json).unwrap();

        assert_eq!(song.sampling_rate, None);
        assert_eq!(song.bit_depth, None);
        assert_eq!(song.channel_count, None);
    }

    #[test]
    fn test_deserialize_subsonic_song_optional_fields_absent() {
        // Only the required fields (id, title) — all Option fields should be None.
        let json = r#"{"id": "99", "title": "Minimal Track"}"#;

        let song: SubsonicSong = serde_json::from_str(json).unwrap();

        assert_eq!(song.id, "99");
        assert_eq!(song.title, "Minimal Track");
        assert!(song.album.is_none());
        assert!(song.artist.is_none());
        assert!(song.track.is_none());
        assert!(song.disc_number.is_none());
        assert!(song.year.is_none());
        assert!(song.duration.is_none());
        assert!(song.bit_rate.is_none());
    }

    // --- SubsonicAlbum deserialization ---

    #[test]
    fn test_deserialize_album_list() {
        let json = r#"{
            "subsonic-response": {
                "status": "ok",
                "version": "1.16.1",
                "albumList2": {
                    "album": [
                        {
                            "id": "1",
                            "name": "Abbey Road",
                            "artist": "The Beatles",
                            "artistId": "10",
                            "songCount": 17,
                            "year": 1969,
                            "genre": "Rock",
                            "created": "2020-01-01T00:00:00"
                        },
                        {
                            "id": "2",
                            "name": "Led Zeppelin IV",
                            "artist": "Led Zeppelin",
                            "artistId": "11",
                            "songCount": 8,
                            "year": 1971,
                            "genre": "Hard Rock",
                            "created": "2020-01-02T00:00:00"
                        }
                    ]
                }
            }
        }"#;

        let wrapper: SubsonicResponseWrapper = serde_json::from_str(json).unwrap();
        let album_list = wrapper
            .subsonic_response
            .album_list2
            .expect("album_list2 should be present");

        assert_eq!(album_list.album.len(), 2);

        let first = &album_list.album[0];
        assert_eq!(first.id, "1");
        assert_eq!(first.name, "Abbey Road");
        assert_eq!(first.artist.as_deref(), Some("The Beatles"));
        assert_eq!(first.artist_id.as_deref(), Some("10"));
        assert_eq!(first.song_count, Some(17));
        assert_eq!(first.year, Some(1969));

        let second = &album_list.album[1];
        assert_eq!(second.id, "2");
        assert_eq!(second.name, "Led Zeppelin IV");
        assert_eq!(second.song_count, Some(8));
    }

    // --- SubsonicClient auth params ---

    #[test]
    fn test_auth_params_format() {
        let client = SubsonicClient::new("http://localhost:4533", "alice", "secret");
        let params = client.auth_params().unwrap();

        // Must contain exactly these six keys.
        assert!(params.contains_key("u"), "missing 'u' param");
        assert!(params.contains_key("t"), "missing 't' param");
        assert!(params.contains_key("s"), "missing 's' param");
        assert!(params.contains_key("v"), "missing 'v' param");
        assert!(params.contains_key("c"), "missing 'c' param");
        assert!(params.contains_key("f"), "missing 'f' param");
        assert_eq!(params.len(), 6);

        assert_eq!(params["u"], "alice");
        assert_eq!(params["v"], "1.16.1");
        assert_eq!(params["c"], "koan");
        assert_eq!(params["f"], "json");
    }

    #[test]
    fn test_auth_params_over_https_send_the_hex_password() {
        let client = SubsonicClient::new("https://koan.example", "alice", "hi");
        let params = client.auth_params().unwrap();
        assert_eq!(params["p"], "enc:6869");
        assert!(!params.contains_key("t") && !params.contains_key("s"));
    }

    #[test]
    fn test_auth_params_with_an_api_key_name_no_user() {
        let auth = SubsonicAuth::with(
            "http://koan.example",
            "alice",
            Credential::ApiKey("k3y".into()),
        );
        let params = auth.params().unwrap();
        assert_eq!(params.get("apiKey").map(String::as_str), Some("k3y"));
        for absent in ["u", "p", "t", "s"] {
            assert!(!params.contains_key(absent), "{absent}");
        }
    }

    #[test]
    fn test_auth_params_token_is_md5_of_password_plus_salt() {
        let client = SubsonicClient::new("http://localhost:4533", "bob", "letmein");
        let params = client.auth_params().unwrap();

        let salt = &params["s"];
        let token = &params["t"];

        // The token must equal md5(password + salt).
        let expected = format!("{:x}", md5::compute(format!("letmein{}", salt)));
        assert_eq!(token, &expected);
    }

    #[test]
    fn test_auth_params_salt_is_different_each_call() {
        let client = SubsonicClient::new("http://localhost:4533", "user", "pass");
        let params1 = client.auth_params().unwrap();
        let params2 = client.auth_params().unwrap();

        // Salts should differ across calls (random); tokens will differ too.
        // There is a negligible probability they collide — acceptable in tests.
        assert_ne!(params1["s"], params2["s"], "salt should be random per call");
    }

    // --- stream_url ---

    #[test]
    fn test_stream_url_has_auth() {
        let client = SubsonicClient::new("http://myserver:4533", "user", "pass");
        let url = client.stream_url("track-123").unwrap();

        assert!(url.contains("track-123"), "url must include the track id");
        assert!(url.contains("u=user"), "url must include username param");
        assert!(url.contains("v=1.16.1"), "url must include api version");
        assert!(url.contains("c=koan"), "url must include client name");
        assert!(url.contains("f=json"), "url must include format param");
        assert!(url.contains("/rest/stream"), "url must target /rest/stream");
        assert!(
            url.starts_with("http://myserver:4533"),
            "url must use the configured base_url"
        );
    }

    #[test]
    fn test_stream_url_base_url_trailing_slash_normalised() {
        // SubsonicClient::new strips trailing slashes from base_url.
        let client_with_slash = SubsonicClient::new("http://myserver:4533/", "u", "p");
        let client_no_slash = SubsonicClient::new("http://myserver:4533", "u", "p");

        let url_with = client_with_slash.stream_url("1").unwrap();
        let url_without = client_no_slash.stream_url("1").unwrap();

        // Both should produce the same path prefix (no double slash).
        assert!(
            url_with.contains("/rest/stream"),
            "should not have double slash"
        );
        assert!(!url_with.contains("//rest"), "should not have double slash");
        // Both base URLs normalise to the same path structure.
        assert_eq!(
            url_with.split('?').next(),
            url_without.split('?').next(),
            "path segment should be identical regardless of trailing slash"
        );
    }

    // --- SubsonicAlbumFull deserialization ---

    #[test]
    fn test_deserialize_album_full_with_songs() {
        let json = r#"{
            "id": "5",
            "name": "Kind of Blue",
            "artist": "Miles Davis",
            "artistId": "20",
            "year": 1959,
            "genre": "Jazz",
            "songCount": 5,
            "created": "2021-06-01T00:00:00",
            "song": [
                {"id": "101", "title": "So What"},
                {"id": "102", "title": "Freddie Freeloader"},
                {"id": "103", "title": "Blue in Green"}
            ]
        }"#;

        let album: SubsonicAlbumFull = serde_json::from_str(json).unwrap();

        assert_eq!(album.id, "5");
        assert_eq!(album.name, "Kind of Blue");
        assert_eq!(album.artist.as_deref(), Some("Miles Davis"));
        assert_eq!(album.year, Some(1959));
        assert_eq!(album.song.len(), 3);
        assert_eq!(album.song[0].title, "So What");
        assert_eq!(album.song[2].id, "103");
    }

    #[test]
    fn test_deserialize_album_full_empty_song_list() {
        // When `song` key is absent, the #[serde(default)] should yield an empty Vec.
        let json = r#"{"id": "9", "name": "No Tracks Yet"}"#;

        let album: SubsonicAlbumFull = serde_json::from_str(json).unwrap();

        assert_eq!(album.id, "9");
        assert!(album.song.is_empty(), "song list should default to empty");
    }

    // --- SubsonicSearchResult deserialization ---

    #[test]
    fn test_deserialize_search_result_mixed() {
        let json = r#"{
            "artist": [{"id": "1", "name": "Artist One"}],
            "album":  [{"id": "2", "name": "Album One"}],
            "song":   [{"id": "3", "title": "Song One"}]
        }"#;

        let result: SubsonicSearchResult = serde_json::from_str(json).unwrap();

        assert_eq!(result.artist.len(), 1);
        assert_eq!(result.artist[0].name, "Artist One");
        assert_eq!(result.album.len(), 1);
        assert_eq!(result.album[0].name, "Album One");
        assert_eq!(result.song.len(), 1);
        assert_eq!(result.song[0].title, "Song One");
    }

    #[test]
    fn item_dates_read_as_tags_write_them() {
        let date = |json: &str| serde_json::from_str::<ItemDate>(json).unwrap().text();
        assert_eq!(
            date(r#"{"year": 1979, "month": 6, "day": 15}"#).as_deref(),
            Some("1979-06-15")
        );
        assert_eq!(
            date(r#"{"year": 1979, "month": 6}"#).as_deref(),
            Some("1979-06")
        );
        assert_eq!(date(r#"{"year": 1979}"#).as_deref(), Some("1979"));
        assert_eq!(date(r#"{"year": 0, "month": 0, "day": 0}"#), None);

        // Any other shape is no date, not a failed album.
        let album: SubsonicAlbum = serde_json::from_str(
            r#"{"id": "1", "name": "A", "originalReleaseDate": "1979-06-15"}"#,
        )
        .unwrap();
        assert!(album.original_release_date.is_none());
    }

    #[test]
    fn empty_opensubsonic_ids_are_absent() {
        let json = r#"{"id": "1", "title": "T", "musicBrainzId": ""}"#;
        let song: SubsonicSong = serde_json::from_str(json).unwrap();
        assert_eq!(song.music_brainz_id, None);

        let json = r#"{"id": "2", "name": "A", "musicBrainzId": "", "sortName": ""}"#;
        let album: SubsonicAlbum = serde_json::from_str(json).unwrap();
        assert_eq!((album.music_brainz_id, album.sort_name), (None, None));

        let json = r#"{"id": "3", "name": "A", "musicBrainzId": "mb-1"}"#;
        let album: SubsonicAlbumFull = serde_json::from_str(json).unwrap();
        assert_eq!(album.music_brainz_id.as_deref(), Some("mb-1"));
        assert_eq!(album.sort_name, None);
    }

    #[test]
    fn deleted_dsp_profiles_read_with_their_times() {
        let listed = response(
            r#"{"subsonic-response": {"status": "ok", "koanDspDeleted": {"profile": [
                {"uid": "u1", "name": "Room", "deletedAt": 1000, "expiresAt": 2592001000}
            ]}}}"#,
        );
        let listed = listed.koan_dsp_deleted.unwrap().profile;
        assert_eq!(listed.len(), 1);
        assert_eq!(
            (listed[0].uid.as_str(), listed[0].name.as_str()),
            ("u1", "Room")
        );
        assert_eq!(
            (listed[0].deleted_at, listed[0].expires_at),
            (1000, 2_592_001_000)
        );
        let none = response(r#"{"subsonic-response": {"status": "ok", "koanDspDeleted": {}}}"#);
        assert!(none.koan_dsp_deleted.unwrap().profile.is_empty());
    }

    #[test]
    fn app_passwords_read_listed_and_made() {
        let listed = response(
            r#"{"subsonic-response": {"status": "ok", "appPasswords": {"appPassword": [
                {"id": 3, "name": "Arpeggi", "created": "2026-10-08T09:00:00Z"},
                {"id": 4, "name": "Tempo", "created": "2026-10-08T10:00:00Z", "lastUsed": "2026-10-08T11:00:00Z"}
            ]}}}"#,
        );
        let listed = listed.app_passwords.unwrap().app_password;
        assert_eq!(listed.len(), 2);
        assert_eq!((listed[0].id, listed[0].name.as_str()), (3, "Arpeggi"));
        assert_eq!(listed[0].last_used, None);
        assert_eq!(listed[1].last_used.as_deref(), Some("2026-10-08T11:00:00Z"));
        assert!(listed.iter().all(|p| p.password.is_none()));

        let none = response(r#"{"subsonic-response": {"status": "ok", "appPasswords": {}}}"#);
        assert!(none.app_passwords.unwrap().app_password.is_empty());

        let made = response(
            r#"{"subsonic-response": {"status": "ok", "appPassword": {"id": 5, "name": "Feishin", "password": "s3cret"}}}"#,
        );
        let made = made.app_password.unwrap();
        assert_eq!((made.id, made.password.as_deref()), (5, Some("s3cret")));
    }

    #[test]
    fn test_deserialize_scan_status_count() {
        let json = r#"{"subsonic-response":{"status":"ok","scanStatus":{"scanning":false,"count":49700}}}"#;
        let wrapper: SubsonicResponseWrapper = serde_json::from_str(json).unwrap();
        let status = wrapper.subsonic_response.scan_status.unwrap();
        assert_eq!(status.count, Some(49_700));
    }

    #[test]
    fn test_deserialize_search_result_defaults_to_empty() {
        // All three lists are #[serde(default)], so an empty object is valid.
        let result: SubsonicSearchResult = serde_json::from_str("{}").unwrap();

        assert!(result.artist.is_empty());
        assert!(result.album.is_empty());
        assert!(result.song.is_empty());
    }
}
