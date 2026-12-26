//! Driving one renderer: its transport, its volume, and hearing what it does.
//!
//! An event from the renderer is a reason to look, never a reading. Events
//! arrive late and out of order with respect to the commands koan sends, and
//! AVTransport leaves position out of them altogether, so each one is
//! answered by asking the renderer where it is (`GetTransportInfo` and
//! `GetPositionInfo`) and handing the player that answer.
//!
//! Every answer carries the command epoch it was asked under. The epoch moves
//! once a command has been acknowledged, so an answer asked before the
//! renderer had taken the last command is recognisably stale and dropped.
//!
//! A renderer that refuses a subscription, or sends no initial event after
//! one (GENA requires it), is asked once a second instead, and only while it
//! is playing.
//!
//! A renderer that turns a connection away is gone, as is one that says
//! goodbye. One that cannot be reached may only look gone: a phone just woken
//! has no network for its first seconds. It is asked again for `PATIENCE`,
//! while commands to it fail at once instead of each waiting out a timeout,
//! and is given up on after that. See `Reach`.
//!
//! macOS can also keep the app off the local network while a session is open:
//! its permission is withdrawn, or its bundle is replaced while it runs. The
//! renderer is then as it was, and no number of tries reaches it, so the
//! session is kept (`Session::kept_off`), and tried again when a command, a
//! search or a change of network gives reason to.
//!
//! The renderer reaches this device at an address too, for the music and for
//! its events, and that can change under a session: another Wi-Fi, or the
//! listener losing its port. `check` notices, subscribes again from the new
//! one and says `Event::Moved`, since the URLs handed out are dead.

use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use parking_lot::Mutex;

use super::description::{Renderer, Service};
use super::serve::{Listener, Served};
use super::soap::{self, SoapError, arg};
use super::{didl, xml};
use crate::clock::Moment;

const SUBSCRIPTION_SECONDS: u64 = 1800;
/// How long the initial event may take before the renderer is taken to send
/// none.
const INITIAL_EVENT: Duration = Duration::from_secs(3);
const POLL: Duration = Duration::from_secs(1);
/// How long a renderer that cannot be reached is tried for. Counted while this
/// device is awake, since asleep it is not trying.
const PATIENCE: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 15 });
/// Between tries: soon at first, for a network on its way back.
const RETRY_FIRST: Duration = Duration::from_millis(250);
const RETRY_MOST: Duration = Duration::from_secs(2);
/// Before a subscription that could not be renewed is asked for again.
const RESUBSCRIBE: Duration = Duration::from_secs(60);
const UNKNOWN_VOLUME: u16 = u16::MAX;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Playing,
    Paused,
    Stopped,
    /// Between states: loading, buffering, seeking.
    Transitioning,
    NoMedia,
}

impl Transport {
    fn parse(s: &str) -> Self {
        match s.trim() {
            "PLAYING" => Self::Playing,
            "PAUSED_PLAYBACK" | "PAUSED_RECORDING" => Self::Paused,
            "TRANSITIONING" => Self::Transitioning,
            "NO_MEDIA_PRESENT" => Self::NoMedia,
            _ => Self::Stopped,
        }
    }
}

/// Where the renderer is, as it answered.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub epoch: u64,
    pub transport: Transport,
    pub track_uri: String,
    pub position_ms: Option<u64>,
    pub duration_ms: Option<u64>,
    /// When the answer came back, to extrapolate the position from.
    pub at: Moment,
    /// The first answer after a gap: it could not be reached, or this device
    /// was suspended or changed network. It may not have been able to read
    /// what it was playing meanwhile.
    pub regained: bool,
}

#[derive(Debug, Clone)]
pub enum Event {
    Snapshot(Snapshot),
    Volume(u8),
    /// The renderer stopped answering, or said goodbye on the network. A
    /// reason to check `Session::is_lost`, which says which renderer.
    Gone,
    /// macOS began keeping this app off the network, or let it back. A reason
    /// to read `Session::kept_off`.
    KeptOff,
    /// The renderer reaches this device at another address: the URLs it was
    /// given are dead, and what it plays has to be given to it again.
    Moved,
}

struct Subscription {
    service: Service,
    sid: String,
    renew_at: Moment,
}

/// Whether the renderer answers, as far as this device can tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Reach {
    Answering,
    /// It could not be reached and is being tried again. Nothing is sent.
    Silent,
    /// Gone, for good: a renderer that comes back is picked again.
    Lost,
}

struct Shared {
    renderer: Renderer,
    http: reqwest::blocking::Client,
    epoch: AtomicU64,
    look: Sender<()>,
    renew: Sender<()>,
    /// It takes subscriptions and sends nothing.
    mute: AtomicBool,
    /// It has no subscription to its transport.
    unsubscribed: AtomicBool,
    playing: AtomicBool,
    /// Its volume as last read or heard, `UNKNOWN_VOLUME` until then.
    volume: Arc<AtomicU16>,
    subscriptions: Mutex<Vec<Subscription>>,
    trust: Arc<Trust>,
    /// Where the renderer is, and the listener's port: what `base` is
    /// worked out from.
    host: IpAddr,
    port: Arc<AtomicU16>,
    /// `http://ip:port`, as the renderer reaches the listener.
    base: Mutex<String>,
    /// The next answer is the first after a gap: see `Snapshot::regained`.
    gap: AtomicBool,
    /// A stop that did not reach it.
    stop_owed: AtomicBool,
    closed: AtomicBool,
    reach: AtomicU8,
    /// It cannot be reached because macOS keeps this app off the network.
    kept_off: AtomicBool,
    /// Stands in for a network that is down.
    #[cfg(test)]
    cut_off: Arc<AtomicBool>,
    /// Stands in for macOS being why.
    #[cfg(test)]
    refusing: AtomicBool,
    on_event: Arc<dyn Fn(Event) + Send + Sync>,
}

/// Which `NOTIFY`s to believe. The listener is open to the whole network,
/// so only events carrying a SID this session subscribed under are read, and
/// while a subscription is being made, before its SID is known, only as a
/// reason to look.
#[derive(Default)]
struct Trust {
    sids: Mutex<Vec<String>>,
    subscribing: AtomicBool,
}

pub struct Session {
    shared: Arc<Shared>,
    listener: Listener,
    sink: Vec<Option<String>>,
    stop: Sender<()>,
    gone: u64,
}

impl Session {
    /// Open a session with `renderer`: start the listener, read what it
    /// plays, and subscribe to its events.
    pub fn open(
        renderer: Renderer,
        on_event: impl Fn(Event) + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let host: IpAddr = renderer
            .location
            .host_str()
            .and_then(|h| h.trim_matches(['[', ']']).parse().ok())
            .ok_or_else(|| format!("{} has no address", renderer.name))?;
        let ip = super::serve::local_ip_towards(host)
            .ok_or_else(|| format!("no route to {}", renderer.name))?;

        let on_event: Arc<dyn Fn(Event) + Send + Sync> = Arc::new(on_event);
        let (look_tx, look_rx) = crossbeam_channel::bounded::<()>(1);
        let (renew_tx, renew_rx) = crossbeam_channel::bounded::<()>(1);
        let seen = Arc::new(AtomicBool::new(false));
        let trust = Arc::new(Trust::default());
        let volume = Arc::new(AtomicU16::new(UNKNOWN_VOLUME));
        let listener = {
            let look = look_tx.clone();
            let on_event = on_event.clone();
            let seen = seen.clone();
            let trust = trust.clone();
            let heard = volume.clone();
            Listener::start(Box::new(move |sid, body| {
                let known = trust.sids.lock().iter().any(|s| s == sid);
                if !known && !trust.subscribing.load(Ordering::Acquire) {
                    return;
                }
                seen.store(true, Ordering::Release);
                let change = parse_notify(&body);
                if let Some(volume) = change.volume.filter(|_| known) {
                    heard.store(u16::from(volume), Ordering::Release);
                    on_event(Event::Volume(volume));
                }
                if change.transport {
                    let _ = look.try_send(());
                }
            }))
            .map_err(|e| format!("cannot listen for {}: {e}", renderer.name))?
        };
        let base = base_url(ip, listener.port());
        {
            let renew = renew_tx.clone();
            listener.on_moved(move || {
                let _ = renew.try_send(());
            });
        }

        let http = soap::client();
        let sink = renderer
            .connection_manager
            .as_ref()
            .and_then(|cm| soap::call(&http, cm, "GetProtocolInfo", &[]).ok())
            .and_then(|args| arg(&args, "Sink").map(didl::sink_mimes))
            .unwrap_or_default();
        log::info!(
            "upnp: {} plays {}",
            renderer.name,
            if sink.is_empty() {
                "anything it is given (no protocol info)".to_string()
            } else {
                sink.iter()
                    .map(|m| m.as_deref().unwrap_or("*"))
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        );

        let shared = Arc::new(Shared {
            renderer,
            http,
            epoch: AtomicU64::new(0),
            look: look_tx,
            renew: renew_tx,
            mute: AtomicBool::new(false),
            unsubscribed: AtomicBool::new(false),
            playing: AtomicBool::new(false),
            volume: volume.clone(),
            subscriptions: Mutex::new(Vec::new()),
            trust,
            host,
            port: listener.port_now(),
            base: Mutex::new(base),
            gap: AtomicBool::new(false),
            stop_owed: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            reach: AtomicU8::new(Reach::Answering as u8),
            kept_off: AtomicBool::new(false),
            #[cfg(test)]
            cut_off: Default::default(),
            #[cfg(test)]
            refusing: AtomicBool::new(false),
            on_event: on_event.clone(),
        });

        let services: Vec<Service> = std::iter::once(shared.renderer.av_transport.clone())
            .chain(shared.renderer.rendering_control.clone())
            .collect();
        shared.trust.subscribing.store(true, Ordering::Release);
        for (i, service) in services.into_iter().enumerate() {
            match shared.subscribe(&service) {
                Ok(sub) => shared.subscriptions.lock().push(sub),
                Err(e) => {
                    log::info!("upnp: {} refused a subscription: {e}", shared.renderer.name);
                    if i == 0 {
                        shared.unsubscribed.store(true, Ordering::Release);
                    }
                }
            }
        }
        shared.trust.subscribing.store(false, Ordering::Release);

        // A renderer saying goodbye is gone, whether or not anything was
        // being sent to it.
        let gone = {
            let weak = Arc::downgrade(&shared);
            super::discovery::on_gone(&shared.renderer.udn, move || {
                if let Some(shared) = weak.upgrade() {
                    shared.lost();
                }
            })
        };

        // Kept rather than sent: nothing plays to this renderer yet, and an
        // event now would land on whatever output the player has before it.
        if let Some(v) = shared.volume() {
            volume.store(u16::from(v), Ordering::Release);
        }

        let (stop_tx, stop_rx) = crossbeam_channel::bounded::<()>(1);
        spawn_watcher(shared.clone(), look_rx, seen, on_event, stop_rx.clone());
        spawn_renewer(shared.clone(), renew_rx, stop_rx);
        {
            let mut open = OPEN.lock();
            open.retain(|s| s.strong_count() > 0);
            // What an earlier session still owes this renderer would stop
            // what this one plays.
            for earlier in open.iter().filter_map(Weak::upgrade) {
                if earlier.renderer.udn == shared.renderer.udn {
                    earlier.stop_owed.store(false, Ordering::Release);
                }
            }
            open.push(Arc::downgrade(&shared));
        }

        Ok(Self {
            shared,
            listener,
            sink,
            stop: stop_tx,
            gone,
        })
    }

    pub fn renderer(&self) -> &Renderer {
        &self.shared.renderer
    }

    /// The MIME type to serve a file with this extension as, or `None` when
    /// the renderer says it cannot play it.
    pub fn mime_for(&self, extension: &str) -> Option<&'static str> {
        didl::choose_mime(extension, &self.sink)
    }

    /// Serve `path` and return its token, its URL and its cover's URL.
    pub fn serve(
        &self,
        path: &std::path::Path,
        mime: &str,
        extension: &str,
    ) -> (String, String, String) {
        self.offer(
            Served::File {
                path: path.to_path_buf(),
                mime: mime.to_string(),
            },
            extension,
        )
    }

    /// Serve a processed stream, its cover read from `art`. Returns as
    /// `serve` does.
    pub fn serve_stream(
        &self,
        pipe: Arc<super::stream::Pipe>,
        art: &std::path::Path,
        extension: &str,
    ) -> (String, String, String) {
        self.offer(
            Served::Stream {
                pipe,
                art: art.to_path_buf(),
            },
            extension,
        )
    }

    fn offer(&self, served: Served, extension: &str) -> (String, String, String) {
        let token = self.listener.add(served);
        let base = self.shared.base.lock();
        let url = format!("{base}/t/{token}.{extension}");
        let art = format!("{base}/art/{token}");
        (token, url, art)
    }

    /// How much of what `token` names the renderer has been sent, following on
    /// from the share `from` of a file.
    pub fn sent(&self, token: &str, from: f64) -> Option<super::serve::Sent> {
        self.listener.sent(token, from)
    }

    /// Stop serving every token but these, ending their connections.
    pub fn retain(&self, tokens: &[&str]) {
        self.listener.retain(tokens);
    }

    /// Stop serving every token but these, leaving connections open on
    /// them to finish.
    pub fn revoke(&self, tokens: &[&str]) {
        self.listener.revoke(tokens);
    }

    /// The token in a URL this session handed out, at whichever address it
    /// then had: a token is random, and names one track wherever it is.
    pub fn token_of<'a>(&self, uri: &'a str) -> Option<&'a str> {
        let (_, path) = uri.strip_prefix("http://")?.split_once('/')?;
        let token = path.strip_prefix("t/")?.split('.').next()?;
        (token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit())).then_some(token)
    }

    /// It turned a connection away, said goodbye on the network, or could not
    /// be reached for `PATIENCE`: nothing more is sent to it.
    pub fn is_lost(&self) -> bool {
        self.shared.reach() == Reach::Lost
    }

    /// Whether a command would be sent: not while the renderer cannot be
    /// reached, nor once it is lost.
    pub fn answers(&self) -> bool {
        self.shared.reach() == Reach::Answering
    }

    /// It cannot be reached because macOS keeps this app off the local
    /// network, as last found.
    pub fn kept_off(&self) -> bool {
        self.shared.kept_off.load(Ordering::Acquire)
    }

    /// `kept_off`, found out now if the renderer is not answering.
    pub(crate) fn refused(&self) -> bool {
        // Without a volume to read, opening the session asked it nothing
        // that says whether it answers.
        if self.shared.renderer.rendering_control.is_none() {
            let id = [("InstanceID", "0")];
            let service = &self.shared.renderer.av_transport;
            let _ = self.shared.ask(service, "GetTransportInfo", &id);
        }
        !self.answers() && self.shared.refused()
    }

    /// This device may have missed something: ask the renderer where it is,
    /// and renew the subscriptions its events come by.
    pub fn check(&self) {
        self.shared.check();
    }

    /// Cut the renderer off, or put it back, as this device's network going
    /// and coming would.
    #[cfg(test)]
    pub(crate) fn cut_off(&self, off: bool) {
        self.shared.cut_off.store(off, Ordering::Release);
    }

    /// As `cut_off`, with macOS the one refusing.
    #[cfg(test)]
    pub(crate) fn keep_off(&self, off: bool) {
        self.let_back(!off);
        self.cut_off(off);
    }

    /// macOS allows the app again, or not, whether or not the renderer can
    /// be reached.
    #[cfg(test)]
    pub(crate) fn let_back(&self, back: bool) {
        self.shared.refusing.store(!back, Ordering::Release);
    }

    /// The switch `cut_off` works, which outlasts the session.
    #[cfg(test)]
    pub(crate) fn cut_off_switch(&self) -> Arc<AtomicBool> {
        self.shared.cut_off.clone()
    }

    /// As `check_open` does, for this session alone.
    #[cfg(test)]
    pub(crate) fn check_after_gap(&self) {
        self.shared.check_after_gap();
    }

    #[cfg(test)]
    pub(crate) fn listener(&self) -> &Listener {
        &self.listener
    }

    pub fn epoch(&self) -> u64 {
        self.shared.epoch.load(Ordering::Acquire)
    }

    /// Ask the renderer where it is, and hand the answer to the player.
    pub fn look(&self) {
        let _ = self.shared.look.try_send(());
    }

    pub fn set_uri(&self, uri: &str, metadata: &str) -> Result<(), SoapError> {
        self.shared.stop_owed.store(false, Ordering::Release);
        self.transport(
            "SetAVTransportURI",
            &[("CurrentURI", uri), ("CurrentURIMetaData", metadata)],
        )
    }

    pub fn set_next(&self, uri: &str, metadata: &str) -> Result<(), SoapError> {
        self.transport(
            "SetNextAVTransportURI",
            &[("NextURI", uri), ("NextURIMetaData", metadata)],
        )
    }

    pub fn play(&self) -> Result<(), SoapError> {
        self.shared.playing.store(true, Ordering::Release);
        self.transport("Play", &[("Speed", "1")])
    }

    pub fn pause(&self) -> Result<(), SoapError> {
        self.shared.playing.store(false, Ordering::Release);
        self.transport("Pause", &[])
    }

    /// Stop. If the renderer cannot be reached it is stopped once it can be,
    /// even with this session closed by then: it may have minutes buffered.
    pub fn stop(&self) -> Result<(), SoapError> {
        self.shared.playing.store(false, Ordering::Release);
        // Owed before it is tried, so an answer in between finds it.
        self.shared.stop_owed.store(true, Ordering::Release);
        let result = self.transport("Stop", &[]);
        if !matches!(result, Err(SoapError::Unreachable(_))) || self.is_lost() {
            self.shared.stop_owed.store(false, Ordering::Release);
        }
        result
    }

    pub fn seek(&self, position_ms: u64) -> Result<(), SoapError> {
        self.transport(
            "Seek",
            &[
                ("Unit", "REL_TIME"),
                ("Target", &soap::format_time(position_ms)),
            ],
        )
    }

    /// Its volume, 0–100, as last read or heard; `None` when it has no
    /// volume control or has not said.
    pub fn volume(&self) -> Option<u8> {
        match self.shared.volume.load(Ordering::Acquire) {
            UNKNOWN_VOLUME => None,
            v => Some(v as u8),
        }
    }

    pub fn set_volume(&self, volume: u8) -> Result<(), SoapError> {
        let Some(rc) = &self.shared.renderer.rendering_control else {
            return Ok(());
        };
        self.reachable()?;
        let volume = volume.min(100);
        self.shared
            .volume
            .store(u16::from(volume), Ordering::Release);
        let args = [
            ("InstanceID", "0"),
            ("Channel", "Master"),
            ("DesiredVolume", &volume.to_string()),
        ];
        self.shared.ask(rc, "SetVolume", &args).map(|_| ())
    }

    /// An error once the renderer has failed to answer at all. Nothing more is
    /// sent until it does: each attempt would hold the player for a timeout,
    /// and a skip is three of them.
    fn reachable(&self) -> Result<(), SoapError> {
        if self.answers() {
            return Ok(());
        }
        // A session macOS keeps off tries again only when there is reason to.
        if self.kept_off() {
            self.look();
        }
        Err(SoapError::Unreachable(format!(
            "{} is not answering",
            self.shared.renderer.name
        )))
    }

    /// Run an AVTransport action, and move the epoch once the renderer has
    /// taken it.
    fn transport(&self, action: &str, args: &[(&str, &str)]) -> Result<(), SoapError> {
        self.reachable()?;
        let mut full = vec![("InstanceID", "0")];
        full.extend_from_slice(args);
        let service = &self.shared.renderer.av_transport;
        let result = self.shared.ask(service, action, &full);
        self.shared.epoch.fetch_add(1, Ordering::AcqRel);
        if let Err(e) = &result {
            log::warn!("upnp: {}: {e}", self.shared.renderer.name);
        }
        result.map(|_| ())
    }
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("renderer", &self.shared.renderer.name)
            .field("base", &*self.shared.base.lock())
            .finish()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::Release);
        let _ = self.stop.try_send(());
        super::discovery::forget_gone(self.gone);
        // Unsubscribe off this thread: the renderer may be gone, and whoever
        // closed the session is not waiting on its answer.
        let shared = self.shared.clone();
        let _ = thread::Builder::new()
            .name("koan-upnp-close".into())
            .spawn(move || {
                for sub in shared.subscriptions.lock().drain(..) {
                    let _ = shared
                        .http
                        .request(method("UNSUBSCRIBE"), sub.service.events.clone())
                        .header("SID", &sub.sid)
                        .send();
                }
            });
    }
}

fn method(name: &str) -> reqwest::Method {
    reqwest::Method::from_bytes(name.as_bytes()).expect("valid method")
}

/// The sessions open, for `check_open`.
static OPEN: Mutex<Vec<Weak<Shared>>> = Mutex::new(Vec::new());

/// `Session::check` for every session open: the app was suspended, or this
/// device moved to another network, and what a renderer sent meanwhile may not
/// have arrived.
pub fn check_open() {
    let open: Vec<_> = OPEN.lock().iter().filter_map(Weak::upgrade).collect();
    for shared in open {
        shared.check_after_gap();
    }
}

/// `http://ip:port`, as a renderer reaches the listener.
fn base_url(ip: IpAddr, port: u16) -> String {
    match ip {
        IpAddr::V6(v6) => format!("http://[{v6}]:{port}"),
        IpAddr::V4(v4) => format!("http://{v4}:{port}"),
    }
}

impl Shared {
    fn reach(&self) -> Reach {
        match self.reach.load(Ordering::Acquire) {
            0 => Reach::Answering,
            1 => Reach::Silent,
            _ => Reach::Lost,
        }
    }

    /// Move from one reach to another; `false` if it was not `from`.
    fn move_reach(&self, from: Reach, to: Reach) -> bool {
        self.reach
            .compare_exchange(from as u8, to as u8, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    /// Say once that the renderer is gone.
    fn lost(&self) {
        let before = self.reach.swap(Reach::Lost as u8, Ordering::AcqRel);
        if before != Reach::Lost as u8 && !self.closed.load(Ordering::Acquire) {
            log::info!("upnp: {} is gone", self.renderer.name);
            (self.on_event)(Event::Gone);
        }
    }

    /// The renderer could not be reached: have the watcher try it again.
    fn unanswered(&self) {
        if self.move_reach(Reach::Answering, Reach::Silent) {
            log::info!(
                "upnp: {} cannot be reached; trying it for {}s",
                self.renderer.name,
                PATIENCE.as_secs()
            );
            let _ = self.look.try_send(());
        }
    }

    fn check(&self) {
        // The renewer looks once it is done, but not at a renderer that does
        // not answer it.
        let _ = self.renew.try_send(());
        if self.kept_off.load(Ordering::Acquire) {
            let _ = self.look.try_send(());
        }
    }

    /// Whether macOS is what keeps the renderer out of reach, asked now; as
    /// last found where there is no telling, as with no network.
    fn refused(&self) -> bool {
        #[cfg(test)]
        return self.refusing.load(Ordering::Acquire);
        #[cfg(not(test))]
        super::discovery::refused_now().unwrap_or_else(|| self.kept_off.load(Ordering::Acquire))
    }

    fn set_kept_off(&self, off: bool) {
        if self.kept_off.swap(off, Ordering::AcqRel) != off && !self.closed.load(Ordering::Acquire)
        {
            if off {
                log::warn!(
                    "upnp: macOS keeps this app off the local network; {} stays the output",
                    self.renderer.name
                );
            }
            (self.on_event)(Event::KeptOff);
        }
    }

    fn check_after_gap(&self) {
        self.gap.store(true, Ordering::Release);
        self.check();
    }

    /// Take the address the renderer now reaches this device at. `true` if it
    /// is another one than before.
    fn readdress(&self) -> bool {
        let Some(ip) = super::serve::local_ip_towards(self.host) else {
            return false;
        };
        let now = base_url(ip, self.port.load(Ordering::Acquire));
        let mut base = self.base.lock();
        if *base == now {
            return false;
        }
        log::info!(
            "upnp: {} is served from {now}, not {base}",
            self.renderer.name
        );
        *base = now;
        true
    }

    fn polling(&self) -> bool {
        self.mute.load(Ordering::Acquire) || self.unsubscribed.load(Ordering::Acquire)
    }

    /// Run an action, and note what a failure to connect says about the
    /// renderer.
    fn ask(
        &self,
        service: &Service,
        action: &str,
        args: &[(&str, &str)],
    ) -> Result<Vec<(String, String)>, SoapError> {
        #[cfg(test)]
        if self.cut_off.load(Ordering::Acquire) {
            self.unanswered();
            return Err(SoapError::Unreachable("cut off".into()));
        }
        let result = soap::call(&self.http, service, action, args);
        match &result {
            Err(SoapError::Refused(_)) => self.lost(),
            Err(SoapError::Unreachable(_)) => self.unanswered(),
            _ => {}
        }
        result
    }

    /// Ask a renderer that could not be reached where it is until it answers,
    /// and say what it answered; `None` once it is given up on or the session
    /// is over. A stop it is owed is sent first, and outlasts the session.
    /// With macOS the one refusing it is not given up on: after `PATIENCE` it
    /// is tried once for each `look`, and for `PATIENCE` again once macOS lets
    /// the app back.
    fn win_back(&self, look: &Receiver<()>, stop: &Receiver<()>) -> Option<Snapshot> {
        self.set_kept_off(self.refused());
        let mut since = Instant::now();
        let mut gap = RETRY_FIRST;
        self.gap.store(true, Ordering::Release);
        loop {
            let answer = self.snapshot();
            // Before any other command is let through, which it would undo.
            if answer.is_ok() && self.stop_owed.swap(false, Ordering::AcqRel) {
                let id = [("InstanceID", "0")];
                let _ = self.ask(&self.renderer.av_transport, "Stop", &id);
                self.epoch.fetch_add(1, Ordering::AcqRel);
            }
            match answer {
                Ok(snapshot)
                    if self.move_reach(Reach::Silent, Reach::Answering)
                        || self.reach() == Reach::Answering =>
                {
                    log::info!("upnp: {} answers again", self.renderer.name);
                    self.set_kept_off(false);
                    super::discovery::set_blocked(false);
                    // Its events went nowhere meanwhile, and it may have
                    // dropped the subscriptions for it.
                    let _ = self.renew.try_send(());
                    return Some(snapshot);
                }
                _ if self.reach() == Reach::Lost => return None,
                _ => {}
            }
            if since.elapsed() >= PATIENCE {
                let was = self.kept_off.load(Ordering::Acquire);
                let closed = self.closed.load(Ordering::Acquire);
                let refused = !closed && self.refused();
                self.set_kept_off(refused);
                if refused {
                    crossbeam_channel::select! {
                        recv(look) -> _ => {}
                        recv(stop) -> _ => {}
                    }
                    continue;
                }
                if closed || !was {
                    self.lost();
                    return None;
                }
                since = Instant::now();
                gap = RETRY_FIRST;
            }
            if self.closed.load(Ordering::Acquire) {
                if !self.stop_owed.load(Ordering::Acquire) {
                    return None;
                }
                thread::sleep(gap);
            } else if stop.recv_timeout(gap) != Err(RecvTimeoutError::Timeout) {
                continue;
            }
            gap = (gap * 2).min(RETRY_MOST);
        }
    }

    fn subscribe(&self, service: &Service) -> Result<Subscription, String> {
        let response = self
            .http
            .request(method("SUBSCRIBE"), service.events.clone())
            .header("CALLBACK", format!("<{}/events/>", self.base.lock()))
            .header("NT", "upnp:event")
            .header("TIMEOUT", format!("Second-{SUBSCRIPTION_SECONDS}"))
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(|e| e.to_string())?;
        let sub = subscription(service, &response)?;
        self.trust.sids.lock().push(sub.sid.clone());
        Ok(sub)
    }

    fn renew(&self, sub: &Subscription) -> Result<Subscription, String> {
        let response = self
            .http
            .request(method("SUBSCRIBE"), sub.service.events.clone())
            .header("SID", &sub.sid)
            .header("TIMEOUT", format!("Second-{SUBSCRIPTION_SECONDS}"))
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(|e| e.to_string())?;
        let renewed = subscription(&sub.service, &response)?;
        // A renewal usually keeps its SID; one that does not ends the old.
        let mut sids = self.trust.sids.lock();
        sids.retain(|s| *s != sub.sid);
        sids.push(renewed.sid.clone());
        drop(sids);
        Ok(renewed)
    }

    fn snapshot(&self) -> Result<Snapshot, SoapError> {
        let epoch = self.epoch.load(Ordering::Acquire);
        let id = [("InstanceID", "0")];
        let service = &self.renderer.av_transport;
        let info = self.ask(service, "GetTransportInfo", &id)?;
        let position = self.ask(service, "GetPositionInfo", &id)?;
        Ok(Snapshot {
            epoch,
            transport: Transport::parse(arg(&info, "CurrentTransportState").unwrap_or_default()),
            track_uri: arg(&position, "TrackURI").unwrap_or_default().to_string(),
            position_ms: arg(&position, "RelTime").and_then(soap::parse_time),
            duration_ms: arg(&position, "TrackDuration")
                .and_then(soap::parse_time)
                .filter(|d| *d > 0),
            at: Moment::now(),
            regained: self.gap.swap(false, Ordering::AcqRel),
        })
    }

    fn volume(&self) -> Option<u8> {
        let rc = self.renderer.rendering_control.as_ref()?;
        let channel = [("InstanceID", "0"), ("Channel", "Master")];
        let args = self.ask(rc, "GetVolume", &channel).ok()?;
        arg(&args, "CurrentVolume")?
            .parse::<u32>()
            .ok()
            .map(|v| v.min(100) as u8)
    }
}

fn subscription(
    service: &Service,
    response: &reqwest::blocking::Response,
) -> Result<Subscription, String> {
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    };
    let sid = header("SID").ok_or("no SID in the reply")?;
    let seconds = header("TIMEOUT")
        .and_then(|t| {
            t.trim()
                .strip_prefix("Second-")
                .and_then(|s| s.parse().ok())
        })
        .unwrap_or(SUBSCRIPTION_SECONDS)
        .max(30);
    Ok(Subscription {
        service: service.clone(),
        sid,
        // Renewed at half its lifetime, so one failed attempt leaves time
        // for another.
        renew_at: Moment::now() + Duration::from_secs(seconds / 2),
    })
}

fn spawn_watcher(
    shared: Arc<Shared>,
    look: Receiver<()>,
    seen: Arc<AtomicBool>,
    on_event: Arc<dyn Fn(Event) + Send + Sync>,
    stop: Receiver<()>,
) {
    let spawned = thread::Builder::new()
        .name("koan-upnp-watch".into())
        .spawn(move || {
            let started = Instant::now();
            loop {
                let polling = shared.polling();
                let wait = if polling {
                    shared.playing.load(Ordering::Acquire).then_some(POLL)
                } else if !seen.load(Ordering::Acquire) {
                    Some(INITIAL_EVENT.saturating_sub(started.elapsed()))
                } else {
                    None
                };
                let woke = crossbeam_channel::select! {
                    recv(look) -> r => r.is_ok(),
                    recv(stop) -> _ => false,
                    default(wait.unwrap_or(Duration::from_secs(3600))) => wait.is_some(),
                };
                if shared.closed.load(Ordering::Acquire) {
                    if shared.stop_owed.load(Ordering::Acquire) {
                        shared.win_back(&look, &stop);
                    }
                    return;
                }
                if !woke {
                    continue;
                }
                if !polling && !seen.load(Ordering::Acquire) && started.elapsed() >= INITIAL_EVENT {
                    log::info!(
                        "upnp: {} sent no events; asking it once a second while playing",
                        shared.renderer.name
                    );
                    shared.mute.store(true, Ordering::Release);
                }
                match shared.reach() {
                    Reach::Answering => {}
                    Reach::Lost => continue,
                    Reach::Silent => {
                        if let Some(snapshot) = shared.win_back(&look, &stop) {
                            on_event(Event::Snapshot(snapshot));
                        }
                        if shared.closed.load(Ordering::Acquire) {
                            return;
                        }
                        continue;
                    }
                }
                match shared.snapshot() {
                    Ok(snapshot) => on_event(Event::Snapshot(snapshot)),
                    Err(e) => log::debug!("upnp: {}: {e}", shared.renderer.name),
                }
            }
        });
    if let Err(e) = spawned {
        log::warn!("upnp: could not start the watcher: {e}");
    }
}

/// Renews each subscription at half its life, and all of them when told to on
/// `renew`.
fn spawn_renewer(shared: Arc<Shared>, renew: Receiver<()>, stop: Receiver<()>) {
    let spawned = thread::Builder::new()
        .name("koan-upnp-renew".into())
        .spawn(move || {
            loop {
                let next = shared.subscriptions.lock().iter().map(|s| s.renew_at).min();
                let wait = next
                    .map(|at| at.since(Moment::now()))
                    .unwrap_or(Duration::from_secs(3600));
                let all = crossbeam_channel::select! {
                    recv(renew) -> _ => true,
                    recv(stop) -> _ => return,
                    default(wait) => false,
                };
                if shared.closed.load(Ordering::Acquire) {
                    return;
                }
                let mut moved = false;
                if all {
                    // An address is only worth taking on a network the
                    // renderer is on, so it is asked for something first. One
                    // that does not answer is being tried by the watcher,
                    // which has this done once it does.
                    let id = [("InstanceID", "0")];
                    let _ = shared.ask(&shared.renderer.av_transport, "GetTransportInfo", &id);
                    if shared.reach() != Reach::Answering {
                        continue;
                    }
                    moved = shared.readdress();
                    if moved {
                        (shared.on_event)(Event::Moved);
                    }
                }
                let now = Moment::now();
                let due: Vec<Subscription> = {
                    let mut subs = shared.subscriptions.lock();
                    let (due, keep) = subs.drain(..).partition(|s| all || s.renew_at <= now);
                    *subs = keep;
                    due
                };
                for sub in due {
                    // A renderer that rebooted has forgotten the SID, and one
                    // told of another address sends to it only what is
                    // subscribed from there.
                    let renewed = if moved {
                        shared.subscribe(&sub.service)
                    } else {
                        shared
                            .renew(&sub)
                            .or_else(|_| shared.subscribe(&sub.service))
                    };
                    let transport = sub.service == shared.renderer.av_transport;
                    let kept = match renewed {
                        Ok(s) => {
                            if transport {
                                shared.unsubscribed.store(false, Ordering::Release);
                            }
                            s
                        }
                        Err(e) => {
                            log::info!("upnp: no events from {}: {e}", shared.renderer.name);
                            if transport {
                                shared.unsubscribed.store(true, Ordering::Release);
                                let _ = shared.look.try_send(());
                            }
                            Subscription {
                                renew_at: Moment::now() + RESUBSCRIBE,
                                ..sub
                            }
                        }
                    };
                    shared.subscriptions.lock().push(kept);
                }
                if all {
                    // What happened before the renewals went through, which a
                    // renewed subscription does not repeat.
                    let _ = shared.look.try_send(());
                    if let Some(volume) = shared.volume()
                        && shared.volume.swap(u16::from(volume), Ordering::AcqRel)
                            != u16::from(volume)
                    {
                        (shared.on_event)(Event::Volume(volume));
                    }
                }
            }
        });
    if let Err(e) = spawned {
        log::warn!("upnp: could not start subscription renewal: {e}");
    }
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct Change {
    /// Something about the transport moved: the state or the track.
    pub transport: bool,
    pub volume: Option<u8>,
}

/// Read a GENA `NOTIFY` body: a property set whose `LastChange` holds an
/// escaped `<Event>` document.
pub(crate) fn parse_notify(body: &str) -> Change {
    let mut change = Change::default();
    let Ok(set) = xml::parse(body) else {
        return change;
    };
    for property in set.children_named("property") {
        let Some(last) = property.child("LastChange") else {
            continue;
        };
        let Ok(event) = xml::parse(last.text.trim()) else {
            continue;
        };
        for instance in event.children_named("InstanceID") {
            for var in &instance.children {
                match var.name.as_str() {
                    "TransportState" | "CurrentTrackURI" | "AVTransportURI" => {
                        change.transport = true;
                    }
                    "Volume" if var.attr("channel").is_none_or(|c| c == "Master") => {
                        change.volume = var
                            .attr("val")
                            .and_then(|v| v.parse::<u32>().ok())
                            .map(|v| v.min(100) as u8);
                    }
                    _ => {}
                }
            }
        }
    }
    change
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wrap(event: &str) -> String {
        format!(
            "<?xml version=\"1.0\"?><e:propertyset xmlns:e=\"urn:schemas-upnp-org:event-1-0\"><e:property><LastChange>{}</LastChange></e:property></e:propertyset>",
            xml::escape(event)
        )
    }

    #[test]
    fn a_transport_change_asks_for_a_look() {
        let change = parse_notify(&wrap(include_str!("fixtures/lastchange-avt.xml")));
        assert_eq!(
            change,
            Change {
                transport: true,
                volume: None
            }
        );
    }

    #[test]
    fn a_volume_change_carries_the_master_volume() {
        let change = parse_notify(&wrap(include_str!("fixtures/lastchange-rc.xml")));
        assert_eq!(
            change,
            Change {
                transport: false,
                volume: Some(37)
            }
        );
    }

    #[test]
    fn garbage_is_no_change() {
        assert_eq!(parse_notify("not xml <"), Change::default());
    }

    #[test]
    fn transport_states_parse() {
        assert_eq!(Transport::parse("PLAYING"), Transport::Playing);
        assert_eq!(Transport::parse("PAUSED_PLAYBACK"), Transport::Paused);
        assert_eq!(Transport::parse("STOPPED"), Transport::Stopped);
        assert_eq!(Transport::parse("NO_MEDIA_PRESENT"), Transport::NoMedia);
    }
}
