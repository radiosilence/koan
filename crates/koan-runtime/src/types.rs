//! Plain-data mirrors of koan-core types, shaped for the FFI boundary.
//!
//! uniffi needs owned records with concrete field types — no lifetimes, no
//! `PathBuf`, no `Arc`. These conversions are the only place that translation
//! happens; everything above and below speaks its own native vocabulary.

use koan_core::db::queries::{self, AlbumRow, ArtistRow, LibraryStats, Place, TrackRow};
use koan_core::helpers;
use koan_core::player::state::{
    LoadState, PlaybackState, PlaylistItem, QueueEntry, QueueEntryStatus, TrackInfo,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayState {
    Stopped,
    Playing,
    Paused,
}

impl From<PlaybackState> for PlayState {
    fn from(s: PlaybackState) -> Self {
        match s {
            PlaybackState::Stopped => Self::Stopped,
            PlaybackState::Playing => Self::Playing,
            PlaybackState::Paused => Self::Paused,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryStatus {
    Queued,
    Playing,
    Played,
    Downloading,
    PriorityPending,
    Failed,
}

impl From<QueueEntryStatus> for EntryStatus {
    fn from(s: QueueEntryStatus) -> Self {
        match s {
            QueueEntryStatus::Queued => Self::Queued,
            QueueEntryStatus::Playing => Self::Playing,
            QueueEntryStatus::Played => Self::Played,
            QueueEntryStatus::Downloading => Self::Downloading,
            QueueEntryStatus::PriorityPending => Self::PriorityPending,
            QueueEntryStatus::Failed => Self::Failed,
        }
    }
}

/// This device and the account's play queue on the server.
#[derive(Debug, Clone, PartialEq)]
pub struct ServerQueue {
    /// This device keeps its queue there.
    pub on: bool,
    /// How many tracks the server holds; 0 when it has none.
    pub saved_tracks: u32,
    /// Who saved it, as a person would name them.
    pub saved_by: String,
}

#[derive(Debug, Clone)]
pub struct Artist {
    pub id: i64,
    pub name: String,
    pub sort_name: Option<String>,
    pub album_count: i64,
    pub track_count: i64,
}

impl From<ArtistRow> for Artist {
    fn from(r: ArtistRow) -> Self {
        Self {
            id: r.id,
            name: r.name,
            album_count: r.album_count,
            track_count: r.track_count,
            sort_name: r.sort_name,
        }
    }
}

/// One stretch of an artist credit: a credited artist's name, linked to that
/// artist, or the plain text joining two names. A credit's parts, in order,
/// read as the credit does, or as its artists joined by commas where a name
/// could not be found in it. See `koan_core::helpers::credit_parts`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CreditPart {
    pub text: String,
    pub artist_id: Option<i64>,
}

impl From<helpers::CreditPart> for CreditPart {
    fn from(p: helpers::CreditPart) -> Self {
        Self {
            text: p.text,
            artist_id: p.artist_id,
        }
    }
}

impl PartialEq<helpers::CreditPart> for CreditPart {
    fn eq(&self, other: &helpers::CreditPart) -> bool {
        let helpers::CreditPart { text, artist_id } = other;
        self.text == *text && self.artist_id == *artist_id
    }
}

/// A row's credits as a `QueueItem` carries them.
#[derive(Clone)]
pub(crate) struct Credits {
    pub artist: Vec<CreditPart>,
    pub album_artist: Vec<CreditPart>,
    pub differ: bool,
}

impl From<helpers::RowCredits> for Credits {
    fn from(c: helpers::RowCredits) -> Self {
        Self {
            differ: c.differ(),
            artist: c.artist.into_iter().map(Into::into).collect(),
            album_artist: c.album_artist.into_iter().map(Into::into).collect(),
        }
    }
}

/// A row's place among the records of a list. See
/// `koan_core::helpers::RunRole`: a heading goes above each `Opens` row,
/// drawn from that row's record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RunRole {
    Alone,
    Single,
    Opens,
    Continues,
}

impl From<helpers::RunRole> for RunRole {
    fn from(r: helpers::RunRole) -> Self {
        match r {
            helpers::RunRole::Alone => Self::Alone,
            helpers::RunRole::Single => Self::Single,
            helpers::RunRole::Opens => Self::Opens,
            helpers::RunRole::Continues => Self::Continues,
        }
    }
}

pub(crate) fn credit_parts(
    credit: &str,
    filed: Option<i64>,
    artists: &[(i64, String)],
) -> Vec<CreditPart> {
    helpers::credit_parts(credit, filed, artists)
        .into_iter()
        .map(Into::into)
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct Album {
    pub id: i64,
    /// What names the record on every device and across a sync: a row id
    /// can come back as another record once this one is deleted.
    pub uid: Option<String>,
    pub title: String,
    pub artist_id: i64,
    pub artist_name: String,
    /// `artist_name` with each artist it credits linked.
    pub artist_credit: Vec<CreditPart>,
    pub year: Option<i32>,
    pub codec: Option<String>,
    pub label: Option<String>,
    pub total_discs: Option<i32>,
    pub total_tracks: Option<i32>,
    /// When it entered the library. Sortable text — the server's ISO `created`
    /// for remote albums, SQLite's `datetime('now')` for locally scanned ones.
    pub added_at: Option<String>,
    /// How much of it is here (`AlbumRow::on_device`): set for every record
    /// on a server; one only in the library is all here.
    pub on_device: Option<AlbumOnDevice>,
    /// What kind of release it is, as its tile shows it (`EP`, `Live`).
    /// Absent for an album, and where nobody tagged the type.
    pub release_badge: Option<String>,
    /// The heading it sits under on its artist's page.
    pub release_section: ReleaseSection,
}

/// The sections of an artist's page, in page order. Titled by
/// `release_section_title`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReleaseSection {
    Albums,
    SinglesAndEps,
    Mixes,
    SpokenWord,
    Compilations,
}

impl From<helpers::ReleaseSection> for ReleaseSection {
    fn from(s: helpers::ReleaseSection) -> Self {
        match s {
            helpers::ReleaseSection::Albums => Self::Albums,
            helpers::ReleaseSection::SinglesAndEps => Self::SinglesAndEps,
            helpers::ReleaseSection::Mixes => Self::Mixes,
            helpers::ReleaseSection::SpokenWord => Self::SpokenWord,
            helpers::ReleaseSection::Compilations => Self::Compilations,
        }
    }
}

impl From<ReleaseSection> for helpers::ReleaseSection {
    fn from(s: ReleaseSection) -> Self {
        match s {
            ReleaseSection::Albums => Self::Albums,
            ReleaseSection::SinglesAndEps => Self::SinglesAndEps,
            ReleaseSection::Mixes => Self::Mixes,
            ReleaseSection::SpokenWord => Self::SpokenWord,
            ReleaseSection::Compilations => Self::Compilations,
        }
    }
}

/// Of a record's tracks, how many can play here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AlbumOnDevice {
    pub have: u32,
    pub total: u32,
}

impl Album {
    /// The row, with the artists `credits_by_id` read for it.
    pub(crate) fn from_row(r: AlbumRow, uid: Option<String>, artists: &[(i64, String)]) -> Self {
        let year = r.date.as_deref().and_then(year_of);
        Self {
            id: r.id,
            uid,
            title: r.title,
            artist_id: r.artist_id,
            artist_credit: helpers::record_credit(&r.artist_name, Some(r.artist_id), artists)
                .into_iter()
                .map(Into::into)
                .collect(),
            artist_name: r.artist_name,
            year,
            codec: r.codec,
            label: r.label,
            total_discs: r.total_discs,
            total_tracks: r.total_tracks,
            added_at: r.added_at,
            on_device: r.on_device.map(|d| AlbumOnDevice {
                have: d.have,
                total: d.total,
            }),
            release_badge: helpers::release_badge(r.release_types.as_deref()),
            release_section: helpers::ReleaseSection::of(r.release_types.as_deref()).into(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Track {
    pub id: i64,
    /// What names the track across a sync, and what a play from a page
    /// sends: a row id can come back as another track once this one is
    /// deleted.
    pub uid: Option<String>,
    pub title: String,
    pub artist_name: String,
    /// `artist_name` with each artist it credits linked.
    pub artist_credit: Vec<CreditPart>,
    pub album_artist_name: String,
    /// The record's artist, and its credit with each artist it names linked:
    /// what a heading or page over the record draws.
    pub album_artist_id: Option<i64>,
    pub album_artist_credit: Vec<CreditPart>,
    /// The track's credit reads differently from its record's: under the
    /// record's heading or on its page, a row names its artists only when this
    /// is set. See `koan_core::helpers::RowCredits::differ`.
    pub credit_differs: bool,
    pub album_title: String,
    pub album_id: Option<i64>,
    pub artist_id: Option<i64>,
    pub disc: Option<i32>,
    pub track_number: Option<i32>,
    pub duration_ms: Option<i64>,
    pub codec: Option<String>,
    pub sample_rate: Option<i32>,
    pub bit_depth: Option<i32>,
    pub channels: Option<i32>,
    pub bitrate: Option<i32>,
    pub genre: Option<String>,
    /// `"local"` or `"remote"` — remote tracks download on demand.
    pub source: String,
    /// The server knows about this track. Independent of `on_disk`: a record
    /// held both locally and on the server is one row that is both, and a UI
    /// that treats source as a single value cannot say so.
    pub on_server: bool,
    /// The bytes are on this machine — an indexed file or a finished download.
    pub on_disk: bool,
    /// Present once the file exists on disk, locally or in the cache.
    pub path: Option<String>,
    pub is_favourite: bool,
}

/// Everything known about one track, for an info view: the track as lists
/// show it, what each of its sources says, and the ReplayGain in its file.
#[derive(Debug, Clone)]
pub struct TrackDetails {
    pub track: Track,
    pub uid: Option<String>,
    /// The file's first, then the server's.
    pub sources: Vec<TrackSource>,
    /// The ReplayGain tags of the file on this device, when there is one.
    pub replay_gain: Vec<InfoField>,
}

/// One source of a track, as a list of what it says, empty values left out.
#[derive(Debug, Clone)]
pub struct TrackSource {
    /// `"file"` or `"server"`.
    pub kind: String,
    pub fields: Vec<InfoField>,
}

#[derive(Debug, Clone)]
pub struct InfoField {
    pub name: String,
    pub value: String,
}

impl From<queries::TrackMeta> for TrackSource {
    fn from(m: queries::TrackMeta) -> Self {
        TrackSource {
            kind: if m.source == "remote" {
                "server"
            } else {
                "file"
            }
            .into(),
            fields: m
                .info_fields()
                .into_iter()
                .map(|(name, value)| InfoField {
                    name: name.into(),
                    value,
                })
                .collect(),
        }
    }
}

/// What was played lately, each once and newest first by its latest play.
#[derive(Debug, Clone)]
pub struct RecentlyPlayed {
    pub albums: Vec<Album>,
    pub artists: Vec<Artist>,
    pub tracks: Vec<Track>,
}

/// What the Apple TV's Top Shelf shows: the records played lately and the
/// favourite records, in the order their shelf pages list them.
#[derive(Debug, Clone)]
pub struct TopShelf {
    pub recent: Vec<TopShelfRecord>,
    pub favourites: Vec<TopShelfRecord>,
}

/// A record on the Top Shelf, with the uid its link names it by: the shelf is
/// read while koan is not running, and a row id may by then be another row's.
#[derive(Debug, Clone)]
pub struct TopShelfRecord {
    pub album: Album,
    pub uid: String,
}

/// Which shelf: see `koan_core::shelves::Shelf`.
#[derive(Debug, Clone)]
pub enum ShelfKind {
    Favourites,
    Recent,
    Search { query: String },
    Downloaded,
    Saved,
}

/// The first few of each kind on a shelf, and how many there are in all.
#[derive(Debug, Clone)]
pub struct ShelfSummary {
    pub artists: Vec<Artist>,
    pub artist_total: u64,
    pub albums: Vec<Album>,
    pub album_total: u64,
    pub tracks: Vec<Track>,
    pub track_total: u64,
}

/// One play, with the track it played.
#[derive(Debug, Clone)]
pub struct PlayHistoryEntry {
    /// Identifies this play, not the track — the same track played twice is
    /// two entries with two ids.
    pub id: i64,
    pub track: Track,
    /// Unix seconds.
    pub played_at: i64,
    /// How long the track was listened to, where that was recorded.
    pub listened_ms: Option<i64>,
    /// `local` for koan's own playback, `subsonic` for a client scrobbling in.
    pub source: String,
}

impl Track {
    /// The row, with its record's artist and the credits `ListCredits` built
    /// for it.
    pub(crate) fn from_row(
        r: TrackRow,
        uid: Option<String>,
        is_favourite: bool,
        credits: helpers::RowCredits,
    ) -> Self {
        let path = r.path.clone().or_else(|| r.cached_path.clone());
        let credits = Credits::from(credits);
        Self {
            id: r.id,
            uid,
            title: r.title,
            artist_credit: credits.artist,
            album_artist_credit: credits.album_artist,
            credit_differs: credits.differ,
            album_artist_id: r.album_artist_id,
            artist_name: r.artist_name,
            album_artist_name: r.album_artist_name,
            album_title: r.album_title,
            album_id: r.album_id,
            artist_id: r.artist_id,
            disc: r.disc,
            track_number: r.track_number,
            duration_ms: r.duration_ms,
            codec: r.codec,
            sample_rate: r.sample_rate,
            bit_depth: r.bit_depth,
            channels: r.channels,
            bitrate: r.bitrate,
            genre: r.genre,
            source: r.source,
            on_server: r.remote_id.is_some(),
            on_disk: path.is_some(),
            path,
            is_favourite,
        }
    }
}

/// Audio format of the track on the wire right now — what the DAC is actually
/// being fed, as opposed to what the database claims.
#[derive(Debug, Clone, PartialEq)]
pub struct StreamFormat {
    pub codec: String,
    pub sample_rate: u32,
    pub bit_depth: Option<u16>,
    pub bitrate_kbps: Option<u32>,
    pub channels: u16,
    /// What the output device settled at, where it is known. Equal to
    /// `sample_rate` means koan handed the device the samples as they are;
    /// anything else means something resampled to reach it. What happens
    /// past the device — other clients, the volume stage — is the system's,
    /// and this says nothing about it.
    pub output_sample_rate: Option<u32>,
    /// Whether the system mixes the output with other apps' on its way to the
    /// device, where the platform says: on Android, `false` only while koan
    /// holds a USB DAC bit-perfect. `None` elsewhere, where
    /// `output_sample_rate` is the whole story.
    pub output_mixed: Option<bool>,
    /// What DSP is doing to the audio. `None` is the untouched path.
    pub dsp: Option<DspInfo>,
}

/// The output device's DSP profile, while one is running.
#[derive(Debug, Clone, PartialEq)]
pub struct DspInfo {
    pub profile: String,
    pub eq: bool,
    /// The rate the impulse response in use was designed at, which the output
    /// runs at. A source at another rate is resampled to reach it.
    pub convolution_rate: Option<u32>,
}

impl From<koan_core::audio::dsp::DspStatus> for DspInfo {
    fn from(d: koan_core::audio::dsp::DspStatus) -> Self {
        Self {
            profile: d.profile,
            eq: d.eq,
            convolution_rate: d.convolution_rate,
        }
    }
}

impl StreamFormat {
    pub(crate) fn of(
        t: &TrackInfo,
        output_sample_rate: Option<u32>,
        output_mixed: Option<bool>,
        dsp: Option<koan_core::audio::dsp::DspStatus>,
    ) -> Self {
        Self {
            output_sample_rate,
            output_mixed,
            dsp: dsp.map(Into::into),
            codec: t.codec.clone(),
            sample_rate: t.sample_rate,
            bit_depth: t.bit_depth,
            bitrate_kbps: t.bitrate_kbps,
            channels: t.channels,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct NowPlaying {
    pub state: PlayState,
    /// Waiting for the track under the cursor to arrive. With `Stopped` it
    /// opens playing, with `Paused` it opens paused.
    pub waiting: bool,
    pub position_ms: u64,
    pub duration_ms: u64,
    /// Queue item currently under the cursor, if any.
    pub queue_item_id: Option<String>,
    pub entry: Option<QueueItem>,
    pub format: Option<StreamFormat>,
    /// Bumped on every queue mutation — cheap change detection for the UI.
    pub playlist_version: u64,
    /// Shuffle is on: the next track is picked at random from those yet to
    /// play this pass. The queue keeps its order.
    pub shuffle: bool,
    pub repeat_mode: RepeatMode,
    /// How many shuffles of the queue undo would take back before reaching
    /// any other edit.
    pub undo_shuffles: u32,
    /// `shuffle_queue` has two rows or more to move: after the cursor, or
    /// anywhere when there is none.
    pub queue_shufflable: bool,
    /// The sleep timer, while one is set.
    pub sleep: Option<SleepState>,
    /// The sleep timer is fading playback out: not bit-perfect meanwhile.
    pub sleep_fading: bool,
    /// Why the last track asked for did not start, until one does: the
    /// output failing to open, a file that does not decode.
    pub start_failure: Option<String>,
    /// The output has been opening for a while
    /// (`koan_core::player::state::OUTPUT_WAIT_NOTE`) and nothing plays
    /// until it does: a busy audio system or a device waking. Asking again
    /// (`retry_output_open`) or giving up on it (`cancel_output_open`) is the
    /// listener's choice.
    pub output_wait: Option<OutputWait>,
}

/// An output the player is still waiting for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputWait {
    /// The device asked for, or `None` for the system's default.
    pub device: Option<String>,
    /// An earlier attempt is still stuck in the audio system, so
    /// `retry_output_open` is refused until it returns.
    pub stuck: bool,
}

/// A sleep timer to set: stop after a while, or at the end of the track or
/// record playing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepTimer {
    After { minutes: u32 },
    EndOfTrack,
    EndOfRecord,
}

impl From<SleepTimer> for koan_core::player::state::SleepTimer {
    fn from(t: SleepTimer) -> Self {
        match t {
            SleepTimer::After { minutes } => Self::After { minutes },
            SleepTimer::EndOfTrack => Self::EndOfTrack,
            SleepTimer::EndOfRecord => Self::EndOfRecord,
        }
    }
}

/// A sleep timer that is set. A time rather than what is left, so a client
/// counts down for itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepState {
    /// Milliseconds since the Unix epoch.
    At {
        unix_ms: u64,
    },
    EndOfTrack,
    EndOfRecord,
}

impl From<koan_core::player::state::Sleep> for SleepState {
    fn from(s: koan_core::player::state::Sleep) -> Self {
        use koan_core::player::state::Sleep;
        match s {
            Sleep::At { unix_ms } => Self::At { unix_ms },
            Sleep::EndOfTrack => Self::EndOfTrack,
            Sleep::EndOfRecord => Self::EndOfRecord,
        }
    }
}

/// What follows a track at its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepeatMode {
    Off,
    /// The last track runs on into the first.
    Queue,
    /// The track plays again. Next and previous still move on.
    One,
}

impl From<koan_core::player::state::Repeat> for RepeatMode {
    fn from(r: koan_core::player::state::Repeat) -> Self {
        use koan_core::player::state::Repeat;
        match r {
            Repeat::Off => Self::Off,
            Repeat::Queue => Self::Queue,
            Repeat::One => Self::One,
        }
    }
}

impl From<RepeatMode> for koan_core::player::state::Repeat {
    fn from(r: RepeatMode) -> Self {
        match r {
            RepeatMode::Off => Self::Off,
            RepeatMode::Queue => Self::Queue,
            RepeatMode::One => Self::One,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct QueueItem {
    pub queue_item_id: String,
    pub track_id: Option<i64>,
    /// The record this came off, where the library still knows. Carried so a
    /// client can draw one sleeve per album rather than asking for artwork once
    /// per track and fetching the same image a dozen times.
    pub album_id: Option<i64>,
    /// The artist credited on the track and the record's artist, where the
    /// library knows them: where the names on the row lead.
    pub artist_id: Option<i64>,
    pub album_artist_id: Option<i64>,
    pub title: String,
    pub artist: String,
    pub album_artist: String,
    /// `artist` and `album_artist` with each artist they credit linked.
    pub artist_credit: Vec<CreditPart>,
    pub album_artist_credit: Vec<CreditPart>,
    /// The track's credit reads differently from its record's: grouped under
    /// the record's heading, the row names its artists only when this is set.
    /// See `koan_core::helpers::RowCredits::differ`.
    pub credit_differs: bool,
    /// Its place among the queue's records. `Alone` on `NowPlaying`'s entry,
    /// which is read outside the list.
    pub run: RunRole,
    pub album: String,
    pub year: Option<String>,
    pub codec: Option<String>,
    pub track_number: Option<i64>,
    pub disc: Option<i64>,
    pub duration_ms: Option<u64>,
    pub status: EntryStatus,
    /// The playlist row this came from, when it came from one. Survives the
    /// queue being shuffled or cut about — the queue is a view onto the
    /// playlist, not a copy of it.
    pub playlist_entry_id: Option<i64>,
    /// Why this item cannot play, when `status` is `Failed`.
    pub failure_reason: Option<String>,
    /// The server knows about this track. False for a queue item with no
    /// library row behind it, which has nowhere to have come from.
    pub on_server: bool,
    /// The bytes are on this machine — an indexed file or a finished download.
    pub on_disk: bool,
}

/// One transfer, as the download store has it — everything about it that does
/// not move while the bytes land.
///
/// The numbers are in `TransferFigure`, deliberately. A transfer appears,
/// changes state a handful of times and settles; its byte count moves ten times
/// a second for as long as it runs. Carrying both in one value would mean a
/// list rebuilding at the rate a download writes.
///
/// Identified by its track: a track is fetched once, however many queue entries
/// want it, and a queue row finds its transfer by the track it plays.
#[derive(Debug, Clone, PartialEq)]
pub struct Transfer {
    pub track_id: i64,
    /// The record it belongs to, so a record's tile can say it is downloading.
    pub album_id: Option<i64>,
    pub artist_id: Option<i64>,
    pub title: String,
    pub artist: String,
    /// `artist` with each artist it credits linked.
    pub artist_credit: Vec<CreditPart>,
    /// The record's title, empty where the library has none.
    pub album: String,
    pub state: TransferState,
    /// Why it stopped, when it failed.
    pub failure_reason: Option<String>,
}

/// What one transfer is doing right now.
///
/// The volatile half of a `Transfer`, split out so the two travel at their own
/// rates. Serves both the figure on a queue row and the row on the downloads
/// page — one reading of one fact, so they cannot disagree.
#[derive(Debug, Clone, PartialEq)]
pub struct TransferFigure {
    pub track_id: i64,
    /// 0.0–1.0, or `None` when the server sent no Content-Length — a bar drawn
    /// at zero for a transfer that is going fine reads as stuck.
    pub progress: Option<f64>,
    pub bytes_written: u64,
    pub total_bytes: u64,
    /// Smoothed. Zero for a transfer that has settled, and for one that has
    /// stopped moving — which is the case worth seeing.
    pub bytes_per_second: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferState {
    Queued,
    Running,
    Done,
    Failed,
}

impl TransferState {
    pub fn is_settled(self) -> bool {
        matches!(self, Self::Done | Self::Failed)
    }
}

/// What is still to download (`owed_downloads`).
#[derive(Debug, Clone, PartialEq)]
pub struct OwedDownloads {
    /// Downloads the person asked for that have not arrived, listed as a
    /// transfer or still waiting their turn.
    pub owed: u32,
    /// Tracks waiting their turn, asked for or fetched to play: none is a
    /// transfer yet.
    pub waiting_count: u32,
    /// What those come to, estimated from each one's bit rate and length.
    pub waiting_bytes: u64,
    /// The first of them, in the order they will be fetched.
    pub waiting: Vec<WaitingDownload>,
}

/// One track waiting its turn to download.
#[derive(Debug, Clone, PartialEq)]
pub struct WaitingDownload {
    /// As a transfer would list it, `Queued`.
    pub transfer: Transfer,
    /// Its size as its bit rate and length say, where the library has both.
    pub estimated_bytes: Option<u64>,
}

impl Transfer {
    /// A download asked for and waiting its turn, before the queue lists it.
    pub(crate) fn waiting(row: &TrackRow, credit: Vec<CreditPart>) -> Self {
        Self {
            track_id: row.id,
            album_id: row.album_id,
            artist_id: row.artist_id,
            title: row.title.clone(),
            artist: row.artist_name.clone(),
            artist_credit: credit,
            album: row.album_title.clone(),
            state: TransferState::Queued,
            failure_reason: None,
        }
    }

    /// `row` is the library's track, where it still has it, and `credit` its
    /// artist's credit.
    pub(crate) fn of(
        d: &koan_core::remote::downloads::Download,
        row: Option<&TrackRow>,
        credit: Vec<CreditPart>,
    ) -> Self {
        use koan_core::remote::downloads::DownloadState;
        Self {
            track_id: d.track_id,
            album_id: row.and_then(|r| r.album_id),
            artist_id: row.and_then(|r| r.artist_id),
            title: d.title.clone(),
            artist: d.artist.clone(),
            artist_credit: credit,
            album: row.map(|r| r.album_title.clone()).unwrap_or_default(),
            state: match &d.state {
                DownloadState::Queued => TransferState::Queued,
                DownloadState::Running => TransferState::Running,
                DownloadState::Done => TransferState::Done,
                DownloadState::Failed(_) => TransferState::Failed,
            },
            failure_reason: match &d.state {
                DownloadState::Failed(reason) => Some(reason.clone()),
                _ => None,
            },
        }
    }
}

impl TransferFigure {
    pub(crate) fn of(d: &koan_core::remote::downloads::Download) -> Self {
        Self {
            track_id: d.track_id,
            progress: d.fraction(),
            bytes_written: d.bytes_written(),
            total_bytes: d.total,
            bytes_per_second: d.bytes_per_second,
        }
    }

    pub(crate) fn reading(r: &koan_core::remote::downloads::Reading) -> Self {
        Self {
            track_id: r.track_id,
            progress: r.fraction(),
            bytes_written: r.written,
            total_bytes: r.total,
            bytes_per_second: r.bytes_per_second,
        }
    }
}

impl QueueItem {
    /// Build directly from a playlist item, skipping `derive_visible_queue()`.
    /// The state watcher builds this on every wake and only ever wants the
    /// item under the cursor — deriving the whole queue for that is waste.
    /// `place` and `credits` are the library's reading of it, read once per
    /// track by the caller.
    pub(crate) fn from_cursor_item(
        item: &PlaylistItem,
        state: PlaybackState,
        downloads: &koan_core::remote::downloads::DownloadStore,
        place: Place,
        credits: helpers::RowCredits,
    ) -> Self {
        // The item's own state and any transfer against it, as one answer.
        let load = LoadState::of(item, downloads);
        // The queue row's mapping, so the transport and the row agree; a
        // playable track the player is not on yet is merely queued.
        let transferring = matches!(load, LoadState::Downloading { .. });
        let status = match QueueEntryStatus::at_cursor(&item.state, transferring) {
            QueueEntryStatus::Playing if state == PlaybackState::Stopped => EntryStatus::Queued,
            status => status.into(),
        };
        let credits = Credits::from(credits);
        Self {
            queue_item_id: item.id.0.to_string(),
            track_id: item.db_id,
            playlist_entry_id: item.playlist_entry_id,
            album_id: place.album_id,
            artist_id: place.artist_id,
            album_artist_id: place.album_artist_id,
            title: item.title.clone(),
            artist_credit: credits.artist,
            album_artist_credit: credits.album_artist,
            credit_differs: credits.differ,
            run: RunRole::Alone,
            artist: item.artist.clone(),
            album_artist: item.album_artist.clone(),
            album: item.album.clone(),
            year: item.year.clone(),
            codec: item.codec.clone(),
            track_number: item.track_number,
            disc: item.disc,
            duration_ms: item.duration_ms,
            status,
            failure_reason: match &load {
                LoadState::Failed(reason) => Some(reason.clone()),
                LoadState::Ready => None,
                _ => koan_core::helpers::server_unreachable(),
            },
            // The transport polls this and there is no connection here to ask.
            // Nothing it draws needs them; the queue's own rows carry the real
            // reading.
            on_server: false,
            on_disk: false,
        }
    }
}

impl QueueItem {
    /// Build from a derived queue entry, taking what the library says from
    /// joins read for the whole queue at once — a few statements per queue
    /// read rather than a few per row.
    pub(crate) fn from_entry(
        e: &QueueEntry,
        joins: &crate::queue_slice::Joins,
        run: RunRole,
    ) -> Self {
        let place = joins.place(e.db_id);
        let (on_server, on_disk) = joins.sources(e.db_id);
        let credits: Credits = joins.credits(e.db_id, &e.artist, &e.album_artist).into();
        Self {
            queue_item_id: e.id.0.to_string(),
            track_id: e.db_id,
            playlist_entry_id: e.playlist_entry_id,
            album_id: place.album_id,
            artist_id: place.artist_id,
            album_artist_id: place.album_artist_id,
            title: e.title.clone(),
            credit_differs: credits.differ,
            run,
            artist_credit: credits.artist,
            album_artist_credit: credits.album_artist,
            artist: e.artist.clone(),
            album_artist: e.album_artist.clone(),
            album: e.album.clone(),
            year: e.year.clone(),
            codec: e.codec.clone(),
            track_number: e.track_number,
            disc: e.disc,
            duration_ms: e.duration_ms,
            status: e.status.into(),
            failure_reason: e.error.clone(),
            on_server,
            on_disk,
        }
    }
}

/// A record and its tracks, as one answer.
///
/// The page wants both and wants them together, so they are one call: one hop
/// across the boundary, one connection out of the pool, one lock taken.
#[derive(Debug, Clone)]
pub struct AlbumPage {
    pub album: Option<Album>,
    pub tracks: Vec<Track>,
}

/// A created share link, and how much of the request it covers.
///
/// `skipped` is the point of this being a record rather than a bare string: a
/// selection mixing local-only files with server-backed ones produces a link
/// that is partial, and the UI has to be able to say so.
#[derive(Debug, Clone)]
pub struct Share {
    pub url: String,
    pub shared: u32,
    pub skipped: u32,
}

#[derive(Debug, Clone)]
pub struct Stats {
    pub total_tracks: i64,
    pub local_tracks: i64,
    pub remote_tracks: i64,
    pub cached_tracks: i64,
    pub total_albums: i64,
    pub total_artists: i64,
}

impl From<LibraryStats> for Stats {
    fn from(s: LibraryStats) -> Self {
        Self {
            total_tracks: s.total_tracks,
            local_tracks: s.local_tracks,
            remote_tracks: s.remote_tracks,
            cached_tracks: s.cached_tracks,
            total_albums: s.total_albums,
            total_artists: s.total_artists,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Device {
    pub name: String,
    pub sample_rates: Vec<f64>,
    /// How it is connected: `builtin`, `usb`, `bluetooth`, `airplay`,
    /// `display`, `virtual` or `other`. For its icon.
    pub kind: String,
}

/// Cover art as raw bytes. The GraphQL surface base64s this because JSON has to;
/// across FFI it stays binary.
#[derive(Debug, Clone)]
pub struct CoverArt {
    pub data: Vec<u8>,
    pub mime: String,
}

#[derive(Debug, Clone)]
pub struct LyricLine {
    pub time_secs: f64,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct Lyrics {
    pub content: String,
    /// LRC with timestamps, as opposed to a plain text dump.
    pub synced: bool,
    /// Where the words came from, as a credit to show beside them: "LRCLIB",
    /// "Embedded" or "Sidecar". Absent when the cache names a source this
    /// build does not know.
    pub source: Option<String>,
    /// Parsed LRC lines, empty when unsynced. Parsing lives here so clients
    /// don't each reimplement the timestamp format.
    pub lines: Vec<LyricLine>,
}

impl From<koan_core::lyrics::Lyrics> for Lyrics {
    fn from(l: koan_core::lyrics::Lyrics) -> Self {
        let lines = if l.synced {
            koan_core::lyrics::parse_lrc(&l.content)
                .into_iter()
                .map(|line| LyricLine {
                    time_secs: line.time_secs,
                    text: line.text,
                })
                .collect()
        } else {
            Vec::new()
        };
        Self {
            source: l.source.map(|s| s.credit().into()),
            content: l.content,
            synced: l.synced,
            lines,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Playlist {
    pub id: i64,
    pub name: String,
    pub comment: Option<String>,
    /// Set once the playlist exists on the server. Its absence is what tells a
    /// client the playlist is local-only.
    pub remote_id: Option<String>,
    pub public: bool,
    pub owner: Option<String>,
    pub track_count: u32,
    pub duration_ms: i64,
    pub created_at: String,
    pub changed_at: String,
    /// How this machine likes to look at it. `None` follows the app default.
    pub grouped: Option<bool>,
    /// Its contents are not for editing: rules or a playlist file decide
    /// them, here or on the server. Adds, removals and reorders are refused.
    pub readonly: bool,
    /// Rules here decide its contents (a smart playlist on this machine,
    /// rather than one mirrored from a server).
    pub smart: bool,
    /// Read from a file in the library, which decides its name and contents.
    pub from_file: bool,
}

impl From<queries::PlaylistRow> for Playlist {
    fn from(p: queries::PlaylistRow) -> Self {
        Self {
            id: p.id,
            name: p.name,
            comment: p.comment,
            remote_id: p.remote_id,
            public: p.public,
            owner: p.owner,
            track_count: p.track_count as u32,
            duration_ms: p.duration_ms,
            created_at: p.created_at,
            changed_at: p.changed_at,
            grouped: p.grouped,
            readonly: p.readonly,
            smart: p.rules.is_some(),
            from_file: p.source_path.is_some(),
        }
    }
}

/// What the queue still is, when it is still something.
///
/// A queue that came from a playlist or a record and has not been touched since
/// is still that thing, and saying so is what makes following legible — you can
/// see why an edit to the playlist moved something in the queue, and you can
/// see the moment it stops.
#[derive(Debug, Clone, PartialEq)]
pub enum QueueLock {
    Playlist { playlist: Playlist },
    Album { album: Album },
}

/// One row of a playlist: the track, and the entry it sits in.
///
/// `entry_id` is the entry's own, not the track's: it is what a queue item
/// remembers, so a client can tell which of two copies of a song is the one
/// playing. Named so that a list of them cannot be read as track ids.
#[derive(Debug, Clone)]
pub struct PlaylistEntry {
    pub entry_id: i64,
    pub track: Track,
    /// Its place among the playlist's records.
    pub run: RunRole,
}

/// What writing a playlist out to a file managed.
#[derive(Debug, Clone)]
pub struct PlaylistExport {
    pub written: u32,
    /// Tracks with no file on this machine — a playlist file is a list of
    /// paths, and an undownloaded remote track has none.
    pub skipped: u32,
}

#[derive(Debug, Clone)]
pub struct ScanSummary {
    pub added: u32,
    pub updated: u32,
    pub removed: u32,
    pub skipped: u32,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct SyncSummary {
    pub artists: u32,
    pub albums: u32,
    pub tracks: u32,
    /// Non-zero means the run was incomplete and the next one will retry those
    /// albums — worth saying so rather than reporting a clean sync.
    pub albums_failed: u32,
    /// Pages of tracks that could not be fetched. Non-zero means the same.
    pub pages_failed: u32,
    pub favourites_pushed: u32,
    pub favourites_imported: u32,
    pub playlists_pulled: u32,
    pub playlists_pushed: u32,
}

/// Which part of a remote sync is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncPhase {
    /// Paging through the server's album list. `done` counts albums.
    Albums,
    /// Fetching and writing tracks. `done` counts tracks.
    Tracks,
    /// Recording artist metadata. `total` is the number of artists.
    Artists,
    /// Relinking and tidying up. No counts.
    Finishing,
}

/// How far fetching covers ahead has got: records done of those found
/// without one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoverPreload {
    pub done: u64,
    pub total: u64,
}

impl From<koan_core::remote::covers::Preload> for CoverPreload {
    fn from(p: koan_core::remote::covers::Preload) -> Self {
        Self {
            done: p.done,
            total: p.total,
        }
    }
}

/// How far looking up artists' biographies and photographs ahead has got:
/// artists done of those due a lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArtistWalk {
    pub done: u64,
    pub total: u64,
}

impl From<koan_core::artist_info::Walk> for ArtistWalk {
    fn from(w: koan_core::artist_info::Walk) -> Self {
        Self {
            done: w.done,
            total: w.total,
        }
    }
}

/// How far a remote sync has got. `total` is absent where the server gives no
/// way to know it in advance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncProgress {
    pub phase: SyncPhase,
    pub done: u64,
    pub total: Option<u64>,
}

impl From<koan_core::remote::sync::SyncProgress> for SyncProgress {
    fn from(p: koan_core::remote::sync::SyncProgress) -> Self {
        use koan_core::remote::sync::SyncPhase as Core;
        Self {
            phase: match p.phase {
                Core::Albums => SyncPhase::Albums,
                Core::Tracks => SyncPhase::Tracks,
                Core::Artists => SyncPhase::Artists,
                Core::Finishing => SyncPhase::Finishing,
            },
            done: p.done,
            total: p.total,
        }
    }
}

/// A named pattern from `[organize.patterns]`.
#[derive(Debug, Clone)]
pub struct OrganizePattern {
    pub name: String,
    pub pattern: String,
    /// The one `[organize] default` names. Preselected when the sheet opens.
    pub is_default: bool,
}

/// What the pattern means for one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanOutcome {
    /// Will be moved, or was.
    Move,
    /// Already exactly where the pattern puts it.
    Unchanged,
    /// Something holds the destination. Nothing is ever overwritten, so this
    /// file stays where it is.
    Conflict,
    /// The pattern produced nothing usable, or the move failed.
    Error,
}

/// One file's row in the plan: where it is, where the pattern puts it, and
/// whether that can happen.
#[derive(Debug, Clone)]
pub struct OrganizeEntry {
    /// `None` for a file the library holds no row for.
    pub track_id: Option<i64>,
    pub from_path: String,
    /// `None` only when the pattern failed before producing a path at all.
    pub to_path: Option<String>,
    pub outcome: PlanOutcome,
    /// Why this file isn't moving. `None` when it is.
    pub reason: Option<String>,
    /// Names of the cover art, cue sheets and logs travelling with this file.
    /// Named rather than counted: "+1 file" tells you something is coming
    /// along without telling you whether you want it to.
    pub ancillary: Vec<String>,
}

/// Every selected file and what happens to it, in plan order.
///
/// Preview and execute answer in the same shape, so the table the user
/// confirmed is the table that reports what happened.
#[derive(Debug, Clone)]
pub struct OrganizePlan {
    pub entries: Vec<OrganizeEntry>,
    pub moved_count: u32,
    pub unchanged_count: u32,
    pub conflict_count: u32,
    pub error_count: u32,
    /// Selected tracks with no local file to move — remote-only, or gone from
    /// disk. Counted so a selection of 20 yielding 12 rows says why.
    pub unresolved: u32,
}

impl OrganizePlan {
    /// Build from a core result. `requested` is how many tracks were asked
    /// for, when the caller named a set; the shortfall is what never resolved
    /// to a local file.
    pub(crate) fn build(
        result: koan_core::organize::OrganizeResult,
        requested: Option<usize>,
    ) -> Self {
        use koan_core::organize::PlanOutcome as Core;
        let conflict_count = result.conflicts().count() as u32;
        Self {
            moved_count: result.moved_count() as u32,
            unchanged_count: result.unchanged_count() as u32,
            conflict_count,
            error_count: result.failures().count() as u32 - conflict_count,
            unresolved: requested
                .map(|n| n.saturating_sub(result.entries.len()) as u32)
                .unwrap_or(0),
            entries: result
                .entries
                .into_iter()
                .map(|e| OrganizeEntry {
                    track_id: e.track_id,
                    from_path: e.from.to_string_lossy().into_owned(),
                    to_path: e.to.map(|t| t.to_string_lossy().into_owned()),
                    reason: e.outcome.reason().map(str::to_owned),
                    ancillary: e
                        .ancillary
                        .iter()
                        .map(|(from, _)| {
                            from.file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into_owned()
                        })
                        .collect(),
                    outcome: match e.outcome {
                        Core::Move => PlanOutcome::Move,
                        Core::Unchanged => PlanOutcome::Unchanged,
                        Core::Conflict(_) => PlanOutcome::Conflict,
                        Core::Error(_) => PlanOutcome::Error,
                    },
                })
                .collect(),
        }
    }
}

/// What importing files from outside the library produced.
#[derive(Debug, Clone)]
pub struct ImportSummary {
    /// Library rows for the imported files, in walk order — what the caller
    /// queues.
    pub track_ids: Vec<i64>,
    pub added: u32,
    pub updated: u32,
    pub errors: Vec<String>,
}

/// An artist beyond the library: what has been written about them and
/// whether there is a photograph to ask for.
#[derive(Debug, Clone, PartialEq)]
pub struct ArtistInfo {
    pub bio: Option<String>,
    /// The article the biography opens, for reading on and for credit.
    pub bio_url: Option<String>,
    /// The site it is on, for the credit to name.
    pub bio_site: Option<String>,
    pub has_image: bool,
    /// Photographer and licence.
    pub image_credit: Option<String>,
}

impl From<koan_core::artist_info::ArtistInfo> for ArtistInfo {
    fn from(info: koan_core::artist_info::ArtistInfo) -> Self {
        Self {
            bio: info.bio,
            bio_site: info
                .bio_url
                .as_deref()
                .map(|url| koan_core::artist_info::site(url).to_owned()),
            bio_url: info.bio_url,
            has_image: info.image_url.is_some(),
            image_credit: info.image_credit,
        }
    }
}

/// What has been written about an album, and the page it is from, which is
/// linked wherever the text is shown.
#[derive(Debug, Clone, PartialEq)]
pub struct AlbumInfo {
    pub about: Option<String>,
    pub url: Option<String>,
    /// Whose page it is, as "Wikipedia".
    pub source: Option<String>,
}

impl From<koan_core::album_info::AlbumInfo> for AlbumInfo {
    fn from(info: koan_core::album_info::AlbumInfo) -> Self {
        Self {
            about: info.about,
            url: info.url,
            source: info.source,
        }
    }
}

/// What else has been gathered about an artist or album, beside the text their
/// page opens with.
#[derive(Debug, Clone, Default)]
pub struct Gathered {
    pub reviews: Vec<Review>,
    pub pictures: Vec<Picture>,
    pub controversies: Vec<Controversy>,
    /// False while sources have yet to answer: asking again brings the rest.
    pub complete: bool,
}

#[derive(Debug, Clone)]
pub struct Review {
    pub publication: String,
    pub url: String,
    /// The verdict as printed: `B+`, `8/10`.
    pub rating: Option<String>,
    pub author: Option<String>,
    /// ISO 8601, as precisely as it is known.
    pub published_at: Option<String>,
    pub excerpt: Option<String>,
}

/// A score printed as stars, in halves of one: three and a half out of four.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stars {
    pub halves: u8,
    pub of: u8,
}

#[derive(Debug, Clone)]
pub struct Picture {
    /// What `picture` takes.
    pub id: i64,
    /// The original's width in pixels, where the source says.
    pub width: Option<u32>,
    /// Its width over its height, where the source says.
    pub aspect: Option<f32>,
    /// The one that heads the artist's page.
    pub heading: bool,
    /// The original, at its source.
    pub url: String,
    pub credit: String,
}

#[derive(Debug, Clone)]
pub struct Controversy {
    pub heading: String,
    pub text: String,
    /// Whose page it is from, as "Wikipedia".
    pub source: String,
    pub url: String,
}

impl From<koan_core::gathered::Found> for Gathered {
    fn from(found: koan_core::gathered::Found) -> Self {
        Self {
            reviews: found
                .reviews
                .into_iter()
                .map(|r| Review {
                    publication: r.publication,
                    url: r.url,
                    rating: r.rating,
                    author: r.author,
                    published_at: r.published_at,
                    excerpt: r.excerpt,
                })
                .collect(),
            pictures: found
                .pictures
                .into_iter()
                .map(|p| Picture {
                    id: p.id,
                    width: p.width,
                    aspect: p.aspect,
                    heading: p.heading,
                    url: p.url,
                    credit: p.credit,
                })
                .collect(),
            controversies: found
                .controversies
                .into_iter()
                .map(|c| Controversy {
                    heading: c.heading,
                    text: c.text,
                    source: c.source,
                    url: c.url,
                })
                .collect(),
            complete: found.complete,
        }
    }
}

/// Sort orders the library browser offers. Applied by the database, because a
/// listing that is read a page at a time has to be ordered before it is cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlbumSort {
    /// Newest first. What a library browser should open on — the thing you
    /// just added is the thing you want.
    RecentlyAdded,
    Title,
    Artist,
    /// Newest release first.
    Year,
    /// Oldest release first.
    YearAsc,
    /// Shuffled by the seed passed alongside it. The same seed is the same
    /// order, page after page; a new seed is a new order — which is the point,
    /// it's for turning up records you'd forgotten.
    Random,
    /// Most recently played first. Only with [`BrowseFilter::recent`], which
    /// is what knows when; without it, `RecentlyAdded`.
    LastPlayed,
    /// Fully on this device first, then by how much is: the Downloaded
    /// shelf's order.
    Downloaded,
    /// The closest match to the search first: the search shelf's order.
    /// Without a search, `RecentlyAdded`.
    BestMatch,
}

/// Narrowing the album and artist browsers by what the records are. The web
/// UI's filters, applied by the same queries: an artist passes when any of
/// their albums does.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BrowseFilter {
    pub favourites: bool,
    /// Only what was played in the last `koan_core::shelves::RECENT_DAYS`:
    /// the Recently Played shelf as a filter.
    pub recent: bool,
    /// Only what can play on this device: the Downloaded shelf as a filter.
    pub downloaded: bool,
    /// Only records in a lossless codec.
    pub lossless: bool,
    /// Only records in this codec, as `BrowseChoices::codecs` names it.
    pub codec: Option<String>,
    /// Release year bounds, inclusive. Records without a date are left out
    /// when either is set.
    pub year_from: Option<i32>,
    pub year_to: Option<i32>,
    pub genre: Option<String>,
    /// Only what was saved, arrived or not: the Saved shelf as a filter.
    pub saved: bool,
}

impl From<BrowseFilter> for koan_core::browse::BrowseFilter {
    fn from(f: BrowseFilter) -> Self {
        Self {
            favourites: f.favourites,
            recent: f.recent,
            downloaded: f.downloaded,
            saved: f.saved,
            lossless: f.lossless,
            codec: f.codec,
            genre: f.genre,
            year_from: f.year_from,
            year_to: f.year_to,
        }
    }
}

impl From<AlbumSort> for koan_core::browse::AlbumSort {
    fn from(sort: AlbumSort) -> Self {
        match sort {
            AlbumSort::RecentlyAdded => Self::RecentlyAdded,
            AlbumSort::Title => Self::Title,
            AlbumSort::Artist => Self::Artist,
            AlbumSort::Year => Self::Year,
            AlbumSort::YearAsc => Self::YearAsc,
            AlbumSort::Random => Self::Random,
            AlbumSort::LastPlayed => Self::LastPlayed,
            AlbumSort::Downloaded => Self::Downloaded,
            AlbumSort::BestMatch => Self::BestMatch,
        }
    }
}

impl From<TrackBrowseSort> for koan_core::browse::TrackSort {
    fn from(sort: TrackBrowseSort) -> Self {
        match sort {
            TrackBrowseSort::Artist => Self::Artist,
            TrackBrowseSort::Title => Self::Title,
            TrackBrowseSort::Album => Self::Album,
            TrackBrowseSort::Duration => Self::Duration,
            TrackBrowseSort::LastPlayed => Self::LastPlayed,
            TrackBrowseSort::BestMatch => Self::BestMatch,
        }
    }
}

impl From<koan_core::browse::AlbumSort> for AlbumSort {
    fn from(sort: koan_core::browse::AlbumSort) -> Self {
        use koan_core::browse::AlbumSort as S;
        match sort {
            S::RecentlyAdded => Self::RecentlyAdded,
            S::Title => Self::Title,
            S::Artist => Self::Artist,
            S::Year => Self::Year,
            S::YearAsc => Self::YearAsc,
            S::Random => Self::Random,
            S::LastPlayed => Self::LastPlayed,
            S::Downloaded => Self::Downloaded,
            S::BestMatch => Self::BestMatch,
        }
    }
}

impl From<koan_core::browse::TrackSort> for TrackBrowseSort {
    fn from(sort: koan_core::browse::TrackSort) -> Self {
        use koan_core::browse::TrackSort as S;
        match sort {
            S::Artist => Self::Artist,
            S::Title => Self::Title,
            S::Album => Self::Album,
            S::Duration => Self::Duration,
            S::LastPlayed => Self::LastPlayed,
            S::BestMatch => Self::BestMatch,
        }
    }
}

/// What the codec and genre filters offer: the codecs records are in, most
/// common first, and the genres most records carry.
#[derive(Debug, Clone)]
pub struct BrowseChoices {
    pub codecs: Vec<String>,
    pub genres: Vec<String>,
}

/// How the track browser orders the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackBrowseSort {
    /// Artist, then record, disc and track: the library as it would be shelved.
    Artist,
    Title,
    /// By record title, then in running order.
    Album,
    Duration,
    /// Most recently played first. Only with [`BrowseFilter::recent`]; without
    /// it, by title.
    LastPlayed,
    /// The closest match to the search first: the search shelf's order.
    /// Without a search, as `Artist`.
    BestMatch,
}

/// How the artist browser orders the library's artists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtistSort {
    /// By name, as the library's collation reads it: the order a list grouped
    /// by initial draws.
    Name,
    /// Most records first.
    Albums,
    /// Most tracks first.
    Tracks,
    /// The artist whose newest record arrived most recently first.
    RecentlyAdded,
    /// Most recently played first. Only with [`BrowseFilter::recent`]; without
    /// it, by name.
    LastPlayed,
    /// The closest match to the search first. Without a search, by name.
    BestMatch,
}

impl From<ArtistSort> for koan_core::browse::ArtistSort {
    fn from(sort: ArtistSort) -> Self {
        match sort {
            ArtistSort::Name => Self::Name,
            ArtistSort::Albums => Self::Albums,
            ArtistSort::Tracks => Self::Tracks,
            ArtistSort::RecentlyAdded => Self::RecentlyAdded,
            ArtistSort::LastPlayed => Self::LastPlayed,
            ArtistSort::BestMatch => Self::BestMatch,
        }
    }
}

impl From<koan_core::browse::ArtistSort> for ArtistSort {
    fn from(sort: koan_core::browse::ArtistSort) -> Self {
        use koan_core::browse::ArtistSort as S;
        match sort {
            S::Name => Self::Name,
            S::Albums => Self::Albums,
            S::Tracks => Self::Tracks,
            S::RecentlyAdded => Self::RecentlyAdded,
            S::LastPlayed => Self::LastPlayed,
            S::BestMatch => Self::BestMatch,
        }
    }
}

/// A page of the track browser, and how many tracks pass its filters in all.
#[derive(Debug, Clone)]
pub struct TrackListing {
    pub tracks: Vec<Track>,
    pub total: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum KoanError {
    #[error("database: {message}")]
    Database { message: String },
    #[error("audio device: {message}")]
    Audio { message: String },
    #[error("player is not accepting commands: {message}")]
    Player { message: String },
    #[error("not found: {message}")]
    NotFound { message: String },
    #[error("bad argument: {message}")]
    BadArgument { message: String },
    /// The server could not be reached, or gave up part way. Distinct from a
    /// server that answered and said no — this one is worth retrying.
    #[error("remote: {message}")]
    Remote { message: String },
    /// The server answered and will not do it: it lacks the feature, or
    /// refuses this account. Asking again changes nothing.
    #[error("{message}")]
    Refused { message: String },
    /// An import of coefficients that say nothing of their rate. Ask, and
    /// import again with one.
    #[error("{message}")]
    NeedsSampleRate { message: String },
    /// A sign-in to an account with two-step sign-in: ask for a code from its
    /// authenticator app or a recovery code, and sign in again with it. The
    /// message is the server's, and says when a code given was wrong.
    #[error("{message}")]
    NeedsSecondFactor { message: String },
}

/// What to offer the output in use about AutoEQ.
#[derive(Debug, Clone, PartialEq)]
pub enum AutoEqOffer {
    /// Its profile: the name says which headphone it is.
    Profile { entry: AutoEqEntry },
    /// A search to pick from: the name says only roughly.
    Search { query: String },
}

/// A measurement on a squig.link site.
#[derive(Debug, Clone, PartialEq)]
pub struct SquigHit {
    /// Brand, model and variant, as a profile would be named.
    pub name: String,
    pub brand: String,
    pub model: String,
    /// Tips, inserts or a nozzle; empty for the model's own.
    pub variant: String,
    /// The site, as `dspSquigFetch` takes it, and as a person reads it.
    pub site: String,
    pub site_label: String,
    /// The rig, where the site says which.
    pub rig: Option<String>,
    /// In-ear or over-ear, where the site keeps one kind.
    pub in_ear: Option<bool>,
    /// What `dspSquigFetch` takes, with `site`.
    pub file: String,
    /// The credit kept on a correction made from it.
    pub source: String,
    /// Why it cannot be fetched, where its site keeps measurements from apps.
    pub locked: Option<String>,
}

impl From<koan_core::audio::dsp::squig::Hit> for SquigHit {
    fn from(h: koan_core::audio::dsp::squig::Hit) -> Self {
        use koan_core::audio::dsp::targets::Ear;
        Self {
            name: h.name(),
            source: h.source(),
            site: h.site.base.to_owned(),
            site_label: h.site.label().to_owned(),
            rig: h.site.rig.map(str::to_owned),
            in_ear: h.site.ear.map(|e| e == Ear::In),
            locked: h.site.locked.map(str::to_owned),
            brand: h.brand,
            model: h.model,
            variant: h.variant,
            file: h.file,
        }
    }
}

/// What a measurement is of: a kind of headphone, or a speaker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DspEarKind {
    InEar,
    OverEar,
    Speaker,
}

impl From<DspEarKind> for koan_core::config::DspEar {
    fn from(e: DspEarKind) -> Self {
        match e {
            DspEarKind::InEar => Self::In,
            DspEarKind::OverEar => Self::Over,
            DspEarKind::Speaker => Self::Speaker,
        }
    }
}

impl From<DspEarKind> for koan_core::audio::dsp::targets::Ear {
    fn from(e: DspEarKind) -> Self {
        match e {
            DspEarKind::InEar => Self::In,
            DspEarKind::OverEar => Self::Over,
            DspEarKind::Speaker => Self::Speaker,
        }
    }
}

/// What a measurement is read as: `note` to show, and whether it is a
/// speaker's, corrected to Flat.
#[derive(Debug, Clone, PartialEq)]
pub struct DspMeasurementReading {
    pub note: String,
    pub speaker: bool,
}

impl From<koan_core::audio::dsp::profiles::MeasurementReading> for DspMeasurementReading {
    fn from(r: koan_core::audio::dsp::profiles::MeasurementReading) -> Self {
        Self {
            note: r.note,
            speaker: r.speaker,
        }
    }
}

/// A headphone target a correction can be moved to.
#[derive(Debug, Clone, PartialEq)]
pub struct DspTargetOption {
    /// What `dspChooseTarget` takes.
    pub id: String,
    pub name: String,
    /// What it does, in a few plain words; empty for one a person added.
    pub does: String,
    /// What it sounds like, in a line; empty for one a person added.
    pub character: String,
}

/// What importing a selection of files did: the profiles it made or added
/// to, and each file it refused, with why.
#[derive(Debug, Clone, PartialEq)]
pub struct DspImportSummary {
    pub imported: Vec<String>,
    pub refused: Vec<DspImportRefusal>,
    /// Files imported under another name than their own, and files left
    /// out, each with what happened.
    pub notes: Vec<String>,
    /// The group the presets became, where they became one.
    pub group: Option<String>,
}

/// What importing a selection will do, shown before it is done.
#[derive(Debug, Clone, PartialEq)]
pub struct DspImportPlan {
    /// A group of presets, one playing at a time, rather than one profile
    /// combined from them all.
    pub group: bool,
    pub files: Vec<String>,
    /// A name to suggest: the group's, from what the files' names share, or
    /// the one profile's.
    pub name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DspImportRefusal {
    pub file: String,
    pub reason: String,
}

/// The target a correction was made for, the one chosen, and the others.
#[derive(Debug, Clone, PartialEq)]
pub struct DspTargets {
    /// None for a correction built from a measurement, which is made for
    /// `chosen`.
    pub made_for: Option<DspTargetOption>,
    /// Unset when it plays as made.
    pub chosen: Option<String>,
    pub choices: Vec<DspTargetOption>,
}

impl From<koan_core::audio::dsp::profiles::TargetChoice> for DspTargetOption {
    fn from(c: koan_core::audio::dsp::profiles::TargetChoice) -> Self {
        Self {
            id: c.id,
            name: c.name,
            does: c.does,
            character: c.character,
        }
    }
}

/// A maker in AutoEQ's index.
#[derive(Debug, Clone, PartialEq)]
pub struct AutoEqMaker {
    pub name: String,
    /// How many results it has, sources counted apart.
    pub results: u32,
}

/// A headphone's result in AutoEQ's index.
#[derive(Debug, Clone, PartialEq)]
pub struct AutoEqEntry {
    pub name: String,
    /// Who measured it, and on which rig where they used several: what tells
    /// two results for one headphone apart, and what installing names.
    pub measured_by: String,
    /// What the profile installed from it is called.
    pub profile_name: String,
}

impl From<&koan_core::audio::dsp::autoeq::Entry> for AutoEqEntry {
    fn from(e: &koan_core::audio::dsp::autoeq::Entry) -> Self {
        Self {
            name: e.name.clone(),
            measured_by: e.measured_by(),
            profile_name: e.profile_name(),
        }
    }
}

/// The DSP profiles, and which the current output plays through.
#[derive(Debug, Clone)]
pub struct DspOverview {
    /// Off bypasses every profile.
    pub enabled: bool,
    /// The output device playback goes to, which profiles are chosen by. A
    /// renderer is named by its UDN.
    pub device: Option<String>,
    /// The profile that device plays: its correction.
    pub active: Option<String>,
    /// The tuning it plays on top of its correction.
    pub tuning: Option<String>,
    /// Whether that tuning plays: not on a baked correction, nor where the
    /// chain cannot hold it.
    pub tuning_plays: bool,
    /// What of the output's choices does not play, and why.
    pub left_out: Option<String>,
    /// The EQs of its tuning left out entirely, by name.
    pub left_out_eqs: Vec<String>,
    /// Every device the EQ names, and what each is set to.
    pub outputs: Vec<DspOutputState>,
    /// Every output's tuning, by device: its first EQ.
    pub tunings: std::collections::HashMap<String, String>,
    /// The output's tuning: its EQs in the order they play.
    pub chain: Vec<DspTuningEntry>,
    /// How each EQ of `chain` meets the correction, in the same order.
    pub joins: Vec<DspEqJoin>,
    /// The target the output's correction aims at, by name.
    pub aim: Option<String>,
    /// Whether that target is for in-ears; none where it is not known.
    pub in_ear: Option<bool>,
    /// The preset the output was set from, and whether it was changed since.
    pub preset: Option<String>,
    pub preset_edited: bool,
    pub profiles: Vec<DspProfileSummary>,
    /// What to call the devices named by a UDN, where the renderer is known.
    pub names: std::collections::HashMap<String, String>,
    /// The output plays filters alone: no correction, nothing matched to a
    /// target.
    pub filters_only: bool,
    /// The correction aims at a target and the EQs that play meet it
    /// without conversion, so the chain is drawn as matched.
    pub matched: bool,
}

/// What a device is set to, for a menu of presets.
#[derive(Debug, Clone, PartialEq)]
pub struct DspOutputState {
    pub device: String,
    /// The preset it was set from.
    pub preset: Option<String>,
    /// Changed since it was set from that preset.
    pub preset_edited: bool,
    /// No correction and no tuning: it plays untouched.
    pub flat: bool,
}

/// One EQ of an output's tuning.
#[derive(Debug, Clone, PartialEq)]
pub struct DspTuningEntry {
    pub name: String,
    /// Switched off, it stays in the tuning and plays nothing.
    pub on: bool,
}

/// How an EQ of the tuning meets the correction ahead of it.
#[derive(Debug, Clone, PartialEq)]
pub struct DspEqJoin {
    /// The target it was made against, by name.
    pub made_for: Option<String>,
    /// None where nothing is compared: no correction, or one whose target
    /// is not known, or an EQ that does not play.
    pub join: Option<DspJoin>,
    /// What of it does not play as chosen, and why.
    pub note: Option<String>,
    /// For a converted join, the target difference that plays, in dB on
    /// the response grid.
    pub step: Vec<f64>,
    /// For an unknown join, the target it looks made against.
    pub suggestion: Option<DspTargetName>,
}

/// A target by id and name.
#[derive(Debug, Clone, PartialEq)]
pub struct DspTargetName {
    pub id: String,
    pub name: String,
}

/// What a tuning adds on a correction, said to be made against `target`
/// (none for not saying), in dB on the response grid.
#[derive(Debug, Clone, PartialEq)]
pub struct DspMadeAgainstPreview {
    pub target: Option<String>,
    pub db: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DspJoin {
    /// Made against the target the correction aims at.
    Matched,
    /// Made against another: the difference from `from` to `to` plays
    /// first.
    Converted { from: String, to: String },
    /// Made against another, under a correction fitted to a measurement:
    /// the correction is fitted to `to` in place of `from`.
    Refitted { from: String, to: String },
    /// Made against a target not said, so nothing converts.
    Unknown,
}

impl From<koan_core::audio::dsp::profiles::Join> for DspJoin {
    fn from(j: koan_core::audio::dsp::profiles::Join) -> Self {
        use koan_core::audio::dsp::profiles::Join;
        match j {
            Join::Matched => Self::Matched,
            Join::Converted { from, to } => Self::Converted { from, to },
            Join::Refitted { from, to } => Self::Refitted { from, to },
            Join::Unknown => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DspProfileSummary {
    pub name: String,
    pub devices: Vec<String>,
    pub bands: u32,
    /// Profiles it plays first, for a stack.
    pub layers: u32,
    /// Rates there are impulse responses for.
    pub rates: Vec<u32>,
    /// Why it would not load, if it would not.
    pub problem: Option<String>,
    /// For a group: its members, in order, and the one playing.
    pub members: Vec<String>,
    pub playing: Option<String>,
    pub role: DspRole,
    /// Built from a measurement.
    pub measured: bool,
    /// A preset: a correction and its tuning saved together.
    pub preset: bool,
    /// Changed since it was imported.
    pub edited: bool,
    /// The devices it is chosen for: as their correction, in their tuning,
    /// or as the preset they were set from.
    pub used_on: Vec<String>,
    /// Kept on every device of the account.
    pub everywhere: bool,
    /// The presets and groups that hold it.
    pub held_by: Vec<String>,
    /// Why it cannot move to the other scope, while it cannot.
    pub scope_locked: Option<String>,
    /// The graphic curves among `bands`, and their points in all.
    pub graphics: u32,
    pub points: u32,
    /// The target it was made against, by name.
    pub made_for: Option<String>,
    /// How it would meet the overview device's correction, as `joins` says
    /// of an EQ in that device's tuning.
    pub join: Option<DspJoin>,
}

/// What a profile is for. A chain corrects a headphone once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DspRole {
    /// Brings a headphone to a target, neutral.
    Correction,
    /// Taste on top of a correction.
    Tuning,
    /// A correction with a tuning already in it.
    Baked,
}

impl From<koan_core::config::DspRole> for DspRole {
    fn from(r: koan_core::config::DspRole) -> Self {
        use koan_core::config::DspRole as R;
        match r {
            R::Correction => Self::Correction,
            R::Tuning => Self::Tuning,
            R::Baked => Self::Baked,
        }
    }
}

impl From<DspRole> for koan_core::config::DspRole {
    fn from(r: DspRole) -> Self {
        match r {
            DspRole::Correction => Self::Correction,
            DspRole::Tuning => Self::Tuning,
            DspRole::Baked => Self::Baked,
        }
    }
}

/// A curve on `DspResponse.freqs`, in dB.
#[derive(Debug, Clone, PartialEq)]
pub struct DspCurve {
    pub db: Vec<f64>,
}

/// A layer of a stack, as it plays alone.
#[derive(Debug, Clone, PartialEq)]
pub struct DspLayerCurve {
    pub name: String,
    pub on: bool,
    pub db: Vec<f64>,
}

/// What a profile does to the sound, computed from the filters the DSP
/// runs, for drawing.
#[derive(Debug, Clone, PartialEq)]
pub struct DspResponse {
    pub freqs: Vec<f64>,
    /// Everything it plays.
    pub total: Vec<f64>,
    /// Each of its own parametric bands alone.
    pub bands: Vec<DspCurve>,
    pub layers: Vec<DspLayerCurve>,
    /// For an AutoEQ correction: the headphone as measured, its target, and
    /// the measurement with everything applied.
    pub measurement: Option<Vec<f64>>,
    pub target: Option<Vec<f64>>,
    pub predicted: Option<Vec<f64>>,
    pub preamp_db: f64,
    /// The flat gain among its filters, which `total` includes; with
    /// `preamp_db`, the level the curve sits at.
    pub gain_db: f64,
    /// For a chain with both: the correction alone, and the tuning on top.
    pub correction: Option<Vec<f64>>,
    pub tuning: Option<Vec<f64>>,
    /// For a split's preview: the baked EQ it comes from.
    pub original: Option<Vec<f64>>,
    /// For an EQ with bands for each channel: the right, where `total` is
    /// the left.
    pub right: Option<Vec<f64>>,
    /// `gain_db` on the right channel.
    pub right_gain_db: f64,
}

impl From<koan_core::audio::dsp::profiles::Response> for DspResponse {
    fn from(r: koan_core::audio::dsp::profiles::Response) -> Self {
        Self {
            freqs: r.freqs,
            total: r.total,
            bands: r.bands.into_iter().map(|db| DspCurve { db }).collect(),
            layers: r
                .layers
                .into_iter()
                .map(|l| DspLayerCurve {
                    name: l.name,
                    on: l.on,
                    db: l.db,
                })
                .collect(),
            measurement: r.measurement,
            target: r.target,
            predicted: r.predicted,
            preamp_db: r.preamp_db,
            gain_db: r.gain_db,
            correction: r.correction,
            tuning: r.tuning,
            original: r.original,
            right: r.right,
            right_gain_db: r.right_gain_db,
        }
    }
}

/// A profile played as part of a stack.
#[derive(Debug, Clone, PartialEq)]
pub struct DspLayerInfo {
    pub profile: String,
    pub on: bool,
}

/// Everything in one profile, for its page in Settings.
#[derive(Debug, Clone)]
pub struct DspProfileDetail {
    pub name: String,
    pub devices: Vec<String>,
    /// The files it was imported from.
    pub source: Vec<String>,
    pub bands: Vec<DspBand>,
    pub impulses: Vec<DspImpulse>,
    /// Gain ahead of the filters at `preamp_rate`, derived unless `preamp_set`.
    pub preamp_db: f64,
    pub preamp_rate: u32,
    pub preamp_set: bool,
    pub problem: Option<String>,
    /// Profiles it plays first, in order.
    pub layers: Vec<DspLayerInfo>,
    /// A group: one of `layers` plays, the one switched on.
    pub group: bool,
    /// Kept on every device of the account through its kōan server, rather
    /// than this one alone.
    pub everywhere: bool,
    /// Where it is kept was chosen, rather than following from what it is.
    pub scope_set: bool,
    /// Why the server would not keep it, while it would not.
    pub sync_problem: Option<String>,
    /// What syncing did to it: a rename, and why.
    pub sync_note: Option<String>,
    pub role: DspRole,
    /// What it is for was said, rather than following from what it is.
    pub role_set: bool,
    /// A chain that corrects twice, made before that was refused: which,
    /// and what to do.
    pub corrects_twice: Option<String>,
    /// The chain in a line each: the headphone it corrects and how, and the
    /// tunings on top.
    pub corrects: Option<String>,
    /// The correction has a tuning baked in.
    pub corrects_baked: bool,
    pub tunings: Vec<String>,
    /// For each of `layers`, what it is for; `None` where it is missing.
    pub layer_roles: Vec<Option<DspRole>>,
    /// Built from a measurement, to `DspTargets.chosen`.
    pub measured: bool,
    /// For a ready-made correction: the target it was made for, by id, if
    /// that is known.
    pub made_for: Option<String>,
    /// For a tuning: the target it was made against, by id, if that is known.
    pub tuned_for: Option<String>,
    /// A preset: a correction and its tuning saved together.
    pub preset: bool,
    /// Changed since it was imported.
    pub edited: bool,
    /// Imported, so it can go back to how it was.
    pub can_revert: bool,
    /// A correction, which plays as made: its bands are not edited.
    pub read_only: bool,
    /// For an EQ of bands alone: one list for both channels, or one each.
    pub channels: Option<DspChannelLayout>,
}

/// How an EQ of bands lays them over the two channels.
#[derive(Debug, Clone, PartialEq)]
pub struct DspChannelLayout {
    /// A list of bands for each channel, rather than one for both.
    pub stereo: bool,
    /// The two lists say different things.
    pub differ: bool,
}

/// Where a new EQ of bands starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DspStarter {
    Flat,
    BassBoost,
    Warm,
    Bright,
}

impl From<DspStarter> for koan_core::audio::dsp::profiles::Starter {
    fn from(s: DspStarter) -> Self {
        match s {
            DspStarter::Flat => Self::Flat,
            DspStarter::BassBoost => Self::BassBoost,
            DspStarter::Warm => Self::Warm,
            DspStarter::Bright => Self::Bright,
        }
    }
}

/// One of a profile's filters, in the order they run.
#[derive(Debug, Clone, PartialEq)]
pub struct DspBand {
    /// A band — `peaking`, `low_shelf`, `high_shelf`, `low_pass`,
    /// `high_pass`, `notch`, `band_pass`, `all_pass`, `gain`, or one of the
    /// shelves and passes with `_first_order` — or `delay`, `mix` or `graphic`.
    pub kind: String,
    pub freq: f64,
    pub gain_db: f64,
    pub q: f64,
    /// From 0. Empty is every channel.
    pub channels: Vec<u16>,
    /// A delay's length: `delay_ms` and `delay_samples` added together.
    pub delay_ms: f64,
    pub delay_samples: f64,
    /// A mix's outputs, from channel 0.
    pub mix: Vec<DspMixOutput>,
    /// A graphic EQ's points.
    pub curve: Vec<DspPoint>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DspMixOutput {
    /// `(channel, linear gain)` summed into this output. Empty is silence.
    pub sources: Vec<DspMixSource>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DspMixSource {
    pub channel: u16,
    pub gain: f64,
}

/// A copy saved from an edit: its name, and whether it took the original's
/// place in the device's tuning.
#[derive(Debug, Clone)]
pub struct DspSavedCopy {
    pub name: String,
    pub placed: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DspPoint {
    pub hz: f64,
    pub db: f64,
}

impl From<koan_core::config::DspFilter> for DspBand {
    fn from(f: koan_core::config::DspFilter) -> Self {
        use koan_core::config::DspFilter;
        let mut band = Self {
            kind: String::new(),
            freq: 0.0,
            gain_db: 0.0,
            q: 0.0,
            channels: f.channels().to_vec(),
            delay_ms: 0.0,
            delay_samples: 0.0,
            mix: Vec::new(),
            curve: Vec::new(),
        };
        match f {
            DspFilter::Band(b) => {
                band.kind = b.kind.name().to_string();
                band.freq = b.freq;
                band.gain_db = b.gain_db;
                band.q = b.q;
            }
            DspFilter::Delay(d) => {
                band.kind = "delay".into();
                band.delay_ms = d.ms;
                band.delay_samples = d.samples;
            }
            DspFilter::Mix(m) => {
                band.kind = "mix".into();
                band.mix = m
                    .outputs
                    .into_iter()
                    .map(|row| DspMixOutput {
                        sources: row
                            .into_iter()
                            .map(|(channel, gain)| DspMixSource { channel, gain })
                            .collect(),
                    })
                    .collect();
            }
            DspFilter::Graphic(g) => {
                band.kind = "graphic".into();
                band.curve = g
                    .points
                    .into_iter()
                    .map(|(hz, db)| DspPoint { hz, db })
                    .collect();
            }
        }
        band
    }
}

impl DspBand {
    /// The band or curve as the config holds it, for an edit to name the
    /// filter it last saw. None for delays and mixes, which are not edited
    /// by hand, and for a type the config does not know.
    pub fn to_filter(&self) -> Option<koan_core::config::DspFilter> {
        use koan_core::config::{DspFilter, EqFilter, GraphicEq};
        let channels = self.channels.clone();
        match self.kind.as_str() {
            "delay" | "mix" => None,
            "graphic" => Some(DspFilter::Graphic(GraphicEq {
                points: self.curve.iter().map(|p| (p.hz, p.db)).collect(),
                channels,
            })),
            kind => Some(DspFilter::Band(EqFilter {
                kind: koan_core::config::EqFilterKind::named(kind)?,
                freq: self.freq,
                gain_db: self.gain_db,
                q: self.q,
                channels,
            })),
        }
    }
}

/// The ranges a band edited by hand is held to, and the band types that can
/// be chosen, from `koan_core::audio::dsp::edit`.
#[derive(Debug, Clone, PartialEq)]
pub struct DspBandBounds {
    pub hz_min: f64,
    pub hz_max: f64,
    pub db_min: f64,
    pub db_max: f64,
    pub q_min: f64,
    pub q_max: f64,
    /// In the order a menu lists them.
    pub kinds: Vec<DspBandKind>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DspBandKind {
    /// Its name in the config, as `DspBand::kind` holds it.
    pub id: String,
    /// What a dense table shows, such as "PK".
    pub short: String,
    /// What a menu shows, such as "Peak".
    pub name: String,
    /// A graph draws a handle for it: it has a gain to drag.
    pub draggable: bool,
}

/// What an edit naming the filter it last saw did.
#[derive(Debug, Clone)]
pub enum DspEdited {
    /// Saved: the filter as stored, which the next edit of it names, and
    /// whether that changed it.
    Stored { band: DspBand, changed: bool },
    /// Not saved: the filter is no longer the one named, since a filter was
    /// added, removed or changed elsewhere. Read the profile again.
    Changed,
}

impl From<koan_core::audio::dsp::profiles::Edited> for DspEdited {
    fn from(e: koan_core::audio::dsp::profiles::Edited) -> Self {
        use koan_core::audio::dsp::profiles::Edited;
        match e {
            Edited::Stored { filter, changed } => Self::Stored {
                band: filter.into(),
                changed,
            },
            Edited::Changed => Self::Changed,
        }
    }
}

/// How much of a graphic curve a stroke pulls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DspBrush {
    Point,
    Narrow,
    Wide,
}

impl From<DspBrush> for koan_core::audio::dsp::edit::Brush {
    fn from(b: DspBrush) -> Self {
        match b {
            DspBrush::Point => Self::Point,
            DspBrush::Narrow => Self::Narrow,
            DspBrush::Wide => Self::Wide,
        }
    }
}

/// The one thing an EQ's page offers on a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DspDeviceAction {
    StopCorrecting,
    MoveToFilters,
    TakeOutOfFilters,
    AddToFilters,
    Correct,
}

impl From<koan_core::audio::dsp::profiles::DeviceAction> for DspDeviceAction {
    fn from(a: koan_core::audio::dsp::profiles::DeviceAction) -> Self {
        use koan_core::audio::dsp::profiles::DeviceAction;
        match a {
            DeviceAction::StopCorrecting => Self::StopCorrecting,
            DeviceAction::MoveToFilters => Self::MoveToFilters,
            DeviceAction::TakeOutOfFilters => Self::TakeOutOfFilters,
            DeviceAction::AddToFilters => Self::AddToFilters,
            DeviceAction::Correct => Self::Correct,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DspImpulse {
    pub file: String,
    pub rate: u32,
    /// `None` for one response applied to every channel.
    pub channels: Option<u32>,
    pub taps: u32,
    pub routes: u32,
    /// Feeds channels into each other, as crossfeed does.
    pub mixes: bool,
    /// Delays channels against each other.
    pub delayed: bool,
    /// Where the response peaks: the delay trimmed from playback.
    pub peak_ms: f64,
}

impl From<koan_core::audio::dsp::profiles::Detail> for DspProfileDetail {
    fn from(d: koan_core::audio::dsp::profiles::Detail) -> Self {
        Self {
            name: d.name,
            devices: d.devices,
            source: d.source,
            bands: d.filters.into_iter().map(DspBand::from).collect(),
            impulses: d
                .impulses
                .into_iter()
                .map(|i| DspImpulse {
                    file: i.file,
                    rate: i.rate,
                    channels: i.channels.map(|c| c as u32),
                    taps: i.taps as u32,
                    routes: i.routes as u32,
                    mixes: i.mixes,
                    delayed: i.delayed,
                    peak_ms: i.peak_ms,
                })
                .collect(),
            preamp_db: d.preamp_db,
            preamp_rate: d.preamp_rate,
            preamp_set: d.preamp_set,
            problem: d.problem,
            layers: d
                .layers
                .into_iter()
                .map(|l| DspLayerInfo {
                    profile: l.profile,
                    on: l.on,
                })
                .collect(),
            group: d.group,
            everywhere: d.everywhere,
            scope_set: d.scope_set,
            sync_problem: None,
            sync_note: None,
            role: d.role.into(),
            role_set: d.role_set,
            corrects_twice: d.corrects_twice,
            corrects: d.corrects,
            corrects_baked: d.corrects_baked,
            tunings: d.tunings,
            layer_roles: d
                .layer_roles
                .into_iter()
                .map(|r| r.map(Into::into))
                .collect(),
            measured: d.measured,
            made_for: d.made_for,
            tuned_for: d.tuned_for,
            preset: d.preset,
            edited: d.edited,
            can_revert: d.can_revert,
            read_only: d.read_only,
            channels: d.channels.map(|c| DspChannelLayout {
                stereo: c.stereo,
                differ: c.differ,
            }),
        }
    }
}

impl From<koan_core::audio::dsp::profiles::Overview> for DspOverview {
    fn from(o: koan_core::audio::dsp::profiles::Overview) -> Self {
        Self {
            enabled: o.enabled,
            filters_only: o.filters_only,
            matched: o.matched,
            names: Default::default(),
            device: o.device,
            active: o.active,
            tuning: o.tuning,
            tuning_plays: o.tuning_plays,
            left_out: o.left_out,
            left_out_eqs: o.left_out_eqs,
            outputs: o
                .outputs
                .into_iter()
                .map(|s| DspOutputState {
                    device: s.device,
                    preset_edited: s.preset.as_ref().is_some_and(|(_, e)| *e),
                    preset: s.preset.map(|(name, _)| name),
                    flat: s.flat,
                })
                .collect(),
            tunings: o.tunings.into_iter().collect(),
            chain: o
                .chain
                .into_iter()
                .map(|(name, on)| DspTuningEntry { name, on })
                .collect(),
            joins: o
                .joins
                .into_iter()
                .map(|j| DspEqJoin {
                    made_for: j.made_for,
                    join: j.join.map(Into::into),
                    note: j.note,
                    step: j.step,
                    suggestion: j.suggestion.map(|(id, name)| DspTargetName { id, name }),
                })
                .collect(),
            aim: o.aim,
            in_ear: o.in_ear,
            preset_edited: o.preset.as_ref().is_some_and(|(_, e)| *e),
            preset: o.preset.map(|(name, _)| name),
            profiles: o
                .profiles
                .into_iter()
                .map(|p| DspProfileSummary {
                    name: p.name,
                    devices: p.devices,
                    bands: p.bands as u32,
                    layers: p.layers as u32,
                    rates: p.rates,
                    role: p.role.into(),
                    measured: p.measured,
                    problem: p.problem,
                    members: p.members,
                    playing: p.playing,
                    preset: p.preset,
                    edited: p.edited,
                    used_on: p.used_on,
                    everywhere: p.everywhere,
                    held_by: p.held_by,
                    scope_locked: p.scope_locked,
                    graphics: p.graphics as u32,
                    points: p.points as u32,
                    made_for: p.made_for,
                    join: p.join.map(Into::into),
                })
                .collect(),
        }
    }
}

pub(crate) fn year_of(date: &str) -> Option<i32> {
    date.get(..4).and_then(|s| s.parse().ok())
}

/// How the app is drawn: see `docs/design/koan-theme.md`.
#[derive(Debug, Clone, PartialEq)]
pub struct Appearance {
    /// The kōan theme, rather than the platform's look.
    pub koan: bool,
    /// In the kōan theme, icons beside labels.
    pub icons: bool,
    /// The wash and the accent take their colour from the record playing.
    pub record_colours: bool,
    /// On the Mac in the kōan theme, the wash under the whole window.
    pub wash_window: bool,
    /// The accent, wash and indicators in the pride flag's hues, on this device.
    pub rainbow: bool,
    /// Text size on the Mac, in percent.
    pub text_size: u16,
    /// How far the kōan theme holds the wash to its contrast limit, in percent.
    pub wash_tint: u8,
    /// How fast the wash drifts, in percent of its own pace.
    pub wash_drift: u16,
    /// How far the wash turns either way as it drifts, in degrees.
    pub wash_turn: u8,
}

/// Everything the settings window reads and writes.
///
/// One record rather than a getter per field: the window shows the whole
/// configuration at once, and a single read keeps it consistent with itself.
/// The remote password is deliberately absent — it lives in config.local.toml
/// and is written through `sign_in_remote`, never read back.
#[derive(Debug, Clone)]
pub struct Settings {
    /// Folders and how many tracks each accounts for — a folder is easier to
    /// judge by what it contributed than by its path.
    pub library_folders: Vec<LibraryFolder>,

    pub remote_enabled: bool,
    pub remote_url: String,
    pub remote_username: String,
    /// A password is stored for this server. Not the password.
    pub remote_signed_in: bool,
    /// Tracks the server accounts for.
    pub remote_tracks: u64,
    /// Unix seconds when the library was last known to match the server's.
    /// Read only.
    pub remote_last_sync: Option<i64>,
    pub download_workers: u32,
    /// Human-readable, e.g. "50GB". Empty means unlimited; "0" keeps no
    /// cache beyond the tracks about to play and downloads asked for.
    pub cache_limit: String,
    /// Tracks past the playing one to fetch ahead. `None` fetches the whole
    /// queue; 0 gives up gapless playback.
    pub download_ahead: Option<u32>,
    pub cache_dir: String,
    pub cache_bytes: u64,
    pub auto_sync: bool,
    pub auto_sync_interval_mins: u64,
    /// This device keeps its queue in the account's play queue on the server.
    /// Read only here: turning it on or off goes through `set_server_queue`,
    /// which replaces or saves the queue as it does.
    pub play_queue: bool,
    /// Fetch every record's cover ahead, in the background.
    pub preload_covers: bool,

    /// `off`, `track` or `album`.
    pub replaygain: String,
    pub pre_amp_db: f64,
    pub fade_on_pause: bool,

    /// Open to control from any koan app on the local network.
    pub devices_discoverable: bool,
    /// Devices to reach by address where Bonjour does not: `host:port`.
    pub devices_addresses: Vec<String>,
    /// Addresses whose connections to this device are hung up at once.
    pub devices_refused: Vec<String>,
    /// What devices on the local network may do with this one: `full`
    /// (playback, outputs, presets, volume, hand-off) or `playback` (play and
    /// the queue only).
    pub devices_nearby_control: String,
    /// The Mac app stays in the menu bar with its window closed.
    pub devices_keep_running: bool,
    /// The Mac app names the playing track beside its menu bar icon.
    pub devices_menu_bar_title: bool,
    /// The desktop app fetches each new release and installs it on quit.
    pub updates_auto: bool,
    /// The desktop app follows builds from main as well as the releases;
    /// `None`, the channel the running build came from.
    pub updates_main: Option<bool>,

    /// This device serves its library whenever the app is open.
    pub share_enabled: bool,
    pub share_port: u16,
    /// Where invites send phones, `None` going by what runs. Read only
    /// here, as `server_url` is: `set_invite_to` changes both, and Funnel
    /// with them.
    pub share_invite_to: Option<crate::serve::InviteTo>,
    /// `server.url`, this device's public address, which invites and share
    /// links are built on: Funnel's or a custom one while sharing. Empty
    /// when there is none.
    pub server_url: String,
}

/// The metamuse service artists are looked up at.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Metamuse {
    /// Empty when there is none, or when only an admin may see it.
    pub url: String,
    pub connected: bool,
    /// Kept by the signed-in server, for every device.
    pub on_server: bool,
    /// Whether this account may change it.
    pub may_change: bool,
}

/// A scanned folder, and what it contributed.
#[derive(Debug, Clone)]
pub struct LibraryFolder {
    pub path: String,
    pub tracks: u64,
}

/// What a library rebuild removed.
#[derive(Debug, Clone)]
pub struct RebuildSummary {
    pub tracks: u64,
    pub albums: u64,
    pub artists: u64,
}

/// What clearing the download cache removed.
#[derive(Debug, Clone)]
pub struct CacheCleared {
    pub files: u64,
    pub bytes: u64,
}

/// What the download cache holds, by kind, against its limit: the cache bar.
/// Saved downloads (`pinned`) are the person's and are never evicted; fetched
/// ones were cached to play and go when the cache is over its limit, after
/// kept covers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CacheUsage {
    pub pinned: u64,
    pub fetched: u64,
    pub artwork: u64,
    /// The limit in bytes, or `None` with none set.
    pub limit: Option<u64>,
}

/// What is saved to this device, for the marks and menus of the apps that
/// cannot read the database: each saved track, and the saved share of every
/// record and artist with something saved. Read again when the library moves,
/// which every save and unsave does.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SavedMarks {
    pub tracks: Vec<i64>,
    pub albums: Vec<SavedShare>,
    pub artists: Vec<SavedShare>,
}

/// How much of a record or an artist is saved: `saved` of the `of` tracks
/// that can be saved (the server's, with no file in the library).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SavedShare {
    pub id: i64,
    pub saved: u32,
    pub of: u32,
}

impl From<queries::PinMarks> for SavedMarks {
    fn from(marks: queries::PinMarks) -> Self {
        let shares = |map: std::collections::HashMap<i64, (u32, u32)>| {
            let mut v: Vec<SavedShare> = map
                .into_iter()
                .map(|(id, (saved, of))| SavedShare { id, saved, of })
                .collect();
            v.sort_by_key(|s| s.id);
            v
        };
        let mut tracks: Vec<i64> = marks.tracks.into_iter().collect();
        tracks.sort_unstable();
        Self {
            tracks,
            albums: shares(marks.albums),
            artists: shares(marks.artists),
        }
    }
}

/// The spectrum reduced to three numbers, for indicators that move with the
/// music without drawing it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VizLevels {
    pub low: f32,
    pub mid: f32,
    pub high: f32,
}

impl From<koan_core::audio::viz::VizLevels> for VizLevels {
    fn from(l: koan_core::audio::viz::VizLevels) -> Self {
        Self {
            low: l.low,
            mid: l.mid,
            high: l.high,
        }
    }
}

/// See `KoanEngine::art_evictions`.
#[derive(Debug, Clone, Default)]
pub struct ArtEvictions {
    /// Pass back as `after` next time.
    pub seq: i64,
    pub albums: Vec<i64>,
    pub artists: Vec<i64>,
    pub tracks: Vec<i64>,
    /// The mark passed was older than the entries kept, or from another
    /// database: everything cached by id goes, not only what is named.
    pub purge: bool,
}

/// An account on a server, as one link. What a tapped invite carries and what
/// an admin sends: `link` for koan, and the password for any other Subsonic
/// app when the account was just made or given a new one.
#[derive(Debug, Clone)]
pub struct Invite {
    pub server: String,
    pub username: String,
    /// What koan trades for an API key; absent from a pasted address with the
    /// account in it.
    pub token: Option<String>,
    pub password: Option<String>,
    pub link: String,
    /// The link for a QR code: its token lapses in minutes where the server
    /// gives one, since anyone who sees the screen can scan it.
    pub qr_link: String,
    pub email_subject: String,
    pub email_text: String,
    pub email_html: String,
    pub mailto: String,
}

/// A QR code's modules, `width` to a side, row by row from the top left; a
/// dark module is `true`. No quiet zone: the drawing adds its own margin.
#[derive(Debug, Clone)]
pub struct QrCode {
    pub width: u32,
    pub dark: Vec<bool>,
}

/// A pairing this device opened: the code to show, and the link that
/// approves it.
#[derive(Debug, Clone)]
pub struct PairingCode {
    pub id: String,
    /// `XXXX-XXXX`.
    pub code: String,
    pub link: String,
}

/// The account's ListenBrainz connection, as its koan server reports it.
/// The token stays on the server.
#[derive(Debug, Clone, PartialEq)]
pub struct ScrobblingConnection {
    /// The ListenBrainz account the plays go to.
    pub account: String,
    /// Plays ListenBrainz has not accepted yet.
    pub pending: i64,
    /// Why ListenBrainz stopped accepting the token, while it does.
    pub error: Option<String>,
}

/// A device waiting to be signed in, as the server describes it to an
/// approver.
#[derive(Debug, Clone, PartialEq)]
pub struct PairingInfo {
    pub device: String,
    /// The id the device links with, which its entry among the account's
    /// devices carries once it is signed in. `None` from a server that does
    /// not keep it.
    pub device_id: Option<String>,
    /// The address the request came from, as the server sees it.
    pub from: String,
    /// The address is on a private network (RFC 1918, link-local, unique
    /// local, loopback) rather than the internet.
    pub local: bool,
}

/// A pairing link: which server another device is waiting on, and its id.
#[derive(Debug, Clone, PartialEq)]
pub struct PairingLink {
    pub server: String,
    pub id: String,
}

impl From<koan_core::invite::Invite> for Invite {
    fn from(i: koan_core::invite::Invite) -> Self {
        Self {
            link: i.link(),
            qr_link: i.qr_link(),
            email_subject: i.email_subject(),
            email_text: i.email_text(),
            email_html: i.email_html(),
            mailto: i.mailto(),
            server: i.server,
            username: i.username,
            token: i.token,
            password: i.password,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountRole {
    /// Listens.
    Readonly,
    /// Also edits playlists and favourites.
    User,
    /// Also manages the server and its accounts.
    Admin,
}

impl AccountRole {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Readonly => "readonly",
            Self::User => "user",
            Self::Admin => "admin",
        }
    }

    pub(crate) fn parse(s: &str) -> Self {
        match s {
            "admin" => Self::Admin,
            "user" => Self::User,
            _ => Self::Readonly,
        }
    }
}

/// Where assistants connect to the signed-in server.
#[derive(Debug, Clone)]
pub struct Assistants {
    /// The server's MCP endpoint, to paste into an assistant.
    pub mcp_url: String,
    /// The server's page on connecting one.
    pub connect_url: String,
}

/// One of the signed-in account's API keys. Never the key: only its hash is
/// kept on the server.
#[derive(Debug, Clone)]
pub struct ApiKeyInfo {
    pub id: i64,
    pub name: String,
    /// Unix seconds.
    pub created: Option<i64>,
    pub last_used: Option<i64>,
    /// The key this device signs in with.
    pub this_device: bool,
}

/// A key just made: the one time it is seen.
#[derive(Debug, Clone)]
pub struct NewApiKey {
    pub name: String,
    pub key: String,
}

/// An EQ deleted in the last thirty days, which the server keeps a copy of.
#[derive(Debug, Clone)]
pub struct DeletedDsp {
    pub uid: String,
    pub name: String,
    /// Whole days until the server forgets it, at least 1 while it is listed.
    pub days_left: u32,
}

/// One of the signed-in account's app passwords, for Subsonic apps that sign
/// in only with a token. Never the password.
#[derive(Debug, Clone)]
pub struct AppPasswordInfo {
    pub id: i64,
    pub name: String,
    /// Unix seconds.
    pub created: Option<i64>,
    pub last_used: Option<i64>,
}

/// An app password just made: the one time it is seen.
#[derive(Debug, Clone)]
pub struct NewAppPassword {
    pub name: String,
    pub password: String,
}

#[derive(Debug, Clone)]
pub struct ServerAccount {
    pub username: String,
    pub role: AccountRole,
}

/// How moving the music went.
#[derive(Debug, Clone, PartialEq)]
pub struct MoveResult {
    /// Tracks left behind because only the device they were on has them.
    pub left_out: u32,
    /// The destination said it has the music. False when it has not said so
    /// yet: the music was sent and may still arrive (a device asleep takes it
    /// when woken), and stays paused where it was.
    pub started: bool,
    /// The destination is asleep, and takes the music when it wakes.
    pub queued: bool,
    /// The destination would not take it, and why; the music plays on where
    /// it was if it was playing.
    pub error: Option<String>,
}

/// A command to another device that did not simply arrive: queued for one
/// asleep, or not taken. What the app says, since the device's state cannot.
#[derive(Debug, Clone, PartialEq)]
pub struct CommandNotice {
    /// Counts up, so the same notice twice is still news.
    pub seq: u64,
    /// The device, by name.
    pub device: String,
    /// Waiting for the device to wake, rather than not taken.
    pub queued: bool,
    /// Reached, and turned down: `detail` is the device's reason.
    pub refused: bool,
    /// Never got there: `detail` says why, naming the device. Otherwise, not
    /// queued or refused, the device took it and failed.
    pub unreached: bool,
    /// Why it was not taken.
    pub detail: String,
}

/// How the device being controlled can be reached: see
/// `koan_core::remote::devices::Reach`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceReach {
    Connected,
    Reconnecting,
    Waking,
    Asleep,
    /// Nothing reaches it: commands fail until it is back. `why`, where known.
    OutOfReach {
        why: Option<String>,
    },
}

impl From<koan_core::remote::devices::Reach> for DeviceReach {
    fn from(r: koan_core::remote::devices::Reach) -> Self {
        use koan_core::remote::devices::Reach;
        match r {
            Reach::Connected => Self::Connected,
            Reach::Reconnecting => Self::Reconnecting,
            Reach::Waking => Self::Waking,
            Reach::Asleep => Self::Asleep,
            Reach::OutOfReach(why) => Self::OutOfReach { why },
        }
    }
}

/// Another device koan can play on: one on the same account, or one on the
/// local network.
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    /// `ios`, `macos` or `linux`.
    pub platform: String,
    /// Signed in to the same account: reachable from anywhere, through the
    /// server.
    pub account: bool,
    /// The account that owns it, for a device shared with this one.
    pub owner: Option<String>,
    /// Found on the local network.
    pub nearby: bool,
    /// Reachable at once. False for a phone iOS has suspended, which a
    /// command wakes and music reaches as a notification to tap.
    pub awake: bool,
    /// Not heard from for longer than a heartbeat.
    pub asleep: bool,
    /// Can be woken from asleep. An asleep device that cannot is shown and
    /// cannot be chosen.
    pub wakeable: bool,
    /// An Apple TV of the account's that is set up to be woken: see
    /// `begin_tv_pairing`.
    pub tv_paired: bool,
    /// An Apple TV of the account's that this device can set up to be woken.
    pub tv_pairable: bool,
    /// Unix seconds when it was last reachable.
    pub last_seen: Option<i64>,
    /// While it is being woken, the stage: `network`, `push` or
    /// `notification`.
    pub waking: Option<String>,
    /// Why the last attempt to wake it failed.
    pub wake_failed: Option<String>,
    /// Plays from the same library, so music can be handed between the two.
    pub same_library: bool,
    pub state: PlayState,
    pub title: Option<String>,
    pub artist: Option<String>,
    /// `artist` with each artist it credits linked, where this library has
    /// the track; empty when nothing is playing.
    pub artist_credit: Vec<CreditPart>,
    pub album: Option<String>,
    /// This library's row for what it is playing, when it has one: for its
    /// artwork and its heart.
    pub track_id: Option<i64>,
    pub album_id: Option<i64>,
    /// Where the playhead is as this is published, run on from the report
    /// while it is playing. The client runs it on from arrival in turn; a raw
    /// report would rewind each time the list is published again for some
    /// other device's change.
    pub position_ms: u64,
    pub duration_ms: u64,
    /// Why it cannot be reached, for a device found but not connected or
    /// the one being controlled while it is out of reach.
    pub problem: Option<String>,
}

/// A UPnP renderer on the network: an amplifier or streamer that plays a
/// file it is handed a URL to.
#[derive(Debug, Clone, PartialEq)]
pub struct RendererInfo {
    pub udn: String,
    pub name: String,
    pub manufacturer: String,
    pub model: String,
    /// Takes the next track before this one ends, so albums play without gaps.
    pub gapless: bool,
    /// Playing or paused when last asked, by whatever drives it. Picking it
    /// takes it over.
    pub busy: bool,
}

/// What the device in view plays through: this one's outputs, or those of the
/// device it controls, as that device published them.
#[derive(Debug, Clone, PartialEq)]
pub struct OutputsInfo {
    /// The device they belong to, by name, when it is another one.
    pub owner: Option<String>,
    /// Its own audio devices: on a phone, the route the system chose.
    pub devices: Vec<OutputInfo>,
    pub renderers: Vec<OutputInfo>,
    pub current: OutputChoice,
    /// The volume of the renderer it plays to, when it has one.
    pub volume: Option<u8>,
    /// Its EQ presets, and whether processing is on there (always, from
    /// apps that make a device flat instead).
    pub profiles: Vec<String>,
    pub dsp_enabled: bool,
}

/// One output: an audio device by name, or a renderer by UDN.
#[derive(Debug, Clone, PartialEq)]
pub struct OutputInfo {
    pub id: String,
    pub name: String,
    /// How it is connected: `usb`, `bluetooth`, `upnp` and the rest.
    pub kind: String,
    /// A renderer's make and model.
    pub detail: String,
    /// Playing or paused for something else.
    pub busy: bool,
    /// The EQ preset it was set from.
    pub preset: Option<String>,
    /// Its EQ is no preset as saved; with no preset and not this, it is flat.
    pub unsaved: bool,
}

/// An output to play through.
#[derive(Debug, Clone, PartialEq)]
pub enum OutputChoice {
    /// The system's default output.
    Default,
    Device {
        name: String,
    },
    Renderer {
        udn: String,
    },
}

impl From<koan_core::remote::outputs::OutputChoice> for OutputChoice {
    fn from(c: koan_core::remote::outputs::OutputChoice) -> Self {
        use koan_core::remote::outputs::OutputChoice as C;
        match c {
            C::Default => Self::Default,
            C::Device { name } => Self::Device { name },
            C::Renderer { udn } => Self::Renderer { udn },
        }
    }
}

impl From<OutputChoice> for koan_core::remote::outputs::OutputChoice {
    fn from(c: OutputChoice) -> Self {
        match c {
            OutputChoice::Default => Self::Default,
            OutputChoice::Device { name } => Self::Device { name },
            OutputChoice::Renderer { udn } => Self::Renderer { udn },
        }
    }
}

impl OutputsInfo {
    pub(crate) fn of(owner: Option<String>, o: koan_core::remote::outputs::LinkOutputs) -> Self {
        let output = |o: koan_core::remote::outputs::LinkOutput| OutputInfo {
            id: o.id,
            name: o.name,
            kind: o.kind,
            detail: o.detail,
            busy: o.busy,
            preset: o.preset,
            unsaved: o.unsaved,
        };
        Self {
            owner,
            devices: o.devices.into_iter().map(output).collect(),
            renderers: o.renderers.into_iter().map(output).collect(),
            current: o.current.into(),
            volume: o.volume,
            profiles: o.profiles,
            dsp_enabled: o.dsp_enabled,
        }
    }
}

/// The renderer this koan is playing to in place of its own output.
#[derive(Debug, Clone, PartialEq)]
pub struct RendererOutput {
    pub udn: String,
    pub name: String,
    /// 0–100, when the renderer has a volume control.
    pub volume: Option<u8>,
    /// Why the last track was skipped there, until one plays.
    pub problem: Option<String>,
}

/// What the server this app signs in to turned out to be, and what it and
/// this device offer. Settings shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct ConnectionInfo {
    /// The server this device signs in to, while it has an account there.
    pub signed_in_to: Option<String>,
    /// OpenSubsonic's `type`: `koan`, `navidrome`. `None` from an older
    /// server, or before one has answered.
    pub server_kind: Option<String>,
    pub server_version: Option<String>,
    pub open_subsonic: bool,
    /// Each extension and the versions the server offers, e.g. `koanLink 1`.
    pub extensions: Vec<ServerExtension>,
    /// The server can pass commands between this account's devices.
    pub devices: bool,
    /// The link to the server is up.
    pub linked: bool,
    /// The port this device listens on for others on the network, while it
    /// is discoverable.
    pub listening_port: Option<u16>,
    /// iOS has not let this app onto the local network, so nothing there can
    /// be found or reached until the person allows it in Settings.
    pub local_network_blocked: bool,
    /// This device, as others see it.
    pub this_device: String,
    /// The server lets this device be shared with other accounts on it.
    pub sharing: bool,
    /// The accounts this device is shared with.
    pub shared_with: Vec<String>,
    /// Why the server refused the last change to them.
    pub share_error: Option<String>,
    /// The server's other accounts, to share with.
    pub share_accounts: Vec<String>,
    /// The library is narrowed to what can play here: turned on by hand, or
    /// the server out of reach.
    pub offline: bool,
    /// Turned on by hand, rather than by the server being out of reach.
    pub offline_manual: bool,
    /// Nothing can be fetched now: offline mode, or no connection to the
    /// server at all (`koan_core::remote::offline::out_of_reach`). A track
    /// not on this device does not play, and a queued download waits.
    pub out_of_reach: bool,
    /// The server can sign a device without a keyboard in, once someone here
    /// approves it.
    pub pairing: bool,
    /// The account's scrobbling can be set up from here
    /// (`koanScrobbling`).
    pub scrobbling: bool,
    /// The server refused the stored credential (a revoked API key, a changed
    /// password) when it was last used, and has not accepted it since.
    pub sign_in_refused: bool,
    /// Whether this device can use its server, for the banner the apps show
    /// on every page while it cannot.
    pub standing: ServerStanding,
    /// Why this device cannot make a share link, for the share actions'
    /// tooltip; `None` when it can. Signed out with a purely local library
    /// and not sharing it, there is no server to give a link out on.
    pub share_links_unavailable: Option<String>,
    /// The servers devices on this network are signed in to, announced over
    /// Bonjour: what a device not signed in yet offers to sign in to.
    pub nearby_servers: Vec<NearbyServer>,
    /// The last command to another device that did not simply arrive.
    pub command_notice: Option<CommandNotice>,
    /// Who is connected to this device and whom it is connected to: see
    /// `koan_core::remote::connections`.
    pub connections: Vec<ConnectedInfo>,
    /// Devices disconnected from Settings, held off until allowed back.
    pub held: Vec<HeldInfo>,
}

/// See `koan_core::helpers::ServerStanding`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerStanding {
    Fine,
    SignedOut,
    Refused,
    Unreachable,
}

impl From<helpers::ServerStanding> for ServerStanding {
    fn from(s: helpers::ServerStanding) -> Self {
        match s {
            helpers::ServerStanding::Fine => Self::Fine,
            helpers::ServerStanding::SignedOut => Self::SignedOut,
            helpers::ServerStanding::Refused => Self::Refused,
            helpers::ServerStanding::Unreachable => Self::Unreachable,
        }
    }
}

/// A device disconnected from Settings and held off.
#[derive(Debug, Clone, PartialEq)]
pub struct HeldInfo {
    /// What `allow_held` takes.
    pub addr: String,
    /// Its name, when it proved who it is.
    pub name: Option<String>,
}

/// A connection to this device or from it.
#[derive(Debug, Clone, PartialEq)]
pub struct ConnectedInfo {
    /// What `end_connection` takes: only a connection on the network to this
    /// device has one.
    pub key: Option<u64>,
    /// Through the server, rather than on the local network.
    pub via_server: bool,
    /// The other end can control this device.
    pub inbound: bool,
    /// The device's name, or the server's or a stranger's address.
    pub name: String,
    /// The address on the network, which `devices.refused` takes.
    pub addr: Option<String>,
    /// It proved it is one of the account's devices.
    pub own: bool,
    /// It proved it is a device another account shares: that account.
    pub owner: Option<String>,
    /// Unix seconds. `None` where this device cannot know.
    pub since: Option<i64>,
}

/// A server another device on this network announced it is signed in to.
#[derive(Debug, Clone, PartialEq)]
pub struct NearbyServer {
    pub url: String,
    /// The devices that announced it, by name.
    pub devices: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ServerExtension {
    pub name: String,
    pub versions: Vec<i64>,
}

/// What a command acts on, named rather than resolved: the engine reads an
/// album's, an artist's or a playlist's tracks on the command lane, in turn
/// with every other command, so a client never waits on that read before its
/// command takes its place. An artist's tracks come in release order, by
/// date across every kind of record (`queries::tracks_for_artist`).
#[derive(Debug, Clone)]
pub enum TrackSet {
    Tracks { ids: Vec<i64> },
    Album { id: i64 },
    Artist { id: i64 },
    Playlist { id: i64 },
}

/// Where in the queue tracks go. `Next` and `AppendAndPlay` are read against
/// the queue as the player applies them, never against a client's copy.
#[derive(Debug, Clone)]
pub enum Placement {
    /// Replace the queue and play from `start_at` (the first track by
    /// default), or `shuffled` into a random order from its top, with shuffle
    /// play and repeat off.
    Replace {
        start_at: Option<u32>,
        shuffled: bool,
    },
    /// Append; playback starts if the player was stopped.
    Append,
    /// Append and play the first of them.
    AppendAndPlay,
    /// After the playing track, or appended when nothing is playing.
    Next,
    /// After this queue item.
    After { queue_item_id: String },
}
