//! Finding renderers: SSDP search, then the network's own announcements.
//!
//! A search when something first asks, and again whenever a picker opens: an
//! `M-SEARCH` out of every network this device is on, and a request straight
//! to each renderer already known, at its last address. Multicast is lossy
//! over Wi-Fi, and some access points stop forwarding it, so a renderer found
//! once is not left to depend on it. The addresses are kept in
//! `renderers.json`, so the first search after a launch asks them too.
//!
//! After that the list follows `ssdp:alive` and `ssdp:byebye` as renderers
//! send them. A renderer is listed until its `max-age` runs out with nothing
//! heard from it, an answer to anything asked here counting as much as an
//! announcement, and for as long as a session with it is open. Nothing here
//! runs on a timer, but for a search's repeats and the window after one on a
//! platform that keeps multicast out unless asked (`Network`). Answers to a
//! search are unicast and arrive regardless; there, announcements are heard
//! only in that window, and the next search catches what was missed.

use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::thread;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use url::Url;

use super::description::{self, Renderer};

const GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 250);
const PORT: u16 = 1900;
const SEARCH_TARGET: &str = "urn:schemas-upnp-org:device:MediaRenderer:1";

/// What an announcement without a `max-age` is assumed to last.
const DEFAULT_MAX_AGE: Duration = Duration::from_secs(1800);

struct Known {
    renderer: Renderer,
    /// How long it is taken to be there after it was last heard from.
    max_age: Duration,
    expires: Instant,
    /// Playing or paused when last asked, whoever is driving it.
    busy: bool,
}

impl Known {
    /// Heard from: here for another `max_age`. Whether it had lapsed, and so
    /// is back in the list.
    fn renew(&mut self, now: Instant) -> bool {
        let lapsed = self.expires <= now;
        self.expires = now + self.max_age;
        lapsed
    }
}

#[derive(Default)]
struct Store {
    renderers: HashMap<String, Known>,
    /// Descriptions being fetched, by device and address: one asked where it
    /// was last is still found where it says it is now.
    describing: HashSet<(String, Url)>,
    /// Descriptions not to fetch again yet, by device. Announcements
    /// repeat, and each would otherwise fetch again.
    unwanted: HashMap<String, Unwanted>,
}

/// A description that could not be read, or that was not a renderer's.
struct Unwanted {
    location: Url,
    until: Instant,
    /// The wait after the next failure; `None` for a device that is not a
    /// renderer, which a search does not ask again.
    next_wait: Option<Duration>,
}

/// Waits after a description cannot be read: doubling from the first to the
/// last, as a renderer still starting answers soon.
const FIRST_RETRY: Duration = Duration::from_secs(5);
const LAST_RETRY: Duration = Duration::from_secs(60);
/// How long a device that is not a renderer goes undescribed at one location.
const NOT_A_RENDERER: Duration = Duration::from_secs(30 * 60);
/// How long a renderer that has stopped announcing itself stays findable by
/// its udn: a list drawn before it expired can still connect to it.
const FORGET_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

impl Store {
    /// Whether an announcement from `udn` at `location` should be described:
    /// not while a wait set for it there runs. A lapsed wait is kept a while,
    /// so the next failure there waits twice as long.
    fn wants_description(&mut self, udn: &str, location: &Url, now: Instant) -> bool {
        self.unwanted.retain(|_, u| match u.next_wait {
            Some(_) => now < u.until + LAST_RETRY * 2,
            None => now < u.until,
        });
        !self
            .unwanted
            .get(udn)
            .is_some_and(|u| u.location == *location && now < u.until)
    }

    /// Whether the list as of the search at `searched` still holds. Renderers
    /// announce themselves and their departures while the listener runs, so
    /// it does until one of them has outlived its `max-age`, or nothing has
    /// been searched for in `DEFAULT_MAX_AGE`. One gone without saying
    /// goodbye is searched for once after it expires, not at every return.
    fn stands(&self, searched: Instant, listening: bool, now: Instant) -> bool {
        listening
            && now.saturating_duration_since(searched) < DEFAULT_MAX_AGE
            && self
                .renderers
                .values()
                .all(|k| k.expires > now || searched > k.expires)
    }

    /// A description at `location` could not be read: wait before the next
    /// try, twice as long as the last wait there, up to `LAST_RETRY`.
    fn describe_failed(&mut self, udn: &str, location: &Url, now: Instant) {
        let wait = self
            .unwanted
            .get(udn)
            .filter(|u| u.location == *location)
            .and_then(|u| u.next_wait)
            .unwrap_or(FIRST_RETRY);
        self.unwanted.insert(
            udn.to_owned(),
            Unwanted {
                location: location.clone(),
                until: now + wait,
                next_wait: Some((wait * 2).min(LAST_RETRY)),
            },
        );
    }
}

static STORE: Mutex<Option<Store>> = Mutex::new(None);
/// The socket searches leave from and are answered on, while its reader runs.
static SEARCH: Mutex<Option<UdpSocket>> = Mutex::new(None);
/// The last search could not reach the local network: on macOS, Local
/// Network privacy refuses it, which a socket hears as "no route to host".
static BLOCKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the last search was refused the local network, as macOS does for
/// an app not allowed it, and for one whose bundle was replaced while it runs:
/// no renderer can be found or controlled until that changes.
pub fn local_network_blocked() -> bool {
    BLOCKED.load(std::sync::atomic::Ordering::Relaxed)
}

/// Allowed again, the sessions kept through the refusal are tried.
pub(crate) fn set_blocked(blocked: bool) {
    if BLOCKED.swap(blocked, std::sync::atomic::Ordering::Relaxed) == blocked {
        return;
    }
    crate::signal::engine_changed().bump();
    if !blocked {
        super::session::check_open();
    }
}

/// What a search says of macOS: `None` when it could not be sent for any
/// other reason, such as no network, which says nothing either way.
fn heed(sent: Sent) -> Option<bool> {
    let refused = match sent {
        Sent::Yes => false,
        Sent::Refused => true,
        Sent::No => return None,
    };
    set_blocked(refused);
    Some(refused)
}

/// Whether macOS keeps this app off the local network, found by sending a
/// search now. A connection to a renderer that is switched off can fail with
/// the same error as one macOS refuses; multicast fails so only when refused.
/// `None` when there is no telling.
#[cfg(not(test))]
pub(crate) fn refused_now() -> Option<bool> {
    if !cfg!(target_os = "macos") {
        return Some(false);
    }
    let network = NETWORK.lock().clone();
    heed(send_search(&interfaces(network.as_deref())))
}

/// When `search` last ran.
static SEARCHED: Mutex<Option<Instant>> = Mutex::new(None);

/// How long after a search multicast is let in where the platform keeps it
/// out: the `MX` renderers spread their answers over, and as long again, so
/// a renderer starting up alongside them is heard announcing itself.
const SEARCH_WINDOW: Duration = Duration::from_secs(5);

/// Where the platform decides what reaches the sockets. Android drops
/// multicast unless the app holds a lock for it, and a phone with mobile data
/// may send a search out of the wrong interface and join the group on it.
pub trait Network: Send + Sync {
    /// The Wi-Fi interface's IPv4 address, to send searches and join the group
    /// on; `None` leaves it to the routing table.
    fn wifi_address(&self) -> Option<Ipv4Addr>;
    /// Let multicast announcements in, or stop letting them in.
    fn hold_multicast(&self, on: bool);
}

static NETWORK: Mutex<Option<std::sync::Arc<dyn Network>>> = Mutex::new(None);
/// Moves with each search, so only the latest one's window lets go.
static WINDOW: Mutex<u64> = Mutex::new(0);
/// The announcement listener, while its reader runs, and the interfaces it
/// joined the group on.
static NOTIFY: Mutex<Option<(UdpSocket, Vec<Ipv4Addr>)>> = Mutex::new(None);

/// Install the platform's network host.
pub fn set_network(network: std::sync::Arc<dyn Network>) {
    *NETWORK.lock() = Some(network);
}

/// Let multicast in for one search's window, from now.
fn open_window(network: &std::sync::Arc<dyn Network>) {
    open_window_for(network, SEARCH_WINDOW);
}

fn open_window_for(network: &std::sync::Arc<dyn Network>, length: Duration) {
    let window = {
        let mut latest = WINDOW.lock();
        *latest += 1;
        network.hold_multicast(true);
        *latest
    };
    let network = network.clone();
    let closing = thread::Builder::new()
        .name("koan-ssdp-window".into())
        .spawn(move || {
            thread::sleep(length);
            log::info!(
                "upnp: {} renderers known {}s after a search",
                renderers().len(),
                length.as_secs()
            );
            let latest = WINDOW.lock();
            if *latest == window {
                network.hold_multicast(false);
            }
        });
    if closing.is_err() {
        // Held until the next search's window closes, rather than dropped
        // before this one's answers arrive.
        log::warn!("upnp: could not time the multicast window");
    }
}

fn with<R>(f: impl FnOnce(&mut Store) -> R) -> R {
    f(STORE.lock().get_or_insert_with(Store::default))
}

/// The renderers on the network, by name. One with a session open is there
/// whatever its announcements say, until the session loses it.
pub fn renderers() -> Vec<Renderer> {
    let now = Instant::now();
    let open = with_sessions();
    let mut list: Vec<Renderer> = with(|s| {
        s.renderers
            .iter()
            .filter(|(udn, k)| k.expires > now || open.contains(*udn))
            .map(|(_, k)| k)
            .map(|k| k.renderer.clone())
            .collect()
    });
    list.sort_by_key(|r| r.name.to_lowercase());
    list
}

/// The renderers a session is open with.
fn with_sessions() -> HashSet<String> {
    GONE.lock().iter().map(|(_, udn, _)| udn.clone()).collect()
}

/// Whether the renderer was playing or paused when last asked: picking one
/// that is takes it over from whatever is driving it. Never while macOS keeps
/// this app off the network: the last answer is then from before that, and may
/// be about kōan's own playback.
pub fn busy(udn: &str) -> bool {
    !local_network_blocked() && with(|s| s.renderers.get(udn).is_some_and(|k| k.busy))
}

/// Whether `renderer` is playing or paused for something, asked now. `None`
/// when it does not answer.
pub fn in_use(renderer: &Renderer) -> Option<bool> {
    let args = super::soap::call(
        &super::soap::client(),
        &renderer.av_transport,
        "GetTransportInfo",
        &[("InstanceID", "0")],
    )
    .ok()?;
    Some(matches!(
        super::soap::arg(&args, "CurrentTransportState"),
        Some("PLAYING" | "PAUSED_PLAYBACK" | "TRANSITIONING")
    ))
}

/// The URI `renderer` is on, asked now. `None` when it does not answer.
pub fn playing_uri(renderer: &Renderer) -> Option<String> {
    let args = super::soap::call(
        &super::soap::client(),
        &renderer.av_transport,
        "GetPositionInfo",
        &[("InstanceID", "0")],
    )
    .ok()?;
    super::soap::arg(&args, "TrackURI").map(str::to_string)
}

/// Ask each renderer known, straight to its address: one listed, whether it
/// is in use, and one that is not, for its description again. Whatever
/// answers is there. Each has a thread of its own, as one switched off keeps
/// its asker waiting.
fn ask_known() {
    let listed = renderers();
    let mut lapsed: Vec<Remembered> = with(|s| {
        s.renderers
            .values()
            .map(|k| Remembered::of(&k.renderer))
            .collect()
    });
    // An address from this run is newer than the one kept.
    for kept in remembered_at(&remembered_path()) {
        if !lapsed.iter().any(|l| l.udn == kept.udn) {
            lapsed.push(kept);
        }
    }
    lapsed.retain(|l| !listed.iter().any(|r| r.udn == l.udn));
    for renderer in listed {
        let _ = thread::Builder::new()
            .name("koan-upnp-status".into())
            .spawn(move || ask_busy(&renderer));
    }
    for Remembered { udn, location } in lapsed {
        if with(|s| s.describing.insert((udn.clone(), location.clone()))) {
            describe(udn, location, DEFAULT_MAX_AGE);
        }
    }
}

/// Ask `renderer` whether it is in use. An answer renews it.
fn ask_busy(renderer: &Renderer) {
    let Some(busy) = in_use(renderer) else {
        return;
    };
    let changed = with(|s| {
        s.renderers.get_mut(&renderer.udn).is_some_and(|k| {
            let back = k.renew(Instant::now());
            std::mem::replace(&mut k.busy, busy) != busy || back
        })
    });
    if changed {
        crate::signal::engine_changed().bump();
    }
}

/// A renderer found before, and where: what is kept between runs.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct Remembered {
    udn: String,
    location: Url,
}

impl Remembered {
    fn of(renderer: &Renderer) -> Self {
        Self {
            udn: renderer.udn.clone(),
            location: renderer.location.clone(),
        }
    }
}

/// How many renderers are kept between runs, the last found first. Each one
/// away is a request that waits out its connection at every search.
const REMEMBERED: usize = 8;

fn remembered_path() -> std::path::PathBuf {
    crate::config::config_dir().join("renderers.json")
}

fn remembered_at(path: &std::path::Path) -> Vec<Remembered> {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Keep where `renderer` was found for the next run.
fn keep(renderer: &Renderer) {
    keep_at(&remembered_path(), Remembered::of(renderer));
}

fn keep_at(path: &std::path::Path, found: Remembered) {
    /// The file is read, changed and written whole.
    static KEEPING: Mutex<()> = Mutex::new(());
    let _one = KEEPING.lock();
    let mut kept = remembered_at(path);
    if kept.first() == Some(&found) {
        return;
    }
    kept.retain(|r| r.udn != found.udn);
    kept.insert(0, found);
    kept.truncate(REMEMBERED);
    let Ok(json) = serde_json::to_vec_pretty(&kept) else {
        return;
    };
    if let Err(e) = crate::config::write_private(path, &json) {
        log::warn!("upnp: could not keep where renderers were found: {e}");
    }
}

pub fn find(udn: &str) -> Option<Renderer> {
    with(|s| s.renderers.get(udn).map(|k| k.renderer.clone()))
}

/// Add or refresh a renderer, as if it had announced itself.
pub fn remember(renderer: Renderer, max_age: Duration) {
    let udn = renderer.udn.clone();
    let changed = with(|s| {
        let now = Instant::now();
        let changed = s
            .renderers
            .get(&udn)
            .is_none_or(|k| k.renderer != renderer || k.expires <= now);
        let busy = s.renderers.get(&udn).is_some_and(|k| k.busy);
        s.unwanted.remove(&udn);
        s.renderers.insert(
            udn,
            Known {
                renderer,
                max_age,
                expires: now + max_age,
                busy,
            },
        );
        changed
    });
    if changed {
        crate::signal::engine_changed().bump();
    }
}

type GoneHook = (u64, String, Box<dyn Fn() + Send>);

/// One for each session open: `renderers` lists those they are with.
static GONE: Mutex<Vec<GoneHook>> = Mutex::new(Vec::new());
static GONE_NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Run `f` when the renderer `udn` says goodbye. Returns a handle for
/// `forget_gone`.
pub(crate) fn on_gone(udn: &str, f: impl Fn() + Send + 'static) -> u64 {
    let id = GONE_NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    GONE.lock().push((id, udn.to_string(), Box::new(f)));
    id
}

pub(crate) fn forget_gone(id: u64) {
    GONE.lock().retain(|(i, ..)| *i != id);
}

pub(crate) fn forget(udn: &str) {
    if with(|s| s.renderers.remove(udn).is_some()) {
        log::info!("upnp: {udn} left");
        crate::signal::engine_changed().bump();
    }
    for (_, hooked, f) in GONE.lock().iter() {
        if hooked == udn {
            f();
        }
    }
}

/// Search the network for renderers, starting discovery if it has not
/// started, and ask the ones already known whether they are there and in use.
/// Answers arrive over the next couple of seconds. Nothing, with
/// `playback.renderers` off.
pub fn search() {
    if !crate::config::Config::cached().playback.renderers {
        return;
    }
    *SEARCHED.lock() = Some(Instant::now());
    // Asked to look now: every device is described again, one whose
    // description failed or that was not yet a renderer included.
    with(|s| s.unwanted.clear());
    let network = NETWORK.lock().clone();
    if let Some(network) = &network {
        open_window(network);
    }
    let interfaces = interfaces(network.as_deref());
    listen(&interfaces);
    log::info!(
        "upnp: searching from {interfaces:?}, {} renderers known",
        renderers().len()
    );
    ask_known();
    heed(send_search(&interfaces));
    let repeats = thread::Builder::new()
        .name("koan-ssdp-repeat".into())
        .spawn(move || {
            for wait in REPEATS {
                thread::sleep(wait);
                // A socket the system closed under a suspended app may fail
                // only once the search has begun.
                if NOTIFY.lock().is_none() {
                    listen(&interfaces);
                }
                send_search(&interfaces);
            }
        });
    if let Err(e) = repeats {
        log::warn!("upnp: the search was sent only once: {e}");
    }
}

/// The waits before a search is sent again. UDP may drop one, and Wi-Fi a few
/// sent together; renderers ignore a repeat they have answered.
const REPEATS: [Duration; 2] = [Duration::from_millis(300), Duration::from_millis(700)];

/// The addresses to search from and hear announcements on, one for each
/// network this device is on. Left to the routing table, multicast goes out
/// of one interface, which with a VPN up is the tunnel, where no renderer is.
/// Unspecified, which leaves it so, where the platform does not say.
fn interfaces(network: Option<&dyn Network>) -> Vec<Ipv4Addr> {
    let known = match network {
        Some(network) => network.wifi_address().into_iter().collect(),
        None => crate::remote::devices::lan_interfaces(),
    };
    if known.is_empty() {
        vec![Ipv4Addr::UNSPECIFIED]
    } else {
        known
    }
}

#[derive(Debug, PartialEq)]
enum Sent {
    Yes,
    No,
    /// macOS's Local Network privacy: the app, or for a binary started from a
    /// terminal the terminal, has not been allowed the local network.
    Refused,
}

/// Send one `M-SEARCH` out of each of `interfaces`.
fn send_search(interfaces: &[Ipv4Addr]) -> Sent {
    let mut search = SEARCH.lock();
    if search.is_none() {
        *search = open_search();
    }
    let Some(socket) = search.as_ref() else {
        return Sent::No;
    };
    let msg = format!(
        "M-SEARCH * HTTP/1.1\r\nHOST: {GROUP}:{PORT}\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: {SEARCH_TARGET}\r\nUSER-AGENT: koan/{} UPnP/1.0\r\n\r\n",
        env!("CARGO_PKG_VERSION")
    );
    let mut sent = Sent::No;
    for interface in interfaces {
        let out = socket2::SockRef::from(socket)
            .set_multicast_if_v4(interface)
            .and_then(|()| socket.send_to(msg.as_bytes(), (GROUP, PORT)));
        match out {
            Ok(_) => sent = Sent::Yes,
            // EHOSTUNREACH with a network up; without one it means only that.
            Err(e)
                if cfg!(target_os = "macos")
                    && e.raw_os_error() == Some(65)
                    && !interface.is_unspecified() =>
            {
                log::warn!(
                    "upnp: search from {interface} refused ({e}): macOS has not allowed this app the local network (System Settings › Privacy & Security › Local Network)"
                );
                if sent == Sent::No {
                    sent = Sent::Refused;
                }
            }
            Err(e) => log::warn!("upnp: search from {interface} failed: {e}"),
        }
    }
    sent
}

/// What the network said may have been missed: this device moved to another
/// one, a VPN came or went, or the app was suspended. Search from the
/// interfaces it has now. Nothing until something has asked for renderers.
pub fn search_again() {
    if SEARCHED.lock().is_some() {
        search();
    }
}

/// The app's window is in front again: search if what is known may be out of
/// date, so the list is right before a picker opens, or if macOS refused the
/// last one, which the person may have been away to put right. Nothing until
/// something has asked for renderers.
pub fn returned() {
    let Some(searched) = *SEARCHED.lock() else {
        return;
    };
    let now = Instant::now();
    let listening = NOTIFY.lock().is_some();
    let open = with_sessions();
    let stands = with(|s| {
        s.renderers.retain(|udn, k| {
            open.contains(udn) || now.saturating_duration_since(k.expires) < FORGET_AFTER
        });
        s.stands(searched, listening, now)
    });
    if !stands || local_network_blocked() {
        search();
    }
}

/// Open the socket searches leave from. A reader that ends takes its socket
/// with it, as when iOS closes them under a suspended app, and the next
/// search opens another.
fn open_search() -> Option<UdpSocket> {
    let opened = UdpSocket::bind(("0.0.0.0", 0)).and_then(|socket| {
        let _ = socket.set_multicast_ttl_v4(2);
        let reader = socket.try_clone()?;
        spawn_reader("koan-ssdp-search", reader, || *SEARCH.lock() = None)?;
        Ok(socket)
    });
    opened
        .inspect_err(|e| log::warn!("upnp: cannot open a socket for discovery: {e}"))
        .ok()
}

/// Hear announcements on `interfaces`. Joined afresh each time: changing
/// network can lose a membership, and a switch or access point that filters
/// multicast passes it on only to a device it has lately heard join. The
/// search socket alone is enough to find renderers, so failing to share port
/// 1900 with whatever else holds it costs only the live updates.
fn listen(interfaces: &[Ipv4Addr]) {
    let mut notify = NOTIFY.lock();
    if notify.is_none() {
        let opened = notify_socket().and_then(|socket| {
            let reader = socket.try_clone()?;
            spawn_reader("koan-ssdp-notify", reader, || *NOTIFY.lock() = None)?;
            Ok(socket)
        });
        match opened {
            Ok(socket) => *notify = Some((socket, Vec::new())),
            Err(e) => log::info!("upnp: not listening for announcements: {e}"),
        }
    }
    let Some((socket, joined)) = notify.as_mut() else {
        return;
    };
    for old in joined.drain(..) {
        let _ = socket.leave_multicast_v4(&GROUP, &old);
    }
    for interface in interfaces {
        match socket.join_multicast_v4(&GROUP, interface) {
            Ok(()) => joined.push(*interface),
            Err(e) => log::info!("upnp: cannot listen for announcements on {interface}: {e}"),
        }
    }
}

fn notify_socket() -> std::io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    #[cfg(unix)]
    socket.set_reuse_port(true)?;
    socket.bind(&SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, PORT)).into())?;
    Ok(socket.into())
}

/// Read `socket` until it fails, then run `ended`.
fn spawn_reader(name: &str, socket: UdpSocket, ended: fn()) -> std::io::Result<()> {
    thread::Builder::new().name(name.into()).spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            match socket.recv_from(&mut buf) {
                Ok((n, _)) => {
                    if let Some(msg) = Message::parse(&String::from_utf8_lossy(&buf[..n])) {
                        heard(msg);
                    }
                }
                Err(e) => {
                    log::info!("upnp: discovery socket closed: {e}");
                    return ended();
                }
            }
        }
    })?;
    Ok(())
}

#[derive(Debug, PartialEq)]
pub(crate) struct Message {
    udn: String,
    kind: Kind,
}

#[derive(Debug, PartialEq)]
enum Kind {
    Alive { location: Url, max_age: Duration },
    ByeBye,
}

impl Message {
    /// A search response or announcement about a renderer. Anything else on
    /// the multicast group, and there is plenty, is `None`.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let mut lines = text.split("\r\n");
        let first = lines.next()?;
        let headers: Vec<(String, &str)> = lines
            .filter_map(|l| l.split_once(':'))
            .map(|(k, v)| (k.trim().to_ascii_uppercase(), v.trim()))
            .collect();
        let header = |name: &str| headers.iter().find(|(k, _)| k == name).map(|(_, v)| *v);
        let udn = header("USN")?.split("::").next()?.to_string();
        if !udn.starts_with("uuid:") {
            return None;
        }

        if first.starts_with("NOTIFY") {
            if header("NTS") == Some("ssdp:byebye") {
                return Some(Self {
                    udn,
                    kind: Kind::ByeBye,
                });
            }
            if !is_renderer(header("NT")?) {
                return None;
            }
        } else if first.starts_with("HTTP/") {
            if !is_renderer(header("ST")?) {
                return None;
            }
        } else {
            return None;
        }

        let max_age = header("CACHE-CONTROL")
            .and_then(|v| {
                v.split(',')
                    .filter_map(|d| d.trim().split_once('='))
                    .find(|(k, _)| k.trim().eq_ignore_ascii_case("max-age"))
                    .and_then(|(_, v)| v.trim().parse().ok())
            })
            .map(Duration::from_secs)
            .unwrap_or(DEFAULT_MAX_AGE);
        Some(Self {
            udn,
            kind: Kind::Alive {
                location: Url::parse(header("LOCATION")?).ok()?,
                max_age,
            },
        })
    }
}

fn is_renderer(target: &str) -> bool {
    target.contains(":device:MediaRenderer:") || target.contains(":service:AVTransport:")
}

fn heard(msg: Message) {
    match msg.kind {
        Kind::ByeBye => forget(&msg.udn),
        Kind::Alive { location, max_age } => {
            // Known at this address: the announcement only renews it.
            let (fresh, back) = with(|s| {
                if let Some(known) = s.renderers.get_mut(&msg.udn)
                    && known.renderer.location == location
                {
                    known.max_age = max_age;
                    return (false, known.renew(Instant::now()));
                }
                if !s.wants_description(&msg.udn, &location, Instant::now()) {
                    return (false, false);
                }
                let key = (msg.udn.clone(), location.clone());
                (s.describing.insert(key), false)
            });
            if back {
                crate::signal::engine_changed().bump();
            }
            if fresh {
                describe(msg.udn, location, max_age);
            }
        }
    }
}

fn describe(udn: String, location: Url, max_age: Duration) {
    let key = (udn.clone(), location.clone());
    let spawned = thread::Builder::new()
        .name("koan-upnp-describe".into())
        .spawn({
            let key = key.clone();
            move || {
                // Doubling waits for one that failed at the same location.
                let failed = |s: &mut Store| s.describe_failed(&udn, &location, Instant::now());
                let not_a_renderer = |s: &mut Store| {
                    s.unwanted.insert(
                        udn.clone(),
                        Unwanted {
                            location: location.clone(),
                            until: Instant::now() + NOT_A_RENDERER,
                            next_wait: None,
                        },
                    );
                };
                match fetch(&location) {
                    Ok(Some(renderer)) => {
                        log::info!(
                            "upnp: found {} ({} {}) at {location}{}",
                            renderer.name,
                            renderer.manufacturer,
                            renderer.model,
                            if renderer.gapless { ", gapless" } else { "" }
                        );
                        keep(&renderer);
                        remember(renderer.clone(), max_age);
                        ask_busy(&renderer);
                    }
                    Ok(None) => {
                        log::debug!("upnp: {location} is not a renderer");
                        with(not_a_renderer);
                    }
                    Err(e) => {
                        log::info!("upnp: cannot describe {location}: {e}");
                        with(failed);
                    }
                }
                with(|s| s.describing.remove(&key));
            }
        });
    if spawned.is_err() {
        with(|s| s.describing.remove(&key));
    }
}

/// Fetch and read a renderer's description, and its AVTransport SCPD for
/// whether it takes a next track.
pub fn fetch(location: &Url) -> Result<Option<Renderer>, String> {
    let http = super::soap::client();
    let get = |url: &Url| -> Result<String, String> {
        let response = http
            .get(url.clone())
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(|e| e.to_string())?;
        super::soap::read_body(response)
    };
    let Some(mut renderer) = description::parse_device(&get(location)?, location)? else {
        return Ok(None);
    };
    renderer.gapless = get(&renderer.av_transport.scpd)
        .and_then(|doc| description::parse_actions(&doc))
        .map(|actions| actions.iter().any(|a| a == "SetNextAVTransportURI"))
        .unwrap_or(false);
    Ok(Some(renderer))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_description_that_keeps_failing_waits_longer_each_time() {
        let mut store = Store::default();
        let at: Url = "http://192.0.2.1:49152/desc.xml".parse().unwrap();
        let mut now = Instant::now();
        let mut waits = Vec::new();
        for _ in 0..6 {
            assert!(store.wants_description("uuid:x", &at, now));
            store.describe_failed("uuid:x", &at, now);
            let until = store.unwanted["uuid:x"].until;
            waits.push((until - now).as_secs());
            assert!(!store.wants_description("uuid:x", &at, now));
            now = until;
        }
        assert_eq!(waits, [5, 10, 20, 40, 60, 60]);
        // Somewhere else, it is asked at once.
        let moved: Url = "http://192.0.2.2:49152/desc.xml".parse().unwrap();
        assert!(store.wants_description("uuid:x", &moved, now));
    }

    /// A renderer at an address nothing answers at.
    fn away(udn: &str) -> Renderer {
        let fake = crate::upnp::fake::FakeRenderer::start("", false, false);
        fake.power_off();
        Renderer {
            udn: udn.into(),
            ..fake.renderer()
        }
    }

    fn listed(udn: &str) -> bool {
        renderers().iter().any(|r| r.udn == udn)
    }

    /// Wait for `udn` to be listed, waking as a picker does.
    fn await_listed(udn: &str, within: Duration) {
        let changed = crate::signal::engine_changed();
        let mut seen = changed.generation();
        let deadline = Instant::now() + within;
        while !listed(udn) {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "never listed");
            seen = changed.wait_until(seen, left);
        }
    }

    #[test]
    fn a_lapsed_renderer_is_listed_again_once_it_is_heard_from() {
        let renderer = away("uuid:lapsed");
        remember(renderer.clone(), Duration::ZERO);
        assert!(!listed("uuid:lapsed"));
        heard(Message {
            udn: renderer.udn,
            kind: Kind::Alive {
                location: renderer.location,
                max_age: Duration::from_secs(60),
            },
        });
        assert!(listed("uuid:lapsed"));
    }

    /// Whoever shows the list is told only of a change to it.
    #[test]
    fn only_a_lapsed_renderer_is_back_when_it_is_renewed() {
        let now = Instant::now();
        let mut known = Known {
            renderer: away("uuid:renewed"),
            max_age: Duration::from_secs(60),
            expires: now,
            busy: false,
        };
        assert!(known.renew(now));
        assert!(!known.renew(now + Duration::from_secs(59)));
        assert!(!known.renew(now + Duration::from_secs(118)));
        assert!(known.renew(now + Duration::from_secs(178)));
    }

    #[test]
    fn a_list_stands_while_it_is_listened_for_and_nothing_has_lapsed() {
        let searched = Instant::now();
        let after = |secs| searched + Duration::from_secs(secs);
        let mut store = Store::default();
        assert!(store.stands(searched, true, after(60)));
        assert!(
            !store.stands(searched, false, after(60)),
            "announcements since were missed"
        );
        assert!(!store.stands(searched, true, searched + DEFAULT_MAX_AGE));

        store.renderers.insert(
            "uuid:x".into(),
            Known {
                renderer: away("uuid:x"),
                max_age: Duration::from_secs(100),
                expires: after(100),
                busy: false,
            },
        );
        assert!(store.stands(searched, true, after(99)));
        assert!(!store.stands(searched, true, after(100)));
        assert!(
            store.stands(after(101), true, after(102)),
            "searched for since it lapsed"
        );
    }

    #[test]
    fn a_renderer_with_a_session_open_stays_listed() {
        remember(away("uuid:held"), Duration::ZERO);
        let session = on_gone("uuid:held", || ());
        assert!(listed("uuid:held"));
        forget_gone(session);
        assert!(!listed("uuid:held"));
    }

    /// With no answer to the multicast search, as after a launch on a network
    /// that drops it, a renderer found by an earlier run is still found.
    #[test]
    fn a_renderer_found_by_an_earlier_run_is_asked_at_its_address() {
        crate::config::isolate_config_for_tests();
        let fake = crate::upnp::fake::FakeRenderer::start("", false, false);
        let renderer = fake.renderer();
        keep(&renderer);
        assert!(!listed(&renderer.udn));

        ask_known();
        await_listed(&renderer.udn, Duration::from_secs(10));
        assert_eq!(find(&renderer.udn).unwrap().location, renderer.location);
    }

    /// One given a new address answers from it while the old one is still
    /// being waited on.
    #[test]
    fn a_renderer_that_moved_is_found_while_its_old_address_is_asked() {
        crate::config::isolate_config_for_tests();
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let old: Url = format!("http://{}/desc.xml", silent.local_addr().unwrap())
            .parse()
            .unwrap();
        let fake = crate::upnp::fake::FakeRenderer::start("", false, false);
        let renderer = fake.renderer();
        remember(
            Renderer {
                location: old.clone(),
                ..renderer.clone()
            },
            Duration::ZERO,
        );
        ask_known();
        assert!(with(|s| s
            .describing
            .contains(&(renderer.udn.clone(), old))));
        heard(Message {
            udn: renderer.udn.clone(),
            kind: Kind::Alive {
                location: renderer.location.clone(),
                max_age: Duration::from_secs(60),
            },
        });
        // Sooner than the old address is given up on.
        await_listed(&renderer.udn, Duration::from_secs(3));
        assert_eq!(find(&renderer.udn).unwrap().location, renderer.location);
    }

    #[test]
    fn the_renderers_kept_are_the_last_found_where_they_were_last_found() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("renderers.json");
        let at = |n: usize, port: u16| Remembered {
            udn: format!("uuid:{n}"),
            location: format!("http://192.0.2.1:{port}/d.xml").parse().unwrap(),
        };
        for n in 0..=REMEMBERED {
            keep_at(&path, at(n, 1));
        }
        keep_at(&path, at(1, 2));
        let kept = remembered_at(&path);
        assert_eq!(kept.len(), REMEMBERED);
        assert_eq!(kept[0], at(1, 2));
        assert!(!kept.iter().any(|r| r.udn == "uuid:0"));
    }

    /// iOS closes a suspended app's sockets: the next search has a new one.
    #[test]
    fn a_search_socket_that_fails_is_opened_again() {
        // Out of the loopback, so nothing on the network hears it.
        let port = || {
            send_search(&[Ipv4Addr::LOCALHOST]);
            let search = SEARCH.lock();
            let socket = search.as_ref().expect("a socket to search from");
            // The reader's next read fails.
            socket
                .set_read_timeout(Some(Duration::from_millis(1)))
                .unwrap();
            let port = socket.local_addr().unwrap().port();
            socket.send_to(b"x", (Ipv4Addr::LOCALHOST, port)).unwrap();
            port
        };
        let first = port();
        let deadline = Instant::now() + Duration::from_secs(10);
        while port() == first {
            assert!(Instant::now() < deadline, "still the socket that failed");
            thread::sleep(Duration::from_millis(5));
        }
    }

    struct Counting {
        holds: Mutex<Vec<bool>>,
    }

    impl Network for Counting {
        fn wifi_address(&self) -> Option<Ipv4Addr> {
            None
        }
        fn hold_multicast(&self, on: bool) {
            self.holds.lock().push(on);
        }
    }

    #[test]
    fn multicast_is_let_in_for_the_latest_searchs_window_only() {
        let counting = std::sync::Arc::new(Counting {
            holds: Mutex::new(Vec::new()),
        });
        let network: std::sync::Arc<dyn Network> = counting.clone();
        open_window_for(&network, Duration::from_millis(100));
        // A second search before the first window closes keeps it open.
        open_window_for(&network, Duration::from_millis(1000));
        thread::sleep(Duration::from_millis(500));
        assert_eq!(
            *counting.holds.lock(),
            [true, true],
            "the first window's end is not the second's"
        );
        thread::sleep(Duration::from_millis(1500));
        assert_eq!(*counting.holds.lock(), [true, true, false]);
    }

    #[test]
    fn a_search_response_names_the_renderer_and_its_description() {
        let msg = Message::parse(
            "HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age=100\r\nEXT:\r\nLOCATION: http://192.168.1.20:1597/\r\nSERVER: UPnP/1.0 Kodi\r\nST: urn:schemas-upnp-org:device:MediaRenderer:1\r\nUSN: uuid:bc9d::urn:schemas-upnp-org:device:MediaRenderer:1\r\n\r\n",
        )
        .unwrap();
        assert_eq!(msg.udn, "uuid:bc9d");
        assert_eq!(
            msg.kind,
            Kind::Alive {
                location: Url::parse("http://192.168.1.20:1597/").unwrap(),
                max_age: Duration::from_secs(100),
            }
        );
    }

    #[test]
    fn announcements_are_read_and_others_ignored() {
        let alive = "NOTIFY * HTTP/1.1\r\nHost: 239.255.255.250:1900\r\nNT: urn:schemas-upnp-org:service:AVTransport:1\r\nNTS: ssdp:alive\r\nLocation: http://10.0.0.5/d.xml\r\nUSN: uuid:amp::urn:schemas-upnp-org:service:AVTransport:1\r\n\r\n";
        assert!(matches!(
            Message::parse(alive).unwrap().kind,
            Kind::Alive { max_age, .. } if max_age == DEFAULT_MAX_AGE
        ));

        let bye = "NOTIFY * HTTP/1.1\r\nNT: upnp:rootdevice\r\nNTS: ssdp:byebye\r\nUSN: uuid:amp::upnp:rootdevice\r\n\r\n";
        assert_eq!(Message::parse(bye).unwrap().kind, Kind::ByeBye);

        let server = "NOTIFY * HTTP/1.1\r\nNT: urn:schemas-upnp-org:device:MediaServer:1\r\nNTS: ssdp:alive\r\nLocation: http://10.0.0.6/\r\nUSN: uuid:nas::urn:schemas-upnp-org:device:MediaServer:1\r\n\r\n";
        assert!(Message::parse(server).is_none());

        let search = "M-SEARCH * HTTP/1.1\r\nST: ssdp:all\r\n\r\n";
        assert!(Message::parse(search).is_none());
    }
}
