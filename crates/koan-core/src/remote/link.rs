//! A koan client's standing connection to the koan server it syncs from.
//!
//! The server can then act on the client: play a list of tracks on a phone, or
//! pause it. Subsonic has no way for a server to reach a client, so this is a
//! koan extension: a WebSocket at `/rest/koanLink`, authenticated like every
//! other `/rest` call, carrying [`LinkCommand`]s as JSON text frames from the
//! server. Track ids are the server's, which a synced client holds as each
//! track's `remote_id`.

use std::collections::HashMap;
use std::os::fd::RawFd;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};
use serde::{Deserialize, Serialize};

use crate::config::{self, Config};
use crate::helpers::{subsonic_auth, subsonic_client};
use crate::player::state::QueueMode;
use crate::remote::client::SubsonicAuth;
use crate::remote::dial::{self, DialError, Socket};
use crate::remote::download::API_TIMEOUT;
pub use crate::remote::outputs::{LinkOutput, LinkOutputs, OutputChoice};
use crate::remote::profile;
use crate::remote::wire::{self, Waker};

/// What a server asks a linked client to do.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum LinkCommand {
    /// Replace the queue with these tracks and play from `start_at`,
    /// `position_ms` into it — or load it there paused, when `paused`.
    #[serde(rename_all = "camelCase")]
    Play {
        track_ids: Vec<String>,
        #[serde(default)]
        start_at: u32,
        #[serde(default, skip_serializing_if = "is_zero")]
        position_ms: u64,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        paused: bool,
        /// Sent by a device handing its music over. One that receives it
        /// while controlling another device takes control back: the music
        /// is here now, so this device is what the person is listening to.
        /// A plain play leaves control alone, so two devices can still
        /// control each other on purpose.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        handoff: bool,
        /// Whether to reset the play mode, as a play from a play button
        /// does. Absent, the modes are kept.
        #[serde(default, skip_serializing_if = "QueueMode::is_keep")]
        mode: QueueMode,
    },
    /// Append these tracks to the queue, and with `play` start the first of
    /// them. A device that does not know `play` only appends.
    #[serde(rename_all = "camelCase")]
    Enqueue {
        track_ids: Vec<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        play: bool,
    },
    /// Insert these tracks after the current one.
    #[serde(rename_all = "camelCase")]
    PlayNext {
        track_ids: Vec<String>,
    },
    /// Take every queue entry for these tracks out of the queue.
    #[serde(rename_all = "camelCase")]
    Remove {
        track_ids: Vec<String>,
    },
    Clear,
    /// Pull what the server has changed: library, favourites and playlists.
    /// The library is walked only if the server says it moved, unless `full`,
    /// which walks it regardless.
    Sync {
        #[serde(default)]
        full: bool,
    },
    /// Delete the downloaded copies of these tracks, so the next play fetches
    /// them again: for a copy that was cached while the server's was bad.
    #[serde(rename_all = "camelCase")]
    Evict {
        track_ids: Vec<String>,
    },
    /// Play this track: from where it sits in the queue, or slotted in after
    /// the current one when the queue does not hold it.
    #[serde(rename_all = "camelCase")]
    JumpTo {
        track_id: String,
    },
    #[serde(rename_all = "camelCase")]
    Seek {
        position_ms: u64,
    },
    Pause,
    Resume,
    Next,
    Previous,
    /// Play this queue entry, by the id the device reported it under. Unlike
    /// `JumpTo` it names one entry of a track queued twice, and reaches a file
    /// only that device has.
    PlayItem {
        id: String,
    },
    RemoveItems {
        ids: Vec<String>,
    },
    /// Move these queue entries before or after `target`, in the order given.
    MoveItems {
        ids: Vec<String>,
        target: String,
        after: bool,
    },
    /// Insert these tracks after the queue entry `after`.
    #[serde(rename_all = "camelCase")]
    Insert {
        track_ids: Vec<String>,
        after: String,
    },
    Undo,
    Redo,
    /// Turn shuffle on or off. The queue keeps its order; shuffle picks
    /// which track yet to play this pass plays next.
    Shuffle {
        on: bool,
    },
    /// What follows a track at its end: `off`, `queue` or `one`.
    Repeat {
        mode: crate::player::state::Repeat,
    },
    /// Set the sleep timer, or with none cancel it.
    SleepTimer {
        timer: Option<crate::player::state::SleepTimer>,
    },
    /// Send this device's queue and playhead to the device `to`, as a `play`,
    /// and pause here. The device holding the queue does it, so taking music
    /// from another device and sending it there are one command.
    HandOff {
        to: String,
    },
    /// The account's other devices, as they are now. News rather than a
    /// command: sent whenever one of them changes, to links that asked for it.
    Devices {
        devices: Vec<LinkDevice>,
    },
    /// The public keys the account's devices, and devices shared with it,
    /// prove themselves with on the local network (`koanDeviceKeys`). News,
    /// as `Devices` is: sent when a device that registered a key links, and
    /// whenever the account's keys change. From the server alone, never from
    /// the network: it is what the network's claims are checked against.
    DeviceKeys {
        keys: Vec<LinkDeviceKey>,
    },
    /// The accounts this device lets control it. News, as `Devices` is: sent
    /// when it links and whenever the list changes.
    Shares {
        grantees: Vec<String>,
        /// Why the last request to share or stop sharing was refused.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        /// Every account on the server, to choose from.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        accounts: Vec<String>,
    },
    /// `command`, sent by another account this device is shared with: run as
    /// that account's request, from the playback set (`allowed_playback`).
    Shared {
        command: Box<LinkCommand>,
    },
    /// `device` was forgotten: drop it, however it was last heard of. News,
    /// as `Devices` is.
    Forgotten {
        device: String,
    },
    /// Where the server's library is, as `koanChanges` names it. News, as
    /// `Devices` is, to a link that asked for it (`library=1`): sent when it
    /// opens and whenever the library moves. A device whose copy is of that
    /// version has nothing to do; any other asks what changed since its own
    /// (`helpers::follow_library`), so one lost, repeated or late does no
    /// harm.
    LibraryVersion {
        version: String,
    },
    /// How far the server has got in what it gathers about artists and albums,
    /// as `koanGatheredChanges` names it. To a link that asked (`gathered=1`),
    /// and otherwise as `LibraryVersion`.
    GatheredVersion {
        version: String,
    },
    /// The account's play history on the server moved: a play recorded or
    /// forgotten on one of its devices. The device reads what changed
    /// (`remote::history::sync`).
    HistoryChanged,
    /// The account's EQ profiles kept everywhere moved on the server: one
    /// changed or deleted on another of its devices. The device reads what
    /// changed (`remote::dsp_sync::sync`).
    DspProfilesChanged,
    /// Play through this output from now on, carrying on from where the music
    /// is, as the device's own output menu would.
    SetOutput {
        output: OutputChoice,
    },
    /// List the outputs again, and publish them if they moved: a controller
    /// has opened its output menu. Cheap, and answered by the link state.
    RefreshOutputs,
    /// The volume of the renderer the device plays to, 0–100.
    SetRendererVolume {
        #[cfg_attr(test, schemars(range(max = 100)))]
        volume: u8,
    },
    /// Play the output `device` through the DSP profile `profile`, or
    /// untouched with `None`. A renderer is named by its UDN.
    SetPreset {
        device: String,
        profile: Option<String>,
    },
    /// Send this device's audio levels (`LinkReport::Levels`) while `on`: a
    /// controller has playing bars on screen. A device on the same network may
    /// ask; levels say no more than the now-playing it already sees.
    WatchLevels {
        on: bool,
    },
    /// A frame of the levels of `from`, a device this one watches, relayed by
    /// the server. News, like `Devices`.
    Levels {
        from: String,
        f: crate::remote::levels::Frame,
    },
    /// The device `from` answered the command this device sent it under
    /// `ack`: see `remote::acks`. Relayed by the server; news, like `Levels`.
    Acked {
        from: String,
        ack: u64,
        outcome: crate::remote::acks::AckOutcome,
    },
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl LinkCommand {
    /// Which command this is, with nothing of what it carries: for the log,
    /// where a stranger's could be as long as it likes.
    pub fn kind(&self) -> String {
        use std::fmt::Write;
        /// Takes what is written up to the end of the first word.
        struct FirstWord(String);
        impl Write for FirstWord {
            fn write_str(&mut self, s: &str) -> std::fmt::Result {
                let end = s.find(|c: char| !c.is_alphanumeric());
                self.0.push_str(&s[..end.unwrap_or(s.len())]);
                end.map_or(Ok(()), |_| Err(std::fmt::Error))
            }
        }
        let mut word = FirstWord(String::new());
        let _ = write!(word, "{self:?}");
        word.0
    }

    /// What a device that is not this account's may have it do: play, pause,
    /// skip and seek, change the queue, jump, set the volume and the sleep
    /// timer, choose the output and the preset, and move the music here or
    /// away. What it asks for runs as the asker's request, never with this
    /// account's powers: nothing here changes the library, the config beyond
    /// the output in use, or the account's favourites, playlists or history,
    /// and a track it names that the library lacks is not synced for (see
    /// `CommandSource`).
    /// For a device shared with another account, and one on the local network
    /// under Full control.
    pub fn allowed_playback(&self) -> bool {
        match self {
            Self::Play { .. }
            | Self::Enqueue { .. }
            | Self::PlayNext { .. }
            | Self::Remove { .. }
            | Self::Clear
            | Self::JumpTo { .. }
            | Self::Seek { .. }
            | Self::Pause
            | Self::Resume
            | Self::Next
            | Self::Previous
            | Self::PlayItem { .. }
            | Self::RemoveItems { .. }
            | Self::MoveItems { .. }
            | Self::Insert { .. }
            | Self::Undo
            | Self::Redo
            | Self::Shuffle { .. }
            | Self::Repeat { .. }
            | Self::SleepTimer { .. }
            | Self::HandOff { .. }
            | Self::SetOutput { .. }
            | Self::RefreshOutputs
            | Self::SetRendererVolume { .. }
            | Self::SetPreset { .. }
            | Self::WatchLevels { .. } => true,
            // The library, and the server's own news.
            Self::Sync { .. }
            | Self::Evict { .. }
            | Self::Devices { .. }
            | Self::DeviceKeys { .. }
            | Self::Shares { .. }
            | Self::Shared { .. }
            | Self::Forgotten { .. }
            | Self::LibraryVersion { .. }
            | Self::GatheredVersion { .. }
            | Self::HistoryChanged
            | Self::DspProfilesChanged
            | Self::Levels { .. }
            | Self::Acked { .. } => false,
        }
    }

    /// How a command from a device on the local network runs here, if at
    /// all: with `full` control (this device's setting) the playback set, as
    /// `Nearby`; without, a stranger's narrower set, as `Stranger`.
    pub fn from_the_network(&self, full: bool) -> Option<CommandSource> {
        if full {
            self.allowed_playback().then_some(CommandSource::Nearby)
        } else {
            self.allowed_nearby().then_some(CommandSource::Stranger)
        }
    }

    /// Whether a client may have the server relay this to another device:
    /// the commands one device gives another. The server's own news (the
    /// device list, the device keys, shares, forgettings, history, where its
    /// library is) it alone
    /// originates; relayed, a forged copy would read as the server's. Levels
    /// go only between live links, by their own route. Exhaustive, so a new
    /// variant is relayable only once someone decides it is.
    pub fn relayable(&self) -> bool {
        match self {
            Self::Play { .. }
            | Self::Enqueue { .. }
            | Self::PlayNext { .. }
            | Self::Remove { .. }
            | Self::Clear
            | Self::Sync { .. }
            | Self::Evict { .. }
            | Self::JumpTo { .. }
            | Self::Seek { .. }
            | Self::Pause
            | Self::Resume
            | Self::Next
            | Self::Previous
            | Self::PlayItem { .. }
            | Self::RemoveItems { .. }
            | Self::MoveItems { .. }
            | Self::Insert { .. }
            | Self::Undo
            | Self::Redo
            | Self::Shuffle { .. }
            | Self::Repeat { .. }
            | Self::SleepTimer { .. }
            | Self::HandOff { .. }
            | Self::SetOutput { .. }
            | Self::RefreshOutputs
            | Self::SetRendererVolume { .. }
            | Self::SetPreset { .. } => true,
            Self::Devices { .. }
            | Self::DeviceKeys { .. }
            | Self::Acked { .. }
            | Self::Shares { .. }
            | Self::Shared { .. }
            | Self::Forgotten { .. }
            | Self::LibraryVersion { .. }
            | Self::GatheredVersion { .. }
            | Self::HistoryChanged
            | Self::DspProfilesChanged
            | Self::WatchLevels { .. }
            | Self::Levels { .. } => false,
        }
    }

    /// Only worth saying to a device that is there to hear it: sent over a
    /// live route or not at all, never queued for an absent device and never
    /// a push to wake one.
    pub fn live_only(&self) -> bool {
        match self {
            Self::Shared { command } => command.live_only(),
            cmd => matches!(cmd, Self::WatchLevels { .. } | Self::RefreshOutputs),
        }
    }

    /// Whether a device on the same network, which may belong to anyone, may
    /// send this under Playback only. Playback and the queue; nothing that touches the library or
    /// the files on disk.
    ///
    /// Where the sound goes is not playback: an output switch reaches into
    /// the room, and a preset into the config. Those are the account's own.
    ///
    /// Exhaustive, like `allowed_playback` and `relayable`, so a new variant
    /// is open to strangers on the network only once someone decides it is.
    pub fn allowed_nearby(&self) -> bool {
        match self {
            Self::Play { .. }
            | Self::Enqueue { .. }
            | Self::PlayNext { .. }
            | Self::Remove { .. }
            | Self::Clear
            | Self::JumpTo { .. }
            | Self::Seek { .. }
            | Self::Pause
            | Self::Resume
            | Self::Next
            | Self::Previous
            | Self::PlayItem { .. }
            | Self::RemoveItems { .. }
            | Self::MoveItems { .. }
            | Self::Insert { .. }
            | Self::Undo
            | Self::Redo
            | Self::Shuffle { .. }
            | Self::Repeat { .. }
            | Self::SleepTimer { .. }
            | Self::HandOff { .. }
            | Self::WatchLevels { .. } => true,
            Self::Sync { .. }
            | Self::Evict { .. }
            | Self::Devices { .. }
            | Self::DeviceKeys { .. }
            | Self::Forgotten { .. }
            | Self::LibraryVersion { .. }
            | Self::GatheredVersion { .. }
            | Self::HistoryChanged
            | Self::DspProfilesChanged
            | Self::Levels { .. }
            | Self::Acked { .. }
            | Self::SetOutput { .. }
            | Self::RefreshOutputs
            | Self::SetRendererVolume { .. }
            | Self::SetPreset { .. }
            | Self::Shares { .. }
            | Self::Shared { .. } => false,
        }
    }

    /// The server's ids for the tracks this command names, if any.
    pub fn track_ids(&self) -> &[String] {
        match self {
            Self::Play { track_ids, .. }
            | Self::Enqueue { track_ids, .. }
            | Self::PlayNext { track_ids }
            | Self::Remove { track_ids }
            | Self::Evict { track_ids }
            | Self::Insert { track_ids, .. } => track_ids,
            Self::JumpTo { track_id } => std::slice::from_ref(track_id),
            Self::Shared { command } => command.track_ids(),
            _ => &[],
        }
    }
}

/// Where a command came from, which decides what it may cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandSource {
    /// The signed-in server, or this person's own devices through it. The
    /// only source that may cost a sync.
    Account,
    /// Another account this device is shared with, through the server: the
    /// playback set (`allowed_playback`), as that account.
    Shared,
    /// A device on the local network, with this device set to Full control:
    /// the playback set, whoever is signed in there.
    Nearby,
    /// A device on the local network, with this device set to Playback only:
    /// a stranger's set (`allowed_nearby`), and a hand-off that stays on the
    /// network.
    Stranger,
}

/// A device's public key, as `LinkCommand::DeviceKeys` carries it.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkDeviceKey {
    /// The device's id.
    pub id: String,
    /// Base64 of its ML-DSA-65 public key, as SubjectPublicKeyInfo.
    pub key: String,
    /// The account it belongs to, for a device shared with this one's: `None`
    /// for the account's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
}

/// Whether `key` is a public key a device may register: one another device
/// would check a signature with (`remote::proof`).
pub fn valid_device_key(key: &str) -> bool {
    crate::remote::proof::read_public_key(key).is_some()
}

/// Another device on the same account, as the server sends it.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkDevice {
    /// The device's own id: stable across its reconnects.
    pub id: String,
    pub name: String,
    pub platform: String,
    /// Linked now. A device that is not is one iOS has suspended: a command
    /// wakes it, and music reaches it as a notification to tap.
    pub linked: bool,
    /// What it last reported, with the playhead placed as of sending. `None`
    /// until it has reported at all.
    pub state: Option<LinkState>,
    /// Unix seconds when it last held a link, for one that does not now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<i64>,
    /// Whether the server can wake it once it is not linked: it gave a push
    /// token, and the server has a push key. `None` from a server older than
    /// this, which listed an absent device only when it had a token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wakeable: Option<bool>,
    /// The account it belongs to, for a device another account shares: `None`
    /// for the account's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// It answers commands sent with an id, which the server relays: see
    /// `remote::acks`. False from a server or a device that predates that.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub acks: bool,
    /// An Apple TV's Companion pairing, which wakes it and starts koan there
    /// from a device on its network: see `remote::companion`. Only ever sent
    /// for the account's own devices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tv_pairing: Option<crate::remote::companion::Credential>,
}

impl LinkCommand {
    /// Every track id the command carries, for translating between the
    /// server's row ids and the uids it publishes.
    pub fn track_ids_mut(&mut self) -> Vec<&mut String> {
        match self {
            Self::Play { track_ids, .. }
            | Self::Enqueue { track_ids, .. }
            | Self::PlayNext { track_ids }
            | Self::Remove { track_ids }
            | Self::Evict { track_ids }
            | Self::Insert { track_ids, .. } => track_ids.iter_mut().collect(),
            Self::JumpTo { track_id } => vec![track_id],
            Self::Shared { command } => command.track_ids_mut(),
            Self::PlayItem { .. }
            | Self::RemoveItems { .. }
            | Self::MoveItems { .. }
            | Self::Undo
            | Self::Redo
            | Self::Shuffle { .. }
            | Self::Repeat { .. }
            | Self::SleepTimer { .. }
            | Self::HandOff { .. }
            | Self::Devices { .. }
            | Self::DeviceKeys { .. }
            | Self::Shares { .. }
            | Self::Forgotten { .. }
            | Self::LibraryVersion { .. }
            | Self::GatheredVersion { .. }
            | Self::HistoryChanged
            | Self::DspProfilesChanged
            | Self::WatchLevels { .. }
            | Self::Levels { .. }
            | Self::Acked { .. }
            | Self::SetOutput { .. }
            | Self::RefreshOutputs
            | Self::SetRendererVolume { .. }
            | Self::SetPreset { .. }
            | Self::Clear
            | Self::Sync { .. }
            | Self::Seek { .. }
            | Self::Pause
            | Self::Resume
            | Self::Next
            | Self::Previous => Vec::new(),
        }
    }
}

/// What a linked client tells the server about itself, as it changes.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkState {
    pub playing: bool,
    pub title: Option<String>,
    pub artist: Option<String>,
    #[serde(default)]
    pub album: Option<String>,
    /// Into the current track, as of when this was sent.
    #[serde(default)]
    pub position_ms: u64,
    #[serde(default)]
    pub duration_ms: u64,
    /// The queue, or the part of it around the current track when it is long.
    #[serde(default)]
    pub queue: Vec<LinkQueueEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub downloads: Vec<LinkDownload>,
    /// What the device can play through, for the device controlling it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outputs: Option<LinkOutputs>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shuffle: bool,
    #[serde(default, skip_serializing_if = "crate::player::state::Repeat::is_off")]
    pub repeat: crate::player::state::Repeat,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sleep: Option<crate::player::state::Sleep>,
    /// The sleep timer is fading playback out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sleep_fading: bool,
    /// How many seeks its player has answered since it started. A report whose
    /// count is past the one before a seek was sent says where that seek put
    /// the playhead. `None` from a device that predates this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seeks: Option<u64>,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkQueueEntry {
    /// The queue entry's own id on that device, for `playItem` and the rest.
    #[serde(default)]
    pub id: Option<String>,
    /// The server's id for the track; `None` for a file only this device has.
    pub track_id: Option<String>,
    pub title: String,
    pub artist: String,
    #[serde(default)]
    pub album: String,
    #[serde(default)]
    pub duration_ms: u64,
    pub current: bool,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkDownload {
    pub track_id: String,
    pub state: LinkDownloadState,
    pub written: u64,
    pub total: u64,
    pub rate: u64,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LinkDownloadState {
    Queued,
    Running,
    Done,
    Failed,
}

impl LinkState {
    /// Whether `self` says something `sent`, reported `elapsed` ago, did not.
    /// A playhead moving at one second per second is not news; a seek, however
    /// short, a pause, another track or an edited queue is.
    pub fn differs(&self, sent: &LinkState, elapsed: Duration) -> bool {
        let LinkState {
            playing,
            title,
            artist,
            album,
            position_ms: _,
            duration_ms,
            queue,
            downloads,
            outputs,
            shuffle,
            repeat,
            sleep,
            sleep_fading,
            seeks,
        } = self;
        if *playing != sent.playing
            || *title != sent.title
            || *artist != sent.artist
            || *album != sent.album
            || *duration_ms != sent.duration_ms
            || *outputs != sent.outputs
            || *shuffle != sent.shuffle
            || *repeat != sent.repeat
            || *sleep != sent.sleep
            || *sleep_fading != sent.sleep_fading
            || *seeks != sent.seeks
            || *queue != sent.queue
            || *downloads != sent.downloads
        {
            return true;
        }
        let expected = if sent.playing {
            sent.position_ms + elapsed.as_millis() as u64
        } else {
            sent.position_ms
        };
        self.position_ms.abs_diff(expected) > 3000
    }
}

/// The state a session last sent, and when the engine was last read for it.
#[derive(Default)]
pub(crate) struct SentState {
    sent: Option<(LinkState, Instant)>,
    /// The engine's change generation and the moment of the last read.
    read: Option<(u64, Instant)>,
}

impl SentState {
    /// The state to send, if it says something the last one did not. A
    /// session wakes far more often than the engine changes (levels arrive
    /// at the analyser's rate), so `read` runs only once the engine has moved,
    /// or once a second for a playhead drifting, which no signal announces.
    pub(crate) fn next(&mut self, read: impl FnOnce() -> LinkState) -> Option<LinkState> {
        let generation = crate::signal::engine_changed().generation();
        let unmoved = self
            .read
            .is_some_and(|(seen, at)| seen == generation && at.elapsed() < Duration::from_secs(1));
        if self.sent.is_some() && unmoved {
            return None;
        }
        self.read = Some((generation, Instant::now()));
        let now = read();
        if self
            .sent
            .as_ref()
            .is_some_and(|(s, at)| !now.differs(s, at.elapsed()))
        {
            return None;
        }
        self.sent = Some((now.clone(), Instant::now()));
        Some(now)
    }
}

/// A message from a client, up the same socket.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum LinkReport {
    State(LinkState),
    /// The push relay's handle for this device, so the server can wake it
    /// once iOS has suspended it and the socket is gone. Never the device
    /// token: see `remote::relay`.
    Push {
        handle: String,
    },
    /// A notification the person tapped: run the command the server kept
    /// under `id` for it.
    Claim {
        id: String,
    },
    /// Send `command` to the device `to` on the same account. `ack` asks the
    /// server to relay `to`'s answer: see `remote::acks`. A server that
    /// predates it ignores it.
    Command {
        to: String,
        command: LinkCommand,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ack: Option<u64>,
    },
    /// A command sent under `ack` has come off this device's link, before
    /// it is acted on: what tells the server the link is alive, however long
    /// the command then takes.
    Received {
        ack: u64,
    },
    /// This device's answer to a command sent to it under `ack`.
    Ack {
        ack: u64,
        outcome: crate::remote::acks::AckOutcome,
    },
    /// The relay's handle for a Live Activity showing the device `device`;
    /// `None` for both when the activity has ended.
    Activity {
        handle: Option<String>,
        device: Option<String>,
    },
    /// Who is at the other end of a connection made on the local network.
    Hello(LinkHello),
    /// Wake the device `to`, which is not linked: with a background push, or
    /// with `notify` a notification to tap, for when the push has not done it.
    Wake {
        to: String,
        #[serde(default)]
        notify: bool,
    },
    /// Let the account `grantee` control this device, or with `allow` false
    /// stop letting it. Only ever about the device sending it.
    Share {
        grantee: String,
        allow: bool,
    },
    /// Forget `device`, one of this account's that is not linked: its record
    /// and its push token. It is listed again if it links again.
    Forget {
        device: String,
    },
    /// A frame of this device's audio levels, while it is watched: see
    /// `LinkCommand::WatchLevels`. Sent at the analyser's rate, so short.
    Levels {
        f: crate::remote::levels::Frame,
    },
    /// Keep `pairing` for the account's Apple TV `device`, made by this
    /// device on the TV's network, or with `None` drop the one kept. The
    /// server hands it to the account's devices on `LinkDevice::tv_pairing`.
    TvPairing {
        device: String,
        pairing: Option<crate::remote::companion::Credential>,
    },
}

/// How a device introduces itself to one that connected to it over the local
/// network, before anything else.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkHello {
    pub id: String,
    pub name: String,
    pub platform: String,
    /// Which library it plays from, as `library_fingerprint` gives it; `None`
    /// when it is signed in to none. Two devices with the same one share track
    /// ids, so music can be handed between them.
    pub library: Option<String>,
    /// It answers commands sent with an id: see `remote::acks`. False from a
    /// device that predates that.
    #[serde(default)]
    pub acks: bool,
}

/// The server this client plays from, as something two devices can compare
/// without either saying its address to the network. Taken from the address
/// the server gives for itself, so devices that reach it at different
/// addresses agree; from the one typed here for a server that gives none.
pub fn library_fingerprint(cfg: &Config) -> Option<String> {
    let auth = subsonic_auth(cfg)?;
    let url = match cfg.remote.server_url.as_str() {
        "" => auth.base_url.as_str(),
        published => published,
    };
    let url = url.trim_end_matches('/').to_ascii_lowercase();
    Some(format!("{:x}", md5::compute(url.as_bytes())))
}

/// This device's push token, once the OS has issued one, and whether it is
/// the sandbox's. Set by the app; registered with the push relay, never sent
/// to a server.
static PUSH_TOKEN: Mutex<Option<(String, bool)>> = Mutex::new(None);

/// The relay's handle for this device, by server, and when it was last
/// checked against the store, which renews it at half its life.
static HANDLES: LazyLock<Mutex<HashMap<String, (String, Instant)>>> =
    LazyLock::new(Default::default);
const RECHECK_HANDLE: Duration = Duration::from_secs(24 * 60 * 60);

/// The relay's handle for the Live Activity in `ACTIVITY`: the server, the
/// activity's token, and the handle.
static ACTIVITY_HANDLE: Mutex<Option<(String, String, String)>> = Mutex::new(None);

/// Registrations with the relay under way, and when each last failed, by
/// what they register: a link asks again only after a while, not on every
/// frame, and one failing holds up no other.
static REGISTERING: LazyLock<Mutex<HashMap<String, Attempt>>> = LazyLock::new(Default::default);
/// Whether it is under way, and when it last failed.
type Attempt = (bool, Option<Instant>);
const RETRY_REGISTERING: Duration = Duration::from_secs(5 * 60);

/// Claims of tapped notifications waiting for a link: the claim, the server
/// it is for (`None` when the notification named none this device knows),
/// and when it was tapped.
static CLAIMS: Mutex<Vec<Claim>> = Mutex::new(Vec::new());
type Claim = (String, Option<String>, Instant);
/// The server keeps a claim this long (`clients::claims` on the server).
const CLAIM_LIFE: Duration = Duration::from_secs(10 * 60);

/// Run what a tapped notification was for: `id` is the claim it carried,
/// `from` the slot the relay stamped on it (`koan-from`), which names the
/// server it came through.
pub fn claim(id: String, from: Option<String>) {
    let server = from.and_then(|slot| crate::remote::relay::server_of_slot(&slot));
    CLAIMS.lock().push((id, server, Instant::now()));
    nudge();
    if let Some(up) = LINK.lock().as_ref() {
        up.waker.wake();
    }
}

/// The claims for a link to `server`. A claim goes to the server whose
/// notification carried it, and waits for a link to that server for as long
/// as the server keeps it.
fn take_claims(server: Option<&str>) -> Vec<Claim> {
    let mut taken = Vec::new();
    CLAIMS.lock().retain(|claim| {
        let (_, for_server, at) = claim;
        if at.elapsed() > CLAIM_LIFE {
            return false;
        }
        if for_server.as_deref().is_some_and(|s| Some(s) != server) {
            return true;
        }
        taken.push(claim.clone());
        false
    });
    taken
}

/// Forget every handle the relay gave this device: they were revoked.
pub fn forget_handles() {
    HANDLES.lock().clear();
    *ACTIVITY_HANDLE.lock() = None;
    REGISTERING.lock().clear();
}

/// Run `work`, a registration with the relay, off the link's thread, then
/// wake the link to send what came back. `key` names what it registers; a
/// `false` from `work` is a failure, and that registration is not tried
/// again for a while.
fn register_in_background(
    key: String,
    work: impl FnOnce() -> bool + Send + 'static,
    waker: Arc<Waker>,
) {
    {
        let mut registering = REGISTERING.lock();
        let entry = registering.entry(key.clone()).or_default();
        if entry.0 || entry.1.is_some_and(|at| at.elapsed() < RETRY_REGISTERING) {
            return;
        }
        entry.0 = true;
    }
    let _ = std::thread::Builder::new()
        .name("koan-push-relay".into())
        .spawn(move || {
            let worked = work();
            REGISTERING
                .lock()
                .insert(key, (false, (!worked).then(Instant::now)));
            waker.wake();
        });
}

/// A Live Activity on this device showing another: its push token, the device
/// it shows, and whether the token is the sandbox's. Registered with the push
/// relay, and the relay's handle sent up each link; `None` once the activity
/// has ended.
type ActivityToken = (String, String, bool);
static ACTIVITY: Mutex<Option<Option<ActivityToken>>> = Mutex::new(None);

/// Record this device's Live Activity, for the relay to register and the
/// server to update, or that there is none now.
pub fn set_activity(activity: Option<ActivityToken>) {
    *ACTIVITY.lock() = Some(activity);
    if let Some(up) = LINK.lock().as_ref() {
        up.waker.wake();
    }
}

/// A command as a push notification carries it: the same JSON as over the
/// link.
pub fn parse_command(json: &str) -> Result<LinkCommand, String> {
    serde_json::from_str(json).map_err(|e| e.to_string())
}

/// Record the push token the OS issued this app, and link now to register it.
pub fn set_push_token(token: String, sandbox: bool) {
    let changed = PUSH_TOKEN.lock().replace((token.clone(), sandbox)) != Some((token, sandbox));
    if changed {
        HANDLES.lock().clear();
        REGISTERING.lock().clear();
    }
    nudge();
    if let Some(up) = LINK.lock().as_ref() {
        up.waker.wake();
    }
}

/// How a client describes itself when it links.
#[derive(Debug, Clone)]
pub struct LinkIdentity {
    /// Shown to whoever picks a client to play on: "James's iPhone".
    pub name: String,
    /// `ios`, `macos` or `linux`.
    pub platform: String,
    /// Stable across restarts, so a reconnect replaces its own entry on the
    /// server rather than listing the device twice.
    pub device_id: String,
    /// Put before the names of the files this device keeps: its id and the
    /// devices it knows. Empty for the apps, the desktop app among them; the
    /// terminal UI shares their directory and is a device of its own.
    pub files: &'static str,
}

impl LinkIdentity {
    /// The apps' `files`: the native app on each platform, whose files and
    /// saved session carry no prefix.
    pub const APP_FILES: &'static str = "";
    /// The terminal UI's `files`.
    pub const TERMINAL_FILES: &'static str = "terminal-";

    /// Where this device's files live: the config directory.
    pub fn home(&self) -> std::path::PathBuf {
        config::config_dir()
    }

    /// This machine, named `name` or else by its hostname.
    pub fn this_device(name: Option<String>) -> Self {
        let (platform, label) = if cfg!(target_os = "ios") {
            ("ios", "iPhone")
        } else if cfg!(target_os = "tvos") {
            ("tvos", "Apple TV")
        } else if cfg!(target_os = "macos") {
            ("macos", "Mac")
        } else if cfg!(target_os = "android") {
            ("android", "Android")
        } else {
            ("linux", "Linux")
        };
        Self {
            name: name
                .filter(|n| !n.trim().is_empty())
                .or_else(hostname)
                .unwrap_or_else(|| label.to_string()),
            platform: platform.to_string(),
            device_id: this_device_id(),
            files: Self::APP_FILES,
        }
    }

    /// Who this process is to the server and the network: the identity it
    /// serves as once it has started serving (`devices::start`), else this
    /// machine's app. What sign-in, pairing and profiles are named and
    /// identified by, so a process that serves as the terminal UI or the
    /// desktop app presents itself as that. One that serves as nothing, such
    /// as `koan remote login`, is this machine's app.
    pub fn current() -> Self {
        crate::remote::devices::local()
            .map_or_else(|| Self::this_device(None), |local| local.identity.clone())
    }

    /// The terminal UI on this machine: named and kept apart from the app,
    /// which may be running beside it on the same config directory. `None`
    /// while another terminal UI on this machine is that device: two
    /// processes under one id would each take the other's place on the
    /// server and the network. A lock the filesystem cannot take at all (some
    /// network mounts) leaves this one the terminal device, unguarded, rather
    /// than a terminal that keeps no session.
    pub fn terminal() -> Option<Self> {
        static HELD: std::sync::OnceLock<std::fs::File> = std::sync::OnceLock::new();
        let dir = config::config_dir();
        match Self::beside_app(Self::TERMINAL_FILES, "terminal", &HELD, &dir, &dir) {
            Ok(identity) => Some(identity),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => None,
            Err(e) => {
                log::warn!(
                    "the terminal device's lock could not be taken ({e}); going on without it"
                );
                let app = Self::this_device(None);
                Some(Self {
                    name: format!("{} (terminal)", app.name),
                    device_id: file_device_id(
                        &dir.join(format!("{}device-id", Self::TERMINAL_FILES)),
                    ),
                    files: Self::TERMINAL_FILES,
                    ..app
                })
            }
        }
    }

    /// The desktop app: this machine's app, with the files and saved session
    /// every app keeps in the config directory. It runs once per
    /// configuration (its single-instance lock), so it takes no device lock.
    pub fn desktop() -> Self {
        Self::this_device(None)
    }

    /// A device of its own on this config directory: its files carry
    /// `files` as a prefix and live in `dir`, its lock in `locks`, and its
    /// name says `kind`. The lock is held for as long as the process runs;
    /// the system lets go of it however the process ends.
    fn beside_app(
        files: &'static str,
        kind: &str,
        held: &'static std::sync::OnceLock<std::fs::File>,
        dir: &std::path::Path,
        locks: &std::path::Path,
    ) -> std::io::Result<Self> {
        if held.get().is_none() {
            std::fs::create_dir_all(dir)?;
            std::fs::create_dir_all(locks)?;
            let lock = std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(locks.join(format!("{files}device.lock")))?;
            lock.try_lock().map_err(std::io::Error::from)?;
            let _ = held.set(lock);
        }
        let app = Self::this_device(None);
        Ok(Self {
            name: format!("{} ({kind})", app.name),
            device_id: file_device_id(&dir.join(format!("{files}device-id"))),
            files,
            ..app
        })
    }
}

/// What this device offers whatever controls it: who it is, what it is doing,
/// and what to do with a command. The link to the server and the connections
/// made on the local network all serve the same one.
#[derive(Clone)]
pub struct Local {
    pub identity: LinkIdentity,
    pub state: Arc<dyn Fn() -> LinkState + Send + Sync>,
    /// Act on a command. With a `Pending`, the sender waits for the answer:
    /// finish it with the outcome once the command has been acted on.
    pub on_command:
        Arc<dyn Fn(LinkCommand, CommandSource, Option<crate::remote::acks::Pending>) + Send + Sync>,
}

/// Keep a link open to the configured server for as long as the process runs,
/// handing each command to `on_command` on the link's own thread, and telling
/// the server what `state` says whenever it changes: which of a person's
/// devices is the one playing is how the server picks where to send music.
///
/// Reads the config before every attempt, so signing in later links without a
/// restart. Links only to a server whose profile says it can: Navidrome has no
/// such endpoint.
pub fn spawn(local: Local) {
    std::thread::Builder::new()
        .name("koan-link".into())
        .spawn(move || run(local))
        .expect("failed to spawn the link thread");
}

const RETRY_MIN: Duration = Duration::from_secs(2);
const RETRY_MAX: Duration = Duration::from_secs(60);

/// Moved at every sign-in and sign-out. A link opened under an earlier one
/// is the last account's, and closes, to open again as whoever is signed in.
static SIGN_IN: AtomicU64 = AtomicU64::new(0);

/// The account changed: close the link that is up, which was opened for the
/// last one, and link again now as the new one. A link carries an account's
/// news, its device keys among them, and none of it is the next account's.
pub fn relink() {
    SIGN_IN.fetch_add(1, Ordering::SeqCst);
    if let Some(up) = LINK.lock().as_ref() {
        up.waker.wake();
    }
    redial();
}

fn run(local: Local) {
    let mut wait = RETRY_MIN;
    loop {
        crate::quiet::wait_until_linkable();
        // Before the config is read: a sign-in after this closes the link
        // about to open with what it read.
        let signed_in = SIGN_IN.load(Ordering::SeqCst);
        let cfg = Config::cached();
        let Some(auth) = subsonic_auth(&cfg) else {
            rest(RETRY_MAX);
            continue;
        };
        let attempt = Arc::new(dial::Attempt::default());
        *DIALLING.lock() = Some(attempt.clone());
        let asked = auth.clone();
        let probed = attempt
            .run(API_TIMEOUT, move || probe(&asked))
            .unwrap_or_else(|e| {
                log::info!("link: {}: asking what it is: {e}", auth.base_url);
                Probed::Silent
            });
        let (keeps_keys, account, library) = match probed {
            Probed::Links {
                keeps_keys,
                account,
                library,
            } => (keeps_keys, account, library),
            Probed::Left => continue,
            // Asked again when the sign-in changes.
            Probed::NoLink => {
                rest(RETRY_MAX);
                continue;
            }
            Probed::Silent => {
                wait = pause(wait);
                continue;
            }
        };

        // What this device proves itself with on the local network, registered
        // against the API key the link signs in with. A server that predates
        // device keys ignores it.
        let device_key = crate::remote::proof::public_key().unwrap_or_default();
        let opened = connect(&attempt, &auth, &local.identity, &device_key);
        *DIALLING.lock() = None;
        match opened {
            Ok((mut socket, fd)) => {
                log::info!("link: connected to {}", auth.base_url);
                // The server is answering: downloads waiting out an outage
                // against it need not wait for their backoff to find out.
                if let Some(client) = crate::helpers::subsonic_client(&cfg) {
                    client.outage().retry_now();
                }
                wait = RETRY_MIN;
                let as_whom = SignedIn {
                    generation: signed_in,
                    account,
                    device_key,
                    keeps_keys,
                };
                if let Err(e) = serve(&mut socket, fd, &local, as_whom, library) {
                    log::info!("link: closed: {e}");
                }
                *LINK.lock() = None;
                crate::remote::devices::set_linked(false);
            }
            Err(Unlinked::GivenUp(e)) => log::info!("link: {e}"),
            Err(Unlinked::Failed(e)) => {
                log::warn!("link: {e}");
                // Asked again before the next attempt: the server may have
                // been replaced by one that does not link. Not after a link
                // that simply dropped, which is every time iOS suspends the
                // app: re-asking then would put two round trips in front of
                // every reconnect.
                profile::forget();
            }
        }
        wait = pause(wait);
    }
}

/// Wait `wait` before the next attempt, or less if nudged. What to wait after
/// that one.
fn pause(wait: Duration) -> Duration {
    if rest(wait) {
        RETRY_MIN
    } else {
        (wait * 2).min(RETRY_MAX)
    }
}

/// What the server a link would open to is.
#[derive(Debug, PartialEq)]
enum Probed {
    Links {
        /// `ServerProfile::keeps_device_keys`.
        keeps_keys: bool,
        /// `proof::account_of`.
        account: Option<String>,
        /// `library_fingerprint`.
        library: Option<String>,
    },
    /// It is not one that links.
    NoLink,
    /// It did not answer.
    Silent,
    /// This device signs in as somebody else by now.
    Left,
}

/// Ask the server `auth` signs in to what it is, and only then work out which
/// account and library the link is for: they are known by the address the
/// server gives for itself, which the probe may be the first to learn. Under
/// the address typed, the account's keys would be kept where nothing looks.
fn probe(auth: &SubsonicAuth) -> Probed {
    let keeps_keys = match profile::for_auth(auth) {
        Some(p) if p.links() => p.keeps_device_keys(),
        Some(_) => return Probed::NoLink,
        None => return Probed::Silent,
    };
    let cfg = Config::cached();
    if subsonic_auth(&cfg).as_ref() != Some(auth) {
        return Probed::Left;
    }
    Probed::Links {
        keeps_keys,
        account: crate::remote::proof::account_of(&cfg),
        library: library_fingerprint(&cfg),
    }
}

static NUDGE: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

/// Try to link again now, rather than when the backoff runs out.
///
/// For an app coming back to the foreground: iOS suspends a backgrounded app,
/// its link dies with it, and the retry it was sleeping towards can be a minute
/// away. Does nothing to a link that is up.
pub fn nudge() {
    *NUDGE.0.lock() = true;
    NUDGE.1.notify_all();
}

/// The attempt to link that is under way.
static DIALLING: Mutex<Option<Arc<dial::Attempt>>> = Mutex::new(None);

/// How long an attempt is too young for [`redial_stale`] to drop. Coming to
/// the front is told up to three times over, within moments.
const FRESH: Duration = Duration::from_secs(2);

/// [`redial`], sparing an attempt that has only just begun: for the app
/// coming back, perhaps from being suspended.
pub fn redial_stale() {
    let fresh = matches!(&*DIALLING.lock(), Some(a) if a.younger_than(FRESH));
    if fresh { nudge() } else { redial() }
}

/// [`nudge`], for when an attempt under way is out of date too: the network
/// is another one, or somebody else is signed in. It is dropped and made
/// again, rather than waited out on a connection that may be dead.
pub fn redial() {
    // First, so that the attempt ending finds the nudge.
    nudge();
    if let Some(attempt) = DIALLING.lock().take() {
        attempt.give_up();
    }
}

/// Wait `d`, or less if nudged. True when nudged.
fn rest(d: Duration) -> bool {
    let mut nudged = NUDGE.0.lock();
    if !*nudged {
        NUDGE.1.wait_for(&mut nudged, d);
    }
    std::mem::replace(&mut *nudged, false)
}

/// Close the link, if it is up: the app has nothing to keep it open for.
pub fn hang_up() {
    if let Some(up) = LINK.lock().as_ref() {
        up.waker.wake();
    }
}

/// The link while it is up: what waits to go up it, and how to wake it.
struct Up {
    waker: Arc<Waker>,
    outbox: Vec<LinkReport>,
}

static LINK: Mutex<Option<Up>> = Mutex::new(None);

/// Send `report` up the link. False when the link is down.
pub fn report(report: LinkReport) -> bool {
    let mut link = LINK.lock();
    let Some(up) = link.as_mut() else {
        return false;
    };
    up.outbox.push(report);
    up.waker.wake();
    true
}

/// What `f` reports, with a link up for it to go to.
#[cfg(test)]
pub(super) fn reported(f: impl FnOnce()) -> Vec<LinkReport> {
    *LINK.lock() = Some(Up {
        waker: Waker::new().unwrap(),
        outbox: Vec::new(),
    });
    f();
    LINK.lock().take().map(|up| up.outbox).unwrap_or_default()
}

/// Why a link did not open, for the log.
#[derive(Debug)]
enum Unlinked {
    /// By [`redial`], which says nothing about the server.
    GivenUp(String),
    Failed(String),
}

fn connect(
    attempt: &Arc<dial::Attempt>,
    auth: &SubsonicAuth,
    identity: &LinkIdentity,
    device_key: &str,
) -> Result<(Socket, RawFd), Unlinked> {
    let url = link_url(auth, identity, device_key).map_err(Unlinked::Failed)?;
    let mut socket = dial::open(attempt, &url, dial::LIMIT).map_err(|e| {
        let said = format!("{}: {e}", auth.base_url);
        match e {
            DialError::GivenUp(_) => Unlinked::GivenUp(said),
            _ => Unlinked::Failed(said),
        }
    })?;
    let fd = wire::prepare(socket.get_mut()).map_err(Unlinked::Failed)?;
    Ok((socket, fd))
}

/// `/rest/koanLink` with the same credentials every other call carries.
fn link_url(
    auth: &SubsonicAuth,
    identity: &LinkIdentity,
    device_key: &str,
) -> Result<String, String> {
    let base = if let Some(rest) = auth.base_url.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = auth.base_url.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        return Err(format!("not an http(s) server: {}", auth.base_url));
    };
    let mut query = auth.query().map_err(|e| e.to_string())?;
    for (k, v) in [
        ("client", identity.name.as_str()),
        ("platform", identity.platform.as_str()),
        ("device", identity.device_id.as_str()),
        // Send this link the account's other devices. A server that predates
        // them ignores it.
        ("devices", "1"),
        // Answer commands sent with an id. A server that predates it ignores
        // it, and relays none.
        ("acks", "1"),
        // Say where the library is, on linking and as it moves. A server that
        // predates it sends a `Sync` when it moves instead.
        ("library", "1"),
        // The same of what is gathered about artists and albums, for an app
        // that shows it.
        ("gathered", if crate::gathered::shown() { "1" } else { "" }),
        ("deviceKey", device_key),
    ] {
        if v.is_empty() {
            continue;
        }
        query.push('&');
        query.push_str(k);
        query.push('=');
        query.push_str(&percent_encode(v));
    }
    Ok(format!("{base}/rest/koanLink?{query}"))
}

fn serve(
    socket: &mut Socket,
    fd: RawFd,
    local: &Local,
    signed_in: SignedIn,
    library: Option<String>,
) -> Result<(), String> {
    let waker = Waker::new().map_err(|e| e.to_string())?;
    let watcher = waker.clone();
    wire::wake_on_engine_change(&waker);
    *LINK.lock() = Some(Up {
        waker: waker.clone(),
        outbox: Vec::new(),
    });
    crate::remote::devices::set_linked(true);
    let pushes = profile::current().is_some_and(|p| p.offers(profile::PUSH));
    let mut session = LinkSession {
        local,
        pushes,
        claimed: Vec::new(),
        sent: Default::default(),
        sent_push: None,
        sent_activity: None,
        waker: watcher,
        levels: None,
        signed_in,
        library,
    };
    let served = wire::drive(socket, fd, &waker, &mut session);
    // Claims sent down a link that then failed may not have arrived: they go
    // up the next one. One the server already ran claims nothing there.
    if served.is_err() {
        CLAIMS.lock().append(&mut session.claimed);
    }
    served
}

/// Whom a link was opened as.
struct SignedIn {
    /// `SIGN_IN` when the config it signed in with was read.
    generation: u64,
    /// The account, which the device keys it is sent are for
    /// (`proof::account_of`).
    account: Option<String>,
    /// The public key it registered; empty for a device with none.
    device_key: String,
    /// The server can keep such a key: `ServerProfile::keeps_device_keys`.
    keeps_keys: bool,
}

impl SignedIn {
    /// Whether `keys`, which the server lists, show that it would not have this
    /// device's: a new one is worth trying, but not on a server that takes none.
    fn refused(&self, keys: &[LinkDeviceKey]) -> bool {
        self.keeps_keys
            && !self.device_key.is_empty()
            && !keys
                .iter()
                .any(|k| k.owner.is_none() && k.key == self.device_key)
    }
}

struct LinkSession<'a> {
    local: &'a Local,
    /// The server offers `koanPush`, as probed before the link opened.
    pushes: bool,
    /// Claims sent on this link.
    claimed: Vec<Claim>,
    sent: SentState,
    sent_push: Option<String>,
    sent_activity: Option<Option<(String, String)>>,
    waker: Arc<Waker>,
    /// Set while the server says a device of the account is watching this
    /// one's levels. It counts the watchers; this link holds one watch.
    levels: Option<crate::remote::levels::Watch>,
    signed_in: SignedIn,
    /// The server it is linked to, as `library_fingerprint` gives it.
    library: Option<String>,
}

impl LinkSession<'_> {
    /// The relay's handles for this device and its Live Activity, to a server
    /// that pushes (`koanPush`): registered in the background the first time,
    /// sent once there are some. A server that does not push is given
    /// nothing.
    fn relay(&mut self, out: &mut Vec<LinkReport>) {
        let (Some(server), true) = (self.library.clone(), self.pushes) else {
            return;
        };
        let Some((token, sandbox)) = PUSH_TOKEN.lock().clone() else {
            return;
        };
        let held = HANDLES.lock().get(&server).cloned();
        if held
            .as_ref()
            .is_none_or(|(_, checked)| checked.elapsed() > RECHECK_HANDLE)
        {
            let server = server.clone();
            register_in_background(
                format!("device {server}"),
                move || match crate::remote::relay::handle_for(&server, &token, sandbox) {
                    Some(handle) => {
                        HANDLES.lock().insert(server, (handle, Instant::now()));
                        true
                    }
                    None => false,
                },
                self.waker.clone(),
            );
        }
        // A handle due a recheck is still sent while it runs: it opens for
        // weeks past it.
        let Some((handle, _)) = held else { return };
        if self.sent_push.as_ref() != Some(&handle) {
            out.push(LinkReport::Push {
                handle: handle.clone(),
            });
            self.sent_push = Some(handle);
        }
        let wanted = ACTIVITY.lock().clone();
        let shown = match wanted {
            None => return,
            Some(None) => None,
            Some(Some((token, device, _))) => match ACTIVITY_HANDLE.lock().clone() {
                Some((at, held, handle)) if at == server && held == token => Some((handle, device)),
                _ => {
                    let server = server.clone();
                    register_in_background(
                        format!("activity {server}"),
                        move || match crate::remote::relay::activity_handle(&server, &token) {
                            Some(handle) => {
                                *ACTIVITY_HANDLE.lock() = Some((server, token, handle));
                                true
                            }
                            None => false,
                        },
                        self.waker.clone(),
                    );
                    return;
                }
            },
        };
        if self.sent_activity.as_ref() != Some(&shown) {
            let (handle, device) = match shown.clone() {
                Some((h, d)) => (Some(h), Some(d)),
                None => (None, None),
            };
            out.push(LinkReport::Activity { handle, device });
            self.sent_activity = Some(shown);
        }
    }
}

impl wire::Session for LinkSession<'_> {
    fn outgoing(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        self.relay(&mut out);
        for claim in take_claims(self.library.as_deref()) {
            out.push(LinkReport::Claim {
                id: claim.0.clone(),
            });
            self.claimed.push(claim);
        }
        if let Some(up) = LINK.lock().as_mut() {
            out.append(&mut up.outbox);
        }
        if let Some(now) = self.sent.next(|| (self.local.state)()) {
            out.push(LinkReport::State(now));
        }
        if let Some(f) = self.levels.as_mut().and_then(|w| w.take()) {
            out.push(LinkReport::Levels { f });
        }
        out.iter()
            .filter_map(|r| serde_json::to_string(r).ok())
            .collect()
    }

    fn incoming(&mut self, text: &str) {
        let envelope = match crate::remote::acks::Envelope::parse(text) {
            Ok(envelope) => envelope,
            Err(e) => {
                log::warn!(
                    "link: not a command ({e}): {}",
                    crate::helpers::truncate_bytes(text, 200)
                );
                crate::remote::acks::refuse_unread(text, |ack, outcome| {
                    report(LinkReport::Received { ack });
                    report(LinkReport::Ack { ack, outcome });
                });
                return;
            }
        };
        if let Some(ack) = envelope.ack {
            report(LinkReport::Received { ack });
        }
        // Answered up this link, whichever thread finishes it.
        let Some((command, pending)) = crate::remote::acks::take(envelope, |ack, outcome| {
            report(LinkReport::Ack { ack, outcome });
        }) else {
            return;
        };
        match command {
            LinkCommand::Acked { from, ack, outcome } => {
                crate::remote::acks::resolve(ack, &from, outcome);
            }
            LinkCommand::Devices { devices } => {
                crate::remote::devices::set_account(devices, self.library.clone());
            }
            LinkCommand::DeviceKeys { keys } => {
                let refused = self.signed_in.refused(&keys);
                crate::remote::proof::keep(keys, self.signed_in.account.clone());
                if refused {
                    // `done` closes the link once there is another key, and
                    // the next one registers it.
                    crate::remote::proof::renew(&self.signed_in.device_key);
                }
            }
            LinkCommand::Shares {
                grantees,
                error,
                accounts,
            } => {
                crate::remote::devices::set_shares(grantees, error, accounts);
            }
            LinkCommand::Shared { command } => {
                // Checked by the server, and again here: this device decides
                // what another account may have it do.
                if command.allowed_playback() {
                    (self.local.on_command)(*command, CommandSource::Shared, pending);
                } else {
                    log::warn!("link: refused from a shared account: {command:?}");
                    if let Some(pending) = pending {
                        pending.finish(crate::remote::acks::AckOutcome::Refused {
                            reason: "not allowed from another account".into(),
                        });
                    }
                }
            }
            LinkCommand::Forgotten { device } => {
                crate::remote::devices::forgotten(&device);
            }
            LinkCommand::WatchLevels { on } => {
                self.levels = on.then(|| crate::remote::levels::feed().watch(&self.waker));
            }
            LinkCommand::Levels { from, f } => {
                crate::remote::levels::remote().received(&from, f);
            }
            cmd => (self.local.on_command)(cmd, CommandSource::Account, pending),
        }
    }

    fn done(&self) -> bool {
        !crate::quiet::may_link()
            || SIGN_IN.load(Ordering::SeqCst) != self.signed_in.generation
            // Another app on this machine can change the key they share.
            || crate::remote::proof::public_key().unwrap_or_default() != self.signed_in.device_key
    }
}

/// This library's tracks for the server's ids, in the order given, and
/// whether a sync ran to find them.
///
/// A koan server names a track by its uid, which this library adopted when it
/// synced the track; another server by the id it issued. A server can name a
/// track added since the last sync; if any are missing and `may_sync`, an
/// sync runs first, and whatever is still missing after it is left
/// out. An id a sync already failed to find does not start another for a
/// while: a command naming a track deleted on the server would otherwise sync
/// every time it arrived.
pub fn resolve_tracks(
    db: &crate::db::connection::Database,
    remote_ids: &[String],
    may_sync: bool,
) -> (Vec<i64>, bool) {
    let (found, synced) = resolve_each(db, remote_ids, may_sync);
    (found.into_iter().flatten().collect(), synced)
}

/// `resolve_tracks`, one answer per id asked for: `None` where it is still
/// missing.
pub fn resolve_each(
    db: &crate::db::connection::Database,
    remote_ids: &[String],
    may_sync: bool,
) -> (Vec<Option<i64>>, bool) {
    // One statement for the lot, in the order given: a command can name
    // every track in a library.
    let lookup = |db: &crate::db::connection::Database| {
        let mut found = vec![None; remote_ids.len()];
        let read = db
            .conn
            .prepare_cached(
                "SELECT j.key,
                        COALESCE((SELECT id FROM tracks WHERE uid = j.value),
                                 (SELECT id FROM tracks WHERE remote_id = j.value LIMIT 1))
                 FROM json_each(?1) j",
            )
            .and_then(|mut stmt| {
                let rows = stmt.query_map([crate::db::queries::json_list(remote_ids)], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?))
                })?;
                for row in rows {
                    let (n, id) = row?;
                    if let Some(slot) = usize::try_from(n).ok().and_then(|n| found.get_mut(n)) {
                        *slot = id;
                    }
                }
                Ok(())
            });
        if let Err(e) = read {
            log::warn!("link: could not look the tracks up: {e}");
        }
        found
    };
    let found = lookup(db);
    let missing: Vec<&String> = remote_ids
        .iter()
        .zip(&found)
        .filter(|(_, f)| f.is_none())
        .map(|(id, _)| id)
        .collect();
    if missing.is_empty() || !may_sync || missing.iter().all(|id| recently_missed(id)) {
        return (found, false);
    }
    sync(db, crate::helpers::Walk::IfChanged);
    let found = lookup(db);
    let mut missed = MISSED.lock();
    let now = Instant::now();
    missed.retain(|_, at| now.duration_since(*at) < MISS_TTL);
    for (id, _) in remote_ids.iter().zip(&found).filter(|(_, f)| f.is_none()) {
        missed.insert(id.clone(), now);
    }
    (found, true)
}

/// Ids a sync looked for and did not find, and when.
static MISSED: LazyLock<Mutex<HashMap<String, Instant>>> = LazyLock::new(Default::default);
const MISS_TTL: Duration = Duration::from_secs(300);

fn recently_missed(id: &str) -> bool {
    MISSED
        .lock()
        .get(id)
        .is_some_and(|at| at.elapsed() < MISS_TTL)
}

/// A sync from the configured server, as the app runs its own: the library,
/// then favourites and playlists.
pub fn sync(db: &crate::db::connection::Database, walk: crate::helpers::Walk) {
    let cfg = Config::cached();
    let Some(client) = subsonic_client(&cfg) else {
        return;
    };
    match crate::helpers::sync_remote(
        db,
        &client,
        walk,
        &cfg.remote.url,
        &cfg.remote.username,
        &|_| {},
    ) {
        Ok(_) => {}
        Err(crate::remote::sync::SyncError::Cancelled) => log::info!("link: sync cancelled"),
        Err(e) => log::warn!("link: sync failed: {e}"),
    }
}

/// Bring this copy to where the configured server says its library is. True
/// when anything here changed.
pub(crate) fn follow_library(db: &crate::db::connection::Database, version: &str) -> bool {
    let cfg = Config::cached();
    let Some(client) = subsonic_client(&cfg) else {
        return false;
    };
    let (url, username) = (&cfg.remote.url, &cfg.remote.username);
    match crate::helpers::follow_library(db, &client, version, url, username) {
        Ok(changed) => changed,
        Err(crate::remote::sync::SyncError::Cancelled) => {
            log::info!("link: sync cancelled");
            false
        }
        Err(e) => {
            log::warn!("link: sync failed: {e}");
            true
        }
    }
}

/// The id this machine's app links with. Read through `LinkIdentity`.
fn this_device_id() -> String {
    device_id(&config::config_dir())
}

/// A random id kept in the config directory, and on iOS in the Keychain as
/// well: deleting an app empties its container but not its Keychain items, so
/// a reinstalled app keeps its id rather than appearing as a second device.
fn device_id(dir: &Path) -> String {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        use security_framework::passwords::{get_generic_password, set_generic_password};
        const SERVICE: &str = "cc.blit.koan.link";
        if let Some(id) = get_generic_password(SERVICE, "device-id")
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .filter(|id| !id.trim().is_empty())
        {
            return id;
        }
        let id = file_device_id(&dir.join("device-id"));
        if let Err(e) = set_generic_password(SERVICE, "device-id", id.as_bytes()) {
            log::warn!("link: keeping the device id in the Keychain: {e}");
        }
        id
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    file_device_id(&dir.join("device-id"))
}

/// An id that cannot be kept is still used for this run, but the device will
/// appear to the server as a new one next time, so the failure is logged.
fn file_device_id(path: &Path) -> String {
    match std::fs::read_to_string(path) {
        Ok(id) if !id.trim().is_empty() => return id.trim().to_string(),
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => log::error!("link: reading {}: {e}", path.display()),
    }
    let id = uuid::Uuid::now_v7().to_string();
    let kept = |e: std::io::Error| {
        log::error!(
            "link: keeping the device id in {}: {e}; this device will appear as a new one next launch",
            path.display()
        );
    };
    // Written whole beside the file, then linked into place only if no other
    // process got there first: the one that loses adopts the winner's id.
    let temp = path.with_extension(format!("{id}.tmp"));
    let written = match path.parent() {
        Some(dir) => std::fs::create_dir_all(dir),
        None => Ok(()),
    }
    .and_then(|()| std::fs::write(&temp, &id));
    if let Err(e) = written {
        kept(e);
        return id;
    }
    let read = || {
        std::fs::read_to_string(path)
            .ok()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
    };
    let theirs = match std::fs::hard_link(&temp, path) {
        Ok(()) => Some(id.clone()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => read(),
        Err(_) => None,
    };
    if let Some(theirs) = theirs {
        let _ = std::fs::remove_file(&temp);
        return theirs;
    }
    // No hard links here, or an empty file an interrupted write left. Two
    // processes replacing it take turns, and the second finds the first's id.
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_extension("lock"));
    // SAFETY: flock on a descriptor this function owns; released when the
    // file closes at the end of the scope.
    let _held = lock
        .as_ref()
        .ok()
        .map(|f| unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(f), libc::LOCK_EX) });
    let present = read();
    if present.is_none()
        && let Err(e) = std::fs::rename(&temp, path)
    {
        kept(e);
    }
    let _ = std::fs::remove_file(&temp);
    present.unwrap_or(id)
}

fn hostname() -> Option<String> {
    let mut buf = [0u8; 256];
    // SAFETY: the buffer is valid for its whole length, and gethostname
    // writes at most that many bytes.
    let ok = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } == 0;
    if !ok {
        return None;
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let name = String::from_utf8_lossy(&buf[..end]);
    let name = name.trim_end_matches(".local").trim();
    (!name.is_empty() && name != "localhost").then(|| name.to_string())
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_claim_waits_for_its_own_server() {
        use super::{CLAIMS, take_claims};
        use std::time::Instant;
        CLAIMS.lock().extend([
            (
                "a".to_string(),
                Some("server-a".to_string()),
                Instant::now(),
            ),
            (
                "b".to_string(),
                Some("server-b".to_string()),
                Instant::now(),
            ),
            ("any".to_string(), None, Instant::now()),
        ]);
        let ids = |claims: Vec<super::Claim>| claims.into_iter().map(|c| c.0).collect::<Vec<_>>();
        assert_eq!(ids(take_claims(Some("server-a"))), ["a", "any"]);
        assert!(take_claims(Some("server-a")).is_empty());
        assert_eq!(ids(take_claims(Some("server-b"))), ["b"]);
    }

    #[test]
    fn levels_cross_the_link_compactly() {
        use crate::remote::levels::Frame;
        let f = Frame(61_250, 512, 300, 40);

        let report = serde_json::to_string(&LinkReport::Levels { f }).unwrap();
        assert_eq!(report, r#"{"type":"levels","f":[61250,512,300,40]}"#);
        assert_eq!(
            serde_json::from_str::<LinkReport>(&report).unwrap(),
            LinkReport::Levels { f }
        );

        let relayed = LinkCommand::Levels {
            from: "dev-phone".into(),
            f,
        };
        let text = serde_json::to_string(&relayed).unwrap();
        assert!(text.len() < 80, "{} bytes: {text}", text.len());
        assert_eq!(serde_json::from_str::<LinkCommand>(&text).unwrap(), relayed);

        let watch = LinkCommand::WatchLevels { on: true };
        let text = serde_json::to_string(&watch).unwrap();
        assert_eq!(serde_json::from_str::<LinkCommand>(&text).unwrap(), watch);
        assert!(watch.allowed_nearby(), "a stranger may watch the bars");
        assert!(!relayed.allowed_nearby(), "only the server relays frames");
    }
    use super::*;

    #[test]
    fn a_sleep_timer_travels_as_playback_and_comes_back_in_the_state() {
        use crate::player::state::{Sleep, SleepTimer};
        let cmd: LinkCommand =
            serde_json::from_str(r#"{"type":"sleepTimer","timer":{"kind":"after","minutes":30}}"#)
                .unwrap();
        assert_eq!(
            cmd,
            LinkCommand::SleepTimer {
                timer: Some(SleepTimer::After { minutes: 30 })
            }
        );
        let cancel: LinkCommand =
            serde_json::from_str(r#"{"type":"sleepTimer","timer":null}"#).unwrap();
        assert_eq!(cancel, LinkCommand::SleepTimer { timer: None });
        for cmd in [cmd, cancel] {
            assert!(cmd.allowed_playback() && cmd.allowed_nearby(), "{cmd:?}");
        }

        let state = LinkState {
            sleep: Some(Sleep::EndOfRecord),
            ..Default::default()
        };
        let json = serde_json::to_string(&state).unwrap();
        assert!(json.contains(r#""sleep":{"kind":"endOfRecord"}"#), "{json}");
        assert_eq!(serde_json::from_str::<LinkState>(&json).unwrap(), state);
        assert!(
            !serde_json::to_string(&LinkState::default())
                .unwrap()
                .contains("sleep"),
            "nothing said with none set"
        );
    }

    #[test]
    fn a_command_is_named_without_what_it_carries() {
        let play = LinkCommand::Remove {
            track_ids: vec!["x".repeat(35); 3],
        };
        assert_eq!(play.kind(), "Remove");
        assert_eq!(LinkCommand::Pause.kind(), "Pause");
    }

    /// Another account, or a device on the network under Full control, gets
    /// the playback set: more than a stranger (outputs, presets, volume,
    /// hand-off), and nothing of the library or the server's news.
    #[test]
    fn the_playback_set_is_playback_and_nothing_of_the_library() {
        let ids = vec!["t".to_string()];
        for cmd in [
            LinkCommand::Pause,
            LinkCommand::JumpTo {
                track_id: "t".into(),
            },
            LinkCommand::Enqueue {
                track_ids: ids.clone(),
                play: false,
            },
            LinkCommand::HandOff { to: "x".into() },
            LinkCommand::SetRendererVolume { volume: 1 },
        ] {
            assert!(cmd.allowed_playback(), "{cmd:?}");
            assert_eq!(cmd.from_the_network(true), Some(CommandSource::Nearby));
        }
        for cmd in [
            LinkCommand::Sync { full: false },
            LinkCommand::Evict {
                track_ids: ids.clone(),
            },
            LinkCommand::Devices { devices: vec![] },
            LinkCommand::Shares {
                grantees: vec![],
                error: None,
                accounts: vec![],
            },
            LinkCommand::Shared {
                command: Box::new(LinkCommand::Pause),
            },
        ] {
            assert!(!cmd.allowed_playback(), "{cmd:?}");
            assert_eq!(cmd.from_the_network(true), None, "{cmd:?}");
            assert_eq!(cmd.from_the_network(false), None, "{cmd:?}");
        }
        // Playback only: a stranger's set, run as a stranger.
        assert_eq!(
            LinkCommand::Pause.from_the_network(false),
            Some(CommandSource::Stranger)
        );
        assert_eq!(
            LinkCommand::SetRendererVolume { volume: 1 }.from_the_network(false),
            None
        );
    }

    // Neither case may reach `sync`: a test has no business reading the
    // machine's config and syncing against the server it names.
    #[test]
    fn unknown_ids_sync_only_when_allowed_and_not_recently_missed() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::connection::Database::open(&dir.path().join("koan.db")).unwrap();

        let (found, synced) = resolve_tracks(&db, &["from-a-stranger".into()], false);
        assert!(found.is_empty());
        assert!(!synced, "a nearby peer's unknown id must not start a sync");

        MISSED
            .lock()
            .insert("deleted-on-server".into(), Instant::now());
        let (_, synced) = resolve_tracks(&db, &["deleted-on-server".into()], true);
        assert!(
            !synced,
            "an id a sync just failed to find does not start another"
        );
    }

    #[test]
    fn commands_name_their_tracks() {
        let play: LinkCommand =
            serde_json::from_str(r#"{"type":"play","trackIds":["a","b"]}"#).unwrap();
        assert_eq!(play.track_ids(), ["a", "b"]);
        let jump: LinkCommand = serde_json::from_str(r#"{"type":"jumpTo","trackId":"c"}"#).unwrap();
        assert_eq!(jump.track_ids(), ["c"]);
        assert!(LinkCommand::Pause.track_ids().is_empty());
    }

    #[test]
    fn a_push_handle_is_a_tagged_report() {
        let report = LinkReport::Push {
            handle: "AQEo".into(),
        };
        let text = serde_json::to_string(&report).unwrap();
        assert_eq!(text, r#"{"type":"push","handle":"AQEo"}"#);
        assert_eq!(serde_json::from_str::<LinkReport>(&text).unwrap(), report);
    }

    #[test]
    fn a_device_token_from_an_older_app_is_no_report() {
        // An app from before the relay sends its raw token: the server cannot
        // push with one, so it is not read as anything.
        assert!(
            serde_json::from_str::<LinkReport>(r#"{"type":"push","token":"ab12","sandbox":true}"#)
                .is_err()
        );
    }

    #[test]
    fn commands_are_tagged_json() {
        let play = LinkCommand::Play {
            track_ids: vec!["12".into(), "34".into()],
            start_at: 1,
            position_ms: 0,
            paused: false,
            handoff: false,
            mode: QueueMode::Keep,
        };
        let json = serde_json::to_string(&play).unwrap();
        assert_eq!(
            json,
            r#"{"type":"play","trackIds":["12","34"],"startAt":1}"#
        );
        assert_eq!(serde_json::from_str::<LinkCommand>(&json).unwrap(), play);
        let held = LinkCommand::Play {
            track_ids: vec!["12".into()],
            start_at: 0,
            position_ms: 61_250,
            paused: true,
            handoff: false,
            mode: QueueMode::Keep,
        };
        let json = serde_json::to_string(&held).unwrap();
        assert_eq!(
            json,
            r#"{"type":"play","trackIds":["12"],"startAt":0,"positionMs":61250,"paused":true}"#
        );
        assert_eq!(serde_json::from_str::<LinkCommand>(&json).unwrap(), held);
        assert_eq!(
            serde_json::from_str::<LinkCommand>(r#"{"type":"pause"}"#).unwrap(),
            LinkCommand::Pause
        );
        let report = LinkReport::State(LinkState {
            playing: true,
            title: Some("Portions for Foxes".into()),
            ..Default::default()
        });
        let json = serde_json::to_string(&report).unwrap();
        assert!(json.starts_with(r#"{"type":"state","playing":true,"title":"Portions for Foxes""#));
        assert_eq!(serde_json::from_str::<LinkReport>(&json).unwrap(), report);
    }

    /// Levels wake a watched session dozens of times a second; the engine's
    /// state is read again only when it has moved.
    #[test]
    fn the_state_is_read_once_per_engine_change() {
        let reads = std::cell::Cell::new(0);
        let read = || {
            reads.set(reads.get() + 1);
            LinkState::default()
        };
        let mut sent = SentState::default();
        assert!(sent.next(read).is_some(), "the first is always sent");
        for _ in 0..1000 {
            assert!(sent.next(read).is_none());
        }
        // Other tests bump the process-wide signal too, but not a thousand
        // times in a few microseconds.
        assert!(reads.get() < 50, "{} reads", reads.get());
        let before = reads.get();
        crate::signal::engine_changed().bump();
        assert!(sent.next(read).is_none(), "nothing in it moved");
        assert_eq!(reads.get(), before + 1);
    }

    #[test]
    fn a_playhead_moving_on_time_is_not_news() {
        let sent = LinkState {
            playing: true,
            position_ms: 10_000,
            ..Default::default()
        };
        let later = |pos| LinkState {
            position_ms: pos,
            ..sent.clone()
        };
        let five = Duration::from_secs(5);
        assert!(!later(15_000).differs(&sent, five));
        assert!(later(60_000).differs(&sent, five), "a seek");
        let nudged = LinkState {
            seeks: Some(1),
            ..later(16_000)
        };
        assert!(nudged.differs(&sent, five), "a seek of a second");
        let paused = LinkState {
            playing: false,
            ..later(15_000)
        };
        assert!(paused.differs(&sent, five));
    }

    #[test]
    fn the_url_follows_the_scheme_and_names_the_device() {
        let identity = LinkIdentity {
            name: "J's iPhone".into(),
            platform: "ios".into(),
            device_id: "abc".into(),
            files: "",
        };
        let url = link_url(
            &SubsonicAuth::new("https://music.example.com", "j", "pw"),
            &identity,
            "a+key=",
        )
        .unwrap();
        assert!(url.starts_with("wss://music.example.com/rest/koanLink?"));
        assert!(url.contains("client=J%27s%20iPhone"));
        assert!(url.contains("device=abc"));
        assert!(url.contains("devices=1"));
        assert!(url.contains("deviceKey=a%2Bkey%3D"));
        assert!(
            link_url(
                &SubsonicAuth::new("http://h:4000", "j", "pw"),
                &identity,
                ""
            )
            .unwrap()
            .starts_with("ws://h:4000/")
        );
    }

    #[test]
    fn a_failed_link_names_the_server_and_not_the_credentials() {
        let identity = LinkIdentity {
            name: "Mac".into(),
            platform: "macos".into(),
            device_id: "abc".into(),
            files: "",
        };
        // Nothing listens on port 1, so the dial fails at once.
        let auth = SubsonicAuth::new("http://127.0.0.1:1", "j", "pw");
        let Err(Unlinked::Failed(e)) = connect(&Arc::default(), &auth, &identity, "KEY") else {
            panic!("connected to a closed port");
        };
        assert!(e.contains("http://127.0.0.1:1"), "{e}");
        assert!(!e.contains("koanLink"), "{e}");
        assert!(!e.contains("u=j"), "{e}");
    }

    /// An attempt under way that began `age` ago.
    fn dialling(age: Duration) -> Arc<dial::Attempt> {
        let attempt = Arc::new(dial::Attempt::begun(std::time::SystemTime::now() - age));
        *DIALLING.lock() = Some(attempt.clone());
        attempt
    }

    #[test]
    fn an_attempt_just_begun_outlasts_coming_back_and_nothing_else() {
        // What signs in and out does so holding this.
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let stands = |a: &Arc<dial::Attempt>| a.run(dial::LIMIT, || ()).is_ok();

        let attempt = dialling(Duration::ZERO);
        for _ in 0..3 {
            crate::remote::devices::resume();
        }
        assert!(stands(&attempt), "dropped by the app coming back");
        crate::helpers::network_changed();
        assert!(!stands(&attempt), "kept on another network");

        let attempt = dialling(Duration::ZERO);
        relink();
        assert!(!stands(&attempt), "kept for another sign-in");
    }

    #[test]
    fn coming_back_drops_a_dial_with_no_answer_and_makes_another() {
        let (addr, taken) = dial::tests::silent();
        let identity = LinkIdentity {
            name: "Phone".into(),
            platform: "ios".into(),
            device_id: "abc".into(),
            files: "",
        };
        let auth = SubsonicAuth::new(&format!("http://{addr}"), "j", "pw");
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let attempt = dialling(FRESH);
        std::thread::spawn(move || {
            let _held = taken.recv();
            crate::remote::devices::resume();
            std::thread::sleep(Duration::from_secs(60));
        });
        let e = dial::tests::answered(move || connect(&attempt, &auth, &identity, "KEY").err());
        assert!(matches!(e, Some(Unlinked::GivenUp(_))), "{e:?}");
        assert_eq!(pause(RETRY_MAX), RETRY_MIN);
    }

    #[test]
    fn a_relayed_command_nests_the_command() {
        let report = LinkReport::Command {
            to: "phone".into(),
            command: LinkCommand::HandOff { to: "mac".into() },
            ack: None,
        };
        let json = serde_json::to_string(&report).unwrap();
        assert_eq!(
            json,
            r#"{"type":"command","to":"phone","command":{"type":"handOff","to":"mac"}}"#
        );
        assert_eq!(serde_json::from_str::<LinkReport>(&json).unwrap(), report);
    }

    #[test]
    fn an_older_queue_entry_still_reads() {
        let e: LinkQueueEntry =
            serde_json::from_str(r#"{"trackId":"7","title":"t","artist":"a","current":true}"#)
                .unwrap();
        assert_eq!(e.id, None);
        assert_eq!(e.duration_ms, 0);
    }

    #[test]
    fn strangers_cannot_touch_the_library() {
        assert!(LinkCommand::Pause.allowed_nearby());
        assert!(LinkCommand::HandOff { to: "x".into() }.allowed_nearby());
        assert!(!LinkCommand::Sync { full: true }.allowed_nearby());
        assert!(!LinkCommand::Evict { track_ids: vec![] }.allowed_nearby());
    }

    #[test]
    fn the_device_id_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let first = device_id(dir.path());
        assert_eq!(device_id(dir.path()), first);
    }

    /// Ids resolve in the order given, a uid or a server id, repeats kept.
    #[test]
    fn ids_resolve_in_one_read_and_in_order() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::schema::create_tables(&conn).unwrap();
        let db = crate::db::connection::Database { conn };
        let mut ids = Vec::new();
        for (n, title) in ["One", "Two"].iter().enumerate() {
            let mut meta = crate::db::queries::sample_meta(title, "Artist", "Album");
            meta.source = "remote".into();
            meta.path = None;
            meta.remote_id = Some(format!("srv-{n}"));
            ids.push(crate::db::queries::upsert_track(&db.conn, &meta).unwrap());
        }
        let uid: String = db
            .conn
            .query_row("SELECT uid FROM tracks WHERE id = ?1", [ids[0]], |r| {
                r.get(0)
            })
            .unwrap();
        let asked = [uid.clone(), "srv-1".into(), "nothing".into(), uid];
        let (found, synced) = resolve_each(&db, &asked, false);
        assert!(!synced);
        assert_eq!(found, vec![Some(ids[0]), Some(ids[1]), None, Some(ids[0])]);
    }

    /// Two processes starting at once settle on one id, not one each.
    #[test]
    fn racing_writers_agree_on_the_device_id() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("device-id");
        let ids: Vec<String> = std::thread::scope(|s| {
            let racers: Vec<_> = (0..8).map(|_| s.spawn(|| file_device_id(&path))).collect();
            racers.into_iter().map(|r| r.join().unwrap()).collect()
        });
        assert!(ids.iter().all(|id| *id == ids[0]), "{ids:?}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), ids[0]);
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            1,
            "no temp left"
        );
    }

    /// An empty file an older build left is replaced once, however many
    /// processes find it at the same moment.
    #[test]
    fn racing_writers_agree_over_an_empty_device_id() {
        for _ in 0..20 {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("device-id");
            std::fs::write(&path, "").unwrap();
            let ids: Vec<String> = std::thread::scope(|s| {
                let racers: Vec<_> = (0..8).map(|_| s.spawn(|| file_device_id(&path))).collect();
                racers.into_iter().map(|r| r.join().unwrap()).collect()
            });
            assert!(ids.iter().all(|id| *id == ids[0]), "{ids:?}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), ids[0]);
        }
    }
}

#[cfg(test)]
mod device_key_tests {
    use super::*;

    /// A server that lists the account's keys without this device's has it
    /// registered to another account, unless it can keep no such key.
    #[test]
    fn a_key_left_out_is_refused_only_by_a_server_that_keeps_them() {
        let refused = |keeps_keys, sent: &str, listed: &str, owner: Option<&str>| {
            let signed_in = SignedIn {
                generation: 0,
                account: None,
                device_key: sent.into(),
                keeps_keys,
            };
            signed_in.refused(&[LinkDeviceKey {
                id: "mac".into(),
                key: listed.into(),
                owner: owner.map(Into::into),
            }])
        };
        assert!(refused(true, "KEY", "OTHER", None));
        assert!(refused(true, "KEY", "KEY", Some("kim")));
        assert!(!refused(true, "KEY", "KEY", None));
        assert!(!refused(true, "", "OTHER", None), "it has none");
        assert!(!refused(false, "KEY", "OTHER", None));
    }

    /// The keys are what a network peer's claims are checked against, so no
    /// peer may send them: not a stranger, not under Full control, not a
    /// shared account.
    #[test]
    fn device_keys_come_from_the_server_alone() {
        let cmd = LinkCommand::DeviceKeys { keys: vec![] };
        assert!(!cmd.allowed_nearby());
        assert!(!cmd.allowed_playback());
        assert_eq!(cmd.from_the_network(true), None);
        assert_eq!(cmd.from_the_network(false), None);
    }

    #[test]
    fn the_server_never_relays_its_own_news() {
        for news in [
            LinkCommand::DeviceKeys { keys: vec![] },
            LinkCommand::Devices { devices: vec![] },
            LinkCommand::HistoryChanged,
            LinkCommand::DspProfilesChanged,
            LinkCommand::LibraryVersion {
                version: "v".into(),
            },
            LinkCommand::GatheredVersion {
                version: "v".into(),
            },
            LinkCommand::Shared {
                command: Box::new(LinkCommand::Pause),
            },
        ] {
            assert!(!news.relayable(), "{news:?}");
        }
        assert!(LinkCommand::Pause.relayable());
    }

    #[test]
    fn download_reports_include_progress_and_settlement() {
        let old = LinkState::default();
        let json = serde_json::to_string(&old).unwrap();
        assert!(!json.contains("downloads"));
        let mut now: LinkState = serde_json::from_str(&json).unwrap();
        now.downloads.push(LinkDownload {
            track_id: "abc".into(),
            state: LinkDownloadState::Running,
            written: 1,
            total: 2,
            rate: 1,
        });
        assert!(now.differs(&old, Duration::ZERO));
        let before = now.clone();
        now.downloads[0].written = 2;
        assert!(now.differs(&before, Duration::ZERO));
        let before = now.clone();
        now.downloads[0].state = LinkDownloadState::Done;
        assert!(now.differs(&before, Duration::ZERO));
    }

    /// The first probe after a sign-in is what learns the address the server
    /// gives for itself. The keys the link is then sent are this account's.
    #[test]
    fn the_first_link_keeps_its_keys_for_the_address_the_server_publishes() {
        use std::io::{BufRead, Write};
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let typed = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut head = std::io::BufReader::new(stream.try_clone().unwrap()).lines();
                while head.next().is_some_and(|l| l.is_ok_and(|l| !l.is_empty())) {}
                let body = r#"{"subsonic-response":{"status":"ok","type":"koan","serverVersion":"0.91.0","openSubsonic":true,"openSubsonicExtensions":[],"serverUrl":"https://music.example.com"}}"#;
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        let dir = tempfile::tempdir().unwrap();
        crate::config::set_config_dir(dir.path());
        Config::persist(|c| {
            c.remote.enabled = true;
            c.remote.url = typed;
            c.remote.username = "jo".into();
            c.remote.api_key = "key".into();
        })
        .unwrap();
        let auth = subsonic_auth(&Config::cached()).unwrap();
        let Probed::Links { account, .. } = probe(&auth) else {
            panic!("it links");
        };
        assert_eq!(
            Config::cached().remote.server_url,
            "https://music.example.com"
        );
        let phone = LinkDeviceKey {
            id: "phone".into(),
            key: "PHONE".into(),
            owner: None,
        };
        crate::remote::proof::keep(vec![phone], account);
        assert!(crate::remote::proof::own_id("phone"));

        // Another account signed in before the server answered.
        Config::persist(|c| c.remote.username = "kim".into()).unwrap();
        assert_eq!(probe(&auth), Probed::Left);
    }
}
