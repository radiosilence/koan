# Architecture

Developer manual for working on koan. Read this before touching the code.

## Crate structure

```
crates/
├── koan-auth/     Library crate, MIT. Accounts and signing in: passwords,
│                  sessions, API keys, invites, limits, the OAuth server's
│                  protocol, pairing. Shared with other services; no pages.
│
├── koan-core/     Library crate. Audio engine, player, database, indexer,
│                  format strings, file organization, remote client.
│                  Re-exports koan-auth. No UI code, no terminal deps.
│
├── koan-tui/      Library crate. Ratatui TUI, visualizers, media keys,
│                  transport. Exports `run_tui()`.
│                  Depends on koan-core.
│
├── koan-server/   Library crate. GraphQL (async-graphql + axum),
│                  Subsonic REST API, MCP server.
│                  Depends on koan-core and koan-auth.
│
├── koan-runtime/  Library crate. KoanEngine, the facade every app drives:
│                  offload lanes, state slices, queue patches, sharing.
│                  Depends on koan-core and koan-server. Not published.
│
├── koan-ffi/      Library; staticlib or cdylib as each app builds it. uniffi
│                  bindings over koan-runtime for Swift and Kotlin. Not published.
│
├── koan-gui/      Binary and library. The kōan GUI app (GPUI), built for
│                  macOS and Linux from koan-kit: `platform/`, the library
│                  pages (`library/`) and the app over KoanEngine. Depends
│                  on koan-runtime as plain Rust. Not published.
│
├── koan-kit/      Library. The design system the GUI app is built from:
│                  the kōan theme (tokens, type, icons, accent, wash) and
│                  the components. Knows nothing of the engine or of kōan's
│                  data. Not published.
│
├── koan-update/   Library. koan-kit's updater without its interface, so
│                  that the XPC service a sandboxed app updates through
│                  links no GPUI. Not published.
│
└── koan-cli/      Binary crate. The `koan` executable.
                   Thin entry point: clap CLI, logger, signal handling.
                   Depends on koan-core, koan-tui and koan-server.

apps/
├── ios/           SwiftUI app for iOS and tvOS (Swift 6, XcodeGen).
│                  Links koan-ffi. No Rust of its own.
│
└── android/       Compose app (Gradle, Android 10+). Loads koan-ffi as a
                   shared library. No Rust of its own.
```

Ten crates, one workspace. `koan-core` is the engine; `koan-tui`, `koan-server` and `koan-runtime` are three front doors onto it, `koan-ffi` binds `koan-runtime` for Swift and Kotlin, and `koan-gui` is the kōan GUI app in GPUI, drawn from `koan-kit`, its design system, which depends on neither the engine nor kōan's data; `koan-cli` is the binary that ties the first two together. Dependency rule, enforced by Cargo: business logic lives in `koan-core`, and the front doors are shims over it. `koan-tui` and `koan-server` depend only on `koan-core`. `koan-runtime` also embeds `koan-server`, as `koan-cli` does for the TUI, so an app can share its own library (`koan-runtime/src/serve.rs`). `koan-gui` depends on `koan-runtime` and drives `KoanEngine` as the Mac app does, with no bindings in between; nothing but the native apps' bindings depends on `koan-ffi`. `koan-ffi` is a crate of its own because uniffi names every symbol after the crate that exports it: it re-declares each of `koan-runtime`'s records for `uniffi::remote`, which the compiler checks against the original, and wraps its objects with delegating exports, so the Swift and Kotlin bindings stay `koan_ffi`'s. If you want a different UI, write against `koan-core` -- the CLI owns zero business logic.

### Two front doors for UIs, and when to use which

`koan-server` and `koan-ffi` expose almost the same surface, because both are thin shims over the same `koan-core` helpers. The difference is where the UI runs:

| | koan-ffi | koan-server |
|---|---|---|
| Transport | In-process function calls | HTTP + WebSocket |
| Audio owned by | The UI's own process | A separate `koan` process |
| State updates | State slices from `observe()` | GraphQL subscriptions |
| Auth | None needed | JWT, cookies, CORS |
| For | macOS, iOS, tvOS and Android apps, the kōan GUI app | Web UI, jukebox remotes |

**Nothing over the FFI blocks its caller.** koan-core is synchronous — rusqlite has no async form, and the audio path is dedicated threads on purpose — so the boundary is where the hop happens: an exported call that can block is `async` and runs on a worker thread, and the handful that stay synchronous read one atomic. Queue mutations, transport commands and playlist edits go down a single lane so they reach the player and the database in the order the user gave them; a playlist edit and the snapshot undo restores are one transaction. `KoanEngine` hands a command to the lane as it is called and returns a future for the answer, so the desktop app's commands keep the order they were made in however its executor polls them. An export joins the lane when its future is first polled, as uniffi's futures start then, so the apps make that poll on the thread that made the call: the Swift bindings are built with `NonisolatedNonsendingByDefault`, so a call from the main actor polls there, and Android's `EngineMirror.launch` starts undispatched. Neither waits for one command to finish before sending the next. A command that acts on an album, an artist or a playlist names it (`TrackSet`) and the engine reads its tracks on the lane, and one placed relative to the playing track (`Placement::Next`, `AppendAndPlay`) is placed by the player as it applies it, so no client reads before it sends. Appearance settings are queued and written on a lane of their own, and the setter returns at once, so changing the look never waits on the disk; changes made while a write waits join it (`offload::Batches`). Two synchronous calls can wait: `appearance()` writes anything still queued before it reads, so a read after a change sees it (the Mac and iOS read it at launch, Android off the main thread), and `flush_settings` waits at most two seconds for the lane, as the app is told it is terminating or, on Android, as its task is removed. See `koan-runtime/src/offload.rs`.

**A UI that can link the core should.** The apps sit directly on top of the audio engine, so routing its own commands through localhost HTTP would add a daemon, a port, an auth surface and a second process contending for the same SQLite file, and buy nothing. They link `koan-runtime` or `koan-ffi`, and audio output never leaves Rust, so playback stays bit-perfect.

GraphQL is for clients that *cannot* link the core -- a browser, or a jukebox remote.

**State goes out as whole slices, never as deltas.** The engine publishes what each corner of its state *is* — what is playing, where the playhead is, the queue, the transfers and their figures, whether the library moved — and a client reads a batch of whatever changed since it last asked. A snapshot cannot be applied wrongly; a delta depends on every client-side copy being patched by a rule someone has to remember to write.

**The playhead goes out as an anchor**: a position, whether it is moving, and implicitly when. A client counts on from it at one second per second, and the engine publishes again only when that count would be wrong by more than 32 ms: a seek, a pause, a track boundary, a stall. A playhead that has not moved for a quarter of a second when the watcher looks is published as held, whatever the transport says. Nothing on the audio thread may signal, so the player looks for it at the moments output can fail to move: shortly after it starts or resumes, and again while it has not begun (`OUTPUT_START_CHECK`), as well as at the boundary and lead-in wakes it already schedules. Steady playback wakes nothing. An output whose callbacks come further apart than the tolerance, as AAudio's do through Android's mixer, gives the timeline a presentation that counts each callback's samples out between callbacks (`AudioEngineHandle::presentation`), so the playhead it reports moves smoothly rather than in steps a client would read as drift. Nothing predicts a seek. The player takes it, clamps it, resets the timeline and sets the playhead to where it put it before it takes another command, so from that moment `position_ms()` reads there and never the old session's place while the output reopens; the decoder discards what it decodes before the target, so the new session starts exactly there. The player then counts the seek (`SharedPlayerState::seeks`), declined ones included, and the Playhead slice carries that count, read before the playhead (`seek`). A client that asked for a seek reads the count first; the first Playhead past it is the answer, wherever the engine put the playhead, and none from before it is. That is all a seek bar let go needs to hold its thumb for. While another device is controlled the count is the runtime's: that device's first report after a seek was sent to it counts one.

Slices are cut by **rate of change, not by subject**. The playhead and the transfer figures move ten times a second; the queue and the set of transfers move when someone does something. A client subscribes per slice, so a fast field sitting next to a slow one wakes every reader of the slow one at the fast one's rate — which is why a transfer's byte count is not a field on a queue row, and the seekable extent is not a field beside a track's title. A cursor reading only some slices (`StateStream::activity`, `transfers`) is woken only by those: each slot has a wake of its own beside the one every publish rings, since each wake of an app's reader is a hop onto its main thread across the bindings, and one woken by the figures to find nothing it shows is that hop fifteen times a second for nothing. The desktop app takes a download reading every 66 ms, for rings it glides between readings; every other front end, the same app on iOS included, keeps the store's quarter second. See `koan-runtime/src/state.rs`.

Download progress that is drawn, rather than read as text, does not go through the slices at all. The `Figures` slice moves when a rate sample is taken, which is too coarse for a ring to look continuous; `TransferMeter` in the app runs a display link while a transfer is running and something on screen shows it, reads `transfer_readings()` each frame and hands the numbers to the rings and bars as layer geometry. It is the same arrangement `PlayingLevels` has with the analyser.

The queue is the one slice sent in two halves, because its rows are edited rarely and their statuses move all the time. `Queue` carries every row and goes out when the queue's content changes (`content_version`). Between edits, a track change, a download landing or a failure goes out as `QueuePatch`: every row that now reads differently from that `Queue`, whole, and named by the `Queue`'s version. It is relative to the base rather than to the last patch, so the latest patch is still all a client needs; past `PATCH_MAX` rows the queue is sent whole again. A queue of 50,000 rows is about 13 MB across the boundary, and sending it per track change was what took the iOS app down (#933). `EngineMirror` puts the last patch's rows back and applies the new one, and the iOS queue lays itself out from `queueRows`, which only an edit moves, with each row on screen reading its own state. See `koan-runtime/src/queue_slice.rs`.

Nothing is dropped. Each slice carries a sequence number and each client keeps a cursor, so falling behind costs the intermediate values of a slice and never the fact that it changed. A cursor that has seen nothing reads the whole state, which is how a client seeds itself — there is no separate call for that.

When you add a capability, ask whether both doors need it. `koan-ffi` returns cover art as raw bytes where GraphQL has to base64 it, and hands out changes as state slices where GraphQL subscribes; otherwise the two mirror each other closely enough that a gap in one is usually a gap in both.

## Threading model

Five threads at steady state during playback:

```
┌─────────────────────────────────────────────────┐
│ Main Thread (TUI)                               │
│ Event loop: configurable fps (default 60,       │
│ ~16.7ms per frame). Sends PlayerCommands,       │
│ reads SharedPlayerState.                        │
└───────────────┬─────────────────────────────────┘
                │ crossbeam channel (bounded 16)
                ▼
┌─────────────────────────────────────────────────┐
│ Player Thread ("koan-player")                   │
│ Command loop: sleeps until a command or event   │
│ Owns ActivePlayback (engine + decode handle)    │
│ Writes SharedPlayerState, syncs timeline        │
└───────┬───────────────────┬─────────────────────┘
        │ rtrb ring buffer  │ controls AudioEngine
        ▼                   ▼
┌─────────────────┐  ┌──────────────────────────┐
│ Decode Thread   │  │ Audio RT Thread          │
│ ("koan-decode") │  │ (system-managed)         │
│ Symphonia codec │  │ render_callback()        │
│ Writes producer │  │ Reads consumer           │
│ side of ring    │  │ Increments samples_played│
│ buffer          │  │ MUST NOT allocate/lock   │
└─────────────────┘  └──────────────────────────┘

┌─────────────────────────────────────────────────┐
│ Analyzer Thread ("viz-analyzer")               │
│ Always spawned. Reads VizBuffer, runs FFT,      │
│ publishes VizSnapshot. Runs at the rate a       │
│ client asks for — the apps set their            │
│ display's. Parks when nothing reads and nothing │
│ plays. Never blocks audio or UI.                │
└─────────────────────────────────────────────────┘
```

**Sync primitives by thread:**

| Shared data | Written by | Read by | Primitive |
|---|---|---|---|
| PCM samples | Decode | Audio RT | `rtrb` SPSC ring buffer (lock-free) |
| `samples_played` | Audio RT | TUI, Player | `AtomicU64` (Relaxed) |
| `PlaybackState` | Player | TUI | `AtomicU8` (Relaxed) |
| `position_ms` | Player | TUI | `AtomicU64` (Relaxed) — a session's start and a stopped player's place; while playing or paused, `position_ms()` reads the playhead off the timeline |
| `track_info` | Player | TUI | `parking_lot::RwLock` |
| `Playlist` | Player | TUI, Decode | `parking_lot::RwLock` |
| `playlist_version` | Player | TUI | `AtomicU64` (Relaxed) |
| Track boundaries | Decode | TUI, Player | `parking_lot::RwLock` |
| `running` flag | Player (start/stop) | Audio RT | `AtomicBool` (Relaxed) |
| Viz samples | Decode | Analyzer | `VizBuffer` (`parking_lot::Mutex` ring) |
| Analysis output | Analyzer | TUI, FFI clients, link sessions watched for levels | `VizSnapshot` (`parking_lot::RwLock` + `signal::Wake`: a watch channel for tasks, a condvar for threads) |

**The golden rule: nothing on the audio render thread may allocate or lock.** It only touches atomics and the ring buffer consumer. This applies to both the CoreAudio callback (macOS) and the cpal callback (Linux).

## Audio data flow

```
File on disk
    │
    ▼
Symphonia (probe + decode) ─── Decode Thread
    │
    ▼
SampleBuffer<f32> (interleaved)
    │
    ▼
ReplayGain, then the output device's DSP profile, if it has one
    │
    ▼
rtrb::Producer::write_chunk_uninit()
    │
    ▼
Ring Buffer (SPSC, 384k samples — 192k frames × 2 channels)
    │
    ▼
rtrb::Consumer::read_chunk() ─── Audio RT Thread (platform callback)
    │
    ▼
Platform output buffer (CoreAudio AudioBufferList / cpal &mut [f32])
    │
    ▼
DAC → Speakers
```

**No resampling.** On macOS, the device sample rate is switched to match the source file (bit-perfect). On Linux, the sample rate is set at stream creation. Float32 PCM from Symphonia all the way to the platform audio output.

**DSP** (`audio/dsp/`) is the one exception, and only where asked for. A profile names the output devices it applies to; on any other device there is no chain at all, not one at unity gain. The chain is built per session on the decode thread — preamp, a resampler only when the track's rate has no impulse response of its own, the profile's filters at the output rate in the order listed (biquads, delays, channel mixes, graphic curves as minimum-phase FIRs), then FIR convolution — and carries across gapless boundaries so filter state never resets mid-album. The ring buffer and the engine run at the chain's output rate, so two sources resampled to one response's rate share a session. Delay from the resampler and the response's peak is trimmed from the front and flushed at the end of a session, so output frame *n* is input frame *n*: the timeline counts output time and the playhead needs no correction. The chain runs in 64-bit floats between a conversion in and one out; `null_test_against_direct_convolution` holds the residual against a textbook convolution under −140 dB. What is running lives on the session and `publish()` derives `SharedPlayerState::dsp` from it: a local session or a processed renderer stream publishes its status, and a renderer handed the original file publishes none.

The device rate is not koan's to own — it is one property shared by every client, and Audio MIDI Setup, a vendor control panel or any other app can move it back at any moment, after which the HAL resamples koan to reach it. So the rate the front ends report is not the one read at engine creation: a `SampleRateWatch` (`audio/device.rs`) stays registered on `kAudioDevicePropertyNominalSampleRate` for as long as the engine lives and writes every change into `SharedPlayerState`. koan does not take hog mode, so losing the rate is possible by design — saying so is not.

**Backpressure:** If the ring buffer is full, the decoder parks until the output has played half of it (a second or more at any rate koan plays), then refills it in one burst. While the output holds still (paused, or a session opened paused) it parks with no timeout instead, and the player's resume unparks it (`DecodeHandle::hold`): a paused koan's decoder does not wake again and again to find no room. If the ring buffer is empty (underrun), the render callback zeros the output (silence beats glitches).

## Desktop artwork

The desktop app's library pages draw thousands of sleeves, and a sleeve that is not on screen in time is a blank tile. `koan-gui/src/library/covers.rs` keeps two tiers, as the Mac's `CoverArtCache` does: the record's art once on disk, as `album_cover_art` returns it at 1000 pixels (local art is scaled to the size asked for, as a server's thumbnail is), and decoded bitmaps per record and draw size, rounded up to 32 pixels, in a 256 MB LRU. A list does not ask for sleeves one by one: each frame it hands the cache its whole ranked set (on screen, where a flick will come to rest, the rows ahead in the direction of travel), replacing the last, and the fetch and decode lanes each take the most urgent job they can start. A job that falls out of every set before it starts is never run. A decoded bitmap is copied into GPUI's atlas on the main thread in the frame that first paints it, so decoded sleeves are staged and admitted up to 8 MiB a frame (`UPLOAD_BYTES_PER_FRAME`, about a dozen tiles at 2×), the most urgent first, each tile showing its sleeve's average colour (worked out on the decode lane) until its turn. Evicting a bitmap also drops its texture from GPUI's atlas, so it is never done to one drawn in the last moment or still held by an element; otherwise the next paint would upload it again and nothing would drop it after that. An eviction during a draw names the window being drawn, which the app's list of windows does not hold during its update.

The grid's tiles are cached views, but a cached view is reused only at the bounds it had, and a scrolling list moves every row, so while it scrolls every tile on screen is laid out and painted each frame. What that costs is the tile's elements and hitboxes: each tile has one interactive element, which tells its parts apart by position, and makes its hover overlays only while hovered. Caching pays off at rest, where a hover, a heart or an arriving sleeve redraws one tile.

The rows' small sleeves and the viewer's cover are in `koan-gui/src/covers.rs`, and artists' further pictures in `koan-gui/src/pictures.rs`. Each is bounded by the bytes it holds, and what is as large as the window is counted apart while it shows: the viewer's cover goes when it closes, and a page or the viewer names the pictures it shows, so that those nobody shows are let go down to the last few. On macOS mimalloc is set to return memory as it is freed (`main.rs`): by default it does so only as later allocations come round to it, and an app gone idle makes none.

Row ids are reused, so a record deleted and another added can share an id. The cache sweeps `art_evictions` at launch and on every library change, bumping a generation per record that every fetch and decode must still match to be kept, and trusts nothing on disk until a sweep has landed.

## Android

The Android app links the core as the Apple apps do: `libkoan_ffi.so`, loaded by uniffi's Kotlin bindings through JNA, with the same `KoanEngine` surface. Gradle builds the library with cargo-ndk and generates the bindings on every build; the core is always built in release, since a debug build decodes too slowly to keep the ring fed.

**Output is an AAudio stream** (`audio/android_backend.rs`), declared by hand like the tvOS AudioToolbox calls. The device is the route Android has chosen; a stream does not follow the route when it changes, so the app's `PlaybackService` calls `restart_output` when a device is added or removed. The render callback reads the ring into a buffer sized when the stream opens, applies the fade, and converts to the stream's encoding: it neither allocates nor locks. Underruns are counted from `AAudioStream_getXRunCount` and logged when the stream closes. `KoanApp` loads `libkoan_ffi.so` itself and hands it the application context (`attachContext`, a plain JNI export in `koan-ffi/src/android.rs`), which initialises rustls-platform-verifier, through which reqwest checks every HTTPS certificate against the platform's trust store; its Kotlin half is an AAR the project publishes to a Maven repository on GitHub, at the version of `rustls-platform-verifier-android` that `Cargo.lock` holds, which the app's build reads from it.

**Bit-perfect to a USB DAC, from Android 14.** Android mixes every app at one rate and applies volume, unless an app sets the USB device's preferred mixer attributes for media with `MIXER_BEHAVIOR_BIT_PERFECT`; the mixer then hands that app's stream to the DAC unchanged, as long as the stream matches the attributes exactly. Before each stream the player calls the backend's `prepare_output` with the source's rate, channels and bit depth, or none when ReplayGain or DSP has made new samples. The backend asks the app's `AndroidOutputHost` (Kotlin's `BitPerfectHost`, over `AudioManager`) what the DAC offers, and `bit_perfect::choose` picks the offer at the exact rate and channel count in the widest integer encoding that keeps every bit, so a deeper track later in a gapless run still fits, with float last, since it leaves the final conversion to the driver. Nothing above 24 bits survives the engine's floats, so a 32-bit source is never called bit-perfect; that includes a 32-bit float source, which a float mixer would in fact carry exactly, since the decoder reports only a bit count, not whether the samples were integers. An output narrower than a later track ends the gapless run there, as a rate change does (`Processing::depth_limit`); until the output is open, the decoder, which runs ahead of it, assumes the first track's depth. The host sets it, and the stream opens on the DAC in that encoding; the conversion from the ring's floats is exact for any sample decoded from an integer of that many bits. When nothing fits, the host refuses or throws, the route is not USB, the system is older, or the person turned it off, the mixer is given back and the stream opens as floats at the source rate for Android to resample; so does a stream AAudio will not open in the held format. A disconnected stream, which every stream is when Android's audio server restarts, asks the player to rebuild the output. `output_mixed` on the stream format says which happened, so the format badge can tell bit-perfect from mixed even when the mixer runs at the source's rate. While koan holds the DAC, Android silences other apps on it.

**Media3 sees the engine, it does not play it.** `KoanPlayer` is a `SimpleBasePlayer` that reports the engine's queue and playhead and turns session commands into engine calls; a `MediaSessionService` hosts it, which is what keeps the process in the foreground while music plays and draws the notification. Because the output is not Media3's, the service does what ExoPlayer would otherwise do: it holds audio focus while playing, pauses on a permanent loss and on `ACTION_AUDIO_BECOMING_NOISY`, and resumes after a transient loss.

**State reaches Compose as flows.** One coroutine reads `StateStream.next()` off the main thread and sets a `StateFlow` per slice. uniffi resumes a suspended call on whatever thread the Rust future completes on; a `StateFlow` delivers to each collector on that collector's dispatcher, so Compose and the Media3 player read on the main thread without the engine knowing about it.

**Nearby devices are found through `NsdManager`.** `remote/nearby.rs` reaches discovery through one name, `discovery`: the `bonjour` module on Apple platforms, `nearby::nsd` on Android. `nsd` keeps what the engine wants (this device announced on its port with its TXT entries, browsing on or off) and has the app's `NearbyHost` (Kotlin `NearbyNsd`) do it; the app reports each resolved service through `nearby_found` and `nearby_lost`, which go where Bonjour's answers go, into the same dialers, in the order they happened. One lock holds the wanted state and the host, and the host is called under it, so the app sees the engine's calls in order and a host given after the engine started catches up. Only IPv4 addresses are reported. Android 14 resolves through `registerServiceInfoCallback`; older releases resolve one service at a time. Android 17 keeps an app off the local network without `ACCESS_LOCAL_NETWORK`, a runtime permission the app asks for on first launch; a refusal, or NSD failing with `FAILURE_PERMISSION_DENIED`, sets the same blocked flag Bonjour's policy denial does.

**UPnP discovery holds Android's multicast lock only briefly after a search.** Answers to an `M-SEARCH` are unicast and arrive without it; renderers' `NOTIFY` announcements are multicast, which Android drops unless an app holds a `WifiManager.MulticastLock`. `upnp::discovery::Network` (Kotlin `WifiMulticast`) is told to hold it for `SEARCH_WINDOW` after each search, a later search extending the window. Searches are sent from, and the SSDP group joined on, the Wi-Fi address it follows through a `NetworkCallback` (Wi-Fi without internet included), so a phone on mobile data too does not search out of the wrong interface; each search moves the membership if that address has changed. Outside a window announcements are not heard, and the list stands on the last search until another is asked for or the network changes. This needs `CHANGE_WIFI_MULTICAST_STATE` and `ACCESS_NETWORK_STATE`.

**A change of default network renews the server connections.** The cached `SubsonicClient` keeps pooled connections and resolved addresses made on the network it last used; after Wi-Fi gives way to mobile data, a reused connection fails only once a read stalls. Kotlin `NetworkWatch` follows `registerDefaultNetworkCallback`, and Swift `NetworkWatch` (macOS, iOS, tvOS) follows `NWPathMonitor`, counting only a change of status, default interface (the first that is not a tunnel) or gateways, and telling a burst of them once it has settled for a second, or after five seconds of one that does not settle. Unlike Android it tells nothing when the network is lost, only when one is back: nothing renewed with no network can reach the server. Both call `network_changed`, which replaces the client's HTTP clients in place (holders of the `Arc` see the new ones on their next request), makes a waiting outage's next try due now, and asks the link and nearby devices to prove themselves. While the outage lasts, the entry under the cursor carries its reason as its error, so the wait is shown rather than silent. The server's address is the one signed in with; one that only resolves at home stays unreachable elsewhere.

## Gapless playback

The decode thread doesn't stop between tracks. When Symphonia hits EOF:

1. Decode calls `next_track()` closure → peeks the playlist for the next Ready item
2. If found, `decode_single()` starts on the next file immediately
3. The ring buffer producer stays alive — no gap in the PCM stream
4. A new `TrackBoundary` is pushed to the timeline with `sample_offset` = cumulative samples so far
5. The audio backend keeps draining. When `samples_played` crosses the boundary, the UI sees the track change
6. The decoder pushing the boundary wakes the player (`TrackQueued`), which works out when the playhead reaches it and sleeps until then; it wakes at the crossing and syncs the cursor

The decode thread has its own cursor (`decode_cursor`) separate from the UI playlist cursor. Decode only *peeks* ahead — it never moves the real cursor. The player thread moves the cursor when the timeline confirms the transition.

## UPnP renderers

**Finding them does not rest on multicast alone** (`upnp/discovery.rs`). SSDP's searches and announcements are multicast, which Wi-Fi drops, some access points stop forwarding, and a VPN holding the default route takes into its tunnel. So a search goes out of every interface that is not a tunnel (on Linux, where `devices::interfaces` lists none, the one the routing table picks), is repeated twice within a second, and is matched by a request to each renderer already known at its last address; the last eight found are kept in `renderers.json`, so a launch asks them too. Any answer renews a renderer's place in the list, not only an announcement, and one with a session open is listed until the session loses it, since playing to it is better evidence than an announcement that did not arrive. A renderer that comes back into the list bumps `engine_changed`, so an open picker follows. A discovery socket that fails, as they do when iOS suspends the app, is dropped with its reader and opened again by the next search. Searches run when a picker opens here or on a device controlling this one, when the network changes, when an app that was in the background is awake again, having heard no announcements meanwhile, and when a desktop window comes to the front with the list out of date.

A UPnP MediaRenderer is an output of a session, not a state beside it (`player/renderer.rs`). The renderer chosen as the output is `Player::renderer`, a `RendererLink`: the control connection that drives its transport and hears what it does, kept across sessions. Every session opened while it is set gets `Output::Renderer`, a `renderer::Play` that carries one of two feeds. With no profile for the renderer it is the original file, which the renderer decodes, running its own gapless: nothing is decoded here, so the session has no ring and no lookahead steps, and `revoke_stale_lookahead` finds nothing to revoke. The transport, `session.run` and `session.track` stay the source of truth, and `publish()` derives what clients read from them as for any session. The alternative, listing renderers as devices under `remote::devices` with a synthesised `LinkState`, would have meant rewriting queue operations, undo and radio against a device that can hold none of them.

With a profile for the renderer (named by its UDN, `Renderer::device_name`) the session is decoded and processed here exactly as a local one is, into a ring, and `upnp::stream` drains the ring in place of an audio callback: TPDF-dithered to the source's depth, encoded as FLAC (WAV where the renderer lists no FLAC), served on one token for the whole session. The renderer never changes track; gapless, the lookahead and its revocation work as they do locally, and a format change ends the session and so the stream. The renderer is driven by the same link and the same control code as a file: play, pause, the intent hold, release and loss. What differs:

- **The playhead.** The renderer's clock counts time since the stream began, so it is held on the `PlaybackTimeline` (`set_clock`) rather than in `SharedPlayerState`, and the timeline reads it in place of `samples_played`. Boundaries then map it to a track and a position, so `follow_playhead` moves the cursor at a track change as it does locally. What has been encoded runs ahead of what is heard by however much the renderer buffers, which is why the encoder's count is not the playhead.
- **Seeking** restarts the session at the position, a new stream on a new URL: a stream has no length to seek in.
- **The end.** The decoder finishes long before the renderer does, so `DecodeFinished` only marks the stream decoded and schedules a look; the session ends when the renderer stops within a few seconds of the end of what it was sent.
- **Connections.** Renderers open a stream more than once, concurrently (Kodi plays from one connection while another reads a few hundred kilobytes and hangs up). The `Pipe` is a log each connection reads at its own place; early connections start at the top, and one opened after the first megabyte is a reconnect that carries on from the furthest read, its position offset by where it joined. The encoder runs a bounded distance ahead of the furthest reader, so the renderer paces the decoder, and it wakes the decode thread whenever it frees ring space: a renderer filling its buffer drains the ring far faster than real time, faster than the decoder's park on a full ring allows for.
- **A late queue edit** that breaks the lookahead restarts behind the renderer's buffer, not just koan's ring, so it takes back more of the end of a track, with a new `SetAVTransportURI`.

- **Starting a track** goes through `open_session` like any other, which opens a passthrough when a renderer is the output: `SetAVTransportURI` and `Play` in place of starting the decode thread. A track the renderer cannot play is marked failed in the queue and walked past in a loop inside `open_session`. The URI points at `upnp::serve`, a listener koan opens only while a renderer is the output. It serves each track under a random 128-bit token, supports `Range` because renderers seek by byte range, and receives GENA `NOTIFY` callbacks. Only whole files are served: a download in progress has no `Content-Length`, and many renderers will not seek in a response without one. So with a renderer as the output, a streaming source parks as `Waiting` and is never probed (`may_stream` is false), and `TrackReady` opens it as it opens any wait.
- **Position** is the renderer's clock, held in `SharedPlayerState` as a `RendererClock` (a position and when it started running) and read by `position_ms()` in place of the timeline. AVTransport excludes position from its events, so the clock is re-anchored from `GetPositionInfo`. The renderer plays on while this device sleeps, which `std::time::Instant` does not count on Apple platforms or Linux, so everything that measures the renderer uses `clock::Moment`, which does: read with an `Instant`, a track that had finished would seem to have stopped short of its end, which means something else (see the track changes below).
- **Events are reasons to look.** A `NOTIFY` that touches the transport makes `upnp::session`'s watcher ask `GetTransportInfo` and `GetPositionInfo`, and the answer goes to the player as `PlayerCommand::Renderer`, tagged with the number of the session it was heard in and dropped once that session is over, as `DecodeFinished` is. Each snapshot also carries the command epoch it was asked under. The epoch moves once a command has been acknowledged, so an answer from before the renderer took the last command is dropped instead of undoing it. Renderers that refuse a subscription, or send no initial event after one, are asked once a second, but only while playing.
- **Track changes**: `CurrentTrackURI` becoming the token handed over with `SetNextAVTransportURI` is a gapless hand-over. `STOPPED` within a few seconds of the end is the end of the track, and the player carries on through `carry_on(next, intent())`, as at the end of a decode. `STOPPED` anywhere else, or the renderer playing a URL koan did not give it, means someone stopped it or another control point took it over, so the player pauses in place and play loads the track again. Both rules wait out a few seconds after each load, because renderers go on describing the previous state until the new track has opened.
- **A renderer that is gone is left; one that cannot be reached is tried again.** A refused connection or an `ssdp:byebye` means it has gone, and the player comes back to the local output, paused. No route, or no reply, says less: a phone that has just woken has no Wi-Fi for its first seconds. So the session becomes silent (`session::Reach`): commands fail at once, since each would otherwise wait out a timeout, while the watcher asks again for fifteen seconds before giving the renderer up. The player keeps the session with its place and its run, and marks it `unsent` if a command was lost; once the renderer answers, the track is loaded again as the session has it (`reload_on_renderer`). Nobody asked for that load, so one the renderer turns down is tried twice more and then left paused in its place, where a track the person chose would be given up. A stop that was lost is owed: the watcher sends it before anything else once the renderer answers, for the rest of the fifteen seconds even if the session is closed by then, since the renderer may have minutes of the track.
- **A renderer that ran out of music is told apart from one that was stopped by what it was sent.** After a gap (it could not be reached, the app was suspended, the network changed) the first snapshot is marked `regained`, and the player notes how far into the track the listener had served it (`serve::Sent`: bytes of a file, following on from where it plays; time in a stream). If it stops with no more sent since, and not the whole track, it ran dry (`ran_dry`) and the track goes on from where it stopped, or from the end of what it was sent when it does not say. The clock cannot answer this, having run on through the gap. Anything else is judged as a track change is, below.
- **The renderer's way to this device can move.** The URLs handed out name an address and a port. After a gap the renewer asks the kernel which address now faces the renderer, and compares; the listener, whose socket iOS may take from a suspended app, opens the same port again if it can and another if not. Either way the session subscribes afresh from the new address and says `Event::Moved`, and the track is loaded again from there. A token names its track at any address.
- **Subscriptions are renewed at half their life, and whenever events may have been missed** (`session::check_open`): on resuming, when the app is awake again and when the network changes. A renewal that fails is tried again each minute, with the once-a-second questions standing in meanwhile.
- **On iOS a silent output runs while a renderer plays** (`AudioBackend::stay_awake`, `Player::awake`). iOS suspends an app whose audio output is not running, and this app is what serves the files, hands over the next track and hears the events. It runs only while play is wanted, so a paused renderer leaves the app to be suspended as it is after a local pause. Its session is not mixable, which is what gives the lock screen its Now Playing controls; when another app has the audio, or a call or Siri interrupts, it is made again as a mixable one, so neither stops the other, and the controls return when kōan is next in front with nothing else playing (`koan-gui/src/platform/ios.rs`). Every other platform answers `None`.
- **The listener takes its port again** if its socket is taken from it, as iOS does to a suspended app, so URLs already handed out go on working.
- **What a file is** comes from its first bytes, falling back to the extension, since tracks synced before the server published ALAC's suffix are cached as `.bin`.
- **Switching output** while loaded stops the session and cues its track at the playhead on the new output, keeping whether it played. A wait stays a wait.

## Player state machine

```
                    ┌───────────┐
                    │  STOPPED  │ ← default
                    └─────┬─────┘
                          │ Play(id) if Ready
                          ▼
        ┌─────────── PLAYING ◄──────────┐
        │           (engine on)         │
        │ Pause()        │              │ Resume()
        ▼                │              │
     PAUSED ─────────────┘──────────────┘
     (engine off, decode continues)
```

**Seek** = restart playback. New decode thread, new timeline, ring buffer flushed. `position_ms` is set immediately (before decode starts) to prevent UI flicker.

**Pause** stops the engine but decode continues filling the ring buffer. Resume is instant — no re-buffering.

### Opening the output

Opening an output can wait on the audio system indefinitely: CoreAudio's `AudioComponentInstanceNew` and IO proc creation block while `coreaudiod` is busy or a USB DAC wakes, and ALSA, AAudio and iOS's session have their own stalls. The player thread never makes those calls. `try_open_session` starts nothing until the output exists: it builds a `Pending` (the item, the position, playing or paused, the stream it probed) and asks for an output keyed by device, rate, channels and depth (`OpenKey`). A thread named `koan-output-open` runs `open_output` (resolve the device, switch its rate, make the unit over a fresh ring) and sends the result back as `PlayerCommand::OutputOpened`, tagged with a ticket and the key it was opened for.

Meanwhile the transport is `Opening` and the command loop runs as usual. Pause and resume set the pending run, a seek moves its position, a skip or queue edit replaces the pending track, and stop drops it. The player publishes the pending track and run as it would a loaded one; `playhead_moving` is false while `SharedPlayerState::output_opening` is set, so clients do not count the playhead on. When the answer for the current ticket and key arrives, `start_session` starts the decoder at the pending position into the prepared ring, publishes the rate the output settled at and whether it fell back to the mixer, arms the device's rate watch, and starts the engine if the pending run is playing. Gapless transitions never reach this path: the decoder runs on into the next track on the same ring and engine.

The open thread writes no shared state and checks `open_live` (the ticket the player wants) before each call into the audio system, so an abandoned open switches no device's rate and makes no unit after it is abandoned. It also makes the device's rate watch, a call into the audio system on macOS, but the watch writes nothing until the session that takes the output arms it. iOS keeps a single watch for the session playing, and its watch costs nothing, so there it is made on the player thread at session start (`AudioBackend::rate_watch_on_player`). Whatever it made after all is dropped on its own thread, and outputs the player discards (a stale answer, a kept output that no longer fits) are dropped on a `koan-output-drop` thread: disposing of a unit goes through the same audio system. An answer for another key, or one marked outdated by a restart or route change, is dropped without stopping playback, failure or not, and the right output is asked for.

A stuck call cannot be interrupted, only abandoned, so `open_threads` counts the threads still running and at most one abandoned one runs beside the open wanted (`MAX_ABANDONED_OPENS`). `spawn_open` enforces it: beyond it the session waits, and the next open thread to return makes room. A different device or format chosen while an open cannot be abandoned waits for it to land and then asks again. `RetryOutput` is refused at the limit, and `OutputOpening::stuck` says so, so the apps hide Retry. `CancelOutput` falls back to the system's default for the rest of the run when the device waited for is a named one and the open may be abandoned, leaving the configured device as it is; otherwise it stops playback and leaves the open to land. An open that lands with no session waiting is kept (`prepared`) for a play on the same key within ten seconds, and dropped on a restart, a route change or a device change.

The runtime puts `NowPlaying::output_wait` in the Playback slice once an open has run for `OUTPUT_WAIT_NOTE` (two seconds), waking the state thread for that moment, and the desktop, Mac and iOS apps show it with Retry and Cancel. On Linux the open still takes `suppress_stderr`'s lock, so an open on a stuck ALSA device holds a fallback to the default until it returns.

Tearing a session down is a call into the audio system too. `stop_engine` stops the unit and the decoder on the player thread, as a pause does, then hands the unit and its rate watch to a `koan-output-drop` thread (`dispose`); the next open waits for that to finish before touching the device, since a rate switch under a unit still being disposed of is what crashed in #89. On iOS the rate watch is dropped on the player thread, because dropping it clears the single slot the next session's watch goes in. `reload_dsp` (on `ReloadDsp` and route changes) resolves the local device and reads its profile on a `koan-dsp-read` thread and applies the answer as `PlayerCommand::DspLoaded`, the latest ask winning; an answer for a device no longer the output is dropped. Teardowns run one at a time, each waiting for the one before. Starting, stopping and fading a unit still happen on the player thread.

Tests run the player without its command loop, so `open_inline` (on under `cfg(test)`) opens on the player thread; the tests for this path turn it off and hand `OutputOpened` to the player themselves.

## Queue & playlist

All queue entries get a `QueueItemId` (UUIDv7, time-ordered). Every operation uses IDs, not indices — handles duplicate tracks correctly and survives reordering.

```rust
struct Playlist {
    items: Vec<PlaylistItem>,
    cursor: Option<QueueItemId>,  // "what's playing"
}
```

**An item names its track by uid as well as row id.** `PlaylistItem::db_id` is the track's row, which is what the library is read by, but a row id names a track only while the row lasts: forgetting a server's tracks deletes their rows, and a sync inserts them again under ids SQLite may since have given to other tracks. Each item also carries the track's uid, which a sync from a koan server keeps the same. When the library or the queue moves, the FFI's state watcher asks `helpers::queue_relinks` where the queue's uids are now, falling back to an item's file for a uid no row holds, and relinks the queue (`SharedPlayerState::relink`) before it goes out: an item is pointed at its track's row, or at none while the track is gone, when it plays and is drawn from its own path and metadata. An unlinked item with no file, which nothing would ever fetch, fails rather than waits; it waits again when its track comes back. A saved session keeps the uid too, and a restore finds items by it before trying the row id and title.

**Status is derived from facts on the row.** Each item's display status (Playing, Queued, Played, Downloading, Failed) is computed from whether it is the cursor, its `played` mark and its `LoadState`, once per frame in `derive_visible_queue()`. Played is a mark set when the playhead reaches the item (`Player::begin_play`), not its position relative to the cursor: a queue played out of order — shuffled, or jumped about in — would otherwise show rows as played that never were. A repeating queue clears the marks when it starts over.

**Advance vs peek:** `advance_cursor_loadable()` moves the cursor (explicit NextTrack, and auto-advance when the decode thread finishes). `lookahead_after()` reads without moving (decode thread gapless lookahead). Both pass over `Failed` items and both stop at a track still arriving: the lookahead queues nothing past it, the session drains, and the advance waits for it. Passing over it gaplessly would move the cursor beyond a track that was never heard.

**Play mode.** `Player::mode` is shuffle on or off and `Repeat::{Off, Queue, One}`. `publish()` writes it to `SharedPlayerState::play_mode`, and the queue's own reads follow that copy. Which item follows another is decided in one place, `Playlist::follows`. In order, under `Queue`, at the end of the queue it wraps to the first item that has not failed, and the step is marked `Lookahead::wrapped`. Under `One` it returns the same item, unless that item has failed. An advance is a move on, so it treats `One` as `Queue`: Next and Previous leave a repeating track and wrap at the ends. Only a track playing out opens the same item again. That is decided in `track_ended()`, which both the decoder finishing and a renderer reporting a finished track go through. With repeat on, a track that ends with nothing heard stops rather than going round forever. The mode is saved beside the position rather than with the queue, and restored before any queue.

**Shuffle never moves the queue.** It is a `PlayOrder` held in the `Playlist` beside the items, under the same lock: `upcoming`, the rows left to play in this pass in the order they will, one per track (a library id, or a path), none played and not the cursor's track. `follows` reads its first playable row, so the decoder's lookahead and the advance make one pick. `Playlist::reconcile` runs with every content change and keeps it true: rows removed leave it, rows queued take random places in it. When the pass is spent and the queue repeats, `follows` draws the next pass once and keeps it in `next_pass`, so a lookahead across the turn is the pass that plays; the cursor reaching a row of it starts the new pass and clears the played marks. Previous walks `history`, the rows the cursor has been on. Turning shuffle off drops the order and the queue plays on from the cursor. The order is not saved: a restored session draws a new one from the rows not marked played. The downloads follow it (`reach_order`), since a remote queue fetched in queue order would make every shuffled track wait. The alternative, shuffling the queue in place, made the queue a display of the play order, and status derived from position then marked every row the shuffle had put behind the cursor as played.

Advancing parks on the next item that is not `Failed`, including one still downloading — playback stops until its `TrackReady`/`TrackStreamReady` arrives, which only reaches the player because the cursor is sitting on it. Skipping ahead to the next `Ready` item instead would drop the track from the queue permanently. The gapless lookahead follows the same rule: it steps over a `Failed` item and stops at a `Pending` one, so decoding ends there and the advance parks on it. Both advance and peek treat a reference item that is no longer in the playlist as "nothing follows", whatever the repeat mode: restarting from index 0 would silently replay the queue from the top. That is a different case from a wrap, which only leaves from an item still in the queue.

**With the server out of reach, only what is here plays.** `SharedPlayerState::here_only` says nothing can be fetched now (`remote::offline::out_of_reach`): offline mode is on, or the last try at the server met no route, no address or no connection (`Outage::is_cut_off`). A server answering with an error status is in reach, as is a link iOS hung up by suspending the app; the flag clears when the server answers anything, a download getting through or the link coming up (`Outage::answered`), and every track the player still wants is a download retrying on the outage's backoff. While it is set the play order passes over a `Pending` item, unless its bytes are arriving anyway, as it passes over a `Failed` one (`PlaylistItem::plays`), in the advance, the decoder's lookahead and `still_follows` alike. Waiting on a track no download can reach would otherwise be all an offline phone does. The download queue's watcher sets the flag and sends `PlayerCommand::ReachChanged` on each edge, and the player takes the lookahead again under the new rule, both ways, so a track passed over is played once the server is back. A wait the listener chose (`Waiting::chosen`: a play, a replace, a cue) is never moved: it stays with `NOT_HERE` as its `start_failure`, and its download is tried at once, which is how the server is found again. A wait the player came to by itself moves on to the next track here; with none, the advance waits on the next track that will play once the server is back, with `NOTHING_HERE`. Both are looked at again after every command, since a track queued that is here or a download landing (settling tells every waiter while out of reach) ends them as well as the server coming back.

The player's state is one `Transport`: `Idle`, `Waiting`, or `Loaded(Session)`. A `Session` owns whether it plays or is paused, the track under the playhead, and its `Output`: `Local`, the engine and the decode thread feeding it, or `Renderer`, a UPnP renderer handed a file or a stream processed here (see "UPnP renderers"). Pause, resume, seek and stop act on the session's output. Everything front ends read about playback — `PlaybackState`, the wait, `track_info` — is written by `publish()` alone, from the transport, after each command and each wake, so none of it can disagree with what is loaded. The playback state and the wait share one atomic, so no reader sees one without the other. `Waiting { id, position_ms, start }` is set by a play or cue on a track that cannot open yet, and is the only thing that lets `TrackReady`, `TrackStreamReady` or a stream probe open one. It is published as `SharedPlayerState::is_waiting`; clients read it rather than inferring a wait from the cursor's download status, and a play/pause toggle treats a wait to play as playing (`wants_to_play`). Session restore and hand-off send a `Cue` or `ReplacePlaylist { position_ms, play }` straight away and leave the waiting to the player.

An implicit move — the playing track removed, an undo orphaning it, a download that cannot land, the decoder reaching the end — carries the listener's last request to the track it lands on: playing stays playing, paused stays paused, and with nothing loaded only the cursor moves. Only a command naming playback (play, next, previous, resume, a cue or replace that asks to play) starts sound. A cursor merely sitting on a downloading track — a session restored stopped — therefore stays stopped when the download lands. Pause and resume while waiting change how the track will open, so a track paused on its way arrives paused. A wait at a position other than zero holds out for the whole file, since a stream cannot reach the position before it plays the part ahead of it.

A download that gives up sends `TrackFailed` instead, and the parked cursor advances past the item rather than waiting for a `TrackReady` that cannot come. The reason rides on the item as `LoadState::Failed(reason)` and out through `QueueEntry::error`, because a queue of unplayable tracks and a queue still fetching look identical without it.

**Download progress is not a queue mutation, nor an engine event.** The downloader stores each chunk's byte count into the transfer's `ByteFeed`: one atomic store, with the lock and wake taken only while a decoder is parked on it. Progress therefore moves without the playlist lock and without bumping `playlist_version`, which every front end reads as "refetch the queue". At most every 250 ms a chunk takes a rate reading for every transfer, and that rings the store's own `moved()` signal, never `engine_changed`. Only what draws progress wakes for it: the FFI's `Figures` slice, published from its own thread, and GraphQL `queueSnapshot`. Links, `nowPlaying` and the state watcher sleep through a download. The apps' rings and bars do not wait on anything: `TransferMeter` reads `transfer_readings()` each frame of a display link that runs only while a transfer is going and something on screen shows it. Measured in a release build, the bookkeeping is about 60 ns per 64 KB chunk, or 0.001% of a core at 10 MB/s.

**Downloads follow the playlist.** `Player::spawn` starts the download queue (`remote/queue.rs`). Its watcher re-syncs whenever `pending_version` moves (items added or removed, or one put back to `Pending`) or the cursor moves. A sync takes every item still `Pending` in the order the player will reach it, from the cursor to the end and then from the top, so jumping ahead puts the tracks after the new cursor before the ones behind it. Each item either joins the live transfer for its track or is queued in that order; anything the playlist no longer holds is let go. Front ends add tracks to the player and nothing else. When each front end queued downloads alongside its `AddToPlaylist`, a worker could start before the player had applied the command, and an entry left queued after the playlist was replaced cost a worker a timeout.

**One table of transfers.** The download store (`remote/downloads.rs`) belongs to `SharedPlayerState` and is the only record of what is in flight. Each transfer is keyed by its library track and holds its paths, byte feed, total, state and every queue entry waiting on it. The queue decides what to fetch when; claiming, joining and letting go are the store's, done under the queue's lock so none lands between another's look and its act. A claim is not listed until bytes are to be fetched, so a track found on disk never shows as a download.

`LoadState::of` reads the item first: once it is `Ready` or `Failed` that stands. A `Pending` item reads the listed transfer for its key, whichever entry started it, so a second entry streams and shows progress from the same bytes. The decoder waiting at a `.part` file's write head reads only the item's state.

When a transfer ends, `downloads::settle` writes every waiter's state, then marks the store's row, all under the queue lock; `Settled::announce` then wakes the `ByteFeed` and sends `TrackReady` or `TrackFailed` for an entry under the cursor, with no lock held. A decoder woken before the state is written would read "still downloading" and park again with nothing left to wake it.

A transfer nothing wants any more stops, mid-transfer included; it asks every 250 ms. Nothing may observe a transfer as unwanted while it is changing hands. `ReplacePlaylist` swaps the playlist in one write (`SharedPlayerState::replace_playlist`), so no sync sees it empty between a clear and an add; and a sync hands every transfer's waiters over in one store call (`DownloadStore::resync`), so the per-chunk `abandoned` check never lands between letting go of the old entries and joining the new.

## koan-core modules

### `audio/`

| File | Purpose |
|---|---|
| `backend.rs` | `AudioBackend` + `AudioEngineHandle` traits — platform-agnostic audio output abstraction |
| `coreaudio_backend.rs` | macOS: `CoreAudioBackend` impl wrapping `engine.rs` + `device.rs` (`#[cfg(target_os = "macos")]`) |
| `cpal_backend.rs` | Linux and Android: `CpalBackend` impl using cpal — ALSA/PipeWire/PulseAudio, or AAudio (`#[cfg(any(target_os = "linux", target_os = "android"))]`) |
| `engine.rs` | CoreAudio AUHAL setup, render callback (unsafe extern "C"), AudioEngine lifecycle (macOS only) |
| `device.rs` | CoreAudio device enumeration, sample rate get/set/watch (macOS only) |
| `buffer.rs` | `PlaybackTimeline` — track boundaries, `current_playback()` position query (binary search), decode thread entry points (`start_decode`, `decode_single`, `decode_queue_loop`) |
| `replaygain.rs` | EBU R128 loudness scanning, gain application, tag read/write via lofty |
| `dsp/` | `Setup` (a profile with its responses loaded), `Chain` (the per-session processing), the derived preamp. `impulse.rs`: responses as routes — a weighted mix of inputs convolved into weighted outputs, with delays — and the convolution stage. Importers for Convolver `.cfg`, CamillaDSP, Equalizer APO/AutoEQ/REW text and raw coefficients; `import.rs` sorts what it is given; `profiles.rs` saves, renames, assigns and describes profiles for every front end |
| `viz.rs` | `VizBuffer` (lock-protected ring of f32 samples for analyzer), `VizSnapshot` (atomic snapshot for UI thread), `VizLevels` (spectrum reduced to low/mid/high, cloning no waveform) |
| `analyzer.rs` | FFT analysis thread — 48-band spectrum, VU meters, peak hold, beat detection (low-band transient). Runs at whatever rate a client sets, decays to flat when the play head stops, and parks when nothing is reading. Publishes to `VizSnapshot`. |
| `streaming.rs` | `PartialFileSource` — reads a download in progress off disk, blocking at the write head |

### `player/`

| File | Purpose |
|---|---|
| `mod.rs` | `Player` struct, command loop (`run()`), `start_playback()`, `update_playback_state()` |
| `commands.rs` | `PlayerCommand` enum (includes `UpdatePaths`, `InsertInPlaylist`), `CommandChannel` (bounded crossbeam) |
| `state.rs` | `SharedPlayerState`, `PlaylistItem`, `Playlist`, `QueueItemId`, `LoadState`, `PlaybackState`, `derive_visible_queue()`, `insert_items_after()`, `update_paths()` |
| `undo.rs` | Undo/redo stack for playlist operations (100-deep). Batching support for multi-step ops (e.g. drag). |
| `renderer.rs` | The UPnP renderer as an output: starting tracks or a processed stream there, the next-track hand-over, pause/seek/resume, end-of-track and external-stop detection, volume. See "UPnP renderers" |

### `upnp/`

| File | Purpose |
|---|---|
| `discovery.rs` | SSDP: `M-SEARCH` on request, then `ssdp:alive`/`byebye` on port 1900. Entries lapse at their `max-age` when next read; no timer |
| `description.rs` | Device description and SCPD parsing: AVTransport, RenderingControl, ConnectionManager, gapless support, OpenHome noted for later |
| `session.rs` | One renderer: SOAP actions, GENA subscription and renewal, the watcher that turns events into snapshots, polling fallback |
| `serve.rs` | The HTTP listener renderers fetch from: tokenised files with `Range`, processed streams, cover art, `NOTIFY`; how much of each has been sent |
| `stream.rs` | A processed stream: the encoder that drains the ring (TPDF dither, FLAC or WAV), the `Pipe` connections read from, ICY titles |
| `soap.rs` / `didl.rs` / `xml.rs` | Envelopes and faults, DIDL-Lite and MIME choice from `GetProtocolInfo`, a small element tree over quick-xml |

### `db/`

| File | Purpose |
|---|---|
| `schema.rs` | DDL: artists, albums, tracks, scan_cache, remote_servers, organize_log, tracks_fts (FTS5) |
| `connection.rs` | `Database::open()`, WAL mode, pragmas |
| `queries/mod.rs` | Row types (`ArtistRow`, `AlbumRow`, `TrackRow`, `PlaybackSource`, `LibraryStats`, `TrackMeta`), re-exports |
| `queries/artists.rs` | Artist upsert/query |
| `queries/albums.rs` | Album upsert/query |
| `queries/sources.rs` | Track identity: the `local_files` and `remote_entries` source rows, `link()` (which track a source is), `derive()` (a track's columns from its sources), merge, split and removal |
| `queries/tracks.rs` | `upsert_track` and the removal entry points over `sources`, track reads, playback source resolution, `track_id_by_path()` |
| `queries/search.rs` | FTS5 full-text search |
| `queries/scan_cache.rs` | Mtime+size change detection to skip unchanged files, read only for the directories a scan covers |
| `queries/stats.rs` | Library statistics |
| `queries/lyrics.rs` | Lyrics caching (synced + plain, per-track) |
| `queries/bookmarks.rs` | Subsonic bookmarks: one saved position (and note) per account and track, for resuming long tracks. Followed through track merges |
| `queries/play_queues.rs` | Subsonic saved play queues: one per account, its entries rows naming tracks (followed through merges, dropped with their track), the current entry held by its place as saved |
| `queries/ratings.rs` | One-to-five ratings of tracks, albums and artists, per account, by row id. Subsonic's `setRating`, `userRating` and the `highest` album list. No rating is no row |
| `queries/scrobbling.rs` | Accounts' scrobbling services and the outbox of plays waiting for them. A trigger on `play_history` queues reported plays as they are recorded; connecting queues the heard history |
| `queries/favourites.rs` | Favourite/star status by row id (syncs with Navidrome). Favourites, playlists, play history and shares carry a `user_id`: each account on a server has its own, as Navidrome keeps them. `LOCAL_USER` (0) is the caller with no account — the apps, the TUI, auth-disabled mode, the Subsonic shared secret — and resolves to the first admin once one exists, so a local library and a single-user server behave the same (`queries/auth.rs`) |
| `queries/smart.rs` | Smart playlists: rules (`crate::smart`) compiled to one parameterised query over tracks, the owner's plays and favourites. The selection is written into the playlist's entries, so every reader sees an ordinary playlist; reads re-evaluate one older than a minute (a random order, a day) and write only when the selection moved, keeping entry ids. A scrobble or favourite on the server re-evaluates at once the owner's playlists whose rules read it, and `clients::changed` has devices pull any that moved. A read never waits for the write lock: behind a scan it serves the last contents, and the refusal is remembered for the minute so each read does not evaluate again |
| `queries/history.rs` | Play history — one row per play, written when a track starts. On a server, also forgettings (`play_history_forgotten`) and the pages devices read after a cursor of two `AUTOINCREMENT` ids; on a device, the outbox of scrobbles and forgettings waiting for the server |
| `queries/playback_state.rs` | The saved session (queue, position, play mode), one per device on the config directory, keyed by the device's `LinkIdentity::files` prefix: the app (`''`) and the terminal UI (`terminal-`) run side by side on one library and each restores its own. A headless server keeps none. `KoanEngine::save_session` and `save_position` write nothing while the restore is under way, and before it only once the person has changed the queue (`SessionGate`), so a quit or a timer save early in a run, or after a failed read, never replaces the saved session with an empty or half-restored queue, in every app |

**Indexes and the planner.** Every question the library is asked about a handful of rows is answerable from an index, so a query plan that says `SCAN` is a defect unless the query genuinely means "all of them". Two shapes defeat an index and neither one fails, so both only ever show up as cost: an `OR` spanning different columns or different tables — a track is reachable by `path`, `cached_path` or `remote_url`, and an artist by their own credit or their album's — and a `LIKE` pattern or a collation the index was not built with. The first is written as a union of indexed lookups; the second as a range over the indexed column. `db/schema.rs::tests::hot_queries_do_not_scan` asserts the plans, because a rewrite that quietly loses its index reads the same.

**Writes and the lock.** SQLite has one writer, and every `UPDATE`, `DELETE` and `INSERT` takes the lock before it looks at a row, so a statement that changes nothing still waits behind a scan or sync holding it, for up to the 30 s busy timeout. Hence: `create_tables` does its DDL and repair sweeps only when `PRAGMA user_version` is below `SCHEMA_VERSION` (bump it for any schema change or sweep); bookkeeping a request should not wait on goes through `connection::without_waiting`; multi-row edits run in `queries::atomically`, one lock acquisition rather than one per row; and the sync upsert compares before it writes, so a resync of an unchanged library writes nothing.

Statistics matter as much as the indexes: with none, the planner guesses the same row count for every index and will pick one that merely supplies the `ORDER BY` over the partial index on the column being filtered. `PRAGMA optimize` runs on open and after anything that changes the library in bulk — a scan, a remote sync — bounded by `analysis_limit` so it stays a fraction of a second at any library size.

**Ids:** every artist, album, track and playlist has a `uid`, a UUIDv7 written by an insert trigger, and that is the id every surface publishes: Subsonic, GraphQL, the link. Row ids stay internal join keys, because they are numbered per table (album 5 and song 5 collide at an endpoint that takes either) and per database. A client syncing from a koan server adopts the server's uid for each row it writes a remote id to (`queries::adopt_uid`), so ids pass between server and devices untranslated; a uid another row already holds is left to it, so the unique index cannot be broken by a duplicate. Ids from servers that are not koan are not UUIDv7 and are never adopted. Arguments accept a uid or a bare row id, which clients from before uids still send; Subsonic also takes `ar-`/`al-`/`mf-` prefixes. Share ids are not uids: they are 128 random bits, since a share link must not be guessable and a UUIDv7 carries its creation time.

**Track identity:** each file on disk is a row of `local_files` and each server entry a row of `remote_entries`, holding that source's tags as it gave them; nothing else writes to them. A track holds at most one source of each kind, and its own columns (names, audio properties, path, server id) are derived from its sources by `sources::derive`, the file's first. The names come whole from one source, because mixing one source's title with the other's album names a track neither has; genre, MusicBrainz ids, audio properties and position fall back to the server's where the file has none.

Which track a source belongs to is decided only by `sources::link`, on one normalised key (NFC, lowercased, whitespace collapsed, disc 0 as none): the same album, album artist, disc, number and title with the track artist as a tie-break, or the same MusicBrainz recording on the same release. Two sources of the same kind are never one track, and a match with two candidates is declined rather than guessed. `link` runs when a source arrives, when its tags change and when its partner goes, so a corrected tag can pair a track or split it, a moved file takes over its server copy, and a server that renumbered hands its tracks to the new ids. A merge keeps the older row, with its id and history; the track's uid is the koan server's when it has one.

**Album and artist identity:** an artist is its folded name (`artists.name_key`). An album is its folded title (`albums.title_key`), its album artist and its MusicBrainz release when one is known, so two editions with their own release ids are two albums; a track naming no release joins the album of its names that has none either. A release id is filled once and never overwritten, so files of two editions cannot trade it. A track only the server has joins the album holding the server's id for its record, and an album's server id is the one most of its entries give. When an album of files takes a server id that a server-only album already holds, that album is folded into the one with files, which is how a record the server names one way and the files another becomes one album.

**Favourites** name rows by id (`favourites.track_id`, `favourite_albums.album_id`, `favourite_artists.artist_id`) and follow them through merges, as ratings (`track_ratings`, `album_ratings`, `artist_ratings`) and bookmarks do. `rebuild_index` forgets what the sources said and keeps the rows: the next scan and sync read every source again and each reclaims its row by path or server id, so favourites, history and playlists survive it.

### `index/`

| File | Purpose |
|---|---|
| `scanner.rs` | Streaming library scan: walkdir → rayon tag reads → bounded channel → one DB transaction per 1000 files, reads and writes running at the same time. An import of dropped files goes through the same reads and writes |
| `lane.rs` | One scan at a time: a full scan and the watcher's rescans wait for each other on one lock rather than racing over the same rows. An import does not wait for them, since it only adds; it waits only for a folder being forgotten. The scan holding it can be cancelled by the person or by forgetting a folder it covers |
| `metadata.rs` | Tag reading via lofty (ID3, Vorbis, MP4, etc.), codec detection from extension |
| `folder_art.rs` | Covers kept as image files beside the tracks: `cover.*`, `folder.*`, `front.*` in that order (Navidrome's default), any case, from a disc folder's parent when the disc folder has none, then embedded art. `cover_art` is the one lookup every front end and the server use. Each directory's listing is kept against its mtime. A watcher rescan of a folder writes its albums and tracks to `art_evictions`, so the apps' caches drop covers an image change made stale |
| `cover_files.rs` | The cover images a full scan walked, compared with the ones it saw last (`cover_files`): a directory whose image was added, replaced or removed has its records written to `art_evictions`, as a watcher rescan does, for libraries the watcher hears nothing from. A re-tagged file is written there by `update_scan_cache` whichever scan reads it |
| `playlist_files.rs` | Playlist files the scan walk finds: Navidrome `.nsp` into smart playlists, `.m3u`/`.m3u8` into ordinary ones resolved by path. The file stays authoritative: changed, it rewrites the rules; gone from a directory the scan covered completely, it deletes the playlist |
| `id3v2_pictures.rs` | MP3 tag reads with the embedded art held back — walks the ID3v2 frame headers and serves lofty zeros over the picture frames it would only discard |

### `format` (from sift)

fb2k-compatible template engine, re-exported from [sift](https://github.com/radiosilence/sift) as `koan_core::format`. sift is the tagger and library organiser koan shares with other importers; it holds the one copy of the engine so that a path koan plans and a path sift files agree. `MetadataProvider` is the trait koan implements over its rows; `format::format` evaluates a pattern, `format::parse` validates one.

### `remote/`

| File | Purpose |
|---|---|
| `client.rs` | Subsonic/Navidrome HTTP client. Signs requests with an API key, or the password (`p=enc:` over HTTPS, token auth over HTTP). Endpoints: ping, getArtists, getAlbumList2, getAlbum, search3, scrobble, reportPlayback (OpenSubsonic `playbackReport`, probed once per client), download. Two HTTP clients: total-deadline for JSON, stall-bounded for downloads |
| `queue.rs` | The download queue: what to fetch when. Follows the playlist, runs a worker pool and a two-permit priority lane for the track under the cursor and the one after it. Workers hold back while the cursor's track is being fetched. Tracks wanted only in the cache (`DownloadQueue::cache`) wait behind the playlist |
| `downloads.rs` | The download store, one per player: every transfer keyed by track, with its waiters, byte counts in a `ByteFeed` a decoder can wait on, and a version that moves only when a transfer is listed or settles. `settle` is the one way a transfer's end is told |
| `download.rs` | The one place bytes are streamed to disk: `.part` temp file → verify → atomic rename, progress callback, retry with backoff. A server that is not answering (503, 429, 502, 504, no connection) is waited out on a per-client `Outage` rather than failing each track in turn. Used by `client.rs` |
| `sync.rs` | Library sync: stable `alphabeticalByName` album list (500/page), then every song via empty-query `search3` (500/page, four in flight) joined to it, one transaction per page. Servers that list no songs that way fetch albums one at a time with rayon. Reports progress per page. Whether to walk at all is `helpers::sync_remote`'s: koan's own syncs walk only when the server's `getIndexes` `lastModified` has moved since the last complete walk (`remote_servers.library_version`), and from a server offering `koanChanges` not even then: `sync_changes` applies what changed since `remote_servers.library_cursor` in one transaction. A sync holds `sync.lock` beside the database; one in another process meanwhile walks by the date, and marks what it wrote so that neither records a version (`mark_shared`). The server's side is a log kept by triggers (`db/queries/changes.rs`), and koan-server's `clients/library.rs` tells linked devices its position as it moves (`helpers::follow_library`) |
| `lrclib.rs` | LRCLIB API client for lyrics fetching (synced LRC + plain text) |
| `profile.rs` | What the signed-in server is: `ping` and `getOpenSubsonicExtensions`, probed once per sign-in. koan's features are gated on the extensions listed (`koanLink`, `koanDevices`), not on the server's name |
| `history.rs` | Play history shared through a koan server offering `koanHistory`: flushes the outbox, adopts other devices' plays after a cursor (leaving out this device's own, which come back within `SAME_PLAY_SECS`), applies forgettings. Part of every sync; `LinkCommand::HistoryChanged` runs it alone |
| `dial.rs` | Opens the WebSockets of `link.rs` and `pair.rs`, within a limit on the whole of it. A link attempt under way is dropped and made again when the network or the sign-in changes, and when the app comes to the front unless it has only just begun |
| `link.rs` | The client's WebSocket to a koan server (`/rest/koanLink`): `LinkCommand`s down, `LinkReport`s up (state, push token, relayed commands, Live Activity token). The wire format every device speaks, LAN connections included |
| `levels.rs` | A controlled device's audio levels on its controller. `Feed` reads the analyser for every link session watching (`watchLevels`) and only while one is; `Interp` draws received frames behind the remote playhead as the frames themselves give it, keyed by position; `Remote` is the controller's subscription and its display-rate ticker |
| `wire.rs` | Runs a WebSocket session event-driven: one `poll` on the socket and a pipe the engine's change signal rings, so a link reports a change at once and sleeps otherwise |
| `devices.rs` | The devices this one can play on (the account's, from the link; the network's, from `nearby`), which one the app controls, and routing a command to it: LAN connection, then the link, then one `koanCommand` request |
| `nearby.rs` | LAN discovery and control: a listener on `devices.port`, Bonjour through the system's `dns_sd`, a connection to every device found or listed by address. What a peer is, by the id it states and the key it proved, and so what it may send |
| `nearby_tls.rs` | The TLS 1.3 those connections run in: rustls configured for raw public keys, ML-DSA-65 and X25519MLKEM768, and the plain WebSocket of apps from before it |
| `proof.rs` | This device's key, and the keys of the account's devices as the server sent them: who an id and a key belong to |

### Other

| File | Purpose |
|---|---|
| `config.rs` | Figment-based layered config: defaults → `config.toml` → `config.local.toml` → `KOAN_*` env vars. Library, playback, remote, organize, visualizer, graphql, subsonic, auth, sharing, push and devices sections. `Config::persist()` writes each changed key to the file `layer_of` assigns it. |
| `signal.rs` | `Wake` — a generation counter a reader can wait on, and the process-wide one every front end waits on. What lets koan hold state in versions and atomics without anyone having to look again |
| `organize.rs` | File renaming using format strings. Preview/execute/undo, all planned by one `plan()` so a preview and the execute that follows it agree. Scoped by track id or by path. Refuses to overwrite; database rows (track paths, scan cache, favourites, playback state) are rewritten in the same transaction as the move. Playlists need no rewriting — they point at library rows, not at paths. Every move is logged for undo. Moves ancillary files (cover art, cue sheets). |
| `lyrics.rs` | LRCLIB lyrics fetching and parsing (synced LRC + plain text). Cached per-track in SQLite. |
| `scrobbling.rs` | Forwarding plays to ListenBrainz and Last.fm (`scrobbling/lastfm.rs` holds Last.fm's signed calls, its sign-in round trip and the server's key from `[lastfm]`): one sleeping thread, woken when a play is queued, sending the durable `scrobble_outbox` in batches and backing off only while the service is unreachable. Now-playing notices are best effort |

## koan-cli modules

Thin binary crate. `main.rs` has the clap CLI struct definitions, match dispatch, logger setup, and signal handling. Delegates everything to command handlers (some in koan-cli itself, some calling into koan-tui and koan-server).

## koan-gui: the theme in GPUI

`koan-gui` draws only the kōan look (docs/design/koan-theme.md); there is no system theme. `theme::Look::of(window, cx)` is a window's appearance and the tokens and accent for it, read by every component as it renders; `theme::KoanTheme` holds what windows share (text size, "show icons"). The record's accent is an entity, `AccentFeed`, holding four colour slots (fill and text, per appearance). A new record's accent settles on the GPU: the slots' ends are written once, in OKLab, and every quad, glyph and shadow drawn in the accent reads them at present time, so no frame is drawn while it moves. Shader uniforms, paths and the text caret name the slots too, and a fade's ends read a slot as the fade starts, so a turn draws no view again; the feed notifies its observers (`theme::observe_accent`) only where no slots could be claimed and each view draws the colour itself. Appearance and text size, which change rarely, do redraw everything.

**A window's root is two cached views.** The wash (`theme::wash::Wash`) and the content sit side by side under a root whose render only calls `KoanTheme::drive` and places the two cached views. A frame of the drift then redraws the wash without re-laying out the page: `request_animation_frame` dirties the view that asks and every ancestor, so content that is not in its own cached view is redrawn on every frame the wash moves. `storybook::Storybook` is the reference shape.

**Nothing heavy on the main thread.** The accent is worked out, and each record's sleeve reduced to the wash's small field, on the background executor; the main thread installs the finished texture. Where the renderer draws shaders, the wash is rebuilt from that field at each present, its appearance and tint applied as uniforms, so a change of either needs no new texture; elsewhere it is baked whole per appearance and tint. Either way it is one quad per layer (two while a record dissolves into the next), presented only while it drifts or fades, and released from the sprite atlas after the frame that last drew it. On macOS the window's display link runs on a present thread of GPUI's, which presents a frame whose only motion is shaders (the wash, the playing bars, the seek bar's glide) again from the last frame drawn, so the main thread sleeps while music plays; it is woken for a frame GPUI asks for, a moving layer group, or a dynamic colour drawn into a layer, such as an accent turn. GPUI rasterises an icon's SVG sprite on the main thread the first time each glyph is drawn at a size; it is kept in the atlas after that.

**An idle window asks for no frames.** GPUI's macOS and X11 backends, as published, wake a visible window at every display refresh and find nothing to draw. koan's fork of GPUI (radiosilence/gpui, branch `koan`) stops the display link, or the X11 refresh timer, after three frames no one asked for, and starts it again through GPUI's `frame_waker` and `schedule_frame`, as the Wayland backend already does; on iOS the shared `CADisplayLink` pauses after two idle ticks, is resumed by any window's wake, and never runs while the scene is in the background. A paused window then costs nothing. The commit is proposed upstream; until it is taken, the fork carries it through each merge of GPUI's main.

**Decorative motion is paced, and on iPhone and iPad the display link slows to it.** A shader's uniforms can hold their time-driven presents apart (`ShaderUniforms::set_present_interval`, koan-kit's `Animated::pace`): the wash at 33 ms, glides (the seek bar's fill, a download's ring) at 66 ms, the playing bars at 33 ms, the analyser's own rate. A write is presented at once whatever the pace, but on a link slowed to a pace that is the paced refresh, so what a finger moves (`Follow`, `Push`) counts as moving for a tenth of a second after each step, which keeps a drag at the display's rate beside the wash's thirty. At the end of each frame GPUI tells the platform how often the window wants frames (`FrameCadence`: every refresh while anything else moves or input runs, the fastest pace while only paced shaders do, idle otherwise), and on iOS the display link's `preferredFrameRateRange` follows it, so a ProMotion screen playing music with the wash drifting refreshes thirty times a second rather than a hundred and twenty. A wake from outside a frame, such as a touch or a key, puts the link back to every refresh at once. The Mac's link keeps the display's own rates and gives back the updates no shader is due at: a `CAMetalDisplayLink` drawable reaches the screen at its update's target, a slowed link targets a whole paced interval ahead, and one sped up again by a click would show the new frame and then the older one after it. The window's frame limits (an inactive window, thirty a second; thermal pressure, sixty) hold shader-only presents as they hold frames. Low Power Mode sets none: koan-kit's windows lift GPUI's thirty a second, which made a drag look broken, and decorative motion stands still there anyway.

**Shaders are compiled before they are drawn.** GPUI compiles a shader program's Metal pipeline from source, and the frame that first drew one used to wait for it: the first pull past a page's end, swipe back or sheet after a launch stood still meanwhile. koan-kit hands its programs over as the theme is set up (`compile_ahead` in `components/program.rs`, `gpui::compile_shaders_ahead`), and the renderer compiles them on a thread of its own from the moment the first window is made, in the order a launch and then a finger need them. A frame that reaches a program first compiles it itself or waits for the thread already at it. A new program drawn outside the prism goes in that list. Linux's renderer compiles each as it is first drawn.

**The playing bars are painted by the window's root.** GPUI redraws a view and every view above it, so bars drawn by their row would lay out the queue or the album grid at the analyser's rate. A row draws an empty slot (`levels::bars`) that records its bounds and clip in prepaint, keyed by the row's element state so it is dropped the first frame the row is not drawn; the root paints the bars over its content (`levels::paint`). An analyser frame redraws the root alone, its content replayed from cache. The analyser is read only while a slot exists, and parks when none does.

**Icons** are generated by `mise run icons` into koan-kit's `theme/icons/glyphs.rs`, with an `Icon` enum named as `Support/Icons.swift` names them. Each (glyph, stroke width, layer) is an asset path that `theme::icons::Assets` turns into an SVG on first use, since the stroke is set by the type size rather than scaled with the drawing.

**Geist Mono** is bundled as static 200, 300 and 400 faces cut from the variable font the SwiftUI apps ship (`mise run gui:fonts`): GPUI chooses among a family's faces by weight and never sets a variable font's `wght` axis.

## koan-tui modules

| File | Purpose |
|---|---|
| `app.rs` | `App` struct (state machine), `Mode` enum, `PickerAction` enum, `ContextAction` enum, event handlers (key/mouse per mode). Sub-state structs: `QueueState`, `LayoutRects`, `ArtState`. |
| `ui.rs` | Render pipeline: layout computation -> transport bar -> content area (queue +/- library) -> overlays (picker, context menu, organize, track info, cover art zoom) -> hint bar |
| `transport.rs` | `TransportBar` widget: seek bar, current track info, click-to-seek |
| `queue.rs` | `QueueView` widget: album-grouped display with headers, status icons, selection markers, drag target line |
| `library.rs` | `LibraryState` + `LibraryView`: flattened tree (artist->album->track), expand/collapse, substring filter with cached artist list |
| `picker.rs` | `PickerState`: Nucleo fuzzy search engine, multi-select, colored result parts. Sentinel helpers for artist drill-down. |
| `cover_art.rs` | Halfblock rendering: the cover (folder image or tags, see `index/folder_art.rs`) -> resize with Lanczos3 -> 2 pixels per terminal cell (upper half block char with FG/BG colors). Forces even pixel height to prevent black bar artifacts. |
| `track_info.rs` | `TrackInfoOverlay`: modal with full metadata fields + embedded album art |
| `theme.rs` | Color palette. Cyan for active/cursor, green for albums, DarkGray for hints. |
| `context_menu.rs` | `ContextMenuOverlay` widget: action list popup (play, remove, favourite, track info, organize, copy share link) |
| `organize.rs` | `OrganizeModalState` + `OrganizeOverlay`: pattern picker, scoped preview table, background execute with path update propagation to player |
| `visualizer.rs` | 22-mode visualizer: bars, oscilloscope, radial, particles, lissajous, spectrogram, stereo waveform, VU meter, flame, plasma, tunnel, wireframe, metaballs, starfield, terrain, moire, kaleidoscope, julia, spiral, interference, wormhole, matrix. Picker with live preview, matrix overlay, bass shake. |
| `viz_picker.rs` | Visualizer mode picker modal with live preview |
| `lyrics.rs` | Lyrics side panel: synced (LRC) line highlighting with auto-scroll, plain text fallback |
| `device_selector.rs` | Audio output device selection modal |
| `help_modal.rs` | Help overlay with key binding reference |
| `keys.rs` | `HintBar` widget: mode-specific key binding hints |
| `media_keys.rs` | macOS Control Center integration via souvlaki. Pumps CFRunLoop manually (terminal apps don't have a Cocoa event loop). Maps media key events to PlayerCommands. |

## koan-server modules

| File | Purpose |
|---|---|
| `graphql/` | async-graphql schema, resolvers, axum HTTP server. Relay pagination, rich filters, mutations for playback/queue/library/favourites/playlists. rusqlite is blocking, so resolvers run their DB and HTTP work on `spawn_blocking` with a pooled connection; parent → child edges go through dataloaders. |
| `subsonic/` | Subsonic REST API endpoints for compatibility with existing clients (DSub, Symfonium, play:Sub). The router and shared state in `mod.rs`; a file per concern (auth, parameters, ids, the response tree in `response/`, whose element names are the `Tag` enum) and per endpoint group; koan's own extensions, the `/rest/koanLink` WebSocket among them, under `koan/`. Tests sit beside the code they test. |
| `mcp.rs` | MCP server on stdio -- exposes `schema_sdl` and `graphql` tools for Claude Desktop integration. |
| `clients/` | Linked apps by account. Sends each link that asks the account's other devices whenever one changes (`registry.rs`), relays commands between them and wakes the absent by push (`relay.rs`), pushes Live Activity updates for a device a phone is controlling (`activity.rs`), carries out standing orders (`orders.rs`), tells devices where the library is as they link and as it moves (`library.rs`) and to sync when a playlist changes (`notify.rs`). What it keeps across restarts is `koan_core::db::queries::link`. |
| `auth/` | JWT middleware (cookie or bearer), password checks for transports that send credentials with every request, and the `/auth/login`, `/auth/refresh`, `/auth/logout` routes. |
| `ui.rs`, `ui/` | The web UI: server-rendered pages on askamastar, each put in the place of the one before it so that the browser's player keeps playing, with the parts that change on their own sent again alone. See [docs/design/web-ui.md](docs/design/web-ui.md). |

## Picker actions

The picker (track/album/artist search) has three confirm actions:

| Key | Action | Behaviour |
|---|---|---|
| `Enter` | Append | Add to end of queue, don't play |
| `Ctrl+Enter` | Append & Play | Add to end, start playing first added track |
| `Ctrl+R` | Replace | Clear entire queue, add tracks, play from top |

Library browser and artist drill-down default to Append & Play. The `PickerAction` enum flows through `picker_result` → `enqueue_playlist()` → `PlayerCommand` sequence.

## TUI modes

```
Normal ──── 'e' ────► QueueEdit ──── Esc ────► Normal
  │                       │                       ▲
  │                       └── Space ──► ContextMenu ── Esc ──┤
  │                                        │                 │
  │                                        └── Enter ──► Organize ── Esc ──┤
  ├── 'p'/'a'/'r'/'/' ──► Picker ── Esc/Enter ───┤
  ├── 'l' ──────────────► LibraryBrowse ── Esc ───┤
  ├── 'i' ──────────────► TrackInfo ── Esc ────────┤
  └── 'z' ──────────────► CoverArtZoom ── Esc ─────┘
```

**Organize modal flow:** QueueEdit → select tracks → Space (context menu) → Organize → pick named pattern from config → scrollable preview of file moves → Enter to execute → paths updated in playlist, playback uninterrupted (Unix rename preserves open FDs).

Mouse works in every mode — modality is keyboard-only. Double-click a queue track to play it, click seek bar to jump, drag to reorder, scroll wheel navigates.

## How to read the code

**Start here:** `koan-core/src/player/state.rs` — this is the data model. `SharedPlayerState`, `Playlist`, `PlaylistItem`, `QueueItemId`, `LoadState`, `derive_visible_queue()`. Everything else revolves around this.

**Then:** `koan-core/src/player/mod.rs` — the command loop. See how `process_command()` handles each `PlayerCommand` variant and how `start_playback()` wires decode → ring buffer → engine.

**Audio path:** `audio/buffer.rs` has `start_decode` → `decode_queue_loop` → `decode_single` (the actual Symphonia decode loop). `audio/backend.rs` defines the `AudioBackend` trait; platform implementations live in `coreaudio_backend.rs` (macOS) and `cpal_backend.rs` (Linux).

**TUI:** `koan-tui/src/app.rs` is the state machine. Follow `handle_normal_key()` for the main mode, `handle_tick()` for the per-frame update cycle. `ui.rs` is the render pipeline.

**Database:** Start at `db/schema.rs` for the table definitions, then `db/queries/sources.rs` for how sources become tracks.

## Key design decisions

**QueueItemId (UUIDv7):** Every queue entry gets a unique, time-ordered ID at creation. Queue commands use IDs, not indices. Handles duplicate tracks, survives reordering.

**Status is derived:** `QueueEntryStatus` (Playing/Queued/Played/Downloading/Failed) is computed from cursor position + load state, not stored.

**Decode cursor ≠ UI cursor:** The decode thread peeks ahead for gapless without moving the playlist cursor. The player thread syncs them on boundary crossing. What it has queued is in the ring and cannot be taken out. The decode cursor records each step it takes: the first item after the current one that has not failed, which it queued if Ready and stopped at if still arriving, or the end of the queue. A queue edit that puts a different item first, for a step the playhead has not reached, restarts the session there. The check is against what the decoder decided, not what it would decide now, so a download landing or a file failing to open is not mistaken for an edit; and a track added after the decoder found the end follows gaplessly. `still_follows` asks again under the current play mode, so turning repeat off takes back a wrap already queued, and appending after the item a wrap left from takes back the wrap. Changing the mode counts as an edit for this check. Each step records `Lookahead::boundary`, the timeline boundary its item opens as: a step whose file fails to open leaves no boundary, so the steps the playhead has yet to reach are found by boundary rather than by position in the list, or by the item chosen, which repeat-one makes the same for every step.

**A play is a timeline boundary, not a queue item.** Repeating one track queues its item again, so two consecutive boundaries can name one `QueueItemId`. The timeline's `Playhead` carries the boundary index, history's `InFlight` records which boundary it is counting, and listening time is read with `position_in(boundary)`. `follow_playhead` starts a new play whenever the boundary changes, so each pass is its own entry in history. A session opened on the item already in flight is a seek within the same play. Anything that ends a play and opens the same item again as a new one closes the old play first: `play()` of the item playing, a repeat at the end of a session, and a renderer moving on to the next file it was handed. `DecodeFinished` carries its session's id and is dropped once that session has been replaced.

**Atomic visible queue snapshot:** One `derive_visible_queue()` call per frame, cached in `vq_cache`. All render/mouse operations see consistent state within a frame.

**Figment-layered config:** Four layers (defaults → `config.toml` → `config.local.toml` → `KOAN_*` env vars) merged by [figment](https://docs.rs/figment). Env vars use `KOAN_SECTION__FIELD` naming (double underscore splits into nested keys). `Config::load()` returns the fully merged result, and `Config::cached()` the shared `Arc`. `KOAN_CONFIG_DIR` moves the whole directory, which is how one machine runs more than one library and how tests avoid reading the configuration of whoever ran them — see `config::isolate_config_for_tests`. Reads go through a process-wide cache keyed on both files' mtimes and lengths — koan reaches config from paths that run per frame, and a merge costs two file reads — so a hand-edited config is still picked up while `persist` invalidates explicitly. **`Config::persist()`** is the only write path: it applies a mutation closure, diffs the result against the two files, and writes each changed key to the file `config::layer_of` assigns it — secrets, this machine's paths and hardware, and volatile UI state to `config.local.toml` (kept at `0o600`), everything else to `config.toml`. Comments and untouched keys survive.

**Controlling another device is a mode of the engine, not of the UI:** while the app controls another device, `koan-runtime` publishes that device's playback, playhead and queue in the slices its own would go in, and translates each `PlayerCommand` into a `LinkCommand` for it (queue entries by the ids that device reported, tracks by server id). Every page, Control Center and the media keys follow without knowing. A handoff is always carried out by the device that holds the queue, so taking music and sending it are the same command (`handOff { to }`).

**While controlling another device, a client is a thin client of it.** Everything it shows (transport, queue, play state, modes, playhead, art, the system's Now Playing) is that device's, and every control acts on that device. Nothing falls through to this device's player: a command that cannot reach the controlled device is still sent there, fails as out of reach and shows the error, and the device stays controlled until the person picks another. How it can be reached is published beside the device list (`Devices.target_reach`, from `devices::Reach`), so a client marks it out of reach before anything is pressed. What stays this device's own is what no remote can stand for: its audio session and focus, its library, and its download cache.

**A controlled device's levels come over the link, keyed by playhead position.** While another device is controlled, `VizStream` holds a `levels::View` of it and yields the remote levels in place of the local analyser's, so `PlayingLevels` and the bars have one path. Views are counted per device. The first asks the device to send (`watchLevels { on: true }`), and the last to go tells it to stop. A watch only travels over a connection that is up (`devices::send_live`: never queued, pushed or sent by HTTP). It is asked again whenever the device list moves while viewed, and when a playing target has been quiet for three seconds. The playing device's link session (account or nearby) holds a `levels::Watch` while watched. One thread waits on the analyser's frames for every watching session, reading each frame as a local subscriber would, so the analyser runs only while someone watches and music plays. Each frame goes out as `{"type":"levels","f":[ms, low, mid, high]}`, with the bands in thousandths, at the analyser's rate. The server keeps who watches whom in memory, relays frames as `levels { from, f }` without storing them or waking a sleeping device, tells the target to stop when its last watcher's link drops, and tells a target that relinks while watched to start again. On the controller, `Interp` renders about two frame intervals behind the remote playhead and interpolates between the frames either side. The playhead it renders by is the frames' own: a clock set from each frame's position as it arrives, set back by one arriving behind it and moved on a little by one ahead, so it settles with the latest arrivals. The state reports are not used for it, because a device re-reports only when its playhead strays three seconds from the last report, and a report taken while the output was still starting (a rate switch's lead-in, an audio session coming up) would put the drawing point past every frame for the rest of the track. Any move back, or a jump forward of more than a second, clears the buffer, and with nothing to draw from the bars settle to rest. A ticker bumps at the display's rate only while there is something moving, and parks otherwise.

**Track identity across sources:** a local file and a Subsonic entry for the same song are two source rows under one track. The file's tags and path win.

**Stale removal is guarded, not eager:** deleting a track takes its play history and lyrics with it, so an unmounted volume must never look like a deletion. A folder that yields zero audio files is skipped entirely; an IO error while stat-ing a path counts as "cannot tell", not "gone"; and a run that would clear more than 20% of a folder holding at least 100 tracks is refused outright. A file the scan's own walk found is present without a second stat; only the rows the walk did not find are asked of the filesystem, so a rescan of a network mount costs one walk rather than a walk and a stat per track. `koan scan --force-remove` lifts that last brake and only that one.

## Dependencies


| Dep | Why |
|---|---|
| `symphonia` | Rust-native audio decoder. Explicit codec feature list with `default-features = false` (flac, mp3, aac, vorbis, alac, pcm, adpcm, isomp4, ogg, mkv, caf, wav, aiff, opt-simd). Gapless support built in. |
| `rtrb` | Lock-free SPSC ring buffer. The only thing connecting decode → audio output. |
| `coreaudio-sys` | Raw CoreAudio bindings for AUHAL output unit (macOS only). |
| `cpal` | Cross-platform audio I/O — ALSA/PipeWire/PulseAudio backend (Linux only). |
| `rusqlite` | SQLite via `bundled` (portable, includes FTS5). |
| `lofty` | Tag reading/writing across ID3, Vorbis, MP4, APE. |
| `ratatui` + `crossterm` | TUI framework + terminal backend. |
| `nucleo` | Fuzzy matching engine (same as used by Helix editor). |
| `souvlaki` | Media key / MPRIS / Now Playing integration. |
| `reqwest` | HTTP client for Subsonic API (blocking mode, rustls TLS). |
| `rayon` | Data parallelism for library scanning and remote sync. |
| `ebur128` | EBU R128 loudness measurement for ReplayGain. |
| `biquad` | RBJ cookbook biquads for parametric EQ, run in f64. |
| `fft-convolver` | Uniformly partitioned FFT convolution with no added latency and no allocation after `init`. |
| `rubato` | FFT resampler, used only to bring a track to the rate of an impulse response. |
| `zip` | Reading Roon filter packs. Decompression only. |
| `yaml-rust2` | Reading CamillaDSP configs. |
| `parking_lot` | Faster RwLock/Mutex than std (no poisoning). |
