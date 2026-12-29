//! In-process bindings for native GUI clients.
//!
//! This is the same facade `koan-server` puts behind GraphQL, minus the wire.
//! Every method is "read `SharedPlayerState` / hit the DB / send a
//! `PlayerCommand`" — the mapping koan-core's helpers already own. A local app
//! sits on top of the audio engine, so it has no business round-tripping HTTP
//! to reach it; GraphQL stays the surface for clients that cannot link the
//! core (the web UI, jukebox remotes).
//!
//! Threading: anything that can block is `async` and runs on a worker thread,
//! so no caller ever holds a thread while koan-core reads a file or waits on a
//! socket. The few methods that stay synchronous read an atomic or two, or
//! hold an in-memory lock for one short pass. See `offload` for where the work goes, and why ordering has a lane of
//! its own.
//!
//! DB connections are borrowed from `koan_core::db::pool`, not opened per call:
//! opening one runs the schema DDL and a WAL checkpoint.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Instant;

use crossbeam_channel::Sender;
use futures_lite::FutureExt as _;
use koan_core::audio::viz::VizSnapshot;
use koan_core::db::queries::gathered::GatheredKind;

/// Analyser frames a second for clients that interpolate between them
/// (`viz_keyframes`): enough for the bars to follow the music, few enough
/// that the analyser costs little.
const VIZ_KEYFRAMES: u8 = 30;
use koan_core::config::{self, Config};
use koan_core::db::connection::Database;
use koan_core::db::queries::{self, PersistedQueueItem};
use koan_core::player::Player;
use koan_core::player::commands::PlayerCommand;
use koan_core::player::state::{
    OUTPUT_WAIT_NOTE, PlaybackState, PlaylistItem, QueueItemId, QueueMode, SharedPlayerState,
};
use koan_core::remote::client::SubsonicError;
use koan_core::remote::profile;
use uuid::Uuid;

use koan_core::db::queries::RECENT_LIMIT;

/// How many records each Top Shelf section holds.
const TOP_SHELF_LIMIT: u32 = 12;

mod offload;
mod queue_slice;
mod serve;
pub use serve::{InviteTo, ShareStatus, Sharing, TailscaleStatus};
mod server_queue;
mod state;
mod types;
pub use koan_core::player::{NOT_HERE, NOTHING_HERE};
pub use state::*;
pub use types::*;

/// What `fuzzy_search` matches against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchKind {
    Track,
    Album,
    Artist,
}

#[derive(Debug, Clone)]
pub struct FuzzyMatch {
    pub id: i64,
    /// Pre-joined display text — the same string that was matched against.
    pub name: String,
    pub kind: SearchKind,
}

/// The running sync's progress, written by the sync and read by the watcher.
#[derive(Clone, Default)]
struct SyncMeter(Arc<parking_lot::Mutex<Option<SyncProgress>>>);

impl SyncMeter {
    fn set(&self, p: koan_core::remote::sync::SyncProgress) {
        *self.0.lock() = Some(p.into());
        koan_core::signal::engine_changed().bump();
    }

    fn clear(&self) {
        *self.0.lock() = None;
        koan_core::signal::engine_changed().bump();
    }

    fn get(&self) -> Option<SyncProgress> {
        *self.0.lock()
    }
}

/// Reports how far a long task has got.
///
/// Scans and syncs take anywhere up to a minute, and a spinner that cannot say
/// how far through it is tells the user only that the app has not crashed.
///
/// `advanced` is called from a worker thread, often — implementations must be
/// cheap and must not block. koan throttles the calls so a fifty-thousand-file
/// scan does not cross the FFI fifty thousand times.
pub trait ProgressReporter: Send + Sync {
    /// How many items there are, once known. Zero means unknowable.
    fn started(&self, total: u64);
    /// How many are done, and what is being worked on now.
    fn advanced(&self, done: u64, detail: String);
}

/// App Attest, as the app does it for the push relay: `DCAppAttestService`.
/// Called from a background thread; each call blocks until the system has
/// answered.
pub trait PushAttester: Send + Sync {
    /// Generate a key and attest it over `client_data_hash`; `None` where App
    /// Attest is unsupported or refuses.
    fn attest(&self, client_data_hash: Vec<u8>) -> Option<AttestedKey>;
    /// An assertion by the key `key_id` over `client_data_hash`.
    fn assert(&self, key_id: Vec<u8>, client_data_hash: Vec<u8>) -> Option<Vec<u8>>;
}

/// A key App Attest made and Apple attested.
pub struct AttestedKey {
    pub key_id: Vec<u8>,
    pub attestation: Vec<u8>,
}

struct AttesterBridge(Arc<dyn PushAttester>);

impl koan_core::remote::relay::Attester for AttesterBridge {
    fn attest(&self, client_data_hash: Vec<u8>) -> Option<(Vec<u8>, Vec<u8>)> {
        self.0
            .attest(client_data_hash)
            .map(|k| (k.key_id, k.attestation))
    }

    fn assert(&self, key_id: Vec<u8>, client_data_hash: Vec<u8>) -> Option<Vec<u8>> {
        self.0.assert(key_id, client_data_hash)
    }
}

/// The iOS and tvOS audio session, which the app owns: activated by the
/// engine the moment before it plays, released by the player once output has
/// stopped for a while. Called on the player thread; `activate` must not
/// return until the session is active, and answers `None` if it could not be
/// made so. See `koan_core::audio::ios_backend::AudioSession`.
pub trait AudioSessionHost: Send + Sync {
    /// Ask for `sample_rate` as the session's preferred rate, activate, and
    /// answer `AVAudioSession.sampleRate`; `None` if activation was refused.
    /// Also called on a session already active, when a track wants another
    /// rate.
    fn activate(&self, sample_rate: f64) -> Option<f64>;
    /// Activate for an output that plays only silence, which keeps the app
    /// running while a UPnP renderer plays, without stopping another app's
    /// sound; `false` if activation was refused. A host whose app plays to no
    /// renderer can leave it.
    fn activate_silent(&self) -> bool {
        false
    }
    /// Ask for `sample_rate` without activating, and answer
    /// `AVAudioSession.sampleRate`: on a route change, when another app may
    /// hold the session.
    fn follow(&self, sample_rate: f64) -> f64;
    fn release(&self);
}

/// A sample encoding a USB DAC's mixer can run in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MixerEncoding {
    Pcm16,
    Pcm24Packed,
    Pcm32,
    Float,
}

/// One bit-perfect configuration the USB output offers: an
/// `AudioMixerAttributes` with `MIXER_BEHAVIOR_BIT_PERFECT`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MixerFormat {
    /// `AudioDeviceInfo.getId()`.
    pub device_id: i32,
    pub sample_rate: u32,
    pub channels: u16,
    pub encoding: MixerEncoding,
}

/// Android's `AudioManager`, for bit-perfect output to a USB DAC (Android
/// 14). Called on the player thread before each stream opens. See
/// `koan_core::audio::bit_perfect`.
pub trait AndroidOutputHost: Send + Sync {
    /// `AudioManager.PROPERTY_OUTPUT_SAMPLE_RATE`.
    fn mixer_rate(&self) -> u32;
    /// The USB output's bit-perfect formats; empty when the route is not USB,
    /// the system is older than Android 14, or bit-perfect output is off.
    fn offers(&self) -> Vec<MixerFormat>;
    /// `setPreferredMixerAttributes` for media with this format; `false` if
    /// Android refused.
    fn hold(&self, format: MixerFormat) -> bool;
    /// `clearPreferredMixerAttributes`.
    fn release(&self);
}

/// One entry of a DNS-SD TXT record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TxtEntry {
    pub key: String,
    pub value: String,
}

/// Android's `NsdManager`, for finding koan devices on the network and being
/// found: what Bonjour does on Apple platforms. See
/// `koan_core::remote::nearby::nsd`.
pub trait NearbyHost: Send + Sync {
    /// Register this device as `name` on `port`, replacing any registration.
    fn advertise(&self, name: String, port: u16, txt: Vec<TxtEntry>);
    fn withdraw(&self);
    /// Discover and resolve `_koan._tcp` services, reporting each through
    /// `nearby_found` and `nearby_lost`, until `pause`.
    fn browse(&self);
    fn pause(&self);
}

/// Android's Wi-Fi, for finding UPnP renderers: the address to search from,
/// and the `MulticastLock` without which Android drops multicast. See
/// `koan_core::upnp::discovery::Network`.
pub trait MulticastHost: Send + Sync {
    /// The Wi-Fi interface's IPv4 address, dotted.
    fn wifi_address(&self) -> Option<String>;
    fn hold_multicast(&self, on: bool);
}

struct MulticastBridge(Arc<dyn MulticastHost>);

impl koan_core::upnp::discovery::Network for MulticastBridge {
    fn wifi_address(&self) -> Option<std::net::Ipv4Addr> {
        self.0.wifi_address()?.parse().ok()
    }

    fn hold_multicast(&self, on: bool) {
        self.0.hold_multicast(on);
    }
}

#[cfg(target_os = "android")]
struct NearbyBridge(Arc<dyn NearbyHost>);

#[cfg(target_os = "android")]
impl koan_core::remote::nearby::nsd::Host for NearbyBridge {
    fn advertise(&self, name: &str, port: u16, txt: Vec<(String, String)>) {
        let txt = txt
            .into_iter()
            .map(|(key, value)| TxtEntry { key, value })
            .collect();
        self.0.advertise(name.to_string(), port, txt);
    }

    fn withdraw(&self) {
        self.0.withdraw();
    }

    fn browse(&self) {
        self.0.browse();
    }

    fn pause(&self) {
        self.0.pause();
    }
}

struct OutputBridge(Arc<dyn AndroidOutputHost>);

impl From<MixerFormat> for koan_core::audio::bit_perfect::MixerFormat {
    fn from(f: MixerFormat) -> Self {
        use koan_core::audio::bit_perfect::Encoding;
        Self {
            device_id: f.device_id,
            rate: f.sample_rate,
            channels: f.channels,
            encoding: match f.encoding {
                MixerEncoding::Pcm16 => Encoding::I16,
                MixerEncoding::Pcm24Packed => Encoding::I24Packed,
                MixerEncoding::Pcm32 => Encoding::I32,
                MixerEncoding::Float => Encoding::Float,
            },
        }
    }
}

impl From<koan_core::audio::bit_perfect::MixerFormat> for MixerFormat {
    fn from(f: koan_core::audio::bit_perfect::MixerFormat) -> Self {
        use koan_core::audio::bit_perfect::Encoding;
        Self {
            device_id: f.device_id,
            sample_rate: f.rate,
            channels: f.channels,
            encoding: match f.encoding {
                Encoding::I16 => MixerEncoding::Pcm16,
                Encoding::I24Packed => MixerEncoding::Pcm24Packed,
                Encoding::I32 => MixerEncoding::Pcm32,
                Encoding::Float => MixerEncoding::Float,
            },
        }
    }
}

impl koan_core::audio::bit_perfect::OutputHost for OutputBridge {
    fn mixer_rate(&self) -> u32 {
        self.0.mixer_rate()
    }

    fn offers(&self) -> Vec<koan_core::audio::bit_perfect::MixerFormat> {
        self.0.offers().into_iter().map(Into::into).collect()
    }

    fn hold(&self, format: koan_core::audio::bit_perfect::MixerFormat) -> bool {
        self.0.hold(format.into())
    }

    fn release(&self) {
        self.0.release();
    }
}

#[cfg(any(target_os = "ios", target_os = "tvos"))]
struct SessionBridge(Arc<dyn AudioSessionHost>);

#[cfg(any(target_os = "ios", target_os = "tvos"))]
impl koan_core::audio::ios_backend::AudioSession for SessionBridge {
    fn activate(&self, sample_rate: f64) -> Option<f64> {
        self.0.activate(sample_rate)
    }

    fn activate_silent(&self) -> bool {
        self.0.activate_silent()
    }

    fn follow(&self, sample_rate: f64) -> f64 {
        self.0.follow(sample_rate)
    }

    fn release(&self) {
        self.0.release();
    }
}

/// Send `log` output to `~/.config/koan/koan.log`, the same file the CLI
/// writes.
///
/// Without this every `log::warn!` in koan-core is discarded when the engine is
/// hosted by a GUI, so a favourite that failed to reach the server, or a track
/// that would not decode, leaves nothing behind to look at.
/// Lift the soft limit on open descriptors to the hard one.
///
/// An app opened from Finder gets 256 descriptors, and the engine's steady
/// state is most of them: the pooled database connections, the link, nearby
/// sessions, SSDP and the wake pipes. A grid scrolled against a remote library
/// opens a socket per cover it fetches, and at 256 every new socket and pipe
/// fails: covers, the link and nearby connections all at once. The hard
/// limit is the system's to set; the soft one is ours to raise.
fn raise_open_file_limit() {
    #[cfg(unix)]
    {
        // macOS refuses a soft limit above OPEN_MAX even when the hard limit
        // is unlimited.
        const OPEN_MAX: libc::rlim_t = 10240;
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: `limit` is a valid rlimit for both calls to read and write.
        unsafe {
            if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) != 0 {
                return;
            }
            let wanted = limit.rlim_max.min(OPEN_MAX);
            if limit.rlim_cur >= wanted {
                return;
            }
            let from = limit.rlim_cur;
            limit.rlim_cur = wanted;
            if libc::setrlimit(libc::RLIMIT_NOFILE, &limit) == 0 {
                log::info!("open file limit raised from {from} to {wanted}");
            }
        }
    }
}

fn init_logging() {
    use std::sync::Mutex;

    struct FileLogger(Mutex<config::LogFile>);

    impl log::Log for FileLogger {
        fn enabled(&self, metadata: &log::Metadata) -> bool {
            metadata.level() <= log::Level::Info
        }

        fn log(&self, record: &log::Record) {
            if !self.enabled(record.metadata()) {
                return;
            }
            #[cfg(target_os = "android")]
            logcat(record);
            let Ok(mut file) = self.0.lock() else { return };
            let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
            file.write(format_args!(
                "[{}] {}: {}",
                now,
                record.level().as_str().to_lowercase(),
                record.args()
            ));
        }

        fn flush(&self) {
            if let Ok(mut file) = self.0.lock() {
                file.flush();
            }
        }
    }

    static LOGGER: std::sync::OnceLock<FileLogger> = std::sync::OnceLock::new();

    let logger = LOGGER.get_or_init(|| FileLogger(Mutex::new(config::LogFile::default())));
    // A second engine in one process is not an error worth failing over.
    if log::set_logger(logger).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
        // The default hook writes to stderr, which Android discards: a thread
        // that panicked would otherwise vanish without a word.
        #[cfg(target_os = "android")]
        std::panic::set_hook(Box::new(|info| log::error!("{info}")));
    }
}

/// Android discards a process's stderr: logcat is where its log is read.
#[cfg(target_os = "android")]
fn logcat(record: &log::Record) {
    use std::ffi::{CString, c_char, c_int};

    #[link(name = "log")]
    unsafe extern "C" {
        fn __android_log_write(prio: c_int, tag: *const c_char, text: *const c_char) -> c_int;
    }
    // android/log.h: INFO 4, WARN 5, ERROR 6.
    let prio = match record.level() {
        log::Level::Error => 6,
        log::Level::Warn => 5,
        _ => 4,
    };
    let Ok(text) = CString::new(format!("{}", record.args())) else {
        return;
    };
    // SAFETY: both strings are NUL-terminated and outlive the call.
    unsafe { __android_log_write(prio, c"koan".as_ptr(), text.as_ptr()) };
}

/// Where configuration, the library database and downloads live, for a
/// platform whose app directories only the app can name: Android's
/// `Context.filesDir`. Called once, before `KoanEngine::open`.
pub fn set_config_dir(path: String) {
    config::set_config_dir(path);
}

/// The directory `set_config_dir` names, or the platform's default: for a
/// Rust client keeping its own window state beside the configuration.
pub fn config_dir() -> std::path::PathBuf {
    config::config_dir()
}

/// The album sorts that mean something under `filter`, and with a search when
/// `searching`, in the order a menu offers them.
pub fn album_sorts_offered(filter: BrowseFilter, searching: bool) -> Vec<AlbumSort> {
    koan_core::browse::AlbumSort::offered(&filter.into(), searching)
        .into_iter()
        .map(Into::into)
        .collect()
}

/// As `album_sorts_offered`, for the artist browser.
pub fn artist_sorts_offered(filter: BrowseFilter, searching: bool) -> Vec<ArtistSort> {
    koan_core::browse::ArtistSort::offered(&filter.into(), searching)
        .into_iter()
        .map(Into::into)
        .collect()
}

/// The artist sort a listing takes when none is chosen (`ArtistSort::natural`
/// in koan-core): Recently Played's under that filter, best match under a
/// search, by name otherwise.
pub fn natural_artist_sort(filter: BrowseFilter, searching: bool) -> ArtistSort {
    koan_core::browse::ArtistSort::natural(&filter.into(), searching).into()
}

/// The heading `name` sits under in a list of artists by name, grouped by
/// initial: its first letter as the library's collation reads it, capitalised,
/// or `#` for anything without case. Draw a heading per run of the listing,
/// since `#` can be any number of runs.
pub fn name_initial(name: &str) -> char {
    koan_core::helpers::initial(name)
}

/// Whether `NowPlaying::start_failure` says that nothing plays because the
/// server cannot be reached, rather than of a track or an output that failed.
pub fn awaits_server(start_failure: &str) -> bool {
    [NOT_HERE, NOTHING_HERE].contains(&start_failure)
}

/// A review's words as a page quotes them: in quotation marks, ending at a
/// sentence or a word where they run long.
pub fn quotation(words: &str) -> String {
    koan_core::gathered::quotation(words)
}

/// Where a review can be read, or `None` where `url` is only an article that
/// names it.
pub fn review_url(url: &str) -> Option<String> {
    koan_core::gathered::review_url(url).map(str::to_owned)
}

/// A review's score as stars, where it was printed as those.
pub fn stars(rating: &str) -> Option<Stars> {
    koan_core::gathered::stars(rating).map(|s| Stars {
        halves: s.halves,
        of: s.of,
    })
}

/// As `album_sorts_offered`, for the track browser.
pub fn track_sorts_offered(filter: BrowseFilter, searching: bool) -> Vec<TrackBrowseSort> {
    koan_core::browse::TrackSort::offered(&filter.into(), searching)
        .into_iter()
        .map(Into::into)
        .collect()
}

/// A size as koan reads one in the config ("50GB", "500 MB"), in bytes, or
/// `None` when it is not one. So the apps read the cache limit as the core
/// does, without a parser of their own.
pub fn size_in_bytes(text: String) -> Option<u64> {
    config::parse_size_bytes(&text)
}

/// Whether the music of the device in view can be moved to `to` (this
/// device with `None`). `target` is the id of the device controlled, `None`
/// while this one is in view, and `controlled` that device as listed: a
/// target not listed just now is out of reach, and has nothing to move from
/// here. Both ends must play from the same library, and there must be music
/// to move: a queue here, or another device playing or paused and in reach.
/// Moving to the device already in view moves nothing.
pub fn can_move_music(
    to: Option<DeviceInfo>,
    target: Option<String>,
    controlled: Option<DeviceInfo>,
    has_queue: bool,
) -> bool {
    if to.as_ref().map(|d| d.id.as_str()) == target.as_deref() {
        return false;
    }
    if to.as_ref().is_some_and(|d| d.problem.is_some()) {
        return false;
    }
    match (&target, &controlled) {
        (Some(_), None) => return false,
        (Some(_), Some(source)) => {
            if !source.same_library
                || source.state == PlayState::Stopped
                || source.problem.is_some()
            {
                return false;
            }
        }
        (None, _) if !has_queue => return false,
        (None, _) => {}
    }
    to.is_none_or(|d| d.same_library)
}

/// A pairing code as it is being typed, as the device shows it: `XXXX-XXXX`
/// in capitals. Applied to the field on every change, so typing and pasting
/// read the same on every platform.
pub fn format_pair_code(typed: String) -> String {
    koan_core::remote::pair::format_code(&typed)
}

/// The ranges a band edited by hand is held to, and the band types it can
/// be: what an EQ editor clamps to and offers, so it never shows a value a
/// save would change.
pub fn dsp_band_bounds() -> DspBandBounds {
    use koan_core::audio::dsp::edit::{BAND_DB, BAND_HZ, BAND_KINDS, BAND_Q};
    DspBandBounds {
        hz_min: *BAND_HZ.start(),
        hz_max: *BAND_HZ.end(),
        db_min: *BAND_DB.start(),
        db_max: *BAND_DB.end(),
        q_min: *BAND_Q.start(),
        q_max: *BAND_Q.end(),
        kinds: BAND_KINDS
            .iter()
            .map(|k| DspBandKind {
                id: k.id.into(),
                short: k.short.into(),
                name: k.name.into(),
                draggable: k.draggable,
            })
            .collect(),
    }
}

/// The curve `points` pulled toward `db` at `hz` by `brush`: a step of
/// painting a graphic EQ on its graph.
pub fn dsp_paint_curve(points: Vec<DspPoint>, hz: f64, db: f64, brush: DspBrush) -> Vec<DspPoint> {
    let points: Vec<(f64, f64)> = points.iter().map(|p| (p.hz, p.db)).collect();
    koan_core::audio::dsp::edit::paint(&points, hz, db, brush.into())
        .into_iter()
        .map(|(hz, db)| DspPoint { hz, db })
        .collect()
}

/// A band's Q widened or narrowed by a vertical drag of `dy` points from
/// `start`, held to the range a band may have.
pub fn dsp_drag_q(start: f64, dy: f64) -> f64 {
    koan_core::audio::dsp::edit::drag_q(start, dy)
}

/// What an EQ's page offers on a device for the profile `name` of `role`,
/// where the device's correction is `active` and its filters hold the
/// profile where `in_chain`.
pub fn dsp_device_action(
    name: String,
    role: DspRole,
    active: Option<String>,
    in_chain: bool,
) -> DspDeviceAction {
    koan_core::audio::dsp::profiles::DeviceAction::of(
        &name,
        role.into(),
        active.as_deref(),
        in_chain,
    )
    .into()
}

/// The heading over a section of an artist's records.
pub fn release_section_title(section: ReleaseSection) -> String {
    koan_core::helpers::ReleaseSection::from(section)
        .title()
        .into()
}

/// `text` as a QR code, for a platform with no encoder of its own: Android.
/// Absent when the text is too long for one.
pub fn qr_code(text: String) -> Option<QrCode> {
    let code = qrcode::QrCode::with_error_correction_level(text, qrcode::EcLevel::M).ok()?;
    Some(QrCode {
        width: code.width() as u32,
        dark: code
            .to_colors()
            .into_iter()
            .map(|c| c == qrcode::Color::Dark)
            .collect(),
    })
}

impl Drop for KoanEngine {
    /// Wake the state watcher so it notices there is nothing left to watch.
    ///
    /// It waits with no timeout, holding a weak reference precisely so it does
    /// not keep the engine alive — and a thread parked for ever would never
    /// find out that it had gone.
    fn drop(&mut self) {
        koan_core::signal::engine_changed().bump();
        // The figures thread waits on the download store's own signal, with
        // no timeout either.
        self.state.downloads().moved().bump();
    }
}

/// The playhead at each whole second of playback, from the engine
/// (`KoanEngine::clock_stream`): what a time shown on screen moves on, with no
/// timer of the client's own.
pub struct ClockStream {
    state: Weak<state::EngineState>,
    moves: tokio::sync::Mutex<tokio::sync::watch::Receiver<u64>>,
}

impl ClockStream {
    /// The playhead, in milliseconds, at its next whole second while it
    /// plays, or as soon as it is anchored afresh (a seek, a pause, the next
    /// track). Waits through a pause, and past the end of the track until
    /// the next one's anchor. `None` once the engine is gone.
    pub async fn next(&self) -> Option<u64> {
        let mut moves = self.moves.lock().await;
        moves.borrow_and_update();
        let state = self.state.upgrade()?;
        let (anchor, duration) = (state.anchor(), state.duration_ms());
        drop(state);
        let counting = |anchor: &state::Anchor| {
            anchor.playing
                && (duration == 0 || anchor.reckoning(std::time::Instant::now()) < duration)
        };
        match anchor {
            Some(anchor) if counting(&anchor) => {
                let now = std::time::Instant::now();
                let wait = 1000 - anchor.reckoning(now) % 1000;
                // No Tokio reactor drives this future (GPUI's executor and
                // Swift's both poll it), so the timer runs on the runtime's.
                // The sleep is made inside the task: it needs the reactor where
                // it is created, not only where it is polled.
                let waited = offload::cancellable(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(wait)).await
                });
                tokio::select! {
                    _ = waited => {
                        Some(anchor.reckoning(std::time::Instant::now()))
                    }
                    moved = moves.changed() => {
                        moved.ok()?;
                        let anchor = self.state.upgrade()?.anchor()?;
                        Some(anchor.reckoning(std::time::Instant::now()))
                    }
                }
            }
            _ => {
                moves.changed().await.ok()?;
                let anchor = self.state.upgrade()?.anchor()?;
                Some(anchor.reckoning(std::time::Instant::now()))
            }
        }
    }
}

/// How high a playing indicator's bars stand, from the levels a `VizStream`
/// delivers: koan-core's reading (`BarHeights`), each band against its own
/// recent loudest, so every app draws the same bars.
#[derive(Default)]
pub struct BarHeights(parking_lot::Mutex<koan_core::audio::viz::BarHeights>);

impl BarHeights {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// A frame as it arrives: the bars' heights, 0 to 1, low band to high,
    /// or none when they did not move.
    pub fn take(&self, levels: VizLevels) -> Option<Vec<f32>> {
        let heard = koan_core::audio::viz::VizLevels {
            low: levels.low,
            mid: levels.mid,
            high: levels.high,
        };
        self.0
            .lock()
            .take(heard, std::time::Instant::now())
            .map(|heights| heights.to_vec())
    }
}

/// One client's subscription to the levels of whatever it is showing as
/// playing: this device's analyser, or, while another device is controlled,
/// that device's levels over the link (`koan_core::remote::levels`).
///
/// A cursor over the published frame, in the shape `StateStream` already uses:
/// the value is a whole snapshot, so a subscriber that slept through two
/// publishes wants the newest frame rather than the two it missed.
pub struct VizStream {
    /// Weak, so a client's loop ends when the engine goes rather than holding
    /// the analyser up. The loop *is* the subscription.
    viz: Weak<VizSnapshot>,
    /// Whether this device plays: while it does, an engine change counts the
    /// reader again (see `next`).
    player: Weak<SharedPlayerState>,
    inner: tokio::sync::Mutex<Following>,
}

/// Whether this run may write its queue over the saved session. A save
/// before the session was read back would put whatever the player holds in
/// its place: nothing, or a restore half applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SessionGate {
    /// Not read yet, or reading it failed. A queue the person has changed
    /// since (its content moved from `baseline`) is theirs to keep, and is
    /// saved; until then nothing is.
    Unread { baseline: u64 },
    /// Being read and sent to the player: nothing is saved.
    Restoring,
    /// Read and applied, or there was none: every save writes.
    Read,
}

impl SessionGate {
    /// The gate once the player has applied a restore's commands, the
    /// queue's content then being at `content`.
    fn settled(restored: bool, content: u64) -> Self {
        if restored {
            SessionGate::Read
        } else {
            SessionGate::Unread { baseline: content }
        }
    }

    /// Whether a save may write, the queue's content being at `content`.
    fn allows(self, content: u64) -> bool {
        match self {
            SessionGate::Read => true,
            SessionGate::Restoring => false,
            SessionGate::Unread { baseline } => content != baseline,
        }
    }
}

struct Following {
    local: tokio::sync::watch::Receiver<u64>,
    /// Display frames while the controlled device's bars move.
    remote: tokio::sync::watch::Receiver<u64>,
    /// Anything about the engine, the choice of device among it.
    devices: tokio::sync::watch::Receiver<u64>,
    /// Held while another device is controlled: watching it is what has it
    /// send its levels, and dropping this stops them.
    view: Option<koan_core::remote::levels::View>,
}

impl VizStream {
    fn new(viz: &Arc<VizSnapshot>, player: &Arc<SharedPlayerState>) -> Arc<Self> {
        // Counted as a reader from here rather than at the first frame: an
        // analyser parked for want of one would otherwise never publish the
        // frame this is about to wait for.
        viz.touch();
        Arc::new(Self {
            viz: Arc::downgrade(viz),
            player: Arc::downgrade(player),
            inner: tokio::sync::Mutex::new(Following {
                local: viz.subscribe(),
                remote: koan_core::remote::levels::remote().ticks().subscribe(),
                devices: koan_core::signal::engine_changed().subscribe(),
                view: None,
            }),
        })
    }
}

impl VizStream {
    /// The next frame, as three band energies. Waits until there is one.
    ///
    /// `None` once the engine is gone, which ends the caller's loop.
    pub async fn next(&self) -> Option<VizLevels> {
        use koan_core::remote::{devices, levels};
        let mut f = self.inner.lock().await;
        // Counted as a reader once per frame asked for, and again at an
        // engine move only while this device plays: paused, nothing is
        // published, and a touch at every move (the artist walk moves it
        // every second or so) would keep a parked analyser looking thirty
        // times a second for nobody. Playing, a move is the output beginning
        // to play after a lead-in or a stall longer than the analyser waits
        // for a reader, which would otherwise leave it parked with the bars
        // down for the rest of the session.
        let mut touched = false;
        loop {
            let target = devices::target();
            if f.view.as_ref().map(|v| v.target()) != target.as_deref() {
                // The old device let go before the new one is watched, so it
                // is told to stop.
                f.view = None;
                f.view = target.map(|t| levels::remote().view(t));
            }
            // Marked seen *before* the wait, so a frame published between the
            // last answer and this call is returned rather than slept through.
            f.devices.borrow_and_update();
            if f.view.is_some() {
                // Back on this device's own bars, the analyser may have
                // parked meanwhile: counted again then.
                touched = false;
                f.remote.borrow_and_update();
                let Following {
                    remote, devices, ..
                } = &mut *f;
                tokio::select! {
                    tick = remote.changed() => tick.ok()?,
                    moved = devices.changed() => {
                        moved.ok()?;
                        // A link or a connection on the network may have come
                        // up, or the device relinked: ask again where due.
                        levels::remote().ask(false);
                        continue;
                    }
                }
                let playing = devices::target_playhead().is_some_and(|(_, playing)| playing);
                return Some(levels::remote().sample(playing).into());
            }
            let viz = self.viz.upgrade()?;
            let playing = self.player.upgrade().is_some_and(|p| {
                p.playback_state() == koan_core::player::state::PlaybackState::Playing
            });
            if !std::mem::replace(&mut touched, true) || playing {
                viz.touch();
            }
            drop(viz);
            f.local.borrow_and_update();
            let Following { local, devices, .. } = &mut *f;
            tokio::select! {
                frame = local.changed() => {
                    frame.ok()?;
                    return Some(self.viz.upgrade()?.levels().into());
                }
                moved = devices.changed() => moved.ok()?,
            }
        }
    }
}

pub struct KoanEngine {
    state: Arc<SharedPlayerState>,
    tx: Sender<PlayerCommand>,
    /// The analyser's latest frame. Only the three-band summary crosses the
    /// boundary — see `VizStream`.
    viz: Arc<VizSnapshot>,
    /// What the engine publishes and clients read. See `state`.
    out: Arc<state::EngineState>,
    /// Set while the automatic sync is running, so a UI can say so rather than
    /// appearing to do nothing for the minute it takes.
    auto_syncing: Arc<std::sync::atomic::AtomicBool>,
    /// Set while the startup or watched-folder scan is running.
    auto_scanning: Arc<std::sync::atomic::AtomicBool>,
    /// How far the running sync has got, automatic or asked for. Published as
    /// the `Sync` slice.
    sync_progress: SyncMeter,
    /// Raised to stop whichever library task is running. One flag rather than
    /// one per task, because only one runs at a time — they all contend for the
    /// same single database writer.
    cancel_library_task: Arc<std::sync::atomic::AtomicBool>,
    /// The queue's `content_version` as last saved, so a save rewrites the
    /// queue only when its contents moved and otherwise saves the position.
    saved_content: std::sync::atomic::AtomicU64,
    /// Whether this run may write over the saved session: see `SessionGate`.
    session_gate: parking_lot::Mutex<SessionGate>,
    /// Whose saved session this engine reads and writes: its device's files
    /// prefix (`LinkIdentity::files`). Another device on the same config
    /// directory keeps a session of its own.
    session: &'static str,
    /// Each playlist's earlier states, for undo. The queue's own history is
    /// the player's.
    playlist_history: koan_core::playlists::PlaylistHistory,
    /// The pairing this device is waiting on, until `await_pairing` takes it.
    pairing: parking_lot::Mutex<Option<koan_core::remote::pair::Pending>>,
    /// What ends the wait, by the pairing's id.
    pairing_cancel: parking_lot::Mutex<Option<(String, koan_core::remote::pair::Cancel)>>,
    /// The library's reading of the item under the cursor: read once per
    /// track and library version, not on every wake of the state watcher.
    cursor_reading: parking_lot::Mutex<Option<CursorReading>>,
    /// The controlled device's queue as last published: built again only
    /// when that queue or the library moves, not on every change to the
    /// device list.
    remote_queue: parking_lot::Mutex<Option<RemoteQueue>>,
    /// The server sharing this library, while one runs. See `serve`.
    server: parking_lot::Mutex<Option<koan_server::graphql::ApiServer>>,
}

/// What `KoanEngine::remote_queue` holds.
struct RemoteQueue {
    entries: Vec<koan_core::remote::link::LinkQueueEntry>,
    library: u64,
    version: u64,
    items: Vec<QueueItem>,
}

/// What `KoanEngine::cursor_reading` holds.
struct CursorReading {
    /// The item, its tags and the library version it was read against.
    key: (Option<i64>, String, String, u64),
    place: queries::Place,
    credits: koan_core::helpers::RowCredits,
}

/// How far a client's own reckoning of the playhead may drift before it is
/// told again. Two frames of a 60Hz seek bar: below this there is nothing on
/// screen to correct.
const PLAYHEAD_TOLERANCE_MS: u64 = 32;

/// How long a playhead may read the same while playing before it is called
/// held, when this thread next looks. The player wakes it when output should
/// have begun to move (`OUTPUT_START_CHECK`); a stall mid-track is seen at the
/// next wake for anything else.
const PLAYHEAD_STALL: std::time::Duration = std::time::Duration::from_millis(250);

/// The same, for how far a download reaches. The bar it draws is one bar wide
/// and a fifth of a second of audio does not move it.
const SEEKABLE_TOLERANCE_MS: u64 = 200;

/// How long a run of downloads landing is allowed to go before the library
/// says so again. A record is fetched a track at a time a few seconds apart;
/// one reload per track is a reload per few seconds for the length of it.
const LANDING_COALESCE: std::time::Duration = std::time::Duration::from_secs(2);

/// Music sent to another device, not yet known to have arrived.
struct HandedOff {
    left_out: u32,
    /// Where it went; `None` for this device.
    to: Option<String>,
    /// The server's id for the track it should now be on, when known.
    track: Option<String>,
    /// What `to` last reported before the music was sent.
    before: Option<koan_core::remote::link::LinkState>,
    /// For music moved here: the queue entry under this device's cursor
    /// before it was sent.
    cursor_before: Option<QueueItemId>,
    /// The answer to the command that moved it, when it went by a way that
    /// brings one: `None` through the channel when it did not.
    answer: Option<crossbeam_channel::Receiver<Option<koan_core::remote::acks::AckOutcome>>>,
    /// `answer` is the destination's own, to the Play it was sent: done means
    /// the music is there. Otherwise it is from the device asked to send it
    /// on, and only says whether that device did.
    answer_is_arrival: bool,
    /// The source was playing, and plays on if the music was refused.
    was_playing: bool,
}

/// A channel for a command's outcome, and what `send_then` hands it to.
fn outcome_channel() -> (
    koan_core::remote::devices::Then,
    crossbeam_channel::Receiver<Option<koan_core::remote::acks::AckOutcome>>,
) {
    let (tx, rx) = crossbeam_channel::bounded(1);
    (
        Box::new(move |outcome| {
            let _ = tx.send(outcome);
        }),
        rx,
    )
}

impl HandedOff {
    /// Wait for the destination to say it has the music. Sent is not taken:
    /// until it does, the source stays paused with its queue, and the caller
    /// is told the music has not started rather than that it has.
    /// `here` is the entry under this device's cursor and the server's id for
    /// its track, for music moved to this device.
    /// `resume` plays on here when the music was refused.
    fn result(
        &self,
        here: impl Fn() -> Option<(QueueItemId, Option<String>)>,
        resume: impl Fn(),
    ) -> MoveResult {
        use koan_core::remote::acks::AckOutcome;
        use koan_core::remote::devices;
        let not_started = |queued, error| MoveResult {
            left_out: self.left_out,
            started: false,
            queued,
            error,
        };
        if let Some(answer) = &self.answer {
            match answer.recv_timeout(HAND_OFF_ANSWER) {
                Ok(Some(AckOutcome::Done)) if self.answer_is_arrival => {
                    return MoveResult {
                        left_out: self.left_out,
                        started: true,
                        queued: false,
                        error: None,
                    };
                }
                Ok(Some(AckOutcome::Queued)) => return not_started(true, None),
                Ok(Some(
                    AckOutcome::Refused { reason: why } | AckOutcome::Failed { error: why },
                )) => {
                    log::warn!("devices: {:?} did not take the music: {why}", self.to);
                    if self.was_playing {
                        resume();
                    }
                    return not_started(false, Some(why));
                }
                // Asked to send it on, and did: whether it arrived is the
                // destination's to say, below.
                Ok(Some(AckOutcome::Done)) => {}
                // Sent by a way that brings no answer: watch for it instead.
                Ok(None) => {}
                Err(_) if self.answer_is_arrival => return not_started(false, None),
                Err(_) => {}
            }
        }
        let started = self.track.as_deref().is_some_and(|track| match &self.to {
            Some(to) => devices::await_current(to, track, self.before.as_ref(), HAND_OFF_TAKEN),
            None => devices::await_until(
                || arrived_here(self.cursor_before, here(), track),
                HAND_OFF_TAKEN,
            ),
        });
        if !started {
            log::warn!(
                "devices: {:?} has not said it has the music sent to it",
                self.to
            );
        }
        MoveResult {
            left_out: self.left_out,
            started,
            queued: false,
            error: None,
        }
    }
}

/// Whether music moved here has arrived: the cursor is on `track` in an entry
/// that was not under it before. The queue it arrives in is new, so its
/// entries are; a cursor already on that track, in the queue this device kept
/// when it last handed the music on, is not it arriving.
fn arrived_here(
    before: Option<QueueItemId>,
    now: Option<(QueueItemId, Option<String>)>,
    track: &str,
) -> bool {
    now.is_some_and(|(entry, remote)| Some(entry) != before && remote.as_deref() == Some(track))
}

/// How long moving the music waits for the answer to the command that moved
/// it: long enough for every way through (the network, the link, then the
/// server's own wait), so a late answer is still the one acted on.
const HAND_OFF_ANSWER: std::time::Duration = std::time::Duration::from_secs(12);

/// How long moving the music waits for the destination to say it has it.
/// Long enough for a device that needs to sync a track first; a device asleep
/// takes longer, and is reported as not started yet.
const HAND_OFF_TAKEN: std::time::Duration = std::time::Duration::from_secs(8);

/// Constructors for front ends that link the engine as a Rust library and
/// are not reached through uniffi.
impl KoanEngine {
    /// `open`, for the desktop app: this machine's app, as the Mac app was
    /// (`LinkIdentity::desktop`). `device_name` is as for `open`; on iOS the
    /// system's name for the phone, which the hostname is not.
    pub async fn open_desktop(device_name: Option<String>) -> Result<Arc<Self>, KoanError> {
        Self::start_desktop(device_name, |_| {}).await
    }

    /// `open_desktop`, begun by this call rather than by the future's first
    /// poll, telling `opened` from the opening thread. For a launch that may
    /// have no user interface to await it: iOS can start the app with no
    /// scene, for a Live Activity's button or a background push.
    pub fn start_desktop(
        device_name: Option<String>,
        opened: impl FnOnce(&Arc<Self>) + Send + 'static,
    ) -> impl Future<Output = Result<Arc<Self>, KoanError>> + Send + 'static {
        offload::offload(move || {
            init_logging();
            koan_core::gathered::show();
            let identity = match device_name.clone() {
                Some(_) => koan_core::remote::link::LinkIdentity::this_device(device_name.clone()),
                None => koan_core::remote::link::LinkIdentity::desktop(),
            };
            let engine = Self::build(device_name, identity)?;
            // A phone keeps the store's quarter second: each reading wakes
            // every client of the figures, and the rings glide between them.
            #[cfg(not(target_os = "ios"))]
            engine
                .state
                .downloads()
                .set_reading_gap(DESKTOP_READING_GAP);
            opened(&engine);
            Ok(engine)
        })
    }
}

/// How often the desktop app's engine takes a download reading: about 15 a
/// second, for the rings and bars it glides between readings on the GPU.
/// Other front ends, the same app on iOS among them, keep the store's
/// default, a quarter second, since each reading wakes every client of the
/// figures, and on a phone that is battery.
#[cfg(not(target_os = "ios"))]
const DESKTOP_READING_GAP: std::time::Duration = std::time::Duration::from_millis(66);

/// Calls for front ends that link the engine as a Rust library, not reached
/// through uniffi.
impl KoanEngine {
    /// `import_files` with paths as the platform names them: a drop or an
    /// argument on Linux may not be UTF-8, and a string would change it.
    pub async fn import_paths(
        self: Arc<Self>,
        paths: Vec<PathBuf>,
    ) -> Result<ImportSummary, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let result = koan_core::index::scanner::import_paths(&db, &paths);
            self.bump_library();
            Ok(ImportSummary {
                track_ids: result.track_ids,
                added: result.added as u32,
                updated: result.updated as u32,
                errors: result
                    .errors
                    .into_iter()
                    .map(|(p, e)| format!("{}: {e}", p.display()))
                    .collect(),
            })
        })
        .await
    }

    /// `album_cover_art`, with a remote cover's request cancelled when the
    /// returned future is dropped: the desktop app drops it as the cover
    /// scrolls out of view, so the request stops on its connection and its
    /// place goes to a cover on screen. Local covers are read as
    /// `album_cover_art` reads them.
    pub async fn album_cover_art_cancellable(
        self: Arc<Self>,
        album_id: i64,
        size: Option<u32>,
    ) -> Result<Option<CoverArt>, KoanError> {
        let engine = self.clone();
        let row = offload::offload(move || {
            queries::cover_track_for_album(&engine.db()?.conn, album_id).map_err(db_err)
        })
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let remote = (row.path.is_none() && row.cached_path.is_none())
            .then(|| row.remote_id.clone())
            .flatten();
        let Some(remote_id) = remote else {
            let engine = self.clone();
            return offload::offload(move || engine.cover_art_of(Some(row), size)).await;
        };
        // Building a client blocks (and panics inside a tokio runtime), so it
        // is made off the caller's thread.
        // The server the client is for, read with it: the cover is kept
        // under it even if another is signed in before it arrives.
        let client = offload::offload(|| {
            let cfg = Config::cached();
            if !cfg.remote.enabled {
                return Ok(None);
            }
            koan_core::helpers::subsonic_client(&cfg)
                .map(|client| Some((client, cfg.remote.url.clone())))
                .ok_or_else(|| KoanError::Remote {
                    message: koan_core::helpers::remote_unavailable(&cfg),
                })
        })
        .await?;
        let Some((client, server)) = client else {
            return Ok(None);
        };
        let track_id = row.id;
        // A cover kept on this device, read off the engine's pool, before any
        // request.
        let kept = {
            let id = remote_id.clone();
            offload::offload(move || koan_core::remote::covers::kept(&Config::cached(), &id, size))
                .await
        };
        if let Some(data) = kept {
            return Self::remote_cover(track_id, Ok(data));
        }
        let answer = offload::cancellable(async move {
            let answer = client.get_cover_art_cancellable(&remote_id, size).await;
            if let Ok(data) = &answer {
                koan_core::remote::covers::keep_later(server, remote_id, size, data.clone());
            }
            answer
        })
        .await
        .ok_or_else(|| KoanError::Remote {
            message: "cover request cancelled".into(),
        })?;
        Self::remote_cover(track_id, answer)
    }
}

impl KoanEngine {
    /// Spawns the player thread and opens the library. One per process.
    /// `device_name` is what this device calls itself to the account's other
    /// devices; without one, the hostname. Named rather than primary: Kotlin
    /// has no async primary constructors.
    pub async fn open(device_name: Option<String>) -> Result<Arc<Self>, KoanError> {
        offload::offload(move || {
            // Before the identity, which logs when it cannot keep the id.
            init_logging();
            let identity = koan_core::remote::link::LinkIdentity::this_device(device_name.clone());
            Self::build(device_name, identity)
        })
        .await
    }
    // --- Transport ---------------------------------------------------------

    /// Move the cursor to `queue_item_id` and start playing it.
    pub fn play(
        self: Arc<Self>,
        queue_item_id: String,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || self.send(PlayerCommand::Play(parse_qid(&queue_item_id)?)))
    }

    /// The app is in front again, perhaps after iOS suspended it: link now,
    /// prove every connection is alive and look at the network afresh, so
    /// the other devices are there the moment it opens. See
    /// `koan_core::remote::devices::resume`.
    pub fn link_nudge(&self) {
        koan_core::remote::devices::resume();
    }

    /// The device's network changed: Android's default network, or the
    /// Apple apps' path, came or went.
    /// Connections to the server start afresh and an unanswered server is
    /// tried now. See `koan_core::helpers::network_changed`.
    pub fn network_changed(&self) {
        koan_core::helpers::network_changed();
    }

    /// The app went to the background, or came back. In the background
    /// nothing runs that nobody asked for — see `koan_core::quiet`.
    pub fn set_background(&self, background: bool) {
        koan_core::quiet::set_background(background);
    }

    /// Whether the app is playing: a phone playing in the background stays
    /// findable on the network, one paused in the background does not.
    pub fn set_playing(&self, playing: bool) {
        koan_core::quiet::set_playing(playing);
    }

    /// Stay awake in the background until `release_awake`: for a push, while
    /// the link takes what the server kept.
    pub fn hold_awake(&self) {
        koan_core::quiet::hold();
    }

    pub fn release_awake(&self) {
        koan_core::quiet::release();
    }

    /// Write to koan's log, beside the engine's own lines: for events only the
    /// app sees, such as an audio interruption, where the order relative to
    /// what the engine did is the whole point.
    pub fn log_note(&self, message: String) {
        log::info!("app: {message}");
    }

    /// The accounts on this server that may control this device.
    pub fn device_shares(&self) -> Vec<String> {
        koan_core::remote::devices::shares()
    }

    /// Let the account `grantee` control this device, or with `allow` false
    /// stop letting it: playback and the queue, nothing of this account. The
    /// list in `device_shares` follows once the server has it.
    pub fn share_device(&self, grantee: String, allow: bool) -> Result<(), KoanError> {
        koan_core::remote::devices::share(&grantee, allow)
            .map_err(|message| KoanError::Remote { message })
    }

    /// Where Apple's push service reaches this app, as the OS issued it. It
    /// goes to kōan's push relay alone; servers get the relay's handles.
    /// `sandbox` for a development build.
    pub fn set_push_token(&self, token: String, sandbox: bool) {
        koan_core::remote::link::set_push_token(token, sandbox);
    }

    /// A notification the person tapped: `claim` is what it carried under
    /// `koan-e2e`, and `from` the slot the relay stamped on it (`koan-from`),
    /// which names the server. The link to that server sends it, and the
    /// server sends down the command it kept for it; links now if it is not
    /// up.
    pub fn claim_notification(&self, claim: String, from: Option<String>) {
        koan_core::remote::link::claim(claim, from);
    }

    /// Let the app attest this install for the push relay: App Attest, which
    /// only it can reach. See `koan_core::remote::relay`.
    pub fn set_push_attester(&self, attester: Arc<dyn PushAttester>) {
        koan_core::remote::relay::set_attester(Arc::new(AttesterBridge(attester)));
    }

    pub fn pause(self: Arc<Self>) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || self.send(PlayerCommand::Pause))
    }

    pub fn resume(self: Arc<Self>) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || self.send(PlayerCommand::Resume))
    }

    pub fn stop(self: Arc<Self>) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || self.send(PlayerCommand::Stop))
    }

    /// Ask this device's output again while it is still opening
    /// (`NowPlaying::output_wait`).
    pub fn retry_output_open(
        self: Arc<Self>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || self.send_local(PlayerCommand::RetryOutput))
    }

    /// Stop waiting for this device's output: the system's default in place
    /// of a device that would not open, or stopped.
    pub fn cancel_output_open(
        self: Arc<Self>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || self.send_local(PlayerCommand::CancelOutput))
    }

    /// Space-bar behaviour: pause when playing, resume otherwise.
    pub fn toggle_play_pause(
        self: Arc<Self>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            let playing = match koan_core::remote::devices::target_device() {
                Some(d) => d.state.is_some_and(|s| s.playing),
                None => self.state.wants_to_play(),
            };
            if playing {
                self.send(PlayerCommand::Pause)
            } else {
                self.send(PlayerCommand::Resume)
            }
        })
    }

    pub fn next(self: Arc<Self>) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || self.send(PlayerCommand::NextTrack))
    }

    pub fn previous(
        self: Arc<Self>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || self.send(PlayerCommand::PrevTrack))
    }

    /// Shuffle on or off, here or on the device being controlled. On, the
    /// tracks yet to play this pass play in a random order; the queue itself
    /// never moves.
    pub fn set_shuffle(
        self: Arc<Self>,
        on: bool,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || self.send(PlayerCommand::SetShuffle(on)))
    }

    /// What follows a track at its end, here or on the device being
    /// controlled.
    pub fn set_repeat(
        self: Arc<Self>,
        mode: RepeatMode,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || self.send(PlayerCommand::SetRepeat(mode.into())))
    }

    /// Stop playback after a while or at the end of the track or record,
    /// fading out and pausing, here or on the device being controlled.
    pub fn set_sleep_timer(
        self: Arc<Self>,
        timer: SleepTimer,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || self.send(PlayerCommand::SetSleepTimer(Some(timer.into()))))
    }

    pub fn cancel_sleep_timer(
        self: Arc<Self>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || self.send(PlayerCommand::SetSleepTimer(None)))
    }

    /// Sent on the ordered lane; nothing is shown until the player, or the
    /// device being controlled, says where it is. The future resolves once
    /// the command is sent: for another device, the most a client can know
    /// of it until that device reports. Like every command, it takes its
    /// place on the lane as it is called, so commands keep the order they
    /// were made in.
    pub fn seek(
        self: Arc<Self>,
        position_ms: u64,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            let remote = koan_core::remote::devices::target().is_some();
            let sent = self.send(PlayerCommand::Seek(position_ms));
            // Never reached this device's player, so answered here: the
            // playhead stays where it was.
            if sent.is_err() && !remote {
                self.state.seek_answered();
            }
            sent
        })
    }

    /// How many seeks the player in view has answered: a Playhead slice whose
    /// `seek` is past this answers a seek asked for after it was read. While
    /// another device is controlled it is that one's, as last reported, and
    /// `None` when its koan is too old to say.
    pub fn seeks(&self) -> Option<u64> {
        match koan_core::remote::devices::target() {
            None => Some(self.state.seeks()),
            Some(id) => koan_core::remote::devices::last_report(&id)?.seeks,
        }
    }

    // --- Observable state --------------------------------------------------

    /// Follow the engine's state.
    ///
    /// The one way a client learns anything changed. Each answer is a batch of
    /// whole slices — see `state` for why they are snapshots and why the
    /// cursor cannot lose one. A fresh stream's first answer is the entire
    /// state, so there is nothing to seed from separately.
    pub fn observe(&self) -> Arc<state::StateStream> {
        state::StateStream::new(&self.out)
    }

    /// `observe`, for a client that reads only what the phone's Live Activity
    /// shows: the `Devices`, `Playback`, `Playhead` and `Renderers` slices.
    pub fn observe_activity(&self) -> Arc<state::StateStream> {
        state::StateStream::activity(&self.out)
    }

    /// `observe`, for a client that reads only the downloads: the
    /// `Transfers`, `Figures` and `Connection` slices. What the iOS app's
    /// background task follows, with no queue crossing to it.
    pub fn observe_transfers(&self) -> Arc<state::StateStream> {
        state::StateStream::transfers(&self.out)
    }

    /// Forget the transfers that have already settled. Running ones are left
    /// alone — stopping one is a different verb.
    pub fn clear_settled_downloads(&self) {
        if koan_core::remote::devices::target().is_none() {
            self.state.downloads().clear_settled();
        }
    }

    /// The byte counts of every transfer still going, read now.
    ///
    /// For a client drawing progress at its display's rate, which the `Figures`
    /// slice is not: it moves when a rate sample is taken, a few times a
    /// second. Synchronous because a display link has a frame to fill and no
    /// time to await one; it holds the download list's read lock for one pass
    /// over a few dozen entries and touches nothing else.
    pub fn transfer_readings(&self) -> Vec<TransferFigure> {
        if koan_core::remote::devices::target().is_some() {
            return self.out.active_figures();
        }
        self.state
            .downloads()
            .readings()
            .iter()
            .map(TransferFigure::reading)
            .collect()
    }

    /// Whether the player is playing, read from the engine now. For code that
    /// runs with the app in the background, where the mirror, refreshed for
    /// what is on screen, can still say what it said before.
    pub fn is_playing(&self) -> bool {
        self.state.playback_state() == koan_core::player::state::PlaybackState::Playing
    }

    /// Playing here, or to play as soon as a track being waited for arrives.
    pub fn wants_to_play(&self) -> bool {
        self.state.wants_to_play()
    }

    /// Follow the spectrum, one message per analysed frame.
    ///
    /// The analyser is the clock. It runs at the rate the display asks for
    /// (see `set_viz_fps`), publishes a frame when it has one, and publishes
    /// nothing at all when the play head has stopped and the bars have fallen
    /// — so a paused koan delivers no messages, wakes nothing, and the thread
    /// that would have produced them is parked rather than looping.
    pub fn viz_stream(&self) -> Arc<VizStream> {
        VizStream::new(&self.viz, &self.state)
    }

    /// The playhead's whole seconds as it plays, for a client that shows the
    /// time: the engine wakes it at each, and while paused or with no
    /// subscriber nothing runs.
    pub fn clock_stream(&self) -> Arc<ClockStream> {
        Arc::new(ClockStream {
            state: Arc::downgrade(&self.out),
            moves: tokio::sync::Mutex::new(self.out.anchor_moves()),
        })
    }

    /// Follow the spectrum as keyframes, for a client that draws the bars
    /// on the GPU and moves them between frames itself (the kōan GUI app):
    /// the analyser runs at the rate koan chooses for keyframes, which is far
    /// below a display's, and the client never names a rate.
    pub fn viz_keyframes(&self) -> Arc<VizStream> {
        self.set_viz_fps(VIZ_KEYFRAMES);
        VizStream::new(&self.viz, &self.state)
    }

    /// Run the analyser at the refresh rate of the display it is drawn on.
    ///
    /// koan cannot know that rate and a window can: 60 on one panel, 120 on
    /// another, and it changes when the window is dragged between them. One
    /// atomic store — the analyser picks it up on its next pass, and nothing
    /// wakes for it.
    pub fn set_viz_fps(&self, fps: u8) {
        self.viz.set_fps(fps);
        koan_core::remote::levels::remote().set_fps(fps);
    }

    // --- Queue mutation ----------------------------------------------------

    /// Put the tracks `sources` name in the queue at `placement`. Returns the
    /// new queue item IDs.
    ///
    /// The sources are resolved here, on the command lane, so a command that
    /// names an artist takes its place in line the moment it is made rather
    /// than once its tracks have been read. Sources that come to nothing
    /// playable (a playlist with nothing downloaded while offline, a record a
    /// rescan removed) leave the queue as it was and fail with `NotFound`.
    pub fn queue(
        self: Arc<Self>,
        sources: Vec<TrackSet>,
        placement: Placement,
    ) -> impl Future<Output = Result<Vec<String>, KoanError>> + Send + 'static {
        offload::sequenced(move || {
            let db = self.db()?;
            let track_ids = self.resolve_sources(&db, &sources)?;
            let queued = self.place(&db, &track_ids, placement)?;
            if queued.is_empty() {
                return Err(KoanError::NotFound {
                    message: "nothing there can be played".into(),
                });
            }
            Ok(queued)
        })
    }

    /// Append tracks. Starts playback if the player was stopped, and kicks off
    /// downloads for anything remote. Returns the new queue item IDs.
    pub fn add_to_queue(
        self: Arc<Self>,
        track_ids: Vec<i64>,
    ) -> impl Future<Output = Result<Vec<String>, KoanError>> + Send + 'static {
        offload::sequenced(move || {
            self.db()
                .and_then(|db| self.place(&db, &track_ids, Placement::Append))
        })
    }

    /// Replace the queue, starting at `start_at` (default: the first track),
    /// and play it in order, or `shuffled` into a random order from its top,
    /// with shuffle play and repeat off: a play from a play button starts as
    /// asked whatever the modes were.
    ///
    /// The index is part of the command rather than a follow-up `play` because
    /// two commands means the first track audibly starts before the jump lands:
    /// clicking track nine of an album flashed track one as playing first.
    /// An index past the end starts at the beginning.
    pub fn replace_queue(
        self: Arc<Self>,
        track_ids: Vec<i64>,
        start_at: Option<u32>,
        shuffled: bool,
    ) -> impl Future<Output = Result<Vec<String>, KoanError>> + Send + 'static {
        offload::sequenced(move || {
            // Asked for by name: replacing the queue with nothing clears it.
            if track_ids.is_empty() {
                self.send(PlayerCommand::ClearPlaylist)?;
                return Ok(Vec::new());
            }
            let db = self.db()?;
            self.place(&db, &track_ids, Placement::Replace { start_at, shuffled })
        })
    }

    /// Replace the queue with the tracks `uids` name and play from the one at
    /// `start_at`, as `replace_queue` does. What a tap on a page's row sends:
    /// a row id the page holds can name another track once a sync has
    /// deleted its own, and a uid cannot. Refused when the track tapped is
    /// gone; the others that are gone are left out.
    pub fn play_uids(
        self: Arc<Self>,
        uids: Vec<String>,
        start_at: u32,
    ) -> impl Future<Output = Result<Vec<String>, KoanError>> + Send + 'static {
        offload::sequenced(move || {
            let db = self.db()?;
            let (track_ids, start_at) = resolve_uids(&db, &uids, start_at as usize)?;
            self.place(
                &db,
                &track_ids,
                Placement::Replace {
                    start_at: Some(start_at as u32),
                    shuffled: false,
                },
            )
        })
    }

    /// Insert after an existing item — what a drop between two rows means.
    pub fn insert_after(
        self: Arc<Self>,
        track_ids: Vec<i64>,
        after_queue_item_id: String,
    ) -> impl Future<Output = Result<Vec<String>, KoanError>> + Send + 'static {
        offload::sequenced(move || {
            let db = self.db()?;
            self.place(
                &db,
                &track_ids,
                Placement::After {
                    queue_item_id: after_queue_item_id,
                },
            )
        })
    }

    /// Removed as one undo step, however many IDs are passed.
    pub fn remove_from_queue(
        self: Arc<Self>,
        queue_item_ids: Vec<String>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            let ids = parse_qids(&queue_item_ids)?;
            self.send(PlayerCommand::RemoveFromPlaylistBatch(ids))
        })
    }

    /// Reorder. `after` puts the items below the target rather than above.
    pub fn move_in_queue(
        self: Arc<Self>,
        queue_item_ids: Vec<String>,
        target_queue_item_id: String,
        after: bool,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            let ids = parse_qids(&queue_item_ids)?;
            let target = parse_qid(&target_queue_item_id)?;
            self.send(PlayerCommand::MoveItemsInPlaylist { ids, target, after })
        })
    }

    /// Shuffle what follows the cursor, or the whole queue when there is
    /// none, as one undo step. Distinct from shuffle play mode, which
    /// leaves the queue's order alone.
    pub fn shuffle_queue(
        self: Arc<Self>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || self.send(PlayerCommand::ShuffleUpcoming))
    }

    pub fn clear_queue(
        self: Arc<Self>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || self.send(PlayerCommand::ClearPlaylist))
    }

    /// Take back the last edit to a playlist, or to the queue when none is
    /// named.
    pub fn undo(
        self: Arc<Self>,
        playlist_id: Option<i64>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        match playlist_id {
            Some(id) => self.step_playlist(id, true).boxed(),
            None => offload::sequenced(move || self.send(PlayerCommand::Undo)).boxed(),
        }
    }

    /// Put back the last edit taken back, to a playlist or the queue.
    pub fn redo(
        self: Arc<Self>,
        playlist_id: Option<i64>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        match playlist_id {
            Some(id) => self.step_playlist(id, false).boxed(),
            None => offload::sequenced(move || self.send(PlayerCommand::Redo)).boxed(),
        }
    }

    // --- Library -----------------------------------------------------------

    /// The library's artists, narrowed by `search`.
    ///
    /// Whole, not paged. This is an in-process call, and a library's artists
    /// are a bounded set — a few thousand records marshalled once beats a
    /// client that has to know how far it has scrolled.
    pub async fn artists(
        self: Arc<Self>,
        search: Option<String>,
        filter: BrowseFilter,
    ) -> Result<Vec<Artist>, KoanError> {
        self.artist_listing(search, filter, None).await
    }

    /// As `artists`, ordered by `sort`; with none, Recently Played's order
    /// under that filter, else the closest match to `search`, else by name.
    pub async fn artist_listing(
        self: Arc<Self>,
        search: Option<String>,
        filter: BrowseFilter,
        sort: Option<ArtistSort>,
    ) -> Result<Vec<Artist>, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let filter = filter.into();
            let sort = sort.map_or_else(
                || koan_core::browse::ArtistSort::natural(&filter, search.is_some()),
                Into::into,
            );
            let rows = queries::list_artists(
                &db.conn,
                &koan_core::browse::artists(&filter, search.as_deref(), sort),
            )
            .map_err(db_err)?;
            Ok(rows.into_iter().map(Artist::from).collect())
        })
        .await
    }

    pub async fn artist(self: Arc<Self>, artist_id: i64) -> Result<Option<Artist>, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            Ok(queries::get_artist(&db.conn, artist_id)
                .map_err(db_err)?
                .map(Artist::from))
        })
        .await
    }

    /// The library's albums, narrowed by `search` and `filter` and ordered by
    /// `sort`.
    ///
    /// Both run in SQL. A client that narrows or sorts what it has already been
    /// handed pays to read and marshal every album in the library on each
    /// keystroke, and has to reimplement in its own language an answer the
    /// database already knows.
    ///
    /// Whole, not paged, for the reason [`Self::artists`] gives.
    ///
    /// `seed` fixes the shuffle under [`AlbumSort::Random`] and is ignored by
    /// every other sort, so that narrowing a shuffled listing does not deal it
    /// again. A new seed is a new shuffle, which is what a reshuffle asks for.
    pub async fn albums(
        self: Arc<Self>,
        artist_id: Option<i64>,
        sort: AlbumSort,
        seed: i64,
        search: Option<String>,
        filter: BrowseFilter,
    ) -> Result<Vec<Album>, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let filter = filter.into();
            let rows = queries::list_albums(
                &db.conn,
                &queries::AlbumQuery {
                    artist_id,
                    ..koan_core::browse::albums(&filter, search.as_deref(), sort.into(), seed)
                },
            )
            .map_err(db_err)?;
            Ok(decorate_albums(&db, rows))
        })
        .await
    }

    /// The records an artist features on and is not the album artist of, as
    /// their page orders their own: the "Features on" below them.
    pub async fn artist_features(self: Arc<Self>, artist_id: i64) -> Result<Vec<Album>, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let rows = queries::list_albums(
                &db.conn,
                &queries::AlbumQuery {
                    features_of: Some(artist_id),
                    order: queries::AlbumOrder::YearDesc,
                    filter: offline_filter(),
                    ..Default::default()
                },
            )
            .map_err(db_err)?;
            Ok(decorate_albums(&db, rows))
        })
        .await
    }

    /// What the browsers' codec and genre filters offer.
    pub async fn browse_choices(self: Arc<Self>) -> Result<BrowseChoices, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            Ok(BrowseChoices {
                codecs: queries::album_codecs(&db.conn).map_err(db_err)?,
                genres: queries::genres(&db.conn, GENRES_OFFERED).map_err(db_err)?,
            })
        })
        .await
    }

    pub async fn album(self: Arc<Self>, album_id: i64) -> Result<Option<Album>, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            Ok(decorate_album(
                &db,
                queries::get_album(&db.conn, album_id).map_err(db_err)?,
            ))
        })
        .await
    }

    /// Everything a record's page shows, in one call.
    ///
    /// One round trip and one pooled connection per click. As two parallel
    /// calls it would take two connections, and whenever the pool has to open
    /// one (schema DDL and a WAL checkpoint) a click costs about 300ms.
    pub async fn album_page(self: Arc<Self>, album_id: i64) -> Result<AlbumPage, KoanError> {
        offload::offload(move || {
            let waited = std::time::Instant::now();
            let db = self.db()?;
            let pool = waited.elapsed();

            let queried = std::time::Instant::now();
            let album =
                decorate_album(&db, queries::get_album(&db.conn, album_id).map_err(db_err)?);
            let rows = queries::tracks_for_album(&db.conn, album_id).map_err(db_err)?;
            let tracks = self.decorate(&db, rows);
            let query = queried.elapsed();

            // A canary, not tracing. These are two indexed reads and they take
            // well under a millisecond; anything near a frame means something
            // else had the database, and which half stalled is the whole
            // question when it happens.
            if pool + query > std::time::Duration::from_millis(50) {
                log::warn!("slow album page {album_id}: pool {pool:?}, query {query:?}");
            }
            Ok(AlbumPage { album, tracks })
        })
        .await
    }

    /// An album's tracks, or an artist's, in running order: by release, then
    /// disc and track. One of the two is required; the track browser is
    /// `track_listing`.
    pub async fn tracks(
        self: Arc<Self>,
        album_id: Option<i64>,
        artist_id: Option<i64>,
    ) -> Result<Vec<Track>, KoanError> {
        offload::offload(move || self.tracks_blocking(album_id, artist_id)).await
    }

    /// A page of the track browser: the library's tracks narrowed by `search`
    /// (the full-text index, as search's tracks are) and `filter`, ordered by
    /// `sort`, with how many pass in all. Paged, unlike the album and artist
    /// listings: a library has tens of thousands of tracks. `filter.lossless`
    /// does not apply to tracks.
    pub async fn track_listing(
        self: Arc<Self>,
        sort: TrackBrowseSort,
        search: Option<String>,
        filter: BrowseFilter,
        limit: u32,
        offset: u32,
    ) -> Result<TrackListing, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let listing = koan_core::browse::tracks(&filter.into(), search.as_deref(), sort.into());
            let (rows, total) = listing
                .page_counted(&db.conn, limit, offset)
                .map_err(db_err)?;
            Ok(TrackListing {
                tracks: self.decorate(&db, rows),
                total,
            })
        })
        .await
    }

    pub async fn track(self: Arc<Self>, track_id: i64) -> Result<Option<Track>, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let Some(row) = queries::get_track_row(&db.conn, track_id).map_err(db_err)? else {
                return Ok(None);
            };
            Ok(self.decorate(&db, vec![row]).into_iter().next())
        })
        .await
    }

    /// Everything known about a track, for its info view. `None` for a track
    /// that is not in the library.
    pub async fn track_details(
        self: Arc<Self>,
        track_id: i64,
    ) -> Result<Option<TrackDetails>, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let Some(row) = queries::get_track_row(&db.conn, track_id).map_err(db_err)? else {
                return Ok(None);
            };
            let Some(track) = self.decorate(&db, vec![row]).into_iter().next() else {
                return Ok(None);
            };
            let uid = queries::uids_for(&db.conn, queries::UidKind::Track, [track_id])
                .map_err(db_err)?
                .remove(&track_id);
            let sources = queries::sources_of_track(&db.conn, track_id)
                .map_err(db_err)?
                .into_iter()
                .map(Into::into)
                .collect();
            let replay_gain = track
                .path
                .as_deref()
                .and_then(|p| koan_core::audio::replaygain::read_tags(std::path::Path::new(p)).ok())
                .map(|rg| {
                    [
                        (
                            "Track gain",
                            rg.track_gain_db.map(|g| format!("{g:+.2} dB")),
                        ),
                        ("Track peak", rg.track_peak.map(|p| format!("{p:.6}"))),
                        (
                            "Album gain",
                            rg.album_gain_db.map(|g| format!("{g:+.2} dB")),
                        ),
                        ("Album peak", rg.album_peak.map(|p| format!("{p:.6}"))),
                    ]
                    .into_iter()
                    .filter_map(|(name, value)| {
                        value.map(|value| InfoField {
                            name: name.into(),
                            value,
                        })
                    })
                    .collect()
                })
                .unwrap_or_default();
            Ok(Some(TrackDetails {
                track,
                uid,
                sources,
                replay_gain,
            }))
        })
        .await
    }

    /// FTS5 search across title, artist, album, genre.
    pub async fn search(
        self: Arc<Self>,
        query: String,
        limit: u32,
    ) -> Result<Vec<Track>, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let filter = queries::TrackFilter {
                search: Some(query),
                on_device: offline(),
                ..Default::default()
            };
            let rows = queries::filter_tracks(
                &db.conn,
                &filter,
                queries::TrackOrder::ArtistAlbumDiscTrack,
                false,
                limit,
                0,
            )
            .map_err(db_err)?;
            Ok(self.decorate(&db, rows))
        })
        .await
    }

    /// Fuzzy match — what the command palette wants. Ranked, best first, as
    /// every fuzzy search is (`queries::fuzzy_rank`).
    pub async fn fuzzy_search(
        self: Arc<Self>,
        query: String,
        kind: SearchKind,
        limit: u32,
    ) -> Result<Vec<FuzzyMatch>, KoanError> {
        offload::offload(move || {
            let corpus = queries::corpus(
                &self.db()?.conn,
                match kind {
                    SearchKind::Track => queries::CorpusKind::Track,
                    SearchKind::Album => queries::CorpusKind::Album,
                    SearchKind::Artist => queries::CorpusKind::Artist,
                },
            )
            .map_err(db_err)?;
            Ok(queries::fuzzy_rank(&corpus, &query)
                .into_iter()
                .take(limit as usize)
                .map(|(_, i)| FuzzyMatch {
                    id: corpus[i].0,
                    name: corpus[i].1.clone(),
                    kind,
                })
                .collect())
        })
        .await
    }

    pub async fn random_tracks(
        self: Arc<Self>,
        count: u32,
        artist_id: Option<i64>,
    ) -> Result<Vec<Track>, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let rows = queries::random_tracks(&db.conn, count, artist_id).map_err(db_err)?;
            Ok(self.decorate(&db, rows))
        })
        .await
    }

    pub async fn library_stats(self: Arc<Self>) -> Result<Stats, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            Ok(queries::library_stats(&db.conn).map_err(db_err)?.into())
        })
        .await
    }

    /// Raw image bytes — no base64 round trip, unlike the GraphQL surface,
    /// which has to encode because JSON can't carry binary.
    ///
    /// Embedded tags first, then the remote server. A library synced from
    /// Navidrome has no local files to read art out of, so without the remote
    /// fallback every album is blank. `size` requests a thumbnail; the grid
    /// wants one, the now-playing pane doesn't. Hits the network on the remote
    /// path.
    pub async fn cover_art(
        self: Arc<Self>,
        track_id: i64,
        size: Option<u32>,
    ) -> Result<Option<CoverArt>, KoanError> {
        offload::offload(move || {
            let row = queries::get_track_row(&self.db()?.conn, track_id).map_err(db_err)?;
            self.cover_art_of(row, size)
        })
        .await
    }

    /// Whether the device is on a metered or constrained network, or saving
    /// power. Fetching covers ahead waits while it is; playback and what a
    /// page asks for do not.
    pub fn set_network_constrained(&self, constrained: bool) {
        koan_core::remote::covers::set_constrained(constrained);
    }

    /// Stop fetching covers ahead, keeping what was fetched, until the
    /// setting is turned on again or the app starts again.
    pub fn stop_cover_preload(&self) {
        koan_core::remote::covers::stop();
    }

    /// How many cover requests to a server may run at once. The phone apps
    /// keep the engine's default; the desktop app bounds its own fetches by
    /// what is on screen and sets this to its ceiling.
    pub fn set_cover_fetch_limit(&self, limit: u32) {
        koan_core::remote::client::set_cover_fetch_limit(limit as usize);
    }

    /// The record's artwork, asked for by the record.
    ///
    /// Every track on an album shares its cover, so the track whose art stands
    /// for the album is resolved in SQL, in the same call that returns the
    /// bytes. A client never lists the album's tracks just to find one id.
    pub async fn album_cover_art(
        self: Arc<Self>,
        album_id: i64,
        size: Option<u32>,
    ) -> Result<Option<CoverArt>, KoanError> {
        offload::offload(move || {
            let row = queries::cover_track_for_album(&self.db()?.conn, album_id).map_err(db_err)?;
            self.cover_art_of(row, size)
        })
        .await
    }

    /// Why the configured server cannot be used, if it cannot: no credential,
    /// or one the server has refused since.
    ///
    /// `None` means there is nothing to say: either no server is configured, or
    /// the one that is works. A client should not have to watch playback fail
    /// and artwork come back empty to work out that it is signed out — the
    /// engine already knows, and every front end asks the same question. A
    /// refusal heard later reaches the app as `ConnectionInfo::sign_in_refused`.
    pub async fn remote_problem(self: Arc<Self>) -> Option<String> {
        offload::offload(move || koan_core::helpers::remote_problem(&Config::cached())).await
    }

    /// Cached lyrics only — this never hits the network, so it is safe to call
    /// from a view body's task without stalling on LRCLIB.
    pub async fn lyrics(self: Arc<Self>, track_id: i64) -> Result<Option<Lyrics>, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            Ok(queries::get_cached_lyrics(&db.conn, track_id)
                .map_err(db_err)?
                .map(|cached| koan_core::lyrics::Lyrics::from(cached).into()))
        })
        .await
    }

    /// Cache, then LRCLIB. Hits the network on a miss; `lyrics()` answers from
    /// the cache alone and returns without one.
    pub async fn fetch_lyrics(self: Arc<Self>, track_id: i64) -> Result<Option<Lyrics>, KoanError> {
        use koan_core::lyrics::{self, CacheLookup};
        offload::offload(move || {
            // The connection goes back to the pool while LRCLIB answers.
            let (row, cached) = {
                let db = self.db()?;
                let Some(row) = queries::get_track_row(&db.conn, track_id).map_err(db_err)? else {
                    return Ok(None);
                };
                match lyrics::look_up_cached(&db.conn, track_id) {
                    Ok(CacheLookup::Fresh(l)) => return Ok(Some(l.into())),
                    Ok(CacheLookup::Stale(cached)) => (row, cached),
                    // A track with no lyrics anywhere is the normal case, not an error.
                    Err(_) => return Ok(None),
                }
            };
            let duration_secs = row.duration_ms.unwrap_or(0).max(0) as u64 / 1000;
            let fetched = lyrics::fetch_from_lrclib(
                &row.artist_name,
                &row.title,
                &row.album_title,
                duration_secs,
            );
            let db = self.db()?;
            Ok(lyrics::settle(&db.conn, track_id, fetched, cached)
                .ok()
                .map(Into::into))
        })
        .await
    }

    /// LRCLIB asked by tags, for a queue entry the library no longer has: it
    /// plays from its own metadata, and nothing is cached for it.
    pub async fn lyrics_by_tags(
        self: Arc<Self>,
        artist: String,
        title: String,
        album: String,
        duration_ms: Option<u64>,
    ) -> Option<Lyrics> {
        offload::offload(move || {
            let duration_secs = duration_ms.unwrap_or(0) / 1000;
            koan_core::lyrics::fetch_from_lrclib(&artist, &title, &album, duration_secs)
                .ok()
                .map(Into::into)
        })
        .await
    }

    // --- Artist info -------------------------------------------------------

    /// Cached only — never the network, so a page can ask on every draw.
    pub async fn artist_info(
        self: Arc<Self>,
        artist_id: i64,
    ) -> Result<Option<ArtistInfo>, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            Ok(koan_core::artist_info::cached(&db.conn, artist_id)
                .map_err(db_err)?
                .map(ArtistInfo::from))
        })
        .await
    }

    /// The cache while fresh, otherwise the server or metamuse.
    /// Seconds on a miss; an artist nothing can be found for is the normal
    /// case, and an error a lookup that failed. `None` for one never looked up,
    /// as "Various Artists".
    pub async fn fetch_artist_info(
        self: Arc<Self>,
        artist_id: i64,
    ) -> Result<Option<ArtistInfo>, KoanError> {
        offload::offload(move || {
            koan_core::artist_info::fetch(koan_core::db::pool::shared(), artist_id)
                .map(|info| info.map(ArtistInfo::from))
                .map_err(|e| KoanError::Remote {
                    message: e.to_string(),
                })
        })
        .await
    }

    /// Looks the artist up again whatever is held. Seconds, or a minute.
    pub async fn refresh_artist_info(
        self: Arc<Self>,
        artist_id: i64,
    ) -> Result<Option<ArtistInfo>, KoanError> {
        offload::offload(move || {
            let pool = koan_core::db::pool::shared();
            let looked = koan_core::artist_info::refresh(pool, artist_id);
            look_again(pool, GatheredKind::Artist, artist_id);
            looked
                .map(|info| info.map(ArtistInfo::from))
                .map_err(|e| KoanError::Remote {
                    message: e.to_string(),
                })
        })
        .await
    }

    /// As `refresh_artist_info`, for what is written about an album.
    pub async fn refresh_album_info(
        self: Arc<Self>,
        album_id: i64,
    ) -> Result<Option<AlbumInfo>, KoanError> {
        offload::offload(move || {
            let pool = koan_core::db::pool::shared();
            let looked = koan_core::album_info::refresh(pool, album_id);
            look_again(pool, GatheredKind::Album, album_id);
            looked
                .map(|info| info.map(AlbumInfo::from))
                .map_err(|e| KoanError::Remote {
                    message: e.to_string(),
                })
        })
        .await
    }

    /// The metamuse service artists are looked up at: the signed-in server's,
    /// where it keeps one for its devices, and otherwise this device's own.
    pub async fn metamuse(self: Arc<Self>) -> Result<Metamuse, KoanError> {
        offload::offload(move || {
            let held = koan_core::remote::metamuse::setting().map_err(metamuse_error)?;
            Ok(Metamuse {
                url: held.url,
                connected: held.connected,
                on_server: held.on_server,
                may_change: held.may_change,
            })
        })
        .await
    }

    /// Looks artists up at the metamuse service at `url`, once it has
    /// answered; an empty `url` stops. Kept where [`Self::metamuse`] says.
    /// `key` is what it asks for, if anything. A refusal is a `BadArgument`
    /// whose message can be shown as it is.
    pub async fn set_metamuse(self: Arc<Self>, url: String, key: String) -> Result<(), KoanError> {
        offload::offload(move || {
            koan_core::remote::metamuse::set(&url, &key).map_err(metamuse_error)?;
            if !url.trim().is_empty()
                && let Err(e) =
                    koan_core::artist_info::ask_misses_again(koan_core::db::pool::shared())
            {
                log::warn!("asking metamuse for the artists not found: {e}");
            }
            Ok(())
        })
        .await
    }

    /// Cached only, as `artist_info`.
    pub async fn album_info(
        self: Arc<Self>,
        album_id: i64,
    ) -> Result<Option<AlbumInfo>, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            Ok(koan_core::album_info::cached(&db.conn, album_id)
                .map_err(db_err)?
                .map(AlbumInfo::from))
        })
        .await
    }

    /// The cache while fresh, otherwise the server or metamuse. Most albums
    /// have nothing written about them.
    pub async fn fetch_album_info(
        self: Arc<Self>,
        album_id: i64,
    ) -> Result<Option<AlbumInfo>, KoanError> {
        offload::offload(move || {
            Ok(
                koan_core::album_info::fetch(koan_core::db::pool::shared(), album_id)
                    .ok()
                    .flatten()
                    .map(AlbumInfo::from),
            )
        })
        .await
    }

    /// Pictures of the artist and controversies about them, as far as they are
    /// known now: from this device where all of it is here, else from the
    /// server, which looks for the rest. Not `complete` until it has it, which
    /// `gathered_moved` waits for. Empty with no metamuse.
    pub async fn artist_gathered(self: Arc<Self>, artist_id: i64) -> Result<Gathered, KoanError> {
        offload::offload(move || {
            koan_core::gathered::artist(koan_core::db::pool::shared(), artist_id)
                .map(Gathered::from)
                .map_err(gathered_error)
        })
        .await
    }

    /// As `artist_gathered`: reviews of the album, and controversies.
    pub async fn album_gathered(self: Arc<Self>, album_id: i64) -> Result<Gathered, KoanError> {
        offload::offload(move || {
            koan_core::gathered::album(koan_core::db::pool::shared(), album_id)
                .map(Gathered::from)
                .map_err(gathered_error)
        })
        .await
    }

    /// Returns once there is news of what is gathered about this artist since
    /// `seen`, or after `at_most`, for a page whose answer was not complete to
    /// ask again.
    pub async fn artist_gathered_moved(
        self: Arc<Self>,
        artist_id: i64,
        seen: i64,
        at_most: std::time::Duration,
    ) {
        gathered_moved(GatheredKind::Artist, artist_id, seen, at_most).await
    }

    /// As `artist_gathered_moved`, of an album.
    pub async fn album_gathered_moved(
        self: Arc<Self>,
        album_id: i64,
        seen: i64,
        at_most: std::time::Duration,
    ) {
        gathered_moved(GatheredKind::Album, album_id, seen, at_most).await
    }

    /// What `artist_gathered_moved` takes, read before asking, so that what
    /// comes between the two is not waited for.
    pub async fn artist_gathered_mark(self: Arc<Self>, artist_id: i64) -> i64 {
        gathered_mark(GatheredKind::Artist, artist_id).await
    }

    pub async fn album_gathered_mark(self: Arc<Self>, album_id: i64) -> i64 {
        gathered_mark(GatheredKind::Album, album_id).await
    }

    /// One of the pictures `artist_gathered` listed, from its source: `whole`,
    /// or a rendition of a thousand pixels or so. The caller caches it.
    pub async fn picture(
        self: Arc<Self>,
        id: i64,
        whole: bool,
    ) -> Result<Option<CoverArt>, KoanError> {
        offload::offload(move || {
            let data = koan_core::gathered::picture(koan_core::db::pool::shared(), id, whole)
                .map_err(gathered_error)?;
            Ok(data.map(|data| CoverArt {
                mime: sniff_mime(&data).to_string(),
                data,
            }))
        })
        .await
    }

    /// The artist's photograph. Hits the network; the caller caches it.
    /// `None` when the artist has no photograph, or has not been looked up yet
    /// (`fetch_artist_info`): a download that failed is an error, worth asking
    /// for again.
    pub async fn artist_image(
        self: Arc<Self>,
        artist_id: i64,
    ) -> Result<Option<CoverArt>, KoanError> {
        offload::offload(move || {
            let data = koan_core::artist_info::image(koan_core::db::pool::shared(), artist_id)
                .map_err(|e| KoanError::Remote {
                    message: e.to_string(),
                })?;
            Ok(data.map(|data| CoverArt {
                mime: sniff_mime(&data).to_string(),
                data,
            }))
        })
        .await
    }

    // --- Play history ------------------------------------------------------

    /// Every play, most recent first, narrowed by `search`.
    ///
    /// A list of events, not of tracks: a track played three times is three
    /// entries. Entries whose track has left the library are already gone.
    ///
    /// Whole, not paged, for the reason [`Self::artists`] gives.
    pub async fn play_history(
        self: Arc<Self>,
        search: Option<String>,
    ) -> Result<Vec<PlayHistoryEntry>, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let rows = queries::play_history_with_tracks(
                &db.conn,
                queries::LOCAL_USER,
                trimmed(&search),
                None,
                0,
            )
            .map_err(db_err)?;
            let (plays, tracks): (Vec<_>, Vec<_>) = rows
                .into_iter()
                .map(|r| ((r.id, r.played_at, r.listened_ms, r.source), r.track))
                .unzip();
            Ok(self
                .decorate(&db, tracks)
                .into_iter()
                .zip(plays)
                .map(
                    |(track, (id, played_at, listened_ms, source))| PlayHistoryEntry {
                        id,
                        track,
                        played_at,
                        listened_ms,
                        source,
                    },
                )
                .collect())
        })
        .await
    }

    /// What was played lately: the records, artists and tracks of the last
    /// `shelves::RECENT_DAYS`, at most `RECENT_LIMIT` of each, each once and
    /// newest first by its latest play, narrowed by `search`. The shelf, its
    /// window and its order are `koan_core::shelves`'.
    pub async fn recently_played(
        self: Arc<Self>,
        search: Option<String>,
    ) -> Result<RecentlyPlayed, KoanError> {
        use koan_core::shelves::{self, Shelf};
        offload::offload(move || {
            let db = self.db()?;
            let (user, now) = (queries::LOCAL_USER, shelves::now());
            let search = trimmed(&search);
            let albums = queries::list_albums(
                &db.conn,
                &queries::AlbumQuery {
                    search,
                    limit: Some(RECENT_LIMIT),
                    filter: offline_filter(),
                    ..Shelf::Recent.albums(user, now)
                },
            )
            .map_err(db_err)?;
            let artists = queries::list_artists(
                &db.conn,
                &queries::ArtistQuery {
                    search,
                    limit: Some(RECENT_LIMIT),
                    filter: offline_filter(),
                    ..Shelf::Recent.artists(user, now)
                },
            )
            .map_err(db_err)?;
            let mut recent = Shelf::Recent.tracks(user, now);
            recent.filter.on_device = offline();
            recent.filter.search = search.map(str::to_owned);
            let tracks = recent.page(&db.conn, RECENT_LIMIT, 0).map_err(db_err)?;
            Ok(RecentlyPlayed {
                albums: decorate_albums(&db, albums),
                artists: artists.into_iter().map(Artist::from).collect(),
                tracks: self.decorate(&db, tracks),
            })
        })
        .await
    }

    /// A shelf page: the first few artists, records and tracks on `shelf`,
    /// with how many there are of each. A section's heading opens the library's own
    /// listing with the same shelf as its filter; see `koan_core::shelves`.
    pub async fn shelf_summary(
        self: Arc<Self>,
        shelf: ShelfKind,
    ) -> Result<ShelfSummary, KoanError> {
        shelf_summary_of(self, shelf, koan_core::shelves::PREVIEW).await
    }

    /// The same, `artists`, `albums` and `tracks` deep: what a search box
    /// that things are picked from lists.
    pub async fn shelf_summary_sized(
        self: Arc<Self>,
        shelf: ShelfKind,
        artists: u32,
        albums: u32,
        tracks: u32,
    ) -> Result<ShelfSummary, KoanError> {
        let sizes = koan_core::shelves::Sizes {
            artists,
            albums,
            tracks,
        };
        shelf_summary_of(self, shelf, sizes).await
    }

    /// The Apple TV's Top Shelf: the first `TOP_SHELF_LIMIT` records played
    /// lately and the latest favourited. Not narrowed to what this device
    /// holds while offline: the system shows the shelf when koan is not
    /// running, by which time the connection may be back.
    pub async fn top_shelf(self: Arc<Self>) -> Result<TopShelf, KoanError> {
        use koan_core::shelves::{self, Shelf};
        offload::offload(move || {
            let db = self.db()?;
            let (user, now) = (queries::LOCAL_USER, shelves::now());
            let records = |query: queries::AlbumQuery| -> Result<Vec<TopShelfRecord>, KoanError> {
                let rows = queries::list_albums(
                    &db.conn,
                    &queries::AlbumQuery {
                        limit: Some(TOP_SHELF_LIMIT),
                        ..query
                    },
                )
                .map_err(db_err)?;
                let mut uids =
                    queries::uids_for(&db.conn, queries::UidKind::Album, rows.iter().map(|r| r.id))
                        .map_err(db_err)?;
                Ok(decorate_albums(&db, rows)
                    .into_iter()
                    .filter_map(|album| {
                        let uid = uids.remove(&album.id)?;
                        Some(TopShelfRecord { album, uid })
                    })
                    .collect())
            };
            Ok(TopShelf {
                recent: records(Shelf::Recent.albums(user, now))?,
                // The newest first: in the Favourites page's order, a dozen
                // would only ever be the first few artists. A favourite synced
                // from the server is dated by the sync that brought it.
                favourites: records(queries::AlbumQuery {
                    order: queries::AlbumOrder::Favourited,
                    ..Shelf::Favourites.albums(user, now)
                })?,
            })
        })
        .await
    }

    /// The record holding `uid`, for a link that names one. Only a uid: a
    /// bare row id may by now be another record's.
    pub async fn album_for_uid(self: Arc<Self>, uid: String) -> Result<Option<i64>, KoanError> {
        offload::offload(move || {
            queries::id_for_uid(&self.db()?.conn, queries::UidKind::Album, &uid).map_err(db_err)
        })
        .await
    }

    /// Turn offline mode on or off by hand: the library narrows to what can
    /// play here, as it does on its own when the server cannot be reached.
    pub fn set_offline(&self, on: bool) {
        koan_core::remote::offline::set_manual(on);
        self.bump_library();
    }

    /// Forget specific plays, here and, signed in to a koan server, on every
    /// device on the account. Returns how many entries were removed.
    pub async fn delete_plays(self: Arc<Self>, ids: Vec<i64>) -> Result<u32, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let removed = koan_core::remote::history::forget(&db, &ids).map_err(db_err)?;
            koan_core::player::history::changed();
            Ok(removed as u32)
        })
        .await
    }

    /// Forget every play, here and, signed in to a koan server, on every
    /// device on the account. Returns how many entries were removed.
    pub async fn clear_play_history(self: Arc<Self>) -> Result<u32, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let removed = koan_core::remote::history::clear(&db).map_err(db_err)?;
            koan_core::player::history::changed();
            Ok(removed as u32)
        })
        .await
    }

    // --- Favourites --------------------------------------------------------

    /// Favourited tracks, narrowed by `search`.
    pub async fn favourites(
        self: Arc<Self>,
        search: Option<String>,
    ) -> Result<Vec<Track>, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let mut favourites = koan_core::shelves::Shelf::Favourites
                .tracks(queries::LOCAL_USER, koan_core::shelves::now());
            favourites.filter.on_device = offline();
            favourites.filter.search = trimmed(&search).map(str::to_owned);
            let rows = favourites.page(&db.conn, u32::MAX, 0).map_err(db_err)?;
            Ok(self.decorate(&db, rows))
        })
        .await
    }

    /// Favourited records, as rows, narrowed by `search`.
    pub async fn favourite_albums(
        self: Arc<Self>,
        search: Option<String>,
    ) -> Result<Vec<Album>, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let rows = queries::list_albums(
                &db.conn,
                &queries::AlbumQuery {
                    search: trimmed(&search),
                    filter: offline_filter(),
                    ..koan_core::shelves::Shelf::Favourites
                        .albums(queries::LOCAL_USER, koan_core::shelves::now())
                },
            )
            .map_err(db_err)?;
            Ok(decorate_albums(&db, rows))
        })
        .await
    }

    /// Favourited artists, as rows, narrowed by `search`.
    pub async fn favourite_artists(
        self: Arc<Self>,
        search: Option<String>,
    ) -> Result<Vec<Artist>, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let rows = queries::list_artists(
                &db.conn,
                &queries::ArtistQuery {
                    search: trimmed(&search),
                    filter: offline_filter(),
                    ..koan_core::shelves::Shelf::Favourites
                        .artists(queries::LOCAL_USER, koan_core::shelves::now())
                },
            )
            .map_err(db_err)?;
            Ok(rows.into_iter().map(Artist::from).collect())
        })
        .await
    }

    /// Returns the new state. Syncs to the remote server in the background when
    /// one is configured.
    pub async fn toggle_favourite(self: Arc<Self>, track_id: i64) -> Result<bool, KoanError> {
        self.toggle(koan_core::helpers::FavouriteKind::Track, track_id)
            .await
    }

    /// Toggle an album favourite. Returns the new state.
    pub async fn toggle_favourite_album(self: Arc<Self>, album_id: i64) -> Result<bool, KoanError> {
        self.toggle(koan_core::helpers::FavouriteKind::Album, album_id)
            .await
    }

    /// Toggle an artist favourite. Returns the new state.
    pub async fn toggle_favourite_artist(
        self: Arc<Self>,
        artist_id: i64,
    ) -> Result<bool, KoanError> {
        self.toggle(koan_core::helpers::FavouriteKind::Artist, artist_id)
            .await
    }

    /// What is pinned to this device, for marks and menus: each pinned track
    /// and the pinned share of every record and artist with a pin. Read
    /// again when the library moves, which every pin and unpin does.
    pub async fn pin_marks(self: Arc<Self>) -> Result<queries::PinMarks, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            queries::pin_marks(&db.conn).map_err(db_err)
        })
        .await
    }

    /// What is saved to this device, as the native apps take it: `pin_marks`
    /// in records the bindings can carry.
    pub async fn saved_marks(self: Arc<Self>) -> Result<SavedMarks, KoanError> {
        self.pin_marks().await.map(SavedMarks::from)
    }

    /// Every favourited track id, for the UI to read row state from one place
    /// rather than from a copy baked into each row when it was fetched.
    pub async fn favourite_track_ids(self: Arc<Self>) -> Result<Vec<i64>, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            Ok(
                queries::favourite_track_ids_batch(&db.conn, queries::LOCAL_USER)
                    .map_err(db_err)?
                    .into_iter()
                    .collect(),
            )
        })
        .await
    }

    pub async fn favourite_album_ids(self: Arc<Self>) -> Result<Vec<i64>, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            Ok(
                queries::favourite_album_id_set(&db.conn, queries::LOCAL_USER)
                    .map_err(fav_err)?
                    .into_iter()
                    .collect(),
            )
        })
        .await
    }

    pub async fn favourite_artist_ids(self: Arc<Self>) -> Result<Vec<i64>, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            Ok(
                queries::favourite_artist_id_set(&db.conn, queries::LOCAL_USER)
                    .map_err(fav_err)?
                    .into_iter()
                    .collect(),
            )
        })
        .await
    }

    // --- Playlists ---------------------------------------------------------
    //
    // A playlist is a named, ordered list of library tracks — the same object
    // Navidrome holds, so the two can be reconciled. Every edit writes locally
    // and then pushes to the server in the background; nothing waits on the
    // network, and a push that never got out is settled by the next sync.

    pub async fn playlists(self: Arc<Self>) -> Result<Vec<Playlist>, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            self.refresh_smart(&db, None);
            Ok(queries::list_playlists(&db.conn, queries::LOCAL_USER)
                .map_err(db_err)?
                .into_iter()
                .map(Playlist::from)
                .collect())
        })
        .await
    }

    /// The playlist's tracks, in playlist order. Duplicates are kept — the same
    /// song twice in a row is a thing people do on purpose.
    pub async fn playlist_tracks(
        self: Arc<Self>,
        playlist_id: i64,
    ) -> Result<Vec<PlaylistEntry>, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            self.refresh_smart(&db, Some(playlist_id));
            let mut entries = queries::playlist_entries(&db.conn, playlist_id).map_err(db_err)?;
            if offline() {
                entries.retain(|e| e.track.cached_path.is_some() || e.track.path.is_some());
            }
            let ids: Vec<i64> = entries.iter().map(|e| e.id).collect();
            let tracks = self.decorate(&db, entries.into_iter().map(|e| e.track).collect());
            let records: Vec<_> = tracks
                .iter()
                .map(|t| koan_core::helpers::RecordOf {
                    album_id: t.album_id,
                    album: &t.album_title,
                    album_artist: &t.album_artist_name,
                    title: &t.title,
                })
                .collect();
            let runs = koan_core::helpers::record_runs(&records);
            Ok(ids
                .into_iter()
                .zip(tracks)
                .zip(runs)
                .map(|((entry_id, track), run)| PlaylistEntry {
                    entry_id,
                    track,
                    run: run.into(),
                })
                .collect())
        })
        .await
    }

    /// Up to four albums whose covers make the playlist's tile, in playlist
    /// order.
    pub async fn playlist_cover_album_ids(
        self: Arc<Self>,
        playlist_id: i64,
    ) -> Result<Vec<i64>, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            queries::playlist_cover_album_ids(&db.conn, playlist_id).map_err(db_err)
        })
        .await
    }

    pub async fn create_playlist(
        self: Arc<Self>,
        name: String,
        track_ids: Vec<i64>,
    ) -> Result<Playlist, KoanError> {
        offload::offload(move || {
            koan_core::helpers::wait_for_forget();
            let db = self.db()?;
            let id = queries::atomically(&db.conn, || {
                let id = queries::create_playlist(&db.conn, queries::LOCAL_USER, &name, None)?;
                if !track_ids.is_empty() {
                    queries::add_tracks(&db.conn, id, &track_ids)?;
                }
                Ok(id)
            })
            .map_err(playlist_write_err)?;
            self.bump_library();
            koan_core::playlists::push_to_remote(id);
            queries::get_playlist(&db.conn, id)
                .map_err(db_err)?
                .map(Playlist::from)
                .ok_or_else(|| KoanError::NotFound {
                    message: format!("playlist {id}"),
                })
        })
        .await
    }

    pub async fn rename_playlist(
        self: Arc<Self>,
        playlist_id: i64,
        name: String,
    ) -> Result<(), KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            if let Some(list) = queries::get_playlist(&db.conn, playlist_id).map_err(db_err)?
                && list.source_path.is_some()
            {
                return Err(KoanError::BadArgument {
                    message: format!("'{}' is named by its file in the library", list.name),
                });
            }
            queries::rename_playlist(&db.conn, playlist_id, &name).map_err(db_err)?;
            self.bump_library();
            koan_core::playlists::push_to_remote(playlist_id);
            Ok(())
        })
        .await
    }

    pub async fn delete_playlist(self: Arc<Self>, playlist_id: i64) -> Result<bool, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            // Read the server id before the row goes: the delete has to reach
            // the server too, or the next sync brings the playlist back.
            let remote_id = queries::get_playlist(&db.conn, playlist_id)
                .ok()
                .flatten()
                .and_then(|p| p.remote_id);
            let deleted = queries::delete_playlist(&db.conn, playlist_id).map_err(db_err)?;
            if deleted {
                self.bump_library();
                if let Some(remote_id) = remote_id {
                    koan_core::playlists::delete_on_remote(remote_id);
                }
            }
            Ok(deleted)
        })
        .await
    }

    /// Append the tracks `sources` name, resolved on the command lane. Returns
    /// how many landed.
    pub fn add_to_playlist(
        self: Arc<Self>,
        playlist_id: i64,
        sources: Vec<TrackSet>,
    ) -> impl Future<Output = Result<u32, KoanError>> + Send + 'static {
        offload::sequenced(move || {
            self.edit_playlist(playlist_id, |db| {
                let track_ids = self.resolve_sources(db, &sources)?;
                Ok(queries::add_tracks(&db.conn, playlist_id, &track_ids)?.len() as u32)
            })
        })
    }

    /// Add the tracks `sources` name at a position rather than at the end —
    /// what dropping between two rows means.
    ///
    /// Both halves happen here, in one transaction, rather than as an add
    /// followed by a reorder from the caller: the caller would be reordering
    /// against the list as it was before its own insert landed.
    pub fn insert_into_playlist(
        self: Arc<Self>,
        playlist_id: i64,
        sources: Vec<TrackSet>,
        at: u32,
    ) -> impl Future<Output = Result<u32, KoanError>> + Send + 'static {
        offload::sequenced(move || {
            self.edit_playlist(playlist_id, |db| {
                let track_ids = self.resolve_sources(db, &sources)?;
                let added = queries::add_tracks(&db.conn, playlist_id, &track_ids)?;
                if !added.is_empty() {
                    let mut order: Vec<i64> = queries::playlist_entries(&db.conn, playlist_id)?
                        .into_iter()
                        .map(|e| e.id)
                        .filter(|id| !added.contains(id))
                        .collect();
                    let at = (at as usize).min(order.len());
                    order.splice(at..at, added.iter().copied());
                    queries::reorder_entries(&db.conn, playlist_id, &order)?;
                }
                Ok(added.len() as u32)
            })
        })
    }

    /// Put the entries in this order. Ids survive, so anything holding one —
    /// a queue item, say — still knows which row it means. Entries not named
    /// keep their order after the named ones.
    pub fn reorder_playlist(
        self: Arc<Self>,
        playlist_id: i64,
        entry_ids: Vec<i64>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            self.edit_playlist(playlist_id, |db| {
                Ok(queries::reorder_entries(&db.conn, playlist_id, &entry_ids)?)
            })
        })
    }

    /// Move the entries named to just before the entry `before` (the end
    /// when `None`), among all of the playlist's entries, those a caller does
    /// not list included: offline, where only the entries with a file here
    /// are shown, a move among them leaves the rest where they are. The moved
    /// entries keep the order they had.
    pub fn move_playlist_entries(
        self: Arc<Self>,
        playlist_id: i64,
        entry_ids: Vec<i64>,
        before: Option<i64>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            self.edit_playlist(playlist_id, |db| {
                Ok(queries::move_entries(
                    &db.conn,
                    playlist_id,
                    &entry_ids,
                    before,
                )?)
            })
        })
    }

    /// Add the tracks `sources` name just before the entry `before` (the end
    /// when `None`), among all of the playlist's entries, as
    /// `move_playlist_entries` places them. Returns how many landed.
    pub fn insert_into_playlist_before(
        self: Arc<Self>,
        playlist_id: i64,
        sources: Vec<TrackSet>,
        before: Option<i64>,
    ) -> impl Future<Output = Result<u32, KoanError>> + Send + 'static {
        offload::sequenced(move || {
            self.edit_playlist(playlist_id, |db| {
                let track_ids = self.resolve_sources(db, &sources)?;
                let added = queries::add_tracks(&db.conn, playlist_id, &track_ids)?;
                if !added.is_empty() {
                    queries::move_entries(&db.conn, playlist_id, &added, before)?;
                }
                Ok(added.len() as u32)
            })
        })
    }

    /// Take entries out. Returns how many went.
    pub fn remove_from_playlist(
        self: Arc<Self>,
        playlist_id: i64,
        entry_ids: Vec<i64>,
    ) -> impl Future<Output = Result<u32, KoanError>> + Send + 'static {
        offload::sequenced(move || {
            self.edit_playlist(playlist_id, |db| {
                Ok(queries::remove_entries(&db.conn, playlist_id, &entry_ids)? as u32)
            })
        })
    }

    /// Shuffle the playlist itself, in place. Distinct from shuffling it into
    /// the queue, which leaves the playlist alone.
    pub fn shuffle_playlist(
        self: Arc<Self>,
        playlist_id: i64,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            self.edit_playlist_as(playlist_id, true, |db| {
                let mut entries = queries::playlist_entries(&db.conn, playlist_id)?;
                koan_core::helpers::shuffle(&mut entries);
                let order: Vec<i64> = entries.iter().map(|e| e.id).collect();
                Ok(queries::reorder_entries(&db.conn, playlist_id, &order)?)
            })
        })
    }

    /// How many shuffles undo would take back from the playlist before
    /// reaching any other edit. Moves only with an edit to the playlist, so
    /// read again whenever the playlist is. Async: an undo holds the history
    /// while it writes.
    pub async fn playlist_undo_shuffles(self: Arc<Self>, playlist_id: i64) -> u32 {
        offload::offload(move || self.playlist_history.shuffles_on_top(playlist_id)).await
    }

    /// Where the playlists sit in the sidebar, in the order given, sent on to
    /// a server that keeps the account's order (`koanPlaylistOrder`). On the
    /// command lane with the edits, so two drags land in the order they were
    /// made.
    pub fn reorder_playlists(
        self: Arc<Self>,
        ids: Vec<i64>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            let db = self.db()?;
            koan_core::playlists::reorder(&db, &ids).map_err(db_err)?;
            self.bump_library();
            Ok(())
        })
    }

    /// Remember whether this playlist is looked at grouped by album. `None`
    /// follows the app default, which for a playlist is ungrouped: a playlist
    /// is a sequence someone chose, not a shelf of records.
    pub async fn set_playlist_grouped(
        self: Arc<Self>,
        playlist_id: i64,
        grouped: Option<bool>,
    ) -> Result<(), KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            queries::set_playlist_grouped(&db.conn, playlist_id, grouped).map_err(db_err)?;
            self.bump_library();
            Ok(())
        })
        .await
    }

    /// Replace the queue with the playlist and start playing at the entry
    /// `start_entry`, or at the top.
    ///
    /// By entry, not position: the page asking holds its own copy of the
    /// playlist, which a sync may have changed underneath it, and the queue
    /// built here leaves out entries whose track the library has lost. A
    /// position means something different on each side of either.
    ///
    /// The queue is the playlist's order, or with `shuffled` a random one,
    /// played from its top; shuffle play and repeat go off, as any play from
    /// a play button does.
    pub fn play_playlist(
        self: Arc<Self>,
        playlist_id: i64,
        start_entry: Option<i64>,
        shuffled: bool,
    ) -> impl Future<Output = Result<Vec<String>, KoanError>> + Send + 'static {
        offload::sequenced(move || {
            let db = self.db()?;
            let entries = queries::playlist_entries(&db.conn, playlist_id).map_err(db_err)?;
            let track_ids: Vec<i64> = entries.iter().map(|e| e.track.id).collect();

            let mut items = self.build_items(&db, &track_ids);
            // Each queue item remembers the row it came from. The queue is an
            // ephemeral view onto the playlist and may be shuffled, cut about
            // or added to; this is what still says which row is playing, and
            // which of two copies of a song it is.
            //
            // Zipped against the entries whose track actually resolved, not
            // against all of them: a playlist naming a track the library has
            // since lost yields fewer items than entries, and zipping the two
            // directly would hand every entry after the gap the wrong id.
            let resolved: std::collections::HashSet<i64> =
                items.iter().filter_map(|i| i.db_id).collect();
            let kept = entries.iter().filter(|e| resolved.contains(&e.track.id));
            for (item, entry) in items.iter_mut().zip(kept) {
                item.playlist_entry_id = Some(entry.id);
            }
            if items.is_empty() {
                self.send(PlayerCommand::ClearPlaylist)?;
                return Ok(Vec::new());
            }

            // The entry asked for, or if its track is gone, the next one that
            // is still there.
            let start = match start_entry.filter(|_| !shuffled) {
                Some(entry) => entries
                    .iter()
                    .skip_while(|e| e.id != entry)
                    .find_map(|e| items.iter().position(|i| i.playlist_entry_id == Some(e.id)))
                    .unwrap_or(0),
                None => 0,
            };
            let ids: Vec<String> = items.iter().map(|i| i.id.0.to_string()).collect();
            self.send(PlayerCommand::ReplacePlaylist {
                items,
                start,
                position_ms: 0,
                play: true,
                mode: if shuffled {
                    QueueMode::Shuffled
                } else {
                    QueueMode::InOrder
                },
            })?;

            Ok(ids)
        })
    }

    /// Write the playlist out as an extended M3U8.
    ///
    /// Only tracks with a file on this machine can go in it: a playlist file is
    /// a list of paths, and writing stream URLs instead would put the
    /// credentials that authorise them into a file people mail to each other.
    pub async fn export_playlist(
        self: Arc<Self>,
        playlist_id: i64,
        dest_path: String,
    ) -> Result<PlaylistExport, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let summary =
                koan_core::playlists::export_m3u8(&db, playlist_id, Path::new(&dest_path))
                    .map_err(|e| KoanError::BadArgument {
                        message: e.to_string(),
                    })?;
            Ok(PlaylistExport {
                written: summary.written as u32,
                skipped: summary.skipped as u32,
            })
        })
        .await
    }

    // --- Session persistence -----------------------------------------------

    /// Write the queue and position so the next launch can pick them up.
    /// Call it on quit; it is cheap enough to call on a timer too.
    ///
    /// The queue is written only when its contents changed since the last
    /// save. A cursor moving or a download landing changes the queue a client
    /// sees, not what is saved of it, so those save the position alone.
    pub async fn save_session(self: Arc<Self>) -> Result<(), KoanError> {
        use std::sync::atomic::Ordering;
        offload::offload(move || {
            if !self.may_save_session() {
                return Ok(());
            }
            koan_core::helpers::wait_for_forget();
            let db = self.db()?;
            // Read before the snapshot: an edit landing in between moves the
            // version again, and the next save writes it.
            let content = self.state.saved_version();
            // Unchanged, the queue is skipped, unless its row has gone:
            // `clearPlaybackState` on this app's own server deletes it with
            // the engine none the wiser, and a position alone restores
            // nothing at the next launch.
            if self.saved_content.load(Ordering::Acquire) == content
                && queries::has_saved_queue(&db.conn, self.session).map_err(fav_err)?
            {
                return self.write_position(&db);
            }
            let (items, cursor) = self.state.snapshot_playlist();
            let persisted: Vec<PersistedQueueItem> = items
                .iter()
                .map(PersistedQueueItem::from_playlist_item)
                .collect();
            let cursor_path = cursor.and_then(|cid| {
                items
                    .iter()
                    .find(|i| i.id == cid)
                    .map(|i| i.path.to_string_lossy().into_owned())
            });
            queries::save_playback_state(
                &db.conn,
                self.session,
                &persisted,
                self.state.play_mode(),
                cursor_path.as_deref(),
                self.state.position_ms(),
                self.state.playback_state() == PlaybackState::Playing,
            )
            .map_err(fav_err)?;
            self.saved_content.store(content, Ordering::Release);
            Ok(())
        })
        .await
    }

    /// Persist where you are, without rewriting the queue.
    ///
    /// Cheap enough to call every second, which is what makes a crash cost a
    /// second of playback rather than the whole session. `save_session` still
    /// runs when the queue changes and on quit.
    pub async fn save_position(self: Arc<Self>) -> Result<(), KoanError> {
        offload::offload(move || {
            if !self.may_save_session() {
                return Ok(());
            }
            self.write_position(&*self.db()?)
        })
        .await
    }

    /// Whether this device keeps its queue in the account's play queue on the
    /// server, and what the server holds now, for asking before turning it on:
    /// turning it on replaces this device's queue with that one.
    pub async fn server_queue(self: Arc<Self>) -> Result<ServerQueue, KoanError> {
        offload::offload(move || {
            let saved = server_queue::saved()?;
            Ok(ServerQueue {
                on: Config::cached().remote.play_queue,
                saved_tracks: saved.as_ref().map_or(0, |q| q.entry.len() as u32),
                saved_by: saved.map(|q| saved_by(&q.changed_by)).unwrap_or_default(),
            })
        })
        .await
    }

    /// Keep this device's queue in the account's play queue on the server, or
    /// stop. On, the server's queue replaces this device's, or this device's
    /// is saved there when the server has none; off leaves both as they are.
    pub async fn set_server_queue(self: Arc<Self>, on: bool) -> Result<(), KoanError> {
        offload::offload(move || {
            if on {
                match server_queue::saved()? {
                    Some(queue) => self.load_server_queue(&queue, None)?,
                    None => self.save_server_queue()?,
                }
            }
            Config::persist(|cfg| cfg.remote.play_queue = on).map_err(|e| {
                KoanError::BadArgument {
                    message: e.to_string(),
                }
            })?;
            if on {
                server_queue::start(Arc::downgrade(&self), false);
            } else {
                server_queue::stop();
            }
            Ok(())
        })
        .await
    }

    /// Save the queue and playhead to the server now, if this device keeps
    /// them there: the app is going to the background or quitting.
    pub async fn save_server_queue_now(self: Arc<Self>) {
        offload::offload(move || {
            if Config::cached().remote.play_queue
                && let Err(e) = self.save_server_queue()
            {
                log::info!("server queue: not saved: {e}");
            }
        })
        .await
    }

    /// Restore the queue saved by `save_session`, cursor and position included.
    ///
    /// Resumes only if playback was running when the session was saved: closing
    /// a player mid-track and having it pick up where it left off is the point,
    /// while a player that was paused should stay paused rather than start
    /// making noise at whoever opened it.
    ///
    /// Returns the number of items restored.
    pub fn restore_session(
        self: Arc<Self>,
    ) -> impl Future<Output = Result<u32, KoanError>> + Send + 'static {
        // Once this device's own queue is back, the server's may take its
        // place: see `server_queue`.
        let engine = Arc::downgrade(&self);
        let restoring = self.clone();
        *self.session_gate.lock() = SessionGate::Restoring;
        let restored = offload::sequenced(move || {
            let outcome = self.restore_blocking();
            self.settle_session(outcome.is_ok());
            outcome
        });
        async move {
            let restored = restored.await;
            if !Config::cached().remote.play_queue {
                return restored;
            }
            // Once the player has applied the restore, cue and all, so the
            // server's queue is weighed against the restored one.
            offload::offload(move || {
                if !restoring.applied(server_queue::LANDED) {
                    log::warn!("server queue: the restore did not land; not following");
                    return restored;
                }
                drop(restoring);
                server_queue::start(engine, true);
                restored
            })
            .await
        }
    }

    /// `restore_session`'s reading and sending, on the command lane.
    pub fn restore_blocking(&self) -> Result<u32, KoanError> {
        // The saved queue is the server's signed out of, about to be
        // forgotten with its library.
        if koan_core::helpers::forget_pending() {
            return Ok(0);
        }
        let db = self.db()?;
        // Before the queue and whether there is one: the mode is the
        // player's, and a shuffled queue's play order is drawn as it
        // arrives, from the rows not marked played.
        let mode = queries::load_play_mode(&db.conn, self.session).map_err(fav_err)?;
        self.send_local(PlayerCommand::RestorePlayMode(mode))?;
        let Some(saved) = queries::load_playback_state(&db.conn, self.session).map_err(fav_err)?
        else {
            return Ok(0);
        };

        // Controlling another device, as the last run left it: this one's
        // queue comes back, but not playing over that device's.
        let resume = saved.was_playing && koan_core::remote::devices::target().is_none();

        let items = restore_items(&db, &saved.items);
        if items.is_empty() {
            return Ok(0);
        }

        let count = items.len() as u32;
        // Found among the saved items, not the restored ones: re-resolving
        // can give an item a new path, and `restore_items` keeps one item
        // per saved entry, in order.
        let cursor = saved
            .cursor_path
            .as_ref()
            .and_then(|cp| saved.items.iter().position(|i| &i.path == cp))
            .and_then(|ix| items.get(ix))
            .map(|i| i.id);

        self.send_local(PlayerCommand::AddToPlaylist(items))?;

        if let Some(id) = cursor {
            // The player waits for a track still downloading, and opens it
            // at the position once it can.
            if saved.position_ms > 0 || resume {
                self.send_local(PlayerCommand::Cue {
                    id,
                    position_ms: saved.position_ms,
                    play: resume,
                })?;
            } else {
                self.state.set_cursor(Some(id));
            }
        }

        Ok(count)
    }

    // --- Output device -----------------------------------------------------

    pub async fn devices(self: Arc<Self>) -> Result<Vec<Device>, KoanError> {
        offload::offload(move || {
            let devices =
                koan_core::audio::list_output_devices().map_err(|e| KoanError::Audio {
                    message: e.to_string(),
                })?;
            Ok(devices
                .into_iter()
                .map(|d| Device {
                    name: d.name,
                    sample_rates: d.sample_rates,
                    kind: d.kind.as_str().to_string(),
                })
                .collect())
        })
        .await
    }

    pub fn set_device(
        self: Arc<Self>,
        name: String,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        // A renderer still opening for an earlier pick is not used.
        koan_core::upnp::choose();
        offload::sequenced(move || self.send_local(PlayerCommand::SetOutputDevice(name)))
    }

    /// Forgets the copy of `album_id`'s server cover kept on this device, so
    /// the next ask reaches the server: what an app does with bytes that
    /// would not decode.
    pub async fn discard_album_cover(self: Arc<Self>, album_id: i64) -> Result<(), KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let row = queries::cover_track_for_album(&db.conn, album_id).map_err(db_err)?;
            if let Some(remote_id) = row.and_then(|r| r.remote_id) {
                koan_core::remote::covers::discard(&Config::cached(), &remote_id);
            }
            Ok(())
        })
        .await
    }

    /// Forgets every cover kept from the server on this device: the person
    /// cleared an app's artwork, or its eviction mark is too old to trust.
    pub async fn forget_kept_covers(self: Arc<Self>) -> Result<(), KoanError> {
        offload::offload(|| {
            koan_core::remote::covers::forget(&Config::cached());
            Ok(())
        })
        .await
    }

    /// Albums, artists and tracks deleted since `after` (a `seq` this returned
    /// before; 0 the first time), for a cache keyed by their ids: SQLite reuses
    /// a freed id, and art cached under it would show for another record. Also
    /// those under a folder the library watcher rescanned, whose cover image
    /// beside the tracks may have changed. With `purge`, `after` is older than
    /// the entries kept or from another database, and the whole cache goes.
    pub async fn art_evictions(self: Arc<Self>, after: i64) -> Result<ArtEvictions, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let since = queries::art_evictions_since(&db.conn, after).map_err(db_err)?;
            let mut out = ArtEvictions {
                seq: since.seq,
                purge: since.purge,
                ..Default::default()
            };
            for (kind, id) in since.named {
                match kind.as_str() {
                    "album" => out.albums.push(id),
                    "artist" => out.artists.push(id),
                    _ => out.tracks.push(id),
                }
            }
            Ok(out)
        })
        .await
    }

    /// Rebuild the audio output where playback is, keeping it paused if it
    /// was: after iOS stops the output for an interruption, the old unit will
    /// not start again.
    pub fn restart_output(
        self: Arc<Self>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || self.send_local(PlayerCommand::RestartOutput))
    }

    pub fn clear_device(
        self: Arc<Self>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        koan_core::upnp::choose();
        offload::sequenced(move || self.send_local(PlayerCommand::ClearOutputDevice))
    }

    /// The device name persisted in config, or `None` for the system default.
    /// Read from config rather than the player so it survives a restart.
    pub async fn current_device(self: Arc<Self>) -> Option<String> {
        offload::offload(move || Config::cached().playback.output_device.clone()).await
    }

    // --- Devices -----------------------------------------------------------

    /// Forget the device `id`, which is out of reach: out of the list until it
    /// is heard from again. One of this account's is forgotten by the server
    /// too, with its push token, and drops off the account's other devices.
    pub async fn forget_device(self: Arc<Self>, id: String) -> Result<(), KoanError> {
        offload::offload(move || {
            koan_core::remote::devices::forget(&id).map_err(|message| KoanError::Remote { message })
        })
        .await
    }

    /// Ask the account's Apple TV `id` to pair so that the account's devices
    /// can wake it and start koan there. Returns the name of the TV asked
    /// once it is showing a PIN; `finish_tv_pairing` takes it, within half a
    /// minute.
    pub async fn begin_tv_pairing(self: Arc<Self>, id: String) -> Result<String, KoanError> {
        // Taken as the call is made, so a cancel made after it, while the TV
        // is still being found, reaches the pairing it starts.
        let ticket = koan_core::remote::devices::tv_pairing_ticket();
        offload::offload(move || {
            koan_core::remote::devices::begin_tv_pairing(&id, ticket)
                .map_err(|message| KoanError::Remote { message })
        })
        .await
    }

    /// Finish the pairing under way with the PIN the TV shows. Returns once
    /// the server has kept it for every device of the account.
    pub async fn finish_tv_pairing(self: Arc<Self>, pin: String) -> Result<(), KoanError> {
        offload::offload(move || {
            koan_core::remote::devices::finish_tv_pairing(&pin)
                .map_err(|message| KoanError::Remote { message })
        })
        .await
    }

    /// Abandon the pairing under way, which takes the PIN off the TV.
    pub fn cancel_tv_pairing(&self) {
        koan_core::remote::devices::cancel_tv_pairing();
    }

    /// Stop waking the Apple TV `id` from any device of the account.
    pub async fn forget_tv_pairing(self: Arc<Self>, id: String) -> Result<(), KoanError> {
        offload::offload(move || {
            koan_core::remote::devices::forget_tv_pairing(&id)
                .map_err(|message| KoanError::Remote { message })
        })
        .await
    }

    /// Hang up the connection to this device that `key` names
    /// (`ConnectedInfo::key`). To keep a stranger from dialling again, add its
    /// address to `devices_refused` too.
    pub fn end_connection(&self, key: u64) {
        koan_core::remote::nearby::end(key);
    }

    /// Let a device disconnected with `end_connection` back in, by the
    /// address `HeldInfo` gives.
    pub fn allow_held(&self, addr: String) {
        koan_core::remote::nearby::release_addr(&addr);
    }

    /// Control the device `id`, or this one with `None`. Picking a device is
    /// picking where music plays: this one pauses, and the transport, the
    /// queue and what is playing all show that device until another is
    /// picked. Nothing moves; see `move_music`.
    pub fn control_device(
        self: Arc<Self>,
        id: Option<String>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            koan_core::remote::control::control(id, &self.tx, &self.state)
                .map_err(|message| KoanError::Remote { message })
        })
    }

    /// Move the music of the device being controlled to `to` (this device
    /// with `None`): its queue and playhead go there, it pauses, and `to` is
    /// controlled from then on. `to` asleep is woken first, as choosing it
    /// does, while the music plays on where it is. Says how many tracks were
    /// left out because the server does not have them, which only this device
    /// can say, and whether `to` has said it has the music.
    pub async fn move_music(self: Arc<Self>, to: Option<String>) -> Result<MoveResult, KoanError> {
        use koan_core::remote::control::{self, Moved};
        use koan_core::remote::devices;
        // Off the lane: commands meanwhile are for the music where it is.
        let waking = to.clone();
        let asked = offload::offload(move || control::wake_for_move(waking.as_deref())).await;
        let engine = self.clone();
        // Sent on the lane, in order with every other command; waited for off
        // it, so the transport does not stall behind a device that is slow to
        // answer.
        let sent = offload::sequenced(move || {
            // Read before the music moves: what the device it leaves is on,
            // and what the one it goes to was doing.
            let track = devices::target()
                .as_deref()
                .and_then(devices::current_track);
            let before = to.as_deref().and_then(devices::last_report);
            let cursor_before = engine.state.cursor();
            let (then, answer) = outcome_channel();
            let moved =
                control::move_music(to.clone(), asked, &engine.tx, &engine.state, Some(then))
                    .map_err(|message| KoanError::Remote { message })?;
            Ok::<_, KoanError>(moved.map(|moved| match moved {
                Moved::Sent(sent) => HandedOff {
                    left_out: sent.left_out,
                    to,
                    track: Some(sent.track),
                    before: sent.before,
                    cursor_before: None,
                    answer: Some(answer),
                    answer_is_arrival: true,
                    was_playing: sent.was_playing,
                },
                Moved::Asked => HandedOff {
                    left_out: 0,
                    to,
                    track,
                    before,
                    cursor_before,
                    answer: Some(answer),
                    answer_is_arrival: false,
                    was_playing: false,
                },
            }))
        })
        .await?;
        let Some(sent) = sent else {
            return Ok(MoveResult {
                left_out: 0,
                started: true,
                queued: false,
                error: None,
            });
        };
        Ok(offload::offload(move || {
            sent.result(
                || self.under_cursor(),
                || {
                    let _ = self.send_local(PlayerCommand::Resume);
                },
            )
        })
        .await)
    }

    /// Send a link command, as JSON, to the device `id`. For a Live
    /// Activity's buttons, which run while iOS keeps the app's link down: it
    /// goes by the server first, which knows whether the device is linked.
    pub async fn command_device(
        self: Arc<Self>,
        id: String,
        command: String,
    ) -> Result<(), KoanError> {
        offload::offload(move || {
            let cmd = koan_core::remote::link::parse_command(&command)
                .map_err(|message| KoanError::BadArgument { message })?;
            koan_core::remote::devices::send_by_server_first(&id, cmd)
                .map_err(|message| KoanError::Remote { message })
        })
        .await
    }

    // --- Renderers ---------------------------------------------------------

    /// Look for UPnP renderers on the network. They arrive in the
    /// `Renderers` slice over the next couple of seconds, and the list follows
    /// the network from then on.
    pub fn search_renderers(&self) {
        koan_core::upnp::discovery::search();
    }

    /// The app's window came to the front: search again if what is known of
    /// the renderers has gone stale, once something has searched at all.
    pub fn renew_renderers(&self) {
        koan_core::upnp::discovery::returned();
    }

    /// The app is quitting: stop the renderer playing, if one is, waiting at
    /// most a second and a half for it. Blocks, on purpose: termination does
    /// not wait for a task. Call it after the last save, which records the
    /// session as playing, so the next launch carries on there.
    pub fn release_output(&self) {
        koan_core::player::commands::release_renderer(
            &self.tx,
            std::time::Duration::from_millis(1500),
        );
    }

    /// Play the device in view through `output`: this one, or the device
    /// being controlled, which switches as its own menu would. The music
    /// carries on from where it is.
    ///
    /// Not on the ordered lane: opening a renderer session is a few round
    /// trips, and app commands queued behind it would wait them out.
    pub fn select_output(
        self: Arc<Self>,
        output: OutputChoice,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        // Taken now, in the order the person picked: see `upnp::choose`.
        let choice = koan_core::upnp::choose();
        match (koan_core::remote::devices::target(), output) {
            // In order with every other command for that device; it takes
            // its own choice when it switches.
            (Some(to), output) => offload::sequenced(move || {
                self.command_target(
                    &to,
                    koan_core::remote::link::LinkCommand::SetOutput {
                        output: output.into(),
                    },
                )
            })
            .boxed(),
            (None, OutputChoice::Renderer { udn }) => offload::offload(move || {
                koan_core::upnp::connect(&udn, choice, &self.tx)
                    .map_err(|message| KoanError::Audio { message })
            })
            .boxed(),
            (None, output) => offload::sequenced(move || {
                koan_core::remote::outputs::set(output.into(), choice, &self.tx)
                    .map_err(|message| KoanError::Audio { message })
            })
            .boxed(),
        }
    }

    /// List this device's audio devices again, when the system says they
    /// changed or an output menu opens. The `Outputs` slice follows.
    pub async fn refresh_outputs(self: Arc<Self>) {
        offload::offload(koan_core::remote::outputs::refresh_devices).await
    }

    /// Ask the device being controlled to list its outputs again: its output
    /// menu was opened here. Over a route that is up now or not at all, since
    /// a device that is away has nothing new to say and is not worth waking.
    /// Its link state brings back whatever moved.
    pub async fn refresh_controlled_outputs(self: Arc<Self>) {
        offload::offload(|| {
            if let Some(to) = koan_core::remote::devices::target() {
                let cmd = koan_core::remote::link::LinkCommand::RefreshOutputs;
                koan_core::remote::devices::send_live(&to, cmd);
            }
        })
        .await
    }

    /// The volume of the renderer the device in view plays to, 0–100.
    pub fn set_output_volume(
        self: Arc<Self>,
        volume: u8,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || match koan_core::remote::devices::target() {
            Some(to) => self.command_target(
                &to,
                koan_core::remote::link::LinkCommand::SetRendererVolume { volume },
            ),
            None => self.send_local(PlayerCommand::SetRendererVolume(volume)),
        })
    }

    /// Play the output `device` of the device in view through `profile`, or
    /// untouched with `None`. A renderer is named by its UDN.
    pub fn set_output_preset(
        self: Arc<Self>,
        device: String,
        profile: Option<String>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || match koan_core::remote::devices::target() {
            Some(to) => self.command_target(
                &to,
                koan_core::remote::link::LinkCommand::SetPreset { device, profile },
            ),
            None => koan_core::remote::outputs::set_preset(&device, profile.as_deref(), &self.tx)
                .map_err(|message| KoanError::BadArgument { message }),
        })
    }

    /// Where the server should push updates to this app's Live Activity
    /// showing the device `device`; `None` once it has ended.
    pub fn set_live_activity(&self, token: Option<String>, device: Option<String>, sandbox: bool) {
        koan_core::remote::link::set_activity(token.zip(device).map(|(t, d)| (t, d, sandbox)));
    }

    // --- DSP ---------------------------------------------------------------

    pub async fn dsp_overview(self: Arc<Self>) -> DspOverview {
        self.dsp_overview_for(None).await
    }

    /// The profiles, and what `device` plays: the output in use with `None`.
    /// A renderer is named by its UDN.
    pub async fn dsp_overview_for(self: Arc<Self>, device: Option<String>) -> DspOverview {
        offload::offload(move || {
            let device = device.or_else(|| self.dsp_device());
            let mut overview: DspOverview =
                koan_core::audio::dsp::profiles::overview_for(device).into();
            let playing = self.state.renderer();
            overview.names = overview
                .profiles
                .iter()
                .flat_map(|p| p.devices.iter())
                .chain(overview.device.iter())
                .filter_map(|udn| {
                    let name = match &playing {
                        Some(r) if &r.udn == udn => r.name.clone(),
                        _ => koan_core::upnp::discovery::find(udn)?.name,
                    };
                    Some((udn.clone(), name))
                })
                .collect();
            overview
        })
        .await
    }

    /// Import files, folders or zips as one profile and apply it. `name`
    /// replaces the one taken from the files; `rate` is for coefficients with
    /// none of their own, asked for after a `NeedsSampleRate`. Returns the
    /// profile's name.
    pub fn dsp_import(
        self: Arc<Self>,
        paths: Vec<String>,
        name: Option<String>,
        rate: Option<u32>,
    ) -> impl Future<Output = Result<String, KoanError>> + Send + 'static {
        offload::sequenced(move || {
            let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
            let imported =
                koan_core::audio::dsp::import::import(&paths, rate).map_err(dsp_error)?;
            self.save_dsp(imported, name)
        })
    }

    /// What importing `paths` will do: a group of presets, or one profile
    /// combined from them all, with a name to suggest.
    pub async fn dsp_import_plan(self: Arc<Self>, paths: Vec<String>) -> DspImportPlan {
        offload::offload(move || {
            let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
            let plan = koan_core::audio::dsp::import::plan(&paths);
            DspImportPlan {
                group: plan.group,
                files: plan.files,
                name: plan.name,
            }
        })
        .await
    }

    /// Import a selection of files. Whole presets become a profile each and
    /// a group of them called `name`, the first playing; parts of one
    /// profile combine into one called `name`. A file refused does not stop
    /// the others; each refusal is reported, and logged.
    pub fn dsp_import_files(
        self: Arc<Self>,
        paths: Vec<String>,
        name: Option<String>,
        rate: Option<u32>,
    ) -> impl Future<Output = Result<DspImportSummary, KoanError>> + Send + 'static {
        offload::sequenced(move || {
            let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
            let summary =
                koan_core::audio::dsp::profiles::import_files(&paths, name.as_deref(), rate)
                    .map_err(dsp_error)?;
            if !summary.imported.is_empty() {
                self.send_local(PlayerCommand::ReloadDsp)?;
            }
            Ok(DspImportSummary {
                imported: summary.imported,
                refused: summary
                    .refused
                    .into_iter()
                    .map(|(file, reason)| DspImportRefusal { file, reason })
                    .collect(),
                notes: summary.notes,
                group: summary.group,
            })
        })
    }

    /// Play `member` of the group `group`, and none of the others.
    pub fn dsp_select(
        self: Arc<Self>,
        group: String,
        member: String,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            koan_core::audio::dsp::profiles::select(&group, &member)
                .map_err(|message| KoanError::BadArgument { message })?;
            self.send_local(PlayerCommand::ReloadDsp)
        })
    }

    /// Make `name` a group, one layer playing, or a stack of layers.
    pub fn dsp_set_group(
        self: Arc<Self>,
        name: String,
        group: bool,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            koan_core::audio::dsp::profiles::set_group(&name, group)
                .map_err(|message| KoanError::BadArgument { message })?;
            self.send_local(PlayerCommand::ReloadDsp)
        })
    }

    /// Import text: shared from another app, or pasted.
    pub fn dsp_import_text(
        self: Arc<Self>,
        text: String,
        name: Option<String>,
        rate: Option<u32>,
    ) -> impl Future<Output = Result<String, KoanError>> + Send + 'static {
        offload::sequenced(move || {
            let imported =
                koan_core::audio::dsp::import::import_text(&text, rate).map_err(dsp_error)?;
            self.save_dsp(imported, name)
        })
    }

    /// AutoEQ's results whose names match `query`, best first. The first
    /// search of the day may fetch the index.
    pub async fn autoeq_search(
        self: Arc<Self>,
        query: String,
        limit: u32,
    ) -> Result<Vec<AutoEqEntry>, KoanError> {
        offload::offload(move || {
            use koan_core::audio::dsp::autoeq;
            let entries = autoeq::index(autoeq::Freshness::Daily)
                .map_err(|message| KoanError::Remote { message })?;
            Ok(autoeq::search(&entries, &query, limit as usize)
                .into_iter()
                .map(Into::into)
                .collect())
        })
        .await
    }

    /// The makers in AutoEQ's index, alphabetically, with how many results
    /// each has.
    pub async fn autoeq_makers(self: Arc<Self>) -> Result<Vec<AutoEqMaker>, KoanError> {
        offload::offload(move || {
            use koan_core::audio::dsp::autoeq;
            let entries = autoeq::index(autoeq::Freshness::Daily)
                .map_err(|message| KoanError::Remote { message })?;
            Ok(autoeq::makers(&entries)
                .into_iter()
                .map(|(name, results)| AutoEqMaker {
                    name,
                    results: results as u32,
                })
                .collect())
        })
        .await
    }

    /// `maker`'s results, by model, AutoEQ's preferred source first within
    /// each.
    pub async fn autoeq_models(
        self: Arc<Self>,
        maker: String,
    ) -> Result<Vec<AutoEqEntry>, KoanError> {
        offload::offload(move || {
            use koan_core::audio::dsp::autoeq;
            let entries = autoeq::index(autoeq::Freshness::Daily)
                .map_err(|message| KoanError::Remote { message })?;
            Ok(autoeq::models(&entries, &maker)
                .into_iter()
                .map(Into::into)
                .collect())
        })
        .await
    }

    /// Install the AutoEQ result `name`, measured by `measured_by`, as a
    /// profile, and play `device` through it if given. Answers with the
    /// profile's name.
    pub async fn autoeq_install(
        self: Arc<Self>,
        name: String,
        measured_by: String,
        device: Option<String>,
    ) -> Result<String, KoanError> {
        // The download can take as long as GitHub does, so it stays off the
        // lane transport commands queue on; only the assignment goes there.
        let profile = offload::offload(move || {
            use koan_core::audio::dsp::autoeq;
            let entries = autoeq::index(autoeq::Freshness::Kept)
                .map_err(|message| KoanError::Remote { message })?;
            let entry = autoeq::find(&entries, &name, Some(&measured_by)).ok_or_else(|| {
                KoanError::NotFound {
                    message: format!("{name} is no longer in AutoEQ's index"),
                }
            })?;
            autoeq::install(entry).map_err(|message| KoanError::Remote { message })
        })
        .await?;
        offload::sequenced(move || {
            match device {
                Some(device) => self.assign_dsp(Some(profile.clone()), &device)?,
                None => self.send_local(PlayerCommand::ReloadDsp)?,
            }
            Ok(profile)
        })
        .await
    }

    /// The AutoEQ result the output in use is, by its name, while it has no
    /// profile and the suggestion has not been turned down. `None` for a
    /// renderer, whose name is the user's to choose.
    pub async fn autoeq_suggestion(self: Arc<Self>) -> Option<AutoEqOffer> {
        use koan_core::audio::dsp::autoeq::{self, Offer};
        offload::offload(move || {
            if self.state.renderer().is_some() {
                return None;
            }
            let device = koan_core::audio::dsp::profiles::current_device()?;
            Some(match autoeq::suggestion(&device).ok().flatten()? {
                Offer::Profile(e) => AutoEqOffer::Profile { entry: (&e).into() },
                Offer::Search(query) => AutoEqOffer::Search { query },
            })
        })
        .await
    }

    /// Stop suggesting an AutoEQ profile for the output in use.
    pub fn autoeq_dismiss(
        self: Arc<Self>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            let device = self.dsp_device().ok_or(KoanError::Audio {
                message: "no output device".into(),
            })?;
            koan_core::audio::dsp::autoeq::dismiss(&device)
                .map_err(|message| KoanError::BadArgument { message })
        })
    }

    /// The targets `name`'s correction can be moved to, for one installed
    /// from AutoEQ whose target is known.
    pub async fn dsp_targets(self: Arc<Self>, name: String) -> Option<DspTargets> {
        offload::offload(move || {
            let t = koan_core::audio::dsp::profiles::target_choices(&name)?;
            Some(DspTargets {
                made_for: t.made_for.map(|m| DspTargetOption {
                    id: m.id.into(),
                    name: m.name.into(),
                    does: m.does.into(),
                    character: m.character.into(),
                }),
                chosen: t.chosen,
                choices: t.choices.into_iter().map(Into::into).collect(),
            })
        })
        .await
    }

    /// Say what `name` is for. A second correction in a chain is refused,
    /// naming the first.
    pub fn dsp_set_role(
        self: Arc<Self>,
        name: String,
        role: crate::types::DspRole,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            koan_core::audio::dsp::profiles::set_role(&name, role.into())
                .map_err(|message| KoanError::BadArgument { message })?;
            self.send_local(PlayerCommand::ReloadDsp)
        })
    }

    /// The target a ready-made EQ was made for, by id, or `None` when it is
    /// not known, which leaves target switching off.
    pub fn dsp_set_made_for(
        self: Arc<Self>,
        name: String,
        target: Option<String>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            koan_core::audio::dsp::profiles::set_made_for(&name, target.as_deref())
                .map_err(|message| KoanError::BadArgument { message })?;
            self.send_local(PlayerCommand::ReloadDsp)
        })
    }

    /// The targets for a kind of headphone, in-ear or over-ear, or for a
    /// speaker, with what each sounds like: shipped ones, then those added.
    pub async fn dsp_targets_for(self: Arc<Self>, ear: DspEarKind) -> Vec<DspTargetOption> {
        offload::offload(move || {
            use koan_core::audio::dsp::targets::{self, Ear};
            let ear = Ear::from(ear);
            let mut out: Vec<DspTargetOption> = targets::TARGETS
                .iter()
                .filter(|t| t.ear == ear)
                .map(|t| DspTargetOption {
                    id: t.id.into(),
                    name: t.name.into(),
                    does: t.does.into(),
                    character: t.character.into(),
                })
                .collect();
            out.extend(targets::added().into_iter().map(|a| DspTargetOption {
                id: a.id,
                name: a.name,
                does: String::new(),
                character: String::new(),
            }));
            out
        })
        .await
    }

    /// What correcting the measurement in `text` to `target` would do, before
    /// it is saved: the measurement, the target, the predicted response and
    /// the EQ itself.
    pub async fn dsp_preview_measurement(
        self: Arc<Self>,
        text: String,
        target: String,
    ) -> Result<DspResponse, KoanError> {
        offload::offload(move || {
            koan_core::audio::dsp::profiles::preview_measurement(&text, &target, 48000)
                .map(Into::into)
                .map_err(|message| KoanError::BadArgument { message })
        })
        .await
    }

    /// What `text` is read as, as a measurement — a speaker's or a
    /// headphone's, and for a speaker's Klippel export which of its curves —
    /// or why it cannot be read.
    pub async fn dsp_describe_measurement(
        self: Arc<Self>,
        text: String,
    ) -> Result<DspMeasurementReading, KoanError> {
        offload::offload(move || {
            koan_core::audio::dsp::profiles::describe_measurement(&text)
                .map(Into::into)
                .map_err(|message| KoanError::BadArgument { message })
        })
        .await
    }

    /// Measurements on squig.link sites whose name has each word of `query`,
    /// best first.
    pub async fn dsp_squig_search(
        self: Arc<Self>,
        query: String,
    ) -> Result<Vec<SquigHit>, KoanError> {
        offload::offload(move || {
            koan_core::audio::dsp::squig::search(&query, 60)
                .map(|hits| hits.into_iter().map(Into::into).collect())
                .map_err(|message| KoanError::BadArgument { message })
        })
        .await
    }

    /// The measurement `file` on the squig.link site `site`, its channels
    /// averaged, as frequency and level text for `dspSaveMeasured`.
    pub async fn dsp_squig_fetch(
        self: Arc<Self>,
        site: String,
        file: String,
    ) -> Result<String, KoanError> {
        offload::offload(move || {
            use koan_core::audio::dsp::squig;
            let site = squig::site(&site).ok_or(KoanError::BadArgument {
                message: format!("{site} is not a squig.link site koan searches"),
            })?;
            let hit = squig::Hit {
                site,
                brand: String::new(),
                model: file.clone(),
                variant: String::new(),
                file,
            };
            squig::fetch(&hit).map_err(|message| KoanError::BadArgument { message })
        })
        .await
    }

    /// Save the headphone or speaker `name`, measured as `text`, corrected
    /// to `target`, crediting `source` where the measurement came from one.
    pub fn dsp_save_measured(
        self: Arc<Self>,
        name: String,
        text: String,
        ear: DspEarKind,
        target: String,
        source: Option<String>,
    ) -> impl Future<Output = Result<String, KoanError>> + Send + 'static {
        offload::sequenced(move || {
            let name = koan_core::audio::dsp::profiles::save_measured_from(
                &name,
                &text,
                ear.into(),
                &target,
                source.as_deref(),
            )
            .map_err(|message| KoanError::BadArgument { message })?;
            self.send_local(PlayerCommand::ReloadDsp)?;
            Ok(name)
        })
    }

    /// What splitting the baked EQ `name` would give, with the headphones'
    /// measurement `text` and `target` as neutral: the correction, the
    /// tuning, their sum, and the EQ itself as `original`.
    pub async fn dsp_preview_split(
        self: Arc<Self>,
        name: String,
        text: String,
        target: String,
    ) -> Result<DspResponse, KoanError> {
        offload::offload(move || {
            koan_core::audio::dsp::profiles::preview_split(&name, &text, &target, 48000)
                .map(Into::into)
                .map_err(|message| KoanError::BadArgument { message })
        })
        .await
    }

    /// Split the baked EQ `name` into a correction from the headphones'
    /// measurement and a tuning made against `target`; the outputs that
    /// played it play the two. The new profiles' names, correction first.
    pub fn dsp_split_baked(
        self: Arc<Self>,
        name: String,
        text: String,
        in_ear: bool,
        target: String,
    ) -> impl Future<Output = Result<Vec<String>, KoanError>> + Send + 'static {
        offload::sequenced(move || {
            use koan_core::config::DspEar;
            let ear = if in_ear { DspEar::In } else { DspEar::Over };
            let (correction, tuning) =
                koan_core::audio::dsp::profiles::split_baked(&name, &text, ear, &target)
                    .map_err(|message| KoanError::BadArgument { message })?;
            self.send_local(PlayerCommand::ReloadDsp)?;
            Ok(vec![correction, tuning])
        })
    }

    /// The account's EQs deleted in the last thirty days, newest first.
    pub async fn dsp_deleted(self: Arc<Self>) -> Result<Vec<DeletedDsp>, KoanError> {
        offload::offload(move || {
            const DAY_MS: i64 = 24 * 60 * 60 * 1000;
            let now = chrono::Utc::now().timestamp_millis();
            Ok(client_offering(profile::DSP_DELETED, "restore EQs")?
                .koan_dsp_deleted()
                .map_err(remote_error)?
                .into_iter()
                .map(|p| DeletedDsp {
                    uid: p.uid,
                    name: p.name,
                    days_left: ((p.expires_at - now + DAY_MS - 1) / DAY_MS).clamp(1, 30) as u32,
                })
                .collect())
        })
        .await
    }

    /// Bring a deleted EQ back on every device, from the server's copy.
    pub async fn dsp_restore(self: Arc<Self>, uid: String) -> Result<(), KoanError> {
        // Off the player's lane: the sync may fetch impulse files.
        offload::offload(move || {
            client_offering(profile::DSP_DELETED, "restore EQs")?
                .koan_dsp_restore(&uid)
                .map_err(remote_error)?;
            let db = self.db()?;
            if koan_core::remote::dsp_sync::sync(&db).changed() {
                self.library_changed();
                self.send_local(PlayerCommand::ReloadDsp)?;
            }
            Ok(())
        })
        .await
    }

    /// Move `name`'s correction to the target `id`, or with `None` back to the
    /// one it was made for.
    pub fn dsp_choose_target(
        self: Arc<Self>,
        name: String,
        id: Option<String>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            koan_core::audio::dsp::profiles::choose_target(&name, id.as_deref())
                .map_err(|message| KoanError::BadArgument { message })?;
            self.send_local(PlayerCommand::ReloadDsp)
        })
    }

    /// Add a target from a CSV of frequency and level, or a squig.link
    /// export, to choose from for every correction of its kind.
    pub async fn dsp_add_target(
        self: Arc<Self>,
        path: String,
    ) -> Result<DspTargetOption, KoanError> {
        offload::offload(move || {
            let added = koan_core::audio::dsp::targets::add(std::path::Path::new(&path))
                .map_err(|message| KoanError::BadArgument { message })?;
            Ok(DspTargetOption {
                id: added.id,
                name: added.name,
                does: String::new(),
                character: String::new(),
            })
        })
        .await
    }

    /// Make `name` a stack of `layers`, in order, creating it if there is
    /// none. Refused where it could not play.
    pub fn dsp_set_layers(
        self: Arc<Self>,
        name: String,
        layers: Vec<DspLayerInfo>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            let layers = layers
                .into_iter()
                .map(|l| koan_core::config::DspLayer {
                    profile: l.profile,
                    on: l.on,
                })
                .collect();
            koan_core::audio::dsp::profiles::set_layers(&name, layers)
                .map_err(|message| KoanError::BadArgument { message })?;
            self.send_local(PlayerCommand::ReloadDsp)
        })
    }

    /// Set filter `index` of `name`, a parametric band, to `kind` at `freq`,
    /// `gain_db` and `q`, held within the ranges a band may have.
    pub fn dsp_set_band(
        self: Arc<Self>,
        name: String,
        index: u32,
        kind: String,
        freq: f64,
        gain_db: f64,
        q: f64,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            koan_core::audio::dsp::profiles::set_band(
                &name,
                index as usize,
                &kind,
                freq,
                gain_db,
                q,
            )
            .map_err(|message| KoanError::BadArgument { message })?;
            self.send_local(PlayerCommand::ReloadDsp)
        })
    }

    /// `dsp_set_band`, unless filter `index` is no longer `expected`, the
    /// band as the caller last read it: an index names a place in the list,
    /// and a filter added or removed elsewhere would put another there. Says
    /// what it stored, which an edit following this one names.
    #[allow(clippy::too_many_arguments)]
    pub fn dsp_edit_band(
        self: Arc<Self>,
        name: String,
        index: u32,
        expected: DspBand,
        kind: String,
        freq: f64,
        gain_db: f64,
        q: f64,
    ) -> impl Future<Output = Result<DspEdited, KoanError>> + Send + 'static {
        offload::sequenced(move || {
            let expected = expected.to_filter().ok_or_else(|| KoanError::BadArgument {
                message: format!("{name} band {} is not a band", index + 1),
            })?;
            let stored = koan_core::audio::dsp::profiles::edit_band(
                &name,
                index as usize,
                Some(&expected),
                &kind,
                freq,
                gain_db,
                q,
            )
            .map_err(|message| KoanError::BadArgument { message })?;
            if matches!(
                stored,
                koan_core::audio::dsp::profiles::Edited::Stored { changed: true, .. }
            ) {
                self.send_local(PlayerCommand::ReloadDsp)?;
            }
            Ok(stored.into())
        })
    }

    /// `dsp_set_curve`, unless filter `index` is no longer `expected`, as
    /// `dsp_edit_band` is.
    pub fn dsp_edit_curve(
        self: Arc<Self>,
        name: String,
        index: u32,
        expected: DspBand,
        points: Vec<DspPoint>,
    ) -> impl Future<Output = Result<DspEdited, KoanError>> + Send + 'static {
        offload::sequenced(move || {
            let expected = expected.to_filter().ok_or_else(|| KoanError::BadArgument {
                message: format!("{name} filter {} is not a curve", index + 1),
            })?;
            let points: Vec<(f64, f64)> = points.iter().map(|p| (p.hz, p.db)).collect();
            let stored = koan_core::audio::dsp::profiles::edit_curve(
                &name,
                index as usize,
                Some(&expected),
                &points,
            )
            .map_err(|message| KoanError::BadArgument { message })?;
            if matches!(
                stored,
                koan_core::audio::dsp::profiles::Edited::Stored { changed: true, .. }
            ) {
                self.send_local(PlayerCommand::ReloadDsp)?;
            }
            Ok(stored.into())
        })
    }

    /// Set the points of `name`'s graphic curve `index`, held within a
    /// band's ranges and put in order of frequency.
    pub fn dsp_set_curve(
        self: Arc<Self>,
        name: String,
        index: u32,
        points: Vec<DspPoint>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            let points: Vec<(f64, f64)> = points.iter().map(|p| (p.hz, p.db)).collect();
            koan_core::audio::dsp::profiles::set_curve(&name, index as usize, &points)
                .map_err(|message| KoanError::BadArgument { message })?;
            self.send_local(PlayerCommand::ReloadDsp)
        })
    }

    /// Add a flat band at 1 kHz to `name`, on `channel` alone or on both;
    /// its index among the filters.
    pub fn dsp_add_band(
        self: Arc<Self>,
        name: String,
        channel: Option<u16>,
    ) -> impl Future<Output = Result<u32, KoanError>> + Send + 'static {
        offload::sequenced(move || {
            let index = koan_core::audio::dsp::profiles::add_band(&name, channel)
                .map_err(|message| KoanError::BadArgument { message })?;
            self.send_local(PlayerCommand::ReloadDsp)?;
            Ok(index as u32)
        })
    }

    /// Make the EQ `name`, eight bands from `starter`.
    pub fn dsp_create_eq(
        self: Arc<Self>,
        name: String,
        starter: DspStarter,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            koan_core::audio::dsp::profiles::create_eq(&name, starter.into())
                .map_err(|message| KoanError::BadArgument { message })
        })
    }

    /// Give `name` a list of bands for each channel, or one for both from
    /// channel `keep`.
    pub fn dsp_set_stereo(
        self: Arc<Self>,
        name: String,
        stereo: bool,
        keep: u16,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            koan_core::audio::dsp::profiles::set_stereo(&name, stereo, keep)
                .map_err(|message| KoanError::BadArgument { message })?;
            self.send_local(PlayerCommand::ReloadDsp)
        })
    }

    /// Have `device` play filters alone, its correction taken off, or
    /// correct for a headphone again.
    pub fn dsp_set_filters_only(
        self: Arc<Self>,
        device: String,
        only: bool,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            koan_core::audio::dsp::profiles::set_filters_only(&device, only)
                .map_err(|message| KoanError::BadArgument { message })?;
            self.send_local(PlayerCommand::ReloadDsp)
        })
    }

    /// Take filter `index` out of `name`.
    pub fn dsp_remove_filter(
        self: Arc<Self>,
        name: String,
        index: u32,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            koan_core::audio::dsp::profiles::remove_filter(&name, index as usize)
                .map_err(|message| KoanError::BadArgument { message })?;
            self.send_local(PlayerCommand::ReloadDsp)
        })
    }

    /// `dsp_remove_filter`, unless filter `index` is no longer `expected`,
    /// the filter as the caller last read it, as `dsp_edit_band` is.
    pub fn dsp_remove_edited(
        self: Arc<Self>,
        name: String,
        index: u32,
        expected: DspBand,
    ) -> impl Future<Output = Result<DspEdited, KoanError>> + Send + 'static {
        offload::sequenced(move || {
            let is = |f: &koan_core::config::DspFilter| DspBand::from(f.clone()) == expected;
            let removed =
                koan_core::audio::dsp::profiles::remove_edited(&name, index as usize, Some(is))
                    .map_err(|message| KoanError::BadArgument { message })?;
            if matches!(
                removed,
                koan_core::audio::dsp::profiles::Edited::Stored { .. }
            ) {
                self.send_local(PlayerCommand::ReloadDsp)?;
            }
            Ok(removed.into())
        })
    }

    /// What the output in use plays: its correction, and the tuning on top
    /// adjusted to the correction's target.
    pub async fn dsp_output_response(self: Arc<Self>, rate: u32) -> Option<DspResponse> {
        let engine = self.clone();
        let device = offload::offload(move || engine.dsp_device()).await?;
        self.dsp_output_response_for(device, rate).await
    }

    /// What `device` plays, whether or not it is the output in use.
    pub async fn dsp_output_response_for(
        self: Arc<Self>,
        device: String,
        rate: u32,
    ) -> Option<DspResponse> {
        offload::offload(move || {
            koan_core::audio::dsp::profiles::output_response(&device, rate).map(Into::into)
        })
        .await
    }

    /// Make `device`'s tuning `tuning`: EQs in the order they play, each on
    /// or off.
    pub fn dsp_set_tunings(
        self: Arc<Self>,
        device: String,
        tuning: Vec<DspTuningEntry>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            let list: Vec<(String, bool)> = tuning.into_iter().map(|t| (t.name, t.on)).collect();
            koan_core::audio::dsp::profiles::set_tunings(&device, &list)
                .map_err(|message| KoanError::BadArgument { message })?;
            self.send_local(PlayerCommand::ReloadDsp)
        })
    }

    /// Save `device`'s correction and tuning as the preset `name`.
    pub fn dsp_save_preset(
        self: Arc<Self>,
        device: String,
        name: String,
    ) -> impl Future<Output = Result<String, KoanError>> + Send + 'static {
        offload::sequenced(move || {
            let saved = koan_core::audio::dsp::profiles::save_preset(&device, &name)
                .map_err(|message| KoanError::BadArgument { message })?;
            // What plays is called by its new name.
            self.send_local(PlayerCommand::ReloadDsp)?;
            Ok(saved)
        })
    }

    /// Set `device` from the preset `name`, or flat with `None`.
    pub fn dsp_apply_preset(
        self: Arc<Self>,
        device: String,
        name: Option<String>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            koan_core::audio::dsp::profiles::apply_preset(&device, name.as_deref())
                .map_err(|message| KoanError::BadArgument { message })?;
            self.send_local(PlayerCommand::ReloadDsp)
        })
    }

    /// Put `name` back as it was imported.
    pub fn dsp_revert(
        self: Arc<Self>,
        name: String,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            koan_core::audio::dsp::profiles::revert(&name)
                .map_err(|message| KoanError::BadArgument { message })?;
            self.send_local(PlayerCommand::ReloadDsp)
        })
    }

    /// A copy of `name` as it is now, under `new` or "<name> copy". The
    /// copy's name.
    pub fn dsp_duplicate(
        self: Arc<Self>,
        name: String,
        new: Option<String>,
    ) -> impl Future<Output = Result<String, KoanError>> + Send + 'static {
        offload::sequenced(move || {
            koan_core::audio::dsp::profiles::duplicate(&name, new.as_deref())
                .map_err(|message| KoanError::BadArgument { message })
        })
    }

    /// `name`'s filters and headroom as they are, for `dsp_save_as_copy` to
    /// put back. Opaque.
    pub async fn dsp_snapshot(self: Arc<Self>, name: String) -> Option<String> {
        offload::offload(move || koan_core::audio::dsp::profiles::snapshot(&name)).await
    }

    /// Keep `name` as it is now as a copy, under `new` or "<name> copy", and
    /// put `name` back to `before` (a `dsp_snapshot`), or to its file. On
    /// `device`, the copy takes its place in the tuning where the tuning names
    /// it.
    pub fn dsp_save_as_copy(
        self: Arc<Self>,
        name: String,
        new: Option<String>,
        before: Option<String>,
        device: Option<String>,
    ) -> impl Future<Output = Result<DspSavedCopy, KoanError>> + Send + 'static {
        offload::sequenced(move || {
            let copy = koan_core::audio::dsp::profiles::save_as_copy(
                &name,
                new.as_deref(),
                before.as_deref(),
                device.as_deref(),
            )
            .map_err(|message| KoanError::BadArgument { message })?;
            self.send_local(PlayerCommand::ReloadDsp)?;
            Ok(DspSavedCopy {
                name: copy.name,
                placed: copy.placed,
            })
        })
    }

    /// The target the tuning `name` was made against, or `None` when that is
    /// not known, which plays it as it is on any correction.
    pub fn dsp_set_tuned_for(
        self: Arc<Self>,
        name: String,
        target: Option<String>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            koan_core::audio::dsp::profiles::set_tuned_for(&name, target.as_deref())
                .map_err(|message| KoanError::BadArgument { message })?;
            self.send_local(PlayerCommand::ReloadDsp)
        })
    }

    /// What the tuning `name` looks made against on `device` (the output in
    /// use with `None`), where it does not say.
    pub async fn dsp_suggest_made_against(
        self: Arc<Self>,
        name: String,
        device: Option<String>,
    ) -> Option<DspTargetName> {
        offload::offload(move || {
            let device = device.or_else(|| self.dsp_device())?;
            koan_core::audio::dsp::profiles::suggest_made_against(&name, &device)
                .map(|(id, name)| DspTargetName { id, name })
        })
        .await
    }

    /// What the tuning `name` adds on `device`'s correction for each target
    /// it could be said to be made against.
    pub async fn dsp_made_against_previews(
        self: Arc<Self>,
        name: String,
        device: Option<String>,
    ) -> Vec<DspMadeAgainstPreview> {
        offload::offload(move || {
            let Some(device) = device.or_else(|| self.dsp_device()) else {
                return Vec::new();
            };
            koan_core::audio::dsp::profiles::made_against_previews(&name, &device)
                .into_iter()
                .map(|(target, db)| DspMadeAgainstPreview { target, db })
                .collect()
        })
        .await
    }

    /// What `name` does to the sound at `rate`, for drawing. `None` for a
    /// profile that is not there or would not play.
    pub async fn dsp_response(self: Arc<Self>, name: String, rate: u32) -> Option<DspResponse> {
        offload::offload(move || {
            koan_core::audio::dsp::profiles::response(&name, rate).map(Into::into)
        })
        .await
    }

    /// What `name` would draw with band `index` set so, nothing saved: for
    /// the graph to follow a drag.
    #[allow(clippy::too_many_arguments)]
    pub async fn dsp_preview_band(
        self: Arc<Self>,
        name: String,
        index: u32,
        kind: String,
        freq: f64,
        gain_db: f64,
        q: f64,
        rate: u32,
    ) -> Option<DspResponse> {
        offload::offload(move || {
            koan_core::audio::dsp::profiles::preview_band(
                &name,
                index as usize,
                &kind,
                freq,
                gain_db,
                q,
                rate,
            )
            .map(Into::into)
        })
        .await
    }

    /// What `name` would draw with curve `index` set to `points`, nothing
    /// saved.
    pub async fn dsp_preview_curve(
        self: Arc<Self>,
        name: String,
        index: u32,
        points: Vec<DspPoint>,
        rate: u32,
    ) -> Option<DspResponse> {
        offload::offload(move || {
            let points: Vec<(f64, f64)> = points.iter().map(|p| (p.hz, p.db)).collect();
            koan_core::audio::dsp::profiles::preview_curve(&name, index as usize, &points, rate)
                .map(Into::into)
        })
        .await
    }

    pub async fn dsp_detail(self: Arc<Self>, name: String) -> Option<DspProfileDetail> {
        offload::offload(move || {
            let mut detail: DspProfileDetail =
                koan_core::audio::dsp::profiles::detail(&name)?.into();
            if let Ok(db) = self.db() {
                if detail.everywhere {
                    detail.sync_problem = koan_core::remote::dsp_sync::refusal(&db, &name);
                }
                detail.sync_note = koan_core::remote::dsp_sync::note(&db, &name);
            }
            Some(detail)
        })
        .await
    }

    /// Keep `name` on every device of the account, or on this one alone.
    pub fn dsp_set_scope(
        self: Arc<Self>,
        name: String,
        everywhere: bool,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            use koan_core::config::DspScope;
            let to = if everywhere {
                DspScope::Everywhere
            } else {
                DspScope::Device
            };
            koan_core::audio::dsp::profiles::set_scope(&name, to)
                .map_err(|message| KoanError::BadArgument { message })
        })
    }

    pub fn dsp_rename(
        self: Arc<Self>,
        old: String,
        new: String,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            koan_core::audio::dsp::profiles::rename(&old, &new)
                .map_err(|message| KoanError::BadArgument { message })?;
            self.send_local(PlayerCommand::ReloadDsp)
        })
    }

    /// Play the current output through `profile`, or untouched with `None`.
    pub fn dsp_assign(
        self: Arc<Self>,
        profile: Option<String>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            let device = self.dsp_device().ok_or(KoanError::Audio {
                message: "no output device".into(),
            })?;
            self.assign_dsp(profile, &device)
        })
    }

    /// Play `device` through `profile`, or untouched with `None`, whether or
    /// not it is the output in use. A renderer is named by its UDN.
    pub fn dsp_assign_device(
        self: Arc<Self>,
        device: String,
        profile: Option<String>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || self.assign_dsp(profile, &device))
    }

    /// Delete the profile `name` and its files. Taking an EQ out of a chain
    /// or a stack is `dsp_set_tunings` or `dsp_set_layers`, never this.
    pub fn dsp_delete(
        self: Arc<Self>,
        name: String,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            koan_core::audio::dsp::profiles::delete(&name)
                .map_err(|message| KoanError::BadArgument { message })?;
            self.send_local(PlayerCommand::ReloadDsp)
        })
    }

    /// Hand the engine the app's audio session, before anything can play.
    /// Does nothing off iOS and tvOS.
    pub fn set_audio_session(&self, host: Arc<dyn AudioSessionHost>) {
        #[cfg(any(target_os = "ios", target_os = "tvos"))]
        koan_core::audio::ios_backend::set_session(Arc::new(SessionBridge(host)));
        #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
        let _ = host;
    }

    /// Hand the engine Android's `NsdManager`, to find koan devices on the
    /// network and be found. Does nothing off Android.
    pub fn set_nearby_host(&self, host: Arc<dyn NearbyHost>) {
        #[cfg(target_os = "android")]
        koan_core::remote::nearby::nsd::set_host(Arc::new(NearbyBridge(host)));
        #[cfg(not(target_os = "android"))]
        let _ = host;
    }

    /// A koan device the app's `NsdManager` resolved. Does nothing off
    /// Android.
    pub fn nearby_found(&self, name: String, host: String, port: u16, txt: Vec<TxtEntry>) {
        #[cfg(target_os = "android")]
        koan_core::remote::nearby::nsd::found(
            name,
            host,
            port,
            txt.into_iter().map(|e| (e.key, e.value)).collect(),
        );
        #[cfg(not(target_os = "android"))]
        let _ = (name, host, port, txt);
    }

    /// A koan device's service gone from the network.
    pub fn nearby_lost(&self, name: String) {
        #[cfg(target_os = "android")]
        koan_core::remote::nearby::nsd::gone(&name);
        #[cfg(not(target_os = "android"))]
        let _ = name;
    }

    /// Whether the system refuses the app the local network: Android 17's
    /// permission, denied. Shown where Settings explains it on Apple.
    pub fn nearby_blocked(&self, blocked: bool) {
        #[cfg(target_os = "android")]
        koan_core::remote::nearby::nsd::blocked(blocked);
        #[cfg(not(target_os = "android"))]
        let _ = blocked;
    }

    /// Hand the engine the platform's Wi-Fi, for UPnP discovery: the address
    /// searches go out of, and the lock that lets multicast in while they run.
    pub fn set_multicast_host(&self, host: Arc<dyn MulticastHost>) {
        koan_core::upnp::discovery::set_network(Arc::new(MulticastBridge(host)));
    }

    /// Hand the engine Android's `AudioManager`, for bit-perfect output to a
    /// USB DAC. Until it is given, output goes through the system mixer.
    pub fn set_output_host(&self, host: Arc<dyn AndroidOutputHost>) {
        koan_core::audio::bit_perfect::set_host(Arc::new(OutputBridge(host)));
    }

    /// The name of the port iOS routes audio to, on each route change: what
    /// profiles are chosen by on a phone, and the cue to read the session's
    /// rate again. On Android, the media route's name, which is what the
    /// phone's output is called; its output is restarted by the app. Does
    /// nothing elsewhere.
    pub fn set_audio_route(
        self: Arc<Self>,
        name: String,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        #[cfg(any(target_os = "ios", target_os = "tvos"))]
        {
            offload::sequenced(move || {
                koan_core::audio::ios_backend::set_route(name);
                self.send_local(PlayerCommand::RouteChanged)
            })
        }
        #[cfg(target_os = "android")]
        {
            koan_core::audio::android_backend::set_route(name);
            std::future::ready(Ok(()))
        }
        #[cfg(not(any(target_os = "ios", target_os = "tvos", target_os = "android")))]
        {
            let _ = name;
            std::future::ready(Ok(()))
        }
    }

    // --- Settings ----------------------------------------------------------

    /// The kōan theme, or the platform's look. Saved in the background; it
    /// takes effect on the next launch, since every view is drawn in the theme
    /// read at start.
    pub fn set_theme(&self, koan: bool) {
        let theme = if koan { "koan" } else { "system" };
        save_appearance("theme", move |cfg| cfg.appearance.theme = theme.into());
    }

    /// Colours from the record, or koan's own. Saved in the background; the
    /// app redraws from its own copy.
    pub fn set_record_colours(&self, on: bool) {
        save_appearance("record_colours", move |cfg| {
            cfg.appearance.record_colours = on
        });
    }

    /// The wash under the whole window, or panels on grounds of their own.
    /// Saved in the background; the app redraws from its own copy.
    pub fn set_wash_window(&self, on: bool) {
        save_appearance("wash_window", move |cfg| cfg.appearance.wash_window = on);
    }

    /// The rainbow, on this device. Saved in the background; the app redraws
    /// from its own copy.
    pub fn set_rainbow(&self, on: bool) {
        save_appearance("rainbow", move |cfg| cfg.appearance.rainbow = on);
    }

    /// Show icons beside labels in the kōan theme, or not. Saved in the
    /// background; the app redraws from its own copy.
    pub fn set_theme_icons(&self, on: bool) {
        save_appearance("theme_icons", move |cfg| cfg.appearance.theme_icons = on);
    }

    /// Text size on the Mac, in percent (see `appearance.text_size`). Saved in
    /// the background; the app redraws from its own copy.
    pub fn set_text_size(&self, percent: u16) {
        save_appearance("text_size", move |cfg| cfg.appearance.text_size = percent);
    }

    /// How far the kōan theme holds the wash to its contrast limit, in percent
    /// (see `appearance.wash_tint`). Saved in the background; the app redraws
    /// from its own copy.
    pub fn set_wash_tint(&self, percent: u8) {
        let percent = u16::from(percent.min(100));
        save_appearance("wash_tint", move |cfg| cfg.appearance.wash_tint = percent);
    }

    /// How fast the kōan theme's wash drifts, in percent of its own pace (see
    /// `appearance.wash_drift`). Saved in the background; the app redraws
    /// from its own copy.
    pub fn set_wash_drift(&self, percent: u16) {
        let percent = percent.min(200);
        save_appearance("wash_drift", move |cfg| cfg.appearance.wash_drift = percent);
    }

    /// How far the kōan theme's wash turns as it drifts, in degrees (see
    /// `appearance.wash_turn`). Saved in the background; the app redraws from
    /// its own copy.
    pub fn set_wash_turn(&self, degrees: u8) {
        let degrees = u16::from(degrees.min(10));
        save_appearance("wash_turn", move |cfg| cfg.appearance.wash_turn = degrees);
    }

    /// Wait for every setting still being saved to land. For the app to call as
    /// it quits, since a change made just before would otherwise go with the
    /// process: the theme, which takes effect on the next launch, most of all.
    /// Gives up after two seconds, so a disk that has gone away cannot hang the
    /// quit.
    pub fn flush_settings(&self) {
        if !APPEARANCE.settle_within(std::time::Duration::from_secs(2)) {
            log::warn!("settings: still saving as the app quit");
        }
    }

    /// How the app is drawn, from `[appearance]`, once every change still
    /// being saved has landed. Read once, as the app opens: a change takes
    /// effect on the next launch.
    pub fn appearance(&self) -> Appearance {
        APPEARANCE.settle();
        let cfg = Config::cached();
        Appearance {
            koan: cfg.appearance.theme == "koan",
            icons: cfg.appearance.theme_icons,
            record_colours: cfg.appearance.record_colours,
            wash_window: cfg.appearance.wash_window,
            rainbow: cfg.appearance.rainbow,
            text_size: cfg.appearance.text_size,
            wash_tint: cfg.appearance.wash_tint.min(100) as u8,
            wash_drift: cfg.appearance.wash_drift.min(200),
            wash_turn: cfg.appearance.wash_turn.min(10) as u8,
        }
    }

    /// The whole configuration, as the settings window shows it.
    pub async fn settings(self: Arc<Self>) -> Settings {
        offload::offload(move || read_settings(self.db().ok().as_deref())).await
    }

    /// Write the settings back.
    ///
    /// Each setting lands in the file that owns it — `Config::persist` routes
    /// folders and the server account to `config.local.toml` and taste like
    /// ReplayGain to `config.toml`. The password is not here; it goes through
    /// `sign_in_remote`.
    pub async fn update_settings(self: Arc<Self>, s: Settings) -> Result<(), KoanError> {
        offload::offload(move || write_settings(None, &s)).await
    }

    /// Write back what differs between `read`, the settings as the caller
    /// read them, and `s`, the same with its edits made: a field nobody here
    /// edited keeps whatever the file holds now, though a sign-in, another
    /// window or the terminal UI wrote it after `read` was taken.
    pub async fn update_settings_since(
        self: Arc<Self>,
        read: Settings,
        s: Settings,
    ) -> Result<(), KoanError> {
        offload::offload(move || write_settings(Some(&read), &s)).await
    }

    /// Ask the running library task to stop.
    ///
    /// It stops between transactions and keeps what it had already committed —
    /// a cancelled scan is a shorter scan, not an undone one.
    pub fn cancel_library_task(&self) {
        self.cancel_library_task
            .store(true, std::sync::atomic::Ordering::Relaxed);
        // The folder watcher's scans, which this app did not start.
        koan_core::index::lane::cancel_all();
    }

    /// Sign in to a Subsonic/Navidrome server.
    ///
    /// Checked against the server before anything is written; the credentials
    /// then go to `config.local.toml`. `code` is the second factor of a koan
    /// account with two-step sign-in: `NeedsSecondFactor` asks for it.
    pub async fn sign_in_remote(
        self: Arc<Self>,
        url: String,
        username: String,
        password: String,
        code: Option<String>,
    ) -> Result<(), KoanError> {
        use koan_core::helpers::SignInError;
        offload::offload(move || {
            serve::refuse_while_sharing()?;
            self.signing_in(|| {
                koan_core::helpers::set_remote_credentials(
                    &url,
                    &username,
                    &password,
                    code.as_deref(),
                )
            })
            .map_err(|e| match e {
                SignInError::NeedsSecondFactor { message } => {
                    KoanError::NeedsSecondFactor { message }
                }
                e => KoanError::BadArgument {
                    message: e.to_string(),
                },
            })
        })
        .await
    }

    /// Sign in to a koan server with an API key the account already holds.
    pub async fn sign_in_remote_with_key(
        self: Arc<Self>,
        url: String,
        username: String,
        api_key: String,
    ) -> Result<(), KoanError> {
        offload::offload(move || {
            serve::refuse_while_sharing()?;
            self.signing_in(|| koan_core::helpers::set_remote_api_key(&url, &username, &api_key))
                .map_err(|e| KoanError::BadArgument {
                    message: e.to_string(),
                })
        })
        .await
    }

    /// Join a server with an invite: its token traded for an API key of this
    /// device's own, or the password a pasted address carries. Checked against
    /// the server before anything is written.
    pub async fn join_invite(self: Arc<Self>, invite: Invite) -> Result<(), KoanError> {
        offload::offload(move || {
            serve::refuse_while_sharing()?;
            let invite = koan_core::invite::Invite {
                server: invite.server,
                username: invite.username,
                token: invite.token,
                password: invite.password,
                qr_token: None,
            };
            self.signing_in(|| koan_core::helpers::join_with_invite(&invite))
                .map_err(|e| KoanError::BadArgument {
                    message: e.to_string(),
                })
        })
        .await
    }

    /// Read an invite: the koan.rocks link, `koan://join`, or a server address
    /// with the account in it. `None` for anything else, so a field can offer
    /// to join only when what was pasted is one.
    pub fn parse_invite(&self, link: String) -> Option<Invite> {
        koan_core::invite::Invite::parse(&link).map(Into::into)
    }

    // -- Pairing: signing in a device without a keyboard (`koanPair`) --

    /// Ask the server at `url` to sign this device in, once someone signed in
    /// elsewhere approves it. The code and link come back to show;
    /// `await_pairing` waits for the answer. A pairing already waiting is
    /// given up.
    pub async fn start_pairing(self: Arc<Self>, url: String) -> Result<PairingCode, KoanError> {
        self.cancel_pairing();
        offload::offload(move || {
            serve::refuse_while_sharing()?;
            let device = koan_core::remote::link::LinkIdentity::current().name;
            let pending = koan_core::remote::pair::start(&url, &device).map_err(pair_error)?;
            let code = PairingCode {
                id: pending.id.clone(),
                code: pending.code.clone(),
                link: pending.link.clone(),
            };
            *self.pairing_cancel.lock() = pending.canceller().map(|c| (pending.id.clone(), c));
            *self.pairing.lock() = Some(pending);
            Ok(code)
        })
        .await
    }

    /// Wait for the pairing `start_pairing` opened to be approved, declined
    /// or to lapse. Approved, the app is signed in.
    pub async fn await_pairing(self: Arc<Self>) -> Result<(), KoanError> {
        offload::offload(move || {
            let pending = self
                .pairing
                .lock()
                .take()
                .ok_or_else(|| KoanError::BadArgument {
                    message: "no pairing is waiting".into(),
                })?;
            let id = pending.id.clone();
            let outcome = self.signing_in(|| pending.wait());
            let mut cancel = self.pairing_cancel.lock();
            if cancel.as_ref().is_some_and(|(held, _)| *held == id) {
                *cancel = None;
            }
            outcome.map_err(pair_error)
        })
        .await
    }

    /// Give up the pairing this device is waiting on.
    pub fn cancel_pairing(&self) {
        if let Some((_, cancel)) = self.pairing_cancel.lock().take() {
            cancel.cancel();
        }
        self.pairing.lock().take();
    }

    /// The device waiting on `pair`, an id or the code it shows, on the
    /// signed-in server, and where it asked from.
    pub async fn pairing_info(self: Arc<Self>, pair: String) -> Result<PairingInfo, KoanError> {
        offload::offload(move || {
            koan_core::remote::pair::info(&pair)
                .map(|p| PairingInfo {
                    device: p.device,
                    device_id: p.device_id,
                    from: p.from,
                    local: p.local,
                })
                .map_err(pair_error)
        })
        .await
    }

    /// Sign the device waiting on `pair` in as this account. Answers with its
    /// name.
    pub async fn approve_pairing(self: Arc<Self>, pair: String) -> Result<String, KoanError> {
        offload::offload(move || koan_core::remote::pair::approve(&pair).map_err(pair_error)).await
    }

    pub async fn decline_pairing(self: Arc<Self>, pair: String) -> Result<(), KoanError> {
        offload::offload(move || {
            koan_core::remote::pair::decline(&pair)
                .map(drop)
                .map_err(pair_error)
        })
        .await
    }

    /// The account's ListenBrainz connection on the signed-in koan server.
    /// `None` while it has none.
    pub async fn scrobbling_status(
        self: Arc<Self>,
    ) -> Result<Option<ScrobblingConnection>, KoanError> {
        offload::offload(move || {
            koan_core::remote::scrobbling::status()
                .map(|s| s.map(scrobbling_connection))
                .map_err(scrobbling_error)
        })
        .await
    }

    /// Connect the account's ListenBrainz with its user token. The server
    /// checks it with ListenBrainz; a refusal is a `BadArgument` whose
    /// message can be shown as it is.
    pub async fn connect_scrobbling(
        self: Arc<Self>,
        token: String,
    ) -> Result<Option<ScrobblingConnection>, KoanError> {
        offload::offload(move || {
            koan_core::remote::scrobbling::connect(&token)
                .map(|s| s.map(scrobbling_connection))
                .map_err(scrobbling_error)
        })
        .await
    }

    pub async fn disconnect_scrobbling(self: Arc<Self>) -> Result<(), KoanError> {
        offload::offload(move || {
            koan_core::remote::scrobbling::disconnect().map_err(scrobbling_error)
        })
        .await
    }

    /// Read a pairing link (`koan.rocks/pair/#s=…&p=…`). `None` for anything
    /// else.
    pub fn parse_pairing_link(&self, link: String) -> Option<PairingLink> {
        koan_core::remote::pair::PairLink::parse(&link).map(|l| PairingLink {
            server: l.server,
            id: l.id,
        })
    }

    // -- Accounts on the signed-in server: koan servers, admins only --

    /// The server's accounts, on a server that lists `koanInvite`: accounts
    /// and their invites arrived together, and making one answers with its
    /// invite. Fails for an account that is not an admin, which is how the
    /// app knows to offer none of this.
    pub async fn server_accounts(self: Arc<Self>) -> Result<Vec<ServerAccount>, KoanError> {
        offload::offload(move || {
            Ok(
                client_offering(profile::INVITE, "manage its accounts here")?
                    .koan_users()
                    .map_err(remote_error)?
                    .into_iter()
                    .map(|u| ServerAccount {
                        role: AccountRole::parse(&u.role),
                        username: u.username,
                    })
                    .collect(),
            )
        })
        .await
    }

    /// Make an account with a generated password; its invite comes back.
    pub async fn create_server_account(
        self: Arc<Self>,
        username: String,
        role: AccountRole,
    ) -> Result<Invite, KoanError> {
        offload::offload(move || {
            let client = client_offering(profile::INVITE, "invite people")?;
            let made = client
                .koan_create_user(&username, role.as_str())
                .map_err(remote_error)?;
            Ok(account_invite(&invite_base(&client)?, made).into())
        })
        .await
    }

    /// An invite for an existing account. `reset` also gives it a new
    /// password, which comes back in the invite, signing its devices out.
    pub async fn invite_server_account(
        self: Arc<Self>,
        username: String,
        reset: bool,
    ) -> Result<Invite, KoanError> {
        offload::offload(move || {
            // A server that answers no is `Refused`; one that could not be
            // asked is `Remote`, worth asking again.
            let client = account_client()?;
            let to = "invite people";
            match serve::own_profile().or_else(|| profile::for_auth(client.auth())) {
                None => {
                    return Err(KoanError::Remote {
                        message: profile::lacking(None, to),
                    });
                }
                Some(p) if !p.offers(profile::INVITE) => {
                    return Err(KoanError::Refused {
                        message: profile::lacking(Some(&p), to),
                    });
                }
                Some(_) => {}
            }
            let made = client.koan_invite(&username, reset).map_err(|e| match e {
                SubsonicError::Api { message, .. } => KoanError::Refused { message },
                e => remote_error(e),
            })?;
            Ok(account_invite(&invite_base(&client)?, made).into())
        })
        .await
    }

    pub async fn set_server_account_role(
        self: Arc<Self>,
        username: String,
        role: AccountRole,
    ) -> Result<(), KoanError> {
        offload::offload(move || {
            client_offering(profile::INVITE, "manage its accounts here")?
                .koan_set_user_role(&username, role.as_str())
                .map_err(remote_error)
        })
        .await
    }

    /// Where an assistant connects to the signed-in server.
    pub async fn assistants(self: Arc<Self>) -> Result<Assistants, KoanError> {
        offload::offload(move || {
            let client = client_offering(profile::MCP, "connect assistants")?;
            let mcp = client.koan_mcp().map_err(remote_error)?;
            Ok(Assistants {
                mcp_url: mcp.url,
                connect_url: mcp.connect,
            })
        })
        .await
    }

    /// The signed-in account's API keys.
    pub async fn api_keys(self: Arc<Self>) -> Result<Vec<ApiKeyInfo>, KoanError> {
        offload::offload(move || {
            let seconds = |iso: Option<String>| {
                iso.and_then(|s| chrono::DateTime::parse_from_rfc3339(&s).ok())
                    .map(|t| t.timestamp())
            };
            Ok(client_offering(profile::API_KEYS, "manage API keys here")?
                .koan_api_keys()
                .map_err(remote_error)?
                .into_iter()
                .map(|k| ApiKeyInfo {
                    id: k.id,
                    name: k.name,
                    created: seconds(k.created),
                    last_used: seconds(k.last_used),
                    this_device: k.current,
                })
                .collect())
        })
        .await
    }

    /// Make an API key for another app. The key is in the answer and nowhere
    /// else, ever.
    pub async fn create_api_key(self: Arc<Self>, name: String) -> Result<NewApiKey, KoanError> {
        offload::offload(move || {
            let made = client_offering(profile::API_KEYS, "manage API keys here")?
                .koan_create_api_key(&name)
                .map_err(remote_error)?;
            Ok(NewApiKey {
                name: made.name,
                key: made.key.ok_or(KoanError::BadArgument {
                    message: "the server made the key but did not send it".into(),
                })?,
            })
        })
        .await
    }

    /// Revoke one of the account's keys. Not this device's own: that is
    /// signing out.
    pub async fn revoke_api_key(self: Arc<Self>, id: i64) -> Result<(), KoanError> {
        offload::offload(move || {
            client_offering(profile::API_KEYS, "manage API keys here")?
                .koan_revoke_api_key(id)
                .map_err(remote_error)
        })
        .await
    }

    /// The signed-in account's app passwords.
    pub async fn app_passwords(self: Arc<Self>) -> Result<Vec<AppPasswordInfo>, KoanError> {
        offload::offload(move || {
            let seconds = |iso: Option<String>| {
                iso.and_then(|s| chrono::DateTime::parse_from_rfc3339(&s).ok())
                    .map(|t| t.timestamp())
            };
            Ok(
                client_offering(profile::APP_PASSWORDS, "manage app passwords here")?
                    .koan_app_passwords()
                    .map_err(remote_error)?
                    .into_iter()
                    .map(|p| AppPasswordInfo {
                        id: p.id,
                        name: p.name,
                        created: seconds(p.created),
                        last_used: seconds(p.last_used),
                    })
                    .collect(),
            )
        })
        .await
    }

    /// Make an app password for a Subsonic app that signs in only with a
    /// token. The password is in the answer and nowhere else, ever.
    pub async fn create_app_password(
        self: Arc<Self>,
        name: String,
    ) -> Result<NewAppPassword, KoanError> {
        offload::offload(move || {
            let made = client_offering(profile::APP_PASSWORDS, "manage app passwords here")?
                .koan_create_app_password(&name)
                .map_err(remote_error)?;
            Ok(NewAppPassword {
                name: made.name,
                password: made.password.ok_or(KoanError::BadArgument {
                    message: "the server made the app password but did not send it".into(),
                })?,
            })
        })
        .await
    }

    /// Revoke one of the account's app passwords.
    pub async fn revoke_app_password(self: Arc<Self>, id: i64) -> Result<(), KoanError> {
        offload::offload(move || {
            client_offering(profile::APP_PASSWORDS, "manage app passwords here")?
                .koan_revoke_app_password(id)
                .map_err(remote_error)
        })
        .await
    }

    /// Give another account a password. Its devices sign out.
    pub async fn set_server_account_password(
        self: Arc<Self>,
        username: String,
        password: String,
    ) -> Result<(), KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            if serve::is_shared_admin(&db.conn, &username) {
                return serve::reset_password(&db.conn, &username, &password);
            }
            drop(db);
            client_offering(profile::PASSWORDS, "change passwords here")?
                .koan_set_user_password(&username, &password)
                .map_err(remote_error)
        })
        .await
    }

    /// Change the signed-in account's own password. This device stays signed
    /// in, with a new key; the account's other devices sign out.
    pub async fn change_own_password(
        self: Arc<Self>,
        current: String,
        password: String,
    ) -> Result<(), KoanError> {
        offload::offload(move || {
            client_offering(profile::PASSWORDS, "change passwords here")?;
            koan_core::helpers::change_own_password(&current, &password).map_err(|e| {
                KoanError::BadArgument {
                    message: e.to_string(),
                }
            })
        })
        .await
    }

    pub async fn delete_server_account(self: Arc<Self>, username: String) -> Result<(), KoanError> {
        offload::offload(move || {
            client_offering(profile::INVITE, "manage its accounts here")?
                .koan_delete_user(&username)
                .map_err(remote_error)
        })
        .await
    }

    /// Forget the server and everything this device held for it: its
    /// library, the account's favourites, history and playlists, the queue
    /// and the downloads (`helpers::sign_out`). Local files stay.
    ///
    /// Resolves once the device is signed out. The library is forgotten
    /// after, on a thread of its own, since that waits for a sync to stop and
    /// takes seconds on a large library; the library's version moves when
    /// it is done.
    pub fn sign_out_remote(
        self: Arc<Self>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            let forget =
                koan_core::helpers::sign_out_then().map_err(|e| KoanError::BadArgument {
                    message: e.to_string(),
                })?;
            std::thread::Builder::new()
                .name("koan-forget-server".into())
                .spawn(move || {
                    forget();
                    self.bump_library();
                })
                .map_err(|e| KoanError::BadArgument {
                    message: e.to_string(),
                })?;
            Ok(())
        })
    }

    /// Put every setting back to its default (`Config::reset`): what the
    /// desktop app's "reset to defaults" ends with, once it has stopped
    /// sharing, signed out and forgotten the folders through their own calls.
    /// Appearance changes still being saved land first, so none is written
    /// back over the defaults afterwards. A signed-out server's library still
    /// owed its forgetting is forgotten first; the reset is refused if that
    /// fails again.
    pub async fn reset_settings(self: Arc<Self>) -> Result<(), KoanError> {
        offload::offload(|| {
            // A sign-out just before forgets the server's library on a thread
            // of its own, and marks it owed until it has: emptied with the
            // rest, the mark would leave an unfinished forget nobody resumes.
            koan_core::helpers::wait_for_forget();
            // One that failed earlier is tried again here, so a reset asked
            // again after that failure can finish without a relaunch.
            if let Some(forget) = koan_core::helpers::resume_forget() {
                forget();
            }
            if Config::load().is_ok_and(|cfg| cfg.remote.forget_owed) {
                return Err(KoanError::Refused {
                    message: "the server's library could not be forgotten; try again".into(),
                });
            }
            APPEARANCE.settle();
            let before = Config::cached();
            Config::reset().map_err(|e| KoanError::BadArgument {
                message: e.to_string(),
            })?;
            // What `write_settings` does for a change to the same keys.
            koan_core::remote::nearby::reconfigure();
            koan_core::remote::queue::cache_limit_changed();
            if Config::cached().remote.preload_covers && !before.remote.preload_covers {
                koan_core::remote::covers::resume();
            }
            Ok(())
        })
        .await
    }

    /// Forget every track that came from a folder.
    ///
    /// A track the server also has keeps its row and loses only its local path.
    /// Albums and artists left holding nothing go too.
    pub async fn forget_folder(self: Arc<Self>, path: String) -> Result<u64, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let removed =
                koan_core::helpers::forget_folder(&db, Path::new(&path)).map_err(db_err)?;
            self.bump_library();
            Ok(removed)
        })
        .await
    }

    /// Read the whole library again from its sources: the next scan re-reads
    /// every file and the next sync walks the whole server, and tracks take
    /// what their tags say now. Rows stay and their sources claim them back,
    /// so play history, playlists, favourites and lyrics are kept; a row
    /// nothing claims again goes. See `koan_core::helpers::rebuild_index`.
    pub async fn rebuild_index(self: Arc<Self>) -> Result<RebuildSummary, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let summary = koan_core::helpers::rebuild_index(&db).map_err(db_err)?;
            self.bump_library();
            Ok(RebuildSummary {
                tracks: summary.tracks,
                albums: summary.albums,
                artists: summary.artists,
            })
        })
        .await
    }

    /// The download cache's limit in bytes, as koan reads `cache_limit`, or
    /// `None` when there is none. For drawing usage against it without a
    /// second parser of the setting on each platform.
    pub async fn cache_limit_bytes(self: Arc<Self>) -> Option<u64> {
        offload::offload(|| Config::cached().cache_limit_bytes()).await
    }

    /// What the download cache holds, pinned, fetched to play and covers,
    /// and its limit: for drawing the cache as a bar. Reads the database and
    /// walks the kept covers, so it is asked for when a page opens or the
    /// Cache slice moves, not per frame.
    pub async fn cache_usage(self: Arc<Self>) -> Result<CacheUsage, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let cfg = Config::cached();
            let split = queries::cache_split(&db.conn).map_err(db_err)?;
            Ok(CacheUsage {
                pinned: split.pinned,
                fetched: split.other,
                artwork: koan_core::remote::covers::bytes(&cfg),
                limit: cfg.cache_limit_bytes(),
            })
        })
        .await
    }

    /// What is still to download: how many downloads the person asked for
    /// have not arrived, and every track waiting its turn, whether asked for
    /// or fetched to play, in the order the download queue takes them (the
    /// track under the cursor first, then the queue, then what was asked
    /// for), with what they come to. The first `limit` are listed. The
    /// waiting ones are in no slice: the queue hands a worker one at a time,
    /// and only then is it a transfer.
    pub async fn owed_downloads(self: Arc<Self>, limit: u32) -> Result<OwedDownloads, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let owed = queries::owed_downloads(&db.conn).unwrap_or_default();
            let listed: HashSet<i64> = self
                .state
                .downloads()
                .all()
                .iter()
                .map(|d| d.track_id)
                .collect();
            // The queue's order, then anything owed it has not taken up yet
            // (before it has started, say), in the library's order.
            let mut seen = HashSet::new();
            let order: Vec<i64> = koan_core::remote::queue::waiting()
                .into_iter()
                .chain(owed.iter().copied())
                .filter(|id| !listed.contains(id) && seen.insert(*id))
                .collect();
            let sizes: HashMap<i64, u64> = queries::estimated_sizes(&db.conn, &order)
                .unwrap_or_default()
                .into_iter()
                .collect();
            let ids = &order[..order.len().min(limit as usize)];
            let rows: HashMap<i64, queries::TrackRow> = queries::tracks_by_ids(&db.conn, ids)
                .unwrap_or_default()
                .into_iter()
                .map(|r| (r.id, r))
                .collect();
            let credits = koan_core::helpers::ListCredits::read_rows(&db.conn, rows.values());
            Ok(OwedDownloads {
                owed: owed.len() as u32,
                waiting_count: order.len() as u32,
                waiting_bytes: sizes.values().sum(),
                waiting: ids
                    .iter()
                    .filter_map(|id| rows.get(id))
                    .map(|r| WaitingDownload {
                        transfer: Transfer::waiting(
                            r,
                            types::Credits::from(credits.track(r)).artist,
                        ),
                        estimated_bytes: sizes.get(&r.id).copied(),
                    })
                    .collect(),
            })
        })
        .await
    }

    /// Delete every downloaded remote track. The library rows stay.
    pub async fn clear_download_cache(self: Arc<Self>) -> Result<CacheCleared, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let cfg = Config::cached();
            let cleared = koan_core::helpers::clear_download_cache(&db, &cfg);
            koan_core::helpers::requeue_cleared_downloads(&self.state);
            self.bump_library();
            Ok(CacheCleared {
                files: cleared.files,
                bytes: cleared.bytes,
            })
        })
        .await
    }

    /// Delete every download cached to play, keeping what was saved. The
    /// library rows stay, and they fetch again on demand.
    pub async fn clear_unsaved_downloads(self: Arc<Self>) -> Result<CacheCleared, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let cleared = koan_core::helpers::clear_unsaved_downloads(&db);
            koan_core::helpers::requeue_cleared_downloads(&self.state);
            self.bump_library();
            Ok(CacheCleared {
                files: cleared.files,
                bytes: cleared.bytes,
            })
        })
        .await
    }

    /// Delete the downloaded copies of just these tracks. The library rows
    /// stay, and they fetch again on demand.
    pub async fn clear_downloads(
        self: Arc<Self>,
        track_ids: Vec<i64>,
    ) -> Result<CacheCleared, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let cleared = koan_core::helpers::clear_downloads_for(&db, &track_ids);
            koan_core::helpers::requeue_cleared_downloads(&self.state);
            self.bump_library();
            Ok(CacheCleared {
                files: cleared.files,
                bytes: cleared.bytes,
            })
        })
        .await
    }

    /// Fetch these tracks into the cache now, without queueing them.
    ///
    /// Downloads are normally a side effect of wanting to play something; this
    /// is for wanting the bytes on the machine and nothing else — before going
    /// somewhere without a server, most obviously. Tracks already downloaded
    /// are skipped, so asking twice costs nothing.
    ///
    /// The transfers get identities of their own rather than borrowing a queue
    /// item's, because there is no queue item: they appear in the download
    /// store and nowhere else.
    pub fn download_to_cache(
        self: Arc<Self>,
        track_ids: Vec<i64>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        // On the command lane, as an unpin is, so the two land in the order
        // made. This device's cache, whichever device is being controlled.
        offload::sequenced(move || self.send_local(PlayerCommand::CacheTracks(track_ids)))
    }

    /// Unpin these tracks: their downloads stay on this device, but as
    /// anything fetched to play does, for eviction to take when the cache is
    /// over its limit, and what was asked for and has not arrived is fetched
    /// no more. Pinning is `download_to_cache`, on a track already here too.
    pub fn unpin_downloads(
        self: Arc<Self>,
        track_ids: Vec<i64>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        // On the command lane, so a pin and an unpin land in the order made.
        offload::sequenced(move || self.send_local(PlayerCommand::UnpinDownloads(track_ids)))
    }

    /// Stop fetching these tracks. Queue entries waiting on them fail as
    /// cancelled and are skipped until retried; a transfer running stops and
    /// leaves its row failed as cancelled, which is how it is retried.
    pub fn cancel_downloads(
        self: Arc<Self>,
        track_ids: Vec<i64>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        // On the command lane, so a cancel and a retry land in the order made.
        offload::sequenced(move || self.send_local(PlayerCommand::CancelDownloads(track_ids)))
    }

    /// Fetch these tracks again after a failure or a cancel: queue entries
    /// that failed for them wait again, and a track asked into the cache
    /// that no entry wants is fetched into it again.
    pub fn retry_downloads(
        self: Arc<Self>,
        track_ids: Vec<i64>,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || self.send_local(PlayerCommand::RetryDownloads(track_ids)))
    }

    /// Rescans every configured library folder, saying how far it has got.
    /// Minutes, on a large library.
    pub async fn scan_reporting(
        self: Arc<Self>,
        force: bool,
        reporter: Option<Arc<dyn ProgressReporter>>,
    ) -> Result<ScanSummary, KoanError> {
        offload::offload(move || self.scan_blocking(force, reporter)).await
    }

    /// Pull the remote library into the local database: walk it, then
    /// reconcile favourites and playlists. Long and network-bound. What the
    /// Sync button does — koan's own syncs go by `Walk::IfChanged`.
    pub async fn sync_remote(self: Arc<Self>) -> Result<SyncSummary, KoanError> {
        offload::offload(move || self.sync_blocking(koan_core::helpers::Walk::Always)).await
    }

    /// Sync for a listing pulled to refresh it: what changed since the last
    /// sync from a server that can say, and the whole library, as
    /// `sync_remote` walks it, from any other.
    pub async fn refresh_remote_library(self: Arc<Self>) -> Result<SyncSummary, KoanError> {
        offload::offload(move || self.sync_blocking(koan_core::helpers::Walk::Refresh)).await
    }

    /// The library of a server just signed in to. Walked only if the server's
    /// has moved since the last complete walk, which on a first sign-in it
    /// has: signing in also starts koan's own sync, and when that one has
    /// walked it first and recorded the server's version, this one waits for
    /// it and does not walk it again.
    pub async fn load_remote_library(self: Arc<Self>) -> Result<SyncSummary, KoanError> {
        offload::offload(move || self.sync_blocking(koan_core::helpers::Walk::IfChanged)).await
    }

    /// Create a public share link for these tracks, on the remote server when
    /// one is configured (which may be a koan server) and served by this koan
    /// otherwise.
    ///
    /// Only tracks the server knows about can go in it — the link points at the
    /// server, so a local-only file has nothing for it to point at. A mixed
    /// selection shares what it can; `skipped` says how much it left out.
    pub async fn create_share(
        self: Arc<Self>,
        track_ids: Vec<i64>,
        description: Option<String>,
    ) -> Result<Share, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let cfg = Config::cached();
            let target = koan_core::helpers::ShareTarget::Tracks(track_ids);
            // Sharing its own library, this device gives the link out on the
            // address its invites carry, so the two never disagree.
            let own = koan_core::helpers::subsonic_client(&cfg)
                .is_none()
                .then(serve::invite_base)
                .flatten();
            match own {
                Some(base) => koan_core::helpers::create_native_share_at(
                    &db,
                    queries::LOCAL_USER,
                    &base,
                    &target,
                    description.as_deref(),
                ),
                None => koan_core::helpers::create_share(
                    &db,
                    queries::LOCAL_USER,
                    &cfg,
                    &target,
                    description.as_deref(),
                ),
            }
            .map(|outcome| Share {
                url: outcome.url,
                shared: outcome.shared as u32,
                skipped: outcome.skipped as u32,
            })
            .map_err(|e| KoanError::BadArgument {
                message: e.to_string(),
            })
        })
        .await
    }

    /// Track IDs for an album or an artist, in running order. What the context
    /// menu actions resolve to before touching the queue.
    pub async fn track_ids(
        self: Arc<Self>,
        album_id: Option<i64>,
        artist_id: Option<i64>,
    ) -> Result<Vec<i64>, KoanError> {
        offload::offload(move || {
            Ok(self
                .tracks_blocking(album_id, artist_id)?
                .into_iter()
                .map(|t| t.id)
                .collect())
        })
        .await
    }

    /// The tracks `sources` name, as `queue` resolves them: for something
    /// that wants the list itself, such as a new playlist's contents.
    pub async fn track_ids_of(
        self: Arc<Self>,
        sources: Vec<TrackSet>,
    ) -> Result<Vec<i64>, KoanError> {
        offload::offload(move || self.db().and_then(|db| self.resolve_sources(&db, &sources))).await
    }

    /// Track IDs for several records, each in running order and the records
    /// in the order given. One read for a section's worth of albums.
    pub async fn album_track_ids(
        self: Arc<Self>,
        album_ids: Vec<i64>,
    ) -> Result<Vec<i64>, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let mut by_album = queries::tracks_for_albums(&db.conn, &album_ids).map_err(db_err)?;
            Ok(album_ids
                .iter()
                .filter_map(|id| by_album.remove(id))
                .flatten()
                .map(|t| t.id)
                .collect())
        })
        .await
    }

    // --- File organization -------------------------------------------------

    /// Named patterns from `[organize.patterns]`, sorted by name.
    ///
    /// Patterns are config, shared with the CLI and TUI, so this reads them
    /// rather than offering somewhere else to define them.
    pub async fn organize_patterns(self: Arc<Self>) -> Vec<OrganizePattern> {
        offload::offload(move || {
            let cfg = Config::cached();
            let cfg = &cfg.organize;
            let mut patterns: Vec<OrganizePattern> = cfg
                .patterns
                .iter()
                .map(|(name, pattern)| OrganizePattern {
                    name: name.clone(),
                    pattern: pattern.clone(),
                    is_default: cfg.default.as_deref() == Some(name.as_str()),
                })
                .collect();
            patterns.sort_by(|a, b| a.name.cmp(&b.name));
            patterns
        })
        .await
    }

    /// Store a named pattern in `config.toml`, replacing one of the same name.
    ///
    /// Writes the base config rather than the local overlay: patterns are a
    /// preference, not a machine fact, and the CLI and TUI read the same list.
    pub async fn save_organize_pattern(
        self: Arc<Self>,
        name: String,
        pattern: String,
    ) -> Result<(), KoanError> {
        offload::offload(move || {
            let name = name.trim().to_string();
            if name.is_empty() || pattern.trim().is_empty() {
                return Err(KoanError::BadArgument {
                    message: "a pattern needs both a name and a format string".into(),
                });
            }
            // Parse it before storing it: a pattern that can't be evaluated would
            // sit in the config failing on every future run.
            koan_core::format::parse(&pattern).map_err(|e| KoanError::BadArgument {
                message: e.to_string(),
            })?;
            Config::persist(|cfg| {
                cfg.organize.patterns.insert(name, pattern);
            })
            .map_err(|e| KoanError::BadArgument {
                message: e.to_string(),
            })
        })
        .await
    }

    /// Read a selection out of the library, ready to have patterns generated
    /// against it.
    ///
    /// This is the expensive half — database rows, album facts, a `stat` per
    /// file, and a tag read for anything the library has never seen — and it
    /// happens once per selection.
    /// `track_ids` of `None` means the whole library.
    pub async fn organize_selection(
        self: Arc<Self>,
        track_ids: Option<Vec<i64>>,
    ) -> Result<Arc<OrganizeSelection>, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let requested = track_ids.as_ref().map(Vec::len);
            let inner =
                koan_core::organize::resolve(&db, track_ids.as_deref()).map_err(organize_err)?;
            Ok(Arc::new(OrganizeSelection { inner, requested }))
        })
        .await
    }

    /// Whether cover art, cue sheets and logs travel with the music.
    pub async fn organize_moves_ancillary(self: Arc<Self>) -> bool {
        offload::offload(move || Config::cached().organize.move_ancillary).await
    }

    /// Remember the choice. Written to `config.toml`, so the CLI and TUI
    /// organize the same way the app just did.
    pub async fn set_organize_moves_ancillary(
        self: Arc<Self>,
        enabled: bool,
    ) -> Result<(), KoanError> {
        offload::offload(move || {
            Config::persist(|cfg| cfg.organize.move_ancillary = enabled).map_err(|e| {
                KoanError::BadArgument {
                    message: e.to_string(),
                }
            })
        })
        .await
    }

    /// Carry out exactly the plan previewed from `selection` (`check` with
    /// the same pattern, folder and `move_ancillary`), then point the queue
    /// at where the files went. Fails with a bad argument, nothing moved,
    /// when the library has changed since the selection was read: preview
    /// again.
    ///
    /// The rename and the database rows land together, and playback survives
    /// it — a Unix rename keeps the open descriptor.
    pub async fn organize_execute_previewed(
        self: Arc<Self>,
        selection: Arc<OrganizeSelection>,
        pattern: String,
        base_dir: String,
        move_ancillary: bool,
    ) -> Result<OrganizePlan, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let result = koan_core::organize::execute_resolved(
                &db,
                &selection.inner,
                &pattern,
                Some(Path::new(&base_dir)),
                move_ancillary,
            )
            .map_err(organize_err)?;
            self.follow_moved_files(&result);
            self.bump_library();
            Ok(OrganizePlan::build(result, selection.requested))
        })
        .await
    }

    /// Carry out the moves, then point the queue at where the files went.
    ///
    /// The rename and the database rows land together, and playback survives it
    /// — a Unix rename keeps the open descriptor. Destructive: run it only for
    /// a plan the user has seen. The apps use `organize_execute_previewed`,
    /// which runs the plan they showed rather than reading the library again.
    pub async fn organize_execute(
        self: Arc<Self>,
        pattern: String,
        track_ids: Option<Vec<i64>>,
        base_dir: Option<String>,
    ) -> Result<OrganizePlan, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let base = base_dir.map(PathBuf::from);
            let result = match &track_ids {
                Some(ids) => {
                    koan_core::organize::execute_for_tracks(&db, ids, &pattern, base.as_deref())
                }
                None => koan_core::organize::execute(&db, &pattern, base.as_deref()),
            }
            .map_err(organize_err)?;
            self.follow_moved_files(&result);
            self.bump_library();
            Ok(OrganizePlan::build(
                result,
                track_ids.as_ref().map(Vec::len),
            ))
        })
        .await
    }

    /// Index files from anywhere into the library, and return their track IDs.
    ///
    /// This is what a drop from Finder lands on: the files are read for tags,
    /// given library rows where they sit, and handed back as IDs the caller can
    /// queue. They are not moved — organize is what puts them under a library
    /// folder, and it can only do that once they have rows. Directories are
    /// walked recursively. Tag-bound, so it is proportional to the selection.
    pub async fn import_files(
        self: Arc<Self>,
        paths: Vec<String>,
    ) -> Result<ImportSummary, KoanError> {
        self.import_paths(paths.into_iter().map(PathBuf::from).collect())
            .await
    }

    /// Where the library folders point. Shown in settings.
    pub async fn library_folders(self: Arc<Self>) -> Vec<String> {
        offload::offload(move || {
            Config::cached()
                .library
                .folders
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect()
        })
        .await
    }
}

/// A resolved selection, held by the caller so a pattern can be generated
/// against it many times without re-reading anything.
///
/// The split is the point. `generate` is pure string work and runs on every
/// keystroke; `check` is the filesystem pass and runs once the typing settles.
/// Neither can change what the other decided, so the fast answer is never
/// wrong — only less complete.
pub struct OrganizeSelection {
    inner: koan_core::organize::ResolvedSelection,
    /// How many tracks were asked for, so the shortfall can be reported.
    requested: Option<usize>,
}

impl OrganizeSelection {
    /// Turn the pattern into destinations. **Touches no files** — the cost is
    /// a destination per track, which is why it is off-thread like everything
    /// else rather than resolved inline as someone types.
    pub async fn generate(self: Arc<Self>, pattern: String, base_dir: String) -> OrganizePlan {
        offload::offload(move || {
            let result = koan_core::organize::generate(&self.inner, &pattern, Path::new(&base_dir));
            OrganizePlan::build(result, self.requested)
        })
        .await
    }

    /// Generate, then ask the disk the two questions generation cannot answer:
    /// which destinations are already occupied, and what ancillary files travel
    /// with each move. A `stat` per file and a directory read per source
    /// folder, so it runs once the typing settles rather than per keystroke.
    pub async fn check(
        self: Arc<Self>,
        pattern: String,
        base_dir: String,
        move_ancillary: bool,
    ) -> OrganizePlan {
        offload::offload(move || {
            let mut result =
                koan_core::organize::generate(&self.inner, &pattern, Path::new(&base_dir));
            koan_core::organize::check_against_disk(&mut result, move_ancillary);
            OrganizePlan::build(result, self.requested)
        })
        .await
    }

    /// How many files resolved to something local. Fewer than were asked for
    /// means the rest are remote-only or gone from disk.
    pub fn count(&self) -> u32 {
        self.inner.len() as u32
    }
}

// --- Internals -------------------------------------------------------------

/// A core's turn at reading and resizing a local cover. A screen of a
/// hundred records asks for a hundred at once; run together they thrash the
/// cores and every cover lands late, where queued at the cores' width the
/// first land first.
struct CoverCore;

static COVER_CORES: parking_lot::Mutex<usize> = parking_lot::Mutex::new(0);
static COVER_CORE_FREE: parking_lot::Condvar = parking_lot::Condvar::new();

impl CoverCore {
    fn take() -> Self {
        // Half the cores: an app decodes what lands on the other half.
        let width = std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).max(1));
        let mut busy = COVER_CORES.lock();
        while *busy >= width {
            COVER_CORE_FREE.wait(&mut busy);
        }
        *busy += 1;
        Self
    }
}

impl Drop for CoverCore {
    fn drop(&mut self) {
        *COVER_CORES.lock() -= 1;
        COVER_CORE_FREE.notify_one();
    }
}

impl KoanEngine {
    async fn toggle(
        self: Arc<Self>,
        kind: koan_core::helpers::FavouriteKind,
        id: i64,
    ) -> Result<bool, KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            koan_core::helpers::set_favourite(&db, queries::LOCAL_USER, kind, id, None)
                .map_err(fav_err)?
                .ok_or_else(|| KoanError::NotFound {
                    message: format!("{kind:?} {id}"),
                })
        })
        .await
    }

    /// Watch shared state and publish what changed.
    ///
    /// Woken rather than timed: every setter on `SharedPlayerState`, the
    /// download store and the library version signal a change, and this waits
    /// in between. A koan with nothing happening does not run this thread at
    /// all.
    ///
    /// What the wake does *not* say is which of them moved: that is still read
    /// off the versions here, on waking, because they are cheap and because a
    /// single wake covers a burst. So a pass batches: whatever moved between
    /// two wakes leaves as at most one message per slice, and a client's cost
    /// is set by how many slices changed and never by how many times they
    /// changed. The expensive snapshots are built only when the version behind
    /// them moved — deriving the whole queue to find it unchanged is the waste
    /// that guard exists to avoid.
    ///
    /// The playhead is the one thing no writer can announce, because it moves
    /// on its own. It is published as an anchor instead: see `state::Anchor`.
    /// Publish the transfers' figures whenever the store takes a reading:
    /// about fifteen times a second while something downloads, never otherwise.
    ///
    /// Its own thread on the store's own signal. Readings are rung there and
    /// not on the engine's, so a transfer in progress wakes this and nothing
    /// else: not the state watcher, not a link, not a subscription.
    fn spawn_figures(self: &Arc<Self>) {
        let engine = Arc::downgrade(self);
        let store = self.state.downloads().clone();
        std::thread::Builder::new()
            .name("koan-figures".into())
            .spawn(move || {
                let mut seen = store.moved().generation();
                let mut last = u64::MAX;
                loop {
                    let Some(engine) = engine.upgrade() else {
                        return;
                    };
                    let figures = store.figures();
                    if figures != last && koan_core::remote::devices::target().is_none() {
                        last = figures;
                        engine.out.publish(StateSlice::Figures {
                            figures: store.all().iter().map(TransferFigure::of).collect(),
                        });
                    }
                    drop(engine);
                    // With no timeout: the engine rings this as it goes
                    // (`Drop for KoanEngine`), so an idle app's thread never
                    // wakes to find nothing.
                    seen = store.moved().wait(seen);
                }
            })
            .expect("failed to spawn the figures thread");
    }

    fn spawn_watcher(self: &Arc<Self>) {
        let engine = Arc::downgrade(self);
        std::thread::Builder::new()
            .name("koan-state".into())
            .spawn(move || {
                let mut last_queue = u64::MAX;
                let mut last_unreachable: Option<String> = None;
                let mut last_store = u64::MAX;
                let mut last_library = u64::MAX;
                let mut last_devices = u64::MAX;
                let mut last_target: Option<String> = None;
                let mut queue = queue_slice::QueueSender::default();
                // The playhead as a client last heard it, and when. What it
                // would believe now is derived from these two, which is what
                // makes publishing again unnecessary until it would be wrong.
                let mut anchor: Option<state::Anchor> = None;
                // The seeks asked for when the anchor was said.
                let mut anchored_seeks = u64::MAX;
                let mut last_seekable = u64::MAX;
                // The playhead's last reading, and when it last moved.
                let mut advanced = (u64::MAX, Instant::now());
                // Which transfers were running last pass. A transfer leaving
                // this set has landed on disk, which wrote a cached path onto a
                // library row — and nothing else says so, because the download
                // ran in koan-core, which has no notion of that version.
                let mut running: HashSet<i64> = HashSet::new();
                // A transfer landed since the library last said so.
                let mut landed = false;
                let mut last_landing = Instant::now();

                // Where this thread spends the whole of a quiet koan.
                let wake = koan_core::signal::engine_changed();
                // Read before the first pass, not after it: anything that moves
                // while a pass is publishing leaves the generation past this,
                // and the wait at the foot of the loop returns at once rather
                // than sleeping through it.
                let mut seen = wake.generation();
                loop {
                    let Some(engine) = engine.upgrade() else {
                        return; // Engine dropped; so is the app.
                    };
                    let out = &engine.out;

                    // Controlling another device puts its playback, playhead
                    // and queue where this one's go, and a change of device
                    // has every slice said again for the one now shown.
                    let target = koan_core::remote::devices::target();
                    if target != last_target {
                        last_target = target.clone();
                        last_store = u64::MAX;
                        anchor = None;
                        last_seekable = u64::MAX;
                        last_queue = u64::MAX;
                        last_library = u64::MAX;
                        last_devices = u64::MAX;
                        queue.reset();
                    }
                    let devices_version = koan_core::remote::devices::version();
                    if devices_version != last_devices {
                        last_devices = devices_version;
                        let list = koan_core::remote::devices::list();
                        out.publish(StateSlice::Devices {
                            devices: engine.device_infos(&list),
                            target_reach: target
                                .as_deref()
                                .map(|t| koan_core::remote::devices::reach_of(&list, t).into()),
                            target: target.clone(),
                        });
                        out.publish(StateSlice::Connection {
                            connection: connection_info(),
                        });
                        if let Some(t) = &target {
                            engine.publish_remote(list.iter().find(|d| d.id == *t));
                        }
                    }

                    // A handful of rows, compared whole: published only when a
                    // renderer comes, goes, or the one playing changes.
                    out.publish(StateSlice::Renderers {
                        local_network_blocked: koan_core::upnp::discovery::local_network_blocked(),
                        renderers: koan_core::upnp::discovery::renderers()
                            .into_iter()
                            .map(|r| RendererInfo {
                                busy: koan_core::upnp::discovery::busy(&r.udn),
                                udn: r.udn,
                                name: r.name,
                                manufacturer: r.manufacturer,
                                model: r.model,
                                gapless: r.gapless,
                            })
                            .collect(),
                        output: engine.state.renderer().map(|o| RendererOutput {
                            problem: o.trouble(),
                            udn: o.udn,
                            name: o.name,
                            volume: o.volume,
                        }),
                    });

                    // The outputs of the device in view, read where its
                    // playback is: this one's own, or what the device being
                    // controlled last published.
                    out.publish(StateSlice::Outputs {
                        outputs: match &target {
                            None => Some(OutputsInfo::of(
                                None,
                                koan_core::remote::outputs::local(&engine.state),
                            )),
                            // Only the account's own devices say, and take
                            // being told.
                            Some(_) => koan_core::remote::devices::target_device()
                                .filter(|d| d.account)
                                .and_then(|d| {
                                    Some(OutputsInfo::of(Some(d.name), d.state?.outputs?))
                                }),
                        },
                    });

                    // Compared whole rather than on a signature of a few named
                    // fields: the output sample rate moves when another client
                    // retunes the device, a stream's duration is corrected once
                    // the download lands, and the seekable extent grows for as
                    // long as the bytes are arriving — none of them moving the
                    // state or the cursor. A signature has to be remembered to
                    // be widened.
                    // Read before the playhead: a seek counted here has
                    // already moved it (`Player::seek`), so no playhead from
                    // before a seek is said as answering it.
                    let seeks = engine.state.seeks();
                    let snapshot = engine.now_playing_blocking();
                    if target.is_none() {
                        out.publish(StateSlice::Playback {
                            now_playing: NowPlaying {
                                // Position has a slice of its own; leaving it here
                                // would make every tick a change to this one. The
                                // queue version likewise: it rides with the queue,
                                // so an edit there is not a change to what is
                                // playing.
                                position_ms: 0,
                                playlist_version: 0,
                                ..snapshot.clone()
                            },
                        });
                        // Published when a client's own reckoning would be wrong,
                        // not when the number changed — it changes continuously, by
                        // definition, and saying so ten times a second is a stream
                        // that can never go quiet while music plays. A playhead
                        // advancing at one second per second is the one thing a
                        // client can work out for itself; a seek, a pause, a track
                        // boundary and a stall are not, and each of them breaks the
                        // prediction by more than the tolerance below.
                        let now = Instant::now();
                        if snapshot.position_ms != advanced.0 {
                            advanced = (snapshot.position_ms, now);
                        }
                        // Playing is a playhead that moves, not a transport
                        // that says so. Output that has run dry at a track's
                        // end, or not yet begun, or plays a lead-in, holds the
                        // playhead still with the transport playing; a client
                        // counting on from the last anchor would run past it.
                        // Another device's playhead is that device's to say.
                        let held =
                            target.is_none() && now.duration_since(advanced.1) > PLAYHEAD_STALL;
                        let playing = snapshot.state == types::PlayState::Playing
                            && engine.state.playhead_moving()
                            && !held;
                        let seekable = engine.state.seekable_ms();
                        let adrift = anchor.is_none_or(|held: state::Anchor| {
                            held.stale(snapshot.position_ms, playing, now, PLAYHEAD_TOLERANCE_MS)
                        });
                        // The extent a download reaches grows with every chunk, and
                        // a bar drawn 200ms of audio short of the truth is a bar
                        // nobody can tell from a correct one.
                        let stretched = last_seekable.abs_diff(seekable) > SEEKABLE_TOLERANCE_MS;
                        // A seek is answered even where it moved nothing.
                        let sought = seeks != anchored_seeks;
                        if adrift || stretched || sought {
                            anchor = Some(state::Anchor {
                                position_ms: snapshot.position_ms,
                                playing,
                                at: now,
                            });
                            last_seekable = seekable;
                            anchored_seeks = seeks;
                            out.reanchor(StateSlice::Playhead {
                                position_ms: snapshot.position_ms,
                                seekable_ms: seekable,
                                playing,
                                seek: Some(seeks),
                            });
                        }
                    }

                    // The list's shape: a transfer listed, settled or
                    // forgotten. Its figures are `spawn_figures`'.
                    let store = engine.state.downloads();
                    let store_version = store.version();
                    // A transfer starting, settling or forgotten moves the
                    // queue's rows (a row downloading is one with a transfer
                    // running), and one settling has written its track's
                    // file: the queue reads where its tracks are again now,
                    // not when the library's coalesced change goes out.
                    let store_moved = store_version != last_store;
                    let mut settled: Vec<i64> = Vec::new();
                    if store_moved {
                        last_store = store_version;
                        let transfers = store.all();
                        if target.is_none() {
                            out.publish(StateSlice::Figures {
                                figures: transfers.iter().map(TransferFigure::of).collect(),
                            });
                            let ids: Vec<i64> = transfers.iter().map(|d| d.track_id).collect();
                            let db = engine.db().ok();
                            let rows: HashMap<i64, queries::TrackRow> = db
                                .as_ref()
                                .and_then(|db| queries::tracks_by_ids(&db.conn, &ids).ok())
                                .unwrap_or_default()
                                .into_iter()
                                .map(|r| (r.id, r))
                                .collect();
                            let credits = db
                                .as_ref()
                                .map(|db| {
                                    koan_core::helpers::ListCredits::read_rows(
                                        &db.conn,
                                        rows.values(),
                                    )
                                })
                                .unwrap_or_default();
                            out.publish(StateSlice::Transfers {
                                transfers: transfers
                                    .iter()
                                    .map(|d| {
                                        let row = rows.get(&d.track_id);
                                        let credit = match row {
                                            Some(r) => {
                                                types::Credits::from(credits.track(r)).artist
                                            }
                                            None => types::credit_parts(&d.artist, None, &[]),
                                        };
                                        Transfer::of(d, row, credit)
                                    })
                                    .collect(),
                            });
                        }
                        let now_running: HashSet<_> = transfers
                            .iter()
                            .filter(|d| !d.state.is_settled())
                            .map(|d| d.track_id)
                            .collect();
                        settled = running.difference(&now_running).copied().collect();
                        if !settled.is_empty() {
                            landed = true;
                        }
                        running = now_running;
                    }
                    // A landing is a library change, but a record arriving is
                    // a dozen of them a few seconds apart, and every client
                    // answers each one by asking for everything again. Said
                    // once the batch is down, or every couple of seconds while
                    // it is still coming — the row for the track that just
                    // landed is not worth a full reload per track.
                    if landed && (running.is_empty() || last_landing.elapsed() > LANDING_COALESCE) {
                        landed = false;
                        last_landing = Instant::now();
                        engine.bump_library();
                    }

                    let library = queries::library_version();
                    out.publish(StateSlice::Library { version: library });
                    out.publish(StateSlice::History {
                        version: koan_core::player::history::version(),
                    });
                    out.publish(StateSlice::Cache {
                        bytes: koan_core::helpers::cache_bytes(),
                    });

                    out.publish(StateSlice::Tasks {
                        scanning: engine
                            .auto_scanning
                            .load(std::sync::atomic::Ordering::Relaxed),
                        syncing: engine
                            .auto_syncing
                            .load(std::sync::atomic::Ordering::Relaxed),
                    });
                    out.publish(StateSlice::Sync {
                        progress: engine.sync_progress.get(),
                    });
                    out.publish(StateSlice::Covers {
                        progress: koan_core::remote::covers::progress().map(Into::into),
                    });
                    out.publish(StateSlice::Artists {
                        progress: koan_core::artist_info::progress().map(Into::into),
                    });

                    // Both of the heavy reads, and both guarded. The queue is
                    // derived and joined against the library; the lock is two
                    // indexed reads. Neither can change without one of these
                    // two versions moving.
                    let queue_version = engine.state.playlist_version();
                    // The entry under the cursor carries the server's outage,
                    // which moves no version.
                    let unreachable = koan_core::helpers::server_unreachable();
                    let queue_moved =
                        queue_version != last_queue || unreachable != last_unreachable;
                    last_unreachable = unreachable;
                    let library_moved = library != last_library;
                    last_queue = queue_version;
                    last_library = library;
                    // Rows lost or regained, or items put back as they were
                    // (an undo): the queue finds its tracks again by uid, a
                    // reused row id naming another track. Before the queue
                    // goes out, so no pass joins it against the wrong rows.
                    // This device's own queue, whichever device is in view.
                    if (queue_moved || library_moved)
                        && let Ok(db) = engine.db()
                    {
                        engine
                            .state
                            .relink(&koan_core::helpers::queue_relinks(&db, &engine.state));
                    }
                    // The tracks just landed have their files: read where those
                    // few are, and leave the whole queue's join to the
                    // coalesced library change.
                    if !settled.is_empty()
                        && !library_moved
                        && let Ok(db) = engine.db()
                    {
                        queue.settled(
                            queries::batch::sources_for_tracks(&db.conn, &settled)
                                .unwrap_or_default(),
                        );
                    }
                    if (queue_moved || library_moved || store_moved) && target.is_none() {
                        let slices = queue
                            .update(&engine.state, library_moved, |ids| engine.queue_joins(ids));
                        for slice in slices {
                            out.publish(slice);
                        }
                    }
                    // A playlist edit moves the library version, and following
                    // means an edit there is an edit to what is playing — so
                    // the lock has to be re-asked on either.
                    if (queue_moved || library_moved) && target.is_none() {
                        out.publish(StateSlice::Lock {
                            lock: engine.queue_lock_blocking(),
                        });
                    }

                    // An output still opening is said once it has taken long
                    // enough to be worth saying: woken for that too.
                    let note_at = engine
                        .state
                        .output_opening()
                        .map(|o| o.since + OUTPUT_WAIT_NOTE)
                        .filter(|at| *at > Instant::now());
                    // Dropped before the wait: this thread holds the engine
                    // only for as long as it is reading it, so parking here
                    // cannot be what keeps koan open.
                    drop(engine);
                    seen = match note_at {
                        None => wake.wait(seen),
                        Some(until) => {
                            wake.wait_until(seen, until.saturating_duration_since(Instant::now()))
                        }
                    };
                }
            })
            .ok();
    }

    /// Takes the row rather than a connection: on a remote library this is
    /// an HTTP round trip, and a grid asks for dozens at once, so a pooled
    /// connection held across it would be one more descriptor per tile.
    fn cover_art_of(
        &self,
        row: Option<queries::TrackRow>,
        size: Option<u32>,
    ) -> Result<Option<CoverArt>, KoanError> {
        let Some(row) = row else {
            return Ok(None);
        };
        let track_id = row.id;

        // Reading and resizing a local cover is CPU work: as many at once as
        // there are cores, however many are asked for. A record with no file
        // here goes straight to the server, never waiting behind them.
        if row.path.is_some() || row.cached_path.is_some() {
            let _core = CoverCore::take();
            if let Some(art) = local_cover_art(&row) {
                return Ok(Some(fit_cover(art, size)));
            }
        }

        let Some(remote_id) = row.remote_id else {
            return Ok(None);
        };
        let cfg = Config::cached();
        // No server configured: this record simply has no art.
        if !cfg.remote.enabled {
            return Ok(None);
        }
        // Configured but unusable — signed out, or the password cannot be
        // read. Reported rather than shrugged off: answering "no art" for
        // every record makes a signed-out client look like a library that
        // has no covers, which is a long way from where the problem is.
        let Some(client) = koan_core::helpers::subsonic_client(&cfg) else {
            return Err(KoanError::Remote {
                message: koan_core::helpers::remote_unavailable(&cfg),
            });
        };
        // The server answered and it has nothing: normal, and worth
        // remembering. A timeout or a dropped connection says nothing about
        // whether art exists, so it is reported, for the caller to ask again.
        Self::remote_cover(
            track_id,
            koan_core::remote::covers::cover(&client, &remote_id, size),
        )
    }

    /// Turns a server's answer for a cover into what `album_cover_art`
    /// returns: no art when the server has none, an error when it could not
    /// say.
    fn remote_cover(
        track_id: i64,
        answer: Result<Vec<u8>, SubsonicError>,
    ) -> Result<Option<CoverArt>, KoanError> {
        match answer {
            Ok(data) if !data.is_empty() => {
                let mime = sniff_mime(&data).to_string();
                Ok(Some(CoverArt { data, mime }))
            }
            Ok(_) | Err(SubsonicError::Api { .. }) | Err(SubsonicError::BadResponse) => Ok(None),
            Err(e) => {
                log::warn!("cover art for track {track_id} failed: {e}");
                Err(KoanError::Remote {
                    message: e.to_string(),
                })
            }
        }
    }

    /// The devices as the app shows them, each joined to this library's row
    /// for what it is playing.
    fn device_infos(&self, list: &[koan_core::remote::devices::Device]) -> Vec<DeviceInfo> {
        let playing: Vec<String> = list
            .iter()
            .filter_map(|d| current_entry(d.state.as_ref()?)?.track_id.clone())
            .collect();
        let rows = self.rows_for_remote(&playing);
        let library = self
            .db()
            .map(|db| koan_core::helpers::ListCredits::read_rows(&db.conn, rows.values()))
            .unwrap_or_default();
        list.iter()
            .map(|d| {
                let st = d.state.clone().unwrap_or_default();
                let row = current_entry(&st)
                    .and_then(|e| e.track_id.as_ref())
                    .and_then(|r| rows.get(r));
                let artist_credit = st.artist.as_deref().map_or_else(Vec::new, |artist| {
                    let credits = match row {
                        Some(r) => library.row(Some(r.id), r.place(), artist, &r.album_artist_name),
                        None => library.row(None, Default::default(), artist, artist),
                    };
                    types::Credits::from(credits).artist
                });
                DeviceInfo {
                    id: d.id.clone(),
                    name: d.name.clone(),
                    platform: d.platform.clone(),
                    account: d.account,
                    owner: d.owner.clone(),
                    nearby: d.nearby,
                    awake: d.awake,
                    asleep: d.asleep,
                    wakeable: d.wakeable,
                    tv_paired: d.tv_paired,
                    tv_pairable: d.tv_pairable,
                    last_seen: d.last_seen,
                    waking: d.waking.as_ref().and_then(|w| match w {
                        koan_core::remote::devices::Waking::Tv => Some("tv".into()),
                        koan_core::remote::devices::Waking::Network => Some("network".into()),
                        koan_core::remote::devices::Waking::Push => Some("push".into()),
                        koan_core::remote::devices::Waking::Notification => {
                            Some("notification".into())
                        }
                        koan_core::remote::devices::Waking::Failed(_) => None,
                    }),
                    wake_failed: d.waking.as_ref().and_then(|w| match w {
                        koan_core::remote::devices::Waking::Failed(why) => Some(why.clone()),
                        _ => None,
                    }),
                    same_library: d.same_library,
                    state: play_state(&st),
                    title: st.title.clone(),
                    artist: st.artist.clone(),
                    artist_credit,
                    album: st.album.clone(),
                    track_id: row.map(|r| r.id),
                    album_id: row.and_then(|r| r.album_id),
                    position_ms: d.position_ms(),
                    duration_ms: st.duration_ms,
                    problem: d.problem.clone(),
                }
            })
            .collect()
    }

    /// Publish another device's playback, playhead and queue as the app's.
    fn publish_remote(&self, device: Option<&koan_core::remote::devices::Device>) {
        let none = koan_core::remote::link::LinkState::default();
        let st = device.and_then(|d| d.state.as_ref()).unwrap_or(&none);
        use koan_core::remote::link::LinkDownloadState;
        let mut transfers = Vec::new();
        let mut figures = Vec::new();
        if !st.downloads.is_empty() {
            let ids: Vec<_> = st.downloads.iter().map(|d| d.track_id.clone()).collect();
            let rows = self.rows_for_remote(&ids);
            for d in &st.downloads {
                let Some(row) = rows.get(&d.track_id) else {
                    continue;
                };
                transfers.push(Transfer {
                    track_id: row.id,
                    album_id: row.album_id,
                    artist_id: row.artist_id,
                    title: row.title.clone(),
                    artist: row.artist_name.clone(),
                    artist_credit: types::credit_parts(&row.artist_name, None, &[]),
                    album: row.album_title.clone(),
                    failure_reason: None,
                    state: match d.state {
                        LinkDownloadState::Running => TransferState::Running,
                        LinkDownloadState::Queued => TransferState::Queued,
                        LinkDownloadState::Done => TransferState::Done,
                        LinkDownloadState::Failed => TransferState::Failed,
                    },
                });
                figures.push(TransferFigure {
                    track_id: row.id,
                    progress: (d.total > 0).then(|| (d.written as f64 / d.total as f64).min(1.0)),
                    bytes_written: d.written,
                    total_bytes: d.total,
                    bytes_per_second: d.rate,
                });
            }
        }
        self.out.publish(StateSlice::Transfers { transfers });
        self.out.publish(StateSlice::Figures { figures });
        let current = st.queue.iter().position(|e| e.current);
        let library = queries::library_version();
        let mut held = self.remote_queue.lock();
        let (version, items) = match held
            .as_ref()
            .filter(|h| h.library == library && h.entries == st.queue)
        {
            Some(h) => (h.version, h.items.clone()),
            None => {
                let items = self.remote_items(&st.queue, current);
                let version = koan_core::remote::devices::version();
                *held = Some(RemoteQueue {
                    entries: st.queue.clone(),
                    library,
                    version,
                    items: items.clone(),
                });
                (version, items)
            }
        };
        drop(held);
        let entry = current.and_then(|c| items.get(c).cloned());
        let out = &self.out;
        out.publish(StateSlice::Playback {
            now_playing: NowPlaying {
                state: play_state(st),
                waiting: false,
                position_ms: 0,
                duration_ms: st.duration_ms,
                queue_item_id: entry.as_ref().map(|e| e.queue_item_id.clone()),
                entry,
                format: None,
                playlist_version: 0,
                shuffle: st.shuffle,
                repeat_mode: st.repeat.into(),
                // Shuffling the queue in place is this device's alone.
                undo_shuffles: 0,
                queue_shufflable: false,
                sleep: st.sleep.map(Into::into),
                sleep_fading: st.sleep_fading,
                start_failure: None,
                output_wait: None,
            },
        });
        out.publish(StateSlice::Playhead {
            position_ms: device.map_or(0, |d| d.position_ms()),
            seekable_ms: st.duration_ms,
            playing: st.playing,
            seek: st.seeks,
        });
        out.publish(StateSlice::Queue { version, items });
        out.publish(StateSlice::Lock { lock: None });
    }

    /// Another device's queue, read against this library in a few queries.
    fn remote_items(
        &self,
        queue: &[koan_core::remote::link::LinkQueueEntry],
        current: Option<usize>,
    ) -> Vec<QueueItem> {
        let ids: Vec<String> = queue.iter().filter_map(|e| e.track_id.clone()).collect();
        let rows = self.rows_for_remote(&ids);
        let row_ids: Vec<i64> = rows.values().map(|r| r.id).collect();
        let joins = self.queue_joins(&row_ids);
        let mut items: Vec<QueueItem> = queue
            .iter()
            .enumerate()
            .map(|(n, e)| {
                let row = e.track_id.as_ref().and_then(|r| rows.get(r));
                let album_artist =
                    row.map_or_else(|| e.artist.clone(), |r| r.album_artist_name.clone());
                let credits: types::Credits = joins
                    .credits(row.map(|r| r.id), &e.artist, &album_artist)
                    .into();
                QueueItem {
                    queue_item_id: e.id.clone().unwrap_or_else(|| format!("remote-{n}")),
                    track_id: row.map(|r| r.id),
                    album_id: row.and_then(|r| r.album_id),
                    artist_id: row.and_then(|r| r.artist_id),
                    album_artist_id: row.and_then(|r| joins.place(Some(r.id)).album_artist_id),
                    title: e.title.clone(),
                    artist: e.artist.clone(),
                    album_artist,
                    artist_credit: credits.artist,
                    album_artist_credit: credits.album_artist,
                    credit_differs: credits.differ,
                    run: RunRole::Alone,
                    album: if e.album.is_empty() {
                        row.map(|r| r.album_title.clone()).unwrap_or_default()
                    } else {
                        e.album.clone()
                    },
                    year: None,
                    codec: row.and_then(|r| r.codec.clone()),
                    track_number: row.and_then(|r| r.track_number.map(i64::from)),
                    disc: row.and_then(|r| r.disc.map(i64::from)),
                    duration_ms: (e.duration_ms > 0)
                        .then_some(e.duration_ms)
                        .or_else(|| row.and_then(|r| r.duration_ms.map(|d| d as u64))),
                    status: match current {
                        Some(c) if n == c => EntryStatus::Playing,
                        Some(c) if n < c => EntryStatus::Played,
                        _ => EntryStatus::Queued,
                    },
                    playlist_entry_id: None,
                    failure_reason: None,
                    on_server: e.track_id.is_some(),
                    on_disk: false,
                }
            })
            .collect();
        let records: Vec<_> = items
            .iter()
            .map(|i| koan_core::helpers::RecordOf {
                album_id: i.album_id,
                album: &i.album,
                album_artist: &i.album_artist,
                title: &i.title,
            })
            .collect();
        let runs = koan_core::helpers::record_runs(&records);
        for (item, run) in items.iter_mut().zip(runs) {
            item.run = run.into();
        }
        items
    }

    /// This library's rows for the server's track ids, keyed by those ids.
    fn rows_for_remote(&self, remote_ids: &[String]) -> HashMap<String, queries::TrackRow> {
        let Ok(db) = self.db() else {
            return HashMap::new();
        };
        let wanted = queries::json_list(remote_ids);
        let ids: Vec<i64> = db
            .conn
            .prepare_cached(
                "SELECT MIN(id) FROM tracks WHERE remote_id IN (SELECT value FROM json_each(?1))
                 GROUP BY remote_id",
            )
            .and_then(|mut stmt| {
                stmt.query_map([wanted], |row| row.get(0))?
                    .collect::<Result<_, _>>()
            })
            .unwrap_or_default();
        queries::tracks_by_ids(&db.conn, &ids)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|t| t.remote_id.clone().map(|r| (r, t)))
            .collect()
    }

    /// The library's reading of the queue's tracks, in a few statements
    /// rather than a few per row.
    ///
    /// A client draws one sleeve per album, and without an ID to group by it
    /// asks for artwork per track — the same image fetched once for every track
    /// on the record. A queue with no database behind it has no album IDs; the
    /// art falls back to the per-track lookup.
    fn queue_joins(&self, track_ids: &[i64]) -> queue_slice::Joins {
        let Ok(db) = self.db() else {
            return queue_slice::Joins::default();
        };
        let places = queries::batch::places_for_tracks(&db.conn, track_ids).unwrap_or_default();
        queue_slice::Joins {
            sources: queries::batch::sources_for_tracks(&db.conn, track_ids).unwrap_or_default(),
            credits: koan_core::helpers::ListCredits::read(&db.conn, &places).unwrap_or_else(|e| {
                log::warn!("credited artists unread, credits left unlinked: {e}");
                Default::default()
            }),
            places,
        }
    }

    /// What the queue still is, if it is still something.
    ///
    /// While this answers, the queue follows that playlist or record: an edit
    /// there lands here too. It stops answering the moment the queue is
    /// rearranged or added to — which is also when the following stops.
    fn queue_lock_blocking(&self) -> Option<QueueLock> {
        let db = self.db().ok()?;
        match koan_core::playlists::queue_lock(&db, &self.state)? {
            koan_core::playlists::QueueLock::Playlist(id) => queries::get_playlist(&db.conn, id)
                .ok()
                .flatten()
                .map(|p| QueueLock::Playlist {
                    playlist: Playlist::from(p),
                }),
            koan_core::playlists::QueueLock::Album(id) => {
                decorate_album(&db, queries::get_album(&db.conn, id).ok().flatten())
                    .map(|album| QueueLock::Album { album })
            }
        }
    }

    /// Rewrite the queue to point at where organize put the files.
    ///
    /// The database rows moved with the files, but the playlist is in memory
    /// and still holds the old paths — a queued track would fail to open on the
    /// next play. Only the player may mutate it, so this goes through the
    /// command channel like every other queue change.
    fn follow_moved_files(&self, result: &koan_core::organize::OrganizeResult) {
        let (items, _) = self.state.snapshot_playlist();
        let updates = result.queue_path_updates(items.iter().map(|i| (i.id, i.path.as_path())));
        if !updates.is_empty() {
            let _ = self.send_local(PlayerCommand::UpdatePaths(updates));
        }
    }

    fn tracks_blocking(
        &self,
        album_id: Option<i64>,
        artist_id: Option<i64>,
    ) -> Result<Vec<Track>, KoanError> {
        let db = self.db()?;
        let rows = match (album_id, artist_id) {
            (Some(aid), _) => queries::tracks_for_album(&db.conn, aid),
            (None, Some(aid)) => queries::tracks_for_artist(&db.conn, aid),
            (None, None) => {
                return Err(KoanError::BadArgument {
                    message: "tracks of what: name an album or an artist".into(),
                });
            }
        }
        .map_err(db_err)?;
        Ok(self.decorate(&db, rows))
    }

    /// Say that the library's rows changed. The watcher turns this into a
    /// `Library` slice when it wakes.
    ///
    /// Playlists count. They are rows in the same database and a page showing
    /// one has the same problem a page showing a record has — a second signal
    /// for them would be a second thing to remember to send.
    fn bump_library(&self) {
        queries::library_written();
        koan_core::signal::engine_changed().bump();
    }

    /// `sync_remote` and `load_remote_library`, on the calling thread.
    fn sync_blocking(&self, walk: koan_core::helpers::Walk) -> Result<SyncSummary, KoanError> {
        let db = self.db()?;

        let cfg = Config::cached();
        let client =
            koan_core::helpers::subsonic_client(&cfg).ok_or_else(|| KoanError::BadArgument {
                message: "no remote server configured".into(),
            })?;

        let meter = &self.sync_progress;
        let synced = koan_core::helpers::sync_remote(
            &db,
            &client,
            walk,
            &cfg.remote.url,
            &cfg.remote.username,
            &|p| meter.set(p),
        );
        meter.clear();
        let synced = match synced {
            Ok(synced) => synced,
            // Signed out, or in elsewhere, mid-sync: nothing failed.
            Err(koan_core::remote::sync::SyncError::Cancelled) => {
                koan_core::helpers::Synced::default()
            }
            Err(e) => {
                return Err(KoanError::Database {
                    message: e.to_string(),
                });
            }
        };

        self.bump_library();
        Ok(SyncSummary {
            artists: synced.library.artists_synced as u32,
            albums: synced.library.albums_synced as u32,
            tracks: synced.library.tracks_synced as u32,
            albums_failed: synced.library.albums_failed as u32,
            pages_failed: synced.library.pages_failed as u32,
            favourites_pushed: synced.favourites.pushed as u32,
            favourites_imported: synced.favourites.imported as u32,
            playlists_pulled: synced.playlists.pulled as u32,
            playlists_pushed: synced.playlists.pushed as u32,
        })
    }

    fn scan_blocking(
        &self,
        force: bool,
        reporter: Option<Arc<dyn ProgressReporter>>,
    ) -> Result<ScanSummary, KoanError> {
        let db = self.db()?;
        let cfg = Config::cached();

        let mut summary = ScanSummary {
            added: 0,
            updated: 0,
            removed: 0,
            skipped: 0,
            errors: Vec::new(),
        };
        // `force_remove` stays off: it lifts the brake that stops a failed mount
        // from deleting the library, which is not a call a GUI button should make.
        let opts = koan_core::index::scanner::ScanOptions {
            force,
            force_remove: false,
            cancel: Some(self.cancel_library_task.clone()),
            ..Default::default()
        };
        // A cancel from a previous run must not stop this one before it starts.
        self.cancel_library_task
            .store(false, std::sync::atomic::Ordering::Relaxed);

        let done = std::sync::atomic::AtomicU64::new(0);
        let started = |total: u64| {
            if let Some(reporter) = &reporter {
                reporter.started(total);
            }
        };
        let callback = |event: koan_core::index::scanner::ScanEvent| {
            let Some(reporter) = &reporter else { return };
            let n = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            // Reporting every file would be tens of thousands of trips over
            // the FFI and a redraw for each. Every 64 still looks live.
            if n.is_multiple_of(64) {
                reporter.advanced(n, format!("{} — {}", event.artist, event.title));
            }
        };
        let hook: Option<&dyn Fn(koan_core::index::scanner::ScanEvent)> =
            reporter.as_ref().map(|_| &callback as _);

        let r = koan_core::index::scanner::scan_folders(
            &db,
            &cfg.library.folders,
            opts,
            Some(&started),
            hook,
        );
        summary.added += r.added as u32;
        summary.updated += r.updated as u32;
        summary.removed += r.removed as u32;
        summary.skipped += r.skipped as u32;
        summary.errors.extend(
            r.errors
                .into_iter()
                .map(|(p, e)| format!("{}: {e}", p.display())),
        );
        self.bump_library();
        Ok(summary)
    }

    fn build(
        device_name: Option<String>,
        identity: koan_core::remote::link::LinkIdentity,
    ) -> Result<Arc<Self>, KoanError> {
        let t0 = std::time::Instant::now();
        init_logging();
        raise_open_file_limit();
        let db_path = config::db_path();
        // Fail fast on a broken library rather than after the audio threads exist.
        let db = Database::open_default().map_err(|e| KoanError::Database {
            message: e.to_string(),
        })?;
        let t_db = t0.elapsed();

        // Before anything can start a download of its own, so this only ever
        // sees files left by a previous run.
        let cfg = Config::cached();
        koan_core::helpers::sweep_partial_downloads(&cfg);
        // Before the session is restored, so the queue finds its downloads:
        // in the cache and among the pins, wherever each is kept.
        let download_dirs = cfg.download_dirs();
        for dir in &download_dirs {
            if let Err(e) = koan_core::helpers::relocate_cached_paths(&db, dir) {
                log::warn!(
                    "could not re-root cached paths under {}: {e}",
                    dir.display()
                );
            }
        }
        if download_dirs.len() > 1 {
            koan_core::places::keep_out_of_backup(&cfg.pinned_dir());
        }
        // Once, off the launch path; the count is kept from here on. The
        // library is first brought in line with the disk: downloads it
        // records that are gone are forgotten, pins kept by the cache are
        // moved where the system leaves them, and files held unrecorded are
        // matched to their tracks, after the re-rooting, which they would
        // otherwise be mistaken for.
        {
            let cfg = cfg.clone();
            std::thread::Builder::new()
                .name("koan-cache-measure".into())
                .spawn(move || {
                    let checked = koan_core::db::pool::shared()
                        .get()
                        .map_err(|e| e.to_string())
                        .and_then(|db| {
                            koan_core::helpers::forget_missing_downloads(&db, None)
                                .map_err(|e| e.to_string())?;
                            koan_core::helpers::place_downloads(&db, &cfg, None);
                            koan_core::helpers::adopt_cached_files(&db, &cfg.cache_dir())
                                .map_err(|e| e.to_string())?;
                            if cfg.download_dirs().len() > 1 {
                                koan_core::helpers::adopt_pinned_files(&db, &cfg.pinned_dir())
                                    .map_err(|e| e.to_string())?;
                            }
                            Ok(())
                        });
                    if let Err(e) = checked {
                        log::warn!("could not check the downloads against the disk: {e}");
                    }
                    koan_core::helpers::measure_cache(&cfg);
                })
                .ok();
        }
        drop(db);
        let t_sweep = t0.elapsed();

        let (state, _timeline, viz, tx) = Player::spawn_for_listening();
        let t_player = t0.elapsed();

        // Bumped by the background tasks below as well as by everything the UI
        // asks for, so a sync nobody asked for reaches a client the same way.
        // Finishing is the interesting edge: rows landed while it ran, and the
        // moment it stops is the moment they are all there.
        let finished = {
            move |flag: &std::sync::atomic::AtomicBool, running: bool| {
                if !running && flag.swap(running, std::sync::atomic::Ordering::Relaxed) {
                    queries::library_written();
                } else {
                    flag.store(running, std::sync::atomic::Ordering::Relaxed);
                }
                // Either way something a client draws has moved: the row for
                // this task, or the library the task just wrote to.
                koan_core::signal::engine_changed().bump();
            }
        };

        let auto_syncing = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let sync_progress = SyncMeter::default();
        {
            let flag = auto_syncing.clone();
            let (meter, reading) = (sync_progress.clone(), sync_progress.clone());
            koan_core::helpers::spawn_auto_sync(
                db_path.clone(),
                // The flag first, so a client never sees this sync running
                // with its progress gone as it ends; one reading between the
                // two writes sees the sync ended with its last figures, which
                // a client following the flag does not draw.
                move |running| {
                    finished(&flag, running);
                    if !running {
                        meter.clear();
                    }
                },
                move |p| reading.set(p),
            );
        }

        // Local files are watched rather than synced on a timer: a folder that
        // has not changed costs nothing to notice, and one that has should show
        // up without being asked.
        let auto_scanning = Arc::new(std::sync::atomic::AtomicBool::new(false));
        {
            let flag = auto_scanning.clone();
            koan_core::helpers::spawn_library_watch(db_path.clone(), move |scan| match scan {
                koan_core::helpers::WatchScan::Started(_) => finished(&flag, true),
                koan_core::helpers::WatchScan::Finished(_) => finished(&flag, false),
                koan_core::helpers::WatchScan::Read { .. } => {}
            });
        }

        let baseline = state.content_version();

        let engine = Arc::new(Self {
            state,
            tx,
            viz,
            out: state::EngineState::new(),
            auto_syncing,
            auto_scanning,
            sync_progress,
            cancel_library_task: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            saved_content: std::sync::atomic::AtomicU64::new(u64::MAX),
            session_gate: parking_lot::Mutex::new(SessionGate::Unread { baseline }),
            session: identity.files,
            playlist_history: Default::default(),
            pairing: Default::default(),
            pairing_cancel: Default::default(),
            cursor_reading: Default::default(),
            remote_queue: Default::default(),
            server: Default::default(),
        });
        // `savePlaybackState` on this app's own server goes through the gate
        // the app's saves do.
        let gate = Arc::downgrade(&engine);
        engine.state.set_save_gate(Arc::new(move || {
            gate.upgrade()
                .is_none_or(|engine| engine.may_save_session())
        }));
        engine.spawn_watcher();
        engine.spawn_figures();
        // Versions before 0.71 kept the shared library's address apart.
        if let Err(e) = Config::adopt_share_url() {
            log::warn!("could not move share.url into server.url: {e}");
        }
        // A sign-out whose forgetting the last run did not finish.
        if let Some(forget) = koan_core::helpers::resume_forget() {
            let resumed = Arc::downgrade(&engine);
            let spawned = std::thread::Builder::new()
                .name("koan-forget-server".into())
                .spawn(move || {
                    forget();
                    if let Some(engine) = resumed.upgrade() {
                        engine.bump_library();
                    }
                });
            if let Err(e) = spawned {
                log::warn!("could not finish forgetting the server signed out of: {e}");
            }
        }
        // This device's own queue and transfers go with the server it leaves,
        // before its library is forgotten.
        let leaving = Arc::downgrade(&engine);
        koan_core::helpers::on_leaving_server(Some(Arc::new(move || {
            let Some(engine) = leaving.upgrade() else {
                return;
            };
            // Cleared before the library under it is forgotten, and never
            // waited on for long: every sync is held off meanwhile.
            let wait = std::time::Duration::from_secs(1);
            let (reply, done) = crossbeam_channel::bounded(1);
            let cleared = engine
                .tx
                .send_timeout(PlayerCommand::SignedOut, wait)
                .is_ok()
                && engine
                    .tx
                    .send_timeout(PlayerCommand::Barrier(reply), wait)
                    .is_ok()
                && done.recv_timeout(wait).is_ok();
            if !cleared {
                log::warn!("the player did not take the sign-out in time");
            }
        })));
        // A koan server this app syncs from can then tell it what to play, and
        // so can this person's other devices and anyone's on the network.
        let (weak, state) = (Arc::downgrade(&engine), engine.state.clone());
        // What a device controlling this one draws its bars from, while it
        // watches.
        let playhead = Arc::downgrade(&engine.state);
        koan_core::remote::levels::feed().provide(engine.viz.clone(), move || {
            playhead.upgrade().map_or(0, |s| s.position_ms())
        });
        let held =
            std::sync::Mutex::new(None::<(u64, Vec<koan_core::remote::link::LinkQueueEntry>)>);
        // Profiles of one name from two devices are told apart by it.
        koan_core::remote::dsp_sync::set_device_name(device_name.clone());
        let downloads = koan_core::remote::control::LinkDownloads::default();
        koan_core::remote::devices::start(koan_core::remote::link::Local {
            identity,
            // What a command may cost, and where it may go, depends on who
            // sent it: see `handle_link`.
            on_command: Arc::new(move |cmd, source, pending| {
                let weak = weak.clone();
                offload::from_another_device(move || {
                    if let Some(engine) = weak.upgrade() {
                        engine.handle_link(cmd, source, pending);
                    }
                });
            }),
            // The queue is read again only when it has changed: this runs on
            // every change to the engine, and naming its tracks is a query.
            state: Arc::new(move || {
                let item = state.cursor().and_then(|c| state.get_item(c));
                let version = state.playlist_version();
                let mut held = held.lock().unwrap_or_else(|e| e.into_inner());
                if held.as_ref().is_none_or(|(v, _)| *v != version) {
                    *held = Some((version, koan_core::remote::control::link_queue(&state)));
                }
                // Before the playhead, which a seek counted has already moved.
                let seeks = state.seeks();
                koan_core::remote::link::LinkState {
                    playing: state.playback_state() == PlaybackState::Playing,
                    title: item.as_ref().map(|i| i.title.clone()),
                    artist: item.as_ref().map(|i| i.artist.clone()),
                    album: item.as_ref().map(|i| i.album.clone()),
                    position_ms: state.position_ms(),
                    duration_ms: state.duration_ms(),
                    downloads: downloads.read(&state),
                    queue: held.as_ref().map(|(_, q)| q.clone()).unwrap_or_default(),
                    outputs: Some(koan_core::remote::outputs::local(&state)),
                    shuffle: state.play_mode().shuffle,
                    repeat: state.play_mode().repeat,
                    sleep: state.sleep(),
                    sleep_fading: state.sleep_fading(),
                    seeks: Some(seeks),
                }
            }),
        });
        log::info!(
            "startup: db {:?}, sweep {:?}, player {:?}, built {:?}",
            t_db,
            t_sweep,
            t_player,
            t0.elapsed()
        );
        // Sleeps on the change signal until a remote library has covers to
        // fetch ahead.
        koan_core::remote::covers::start();
        // Sleeps until the library changes or a day passes, then looks up
        // the artists due a biography and photograph.
        koan_core::artist_info::start();
        Ok(engine)
    }

    /// The library's reading of `item`, held for as long as the item, its
    /// tags and the library stay as they were.
    fn cursor_reading(
        &self,
        item: &PlaylistItem,
    ) -> (queries::Place, koan_core::helpers::RowCredits) {
        let library = queries::library_version();
        let key = (
            item.db_id,
            item.artist.clone(),
            item.album_artist.clone(),
            library,
        );
        if let Some(r) = self.cursor_reading.lock().as_ref().filter(|r| r.key == key) {
            return (r.place, r.credits.clone());
        }
        // Read without the lock held, so a concurrent reader is not kept
        // waiting on the database.
        let ids: Vec<i64> = item.db_id.into_iter().collect();
        let db = self.db();
        let (places, credits) = db
            .as_ref()
            .map(|db| koan_core::helpers::ListCredits::read_tracks(&db.conn, &ids))
            .unwrap_or_default();
        let place = item
            .db_id
            .and_then(|id| places.get(&id).copied())
            .unwrap_or_default();
        let credits = credits.row(item.db_id, place, &item.artist, &item.album_artist);
        // Held once read, found or not, until the library moves; a database
        // that could not be opened is asked again on the next wake.
        if db.is_ok() {
            *self.cursor_reading.lock() = Some(CursorReading {
                key,
                place,
                credits: credits.clone(),
            });
        }
        (place, credits)
    }

    fn now_playing_blocking(&self) -> NowPlaying {
        let info = self.state.track_info();
        let cursor = self.state.cursor();
        let play_state = self.state.playback_state();
        let entry = cursor.and_then(|cid| self.state.get_item(cid)).map(|item| {
            let (place, credits) = self.cursor_reading(&item);
            QueueItem::from_cursor_item(&item, play_state, self.state.downloads(), place, credits)
        });

        NowPlaying {
            state: play_state.into(),
            waiting: self.state.is_waiting(),
            position_ms: self.state.position_ms(),
            duration_ms: self.state.duration_ms(),
            queue_item_id: cursor.map(|c| c.0.to_string()),
            entry,
            format: info.as_ref().map(|i| {
                StreamFormat::of(
                    i,
                    self.state.output_sample_rate(),
                    self.state.output_mixed(),
                    self.state.dsp(),
                )
            }),
            playlist_version: self.state.playlist_version(),
            shuffle: self.state.play_mode().shuffle,
            repeat_mode: self.state.play_mode().repeat.into(),
            undo_shuffles: self.state.undo_shuffles(),
            queue_shufflable: self.state.upcoming_shufflable(),
            sleep: self.state.sleep().map(Into::into),
            sleep_fading: self.state.sleep_fading(),
            start_failure: self.state.start_failure(),
            output_wait: self
                .state
                .output_opening()
                .filter(|o| o.since.elapsed() >= OUTPUT_WAIT_NOTE)
                .map(|o| OutputWait {
                    device: o.device,
                    stuck: o.stuck,
                }),
        }
    }

    /// A connection for one piece of work, borrowed from the pool.
    ///
    /// Opening one checks the schema and checkpoints the WAL, which contends
    /// with downloads writing.
    fn db(&self) -> Result<koan_core::db::pool::Handle<'static>, KoanError> {
        koan_core::db::pool::shared().get().map_err(db_err)
    }

    fn write_position(&self, db: &Database) -> Result<(), KoanError> {
        let cursor_path = self
            .state
            .cursor_path()
            .map(|p| p.to_string_lossy().into_owned());
        queries::save_playback_position(
            &db.conn,
            self.session,
            self.state.play_mode(),
            cursor_path.as_deref(),
            self.state.position_ms(),
            self.state.playback_state() == PlaybackState::Playing,
        )
        .map_err(fav_err)
    }

    /// Send to the player this app is controlling: this device's own, or
    /// another's, translated into what the link carries.
    fn send(&self, cmd: PlayerCommand) -> Result<(), KoanError> {
        use koan_core::remote::control::{self, SendError};
        control::send(cmd, &self.tx).map_err(|e| match e {
            SendError::Unplayable(message) => KoanError::BadArgument { message },
            SendError::Missed(message) => KoanError::Remote { message },
            SendError::Stopped => KoanError::Player {
                message: e.to_string(),
            },
        })
    }

    /// The server's ids for these library tracks, where they have one.
    fn remote_ids(&self, ids: &[i64]) -> HashMap<i64, String> {
        let Ok(db) = self.db() else {
            return HashMap::new();
        };
        queries::remote_ids_for_tracks(&db.conn, ids).unwrap_or_default()
    }

    /// Send to this device's player, whatever the app is controlling.
    /// The output profiles are chosen by: the renderer playing, by its UDN,
    /// or this device's own.
    fn dsp_device(&self) -> Option<String> {
        self.state
            .renderer()
            .map(|r| r.udn)
            .or_else(koan_core::audio::dsp::profiles::current_device)
    }

    /// Send the device being controlled a command of the account's own.
    fn command_target(
        &self,
        to: &str,
        cmd: koan_core::remote::link::LinkCommand,
    ) -> Result<(), KoanError> {
        koan_core::remote::devices::send(to, cmd).map_err(|message| KoanError::Player { message })
    }

    fn assign_dsp(&self, profile: Option<String>, device: &str) -> Result<(), KoanError> {
        koan_core::audio::dsp::profiles::assign(profile.as_deref(), device)
            .map_err(|message| KoanError::BadArgument { message })?;
        self.send_local(PlayerCommand::ReloadDsp)
    }

    fn save_dsp(
        &self,
        imported: koan_core::audio::dsp::import::Imported,
        name: Option<String>,
    ) -> Result<String, KoanError> {
        let name = koan_core::audio::dsp::profiles::save(imported, name.as_deref())
            .map_err(|message| KoanError::BadArgument { message })?;
        self.send_local(PlayerCommand::ReloadDsp)?;
        Ok(name)
    }

    fn send_local(&self, cmd: PlayerCommand) -> Result<(), KoanError> {
        self.tx.send(cmd).map_err(|e| KoanError::Player {
            message: e.to_string(),
        })
    }

    /// Run a sign-in. One that replaced the library with another server's
    /// (`helpers::forget_server`) has the library asked again; the queue and
    /// transfers from the last server went as it left (`on_leaving_server`).
    fn signing_in<E>(&self, sign_in: impl FnOnce() -> Result<(), E>) -> Result<(), E> {
        let replaced = koan_core::helpers::libraries_replaced();
        sign_in()?;
        if koan_core::helpers::libraries_replaced() != replaced {
            self.bump_library();
        }
        Ok(())
    }

    /// Opens the session gate once the player has applied everything the
    /// restore sent it, the play mode included, whose arrival moves the
    /// queue's content version: `Read` after a restore, `Unread` from the
    /// content as it then stands after a failed one. Until the player
    /// answers, the gate stays `Restoring`; past `LANDED` a thread waits on
    /// the answer, so a slow player never leaves a baseline read too soon.
    fn settle_session(self: &Arc<Self>, restored: bool) {
        let (reply, answered) = crossbeam_channel::bounded(1);
        if self.send_local(PlayerCommand::Barrier(reply)).is_err() {
            // No player: nothing it holds can be saved over anything.
            return;
        }
        let settle = move |engine: &Self| {
            let gate = SessionGate::settled(restored, engine.state.content_version());
            if let SessionGate::Unread { .. } = gate {
                log::warn!("session: not restored; it is saved again once the queue is edited");
            }
            *engine.session_gate.lock() = gate;
        };
        if answered.recv_timeout(server_queue::LANDED).is_ok() {
            settle(self);
            return;
        }
        let engine = Arc::downgrade(self);
        let waiting = std::thread::Builder::new()
            .name("koan-session-gate".into())
            .spawn(move || {
                if answered.recv().is_ok()
                    && let Some(engine) = engine.upgrade()
                {
                    settle(&engine);
                }
            });
        if let Err(e) = waiting {
            log::warn!("session: cannot wait for the restore to land: {e}");
        }
    }

    /// Whether a save may write now: see `SessionGate`.
    fn may_save_session(&self) -> bool {
        let gate = *self.session_gate.lock();
        gate.allows(self.state.content_version())
    }

    /// Wait until the player has applied and published every command sent to
    /// it so far, up to `within`. False when it has not answered by then.
    fn applied(&self, within: std::time::Duration) -> bool {
        let (reply, done) = crossbeam_channel::bounded(1);
        self.send_local(PlayerCommand::Barrier(reply)).is_ok() && done.recv_timeout(within).is_ok()
    }

    /// The track ids `sources` name, in order: an album's and an artist's as
    /// their pages list them, a playlist's as `playlist_tracks` does. Ids
    /// only, and a run of albums in one read: this runs on the command lane,
    /// where a pause pressed just after waits for it.
    fn resolve_sources(&self, db: &Database, sources: &[TrackSet]) -> Result<Vec<i64>, KoanError> {
        let mut ids = Vec::new();
        let mut rest = sources;
        while let Some(first) = rest.first() {
            match first {
                TrackSet::Album { .. } => {
                    let run: Vec<i64> = rest
                        .iter()
                        .map_while(|s| match s {
                            TrackSet::Album { id } => Some(*id),
                            _ => None,
                        })
                        .collect();
                    rest = &rest[run.len()..];
                    let by_album = queries::tracks_for_albums(&db.conn, &run).map_err(db_err)?;
                    ids.extend(
                        run.iter()
                            .flat_map(|id| by_album.get(id).into_iter().flatten().map(|t| t.id)),
                    );
                    continue;
                }
                TrackSet::Tracks { ids: tracks } => ids.extend_from_slice(tracks),
                TrackSet::Artist { id } => ids.extend(
                    queries::tracks_for_artist(&db.conn, *id)
                        .map_err(db_err)?
                        .into_iter()
                        .map(|t| t.id),
                ),
                TrackSet::Playlist { id } => {
                    self.refresh_smart(db, Some(*id));
                    let mut entries = queries::playlist_entries(&db.conn, *id).map_err(db_err)?;
                    if offline() {
                        entries.retain(|e| e.track.cached_path.is_some() || e.track.path.is_some());
                    }
                    ids.extend(entries.into_iter().map(|e| e.track.id));
                }
            }
            rest = &rest[1..];
        }
        Ok(ids)
    }

    /// Send tracks to the queue at `placement`. Returns the new queue item IDs.
    fn place(
        &self,
        db: &Database,
        track_ids: &[i64],
        placement: Placement,
    ) -> Result<Vec<String>, KoanError> {
        let after = match &placement {
            Placement::After { queue_item_id } => Some(parse_qid(queue_item_id)?),
            _ => None,
        };
        let items = self.build_items(db, track_ids);
        if items.is_empty() {
            return Ok(Vec::new());
        }
        let ids: Vec<String> = items.iter().map(|i| i.id.0.to_string()).collect();
        match placement {
            Placement::Replace { start_at, shuffled } => {
                let start = start_in_found(track_ids, &items, start_at.unwrap_or(0) as usize);
                self.send(PlayerCommand::ReplacePlaylist {
                    items,
                    start,
                    position_ms: 0,
                    play: true,
                    mode: if shuffled {
                        QueueMode::Shuffled
                    } else {
                        QueueMode::InOrder
                    },
                })?;
            }
            Placement::Append => {
                let first = items[0].id;
                let was_stopped = self.state.is_idle();
                self.send(PlayerCommand::AddToPlaylist(items))?;
                // Another device starts what it was sent by itself when stopped.
                if was_stopped && koan_core::remote::devices::target().is_none() {
                    let _ = self.tx.send(PlayerCommand::Play(first));
                }
            }
            Placement::AppendAndPlay => self.send(PlayerCommand::AddAndPlay(items))?,
            Placement::Next => self.send(PlayerCommand::PlayNext(items))?,
            Placement::After { .. } => self.send(PlayerCommand::InsertInPlaylist {
                items,
                after: after.expect("parsed above"),
            })?,
        }
        Ok(ids)
    }

    /// Resolve track IDs into playlist items. Skips IDs that aren't in the
    /// library. Remote ones download once the player has them — the download
    /// queue follows the playlist.
    ///
    /// One query for the rows and one config load for the batch. Doing either
    /// per track is what made adding an album — never mind an artist — take
    /// long enough to be worth a progress indicator.
    fn build_items(&self, db: &Database, track_ids: &[i64]) -> Vec<PlaylistItem> {
        let rows = queries::tracks_by_ids(&db.conn, track_ids).unwrap_or_default();
        koan_core::helpers::playlist_items_for_tracks(db, &rows)
    }

    /// An edit to the contents of a playlist: refused for one that is not the
    /// person's to fill, made and recorded for undo in one transaction with
    /// that check and with whether the queue follows it, carried to the queue
    /// if it does, and pushed to the server. Called on the command lane, so
    /// edits land in the order they were made and in turn with the queue
    /// commands around them.
    fn edit_playlist<T>(
        &self,
        playlist_id: i64,
        change: impl FnOnce(&Database) -> Result<T, KoanError>,
    ) -> Result<T, KoanError> {
        self.edit_playlist_as(playlist_id, false, change)
    }

    /// `edit_playlist`, saying whether the change is a shuffle of its order.
    fn edit_playlist_as<T>(
        &self,
        playlist_id: i64,
        shuffle: bool,
        change: impl FnOnce(&Database) -> Result<T, KoanError>,
    ) -> Result<T, KoanError> {
        let db = self.db()?;
        let mut locked = false;
        let out = self
            .playlist_history
            .edit_as(&db.conn, playlist_id, shuffle, || {
                fillable(&db, playlist_id)?;
                locked = self.locked_to(&db, playlist_id);
                change(&db)
            })?;
        self.follow_playlist(&db, playlist_id, locked);
        self.bump_library();
        koan_core::playlists::push_to_remote(playlist_id);
        Ok(out)
    }

    /// Undo or redo a playlist edit: put it back, follow it from the queue if
    /// the queue is following, and tell everyone as any edit would.
    fn step_playlist(
        self: Arc<Self>,
        playlist_id: i64,
        back: bool,
    ) -> impl Future<Output = Result<(), KoanError>> + Send + 'static {
        offload::sequenced(move || {
            let db = self.db()?;
            let locked = self.locked_to(&db, playlist_id);
            let history = &self.playlist_history;
            let moved = if back {
                history.undo(&db.conn, playlist_id)
            } else {
                history.redo(&db.conn, playlist_id)
            }
            .map_err(db_err)?;
            if moved {
                self.follow_playlist(&db, playlist_id, locked);
                self.bump_library();
                koan_core::playlists::push_to_remote(playlist_id);
            }
            Ok(())
        })
    }

    /// Evaluate smart playlists that are due (one, or every one), and have
    /// the queue follow any it is locked to whose contents moved.
    fn refresh_smart(&self, db: &Database, playlist_id: Option<i64>) {
        let lock = koan_core::playlists::queue_lock(db, &self.state);
        let changed = match playlist_id {
            Some(id) => queries::smart::refresh_if_due(&db.conn, id)
                .map(|moved| if moved { vec![id] } else { Vec::new() }),
            None => queries::smart::refresh_due(&db.conn, queries::LOCAL_USER),
        };
        match changed {
            Ok(changed) if !changed.is_empty() => {
                for id in changed {
                    let locked = lock == Some(koan_core::playlists::QueueLock::Playlist(id));
                    self.follow_playlist(db, id, locked);
                }
                self.bump_library();
            }
            Ok(_) => {}
            Err(e) => log::warn!("smart playlists not refreshed: {e}"),
        }
    }

    /// Whether the queue is still exactly this playlist.
    fn locked_to(&self, db: &Database, playlist_id: i64) -> bool {
        koan_core::playlists::locked_to(db, &self.state, playlist_id)
    }

    /// Make the queue follow a playlist that has just been edited; see
    /// `koan_core::playlists::follow_edit`.
    fn follow_playlist(&self, db: &Database, playlist_id: i64, was_locked: bool) {
        koan_core::playlists::follow_edit(db, &self.state, playlist_id, was_locked, &|cmd| {
            let _ = self.send_local(cmd);
        });
    }

    /// What the server asked of this app over the link. Runs on the link's
    /// thread, which may block: resolving an id the library lacks syncs first,
    /// when `may_sync`.
    fn handle_link(
        &self,
        cmd: koan_core::remote::link::LinkCommand,
        source: koan_core::remote::link::CommandSource,
        pending: Option<koan_core::remote::acks::Pending>,
    ) {
        use koan_core::remote::acks::AckOutcome;
        let applied =
            koan_core::remote::control::apply(cmd, source, &self.tx, &self.state, &|| {
                self.library_changed()
            });
        let outcome = match applied {
            Ok(()) => AckOutcome::Done,
            Err(error) => {
                log::warn!("link: {error}");
                AckOutcome::Failed { error }
            }
        };
        if let Some(pending) = pending {
            pending.finish(outcome);
        }
    }

    /// The queue entry under this device's cursor, and the server's id for
    /// its track.
    fn under_cursor(&self) -> Option<(QueueItemId, Option<String>)> {
        let cursor = self.state.cursor()?;
        let remote = self
            .state
            .get_item(cursor)
            .and_then(|item| item.db_id)
            .and_then(|id| self.remote_ids(&[id]).remove(&id));
        Some((cursor, remote))
    }

    /// Rows arrived by some route the UI did not start; have its pages read
    /// them.
    fn library_changed(&self) {
        queries::library_written();
        koan_core::signal::engine_changed().bump();
    }

    /// Attach favourite state in one pass — one query per listing rather than
    /// one per row. Keyed by track ID because the favourites table stores
    /// whichever path a track happens to have, and a never-cached remote track
    /// only has a URL.
    ///
    /// Each track's credits come in the same pass, two queries for the
    /// listing (`ListCredits::read_rows`).
    fn decorate(&self, db: &Database, rows: Vec<queries::TrackRow>) -> Vec<Track> {
        let favs: HashSet<i64> =
            queries::favourite_track_ids_batch(&db.conn, queries::LOCAL_USER).unwrap_or_default();
        let credits = koan_core::helpers::ListCredits::read_rows(&db.conn, &rows);
        let mut uids = uids(db, queries::UidKind::Track, rows.iter().map(|r| r.id));
        rows.into_iter()
            .map(|r| {
                let (row, favourite) = (credits.track(&r), favs.contains(&r.id));
                let uid = uids.remove(&r.id);
                Track::from_row(r, uid, favourite, row)
            })
            .collect()
    }
}

/// The credited artists `credits_by_id` reads, none where the read fails.
fn credits(
    db: &Database,
    of: queries::batch::CreditsOf,
    ids: &[i64],
) -> HashMap<i64, Vec<(i64, String)>> {
    koan_core::helpers::credits_by_id(&db.conn, of, ids).unwrap_or_else(|e| {
        log::warn!("credited artists unread, credits left unlinked: {e}");
        HashMap::new()
    })
}

/// Albums with their credited artists, one query for the listing.
fn decorate_albums(db: &Database, rows: Vec<queries::AlbumRow>) -> Vec<Album> {
    let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
    let credits = credits(db, queries::batch::CreditsOf::Albums, &ids);
    let mut uids = uids(db, queries::UidKind::Album, ids);
    rows.into_iter()
        .map(|r| {
            let artists = credits.get(&r.id).map_or(&[][..], Vec::as_slice);
            let uid = uids.remove(&r.id);
            Album::from_row(r, uid, artists)
        })
        .collect()
}

/// The tracks `uids` name, in order, and where the one at `start_at` is
/// among them. Refused when that one names no track.
fn resolve_uids(
    db: &Database,
    uids: &[String],
    start_at: usize,
) -> Result<(Vec<i64>, usize), KoanError> {
    let found = queries::ids_for_uids(
        &db.conn,
        queries::UidKind::Track,
        uids.iter().map(String::as_str),
    )
    .map_err(db_err)?;
    if uids
        .get(start_at)
        .is_none_or(|uid| !found.contains_key(uid))
    {
        return Err(KoanError::NotFound {
            message: "that track is no longer in the library".into(),
        });
    }
    let start = uids[..start_at]
        .iter()
        .filter(|uid| found.contains_key(*uid))
        .count();
    Ok((
        uids.iter()
            .filter_map(|uid| found.get(uid).copied())
            .collect(),
        start,
    ))
}

/// Where the track asked for at `start_at` of `asked` sits among `items`,
/// which leave out what the library no longer holds: counted in `asked`, the
/// start would land on a track further on.
fn start_in_found(asked: &[i64], items: &[PlaylistItem], start_at: usize) -> usize {
    let found: HashSet<i64> = items.iter().filter_map(|i| i.db_id).collect();
    asked
        .iter()
        .take(start_at)
        .filter(|id| found.contains(id))
        .count()
}

/// The uids of these rows, none where the read fails.
fn uids(
    db: &Database,
    kind: queries::UidKind,
    ids: impl IntoIterator<Item = i64>,
) -> HashMap<i64, String> {
    queries::uids_for(&db.conn, kind, ids).unwrap_or_else(|e| {
        log::warn!("uids unread: {e}");
        HashMap::new()
    })
}

fn decorate_album(db: &Database, row: Option<queries::AlbumRow>) -> Option<Album> {
    decorate_albums(db, row.into_iter().collect()).pop()
}

type AppearanceChange = (&'static str, Box<dyn FnOnce(&mut Config) + Send>);

/// `[appearance]` changes, saved off the caller's thread (see `offload::Batches`).
static APPEARANCE: offload::Batches<AppearanceChange> = offload::Batches::new(|changes| {
    let keys: Vec<_> = changes.iter().map(|(key, _)| *key).collect();
    let saved = Config::persist(move |cfg| {
        for (_, change) in changes {
            change(cfg);
        }
    });
    if let Err(e) = saved {
        log::warn!("appearance: {} not saved: {e}", keys.join(", "));
    }
});

fn save_appearance(key: &'static str, change: impl FnOnce(&mut Config) + Send + 'static) {
    APPEARANCE.add((key, Box::new(change)));
}

/// Rebuild playlist items for a saved queue.
///
/// Anything still in the library is re-resolved so cache paths and downloads
/// are correct; anything that has since gone keeps the copy stored in the
/// snapshot, so a restore never silently drops tracks.
fn restore_items(db: &Database, saved: &[PersistedQueueItem]) -> Vec<PlaylistItem> {
    // By uid first, which no other track can have taken. Then, for a session
    // saved before uids were, by id: a saved path names the container it was
    // written in, which iOS moves on every update, and a track still
    // downloading when the session was saved has no row with its path at all.
    // The title guards against an id SQLite has since reused for another
    // track.
    let by_uid = queries::uids::ids_for_uids(
        &db.conn,
        queries::uids::UidKind::Track,
        saved.iter().filter_map(|i| i.uid.as_deref()),
    )
    .unwrap_or_default();
    let saved_ids: Vec<i64> = saved.iter().filter_map(|i| i.db_id).collect();
    let titles: HashMap<i64, String> = queries::tracks_by_ids(&db.conn, &saved_ids)
        .unwrap_or_default()
        .into_iter()
        .map(|r| (r.id, r.title))
        .collect();
    let ids: Vec<Option<i64>> = saved
        .iter()
        .map(|item| {
            if let Some(uid) = &item.uid {
                // A uid no row holds is a track forgotten since, or a local
                // one indexed again under another: its file finds the latter.
                // The title guard below cannot tell a reused id from the
                // right one, so it is not tried.
                return by_uid.get(uid).copied().or_else(|| {
                    queries::track_id_by_path(&db.conn, &item.path)
                        .ok()
                        .flatten()
                });
            }
            item.db_id
                .filter(|id| titles.get(id) == Some(&item.title))
                .or_else(|| {
                    queries::track_id_by_path(&db.conn, &item.path)
                        .ok()
                        .flatten()
                })
        })
        .collect();

    let known: Vec<i64> = ids.iter().flatten().copied().collect();
    let rows = queries::tracks_by_ids(&db.conn, &known).unwrap_or_default();
    let mut resolved = koan_core::helpers::playlist_items_for_tracks(db, &rows).into_iter();

    saved
        .iter()
        .zip(ids)
        .map(|(saved_item, id)| match id.and_then(|_| resolved.next()) {
            Some(item) => PlaylistItem {
                played: saved_item.played.unwrap_or(false),
                ..item
            },
            None => {
                let item = saved_item.to_playlist_item();
                PlaylistItem {
                    db_id: None,
                    state: koan_core::player::state::relinked_state(&item.state, false, &item.path),
                    ..item
                }
            }
        })
        .collect()
}

/// A track's cover from disk: the image beside its file or the art embedded
/// in it (see `koan_core::index::folder_art`).
fn local_cover_art(row: &queries::TrackRow) -> Option<CoverArt> {
    let path = row.path.as_ref().or(row.cached_path.as_ref())?;
    let data = koan_core::index::folder_art::cover_art(Path::new(path))?;
    let mime = sniff_mime(&data).to_string();
    Some(CoverArt { data, mime })
}

/// Local art as the size asked for, as a server's thumbnail would be: a
/// sleeve embedded at 3000 pixels is decoded at that size by every client
/// that draws it otherwise, for a tile a tenth as wide. Art already within the
/// size, or that will not decode, is returned as it was found. A scaled copy
/// is a JPEG, so a transparent sleeve loses its alpha; sleeves are opaque in
/// practice.
fn fit_cover(art: CoverArt, size: Option<u32>) -> CoverArt {
    let Some(size) = size.filter(|s| *s > 0) else {
        return art;
    };
    // The header alone says whether there is anything to do.
    let fits = image::ImageReader::new(std::io::Cursor::new(&art.data))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.into_dimensions().ok())
        .is_none_or(|(w, h)| w <= size && h <= size);
    if fits {
        return art;
    }
    // The copy carries no EXIF, so the orientation is applied to its pixels.
    let decoded = image::ImageReader::new(std::io::Cursor::new(&art.data))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.into_decoder().ok())
        .and_then(|mut decoder| {
            use image::ImageDecoder;
            let orientation = decoder
                .orientation()
                .unwrap_or(image::metadata::Orientation::NoTransforms);
            let mut image = image::DynamicImage::from_decoder(decoder).ok()?;
            image.apply_orientation(orientation);
            Some(image)
        });
    let Some(image) = decoded else {
        return art;
    };
    let mut data = Vec::new();
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, 90);
    match image
        .thumbnail(size, size)
        .into_rgb8()
        .write_with_encoder(encoder)
    {
        Ok(()) => CoverArt {
            data,
            mime: "image/jpeg".into(),
        },
        Err(_) => art,
    }
}

fn sniff_mime(data: &[u8]) -> &'static str {
    koan_core::index::folder_art::image_mime(data).unwrap_or("application/octet-stream")
}

fn parse_qid(s: &str) -> Result<QueueItemId, KoanError> {
    Uuid::parse_str(s)
        .map(QueueItemId)
        .map_err(|_| KoanError::BadArgument {
            message: format!("not a queue item id: {s}"),
        })
}

fn parse_qids(ids: &[String]) -> Result<Vec<QueueItemId>, KoanError> {
    ids.iter().map(|s| parse_qid(s)).collect()
}

/// A search term the user typed, or nothing. Whitespace is not a
/// filter, and neither is an empty box.
fn trimmed(search: &Option<String>) -> Option<&str> {
    search.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

/// How many genres the browsers' genre filter offers, most common first.
const GENRES_OFFERED: u32 = 80;

/// Offline, every listing is narrowed to what can play here.
fn offline() -> bool {
    koan_core::remote::offline::active()
}

/// Nothing narrowed but, offline, to what can play here.
fn offline_filter() -> queries::AlbumFilter<'static> {
    queries::AlbumFilter {
        on_device: offline(),
        ..Default::default()
    }
}

/// Refuse an edit to the contents of a playlist that takes none.
fn fillable(db: &Database, playlist_id: i64) -> Result<(), KoanError> {
    match queries::get_playlist(&db.conn, playlist_id).map_err(db_err)? {
        Some(list) if list.readonly => Err(KoanError::BadArgument {
            message: format!(
                "'{}' is read-only: its rules, its file or its server decide what it holds",
                list.name
            ),
        }),
        Some(_) => Ok(()),
        None => Err(KoanError::NotFound {
            message: format!("playlist {playlist_id}"),
        }),
    }
}

fn db_err(e: impl std::fmt::Display) -> KoanError {
    KoanError::Database {
        message: e.to_string(),
    }
}

/// A database failure inside a playlist edit's transaction; see
/// [`playlist_write_err`].
impl From<koan_core::db::connection::DbError> for KoanError {
    fn from(e: koan_core::db::connection::DbError) -> Self {
        playlist_write_err(e)
    }
}

impl From<rusqlite::Error> for KoanError {
    fn from(e: rusqlite::Error) -> Self {
        db_err(e)
    }
}

/// Tracks gone from the library since the caller listed them are something the
/// person can be told about, not a database failure.
fn playlist_write_err(e: koan_core::db::connection::DbError) -> KoanError {
    match e {
        koan_core::db::connection::DbError::MissingTracks(_)
        | koan_core::db::connection::DbError::MissingEntry(_) => KoanError::NotFound {
            message: e.to_string(),
        },
        e => db_err(e),
    }
}

/// A pattern that can't be resolved, a library folder that isn't configured and
/// a file that won't move are all things the user can act on, so they come back
/// as bad arguments rather than as an opaque failure. Only the database going
/// wrong is out of their hands.
fn organize_err(e: koan_core::organize::OrganizeError) -> KoanError {
    use koan_core::organize::OrganizeError as E;
    let message = e.to_string();
    match e {
        E::Db(_) | E::Sqlite(_) => KoanError::Database { message },
        _ => KoanError::BadArgument { message },
    }
}

fn fav_err(e: rusqlite::Error) -> KoanError {
    KoanError::Database {
        message: e.to_string(),
    }
}

fn current_entry(
    state: &koan_core::remote::link::LinkState,
) -> Option<&koan_core::remote::link::LinkQueueEntry> {
    state.queue.iter().find(|e| e.current)
}

fn play_state(state: &koan_core::remote::link::LinkState) -> PlayState {
    if state.playing {
        PlayState::Playing
    } else if state.title.is_some() {
        PlayState::Paused
    } else {
        PlayState::Stopped
    }
}

/// The server and the network, for Settings.
/// Why this device cannot make a share link, or `None` when it can: signed
/// in to a server, which makes them, or sharing its own library, or a server
/// itself with a public address.
fn share_links_unavailable(cfg: &Config) -> Option<String> {
    let can = koan_core::helpers::subsonic_auth(cfg).is_some()
        || serve::serving()
        || cfg.server_url().is_some();
    (!can).then(|| {
        "Share links come from a server: sign in to one, or share this device's library".into()
    })
}

fn connection_info() -> ConnectionInfo {
    use koan_core::remote::{devices, nearby};
    let p = serve::own_profile().or_else(profile::current);
    ConnectionInfo {
        signed_in_to: koan_core::helpers::subsonic_auth(&Config::cached()).map(|a| a.base_url),
        server_kind: p.as_ref().and_then(|p| p.kind.clone()),
        server_version: p.as_ref().and_then(|p| p.version.clone()),
        open_subsonic: p.as_ref().is_some_and(|p| p.open_subsonic),
        extensions: p
            .as_ref()
            .map(|p| {
                p.extensions
                    .iter()
                    .map(|(name, versions)| ServerExtension {
                        name: name.clone(),
                        versions: versions.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        devices: p.as_ref().is_some_and(|p| p.offers(profile::DEVICES)),
        linked: devices::linked(),
        listening_port: nearby::listening_port(),
        local_network_blocked: nearby::local_network_blocked(),
        this_device: devices::local()
            .map(|l| l.identity.name.clone())
            .unwrap_or_default(),
        sharing: p.as_ref().is_some_and(|p| p.offers(profile::SHARES)),
        pairing: p.as_ref().is_some_and(|p| p.offers(profile::PAIR)),
        scrobbling: p.as_ref().is_some_and(|p| p.offers(profile::SCROBBLING)),
        shared_with: devices::shares(),
        share_error: devices::share_error(),
        share_accounts: devices::accounts(),
        offline: koan_core::remote::offline::active(),
        offline_manual: koan_core::remote::offline::manual(),
        out_of_reach: koan_core::remote::offline::out_of_reach(),
        sign_in_refused: koan_core::helpers::sign_in_refused(&Config::cached()),
        standing: koan_core::helpers::server_standing(&Config::cached()).into(),
        share_links_unavailable: share_links_unavailable(&Config::cached()),
        nearby_servers: nearby::servers()
            .into_iter()
            .map(|(url, devices)| NearbyServer { url, devices })
            .collect(),
        command_notice: devices::notice().map(|n| {
            use koan_core::remote::acks::AckOutcome;
            CommandNotice {
                seq: n.seq,
                device: n.device,
                queued: n.outcome == AckOutcome::Queued,
                refused: matches!(n.outcome, AckOutcome::Refused { .. }),
                unreached: n.unreached,
                detail: match n.outcome {
                    AckOutcome::Refused { reason } => reason,
                    AckOutcome::Failed { error } => error,
                    AckOutcome::Done | AckOutcome::Queued => String::new(),
                },
            }
        }),
        connections: koan_core::remote::connections::list()
            .into_iter()
            .map(|c| {
                use koan_core::remote::proof::Peer;
                ConnectedInfo {
                    key: c.key,
                    via_server: c.via == koan_core::remote::connections::Via::Server,
                    inbound: c.inbound,
                    name: c.name,
                    addr: c.addr,
                    own: c.peer == Some(Peer::Own),
                    owner: match c.peer {
                        Some(Peer::Shared(owner)) => Some(owner),
                        _ => None,
                    },
                    since: c.since,
                }
            })
            .collect(),
        held: koan_core::remote::connections::held()
            .into_iter()
            .map(|h| HeldInfo {
                addr: h.addr,
                name: h.name,
            })
            .collect(),
    }
}

/// Who saved the server's play queue, as a person would name it: a kōan
/// device by its name, another client by what it calls itself.
fn saved_by(changed_by: &str) -> String {
    match changed_by.strip_prefix("koan ") {
        Some(id) if koan_core::remote::devices::this_id().as_deref() == Some(id) => {
            "this device".to_owned()
        }
        Some(id) => koan_core::remote::devices::list()
            .into_iter()
            .find(|d| d.id == id)
            .map_or_else(|| "another kōan device".to_owned(), |d| d.name),
        None if changed_by == "koan" => "a kōan device".to_owned(),
        None => changed_by.to_owned(),
    }
}

/// The account client, on a server that lists `extension`. Checked before
/// anything is sent: a koan server older than the extension would answer with
/// nothing this app reads, and a server that is not koan with an error that
/// says nothing about why. `to` names what was wanted, for the message.
fn client_offering(
    extension: &str,
    to: &str,
) -> Result<Arc<koan_core::remote::client::SubsonicClient>, KoanError> {
    // This device's own server is this build, offering what it offers.
    if let Some(own) = serve::loopback_client() {
        return Ok(own);
    }
    let client = account_client()?;
    let found = profile::for_auth(client.auth());
    if found.as_ref().is_some_and(|p| p.offers(extension)) {
        return Ok(client);
    }
    Err(KoanError::BadArgument {
        message: profile::lacking(found.as_ref(), to),
    })
}

/// Where an invite sends the person it is for: while sharing, the address
/// phones reach this device at, not the loopback one it is administered over.
fn invite_base(client: &koan_core::remote::client::SubsonicClient) -> Result<String, KoanError> {
    if serve::loopback_client().is_none() {
        return Ok(client.base_url().to_owned());
    }
    serve::invite_base().ok_or_else(|| KoanError::Refused {
        message: "this Mac has no address on a network to invite a phone to; set a public address"
            .into(),
    })
}

/// The invite a koan server answered with, as a link to the address this
/// client reaches it at.
fn account_invite(
    server: &str,
    made: koan_core::remote::client::KoanInvite,
) -> koan_core::invite::Invite {
    koan_core::invite::Invite::with_token(
        server,
        &made.username,
        &made.token,
        made.password.as_deref(),
    )
    .with_qr_token(made.qr_token.as_deref())
}

fn account_client() -> Result<Arc<koan_core::remote::client::SubsonicClient>, KoanError> {
    if let Some(own) = serve::loopback_client() {
        return Ok(own);
    }
    koan_core::helpers::subsonic_client(&Config::cached()).ok_or_else(|| KoanError::BadArgument {
        message: "no remote server configured".into(),
    })
}

/// A pairing that was turned away or lapsed is an answer; a connection that
/// failed is worth retrying.
fn pair_error(e: koan_core::remote::pair::PairError) -> KoanError {
    use koan_core::remote::pair::PairError;
    match e {
        PairError::Remote(e) => remote_error(e),
        e @ PairError::Unsupported => KoanError::NotFound {
            message: e.to_string(),
        },
        e @ (PairError::Connect(_) | PairError::Closed) => KoanError::Remote {
            message: e.to_string(),
        },
        e => KoanError::BadArgument {
            message: e.to_string(),
        },
    }
}

fn scrobbling_connection(
    s: koan_core::remote::client::KoanScrobbleService,
) -> ScrobblingConnection {
    ScrobblingConnection {
        account: s.account,
        pending: s.pending,
        error: s.error,
    }
}

/// The configuration as the settings window shows it, with the library's
/// counts from `db` where there is one.
fn read_settings(db: Option<&koan_core::db::connection::Database>) -> Settings {
    let cfg = Config::cached();
    let cache_dir = cfg.cache_dir();
    let cache_bytes = koan_core::helpers::cache_bytes();

    Settings {
        library_folders: cfg
            .library
            .folders
            .iter()
            .map(|p| LibraryFolder {
                path: p.to_string_lossy().into_owned(),
                tracks: db
                    .as_ref()
                    .map(|db| koan_core::helpers::tracks_under(db, p))
                    .unwrap_or(0),
            })
            .collect(),

        remote_enabled: cfg.remote.enabled,
        remote_url: cfg.remote.url.clone(),
        remote_username: cfg.remote.username.clone(),
        remote_signed_in: koan_core::helpers::remote_credential(&cfg).is_some(),
        remote_tracks: db
            .as_ref()
            .map(|db| koan_core::helpers::tracks_from_server(db))
            .unwrap_or(0),
        remote_last_sync: db.as_ref().and_then(|db| {
            koan_core::remote::sync::get_last_sync(db, &cfg.remote.url)
                .ok()
                .flatten()
        }),
        download_workers: cfg.remote.download_workers as u32,
        cache_limit: cfg.remote.cache_limit.clone().unwrap_or_default(),
        download_ahead: cfg.remote.download_ahead,
        cache_dir: cache_dir.to_string_lossy().into_owned(),
        cache_bytes,
        auto_sync: cfg.remote.auto_sync,
        auto_sync_interval_mins: cfg.remote.auto_sync_interval_mins,
        play_queue: cfg.remote.play_queue,
        preload_covers: cfg.remote.preload_covers,

        replaygain: match cfg.playback.replaygain {
            config::ReplayGainMode::Off => "off".into(),
            config::ReplayGainMode::Track => "track".into(),
            config::ReplayGainMode::Album => "album".into(),
        },
        pre_amp_db: cfg.playback.pre_amp_db,
        fade_on_pause: cfg.playback.fade_on_pause,
        devices_discoverable: cfg.devices.discoverable,
        devices_addresses: cfg.devices.addresses.clone(),
        devices_refused: cfg.devices.refused.clone(),
        devices_nearby_control: match cfg.devices.nearby_control {
            config::NearbyControl::Full => "full".into(),
            config::NearbyControl::Playback => "playback".into(),
        },
        devices_keep_running: cfg.devices.keep_running,
        devices_menu_bar_title: cfg.devices.menu_bar_title,
        updates_auto: cfg.updates.auto,
        updates_main: cfg
            .updates
            .channel
            .map(|c| c == config::UpdateChannel::Main),
        share_enabled: cfg.share.enabled,
        share_port: cfg.share.port,
        share_invite_to: cfg.share.invite_to.unwrap_or_default().into(),
        server_url: cfg.server_url().unwrap_or_default(),
    }
}

/// `update_settings`' write: every field of `s`, or with `read`, only those
/// `s` changes from it.
fn write_settings(read: Option<&Settings>, s: &Settings) -> Result<(), KoanError> {
    macro_rules! edited {
        ($field:ident) => {
            read.is_none_or(|r| r.$field != s.$field)
        };
    }
    let before = Config::cached();
    let window_before = (
        before.remote.cache_limit.clone(),
        before.remote.download_ahead,
    );
    Config::persist(|cfg| {
        let paths = |s: &Settings| -> Vec<String> {
            s.library_folders.iter().map(|f| f.path.clone()).collect()
        };
        if read.is_none_or(|r| paths(r) != paths(s)) {
            cfg.library.folders = s
                .library_folders
                .iter()
                .map(|f| PathBuf::from(&f.path))
                .collect();
        }
        if edited!(remote_enabled) {
            cfg.remote.enabled = s.remote_enabled;
        }
        if edited!(remote_url) {
            cfg.remote.url = s.remote_url.clone();
        }
        if edited!(remote_username) {
            cfg.remote.username = s.remote_username.clone();
        }
        if edited!(download_workers) {
            cfg.remote.download_workers = s.download_workers.max(1) as usize;
        }
        if edited!(cache_limit) {
            cfg.remote.cache_limit = (!s.cache_limit.is_empty()).then(|| s.cache_limit.clone());
        }
        if edited!(download_ahead) {
            cfg.remote.download_ahead = s.download_ahead;
        }
        if edited!(auto_sync) {
            cfg.remote.auto_sync = s.auto_sync;
        }
        if edited!(auto_sync_interval_mins) {
            cfg.remote.auto_sync_interval_mins = s.auto_sync_interval_mins;
        }
        if edited!(preload_covers) {
            cfg.remote.preload_covers = s.preload_covers;
        }
        if edited!(replaygain) {
            cfg.playback.replaygain = match s.replaygain.as_str() {
                "track" => config::ReplayGainMode::Track,
                "album" => config::ReplayGainMode::Album,
                _ => config::ReplayGainMode::Off,
            };
        }
        if edited!(pre_amp_db) {
            cfg.playback.pre_amp_db = s.pre_amp_db;
        }
        if edited!(fade_on_pause) {
            cfg.playback.fade_on_pause = s.fade_on_pause;
        }
        if edited!(devices_discoverable) {
            cfg.devices.discoverable = s.devices_discoverable;
        }
        if edited!(devices_nearby_control) {
            cfg.devices.nearby_control = match s.devices_nearby_control.as_str() {
                "playback" => config::NearbyControl::Playback,
                _ => config::NearbyControl::Full,
            };
        }
        if edited!(devices_keep_running) {
            cfg.devices.keep_running = s.devices_keep_running;
        }
        if edited!(devices_menu_bar_title) {
            cfg.devices.menu_bar_title = s.devices_menu_bar_title;
        }
        if edited!(updates_auto) {
            cfg.updates.auto = s.updates_auto;
        }
        if edited!(updates_main) {
            cfg.updates.channel = s.updates_main.map(|main| {
                if main {
                    config::UpdateChannel::Main
                } else {
                    config::UpdateChannel::Stable
                }
            });
        }
        if edited!(share_enabled) {
            cfg.share.enabled = s.share_enabled;
        }
        if edited!(share_port) {
            cfg.share.port = s.share_port;
        }
        if edited!(devices_refused) {
            cfg.devices.refused = s.devices_refused.clone();
        }
        if edited!(devices_addresses) {
            cfg.devices.addresses = s
                .devices_addresses
                .iter()
                .map(|a| a.trim().to_string())
                .filter(|a| !a.is_empty())
                .collect();
        }
    })
    .map_err(|e| KoanError::BadArgument {
        message: e.to_string(),
    })?;
    koan_core::remote::nearby::reconfigure();
    let after = Config::cached();
    if after.remote.preload_covers && !before.remote.preload_covers {
        koan_core::remote::covers::resume();
    }
    if (
        after.remote.cache_limit.clone(),
        after.remote.download_ahead,
    ) != window_before
    {
        koan_core::remote::queue::cache_limit_changed();
    }
    Ok(())
}

fn scrobbling_error(e: koan_core::remote::scrobbling::ScrobblingError) -> KoanError {
    use koan_core::remote::scrobbling::ScrobblingError;
    match e {
        ScrobblingError::Remote(e) => remote_error(e),
        e @ ScrobblingError::NotSignedIn => KoanError::BadArgument {
            message: e.to_string(),
        },
    }
}

fn look_again(pool: &koan_core::db::pool::Pool, kind: GatheredKind, id: i64) {
    if let Err(e) = koan_core::gathered::look_again(pool, kind, id) {
        log::warn!("asking again what is gathered: {e}");
    }
}

async fn gathered_mark(kind: GatheredKind, id: i64) -> i64 {
    offload::offload(move || {
        koan_core::gathered::mark(koan_core::db::pool::shared(), kind, id).unwrap_or(0)
    })
    .await
}

async fn gathered_moved(kind: GatheredKind, id: i64, seen: i64, at_most: std::time::Duration) {
    offload::offload(move || {
        let pool = koan_core::db::pool::shared();
        if let Err(e) = koan_core::gathered::wait(pool, kind, id, seen, at_most) {
            log::warn!("waiting for what is gathered: {e}");
            std::thread::sleep(at_most);
        }
    })
    .await
}

fn gathered_error(e: koan_core::gathered::GatheredError) -> KoanError {
    KoanError::Remote {
        message: e.to_string(),
    }
}

fn metamuse_error(e: koan_core::remote::metamuse::SetError) -> KoanError {
    use koan_core::remote::metamuse::SetError;
    match e {
        SetError::Server(e) => remote_error(e),
        e => KoanError::BadArgument {
            message: e.to_string(),
        },
    }
}

/// A server that answered and refused is a bad request; one that did not
/// answer is worth retrying.
fn remote_error(e: SubsonicError) -> KoanError {
    match e {
        SubsonicError::Api { message, .. } => KoanError::BadArgument { message },
        e => KoanError::Remote {
            message: e.to_string(),
        },
    }
}

#[cfg(test)]
mod hand_off_tests {
    use super::*;

    fn handed(answer: Option<koan_core::remote::acks::AckOutcome>, is_arrival: bool) -> HandedOff {
        let (then, rx) = outcome_channel();
        then(answer);
        HandedOff {
            left_out: 0,
            to: Some("phone".into()),
            track: None,
            before: None,
            cursor_before: None,
            answer: Some(rx),
            answer_is_arrival: is_arrival,
            was_playing: true,
        }
    }

    /// The Play's own answer says how a hand-off went: there, waiting for a
    /// device asleep, or refused, when the music plays on here.
    #[test]
    fn a_hand_off_goes_by_the_plays_answer() {
        use koan_core::remote::acks::AckOutcome;
        let resumed = std::cell::Cell::new(0);
        let resume = || resumed.set(resumed.get() + 1);

        let there = handed(Some(AckOutcome::Done), true).result(|| None, resume);
        assert!(there.started && !there.queued && there.error.is_none());

        let asleep = handed(Some(AckOutcome::Queued), true).result(|| None, resume);
        assert!(!asleep.started && asleep.queued);
        assert_eq!(resumed.get(), 0, "paused, for the device to take on waking");

        let refused = handed(
            Some(AckOutcome::Refused {
                reason: "not allowed".into(),
            }),
            true,
        )
        .result(|| None, resume);
        assert_eq!(refused.error.as_deref(), Some("not allowed"));
        assert_eq!(resumed.get(), 1, "plays on here");

        // A device that sent it on said only that it did: not that it arrived.
        let sent_on = handed(Some(AckOutcome::Done), false).result(|| None, resume);
        assert!(!sent_on.started);
    }

    /// "Move here" after this device handed the music on: its own queue is
    /// still there, cursor on the track it would be sent back. That is not
    /// the music arriving; a new entry for the track is.
    #[test]
    fn music_moved_here_arrives_only_in_a_new_entry() {
        let kept = QueueItemId(uuid::Uuid::now_v7());
        let arrived = QueueItemId(uuid::Uuid::now_v7());
        let t = Some("t".to_string());
        assert!(!arrived_here(Some(kept), Some((kept, t.clone())), "t"));
        assert!(!arrived_here(Some(kept), None, "t"));
        assert!(!arrived_here(
            Some(kept),
            Some((arrived, Some("u".into()))),
            "t"
        ));
        assert!(arrived_here(Some(kept), Some((arrived, t.clone())), "t"));
        assert!(arrived_here(None, Some((arrived, t)), "t"));
    }
}

#[cfg(test)]
mod cover_tests {
    use super::*;

    /// What the apps' cover cache is handed for a record whose art is only a
    /// `folder.png` beside its files.
    #[test]
    fn the_apps_get_the_image_beside_a_track() {
        let dir = tempfile::tempdir().unwrap();
        let album = dir.path().join("Album").join("CD1");
        std::fs::create_dir_all(&album).unwrap();
        let track = album.join("01.flac");
        std::fs::write(&track, b"no tags").unwrap();
        let png = b"\x89PNG\r\n\x1a\nimage".to_vec();
        std::fs::write(dir.path().join("Album").join("Folder.png"), &png).unwrap();

        let db = Database::open(&dir.path().join("koan.db")).unwrap();
        let id = super::restore_tests::track(&db, "One", &track);
        let row = queries::get_track_row(&db.conn, id).unwrap().unwrap();

        let art = local_cover_art(&row).expect("the folder image");
        assert_eq!(art.data, png);
        assert_eq!(art.mime, "image/png");
    }

    fn png(side: u32) -> CoverArt {
        let mut data = Vec::new();
        image::RgbImage::new(side, side)
            .write_to(
                &mut std::io::Cursor::new(&mut data),
                image::ImageFormat::Png,
            )
            .unwrap();
        CoverArt {
            data,
            mime: "image/png".into(),
        }
    }

    #[test]
    fn local_art_larger_than_asked_is_scaled_and_smaller_is_untouched() {
        let big = fit_cover(png(1200), Some(1000));
        assert_eq!(big.mime, "image/jpeg");
        let scaled = image::load_from_memory(&big.data).unwrap();
        assert_eq!((scaled.width(), scaled.height()), (1000, 1000));

        let small = png(400);
        assert_eq!(fit_cover(small.clone(), Some(1000)).data, small.data);
        assert_eq!(fit_cover(png(1200), None).mime, "image/png");
        let junk = CoverArt {
            data: b"not an image".to_vec(),
            mime: "application/octet-stream".into(),
        };
        assert_eq!(fit_cover(junk, Some(10)).data, b"not an image");
    }

    /// A phone's photo stores its pixels sideways and says so in EXIF; the
    /// scaled copy carries no EXIF, so it is turned upright first.
    #[test]
    fn a_scaled_copy_is_upright() {
        use image::ImageEncoder;
        // Big-endian TIFF header, one IFD entry: Orientation (0x0112) = 6,
        // a quarter turn clockwise.
        let exif = vec![
            b'M', b'M', 0, 42, 0, 0, 0, 8, 0, 1, 0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0, 0, 0, 0,
            0,
        ];
        let mut data = Vec::new();
        let mut encoder = image::codecs::png::PngEncoder::new(&mut data);
        encoder.set_exif_metadata(exif).unwrap();
        let wide = image::RgbImage::new(1200, 600);
        encoder
            .write_image(&wide, 1200, 600, image::ExtendedColorType::Rgb8)
            .unwrap();
        let art = CoverArt {
            data,
            mime: "image/png".into(),
        };
        let scaled = image::load_from_memory(&fit_cover(art, Some(1000)).data).unwrap();
        assert_eq!((scaled.width(), scaled.height()), (500, 1000));
    }
}

#[cfg(test)]
mod restore_tests {
    use super::*;

    pub(super) fn track(db: &Database, title: &str, path: &Path) -> i64 {
        let meta = queries::TrackMeta {
            title: title.into(),
            artist: "Artist".into(),
            album_artist: Some("Artist".into()),
            album: "Album".into(),
            date: Some("2024".into()),
            disc: Some(1),
            disc_total: None,
            track_number: Some(1),
            genre: None,
            label: None,
            release_types: None,
            original_date: None,
            duration_ms: Some(240_000),
            codec: Some("FLAC".into()),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            channels: Some(2),
            bitrate: None,
            size_bytes: None,
            mtime: None,
            path: Some(path.to_string_lossy().into_owned()),
            server_path: None,
            source: "local".into(),
            remote_id: None,
            album_remote_id: None,
            artist_remote_id: None,
            mbid: None,
            album_mbid: None,
            remote_url: None,
            album_added_at: None,
            credits: Default::default(),
        };
        queries::upsert_track(&db.conn, &meta).unwrap()
    }

    fn saved(title: &str, path: &str, db_id: Option<i64>) -> PersistedQueueItem {
        PersistedQueueItem {
            path: path.into(),
            title: title.into(),
            artist: "Artist".into(),
            album_artist: "Artist".into(),
            album: "Album".into(),
            year: None,
            codec: None,
            track_number: None,
            disc: None,
            duration_ms: None,
            db_id,
            uid: None,
            played: None,
        }
    }

    #[test]
    fn a_play_by_uid_starts_on_the_track_tapped_and_skips_the_gone() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("koan.db")).unwrap();
        let ids: Vec<i64> = ["One", "Two", "Three"]
            .iter()
            .map(|t| track(&db, t, &dir.path().join(format!("{t}.flac"))))
            .collect();
        let held = queries::uids_for(&db.conn, queries::UidKind::Track, ids.clone()).unwrap();
        let gone = "019a0000-0000-7000-8000-000000000000".to_string();
        let uids = vec![held[&ids[0]].clone(), gone.clone(), held[&ids[2]].clone()];

        // Counted in what was asked, the start would land past Three.
        let (found, start) = resolve_uids(&db, &uids, 2).unwrap();
        assert_eq!(found, vec![ids[0], ids[2]]);
        assert_eq!(found[start], ids[2]);

        assert!(matches!(
            resolve_uids(&db, &uids, 1),
            Err(KoanError::NotFound { .. })
        ));
    }

    #[test]
    fn a_session_is_saved_once_read_or_once_the_queue_is_the_persons() {
        // Before the restore, an untouched queue would replace the saved one.
        assert!(!SessionGate::Unread { baseline: 4 }.allows(4));
        // A queue built since (the restore failed, or never ran) is saved.
        assert!(SessionGate::Unread { baseline: 4 }.allows(5));
        // Half applied: never written.
        assert!(!SessionGate::Restoring.allows(9));
        assert!(SessionGate::Read.allows(4));
    }

    #[test]
    fn a_failed_restore_after_a_play_mode_does_not_save_the_empty_queue() {
        use koan_core::player::state::PlayMode;
        let state = SharedPlayerState::new();
        // The restore sent the saved mode, then failed to read the queue.
        // The player applying the mode moves the content version; the gate
        // is settled after it has.
        state.set_play_mode(PlayMode {
            shuffle: true,
            ..PlayMode::default()
        });
        let gate = SessionGate::settled(false, state.content_version());
        assert!(
            !gate.allows(state.content_version()),
            "an untouched queue is not written over the saved one"
        );
        state.add_items(Vec::new());
        assert!(
            gate.allows(state.content_version()),
            "a queue the person changed is"
        );
    }

    #[test]
    fn a_saved_queue_restores_by_id_when_its_paths_have_moved() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("koan.db")).unwrap();
        let file = dir.path().join("song.flac");
        std::fs::write(&file, b"audio").unwrap();
        let id = track(&db, "Song", &file);

        let stale = "/var/mobile/Containers/Data/Application/OLD/Library/Caches/koan/a.flac";
        let items = restore_items(
            &db,
            &[
                saved("Song", stale, Some(id)),
                // An id SQLite has since given to another track.
                saved("Other", stale, Some(id)),
                saved("Gone", stale, Some(id + 1000)),
            ],
        );

        assert_eq!(items.len(), 3, "one item per saved entry, in order");
        assert_eq!(items[0].path, file, "found by id, path re-resolved");
        assert_eq!(items[0].db_id, Some(id));
        assert_eq!(
            items[1].path,
            PathBuf::from(stale),
            "title mismatch: kept as saved"
        );
        assert_eq!(
            items[2].path,
            PathBuf::from(stale),
            "unknown id: kept as saved"
        );
        assert_eq!(items[2].db_id, None, "and linked to no track");
    }

    #[test]
    fn a_saved_queue_restores_by_uid_whatever_its_row_id_now_names() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("koan.db")).unwrap();
        let (a, b) = (dir.path().join("a.flac"), dir.path().join("b.flac"));
        std::fs::write(&a, b"audio").unwrap();
        std::fs::write(&b, b"audio").unwrap();
        // Two tracks of one title: the title guard cannot tell them apart.
        let first = track(&db, "Intro", &a);
        let second = track(&db, "Intro", &b);
        let uid_of =
            |id| queries::uids_for(&db.conn, queries::UidKind::Track, [id]).unwrap()[&id].clone();

        let mut item = saved("Intro", "/gone/b.flac", Some(first));
        item.uid = Some(uid_of(second));
        let mut forgotten = saved("Intro", "/gone/c.flac", Some(first));
        forgotten.uid = Some("01900000-0000-7000-8000-000000000000".into());
        let items = restore_items(&db, &[item, forgotten]);

        assert_eq!(
            items[0].db_id,
            Some(second),
            "the uid's track, not the row id's"
        );
        assert_eq!(items[0].path, b);
        assert_eq!(items[1].db_id, None, "a uid no row holds is unlinked");
        assert_eq!(items[1].title, "Intro", "and plays from what was saved");
        assert!(
            matches!(
                items[1].state,
                koan_core::player::state::ItemState::Failed(_)
            ),
            "its file gone too, it fails rather than waiting on nothing"
        );
    }

    #[test]
    fn a_saved_item_whose_uid_is_gone_is_found_by_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("koan.db")).unwrap();
        let file = dir.path().join("song.flac");
        std::fs::write(&file, b"audio").unwrap();
        // Indexed again since the session was saved, under a new uid.
        let id = track(&db, "Song", &file);
        let mut item = saved("Song", &file.to_string_lossy(), Some(id + 50));
        item.uid = Some("01900000-0000-7000-8000-00000000abcd".into());

        let items = restore_items(&db, &[item]);
        assert_eq!(items[0].db_id, Some(id));
    }
}

fn dsp_error(e: koan_core::audio::dsp::import::ImportError) -> KoanError {
    use koan_core::audio::dsp::import::ImportError;
    match e {
        ImportError::NeedsRate(_) => KoanError::NeedsSampleRate {
            message: e.to_string(),
        },
        ImportError::Failed(message) => KoanError::BadArgument { message },
    }
}

/// A shelf's summary, `sizes` deep: what `shelf_summary` and
/// `shelf_summary_sized` share. The three kinds are read at once, each on a
/// pooled connection of its own, so the answer takes as long as the slowest
/// of them rather than all three.
async fn shelf_summary_of(
    engine: Arc<KoanEngine>,
    shelf: ShelfKind,
    sizes: koan_core::shelves::Sizes,
) -> Result<ShelfSummary, KoanError> {
    use koan_core::shelves::{self, Shelf};
    fn of(kind: &ShelfKind) -> Shelf<'_> {
        match kind {
            ShelfKind::Favourites => Shelf::Favourites,
            ShelfKind::Recent => Shelf::Recent,
            ShelfKind::Search { query } => Shelf::Search(query),
            ShelfKind::Downloaded => Shelf::Downloaded,
            ShelfKind::Saved => Shelf::Saved,
        }
    }
    let (user, now, here) = (queries::LOCAL_USER, shelves::now(), offline());
    let artists = offload::offload({
        let (engine, shelf) = (engine.clone(), shelf.clone());
        move || {
            let db = engine.db()?;
            let s = shelves::artists_of(&db.conn, of(&shelf), user, now, here, sizes.artists)
                .map_err(db_err)?;
            Ok::<_, KoanError>((
                s.preview.into_iter().map(Artist::from).collect::<Vec<_>>(),
                s.total,
            ))
        }
    });
    let albums = offload::offload({
        let (engine, shelf) = (engine.clone(), shelf.clone());
        move || {
            let db = engine.db()?;
            let s = shelves::albums_of(&db.conn, of(&shelf), user, now, here, sizes.albums)
                .map_err(db_err)?;
            Ok::<_, KoanError>((decorate_albums(&db, s.preview), s.total))
        }
    });
    let tracks = offload::offload(move || {
        let db = engine.db()?;
        let s = shelves::tracks_of(&db.conn, of(&shelf), user, now, here, sizes.tracks)
            .map_err(db_err)?;
        Ok::<_, KoanError>((engine.decorate(&db, s.preview), s.total))
    });
    let (artists, albums, tracks) = tokio::join!(artists, albums, tracks);
    let ((artists, artist_total), (albums, album_total), (tracks, track_total)) =
        (artists?, albums?, tracks?);
    Ok(ShelfSummary {
        artists,
        artist_total,
        albums,
        album_total,
        tracks,
        track_total,
    })
}

#[cfg(test)]
mod move_tests {
    use super::*;

    fn device(id: &str, same_library: bool, state: PlayState) -> DeviceInfo {
        DeviceInfo {
            id: id.into(),
            name: id.into(),
            platform: "macos".into(),
            account: true,
            owner: None,
            nearby: false,
            awake: true,
            asleep: false,
            wakeable: false,
            tv_paired: false,
            tv_pairable: false,
            last_seen: None,
            waking: None,
            wake_failed: None,
            same_library,
            state,
            title: None,
            artist: None,
            artist_credit: Vec::new(),
            album: None,
            track_id: None,
            album_id: None,
            position_ms: 0,
            duration_ms: 0,
            problem: None,
        }
    }

    #[test]
    fn music_moves_only_where_it_can_play() {
        let tv = device("tv", true, PlayState::Stopped);
        let phone = device("phone", true, PlayState::Playing);
        let stranger = device("stranger", false, PlayState::Playing);
        // From here: needs a queue, and a device on the same library.
        let id = |d: &DeviceInfo| Some(d.id.clone());
        assert!(can_move_music(Some(tv.clone()), None, None, true));
        assert!(!can_move_music(Some(tv.clone()), None, None, false));
        assert!(!can_move_music(Some(stranger.clone()), None, None, true));
        // Nowhere to move to while this device is in view.
        assert!(!can_move_music(None, None, None, true));
        // From a device controlled: it must have music and share the library.
        assert!(can_move_music(None, id(&phone), Some(phone.clone()), false));
        assert!(can_move_music(
            Some(tv.clone()),
            id(&phone),
            Some(phone.clone()),
            false
        ));
        assert!(!can_move_music(None, id(&tv), Some(tv.clone()), true));
        assert!(!can_move_music(None, id(&stranger), Some(stranger), true));
        assert!(!can_move_music(
            Some(phone.clone()),
            id(&phone),
            Some(phone.clone()),
            true
        ));
        let mut away = tv.clone();
        away.problem = Some("out of reach".into());
        assert!(!can_move_music(
            Some(away),
            id(&phone),
            Some(phone.clone()),
            true
        ));
        // A device controlled but not listed just now is not this one in
        // view: nothing moves from it, and its queue here is not the music.
        assert!(!can_move_music(None, id(&phone), None, true));
        assert!(!can_move_music(Some(tv), id(&phone), None, true));
    }
}

#[cfg(test)]
mod clock_stream_tests {
    use std::sync::Arc;
    use std::sync::mpsc;
    use std::time::Duration;

    use super::ClockStream;
    use crate::state::{EngineState, StateSlice};

    fn clock(state: &Arc<EngineState>) -> ClockStream {
        ClockStream {
            state: Arc::downgrade(state),
            moves: tokio::sync::Mutex::new(state.anchor_moves()),
        }
    }

    fn playhead(state: &EngineState, position_ms: u64, playing: bool) {
        state.publish(StateSlice::Playhead {
            position_ms,
            seekable_ms: 0,
            playing,
            seek: Some(0),
        });
    }

    /// The clients' executors (GPUI's, Swift's) poll the stream with no Tokio
    /// reactor running, so it must wait without one: polled here by a plain
    /// executor, on a thread of its own, against a deadline.
    fn next_within(stream: Arc<ClockStream>, limit: Duration) -> Option<u64> {
        let (sent, got) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = sent.send(futures_lite::future::block_on(stream.next()));
        });
        got.recv_timeout(limit)
            .expect("the clock answers without Tokio")
    }

    #[test]
    fn the_clock_ticks_and_follows_a_new_anchor_outside_tokio() {
        let state = EngineState::new();
        playhead(&state, 1_700, true);
        let stream = Arc::new(clock(&state));

        let ms = next_within(stream.clone(), Duration::from_secs(2)).unwrap();
        // A slow runner wakes late; only the tick being the next whole
        // second, not one later, is the rule.
        assert!((1_990..2_900).contains(&ms), "the next whole second: {ms}");

        let pauser = state.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            playhead(&pauser, 42_000, false);
        });
        // Playing from 2 s, the next tick is a second off; the pause comes
        // first and is answered at once.
        let ms = next_within(stream.clone(), Duration::from_millis(800)).unwrap();
        assert_eq!(ms, 42_000);

        drop(state);
        assert_eq!(
            next_within(stream, Duration::from_secs(1)),
            None,
            "the engine gone"
        );
    }
}

#[cfg(test)]
mod clock_end_tests {
    use std::sync::Arc;
    use std::sync::mpsc;
    use std::time::Duration;

    use super::ClockStream;
    use crate::state::{EngineState, StateSlice};
    use crate::types::{NowPlaying, PlayState, RepeatMode};

    fn clock(state: &Arc<EngineState>) -> Arc<ClockStream> {
        Arc::new(ClockStream {
            state: Arc::downgrade(state),
            moves: tokio::sync::Mutex::new(state.anchor_moves()),
        })
    }

    fn playing(state: &EngineState, duration_ms: u64) {
        state.publish(StateSlice::Playback {
            now_playing: NowPlaying {
                state: PlayState::Playing,
                waiting: false,
                position_ms: 0,
                duration_ms,
                queue_item_id: None,
                entry: None,
                format: None,
                playlist_version: 0,
                shuffle: false,
                repeat_mode: RepeatMode::Off,
                undo_shuffles: 0,
                queue_shufflable: false,
                sleep: None,
                sleep_fading: false,
                start_failure: None,
                output_wait: None,
            },
        });
    }

    fn playhead(state: &EngineState, position_ms: u64, playing: bool) {
        state.publish(StateSlice::Playhead {
            position_ms,
            seekable_ms: 0,
            playing,
            seek: Some(0),
        });
    }

    /// The clock's next reading within `limit`, polled outside Tokio; `None`
    /// when it gave none in time.
    fn next_within(stream: Arc<ClockStream>, limit: Duration) -> Option<Option<u64>> {
        let (sent, got) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = sent.send(futures_lite::future::block_on(stream.next()));
        });
        got.recv_timeout(limit).ok()
    }

    #[test]
    fn the_clock_stops_at_the_end_of_the_track() {
        let state = EngineState::new();
        playing(&state, 1_500);
        playhead(&state, 1_200, true);
        let stream = clock(&state);
        let last = next_within(stream.clone(), Duration::from_secs(2)).flatten();
        assert!(last.is_some_and(|ms| ms >= 1_990), "{last:?}");
        // Reckoned past the end: nothing more until the next anchor.
        let waiting = stream.clone();
        let (sent, got) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = sent.send(futures_lite::future::block_on(waiting.next()));
        });
        assert!(
            got.recv_timeout(Duration::from_millis(1_300)).is_err(),
            "no tick past the end"
        );
        playing(&state, 200_000);
        playhead(&state, 0, true);
        let next = got
            .recv_timeout(Duration::from_secs(1))
            .expect("the next track's anchor");
        assert!(next.is_some_and(|ms| ms < 100), "{next:?}");
    }

    /// Past the end, a seek back into the track starts the clock again: the
    /// new place at once, then its whole seconds. Readings are bounded by a
    /// second either way, since a loaded runner sleeps and schedules late.
    #[test]
    fn a_seek_back_past_the_end_starts_the_clock_again() {
        let state = EngineState::new();
        playing(&state, 1_500);
        playhead(&state, 1_600, true);
        let stream = clock(&state);
        let waiting = stream.clone();
        let (sent, got) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = sent.send(futures_lite::future::block_on(waiting.next()));
        });
        assert!(
            got.recv_timeout(Duration::from_millis(300)).is_err(),
            "past the end: waiting"
        );
        playhead(&state, 300, true);
        let seek = got
            .recv_timeout(Duration::from_secs(10))
            .expect("the seek's anchor");
        assert!(
            seek.is_some_and(|ms| (300..1_000).contains(&ms)),
            "{seek:?}"
        );
        let tick = next_within(stream, Duration::from_secs(10)).flatten();
        assert!(
            tick.is_some_and(|ms| (990..2_000).contains(&ms)),
            "{tick:?}"
        );
    }

    /// Paused, the clock waits; resumed, it answers at once and counts on.
    #[test]
    fn a_resume_starts_the_clock_again() {
        let state = EngineState::new();
        playing(&state, 200_000);
        playhead(&state, 4_200, false);
        let stream = clock(&state);
        let waiting = stream.clone();
        let (sent, got) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = sent.send(futures_lite::future::block_on(waiting.next()));
        });
        assert!(
            got.recv_timeout(Duration::from_millis(1_200)).is_err(),
            "paused: no tick"
        );
        playhead(&state, 4_200, true);
        let resumed = got
            .recv_timeout(Duration::from_secs(10))
            .expect("the resume's anchor");
        assert!(
            resumed.is_some_and(|ms| (4_200..5_000).contains(&ms)),
            "{resumed:?}"
        );
        let tick = next_within(stream, Duration::from_secs(10)).flatten();
        assert!(
            tick.is_some_and(|ms| (4_990..6_000).contains(&ms)),
            "{tick:?}"
        );
    }
}

#[cfg(test)]
mod settings_tests {
    use super::*;

    /// A write with the settings it was read from writes only what it
    /// changed: a field another writer moved since the read (a sign-in
    /// setting the server's address) stays as that writer left it. Without
    /// the read, every field is written.
    #[test]
    fn a_write_since_a_read_keeps_what_others_wrote() {
        let _one = config::SWITCHING.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        config::set_config_dir(dir.path());
        Config::persist(|cfg| cfg.remote.url = "https://old.example".into()).unwrap();

        let read = read_settings(None);
        assert_eq!(read.remote_url, "https://old.example");
        // Another writer, after the read.
        Config::persist(|cfg| cfg.remote.url = "https://new.example".into()).unwrap();
        let mut edited = read.clone();
        edited.fade_on_pause = !read.fade_on_pause;

        write_settings(Some(&read), &edited).unwrap();
        let now = Config::cached();
        assert_eq!(now.remote.url, "https://new.example");
        assert_eq!(now.playback.fade_on_pause, edited.fade_on_pause);

        write_settings(None, &edited).unwrap();
        assert_eq!(Config::cached().remote.url, "https://old.example");
    }
}
