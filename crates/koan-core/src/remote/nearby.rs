//! koan apps on the same network seeing and controlling each other, with no
//! server between them and whoever they are signed in as.
//!
//! Each app that is discoverable listens on `devices.port` and announces
//! itself over Bonjour as `_koan._tcp`. Each app browses for the others and
//! connects to every one it finds, and to any address in `devices.addresses`
//! (a tailnet carries no Bonjour). A connection speaks the link's language:
//! the listening end introduces itself (`LinkReport::Hello`) and reports its
//! state as it changes; the connecting end sends `LinkCommand`s, less the ones
//! that touch the library (`LinkCommand::allowed_nearby`), since anyone on the
//! network can connect.
//!
//! The connection is TLS, and each end proves in the handshake that it holds
//! the key it shows (`remote::nearby_tls`). Each then says which device it is,
//! in the first thing it sends inside: the listener by its `Hello`, the
//! dialler by its answer to that (`DiallerFrame`). Only an id and a key listed
//! together make a peer one of this account's devices, or one shared with it
//! (`proof::listed`). Any other, and an older app's, which speaks a plain
//! WebSocket, is a stranger, and gets what `devices.nearby_control` gives one.
//!
//! What a peer is, is settled before anything is done for it: no command is
//! run or sent, and the listener's state is held back, until then. It is asked
//! again at each command and report, so a key revoked, or a list of keys grown
//! too old, ends what a connection already open may do.

use std::collections::{HashMap, VecDeque};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use crate::config::{Config, DEVICES_PORT};
use crate::remote::acks::{AckOutcome, Envelope};
use crate::remote::devices;
use crate::remote::link::{CommandSource, LinkCommand, LinkHello, LinkReport, LinkState, Local};
use crate::remote::nearby_tls::{self, Identity, MAX_MESSAGE, Opened, STRANGER_MESSAGE, Unreached};
use crate::remote::proof::{self, Peer};
use crate::remote::wire::{self, Waker};

pub const SERVICE: &str = "_koan._tcp";

/// What a dialler sends beside the link's messages, over TLS alone: a tag no
/// `LinkCommand` has.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type")]
pub(crate) enum DiallerFrame {
    /// Which device it is, once it has the listener's `Hello`, and before any
    /// command. Only the first message can say so.
    #[serde(rename = "nearbyHello")]
    Hello { id: String },
}

/// A connection this app made to another, once it has said who it is.
struct Conn {
    outbox: Vec<Envelope>,
    waker: Arc<Waker>,
    /// The key the listener proved it holds, over TLS.
    key: Option<String>,
    /// Who the listener proved to be, if it proved anything.
    proven: Option<Peer>,
    /// Where it was reached.
    addr: String,
    /// When it said who it is, in Unix seconds.
    since: i64,
}

static CONNS: Mutex<Option<HashMap<String, Conn>>> = Mutex::new(None);

/// A connection to this device or from it, as Settings lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    /// What `end` takes. Only a connection to this device has one: one this
    /// device made is its own to keep.
    pub key: Option<u64>,
    /// The other device dialled this one, and can control it.
    pub inbound: bool,
    /// Its device id, as it gave it. `None` from a
    /// dialler that has not said.
    pub id: Option<String>,
    /// Its address: the one it connected from, or the one dialled.
    pub addr: String,
    /// Who it proved to be, if it proved anything.
    pub proven: Option<Peer>,
    /// Unix seconds.
    pub since: i64,
}

/// A connection to this device: what is listed, and what ends it.
struct Inbound {
    session: Session,
    ended: Arc<AtomicBool>,
    waker: Arc<Waker>,
}

static INBOUND: Mutex<Vec<Inbound>> = Mutex::new(Vec::new());

/// Every connection on the network, to this device and from it.
pub fn sessions() -> Vec<Session> {
    let mut out: Vec<Session> = INBOUND.lock().iter().map(|i| i.session.clone()).collect();
    if let Some(conns) = CONNS.lock().as_ref() {
        out.extend(conns.iter().map(|(id, c)| Session {
            key: None,
            inbound: false,
            id: Some(id.clone()),
            addr: c.addr.clone(),
            proven: c.proven.clone(),
            since: c.since,
        }));
    }
    out.sort_by_key(|s| s.since);
    out
}

/// A device the person disconnected: by the address it connected from, and
/// by its id once it has proved it is one of the person's own. Any other id
/// is not held, a shared device's included, since another account can give
/// its device one of this account's ids: a device claiming the person's
/// phone would otherwise have the phone held off with it, and be let back in
/// whenever the phone is played on.
struct Held {
    addr: String,
    id: Option<String>,
}

/// Devices disconnected from Settings, held off until the person reaches
/// for one again (`release`) or the app restarts. In memory only: refusing
/// for good is `devices.refused`.
static HELD: Mutex<Vec<Held>> = Mutex::new(Vec::new());

fn held_addr(ip: &std::net::IpAddr) -> bool {
    let ip = ip.to_canonical().to_string();
    HELD.lock().iter().any(|h| h.addr == ip)
}

fn held_id(id: &str) -> bool {
    HELD.lock().iter().any(|h| h.id.as_deref() == Some(id))
}

/// Hang up the connection to this device that `key` names, and hold the
/// device off: every connection from its address or under its id ends, and
/// it is neither accepted nor dialled again until `release` or a restart.
pub fn end(key: u64) {
    let Some(held) = INBOUND
        .lock()
        .iter()
        .find(|i| i.session.key == Some(key))
        .map(|i| Held {
            addr: i.session.addr.clone(),
            id: i
                .session
                .id
                .clone()
                .filter(|_| i.session.proven == Some(Peer::Own)),
        })
    else {
        return;
    };
    for i in INBOUND
        .lock()
        .iter()
        .filter(|i| i.session.addr == held.addr || (held.id.is_some() && i.session.id == held.id))
    {
        i.ended.store(true, Ordering::Relaxed);
        i.waker.wake();
    }
    let id = held.id.clone();
    {
        // Once per address: a second Disconnect adds nothing, bar an id.
        let mut all = HELD.lock();
        match all.iter_mut().find(|h| h.addr == held.addr) {
            Some(h) if h.id.is_none() => *h = held,
            Some(_) => {}
            None => all.push(held),
        }
    }
    if let Some(id) = id
        && let Some(conn) = CONNS.lock().as_ref().and_then(|c| c.get(&id))
    {
        conn.waker.wake();
    }
    devices::touch();
}

/// The devices held off: each address, and the id it proved if it proved one.
pub fn held() -> Vec<(String, Option<String>)> {
    HELD.lock()
        .iter()
        .map(|h| (h.addr.clone(), h.id.clone()))
        .collect()
}

/// The person has reached for `id` again, playing on it or picking it: it is
/// no longer held off, and is dialled at once.
pub fn release(id: &str) {
    release_where(|h| h.id.as_deref() == Some(id));
}

/// Let the device held off at `addr` back in, as Allow in Settings does.
pub fn release_addr(addr: &str) {
    release_where(|h| h.addr == addr);
}

fn release_where(matches: impl Fn(&Held) -> bool) {
    let released: Vec<Held> = {
        let mut held = HELD.lock();
        let (out, kept) = held.drain(..).partition(|h| matches(h));
        *held = kept;
        out
    };
    if released.is_empty() {
        return;
    }
    for id in released.iter().filter_map(|h| h.id.as_deref()) {
        redial_device(id, "");
    }
    devices::touch();
}

/// Have every open connection look again at what its peer is: this device's
/// keys have changed, or the list it checks others against.
pub(crate) fn recheck() {
    for i in INBOUND.lock().iter() {
        i.waker.wake();
    }
    for conn in CONNS.lock().iter().flat_map(HashMap::values) {
        conn.waker.wake();
    }
}

/// Whether `mine`, the key this device presented when a connection opened, is
/// still what it presents: not once it has signed in, out, or in again.
fn still_mine(mine: &str) -> bool {
    proof::identity().is_some_and(|now| now.public == mine)
}

/// Whether connections from `ip` are refused.
fn refused(ip: &std::net::IpAddr) -> bool {
    let ip = ip.to_canonical().to_string();
    Config::cached().devices.refused.contains(&ip)
}

/// A connection to this device, listed for as long as it is held.
struct Listed(u64);

impl Listed {
    fn new(addr: &std::net::SocketAddr, waker: &Arc<Waker>) -> (Self, Arc<AtomicBool>) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let key = NEXT.fetch_add(1, Ordering::Relaxed);
        let ended = Arc::new(AtomicBool::new(false));
        INBOUND.lock().push(Inbound {
            session: Session {
                key: Some(key),
                inbound: true,
                id: None,
                addr: addr.ip().to_canonical().to_string(),
                proven: None,
                since: chrono::Utc::now().timestamp(),
            },
            ended: ended.clone(),
            waker: waker.clone(),
        });
        devices::touch();
        (Self(key), ended)
    }

    /// The dialler has said who it is, and proved it or not.
    fn said(&self, id: &str, proven: Option<Peer>) {
        if let Some(i) = INBOUND
            .lock()
            .iter_mut()
            .find(|i| i.session.key == Some(self.0))
        {
            i.session.id = Some(id.to_owned());
            i.session.proven = proven;
        }
        devices::touch();
    }
}

impl Drop for Listed {
    fn drop(&mut self) {
        INBOUND.lock().retain(|i| i.session.key != Some(self.0));
        devices::touch();
    }
}

/// What is running, so a change of settings can stop and start it.
struct Running {
    local: Local,
    listener: Option<Arc<Stop>>,
    /// One per device being dialled: `id:<device id>` when its id is known
    /// (announced, or remembered from a previous run), `bonjour:<name>` when
    /// an announcement carried none, or the address as typed.
    dialers: HashMap<String, Dialer>,
    /// `devices.nearby` was off when last applied, so turning it on knows to
    /// start looking again.
    off: bool,
}

struct Dialer {
    stop: Arc<Stop>,
    /// Where it is dialled; moved by a fresh announcement, which only
    /// Bonjour makes.
    #[cfg_attr(
        not(any(target_vendor = "apple", target_os = "android")),
        allow(dead_code)
    )]
    addr: Arc<Mutex<String>>,
    /// Set to have this dialer try again at once, its backoff started over.
    redial: Arc<AtomicBool>,
}

impl Dialer {
    fn redial(&self) {
        self.redial.store(true, Ordering::Relaxed);
        self.stop.waker.wake();
    }
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);
static PORT: Mutex<Option<u16>> = Mutex::new(None);

/// A device announced on this network, remembered from a previous run, or
/// listed by address, and why it is not connected when it is not.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// Its name, or the address as typed.
    pub name: String,
    /// The Bonjour service it was announced as, for when it is withdrawn.
    pub bonjour: Option<String>,
    /// Its device id, from the announcement.
    pub id: Option<String>,
    pub platform: Option<String>,
    /// The server it is signed in to, as it announces it: what a device that
    /// is not signed in yet offers to sign in to.
    pub server: Option<String>,
    pub problem: Option<String>,
}

/// Keyed as the dialers are.
static FOUND: Mutex<Vec<(String, Found)>> = Mutex::new(Vec::new());

/// The system refused this app the local network: the person has not allowed it.
static BLOCKED: AtomicBool = AtomicBool::new(false);

/// Every device announced here or listed by address that is not this one.
pub fn found() -> Vec<Found> {
    FOUND.lock().iter().map(|(_, f)| f.clone()).collect()
}

/// The servers devices on this network are signed in to, each with the names
/// of the devices that announced it, in the order they were found.
pub fn servers() -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for (_, f) in FOUND.lock().iter() {
        let Some(server) = f.server.as_deref().filter(|s| is_server(s)) else {
            continue;
        };
        match out.iter_mut().find(|(s, _)| s == server) {
            Some((_, names)) => names.push(f.name.clone()),
            None => out.push((server.to_string(), vec![f.name.clone()])),
        }
    }
    out
}

/// An address worth offering as a server: http or https, nothing more than an
/// address, and not this machine's own. Checked on both sides: anyone on the
/// network can announce anything, and what this device announces is heard by
/// everyone on it.
fn is_server(s: &str) -> bool {
    url::Url::parse(s).is_ok_and(|u| {
        matches!(u.scheme(), "http" | "https")
            && u.username().is_empty()
            && u.password().is_none()
            && u.query().is_none()
            && u.fragment().is_none()
            && match u.host() {
                Some(url::Host::Domain(d)) => {
                    let d = d.trim_end_matches('.').to_ascii_lowercase();
                    d != "localhost" && !d.ends_with(".localhost")
                }
                Some(url::Host::Ipv4(ip)) => !ip.is_loopback() && !ip.is_unspecified(),
                Some(url::Host::Ipv6(ip)) => !ip.is_loopback() && !ip.is_unspecified(),
                None => false,
            }
    })
}

/// The longest a TXT entry can be. An address that does not fit is not
/// announced: cut short, it could still read as a different, valid address.
#[cfg(any(target_vendor = "apple", target_os = "android", test))]
const TXT_ENTRY_MAX: usize = 255;

/// What this device would announce for the server it is signed in to: the
/// address if it is one to offer and fits whole in the announcement, and
/// nothing otherwise.
#[cfg(any(target_vendor = "apple", target_os = "android", test))]
fn announceable(url: &str) -> Option<String> {
    let url = url.trim().trim_end_matches('/');
    (is_server(url) && "server=".len() + url.len() <= TXT_ENTRY_MAX).then(|| url.to_string())
}

/// The server this device announces: the one it is signed in to, without the
/// account, or nothing while it is signed out.
#[cfg(any(target_vendor = "apple", target_os = "android"))]
fn announced_server() -> String {
    let cfg = Config::cached();
    if crate::helpers::remote_credential(&cfg).is_none() {
        return String::new();
    }
    announceable(&cfg.remote.url).unwrap_or_default()
}

/// This device's announcement, while it is listening.
#[cfg(any(target_vendor = "apple", target_os = "android"))]
static ADVERT: Mutex<Option<discovery::Advert>> = Mutex::new(None);

/// Announce this device again, after it signed in or out: its announcement
/// names the server it is signed in to.
pub fn readvertise() {
    #[cfg(any(target_vendor = "apple", target_os = "android"))]
    {
        let Some(port) = *PORT.lock() else { return };
        let identity = match RUNNING.lock().as_ref() {
            Some(r) if r.listener.is_some() => r.local.identity.clone(),
            _ => return,
        };
        let mut advert = ADVERT.lock();
        if advert.is_none() {
            return;
        }
        // Withdrawn first: the responder would rename a second registration
        // under the same name rather than replace the first.
        *advert = None;
        let server = announced_server();
        *advert = discovery::advertise(port, &identity, &server);
        // Silent until the next launch would be worse than announcing without
        // the server.
        if advert.is_none() && !server.is_empty() {
            log::warn!("nearby: cannot announce the server; announcing this device without it");
            *advert = discovery::advertise(port, &identity, "");
        }
    }
}

/// Whether the system is keeping this app off the local network. The fix is
/// the person's: Privacy & Security → Local Network, in Settings on iOS and
/// System Settings on macOS; the app's Nearby devices permission on Android.
pub fn local_network_blocked() -> bool {
    BLOCKED.load(Ordering::Relaxed)
}

fn set_blocked(blocked: bool) {
    if BLOCKED.swap(blocked, Ordering::Relaxed) != blocked {
        if blocked {
            log::warn!("nearby: the local network is blocked for this app");
        }
        devices::touch();
    }
}

fn note(key: &str, problem: Option<String>) {
    let mut found = FOUND.lock();
    if let Some((_, f)) = found.iter_mut().find(|(k, _)| k == key)
        && f.problem != problem
    {
        f.problem = problem;
        drop(found);
        devices::touch();
    }
}

/// Whether a failed connection is iOS keeping this app off the local network,
/// which it reports as an unreachable host. On macOS that error means only
/// that the address is not reachable from here: a sleeping phone, a stale
/// link-local address.
fn locally_refused(error: &str) -> bool {
    let e = error.to_lowercase();
    cfg!(any(target_os = "ios", target_os = "tvos"))
        && (e.contains("no route to host") || e.contains("network is unreachable"))
}

/// What a failed connection means to someone looking at the picker.
fn explain(error: &str) -> String {
    let e = error.to_lowercase();
    if locally_refused(error) {
        "Blocked: allow Local Network for kōan in Settings".into()
    } else if e.contains("no route to host") || e.contains("network is unreachable") {
        "Not reachable from this network".into()
    } else if e.contains("refused") {
        "Not accepting connections. Is kōan open there, and discoverable?".into()
    } else if e.contains("timed out") || e.contains("would block") {
        "Not answering on this network".into()
    } else if e.contains("lookup") || e.contains("nodename") || e.contains("not known") {
        "Address not found".into()
    } else {
        format!("Cannot connect: {error}")
    }
}

/// The app is in front again, or the network changed: whatever iOS closed
/// while it was suspended is opened again, and every device is dialled now
/// rather than when its backoff runs out.
pub fn refresh() {
    let listener = RUNNING.lock().as_mut().and_then(|r| r.listener.take());
    if let Some(stop) = listener {
        stop.stop();
    }
    reconfigure();
    redial_all();
    // A network change reaches here too, and must not end a pause that
    // `suspend` or `devices.nearby` set.
    #[cfg(any(target_vendor = "apple", target_os = "android"))]
    if crate::quiet::awake() && enabled() {
        discovery::restart();
    }
}

/// Whether a dialer here could reach `id`: nearby is running and the device
/// was announced on this network or is dialled by a remembered address.
pub fn dials(id: &str) -> bool {
    let key = format!("id:{id}");
    RUNNING
        .lock()
        .as_ref()
        .is_some_and(|r| r.dialers.contains_key(&key))
        || FOUND
            .lock()
            .iter()
            .any(|(_, f)| f.id.as_deref() == Some(id))
            && RUNNING.lock().is_some()
}

/// Dial every device now, rather than when its backoff runs out: the first
/// thing tried when waking one, which may not be suspended yet.
pub fn dial_now() {
    redial_all();
}

/// Dial every device now rather than when its backoff runs out.
fn redial_all() {
    if let Some(r) = RUNNING.lock().as_ref() {
        for d in r.dialers.values() {
            d.redial();
        }
    }
}

/// Dial `id` now by every other way it is known, `except` the dialer asking.
/// Only that device: one that comes and goes must not set every dialer here
/// going again, or it is dialled once for each time the other one flaps.
fn redial_device(id: &str, except: &str) {
    let keys: Vec<String> = FOUND
        .lock()
        .iter()
        .filter(|(k, f)| k != except && f.id.as_deref() == Some(id))
        .map(|(k, _)| k.clone())
        .collect();
    if let Some(r) = RUNNING.lock().as_ref() {
        for key in keys {
            if let Some(d) = r.dialers.get(&key) {
                d.redial();
            }
        }
    }
}

/// A flag, and a way to interrupt every thread that watches it.
struct Stop {
    flag: AtomicBool,
    waker: Arc<Waker>,
    /// The connections running under it, each waiting on its own waker.
    others: Mutex<Vec<Weak<Waker>>>,
}

impl Stop {
    fn new() -> Option<Arc<Self>> {
        Some(Arc::new(Self {
            flag: AtomicBool::new(false),
            waker: Waker::new().ok()?,
            others: Mutex::new(Vec::new()),
        }))
    }

    fn stop(&self) {
        self.flag.store(true, Ordering::Relaxed);
        self.waker.wake();
        for w in self.others.lock().iter().filter_map(Weak::upgrade) {
            w.wake();
        }
    }

    /// Ring `waker` too when stopped.
    fn also_wake(&self, waker: &Arc<Waker>) {
        let mut others = self.others.lock();
        others.retain(|w| w.strong_count() > 0);
        others.push(Arc::downgrade(waker));
    }

    fn stopped(&self) -> bool {
        self.flag.load(Ordering::Relaxed)
    }
}

/// Open this device to the network as the config says, and look for others:
/// first at the addresses devices were last reached at, which answers before
/// Bonjour has said anything, then wherever Bonjour finds them.
pub fn start(local: Local) {
    *RUNNING.lock() = Some(Running {
        local,
        listener: None,
        dialers: HashMap::new(),
        off: false,
    });
    // Paused before it starts when the network is off, so it never browses.
    #[cfg(any(target_vendor = "apple", target_os = "android"))]
    if !enabled() {
        discovery::pause();
    }
    reconfigure();
    dial_remembered();
    #[cfg(target_vendor = "apple")]
    std::thread::Builder::new()
        .name("koan-bonjour".into())
        .spawn(discovery::browse_forever)
        .expect("failed to spawn the Bonjour thread");
    #[cfg(target_os = "android")]
    discovery::browse_forever();
}

/// `devices.nearby`: whether this device takes part in the local network.
fn enabled() -> bool {
    Config::cached().devices.nearby
}

/// Stop looking for other devices, and hang up on them: a phone in the
/// background with nothing to control. What `wake` starts again. Listening is
/// `reconfigure`'s, and goes by `quiet::findable`.
pub fn suspend() {
    if let Some(r) = RUNNING.lock().as_mut() {
        for (_, d) in r.dialers.drain() {
            d.stop.stop();
        }
    }
    FOUND.lock().clear();
    devices::touch();
    #[cfg(any(target_vendor = "apple", target_os = "android"))]
    discovery::pause();
}

/// Look for other devices again, as at startup.
pub fn wake() {
    if !enabled() {
        return;
    }
    reconfigure();
    dial_remembered();
    #[cfg(any(target_vendor = "apple", target_os = "android"))]
    discovery::restart();
}

/// Dial the devices reached before, at the addresses they were reached at,
/// which answers before Bonjour has said anything.
fn dial_remembered() {
    if !crate::quiet::awake() || !enabled() {
        return;
    }
    if let Some(r) = RUNNING.lock().as_mut() {
        for seen in devices::remembered_nearby() {
            let key = format!("id:{}", seen.id);
            if r.dialers.contains_key(&key) {
                continue;
            }
            FOUND.lock().push((
                key.clone(),
                Found {
                    name: seen.name,
                    bonjour: None,
                    id: Some(seen.id),
                    platform: Some(seen.platform),
                    server: None,
                    problem: None,
                },
            ));
            spawn_dialer(r, key, seen.addr);
        }
    }
}

/// Apply `devices.*` from the config as it is now: listen or stop, and dial
/// the addresses listed. For a settings screen that has just written them.
pub fn reconfigure() {
    let cfg = Config::cached();
    let mut running = RUNNING.lock();
    let Some(r) = running.as_mut() else { return };
    // Off: no listener, no dialers, no browsing, until it is turned on again.
    if !cfg.devices.nearby {
        if let Some(stop) = r.listener.take() {
            stop.stop();
        }
        for (_, d) in r.dialers.drain() {
            d.stop.stop();
        }
        FOUND.lock().clear();
        if !r.off {
            log::info!("nearby: off (devices.nearby = false)");
            r.off = true;
            devices::touch();
            #[cfg(any(target_vendor = "apple", target_os = "android"))]
            discovery::pause();
        }
        return;
    }
    let turned_on = std::mem::replace(&mut r.off, false);
    match (
        &r.listener,
        cfg.devices.discoverable && crate::quiet::findable(),
    ) {
        (None, true) => {
            if let Some(stop) = Stop::new() {
                let (local, port, s) = (r.local.clone(), cfg.devices.port, stop.clone());
                std::thread::Builder::new()
                    .name("koan-nearby".into())
                    .spawn(move || listen(local, port, s))
                    .expect("failed to spawn the listener");
                r.listener = Some(stop);
            }
        }
        (Some(stop), false) => {
            stop.stop();
            r.listener = None;
        }
        _ => {}
    }
    let wanted: Vec<String> = cfg
        .devices
        .addresses
        .iter()
        .map(|a| a.trim().to_string())
        .filter(|a| !a.is_empty())
        .collect();
    r.dialers.retain(|key, d| {
        let keep = key.starts_with("bonjour:") || key.starts_with("id:") || wanted.contains(key);
        if !keep {
            d.stop.stop();
            FOUND.lock().retain(|(k, _)| k != key);
        }
        keep
    });
    if !crate::quiet::awake() {
        return;
    }
    for addr in wanted {
        if !r.dialers.contains_key(&addr) {
            spawn_dialer(r, addr.clone(), addr);
        }
    }
    if turned_on {
        log::info!("nearby: on");
        drop(running);
        dial_remembered();
        #[cfg(any(target_vendor = "apple", target_os = "android"))]
        discovery::restart();
    }
}

/// The port this device is listening on, while it is.
pub fn listening_port() -> Option<u16> {
    *PORT.lock()
}

/// Queue `cmd` for the device `id` on its local connection. False when there
/// is none, or when `id` is one of the account's devices or one shared with
/// it and the listener has not proved it is that device.
pub fn send(id: &str, cmd: LinkCommand) -> bool {
    send_envelope(id, cmd.into())
}

/// As `send`, asking `id` to answer under `ack`: see `remote::acks`.
pub fn send_acked(id: &str, cmd: LinkCommand, ack: u64) -> bool {
    send_envelope(
        id,
        Envelope {
            command: cmd,
            ack: Some(ack),
        },
    )
}

fn send_envelope(id: &str, envelope: Envelope) -> bool {
    release(id);
    // Looked up apart: the device store is not to be locked under the
    // connections.
    let Some(key) = CONNS
        .lock()
        .as_ref()
        .and_then(|c| c.get(id))
        .map(|c| c.key.clone())
    else {
        return false;
    };
    // Anyone on the network can say it is the account's phone. What is meant
    // for one of the account's devices, or one shared with it, goes only to a
    // listener proven to be that device; otherwise by the link.
    if !stands_for(id, key.as_deref()) {
        log::info!("nearby: {id} has not proved it is that device; not sent here");
        return false;
    }
    let mut conns = CONNS.lock();
    let Some(conn) = conns
        .as_mut()
        .and_then(|c| c.get_mut(id))
        .filter(|c| c.key == key)
    else {
        return false;
    };
    conn.outbox.push(envelope);
    conn.waker.wake();
    true
}

// --- The listening end ------------------------------------------------------

fn listen(local: Local, port: u16, stop: Arc<Stop>) {
    // A listener that stops accepting (iOS closes it while the app is
    // suspended) is replaced rather than retried.
    while !stop.stopped() {
        if let Err(e) = listen_once(&local, port, &stop) {
            log::warn!("nearby: {e}; listening again");
            let mut fds = [libc::pollfd {
                fd: stop.waker_fd(),
                events: libc::POLLIN,
                revents: 0,
            }];
            // SAFETY: a live array of the length given.
            unsafe { libc::poll(fds.as_mut_ptr(), 1, 1000) };
        }
    }
    *PORT.lock() = None;
    devices::touch();
    log::info!("nearby: stopped listening");
}

fn bind(port: u16) -> std::io::Result<TcpListener> {
    TcpListener::bind(("::", port)).or_else(|_| TcpListener::bind(("0.0.0.0", port)))
}

/// Listen until stopped or until accepting fails.
fn listen_once(local: &Local, port: u16, stop: &Arc<Stop>) -> Result<(), String> {
    // The listener this replaces may take a moment to let the port go.
    let mut listener = bind(port);
    for _ in 0..20 {
        if listener.is_ok() || stop.stopped() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
        listener = bind(port);
    }
    // Another process on the port: an ephemeral one still works on this
    // network, where it is announced; only a typed address would miss it.
    let listener = listener
        .or_else(|e| {
            log::warn!("nearby: port {port} is taken ({e}); listening elsewhere");
            bind(0)
        })
        .map_err(|e| format!("cannot listen: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    *PORT.lock() = Some(port);
    devices::touch();
    log::info!("nearby: listening on {port}");
    #[cfg(any(target_vendor = "apple", target_os = "android"))]
    let _advert = Announced::new(port, &local.identity);

    while !stop.stopped() {
        match listener.accept() {
            Ok((_, addr)) if refused(&addr.ip()) || held_addr(&addr.ip()) => {
                log::info!("nearby: {addr} is refused or held off; hung up");
            }
            Ok((stream, addr)) => {
                let Some(places) = places(&addr) else {
                    continue;
                };
                log::info!("nearby: {addr} connected");
                let (local, stop) = (local.clone(), stop.clone());
                let _ = std::thread::Builder::new()
                    .name("koan-nearby-peer".into())
                    .spawn(move || {
                        let _places = places;
                        if let Err(e) = serve(stream, addr, &local, &stop) {
                            log::info!("nearby: {addr}: {e}");
                        }
                    });
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                let mut fds = [
                    libc::pollfd {
                        fd: listener.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    },
                    libc::pollfd {
                        fd: stop.waker_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    },
                ];
                // SAFETY: a live array of the length given.
                unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(format!("accept: {e}")),
        }
    }
    Ok(())
}

impl Stop {
    fn waker_fd(&self) -> i32 {
        self.waker.read_fd()
    }

    fn drain(&self) {
        self.waker.drain();
    }
}

/// The listener is open to the whole network, so what any device on it can
/// make this one hold is bounded: a thread per connection, up to
/// `MAX_CONNECTIONS`, at most `MAX_PER_HOST` of them from one address. At most
/// `MAX_STRANGERS` have finished their handshakes and are nobody's this device
/// knows, and `MAX_UNFINISHED` have yet to finish them, which leaves the rest
/// for the devices it does know. Many addresses, which IPv6 gives one machine,
/// can still fill both, and connecting without pause can push a device's own
/// handshake out before it is done.
///
/// A stranger's messages stop at `nearby_tls::STRANGER_MESSAGE`. One being read
/// and what waits to be sent come to some 3 MB, and so 50 MB for all of them.
/// Parsing one takes up to ninety times its length, 22 MB, for one stranger at
/// a time (`parse`). A device that has proved it is the account's or shared
/// with it is trusted with more: at `nearby_tls::MAX_MESSAGE`, 32 MB, and up to
/// 650 MB while a message made to cost the most is parsed.
const MAX_CONNECTIONS: usize = 32;
const MAX_STRANGERS: usize = 16;
const MAX_UNFINISHED: usize = 8;
const MAX_PER_HOST: usize = 4;

/// How long a connection has to complete its handshakes, TLS and WebSocket
/// together.
const HANDSHAKE: Duration = Duration::from_secs(10);

/// How long a dialler with a listed key has to say which device it is before
/// it counts as a stranger.
const SAY_WINDOW: Duration = Duration::from_secs(10);

static CONNECTIONS: AtomicUsize = AtomicUsize::new(0);
static STRANGERS: AtomicUsize = AtomicUsize::new(0);

/// One of a bounded number of places, given back when dropped.
struct Slot(&'static AtomicUsize);

impl Slot {
    fn take(of: &'static AtomicUsize, max: usize) -> Option<Self> {
        if of.fetch_add(1, Ordering::AcqRel) >= max {
            of.fetch_sub(1, Ordering::AcqRel);
            None
        } else {
            Some(Self(of))
        }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

static HOSTS: Mutex<Option<HashMap<std::net::IpAddr, usize>>> = Mutex::new(None);

/// One of `MAX_PER_HOST` places for an address, given back when dropped.
struct HostSlot(std::net::IpAddr);

impl HostSlot {
    fn take(ip: std::net::IpAddr) -> Option<Self> {
        let mut hosts = HOSTS.lock();
        let count = hosts
            .get_or_insert_with(HashMap::new)
            .entry(ip)
            .or_default();
        if *count >= MAX_PER_HOST {
            return None;
        }
        *count += 1;
        Some(Self(ip))
    }
}

impl Drop for HostSlot {
    fn drop(&mut self) {
        let mut hosts = HOSTS.lock();
        let Some(hosts) = hosts.as_mut() else { return };
        if let Some(count) = hosts.get_mut(&self.0) {
            *count -= 1;
            if *count == 0 {
                hosts.remove(&self.0);
            }
        }
    }
}

/// The places a connection from `addr` takes, if there are any for it.
fn places(addr: &std::net::SocketAddr) -> Option<(HostSlot, Slot)> {
    let Some(host) = HostSlot::take(addr.ip()) else {
        log::warn!("nearby: {addr} has {MAX_PER_HOST} connections already; hung up");
        return None;
    };
    let Some(slot) = Slot::take(&CONNECTIONS, MAX_CONNECTIONS) else {
        log::warn!("nearby: {addr} connected past {MAX_CONNECTIONS} others; hung up");
        return None;
    };
    Some((host, slot))
}

/// The connections still in their handshakes, oldest first.
static UNFINISHED: Mutex<VecDeque<(u64, TcpStream)>> = Mutex::new(VecDeque::new());

/// A connection's place among `UNFINISHED`, given up when dropped.
struct Unfinished(u64);

impl Unfinished {
    /// Begin a handshake over `stream`. Past `MAX_UNFINISHED`, the one that has
    /// been at it longest is hung up on: to refuse the new one instead would
    /// let a few connections that say nothing keep every device out.
    fn begin(stream: &TcpStream) -> std::io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let stream = stream.try_clone()?;
        let key = NEXT.fetch_add(1, Ordering::Relaxed);
        let mut all = UNFINISHED.lock();
        all.push_back((key, stream));
        if all.len() > MAX_UNFINISHED
            && let Some((_, oldest)) = all.pop_front()
        {
            log::info!("nearby: {MAX_UNFINISHED} handshakes unfinished; hung up on the oldest");
            let _ = oldest.shutdown(std::net::Shutdown::Both);
        }
        Ok(Self(key))
    }
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        UNFINISHED.lock().retain(|(key, _)| *key != self.0);
    }
}

/// Serve one device that connected to this one.
fn serve(
    stream: TcpStream,
    addr: std::net::SocketAddr,
    local: &Local,
    stop: &Arc<Stop>,
) -> Result<(), String> {
    let me = proof::identity();
    let unfinished = Unfinished::begin(&stream).map_err(|e| e.to_string())?;
    let Opened {
        mut socket,
        fd,
        key,
    } = nearby_tls::accept(stream, me.as_deref(), HANDSHAKE)?;
    drop(unfinished);
    let waker = Waker::new().map_err(|e| e.to_string())?;
    wire::wake_on_engine_change(&waker);
    stop.also_wake(&waker);
    let listed = Listed::new(&addr, &waker);
    let mine = me.map(|me| me.public.clone()).unwrap_or_default();
    let mut session = Serving::new(local, stop, waker.clone(), key, mine);
    session.listed = Some(listed);
    wire::drive(&mut socket, fd, &waker, &mut session)
}

/// Read what a peer sent, by `read`. A few bytes of JSON can take hundreds once
/// parsed, so only one peer that is not `known` has that done at a time.
fn parse<T>(known: bool, read: impl FnOnce() -> T) -> T {
    static STRANGER: Mutex<()> = Mutex::new(());
    let _turn = (!known).then(|| STRANGER.lock());
    read()
}

/// What a dialler is.
#[derive(Debug, Clone, PartialEq)]
enum Class {
    /// It proved it holds a key on the list, and has not said which device it
    /// is.
    Unsaid,
    Stranger,
    Proven(Peer),
}

struct Serving<'a> {
    local: &'a Local,
    stop: &'a Arc<Stop>,
    greeted: bool,
    sent: crate::remote::link::SentState,
    /// Spent by each command that names tracks.
    budget: Budget,
    flood: Budget,
    waker: Arc<Waker>,
    /// Set while the device at the other end has bars on screen for this
    /// one. Dropped with the connection, which stops the frames.
    levels: Option<crate::remote::levels::Watch>,
    /// Answers to commands sent with an id, waiting to go back down this
    /// connection; filled from whichever thread finishes each.
    answers: Arc<Mutex<Vec<LinkReport>>>,
    /// The key the dialler proved it holds, over TLS.
    key: Option<String>,
    /// The key this device proved it holds, on the same connection.
    mine: String,
    /// The device the dialler says it is.
    id: Option<String>,
    class: Class,
    /// It has sent something: whatever it is by now, it stays.
    spoke: bool,
    /// This connection as Settings lists it, and the flag that ends it.
    listed: Option<(Listed, Arc<AtomicBool>)>,
    /// When the handshake finished.
    since: Instant,
    /// A stranger's place among `MAX_STRANGERS`.
    stranger: Option<Slot>,
    /// A stranger, with no room for another.
    crowded: bool,
}

impl<'a> Serving<'a> {
    fn new(
        local: &'a Local,
        stop: &'a Arc<Stop>,
        waker: Arc<Waker>,
        key: Option<String>,
        mine: String,
    ) -> Self {
        // With no key, or one nobody listed holds, nothing it says will make
        // it more than a stranger.
        let class = match &key {
            Some(key) if proof::lists_key(key) => Class::Unsaid,
            _ => Class::Stranger,
        };
        Self {
            local,
            stop,
            greeted: false,
            sent: Default::default(),
            budget: Budget::tracks(),
            flood: Budget::commands(),
            waker,
            levels: None,
            answers: Default::default(),
            key,
            mine,
            id: None,
            class,
            spoke: false,
            listed: None,
            since: Instant::now(),
            stranger: None,
            crowded: false,
        }
    }

    /// Count the dialler among the strangers once it is one, by what it said
    /// or by its silence, and hang up when they are full.
    fn place(&mut self) {
        if self.class == Class::Unsaid && self.since.elapsed() >= SAY_WINDOW {
            self.class = Class::Stranger;
        }
        if self.class != Class::Stranger || self.stranger.is_some() || self.crowded {
            return;
        }
        match Slot::take(&STRANGERS, MAX_STRANGERS) {
            Some(slot) => self.stranger = Some(slot),
            None => {
                log::warn!("nearby: {MAX_STRANGERS} strangers connected already; hung up");
                self.crowded = true;
            }
        }
    }

    /// The dialler says it is `id`: one of this account's devices, or one
    /// shared with it, only if that id is listed with the key it proved.
    fn said(&mut self, id: String) {
        let peer = self.key.as_deref().and_then(|key| proof::listed(&id, key));
        match &peer {
            Some(peer) => log::info!("nearby: {id} proved itself: {peer:?}"),
            None => log::info!("nearby: {id} proved nothing; a stranger"),
        }
        if let Some((listed, ended)) = &self.listed {
            listed.said(&id, peer.clone());
            if held_id(&id) {
                ended.store(true, Ordering::Relaxed);
            }
        }
        self.class = match peer {
            Some(peer) => {
                self.stranger = None;
                Class::Proven(peer)
            }
            None => Class::Stranger,
        };
        self.id = Some(id);
    }

    /// Whether the dialler is no longer what it was taken for, or this device
    /// no longer who it said it was. The connection ends, and the next one is
    /// taken for what each is by then.
    fn outdated(&self) -> bool {
        let Some(key) = &self.key else { return false };
        let was = match &self.class {
            Class::Proven(peer) => Some(peer),
            _ => None,
        };
        !still_mine(&self.mine)
            || self
                .id
                .as_ref()
                .is_some_and(|id| proof::listed(id, key).as_ref() != was)
    }

    /// Where answers to commands sent with an id go: back down this
    /// connection, from whichever thread finishes each.
    fn answer(&self) -> impl FnOnce(u64, AckOutcome) + Send + 'static {
        let (answers, waker) = (self.answers.clone(), self.waker.clone());
        move |ack, outcome| {
            answers.lock().push(LinkReport::Ack { ack, outcome });
            waker.wake();
        }
    }

    fn report_to(&mut self, out: &mut Vec<LinkReport>) {
        out.append(&mut self.answers.lock());
        if let Some(now) = self
            .sent
            .next(|| for_the_network((self.local.state)(), full_control()))
        {
            out.push(LinkReport::State(match self.class {
                Class::Proven(Peer::Own) => now,
                _ => fit(now, STRANGER_MESSAGE),
            }));
        }
        if let Some(f) = self.levels.as_mut().and_then(|w| w.take()) {
            out.push(LinkReport::Levels { f });
        }
    }

    fn dispatch(&mut self, admitted: Admitted) {
        match admitted {
            Admitted::Levels(on, pending) => {
                self.levels = on.then(|| crate::remote::levels::feed().watch(&self.waker));
                if let Some(pending) = pending {
                    pending.finish(AckOutcome::Done);
                }
            }
            Admitted::Command(cmd, source, pending) => {
                (self.local.on_command)(cmd, source, pending)
            }
            Admitted::Neither => {}
        }
    }
}

/// How fast a peer may send commands: a burst, then so many a second.
struct Budget {
    tokens: f64,
    at: Instant,
    burst: f64,
    per_second: f64,
}

impl Budget {
    /// Commands that name tracks, each of which costs a lookup and may start
    /// a sync.
    fn tracks() -> Self {
        Self::new(16.0, 4.0)
    }

    /// Every command. The rest of the playback set is cheap, and a seek bar
    /// dragged sends many, but each is queued for the player: without a bound
    /// a peer sends them faster than the player takes them.
    fn commands() -> Self {
        Self::new(200.0, 50.0)
    }

    fn new(burst: f64, per_second: f64) -> Self {
        Self {
            tokens: burst,
            at: Instant::now(),
            burst,
            per_second,
        }
    }

    fn take(&mut self) -> bool {
        let now = Instant::now();
        let earned = now.duration_since(self.at).as_secs_f64() * self.per_second;
        self.tokens = (self.tokens + earned).min(self.burst);
        self.at = now;
        if self.tokens < 1.0 {
            return false;
        }
        self.tokens -= 1.0;
        true
    }
}

impl wire::Session for Serving<'_> {
    fn max_message(&self) -> Option<usize> {
        Some(longest(matches!(self.class, Class::Proven(_))))
    }

    fn deadline(&self) -> Option<Instant> {
        (self.class == Class::Unsaid).then(|| self.since + SAY_WINDOW)
    }

    fn outgoing(&mut self) -> Vec<String> {
        self.place();
        if self.crowded {
            // Round again at once, for `done` to see it.
            self.waker.wake();
            return Vec::new();
        }
        let mut out = Vec::new();
        if !self.greeted {
            let cfg = Config::cached();
            let id = &self.local.identity;
            out.push(LinkReport::Hello(LinkHello {
                id: id.device_id.clone(),
                name: id.name.clone(),
                platform: id.platform.clone(),
                library: crate::remote::link::library_fingerprint(&cfg),
                acks: true,
            }));
            self.greeted = true;
        }
        // Nothing more until it is known who is asking.
        if self.class != Class::Unsaid {
            self.report_to(&mut out);
        }
        out.iter()
            .filter_map(|report| serde_json::to_string(report).ok())
            .collect()
    }

    fn incoming(&mut self, text: &str) {
        if !std::mem::replace(&mut self.spoke, true) {
            if let Ok(DiallerFrame::Hello { id }) = parse(false, || serde_json::from_str(text)) {
                return self.said(id);
            }
            if self.class == Class::Unsaid {
                self.class = Class::Stranger;
            }
        }
        self.place();
        // Read in the same pass as what `done` ends the connection for.
        if self.crowded || self.outdated() {
            return;
        }
        let known = matches!(self.class, Class::Proven(_));
        let envelope = match parse(known, || Envelope::parse(text)) {
            Ok(envelope) => envelope,
            Err(e) => {
                // Counted before anything is logged or answered, as a command
                // is.
                if !self.flood.take() {
                    log::warn!("nearby: messages arriving too fast; dropped");
                    return;
                }
                log::warn!("nearby: not a command {}", unread(&e, text));
                crate::remote::acks::refuse_unread(text, self.answer());
                return;
            }
        };
        let full = full_control();
        let answer = self.answer();
        // One of the account's devices may ask what one device may have
        // another do, with the account's powers; a shared one the playback
        // set, as that account's request.
        let source_of = |cmd: &LinkCommand| match &self.class {
            Class::Proven(Peer::Own) => cmd.relayable().then_some(CommandSource::Account),
            Class::Proven(Peer::Shared(_)) => {
                cmd.allowed_playback().then_some(CommandSource::Shared)
            }
            Class::Unsaid | Class::Stranger => cmd.from_the_network(full),
        };
        let in_budget = |cmd: &mut LinkCommand| {
            self.flood.take()
                && (cmd.track_ids_mut().is_empty() || self.budget.take())
                && (known || !crate::remote::acks::crowded())
        };
        let admitted = admit(envelope, source_of, in_budget, answer);
        self.dispatch(admitted);
    }

    fn done(&self) -> bool {
        self.crowded
            || self.stop.stopped()
            || self
                .listed
                .as_ref()
                .is_some_and(|(_, ended)| ended.load(Ordering::Relaxed))
            || self.outdated()
    }
}

/// What to log of `text`, which did not read as a command: the start of it and
/// of the error, which can quote what was sent at any length.
fn unread(e: &impl std::fmt::Display, text: &str) -> String {
    let start = |s: &str| crate::helpers::truncate_bytes(s, 200).to_owned();
    format!("({}): {}", start(&e.to_string()), start(text))
}

/// What a command from the network comes to here.
enum Admitted {
    Levels(bool, Option<crate::remote::acks::Pending>),
    Command(
        LinkCommand,
        crate::remote::link::CommandSource,
        Option<crate::remote::acks::Pending>,
    ),
    /// Refused, or a repeat already answered.
    Neither,
}

/// Admit a command from the network: checked against how many this device takes
/// at once (`in_budget`), and then against what it lets the network do (`full`
/// control or a stranger's set), before its id is taken, so a refused command is
/// answered and leaves the id free. A stranger who has seen one of this
/// person's ids then cannot spend it ahead of the real command, and one sending
/// without pause cannot have ids remembered without end.
fn admit(
    mut envelope: Envelope,
    source_of: impl FnOnce(&LinkCommand) -> Option<crate::remote::link::CommandSource>,
    in_budget: impl FnOnce(&mut LinkCommand) -> bool,
    answer: impl FnOnce(u64, AckOutcome) + Send + 'static,
) -> Admitted {
    if !in_budget(&mut envelope.command) {
        log::warn!("nearby: commands arriving too fast; refused");
        if let Some(ack) = envelope.ack {
            answer(
                ack,
                AckOutcome::Failed {
                    error: "too many commands at once".into(),
                },
            );
        }
        return Admitted::Neither;
    }
    let source = match &envelope.command {
        LinkCommand::WatchLevels { .. } => None,
        cmd => match source_of(cmd) {
            Some(source) => Some(source),
            None => {
                log::warn!("nearby: refused {}", cmd.kind());
                if let Some(ack) = envelope.ack {
                    answer(
                        ack,
                        AckOutcome::Refused {
                            reason: "not allowed from this network".into(),
                        },
                    );
                }
                return Admitted::Neither;
            }
        },
    };
    let Some((command, pending)) = crate::remote::acks::take(envelope, answer) else {
        return Admitted::Neither;
    };
    match (command, source) {
        (LinkCommand::WatchLevels { on }, _) => Admitted::Levels(on, pending),
        (cmd, Some(source)) => Admitted::Command(cmd, source, pending),
        (_, None) => Admitted::Neither,
    }
}

/// Whether devices on the network may choose this one's output, preset and
/// volume and move its music anywhere, rather than only play: this device's
/// setting, Full control unless set otherwise.
fn full_control() -> bool {
    crate::config::Config::cached().devices.nearby_control == crate::config::NearbyControl::Full
}

/// What a device on the network, which may belong to anyone, is told: what is
/// playing and the queue, and under `full` control the outputs too, which it
/// may then choose from.
fn for_the_network(state: LinkState, full: bool) -> LinkState {
    if full {
        return state;
    }
    LinkState {
        outputs: None,
        downloads: Vec::new(),
        ..state
    }
}

/// The longest message a nearby connection carries: much less for a stranger.
///
/// The two ends may see each other differently. A share is listed to the
/// grantee's devices alone, so the shared device takes them for strangers while
/// they know it. Anything this device knows may send it a long message, and
/// only the account's own devices, which know this one too, are sent one.
fn longest(known: bool) -> usize {
    if known { MAX_MESSAGE } else { STRANGER_MESSAGE }
}

/// `state` cut to be sent in a message of `max` bytes: its downloads go first,
/// then as much of the queue's far end as it takes.
fn fit(mut state: LinkState, max: usize) -> LinkState {
    let long = |state: &LinkState| {
        // The report's tag, and room to spare.
        serde_json::to_string(state).is_ok_and(|text| text.len() + 64 > max)
    };
    if long(&state) {
        state.downloads.clear();
    }
    while !state.queue.is_empty() && long(&state) {
        state.queue.truncate(state.queue.len() / 2);
    }
    state
}

// --- The connecting end -----------------------------------------------------

const RETRY_MIN: Duration = Duration::from_secs(2);
const RETRY_MAX: Duration = Duration::from_secs(60);
const SERVED_LONG_ENOUGH: Duration = Duration::from_secs(30);

fn spawn_dialer(r: &mut Running, key: String, addr: String) {
    let Some(stop) = Stop::new() else { return };
    let addr = Arc::new(Mutex::new(addr));
    let redial = Arc::new(AtomicBool::new(false));
    r.dialers.insert(
        key.clone(),
        Dialer {
            stop: stop.clone(),
            addr: addr.clone(),
            redial: redial.clone(),
        },
    );
    {
        let mut found = FOUND.lock();
        if !found.iter().any(|(k, _)| *k == key) {
            // Typed in: listed under the address until it says who it is.
            found.push((
                key.clone(),
                Found {
                    name: addr.lock().clone(),
                    bonjour: None,
                    id: None,
                    platform: None,
                    server: None,
                    problem: None,
                },
            ));
        }
    }
    devices::touch();
    let _ = std::thread::Builder::new()
        .name("koan-nearby-dial".into())
        .spawn(move || dial(key, addr, stop, redial));
}

/// Stay connected to `addr` until stopped, or until it turns out to be this
/// device.
fn dial(key: String, at: Arc<Mutex<String>>, stop: Arc<Stop>, redial: Arc<AtomicBool>) {
    let mut wait = RETRY_MIN;
    let mut reached = false;
    while !stop.stopped() {
        let addr = at.lock().clone();
        let mut served = false;
        let started = Instant::now();
        let held = FOUND
            .lock()
            .iter()
            .find(|(k, _)| *k == key)
            .and_then(|(_, f)| f.id.clone())
            .is_some_and(|id| held_id(&id));
        if held {
            // Until `release` redials it, or the dialer is stopped.
            let mut fds = [libc::pollfd {
                fd: stop.waker_fd(),
                events: libc::POLLIN,
                revents: 0,
            }];
            // SAFETY: a live array of the length given.
            unsafe { libc::poll(fds.as_mut_ptr(), 1, -1) };
            stop.drain();
            redial.store(false, Ordering::Relaxed);
            wait = RETRY_MIN;
            continue;
        }
        let me = proof::identity();
        match connect(&addr, me.as_deref()) {
            Ok(Opened {
                mut socket,
                fd,
                key: peer_key,
            }) => {
                let Ok(waker) = Waker::new() else { return };
                stop.also_wake(&waker);
                let mut session = Controlling {
                    stop: &stop,
                    waker: waker.clone(),
                    key: &key,
                    addr: &addr,
                    me: devices::this_id(),
                    peer_key,
                    mine: me.map(|me| me.public.clone()).unwrap_or_default(),
                    id: None,
                    this_device: false,
                    duplicate: false,
                    unproven: false,
                    proven: None,
                    pending: Vec::new(),
                };
                let result = wire::drive(&mut socket, fd, &waker, &mut session);
                // It answered with a hello: it is on this network, even if it
                // was hung up on as a duplicate of a connection it made here.
                reached |= session.id.is_some();
                if session.outdated() {
                    // Dialled again at once, for what each end is now.
                    redial.store(true, Ordering::Relaxed);
                    stop.waker.wake();
                }
                served = session
                    .id
                    .take()
                    .inspect(|id| {
                        if let Some(conns) = CONNS.lock().as_mut() {
                            conns.remove(id);
                        }
                        devices::nearby_gone(id);
                        // A dialer that found this device already served has been
                        // backing off; it is wanted now.
                        redial_device(id, &key);
                    })
                    .is_some()
                    && started.elapsed() >= SERVED_LONG_ENOUGH;
                if session.this_device {
                    retire(&key, &stop);
                    return;
                }
                if let Err(e) = result {
                    log::info!("nearby: {addr}: {e}");
                }
            }
            Err(e) => {
                log::debug!("nearby: {addr}: {e}");
                if locally_refused(&e) {
                    set_blocked(true);
                }
                note(&key, Some(explain(&e)));
            }
        }
        if wait >= RETRY_MAX && !reached && unannounced(&key) {
            log::debug!("nearby: {addr}: not here; dialled again when announced");
            retire(&key, &stop);
            return;
        }
        let mut fds = [libc::pollfd {
            fd: stop.waker_fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        // SAFETY: a live array of the length given.
        unsafe { libc::poll(fds.as_mut_ptr(), 1, wait.as_millis() as i32) };
        stop.drain();
        wait = next_wait(wait, served, redial.swap(false, Ordering::Relaxed));
    }
}

/// A device dialled only because an earlier run reached it, which Bonjour has
/// not announced, on a network where Bonjour has announced another device this
/// run. A network that filters mDNS announces nothing, and there, as where
/// there is no Bonjour at all, a remembered device is dialled for as long as it
/// is remembered.
fn unannounced(key: &str) -> bool {
    cfg!(any(target_vendor = "apple", target_os = "android"))
        && HEARD_BONJOUR.load(Ordering::Relaxed)
        && key.starts_with("id:")
        && FOUND
            .lock()
            .iter()
            .find(|(k, _)| k == key)
            .is_some_and(|(_, f)| f.bonjour.is_none())
}

/// Bonjour has announced a device other than this one since the process
/// started: it works on this network.
static HEARD_BONJOUR: AtomicBool = AtomicBool::new(false);

/// The dialer `stop` belongs to has finished: take it and its listing down,
/// unless another has replaced it under `key` since.
fn retire(key: &str, stop: &Arc<Stop>) {
    if let Some(r) = RUNNING.lock().as_mut()
        && r.dialers
            .get(key)
            .is_some_and(|d| Arc::ptr_eq(&d.stop, stop))
    {
        r.dialers.remove(key);
        FOUND.lock().retain(|(k, _)| k != key);
    }
    devices::touch();
}

/// How long to wait before dialling again.
///
/// Only a connection that served, for `SERVED_LONG_ENOUGH`, starts the backoff
/// over. A device already connected another way answers every dial and is hung
/// up on, and one that keeps dropping out answers and is gone again; resetting
/// on either would dial it every few seconds for as long as both are awake.
fn next_wait(wait: Duration, served: bool, redialed: bool) -> Duration {
    if redialed {
        RETRY_MIN
    } else if served {
        RETRY_MIN * 2
    } else {
        (wait * 2).min(RETRY_MAX)
    }
}

fn connect(addr: &str, me: Option<&Identity>) -> Result<Opened, String> {
    let host_port = if addr
        .rsplit_once(':')
        .is_some_and(|(_, p)| p.parse::<u16>().is_ok())
        && !addr.ends_with(']')
    {
        addr.to_string()
    } else {
        format!("{addr}:{DEVICES_PORT}")
    };
    let me = me.ok_or("no key to present")?;
    let targets = host_port.to_socket_addrs().map_err(|e| e.to_string())?;
    let mut last = "no address".to_string();
    for target in targets {
        match nearby_tls::dial(&target, &host_port, me, HANDSHAKE) {
            Ok(opened) => return Ok(opened),
            Err(Unreached::Connect(e)) => last = e,
            Err(Unreached::After(e)) => return Err(e),
        }
    }
    Err(last)
}

struct Controlling<'a> {
    stop: &'a Arc<Stop>,
    waker: Arc<Waker>,
    /// Which entry of `FOUND` this connection is for.
    key: &'a str,
    /// Where it was reached, remembered for the next run.
    addr: &'a str,
    /// This device's id.
    me: Option<String>,
    /// The key the listener proved it holds, over TLS.
    peer_key: Option<String>,
    /// The key this device proved it holds, on the same connection.
    mine: String,
    /// The device the listener is, once taken for it.
    id: Option<String>,
    this_device: bool,
    /// Already connected to this device another way: announced and typed in.
    duplicate: bool,
    /// It says it is a device this one knows, and did not prove it.
    unproven: bool,
    /// Who the listener proved to be, if it proved anything.
    proven: Option<Peer>,
    /// What to say to it before any command.
    pending: Vec<String>,
}

impl wire::Session for Controlling<'_> {
    fn max_message(&self) -> Option<usize> {
        Some(longest(self.proven.is_some()))
    }

    fn outgoing(&mut self) -> Vec<String> {
        let mut out = std::mem::take(&mut self.pending);
        let Some(id) = &self.id else {
            return out;
        };
        let commands = {
            let mut conns = CONNS.lock();
            let Some(conn) = conns.as_mut().and_then(|c| c.get_mut(id)) else {
                return out;
            };
            std::mem::take(&mut conn.outbox)
        };
        let longest = longest(self.proven == Some(Peer::Own));
        for envelope in commands {
            let Ok(text) = serde_json::to_string(&envelope) else {
                continue;
            };
            if text.len() <= longest {
                out.push(text);
                continue;
            }
            // Sent, it would only end the connection.
            log::warn!("nearby: a command too long for {id}; not sent");
            if let Some(ack) = envelope.ack {
                let error = "more tracks than that device takes from here at once".into();
                crate::remote::acks::resolve(ack, id, AckOutcome::Failed { error });
            }
        }
        out
    }

    fn incoming(&mut self, text: &str) {
        self.report(text);
    }

    fn done(&self) -> bool {
        self.this_device
            || self.duplicate
            || self.unproven
            || self.stop.stopped()
            || self.id.as_deref().is_some_and(held_id)
            || self.outdated()
    }
}

impl Controlling<'_> {
    /// Whether the listener is no longer what it was taken for, or this device
    /// no longer who it said it was: see `Serving::outdated`.
    fn outdated(&self) -> bool {
        let Some(id) = &self.id else { return false };
        let key = self.peer_key.as_deref();
        key.is_some() && !still_mine(&self.mine)
            || !stands_for(id, key)
            || key.and_then(|key| proof::listed(id, key)) != self.proven
    }

    /// The listener's id, if what it reports can still be taken as that
    /// device's: see `stands_for`.
    fn vouched(&self) -> Option<&str> {
        let id = self.id.as_deref()?;
        let vouched = stands_for(id, self.peer_key.as_deref());
        if !vouched {
            log::debug!("nearby: a report from {id}, which has not proved it is; ignored");
        }
        vouched.then_some(id)
    }

    fn report(&mut self, text: &str) {
        let known = self.proven.is_some();
        match parse(known, || serde_json::from_str::<LinkReport>(text)) {
            Ok(LinkReport::Hello(hello)) => {
                // Said once. A listener that changes its mind is nobody's.
                if self.id.is_some() {
                    log::warn!("nearby: {} said again who it is; hung up", self.addr);
                    self.unproven = true;
                    return;
                }
                set_blocked(false);
                let key = self.peer_key.as_deref();
                let my_id = self.me.as_deref() == Some(hello.id.as_str());
                // By its key too: anyone can give this device's id, to have it
                // stop dialling where another one is.
                if my_id && key == Some(self.mine.as_str()) {
                    self.this_device = true;
                    return;
                }
                // Before it is given the device's place, which would keep the
                // device itself out of it.
                if my_id || !stands_for(&hello.id, key) {
                    log::info!(
                        "nearby: {} says it is {}, and has not proved it; hung up",
                        self.addr,
                        hello.id
                    );
                    note(self.key, Some("Has not proved which device it is".into()));
                    self.unproven = true;
                    return;
                }
                let proven = key.and_then(|key| proof::listed(&hello.id, key));
                let mut guard = CONNS.lock();
                let conns = guard.get_or_insert_with(HashMap::new);
                // Found twice: the first connection serves, and this one hangs
                // up and tries again later, in case that one has gone by then.
                if conns.contains_key(&hello.id) {
                    self.duplicate = true;
                    return;
                }
                conns.insert(
                    hello.id.clone(),
                    Conn {
                        outbox: Vec::new(),
                        waker: self.waker.clone(),
                        key: self.peer_key.clone(),
                        proven: proven.clone(),
                        addr: self.addr.to_string(),
                        since: chrono::Utc::now().timestamp(),
                    },
                );
                drop(guard);
                log::info!(
                    "nearby: found {} ({}); it proved itself: {proven:?}",
                    hello.name,
                    hello.platform
                );
                self.id = Some(hello.id.clone());
                self.proven = proven;
                // Over a plain connection there is no key for the id to go
                // with, and an older app would not know the frame.
                if self.peer_key.is_some()
                    && let Some(id) = self.me.clone()
                {
                    self.pending
                        .extend(serde_json::to_string(&DiallerFrame::Hello { id }));
                }
                {
                    let mut found = FOUND.lock();
                    if let Some((_, f)) = found.iter_mut().find(|(k, _)| k == self.key) {
                        f.id = Some(hello.id.clone());
                        f.platform = Some(hello.platform.clone());
                        f.problem = None;
                    }
                }
                devices::nearby_hello(hello, self.addr);
            }
            Ok(LinkReport::State(state)) => {
                if let Some(id) = self.vouched() {
                    devices::nearby_state(id, state);
                }
            }
            Ok(LinkReport::Levels { f }) => {
                if let Some(id) = self.vouched() {
                    crate::remote::levels::remote().received(id, f);
                }
            }
            Ok(LinkReport::Ack { ack, outcome }) => {
                if let Some(id) = self.vouched() {
                    crate::remote::acks::resolve(ack, id, outcome);
                }
            }
            Ok(_) => {}
            Err(e) => log::debug!("nearby: not a report ({e})"),
        }
    }
}

/// Whether the listener that says it is `id`, and proved it holds `key`, can be
/// taken for that device: given its place, sent commands meant for it, and
/// believed about it. Anyone can give any id, so one this device knows takes
/// proof.
fn stands_for(id: &str, key: Option<&str>) -> bool {
    let proven = key.and_then(|key| proof::listed(id, key));
    proven_as_listed(
        devices::listed_owner(id),
        proof::lists_id(id),
        proof::own_id(id),
        proven.as_ref(),
    )
}

/// One of the account's devices (`listed` is `Some(None)`) or one shared with
/// it (`Some(Some(owner))`) must have proved it is that device, under that
/// account; so must one the server lists no device for but has a key of
/// (`keyed`). An id with a key of the account's own (`own`) is that device's,
/// whatever the list of devices says: another account can share a device under
/// the same id. A stranger's word is all there is of a stranger.
fn proven_as_listed(
    listed: Option<Option<String>>,
    keyed: bool,
    own: bool,
    proven: Option<&Peer>,
) -> bool {
    match listed {
        _ if own => proven == Some(&Peer::Own),
        None => proven.is_some() || !keyed,
        Some(None) => proven == Some(&Peer::Own),
        Some(Some(owner)) => matches!(proven, Some(Peer::Shared(o)) if *o == owner),
    }
}

/// This device's announcement for as long as the listener holds it.
#[cfg(any(target_vendor = "apple", target_os = "android"))]
struct Announced;

#[cfg(any(target_vendor = "apple", target_os = "android"))]
impl Announced {
    fn new(port: u16, identity: &crate::remote::link::LinkIdentity) -> Self {
        *ADVERT.lock() = discovery::advertise(port, identity, &announced_server());
        Self
    }
}

#[cfg(any(target_vendor = "apple", target_os = "android"))]
impl Drop for Announced {
    fn drop(&mut self) {
        *ADVERT.lock() = None;
    }
}

#[cfg(any(target_vendor = "apple", target_os = "android"))]
fn announced(
    name: String,
    host: String,
    port: u16,
    id: Option<String>,
    platform: Option<String>,
    server: Option<String>,
) {
    // A resolve that finished after browsing was paused.
    if !crate::quiet::awake() || id.is_some() && id == devices::this_id() {
        return;
    }
    set_blocked(false);
    HEARD_BONJOUR.store(true, Ordering::Relaxed);
    let key = match &id {
        Some(id) => format!("id:{id}"),
        None => format!("bonjour:{name}"),
    };
    let addr = format!("{}:{port}", host.trim_end_matches('.'));
    // Held throughout, so nearby turned off while this resolved cannot be
    // followed by a dialer started here.
    let mut running = RUNNING.lock();
    let Some(r) = running.as_mut().filter(|r| !r.off) else {
        return;
    };
    // Each device announced gets a thread and a socket; names cost whoever
    // announces them nothing.
    if !r.dialers.contains_key(&key) && r.dialers.len() >= MAX_DIALERS {
        log::warn!("nearby: {MAX_DIALERS} devices already; {name} ignored");
        return;
    }
    {
        let mut found = FOUND.lock();
        let problem = found
            .iter()
            .find(|(k, _)| *k == key)
            .and_then(|(_, f)| f.problem.clone());
        found.retain(|(k, _)| *k != key);
        found.push((
            key.clone(),
            Found {
                name: name.clone(),
                bonjour: Some(name),
                id,
                platform,
                server: server.filter(|s| !s.is_empty()),
                problem,
            },
        ));
    }
    devices::touch();
    match r.dialers.get(&key) {
        // Already dialled, from a previous run's address or an earlier
        // announcement: dial where it is now, and now rather than when the
        // backoff runs out.
        Some(d) => {
            *d.addr.lock() = addr;
            d.redial();
        }
        None => spawn_dialer(r, key, addr),
    }
}

/// Far past any household.
#[cfg(any(target_vendor = "apple", target_os = "android"))]
const MAX_DIALERS: usize = 64;

#[cfg(any(target_vendor = "apple", target_os = "android"))]
fn lost(name: &str) {
    let key = {
        let mut found = FOUND.lock();
        let key = found
            .iter()
            .find(|(_, f)| f.bonjour.as_deref() == Some(name))
            .map(|(k, _)| k.clone());
        if let Some(k) = &key {
            found.retain(|(kk, _)| kk != k);
        }
        key
    };
    let Some(key) = key else { return };
    devices::touch();
    if let Some(r) = RUNNING.lock().as_mut()
        && let Some(d) = r.dialers.remove(&key)
    {
        d.stop.stop();
    }
}

/// How this device announces itself and finds others: Bonjour through the
/// system's responder on Apple platforms, Android's `NsdManager` through the
/// app (`nsd`).
#[cfg(target_vendor = "apple")]
use bonjour as discovery;
#[cfg(target_os = "android")]
use nsd as discovery;

/// Android's half of discovery: `NsdManager`, which only the app can reach.
///
/// The engine says what it wants (announce this device, browse or not) and
/// the app's [`Host`] does it; what the app finds comes back through `found`
/// and `gone`, which go where Bonjour's answers go on Apple platforms. Wanted
/// state is kept here, so a host given after the engine started catches up.
// Built everywhere for its tests: what it keeps wanted is plain logic.
#[cfg(any(target_os = "android", test))]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub mod nsd {
    use std::sync::Arc;

    use parking_lot::Mutex;

    use crate::remote::link::LinkIdentity;

    /// The app's `NsdManager`. Called with this module's lock held, so calls
    /// arrive in the order the engine made them; it must not call back into
    /// the engine before returning.
    pub trait Host: Send + Sync {
        /// Register this device as `name` on `port` with these TXT entries,
        /// replacing any registration before it.
        fn advertise(&self, name: &str, port: u16, txt: Vec<(String, String)>);
        fn withdraw(&self);
        /// Discover and resolve `_koan._tcp` services until `pause`, starting
        /// over if it already is.
        fn browse(&self);
        fn pause(&self);
    }

    /// A registration: the name, the port and the TXT entries.
    type Registration = (String, u16, Vec<(String, String)>);

    /// What the engine wants, and the host that does it once there is one.
    #[derive(Default)]
    struct State {
        host: Option<Arc<dyn Host>>,
        /// This device's announcement while it should be made, and which
        /// `Advert` asked for it.
        advert: Option<(u64, Registration)>,
        adverts: u64,
        browsing: bool,
        /// Paused before browsing began, as Bonjour's browse can be.
        paused: bool,
    }

    static STATE: Mutex<State> = Mutex::new(State {
        host: None,
        advert: None,
        adverts: 0,
        browsing: false,
        paused: false,
    });

    /// Install the app's host, and have it do what is already wanted.
    pub fn set_host(host: Arc<dyn Host>) {
        let mut state = STATE.lock();
        if let Some((_, (name, port, txt))) = &state.advert {
            host.advertise(name, *port, txt.clone());
        }
        if state.browsing {
            host.browse();
        }
        state.host = Some(host);
    }

    /// This device's registration; withdrawn when dropped, unless another has
    /// replaced it since.
    pub struct Advert(u64);

    impl Drop for Advert {
        fn drop(&mut self) {
            let mut state = STATE.lock();
            if state.advert.as_ref().is_some_and(|(n, _)| *n == self.0) {
                state.advert = None;
                if let Some(h) = &state.host {
                    h.withdraw();
                }
            }
        }
    }

    /// The TXT entries this device is announced with: what Bonjour's
    /// announcement carries, entry for entry.
    pub(crate) fn txt(identity: &LinkIdentity, server: &str) -> Vec<(String, String)> {
        let mut txt = vec![
            ("id".to_string(), identity.device_id.clone()),
            ("platform".to_string(), identity.platform.clone()),
        ];
        if !server.is_empty() {
            txt.push(("server".to_string(), server.to_string()));
        }
        txt
    }

    /// Announce this device, as Bonjour's `advertise` does.
    pub fn advertise(port: u16, identity: &LinkIdentity, server: &str) -> Option<Advert> {
        let txt = txt(identity, server);
        let mut state = STATE.lock();
        state.adverts += 1;
        let n = state.adverts;
        if let Some(h) = &state.host {
            h.advertise(&identity.name, port, txt.clone());
        }
        state.advert = Some((n, (identity.name.clone(), port, txt)));
        Some(Advert(n))
    }

    /// Browse afresh: what a network change or a return to the foreground
    /// asks for. Ends a pause.
    pub fn restart() {
        let mut state = STATE.lock();
        state.paused = false;
        state.browsing = true;
        if let Some(h) = &state.host {
            h.browse();
        }
    }

    pub fn pause() {
        let mut state = STATE.lock();
        state.paused = true;
        state.browsing = false;
        if let Some(h) = &state.host {
            h.pause();
        }
    }

    /// Where Bonjour starts its browsing thread: here the app browses, so this
    /// only says to, unless browsing was paused first.
    pub fn browse_forever() {
        if !STATE.lock().paused {
            restart();
        }
    }

    /// A device the app resolved: `host` an address, the TXT entries as read.
    #[cfg(target_os = "android")]
    pub fn found(name: String, host: String, port: u16, txt: Vec<(String, String)>) {
        if !STATE.lock().browsing {
            return;
        }
        let entry = |key: &str| txt.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone());
        super::announced(
            name,
            host,
            port,
            entry("id"),
            entry("platform"),
            entry("server"),
        );
    }

    /// A device whose service the app saw go.
    #[cfg(target_os = "android")]
    pub fn gone(name: &str) {
        super::lost(name);
    }

    /// The system refused the app the local network, or let it back on.
    #[cfg(target_os = "android")]
    pub fn blocked(blocked: bool) {
        super::set_blocked(blocked);
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[derive(Default)]
        struct Recording(Mutex<Vec<String>>);

        impl Host for Recording {
            fn advertise(&self, name: &str, port: u16, txt: Vec<(String, String)>) {
                self.0
                    .lock()
                    .push(format!("advertise {name} {port} {}", txt.len()));
            }
            fn withdraw(&self) {
                self.0.lock().push("withdraw".into());
            }
            fn browse(&self) {
                self.0.lock().push("browse".into());
            }
            fn pause(&self) {
                self.0.lock().push("pause".into());
            }
        }

        #[test]
        fn a_host_given_late_does_what_was_wanted_before_it() {
            let identity = LinkIdentity {
                name: "Pixel".into(),
                platform: "android".into(),
                device_id: "d1".into(),
                files: "",
            };
            // The engine starts, paused, then announces and browses, all
            // before the app has given its host.
            pause();
            browse_forever();
            let advert = advertise(5626, &identity, "https://koan.example");
            restart();

            let host = Arc::new(Recording::default());
            set_host(host.clone());
            assert_eq!(
                *host.0.lock(),
                ["advertise Pixel 5626 3", "browse"],
                "caught up: announced with id, platform and server, and browsing"
            );

            let replacement = advertise(5626, &identity, "");
            drop(advert);
            assert_eq!(
                host.0.lock()[2..],
                ["advertise Pixel 5626 2"],
                "dropping a replaced registration leaves its replacement"
            );

            drop(replacement);
            pause();
            browse_forever();
            assert_eq!(
                host.0.lock()[3..],
                ["withdraw", "pause"],
                "a pause before browsing starts holds"
            );
        }
    }
}

/// Bonjour through the system's own responder (`dns_sd`), which is what iOS
/// allows an app without the multicast entitlement.
#[cfg(target_vendor = "apple")]
pub(crate) mod bonjour {
    use std::ffi::{CStr, CString, c_char, c_void};

    use crate::remote::link::LinkIdentity;

    type Ref = *mut c_void;
    type BrowseReply =
        extern "C" fn(Ref, u32, u32, i32, *const c_char, *const c_char, *const c_char, *mut c_void);
    type ResolveReply = extern "C" fn(
        Ref,
        u32,
        u32,
        i32,
        *const c_char,
        *const c_char,
        u16,
        u16,
        *const u8,
        *mut c_void,
    );

    unsafe extern "C" {
        fn DNSServiceRegister(
            sd: *mut Ref,
            flags: u32,
            interface: u32,
            name: *const c_char,
            regtype: *const c_char,
            domain: *const c_char,
            host: *const c_char,
            port: u16,
            txt_len: u16,
            txt: *const c_void,
            callback: *const c_void,
            context: *mut c_void,
        ) -> i32;
        fn DNSServiceBrowse(
            sd: *mut Ref,
            flags: u32,
            interface: u32,
            regtype: *const c_char,
            domain: *const c_char,
            callback: BrowseReply,
            context: *mut c_void,
        ) -> i32;
        fn DNSServiceResolve(
            sd: *mut Ref,
            flags: u32,
            interface: u32,
            name: *const c_char,
            regtype: *const c_char,
            domain: *const c_char,
            callback: ResolveReply,
            context: *mut c_void,
        ) -> i32;
        fn DNSServiceRefSockFD(sd: Ref) -> i32;
        fn DNSServiceProcessResult(sd: Ref) -> i32;
        fn DNSServiceRefDeallocate(sd: Ref);
    }

    const FLAG_ADD: u32 = 0x2;

    /// This device, announced for as long as it is held.
    pub struct Advert(Ref);

    // SAFETY: the reference is only deallocated, once, from whichever thread
    // drops it; dns_sd allows that.
    unsafe impl Send for Advert {}

    impl Drop for Advert {
        fn drop(&mut self) {
            // SAFETY: a reference DNSServiceRegister returned, freed once.
            unsafe { DNSServiceRefDeallocate(self.0) };
        }
    }

    /// `server` is the address it is signed in to, announced so that a device
    /// not signed in yet can offer it; empty, it is left out.
    pub fn advertise(port: u16, identity: &LinkIdentity, server: &str) -> Option<Advert> {
        let name = CString::new(identity.name.as_str()).ok()?;
        let regtype = CString::new(super::SERVICE).ok()?;
        let mut pairs = vec![
            ("id", identity.device_id.as_str()),
            ("platform", identity.platform.as_str()),
        ];
        if !server.is_empty() {
            pairs.push(("server", server));
        }
        let txt = txt_record(&pairs);
        let mut sd: Ref = std::ptr::null_mut();
        // SAFETY: every pointer is live for the call; a null callback is
        // allowed, and the responder renames on a conflict by itself.
        let err = unsafe {
            DNSServiceRegister(
                &mut sd,
                0,
                0,
                name.as_ptr(),
                regtype.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                port.to_be(),
                txt.len() as u16,
                txt.as_ptr().cast(),
                std::ptr::null(),
                std::ptr::null_mut(),
            )
        };
        if err != 0 {
            log::warn!("nearby: cannot announce this device ({err})");
            if err == POLICY_DENIED {
                super::set_blocked(true);
            }
            return None;
        }
        Some(Advert(sd))
    }

    fn txt_record(pairs: &[(&str, &str)]) -> Vec<u8> {
        let mut out = Vec::new();
        for (k, v) in pairs {
            let entry = format!("{k}={v}");
            let bytes = &entry.as_bytes()[..entry.len().min(255)];
            out.push(bytes.len() as u8);
            out.extend_from_slice(bytes);
        }
        out
    }

    fn txt_value(txt: &[u8], key: &str) -> Option<String> {
        let mut rest = txt;
        while let Some((&len, tail)) = rest.split_first() {
            let (entry, next) = tail.split_at((len as usize).min(tail.len()));
            if let Some(v) = std::str::from_utf8(entry)
                .ok()
                .and_then(|e| e.strip_prefix(key))
                .and_then(|e| e.strip_prefix('='))
            {
                return Some(v.to_string());
            }
            rest = next;
        }
        None
    }

    struct Seen {
        add: bool,
        interface: u32,
        name: CString,
        regtype: CString,
        domain: CString,
    }

    /// What one browse has heard since it last looked: the context its
    /// `on_browse` callbacks are given, so no browse reads another's error.
    #[derive(Default)]
    struct Browsed {
        seen: Vec<Seen>,
        err: i32,
    }

    /// A browse's `Browsed`, on the heap and reached only through one raw
    /// pointer: the callbacks write through it while the browse reads between
    /// them, and a reference held across the two would alias the callbacks'.
    struct Context(*mut Browsed);

    impl Context {
        fn new() -> Self {
            Self(Box::into_raw(Box::default()))
        }

        fn ptr(&self) -> *mut c_void {
            self.0.cast()
        }

        /// Between callbacks: every one runs inside `DNSServiceProcessResult`
        /// on the browsing thread, so none is running while this is held.
        fn get(&mut self) -> &mut Browsed {
            // SAFETY: from `Box::into_raw`, freed only on drop; see above for
            // why nothing else reaches it meanwhile.
            unsafe { &mut *self.0 }
        }
    }

    impl Drop for Context {
        fn drop(&mut self) {
            // SAFETY: from `Box::into_raw`, freed once. Its browse is
            // deallocated before this drops, so no callback follows.
            drop(unsafe { Box::from_raw(self.0) });
        }
    }

    extern "C" fn on_browse(
        _: Ref,
        flags: u32,
        interface: u32,
        err: i32,
        name: *const c_char,
        regtype: *const c_char,
        domain: *const c_char,
        context: *mut c_void,
    ) {
        // SAFETY: the context is the `Browsed` the browse passed, alive for
        // the call to DNSServiceProcessResult that runs this; the strings are
        // the responder's, valid for this callback.
        unsafe {
            let browsed = &mut *(context as *mut Browsed);
            if err != 0 {
                browsed.err = err;
                return;
            }
            if name.is_null() || regtype.is_null() || domain.is_null() {
                return;
            }
            browsed.seen.push(Seen {
                add: flags & FLAG_ADD != 0,
                interface,
                name: CStr::from_ptr(name).to_owned(),
                regtype: CStr::from_ptr(regtype).to_owned(),
                domain: CStr::from_ptr(domain).to_owned(),
            });
        }
    }

    /// What the responder answers when the system has not let this app onto
    /// the local network.
    const POLICY_DENIED: i32 = -65570;

    static RESTART: std::sync::OnceLock<std::sync::Arc<crate::remote::wire::Waker>> =
        std::sync::OnceLock::new();
    static RESTART_ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    static PAUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// Browse afresh: after iOS suspended the app its connection to the
    /// responder may be gone, and a live one says nothing new until
    /// something changes. Ends a pause.
    pub fn restart() {
        PAUSED.store(false, std::sync::atomic::Ordering::Relaxed);
        RESTART_ASKED.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(w) = RESTART.get() {
            w.wake();
        }
    }

    /// Stop browsing until `restart`.
    pub fn pause() {
        PAUSED.store(true, std::sync::atomic::Ordering::Relaxed);
        RESTART_ASKED.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(w) = RESTART.get() {
            w.wake();
        }
    }

    /// Browse for the life of the process, starting again whenever the
    /// responder drops the browse or `restart` is asked for.
    pub fn browse_forever() {
        let Ok(waker) = crate::remote::wire::Waker::new() else {
            return;
        };
        let _ = RESTART.set(waker.clone());
        // Browses that failed in a row, and the last failure said: a browse
        // the system refuses (Local Network not allowed) fails every time,
        // and is tried again less and less often rather than every two
        // seconds for as long as the app runs, with a line in the log each
        // time. `restart` (the app coming forward, the network changing)
        // tries at once whatever the wait.
        let mut failures = 0u32;
        let mut said: Option<String> = None;
        loop {
            while PAUSED.load(std::sync::atomic::Ordering::Relaxed) {
                let mut fds = [libc::pollfd {
                    fd: waker.read_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                }];
                // SAFETY: a live array of the length given.
                unsafe { libc::poll(fds.as_mut_ptr(), 1, -1) };
                waker.drain();
            }
            let began = std::time::Instant::now();
            match browse_once(&waker) {
                Ok(()) => {
                    failures = 0;
                    said = None;
                }
                Err(e) => {
                    // One that browsed a good while before it failed starts
                    // the waits afresh.
                    if began.elapsed() > BROWSE_HEALTHY {
                        failures = 0;
                    }
                    failures += 1;
                    if said.as_deref() != Some(e.as_str()) {
                        log::warn!("nearby: browsing stopped: {e}");
                        said = Some(e);
                    }
                }
            }
            let mut fds = [libc::pollfd {
                fd: waker.read_fd(),
                events: libc::POLLIN,
                revents: 0,
            }];
            if !RESTART_ASKED.load(std::sync::atomic::Ordering::Relaxed) {
                let wait = browse_retry(failures).as_millis() as i32;
                // SAFETY: a live array of the length given.
                unsafe { libc::poll(fds.as_mut_ptr(), 1, wait) };
            }
            waker.drain();
        }
    }

    /// How long a browse must have run for its failure to count as the
    /// first.
    const BROWSE_HEALTHY: std::time::Duration = std::time::Duration::from_secs(60);

    /// The wait before browsing again after `failures` failures in a row:
    /// two seconds, doubling to five minutes.
    fn browse_retry(failures: u32) -> std::time::Duration {
        let doublings = failures.saturating_sub(1).min(8);
        (std::time::Duration::from_secs(2) * 2u32.pow(doublings))
            .min(std::time::Duration::from_secs(300))
    }

    fn browse_once(waker: &crate::remote::wire::Waker) -> Result<(), String> {
        use std::sync::atomic::Ordering;
        RESTART_ASKED.store(false, Ordering::Relaxed);
        let regtype = CString::new(super::SERVICE).map_err(|e| e.to_string())?;
        let mut browsed = Context::new();
        let mut interfaces: std::collections::HashMap<String, usize> = Default::default();
        // What was announced before this browse began: anything not announced
        // again shortly is gone, withdrawn while this app was not looking.
        let mut unconfirmed: std::collections::HashSet<String> = super::FOUND
            .lock()
            .iter()
            .filter_map(|(_, f)| f.bonjour.clone())
            .collect();
        let settle = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let mut sd: Ref = std::ptr::null_mut();
        // SAFETY: `browsed` outlives the reference, which is deallocated
        // before this returns.
        let err = unsafe {
            DNSServiceBrowse(
                &mut sd,
                0,
                0,
                regtype.as_ptr(),
                std::ptr::null(),
                on_browse,
                browsed.ptr(),
            )
        };
        if err != 0 {
            super::set_blocked(err == POLICY_DENIED);
            return Err(format!("cannot browse ({err})"));
        }
        let finish = |sd: Ref, result: Result<(), String>| {
            // SAFETY: the reference DNSServiceBrowse returned, freed once.
            unsafe { DNSServiceRefDeallocate(sd) };
            result
        };
        // SAFETY: a live reference.
        let fd = unsafe { DNSServiceRefSockFD(sd) };
        loop {
            let wait = if unconfirmed.is_empty() {
                -1
            } else {
                settle
                    .saturating_duration_since(std::time::Instant::now())
                    .as_millis() as i32
            };
            let mut fds = [
                libc::pollfd {
                    fd,
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: waker.read_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            // SAFETY: a live array of the length given.
            let ready = unsafe { libc::poll(fds.as_mut_ptr(), 2, wait) };
            if RESTART_ASKED.load(Ordering::Relaxed) {
                return finish(sd, Ok(()));
            }
            waker.drain();
            if !unconfirmed.is_empty() && std::time::Instant::now() >= settle {
                for name in unconfirmed.drain() {
                    super::lost(&name);
                }
            }
            if ready <= 0 || fds[0].revents == 0 {
                continue;
            }
            // SAFETY: a live reference with a reply waiting.
            if unsafe { DNSServiceProcessResult(sd) } != 0 {
                return finish(sd, Err("the responder went away".into()));
            }
            let err = std::mem::take(&mut browsed.get().err);
            if err != 0 {
                super::set_blocked(err == POLICY_DENIED);
                return finish(sd, Err(format!("browse error {err}")));
            }
            for s in std::mem::take(&mut browsed.get().seen) {
                let name = s.name.to_string_lossy().into_owned();
                // Announced once per interface it is reached on: gone only
                // when gone from all of them, found on the first.
                let count = interfaces.entry(name.clone()).or_insert(0usize);
                if !s.add {
                    *count = count.saturating_sub(1);
                    if *count == 0 {
                        interfaces.remove(&name);
                        unconfirmed.remove(&name);
                        super::lost(&name);
                    }
                    continue;
                }
                unconfirmed.remove(&name);
                *count += 1;
                if *count > 1 {
                    continue;
                }
                let resolving = std::thread::Builder::new()
                    .name("koan-bonjour-resolve".into())
                    .spawn(move || {
                        if let Some((host, port, id, platform, server)) = resolve(&s) {
                            super::announced(name, host, port, id, platform, server);
                        }
                    });
                if let Err(e) = resolving {
                    log::warn!("nearby: could not resolve an announcement: {e}");
                }
            }
        }
    }

    /// A service instance resolved: where it is and what it says of itself.
    pub struct Instance {
        pub name: String,
        pub host: String,
        pub port: u16,
        pub txt: Vec<u8>,
    }

    impl Instance {
        pub fn txt(&self, key: &str) -> Option<String> {
            txt_value(&self.txt, key)
        }
    }

    extern "C" fn on_resolve(
        _: Ref,
        _: u32,
        interface: u32,
        err: i32,
        _: *const c_char,
        host: *const c_char,
        port: u16,
        txt_len: u16,
        txt: *const u8,
        context: *mut c_void,
    ) {
        if err != 0 || host.is_null() {
            return;
        }
        // SAFETY: the context is `resolve_raw`'s `out`, alive for the call
        // that runs this; the host and TXT record are the responder's, valid
        // here, the record for `txt_len` bytes when there is one.
        unsafe {
            let out = &mut *(context as *mut Option<(u32, String, u16, Vec<u8>)>);
            let txt = if txt.is_null() || txt_len == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(txt, txt_len as usize).to_vec()
            };
            *out = Some((
                interface,
                CStr::from_ptr(host).to_string_lossy().into_owned(),
                u16::from_be(port),
                txt,
            ));
        }
    }

    /// Resolve the instance `name` of `regtype`, waiting up to `within`.
    fn resolve_raw(
        flags: u32,
        interface: u32,
        name: &CStr,
        regtype: &CStr,
        domain: &CStr,
        within: std::time::Duration,
    ) -> Option<Instance> {
        let mut out: Option<(u32, String, u16, Vec<u8>)> = None;
        let mut sd: Ref = std::ptr::null_mut();
        // SAFETY: every pointer is live until the reference is deallocated
        // below, before `out` goes out of scope.
        unsafe {
            if DNSServiceResolve(
                &mut sd,
                flags,
                interface,
                name.as_ptr(),
                regtype.as_ptr(),
                domain.as_ptr(),
                on_resolve,
                (&mut out as *mut Option<(u32, String, u16, Vec<u8>)>).cast(),
            ) != 0
            {
                return None;
            }
            let mut fds = [libc::pollfd {
                fd: DNSServiceRefSockFD(sd),
                events: libc::POLLIN,
                revents: 0,
            }];
            if libc::poll(fds.as_mut_ptr(), 1, within.as_millis() as i32) > 0 {
                DNSServiceProcessResult(sd);
            }
            DNSServiceRefDeallocate(sd);
        }
        let (_, host, port, txt) = out?;
        Some(Instance {
            name: name.to_string_lossy().into_owned(),
            host,
            port,
            txt,
        })
    }

    type Resolved = Option<(String, u16, Option<String>, Option<String>, Option<String>)>;

    fn resolve(s: &Seen) -> Resolved {
        let i = resolve_raw(
            0,
            s.interface,
            &s.name,
            &s.regtype,
            &s.domain,
            std::time::Duration::from_secs(5),
        )?;
        Some((
            i.host.clone(),
            i.port,
            i.txt("id"),
            i.txt("platform"),
            i.txt("server"),
        ))
    }

    /// Every instance of `regtype` announced within `within`, resolved.
    pub fn instances(regtype: &str, within: std::time::Duration) -> Vec<Instance> {
        let Ok(regtype) = CString::new(regtype) else {
            return Vec::new();
        };
        let mut browsed = Context::new();
        let mut sd: Ref = std::ptr::null_mut();
        // SAFETY: `browsed` outlives the reference, which is deallocated
        // before this returns.
        let err = unsafe {
            DNSServiceBrowse(
                &mut sd,
                0,
                0,
                regtype.as_ptr(),
                std::ptr::null(),
                on_browse,
                browsed.ptr(),
            )
        };
        if err != 0 {
            return Vec::new();
        }
        let until = std::time::Instant::now() + within;
        // SAFETY: a live reference.
        let fd = unsafe { DNSServiceRefSockFD(sd) };
        loop {
            let left = until.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                break;
            }
            let mut fds = [libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            }];
            // SAFETY: a live array of the length given.
            if unsafe { libc::poll(fds.as_mut_ptr(), 1, left.as_millis() as i32) } <= 0 {
                continue;
            }
            // SAFETY: a live reference with a reply waiting.
            if unsafe { DNSServiceProcessResult(sd) } != 0 {
                break;
            }
            let err = browsed.get().err;
            if err != 0 {
                log::info!("bonjour: browsing {regtype:?} failed ({err})");
                break;
            }
        }
        // SAFETY: the reference DNSServiceBrowse returned, freed once.
        unsafe { DNSServiceRefDeallocate(sd) };
        let mut names = std::collections::HashSet::new();
        std::mem::take(&mut browsed.get().seen)
            .into_iter()
            .filter(|s| s.add && names.insert(s.name.clone()))
            .filter_map(|s| {
                resolve_raw(
                    0,
                    s.interface,
                    &s.name,
                    &s.regtype,
                    &s.domain,
                    std::time::Duration::from_secs(2),
                )
            })
            .collect()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// What Android's `NsdManager` puts on the wire for this device, read
        /// as a Mac reads it: each attribute one `key=value` string, length
        /// first (RFC 6763 §6), on the same service type.
        #[test]
        fn an_android_announcement_reads_as_an_apple_one() {
            let identity = LinkIdentity {
                name: "Pixel 9".into(),
                platform: "android".into(),
                device_id: "0199c1d2-android".into(),
                files: "",
            };
            let server = "https://music.example.net";
            let mut wire = Vec::new();
            for (key, value) in super::super::nsd::txt(&identity, server) {
                let entry = format!("{key}={value}");
                wire.push(entry.len() as u8);
                wire.extend_from_slice(entry.as_bytes());
            }
            assert_eq!(
                wire,
                txt_record(&[
                    ("id", "0199c1d2-android"),
                    ("platform", "android"),
                    ("server", server),
                ]),
                "the same record Bonjour registers for an Apple device"
            );
            assert_eq!(txt_value(&wire, "id").as_deref(), Some("0199c1d2-android"));
            assert_eq!(txt_value(&wire, "platform").as_deref(), Some("android"));
            assert_eq!(txt_value(&wire, "server").as_deref(), Some(server));
            assert_eq!(super::super::SERVICE, "_koan._tcp");
        }

        #[test]
        fn a_browse_error_lands_in_its_own_browse() {
            let mut standing = Browsed::default();
            let mut lookup = Browsed::default();
            let browse = |browsed: &mut Browsed, err: i32| {
                on_browse(
                    std::ptr::null_mut(),
                    FLAG_ADD,
                    0,
                    err,
                    c"tv".as_ptr(),
                    c"_airplay._tcp.".as_ptr(),
                    c"local.".as_ptr(),
                    (browsed as *mut Browsed).cast(),
                );
            };
            browse(&mut lookup, POLICY_DENIED);
            browse(&mut standing, 0);
            assert_eq!(lookup.err, POLICY_DENIED);
            assert!(lookup.seen.is_empty());
            assert_eq!(standing.err, 0);
            assert_eq!(standing.seen.len(), 1);
        }

        #[test]
        fn a_txt_record_reads_back() {
            let txt = txt_record(&[("id", "abc-123"), ("platform", "ios")]);
            assert_eq!(txt_value(&txt, "id").as_deref(), Some("abc-123"));
            assert_eq!(txt_value(&txt, "platform").as_deref(), Some("ios"));
            assert_eq!(txt_value(&txt, "name"), None);
        }

        #[test]
        fn a_txt_record_carries_the_server() {
            let txt = txt_record(&[
                ("id", "abc"),
                ("platform", "ios"),
                ("server", "https://music.example.com"),
            ]);
            assert_eq!(
                txt_value(&txt, "server").as_deref(),
                Some("https://music.example.com")
            );
        }
    }
}

#[cfg(test)]
mod dial_tests {
    use super::*;

    #[test]
    fn a_duplicate_backs_off_like_a_failure() {
        let mut wait = RETRY_MIN;
        for _ in 0..10 {
            wait = next_wait(wait, false, false);
        }
        assert_eq!(wait, RETRY_MAX);
    }

    #[test]
    fn a_connection_that_served_starts_over() {
        assert_eq!(next_wait(RETRY_MAX, true, false), RETRY_MIN * 2);
    }

    #[test]
    fn a_redial_skips_the_wait() {
        assert_eq!(next_wait(RETRY_MAX, false, true), RETRY_MIN);
    }
}

#[cfg(test)]
mod server_tests {
    use super::is_server;

    /// What another device announces is offered as a server to sign in to,
    /// so only a bare http(s) address is.
    #[test]
    fn a_device_announces_only_an_address_fit_to_offer() {
        use super::announceable;
        assert_eq!(
            announceable("https://music.example.com/").as_deref(),
            Some("https://music.example.com")
        );
        for url in [
            "",
            "https://user:secret@music.example.com",
            "https://music.example.com/?u=me&p=secret",
            "http://127.0.0.1:4799",
            "http://localhost:4799",
        ] {
            assert_eq!(announceable(url), None, "{url}");
        }
        // Too long to announce whole, so not announced at all.
        let long = format!("https://music.example.com/{}", "a".repeat(240));
        assert_eq!(announceable(&long), None);
    }

    #[test]
    fn only_a_bare_web_address_is_offered() {
        assert!(is_server("https://music.example.com"));
        assert!(is_server("http://192.168.1.20:4533/koan"));
        for s in [
            "",
            "music.example.com",
            "ftp://music.example.com",
            "javascript:alert(1)",
            "https://user:secret@music.example.com",
            "https://music.example.com/?u=me&p=secret",
            "https://music.example.com/#p=secret",
            "http://127.0.0.1:4799",
            "http://localhost:4799",
            "http://music.localhost",
            "http://[::1]:4799",
            "http://0.0.0.0:4799",
        ] {
            assert!(!is_server(s), "{s}");
        }
    }
}

#[cfg(test)]
mod tests {
    /// A device on the network sees what is playing, never where it plays.
    #[test]
    fn a_device_on_the_network_is_told_the_outputs_only_under_full_control() {
        let state = crate::remote::link::LinkState {
            playing: true,
            outputs: Some(Default::default()),
            ..Default::default()
        };
        let full = super::for_the_network(state.clone(), true);
        assert!(full.playing && full.outputs.is_some());
        let playback = super::for_the_network(state, false);
        assert!(playback.playing);
        assert_eq!(playback.outputs, None);
    }

    use super::*;
    use crate::remote::link::LinkDeviceKey;
    use crate::remote::wire::Session as _;
    use tungstenite::Message;

    /// This device, signed in and holding a key list, with what it ran.
    struct Rig {
        _dir: tempfile::TempDir,
        local: Local,
        stop: Arc<Stop>,
        ran: Arc<Mutex<Vec<(LinkCommand, CommandSource)>>>,
    }

    /// Another device's key, by who holds it.
    fn device() -> Arc<Identity> {
        proof::made_now().unwrap()
    }

    /// Keep `keys` as the server's list: an id, a public key, and the account
    /// it belongs to when that is another's. This device's own is always
    /// there, or it would present another.
    fn list(keys: &[(&str, &str, Option<&str>)]) {
        let mine = proof::public_key().unwrap_or_default();
        proof::keep(
            keys.iter()
                .chain(&[("this-device", &*mine, None)])
                .map(|(id, key, owner)| LinkDeviceKey {
                    id: (*id).into(),
                    key: (*key).into(),
                    owner: owner.map(Into::into),
                })
                .collect(),
            proof::account_of(&Config::cached()),
        );
    }

    fn rig(id: &str) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        crate::config::set_config_dir(dir.path());
        Config::persist(|c| {
            c.remote.enabled = true;
            c.remote.url = "http://koan.test".into();
            c.remote.username = "jo".into();
            c.remote.api_key = "key".into();
            c.remote.device_key = proof::new_device_key().unwrap();
            c.devices.nearby_control = crate::config::NearbyControl::Playback;
        })
        .unwrap();
        list(&[]);
        let ran = Arc::new(Mutex::new(Vec::new()));
        let seen = ran.clone();
        Rig {
            _dir: dir,
            local: Local {
                identity: crate::remote::link::LinkIdentity {
                    name: id.into(),
                    platform: "macos".into(),
                    device_id: id.into(),
                    files: "",
                },
                state: Arc::new(LinkState::default),
                on_command: Arc::new(move |cmd, source, _| seen.lock().push((cmd, source))),
            },
            stop: Stop::new().unwrap(),
            ran,
        }
    }

    fn text(message: &impl serde::Serialize) -> String {
        serde_json::to_string(message).unwrap()
    }

    fn says(id: &str) -> String {
        text(&DiallerFrame::Hello { id: id.into() })
    }

    /// The listening end of a connection whose dialler proved it holds `key`.
    fn serving<'a>(r: &'a Rig, key: Option<&str>) -> Serving<'a> {
        Serving::new(
            &r.local,
            &r.stop,
            Waker::new().unwrap(),
            key.map(Into::into),
            proof::identity().unwrap().public.clone(),
        )
    }

    // --- The listening end -------------------------------------------------

    /// All of what one device may ask of another, and none of the server's
    /// news. The state waits until the dialler has said who it is.
    #[test]
    fn an_own_device_runs_with_the_accounts_powers() {
        let _guard = lock();
        let r = rig("mac");
        let phone = device();
        list(&[("phone", &phone.public, None)]);
        let mut s = serving(&r, Some(&phone.public));
        let hello = s.outgoing();
        assert_eq!(hello.len(), 1, "a hello, and no state: {hello:?}");
        assert!(!hello[0].contains("nonce"));
        assert!(s.deadline().is_some());

        s.incoming(&says("phone"));
        assert_eq!(s.class, Class::Proven(Peer::Own));
        assert!(s.deadline().is_none());
        assert!(s.outgoing()[0].contains(r#""type":"state""#));
        let sync = LinkCommand::Sync { full: true };
        s.incoming(&text(&sync));
        s.incoming(&text(&LinkCommand::DeviceKeys { keys: vec![] }));
        s.incoming(&text(&LinkCommand::Next));
        assert_eq!(
            *r.ran.lock(),
            vec![
                (sync, CommandSource::Account),
                (LinkCommand::Next, CommandSource::Account),
            ]
        );
        assert!(!s.done());
    }

    /// What does not read as a command is counted as one: past the allowance
    /// it is not answered, and leaves none for the commands after it.
    #[test]
    fn unreadable_messages_spend_the_allowance() {
        let _guard = lock();
        let r = rig("mac");
        let mut s = serving(&r, None);
        s.flood = Budget::new(3.0, 0.0);
        for ack in 1..=5 {
            s.incoming(&format!(r#"{{"type":"unheard of","ack":{ack}}}"#));
        }
        let answered: Vec<u64> = (s.answers.lock().iter())
            .filter_map(|r| match r {
                LinkReport::Ack { ack, .. } => Some(*ack),
                _ => None,
            })
            .collect();
        assert_eq!(answered, [1, 2, 3]);
        s.incoming(&text(&LinkCommand::Next));
        assert!(r.ran.lock().is_empty());
    }

    #[test]
    fn little_of_an_unreadable_message_is_logged() {
        let sent = format!(r#"{{"type":"{}"}}"#, "x".repeat(100_000));
        let e = Envelope::parse(&sent).unwrap_err();
        assert!(e.to_string().len() > 100_000, "it quotes what was sent");
        let logged = unread(&e, &sent);
        assert!(logged.len() < 500, "{}", logged.len());
    }

    #[test]
    fn a_shared_device_gets_the_playback_set_as_its_account() {
        let _guard = lock();
        let r = rig("mac");
        let phone = device();
        list(&[("phone", &phone.public, Some("kim"))]);
        let mut s = serving(&r, Some(&phone.public));
        s.incoming(&says("phone"));
        s.incoming(&text(&LinkCommand::Sync { full: false }));
        s.incoming(&text(&LinkCommand::Pause));
        assert_eq!(
            *r.ran.lock(),
            vec![(LinkCommand::Pause, CommandSource::Shared)]
        );
    }

    /// Whether `s` gives its dialler a stranger's set and no more.
    fn is_a_stranger(r: &Rig, s: &mut Serving) -> bool {
        r.ran.lock().clear();
        s.incoming(&text(&LinkCommand::Sync { full: false }));
        s.incoming(&text(&LinkCommand::RefreshOutputs));
        s.incoming(&text(&LinkCommand::Pause));
        s.class == Class::Stranger
            && *r.ran.lock() == vec![(LinkCommand::Pause, CommandSource::Stranger)]
    }

    /// Misbinding (RFC 9846, F.9). The phone's key is good for the phone's id
    /// and no other, whoever else has registered it.
    #[test]
    fn a_key_and_an_id_that_are_not_listed_together_make_a_stranger() {
        let _guard = lock();
        let r = rig("mac");
        let (phone, tv) = (device(), device());
        list(&[
            ("phone", &phone.public, None),
            ("tv", &tv.public, None),
            // kim has registered the phone's key as a device of kim's.
            ("evil", &phone.public, Some("kim")),
        ]);
        // The TV's key with the phone's id, and the phone's with an id nobody
        // has.
        for (key, id) in [(&tv, "phone"), (&phone, "tv"), (&phone, "nobody")] {
            let mut s = serving(&r, Some(&key.public));
            s.incoming(&says(id));
            assert!(is_a_stranger(&r, &mut s), "{id}");
        }
        // The phone is still itself, and not kim's.
        let mut s = serving(&r, Some(&phone.public));
        s.incoming(&says("phone"));
        assert_eq!(s.class, Class::Proven(Peer::Own));
    }

    /// Every way of being nobody this device knows: a key no list has, and no
    /// key, as over a plain connection an older app made or somebody forced.
    #[test]
    fn a_dialler_with_no_listed_key_is_a_stranger_whatever_it_says() {
        let _guard = lock();
        let r = rig("mac");
        let (phone, stranger) = (device(), device());
        list(&[("phone", &phone.public, None)]);
        for key in [Some(&*stranger.public), None] {
            let mut s = serving(&r, key);
            assert_eq!(s.class, Class::Stranger, "before it says anything");
            s.incoming(&says("phone"));
            assert!(is_a_stranger(&r, &mut s), "{}", key.is_some());
            assert!(!s.done(), "and is served as one");
        }
    }

    /// The first message says who it is, or that nothing will.
    #[test]
    fn a_dialler_says_who_it_is_first_and_once() {
        let _guard = lock();
        let r = rig("mac");
        let (phone, tv) = (device(), device());
        list(&[("phone", &phone.public, None), ("tv", &tv.public, None)]);
        let mut s = serving(&r, Some(&phone.public));
        s.incoming(&text(&LinkCommand::Pause));
        s.incoming(&says("phone"));
        assert!(is_a_stranger(&r, &mut s), "a command came first");

        let mut s = serving(&r, Some(&phone.public));
        s.incoming(&says("tv"));
        s.incoming(&says("phone"));
        assert!(is_a_stranger(&r, &mut s), "said twice");

        // It never says: a stranger once the time is up.
        let mut s = serving(&r, Some(&phone.public));
        s.outgoing();
        assert!(s.stranger.is_none());
        s.since -= SAY_WINDOW;
        s.outgoing();
        assert_eq!(s.class, Class::Stranger);
        assert!(s.stranger.is_some(), "counted among them");
    }

    /// The phone is connected and proven when its key is revoked, when the
    /// list was last heard thirty days ago, and when this device signs out.
    #[test]
    fn what_ends_a_devices_standing_ends_it_on_an_open_connection() {
        let _guard = lock();
        let ends: [(&str, fn()); 3] = [
            ("revoked", || list(&[])),
            ("too old a list", || proof::age(31 * 24 * 60 * 60)),
            ("signed out here", || {
                Config::persist(|c| {
                    c.remote.enabled = false;
                    c.remote.api_key.clear();
                })
                .unwrap();
                proof::forget();
            }),
        ];
        for (why, end) in ends {
            let r = rig("mac");
            let phone = device();
            list(&[("phone", &phone.public, None)]);
            let mut s = serving(&r, Some(&phone.public));
            s.incoming(&says("phone"));
            s.incoming(&text(&LinkCommand::Next));
            assert_eq!(r.ran.lock().len(), 1);
            proof::age(29 * 24 * 60 * 60);
            assert!(!s.done(), "{why}: not yet");

            end();
            // In the same pass as it was read, before `done` is asked.
            s.incoming(&text(&LinkCommand::Pause));
            assert_eq!(r.ran.lock().len(), 1, "{why}: nothing more is run");
            assert!(s.done(), "{why}: and it is hung up on");
            // Dialling again, it is a stranger.
            let mut s = serving(&r, Some(&phone.public));
            s.incoming(&says("phone"));
            assert_eq!(s.class, Class::Stranger, "{why}");
        }
    }

    /// A device whose key reaches the list while it is connected as a
    /// stranger is hung up on, to come back as itself.
    #[test]
    fn a_stranger_that_turns_out_to_be_listed_is_dialled_again() {
        let _guard = lock();
        let r = rig("mac");
        let phone = device();
        let mut s = serving(&r, Some(&phone.public));
        s.incoming(&says("phone"));
        assert!(!s.done());
        list(&[("phone", &phone.public, None)]);
        assert!(s.done());
    }

    /// `r` serving on a port of its own, for `n` connections.
    fn listener(r: &Rig, n: usize) -> (String, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let (local, stop) = (r.local.clone(), r.stop.clone());
        let serving = std::thread::spawn(move || {
            for _ in 0..n {
                let (stream, from) = listener.accept().unwrap();
                let _ = serve(stream, from, &local, &stop);
            }
        });
        (addr, serving)
    }

    fn until(what: &str, mut done: impl FnMut() -> bool) {
        let started = Instant::now();
        while !done() {
            assert!(started.elapsed() < Duration::from_secs(10), "{what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Read `socket` until a text holds `what`.
    fn hear<S: std::io::Read + std::io::Write>(
        socket: &mut tungstenite::WebSocket<S>,
        what: &str,
    ) -> Option<String> {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(10) {
            match socket.read() {
                Ok(Message::Text(t)) if t.contains(what) => return Some(t.to_string()),
                Ok(_) => {}
                Err(tungstenite::Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => return None,
            }
        }
        None
    }

    /// The whole of it over a socket: the phone dials, is told nothing but
    /// who this is until it says who it is, controls this device, and is hung
    /// up on when its key is revoked, with nothing sent by either end.
    #[test]
    fn a_proven_connection_ends_when_the_key_is_revoked() {
        let _guard = lock();
        let r = rig("mac");
        let phone = device();
        list(&[("phone", &phone.public, None)]);
        let (addr, served) = listener(&r, 1);
        let mut opened = connect(&addr, Some(&phone)).unwrap();
        assert_eq!(
            opened.key,
            Some(proof::public_key().unwrap()),
            "the listener's own key, proved"
        );
        assert!(hear(&mut opened.socket, "hello").is_some());
        opened.socket.send(Message::text(says("phone"))).unwrap();
        assert!(hear(&mut opened.socket, "state").is_some());
        opened
            .socket
            .send(Message::text(text(&LinkCommand::Next)))
            .unwrap();
        until("the command runs", || {
            *r.ran.lock() == vec![(LinkCommand::Next, CommandSource::Account)]
        });
        list(&[]);
        until("hung up on", || match opened.socket.read() {
            Err(tungstenite::Error::Io(e)) => e.kind() != std::io::ErrorKind::WouldBlock,
            read => read.is_err(),
        });
        served.join().unwrap();
    }

    /// Older apps dialling this one, over a plain WebSocket: kōan 0.89.1, with
    /// an Ed25519 key, and 0.90.0, with the ML-DSA key it has now. Both sent
    /// `nearbyAuth` when given a nonce, and signed their commands once
    /// answered. Given none, they send commands as they are.
    #[test]
    fn older_apps_are_served_over_plain_ws_as_strangers() {
        let _guard = lock();
        let r = rig("mac");
        let phone = device();
        list(&[("phone", &phone.public, None)]);
        let (addr, served) = listener(&r, 2);
        for (app, sig) in [("0.89.1", 88), ("0.90.0", 4412)] {
            r.ran.lock().clear();
            let stream = TcpStream::connect(&addr).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_millis(50)))
                .unwrap();
            let (mut socket, _) = tungstenite::client(format!("ws://{addr}/"), stream).unwrap();
            let hello = hear(&mut socket, "hello").unwrap();
            assert!(!hello.contains("nonce"), "{app} is asked for no proof");
            assert!(hear(&mut socket, "state").is_some(), "{app}");
            for frame in [
                format!(
                    r#"{{"type":"nearbyAuth","id":"phone","nonce":"reports.AAAA","sig":"{}"}}"#,
                    "A".repeat(sig)
                ),
                format!(
                    r#"{{"type":"nearbySigned","seq":1,"sig":"{}","command":"{{\"type\":\"next\"}}"}}"#,
                    "A".repeat(sig)
                ),
                text(&LinkCommand::Sync { full: true }),
                text(&LinkCommand::Pause),
            ] {
                socket.send(Message::text(frame)).unwrap();
            }
            until("its command runs", || !r.ran.lock().is_empty());
            assert_eq!(
                *r.ran.lock(),
                vec![(LinkCommand::Pause, CommandSource::Stranger)],
                "{app}"
            );
        }
        served.join().unwrap();
    }

    /// A command that takes `bytes` to say.
    fn long_command(bytes: usize) -> LinkCommand {
        LinkCommand::Play {
            track_ids: vec!["x".repeat(35); bytes / 38],
            start_at: 0,
            position_ms: 0,
            paused: false,
            handoff: false,
            mode: Default::default(),
        }
    }

    /// Say each of `texts` on a connection of `key`'s, and whether it is still
    /// open once `r` has run `runs` commands or hung up.
    fn stays(r: &Rig, key: &Identity, texts: &[String], runs: usize) -> bool {
        r.ran.lock().clear();
        let (addr, served) = listener(r, 1);
        let mut opened = connect(&addr, Some(key)).unwrap();
        // Its own limits would stop it sending.
        opened
            .socket
            .set_config(|c| wire::limit(c, 2 * MAX_MESSAGE));
        for text in texts {
            let mut sent = opened.socket.write(Message::text(text.clone()));
            while let Err(tungstenite::Error::Io(e)) = &sent
                && e.kind() == std::io::ErrorKind::WouldBlock
            {
                std::thread::sleep(Duration::from_millis(1));
                sent = opened.socket.flush();
            }
        }
        until("run or hung up on", || {
            while opened.socket.read().is_ok() {}
            let _ = opened.socket.flush();
            r.ran.lock().len() == runs || served.is_finished()
        });
        let open = !served.is_finished();
        drop(opened);
        served.join().unwrap();
        open
    }

    /// Before its first message has been read there is no knowing whose a
    /// connection is, so the small limit holds from the start.
    #[test]
    fn only_a_proven_device_may_send_a_long_message() {
        let _guard = lock();
        let r = rig("mac");
        let (phone, theirs, stranger) = (device(), device(), device());
        list(&[
            ("phone", &phone.public, None),
            ("their-phone", &theirs.public, Some("kim")),
        ]);
        let short = text(&long_command(STRANGER_MESSAGE - 1024));
        let long = text(&long_command(STRANGER_MESSAGE + 1024));
        let longest = text(&long_command(MAX_MESSAGE - 1024));
        let too_long = text(&long_command(MAX_MESSAGE + 1024));

        assert!(stays(&r, &stranger, &[short], 1));
        assert!(!stays(&r, &stranger, std::slice::from_ref(&long), 1));
        assert!(!stays(&r, &stranger, &[says("phone"), long.clone()], 1));
        assert!(
            !stays(&r, &phone, std::slice::from_ref(&long), 1),
            "not said yet"
        );
        assert!(r.ran.lock().is_empty());
        for (key, id) in [(&phone, "phone"), (&theirs, "their-phone")] {
            assert!(stays(&r, key, &[says(id), long.clone()], 1), "{id}");
            assert!(stays(&r, key, &[says(id), longest.clone()], 1), "{id}");
            assert!(!stays(&r, key, &[says(id), too_long.clone()], 1), "{id}");
        }
    }

    /// Four connections from one address, and thirty-two in all; one that ends
    /// makes room for another.
    #[test]
    fn connections_are_bounded_by_address_and_in_all() {
        let _guard = lock();
        let from = |host: u8| std::net::SocketAddr::from(([192, 0, 2, host], 1));
        let mut held = Vec::new();
        for host in 0..8 {
            for _ in 0..4 {
                held.push(places(&from(host)).expect("within both"));
            }
            assert!(places(&from(host)).is_none(), "a fifth from {host}");
        }
        assert_eq!(held.len(), 32);
        assert!(places(&from(8)).is_none(), "a thirty-third");
        held.pop();
        let last = places(&from(8)).expect("one has gone");
        assert!(places(&from(9)).is_none());
        drop((held, last));
        assert!(HOSTS.lock().as_ref().unwrap().is_empty());
        assert_eq!(CONNECTIONS.load(Ordering::SeqCst), 0);
    }

    /// The seventeenth stranger is hung up on, and the account's own phone is
    /// not.
    #[test]
    fn strangers_are_bounded_and_a_known_device_is_not_among_them() {
        let _guard = lock();
        let r = rig("mac");
        let phone = device();
        list(&[("phone", &phone.public, None)]);
        let stranger = || {
            let mut s = serving(&r, None);
            s.outgoing();
            s
        };
        let mut held: Vec<_> = (0..16).map(|_| stranger()).collect();
        assert!(held.iter().all(|s| !s.done()));
        assert!(stranger().done());
        let mut s = serving(&r, Some(&phone.public));
        s.incoming(&says("phone"));
        assert!(!s.outgoing().is_empty() && !s.done());
        held.pop();
        assert!(!stranger().done(), "one has gone");
    }

    /// What a stranger is sent, it can take: this device's state is cut to
    /// fit, and one of the account's own is sent it whole. A device shared
    /// with this account takes this one for a stranger.
    #[test]
    fn a_state_is_cut_to_what_a_stranger_takes() {
        use crate::remote::link::{LinkDownload, LinkDownloadState, LinkQueueEntry};
        let _guard = lock();
        let mut r = rig("mac");
        let (phone, theirs) = (device(), device());
        list(&[
            ("phone", &phone.public, None),
            ("their-phone", &theirs.public, Some("kim")),
        ]);
        Config::persist(|c| {
            c.devices.nearby_control = crate::config::NearbyControl::Full;
        })
        .unwrap();
        let state = |title: usize| LinkState {
            queue: (0..300)
                .map(|n| LinkQueueEntry {
                    title: "t".repeat(title),
                    current: n == 20,
                    ..Default::default()
                })
                .collect(),
            downloads: (0..5000)
                .map(|n| LinkDownload {
                    track_id: format!("{n:036}"),
                    state: LinkDownloadState::Queued,
                    written: 0,
                    total: 0,
                    rate: 0,
                })
                .collect(),
            ..Default::default()
        };
        for (title, queue) in [(100, 300), (2000, 75)] {
            r.local.state = Arc::new(move || state(title));
            let told = |s: &mut Serving| {
                let sent = s.outgoing().pop().unwrap();
                let Ok(LinkReport::State(told)) = serde_json::from_str(&sent) else {
                    panic!("no state");
                };
                (sent.len(), told)
            };
            let stranger = serving(&r, None);
            let mut shared = serving(&r, Some(&theirs.public));
            shared.incoming(&says("their-phone"));
            assert_eq!(shared.class, Class::Proven(Peer::Shared("kim".into())));
            for mut s in [stranger, shared] {
                let (len, cut) = told(&mut s);
                assert!(len <= STRANGER_MESSAGE, "{:?}", s.class);
                assert_eq!((cut.queue.len(), cut.downloads.len()), (queue, 0));
                assert!(cut.queue[20].current);
            }

            let mut s = serving(&r, Some(&phone.public));
            s.incoming(&says("phone"));
            let (_, whole) = told(&mut s);
            assert_eq!((whole.queue.len(), whole.downloads.len()), (300, 5000));
        }
    }

    /// A peer that never pauses is answered that it is too fast, and has no
    /// more ids remembered than it may send commands.
    #[test]
    fn a_command_over_the_budget_takes_no_id() {
        let _guard = lock();
        let r = rig("mac");
        for command in [LinkCommand::Pause, LinkCommand::WatchLevels { on: false }] {
            let mut s = serving(&r, None);
            let ids: Vec<u64> = (0..1000).map(|_| crate::remote::acks::next_id()).collect();
            for id in &ids {
                s.incoming(&text(&Envelope {
                    command: command.clone(),
                    ack: Some(*id),
                }));
            }
            let answers = std::mem::take(&mut *s.answers.lock());
            let fast = |a: &&LinkReport| {
                matches!(
                    a,
                    LinkReport::Ack { outcome: AckOutcome::Failed { error }, .. }
                        if error.contains("too many")
                )
            };
            assert!(answers.iter().filter(fast).count() > 500);
            let free = |id: &u64| crate::remote::acks::accept(*id, |_| {}).is_some();
            assert!(!free(&ids[0]) && free(&ids[999]), "{command:?}");
        }
    }

    /// As much as one message can take to parse, sixteen strangers' at once
    /// would take a phone's memory.
    #[test]
    fn strangers_messages_are_parsed_one_at_a_time() {
        let most = |known| {
            let (now, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
            std::thread::scope(|s| {
                for _ in 0..4 {
                    s.spawn(|| {
                        parse(known, || {
                            most.fetch_max(
                                now.fetch_add(1, Ordering::SeqCst) + 1,
                                Ordering::SeqCst,
                            );
                            std::thread::sleep(Duration::from_millis(50));
                            now.fetch_sub(1, Ordering::SeqCst);
                        });
                    });
                }
            });
            most.into_inner()
        };
        assert_eq!(most(false), 1);
        assert!(most(true) > 1);
    }

    /// Strangers have come and gone, and left thousands of ids remembered.
    /// Another's is turned away, and the person's own phone's is not.
    #[test]
    fn a_strangers_id_is_turned_away_once_too_many_are_remembered() {
        use crate::remote::acks;
        let _guard = lock();
        let r = rig("mac");
        let phone = device();
        list(&[("phone", &phone.public, None)]);
        let ids = acks::tests::crowd();
        assert!(acks::crowded());
        let pause = || {
            text(&Envelope {
                command: LinkCommand::Pause,
                ack: Some(acks::next_id()),
            })
        };
        let mut s = serving(&r, None);
        s.incoming(&pause());
        assert!(r.ran.lock().is_empty());
        assert_eq!(s.answers.lock().len(), 1);
        let mut s = serving(&r, Some(&phone.public));
        s.incoming(&says("phone"));
        s.incoming(&pause());
        assert_eq!(r.ran.lock().len(), 1);
        acks::tests::disperse(&ids);
        assert!(!acks::crowded());
    }

    /// More connections than may be in their handshakes, each saying nothing.
    /// The one that has said nothing longest makes way, and a phone gets in.
    #[test]
    fn handshakes_never_finished_do_not_keep_a_device_out() {
        let _guard = lock();
        let r = rig("mac");
        let phone = device();
        list(&[("phone", &phone.public, None)]);
        let at = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = at.local_addr().unwrap();
        std::thread::scope(|s| {
            let mut idle = Vec::new();
            for n in 1..=MAX_UNFINISHED {
                idle.push(TcpStream::connect(addr).unwrap());
                let (stream, from) = at.accept().unwrap();
                let r = &r;
                s.spawn(move || serve(stream, from, &r.local, &r.stop));
                until("its handshake begins", || UNFINISHED.lock().len() == n);
            }
            let hung_up = |stream: &TcpStream| {
                stream
                    .set_read_timeout(Some(Duration::from_millis(100)))
                    .unwrap();
                matches!(std::io::Read::read(&mut &*stream, &mut [0]), Ok(0))
            };
            assert!(!hung_up(&idle[0]));

            let r = &r;
            let at = &at;
            s.spawn(move || {
                let (stream, from) = at.accept().unwrap();
                let _ = serve(stream, from, &r.local, &r.stop);
            });
            let mut opened = connect(&addr.to_string(), Some(&phone)).unwrap();
            opened.socket.send(Message::text(says("phone"))).unwrap();
            assert!(hear(&mut opened.socket, "state").is_some());
            assert!(hung_up(&idle[0]), "the oldest");
            assert!(!hung_up(&idle[1]), "and no other");
            // One finished, which no longer counts.
            assert_eq!(UNFINISHED.lock().len(), MAX_UNFINISHED - 1);
            drop(idle);
            r.stop.stop();
        });
        assert!(UNFINISHED.lock().is_empty());
    }

    /// Whoever saw the key before the server had it could register it first.
    #[test]
    fn a_new_key_is_shown_to_nobody_before_the_server_lists_it() {
        let _guard = lock();
        let r = rig("mac");
        let mine = proof::public_key().unwrap();
        let unlisted = || proof::keep(Vec::new(), proof::account_of(&Config::cached()));
        unlisted();
        let phone = device();
        let (addr, served) = listener(&r, 2);
        let mut opened = connect(&addr, Some(&phone)).unwrap();
        assert!(opened.key.is_some() && opened.key.as_ref() != Some(&mine));
        assert!(hear(&mut opened.socket, "state").is_some());
        // Listed, it is this device's to show, and the connection it was not
        // shown on ends.
        list(&[]);
        assert!(hear(&mut opened.socket, "nothing more").is_none());
        let opened = connect(&addr, Some(&phone)).unwrap();
        assert_eq!(opened.key, Some(mine));
        drop(opened);
        served.join().unwrap();
    }

    // --- The dialling end --------------------------------------------------

    fn controlling<'a>(stop: &'a Arc<Stop>, peer_key: Option<&str>) -> Controlling<'a> {
        Controlling {
            stop,
            waker: Waker::new().unwrap(),
            key: "id:mac",
            addr: "10.0.0.2:7979",
            me: Some("phone".into()),
            peer_key: peer_key.map(Into::into),
            mine: proof::identity().unwrap().public.clone(),
            id: None,
            this_device: false,
            duplicate: false,
            unproven: false,
            proven: None,
            pending: Vec::new(),
        }
    }

    fn hello(id: &str) -> String {
        text(&LinkReport::Hello(LinkHello {
            id: id.into(),
            name: id.into(),
            platform: "macos".into(),
            library: None,
            acks: true,
        }))
    }

    /// The connection is over: what `dial` does after one.
    fn hung_up(mut c: Controlling) {
        if let Some(id) = c.id.take() {
            CONNS.lock().as_mut().unwrap().remove(&id);
            devices::nearby_gone(&id);
        }
    }

    fn has_a_place(id: &str) -> bool {
        CONNS.lock().as_ref().is_some_and(|c| c.contains_key(id))
    }

    /// The Mac says who it is, and only then is it told anything: first who
    /// this is, then what it is asked to do.
    #[test]
    fn a_dialler_commands_its_device_once_it_is_proven() {
        let _locks = (lock_store(), lock());
        let r = rig("phone");
        let mac = device();
        list(&[("own-mac", &mac.public, None)]);
        let mut c = controlling(&r.stop, Some(&mac.public));
        assert!(c.outgoing().is_empty());
        assert!(!send("own-mac", LinkCommand::Pause));

        c.incoming(&hello("own-mac"));
        assert_eq!(c.proven, Some(Peer::Own));
        assert!(send("own-mac", LinkCommand::Pause));
        assert_eq!(
            c.outgoing(),
            vec![says("phone"), r#"{"type":"pause"}"#.to_string()]
        );
        c.incoming(&text(&LinkReport::State(playing())));
        assert!(devices::last_report("own-mac").unwrap().playing);
        assert!(!c.done());
        hung_up(c);
    }

    fn playing() -> LinkState {
        LinkState {
            playing: true,
            ..Default::default()
        }
    }

    /// Another device on the network says it is the Mac: with a key of its
    /// own, with one listed for a different device, over a plain connection as
    /// an older app or somebody blocking TLS would, and as this very device.
    /// None of them takes the Mac's place, is sent anything, or is believed;
    /// and the Mac, dialled after, is.
    #[test]
    fn a_device_that_is_not_the_mac_does_not_take_its_place() {
        let _locks = (lock_store(), lock());
        let r = rig("phone");
        let (mac, tv, stranger) = (device(), device(), device());
        list(&[
            ("the-mac", &mac.public, None),
            ("the-tv", &tv.public, None),
            ("evil", &mac.public, Some("kim")),
        ]);
        for (key, id) in [
            (Some(&*stranger.public), "the-mac"),
            (Some(&*tv.public), "the-mac"),
            (None, "the-mac"),
            (Some(&*stranger.public), "phone"),
            (None, "phone"),
        ] {
            let mut c = controlling(&r.stop, key);
            c.incoming(&hello(id));
            assert!(!has_a_place(id));
            assert!(!send(id, LinkCommand::Pause));
            assert!(c.outgoing().is_empty(), "nor told who this is");
            c.incoming(&text(&LinkReport::State(playing())));
            assert_eq!(devices::last_report(id), None);
            assert!(c.done() && !c.this_device, "hung up, and tried again later");
        }
        let mut c = controlling(&r.stop, Some(&mac.public));
        c.incoming(&hello("the-mac"));
        assert!(has_a_place("the-mac"));
        // Saying it is something else as well takes no second place.
        c.incoming(&hello("another"));
        assert!(!has_a_place("another"));
        assert!(c.done());
        hung_up(c);
    }

    /// Nor does one that took the place while this device knew no Mac.
    #[test]
    fn a_stranger_gives_up_an_id_that_turns_out_to_be_a_devices() {
        let _locks = (lock_store(), lock());
        let r = rig("phone");
        let (mac, stranger) = (device(), device());
        let mut c = controlling(&r.stop, Some(&stranger.public));
        c.incoming(&hello("new-mac"));
        assert!(send("new-mac", LinkCommand::Pause), "a stranger's word");
        assert!(!c.done());

        list(&[("new-mac", &mac.public, None)]);
        assert!(!send("new-mac", LinkCommand::Pause));
        c.incoming(&text(&LinkReport::State(playing())));
        assert_eq!(devices::last_report("new-mac"), None);
        assert!(c.done());
        hung_up(c);
    }

    #[test]
    fn a_revoked_device_is_sent_nothing_more_and_not_believed() {
        let _locks = (lock_store(), lock());
        for (why, end) in [
            (
                "revoked",
                (|| list(&[("old-mac", "another key", None)])) as fn(),
            ),
            ("too old a list", || proof::age(31 * 24 * 60 * 60)),
        ] {
            let r = rig("phone");
            let mac = device();
            devices::set_account(vec![listed_device("old-mac")], None);
            list(&[("old-mac", &mac.public, None)]);
            let mut c = controlling(&r.stop, Some(&mac.public));
            c.incoming(&hello("old-mac"));
            assert!(send("old-mac", LinkCommand::Pause), "{why}: not yet");
            end();
            assert!(!send("old-mac", LinkCommand::Pause), "{why}");
            c.incoming(&text(&LinkReport::State(playing())));
            assert_eq!(devices::last_report("old-mac"), None, "{why}");
            assert!(c.done(), "{why}");
            hung_up(c);
        }
        devices::set_account(Vec::new(), None);
    }

    /// A listener of `me`'s that says it is `id`, for one connection.
    fn claims(me: &Arc<Identity>, id: &str) -> (String, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let (me, hello) = (me.clone(), hello(id));
        let serving = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut opened = nearby_tls::accept(stream, Some(&me), HANDSHAKE).unwrap();
            opened.socket.send(Message::text(hello)).unwrap();
            hear(&mut opened.socket, "nothing more");
        });
        (addr, serving)
    }

    /// kim gives a client the id of this account's Mac and shares it with this
    /// account. Whatever the server's list of devices makes of that, the id is
    /// the Mac's: kim's client is not taken for it, dialled or dialling.
    #[test]
    fn an_id_two_accounts_have_is_the_accounts_own_device() {
        let _locks = (lock_store(), lock());
        let r = rig("phone");
        let (mac, kims) = (device(), device());
        list(&[
            ("two-macs", &kims.public, Some("kim")),
            ("two-macs", &mac.public, None),
        ]);
        let owned_by = |owner: Option<&str>| crate::remote::link::LinkDevice {
            owner: owner.map(Into::into),
            ..listed_device("two-macs")
        };
        for devices in [
            vec![],
            vec![owned_by(Some("kim"))],
            vec![owned_by(Some("kim")), owned_by(None)],
        ] {
            devices::set_account(devices.clone(), None);
            for (key, own) in [(&kims, false), (&mac, true)] {
                let (addr, claimed) = claims(key, "two-macs");
                let mut opened = connect(&addr, proof::identity().as_deref()).unwrap();
                assert_eq!(opened.key.as_ref(), Some(&key.public));
                let mut c = controlling(&r.stop, opened.key.as_deref());
                c.incoming(&hear(&mut opened.socket, "hello").unwrap());
                assert_eq!(has_a_place("two-macs"), own, "{devices:?}");
                assert_eq!(send("two-macs", LinkCommand::Pause), own);
                assert_eq!(c.done(), !own);
                assert_eq!(c.proven, own.then_some(Peer::Own));
                hung_up(c);
                drop(opened);
                claimed.join().unwrap();

                let (addr, served) = listener(&r, 1);
                let mut opened = connect(&addr, Some(key)).unwrap();
                opened.socket.send(Message::text(says("two-macs"))).unwrap();
                opened
                    .socket
                    .send(Message::text(text(&LinkCommand::Next)))
                    .unwrap();
                until("the command runs", || !r.ran.lock().is_empty());
                let (_, source) = r.ran.lock().pop().unwrap();
                assert_eq!(source == CommandSource::Account, own);
                assert!(own || source == CommandSource::Stranger, "nor as kim's");
                drop(opened);
                served.join().unwrap();
            }
        }
        devices::set_account(Vec::new(), None);
    }

    /// The Mac was connected to as a stranger, and its key reaches the list:
    /// it is dialled for what it is now, not once the wait has run out.
    #[test]
    fn a_device_that_is_no_longer_what_it_was_is_dialled_again_at_once() {
        let _locks = (lock_store(), lock());
        let _r = rig("phone");
        let mac = device();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let dialler = Dialer {
            stop: Stop::new().unwrap(),
            addr: Arc::new(Mutex::new(addr)),
            redial: Default::default(),
        };
        let (stop, at, redial) = (
            dialler.stop.clone(),
            dialler.addr.clone(),
            dialler.redial.clone(),
        );
        let dialling = std::thread::spawn(move || dial("again".into(), at, stop, redial));
        let accept = || {
            let (stream, _) = listener.accept().unwrap();
            let mut opened = nearby_tls::accept(stream, Some(&mac), HANDSHAKE).unwrap();
            let hello = Message::text(hello("again-mac"));
            opened.socket.send(hello).unwrap();
            until("it has a place", || has_a_place("again-mac"));
            opened
        };
        let mut first = accept();
        list(&[("again-mac", &mac.public, None)]);
        assert!(hear(&mut first.socket, "nothing more").is_none());
        let ended = Instant::now();
        let second = accept();
        assert!(ended.elapsed() < RETRY_MIN / 2, "{:?}", ended.elapsed());
        dialler.stop.stop();
        dialling.join().unwrap();
        drop(second);
    }

    /// A stranger takes no more than a stranger's message, and nor does a
    /// device shared with this account, which takes this one for a stranger.
    /// What is longer is not sent, which would end the connection, and its
    /// sender is told. The shared device may itself send as long a message as
    /// before.
    #[test]
    fn a_command_too_long_for_a_stranger_fails_and_is_not_sent() {
        let _locks = (lock_store(), lock());
        let r = rig("phone");
        let mac = device();
        for (known, own) in [(false, false), (true, false), (true, true)] {
            let owner = (!own).then_some("kim");
            let listed = [("long-mac", &*mac.public, owner)];
            list(if known { &listed } else { &[] });
            let mut c = controlling(&r.stop, Some(&mac.public));
            c.incoming(&hello("long-mac"));
            c.outgoing();
            let longest = c.max_message().unwrap();
            assert_eq!(longest, if known { MAX_MESSAGE } else { STRANGER_MESSAGE });
            let id = crate::remote::acks::next_id();
            let answer = crate::remote::acks::expect(id, "long-mac");
            let command = long_command(STRANGER_MESSAGE + 1024);
            assert!(send_acked("long-mac", command, id));
            assert_eq!(c.outgoing().len(), usize::from(own));
            assert_eq!(answer.try_recv().is_ok(), !own);
            assert!(!c.done());
            hung_up(c);
        }
    }

    fn listed_device(id: &str) -> crate::remote::link::LinkDevice {
        crate::remote::link::LinkDevice {
            id: id.into(),
            name: id.into(),
            platform: "macos".into(),
            linked: true,
            state: None,
            last_seen: None,
            wakeable: None,
            owner: None,
            acks: false,
            tv_pairing: None,
        }
    }

    /// Dialling older apps, which close a TLS connection and take a plain one:
    /// kōan 0.89.1 and 0.90.0, whose nonces carry the mark of a device that
    /// signs its reports, and one from before nonces. As the account's own
    /// device none is sent anything here, so it is reached by the server; as a
    /// stranger each is controlled as the network's are, unsigned.
    #[test]
    fn older_apps_are_dialled_over_plain_ws_as_strangers() {
        let _locks = (lock_store(), lock());
        let r = rig("phone");
        let mac = device();
        for nonce in [r#","nonce":"reports.AAAA""#, ""] {
            for own in [true, false] {
                let listed = [("their-mac", &*mac.public, None)];
                list(if own { &listed } else { &[] });
                let listener = TcpListener::bind("127.0.0.1:0").unwrap();
                let addr = listener.local_addr().unwrap().to_string();
                let older = std::thread::spawn(move || {
                    let (tls, _) = listener.accept().unwrap();
                    assert!(tungstenite::accept(tls).is_err());
                    let (plain, _) = listener.accept().unwrap();
                    let mut socket = tungstenite::accept(plain).unwrap();
                    socket
                        .send(Message::text(format!(
                            r#"{{"type":"hello","id":"their-mac","name":"Mac","platform":"macos","library":null,"acks":true{nonce}}}"#
                        )))
                        .unwrap();
                    let mut heard = Vec::new();
                    while let Ok(message) = socket.read() {
                        if let Message::Text(t) = message {
                            heard.push(t.to_string());
                        }
                    }
                    heard
                });
                let mut opened = connect(&addr, proof::identity().as_deref()).unwrap();
                assert_eq!(opened.key, None);
                let mut c = controlling(&r.stop, None);
                let hello = hear(&mut opened.socket, "hello").unwrap();
                c.incoming(&hello);
                assert_eq!(send("their-mac", LinkCommand::Pause), !own);
                assert_eq!(c.done(), own);
                for text in c.outgoing() {
                    opened.socket.send(Message::text(text)).unwrap();
                }
                hung_up(c);
                let _ = opened.socket.close(None);
                let _ = opened.socket.flush();
                drop(opened);
                let heard = older.join().unwrap();
                assert_eq!(heard.len(), usize::from(!own), "{heard:?}");
                assert!(heard.iter().all(|t| t == r#"{"type":"pause"}"#));
            }
        }
    }

    /// Both ends' real sessions over one connection: a listener in this
    /// process is this device, and is known for it by its id and key.
    #[test]
    fn a_device_that_dials_itself_stops() {
        let _locks = (lock_store(), lock());
        let r = rig("phone");
        let (addr, served) = listener(&r, 1);
        let mut opened = connect(&addr, proof::identity().as_deref()).unwrap();
        let mut c = controlling(&r.stop, opened.key.as_deref());
        let waker = c.waker.clone();
        wire::drive(&mut opened.socket, opened.fd, &waker, &mut c).unwrap();
        assert!(c.this_device);
        drop(opened);
        served.join().unwrap();
    }

    fn lock() -> std::sync::MutexGuard<'static, ()> {
        crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    fn lock_store() -> parking_lot::MutexGuard<'static, ()> {
        crate::remote::devices::tests::STORE_LOCK.lock()
    }

    #[test]
    fn a_disconnected_device_is_held_off_until_reached_for() {
        let _store = crate::remote::devices::tests::STORE_LOCK.lock();
        let addr: std::net::SocketAddr = "[::ffff:192.0.2.77]:50000".parse().unwrap();
        let waker = Waker::new().unwrap();
        let (listed, ended) = Listed::new(&addr, &waker);
        listed.said("held-phone", None);
        let key = listed.0;
        let session = sessions().into_iter().find(|s| s.key == Some(key)).unwrap();
        assert_eq!(session.addr, "192.0.2.77");
        assert!(session.inbound);

        end(key);
        assert!(ended.load(Ordering::Relaxed));
        assert!(held_addr(&addr.ip()));
        drop(listed);
        assert!(sessions().iter().all(|s| s.key != Some(key)));

        // Its id was only its word: held and listed by address alone, so
        // the device it claimed to be is neither held off nor lets it back.
        assert!(!held_id("held-phone"));
        assert!(held().contains(&("192.0.2.77".into(), None)));
        release("held-phone");
        assert!(held_addr(&addr.ip()));
        release_addr("192.0.2.77");
        assert!(!held_addr(&addr.ip()));

        // A shared device's id is its account's choice: held by address.
        let (listed, _) = Listed::new(&addr, &waker);
        listed.said("held-phone", Some(Peer::Shared("other".into())));
        end(listed.0);
        drop(listed);
        assert!(!held_id("held-phone"));
        assert!(held_addr(&addr.ip()));
        release_addr("192.0.2.77");

        // One of the person's own is held by its id too, wherever it
        // connects from, until it is reached for.
        let (listed, ended) = Listed::new(&addr, &waker);
        listed.said("held-phone", Some(Peer::Own));
        end(listed.0);
        assert!(ended.load(Ordering::Relaxed));
        assert!(held_id("held-phone"));
        assert!(held().contains(&("192.0.2.77".into(), Some("held-phone".into()))));
        drop(listed);
        release("held-phone");
        assert!(!held_id("held-phone"));
        assert!(!held_addr(&addr.ip()));

        // Held before it said who it is: only Allow, by address, lets it in.
        let (listed, _) = Listed::new(&addr, &waker);
        end(listed.0);
        drop(listed);
        release("held-phone");
        assert!(held_addr(&addr.ip()));
        // Disconnected twice: held once.
        let (listed, _) = Listed::new(&addr, &waker);
        end(listed.0);
        end(listed.0);
        drop(listed);
        assert_eq!(held().iter().filter(|(a, _)| a == "192.0.2.77").count(), 1);
        release_addr("192.0.2.77");
        assert!(!held_addr(&addr.ip()));
    }
}

#[cfg(test)]
mod admit_tests {
    use super::*;
    use crate::remote::acks;

    /// A stranger who has seen one of this person's ids sends a command it may
    /// not, under that id. It is refused, and the id is still free for the
    /// person's own command when it comes.
    #[test]
    fn a_stranger_cannot_spend_an_id_ahead_of_the_real_command() {
        let id = acks::next_id();
        let refused = std::sync::Arc::new(parking_lot::Mutex::new(None));
        let got = refused.clone();
        let forged = Envelope {
            command: LinkCommand::Sync { full: true },
            ack: Some(id),
        };
        assert!(matches!(
            admit(
                forged,
                |cmd| cmd.from_the_network(false),
                |_| true,
                move |_, o| *got.lock() = Some(o)
            ),
            Admitted::Neither
        ));
        assert!(matches!(*refused.lock(), Some(AckOutcome::Refused { .. })));

        // The real one, under the same id, is acted on.
        let real = Envelope {
            command: LinkCommand::Pause,
            ack: Some(id),
        };
        assert!(matches!(
            admit(real, |cmd| cmd.from_the_network(false), |_| true, |_, _| {}),
            Admitted::Command(LinkCommand::Pause, _, Some(_))
        ));
    }

    /// One it may not send counts against how many it may, so that refusing
    /// them is bounded as running them is.
    #[test]
    fn a_refused_command_spends_the_allowance_first() {
        let sync = || Envelope {
            command: LinkCommand::Sync { full: true },
            ack: Some(acks::next_id()),
        };
        let mut left = 1;
        let mut answers = Vec::new();
        for _ in 0..2 {
            let (tx, rx) = std::sync::mpsc::channel();
            let in_budget = |_: &mut LinkCommand| {
                left -= 1;
                left >= 0
            };
            admit(sync(), |_| None, in_budget, move |_, o| tx.send(o).unwrap());
            answers.push(rx.try_recv().unwrap());
        }
        assert!(matches!(
            answers[..],
            [AckOutcome::Refused { .. }, AckOutcome::Failed { .. }]
        ));
    }
}

#[cfg(test)]
mod place_tests {
    use super::*;

    #[test]
    fn a_listed_devices_name_needs_its_proof() {
        let proven_as_listed = |listed, proven: Option<Peer>| {
            super::proven_as_listed(listed, true, false, proven.as_ref())
        };
        // A stranger is taken at its word: there is nothing else.
        assert!(super::proven_as_listed(None, false, false, None));
        // Not in the server's list of devices, and a key says otherwise.
        assert!(!proven_as_listed(None, None));
        assert!(proven_as_listed(None, Some(Peer::Shared("b".into()))));
        // The account's own phone, proven, and an impostor using its id.
        assert!(proven_as_listed(Some(None), Some(Peer::Own)));
        assert!(!proven_as_listed(Some(None), None));
        assert!(!proven_as_listed(
            Some(None),
            Some(Peer::Shared("b".into()))
        ));
        // A device shared by account b, proven as b's, and not as another's.
        let shared = || Some(Some("b".to_string()));
        assert!(proven_as_listed(shared(), Some(Peer::Shared("b".into()))));
        assert!(!proven_as_listed(shared(), Some(Peer::Shared("c".into()))));
        assert!(!proven_as_listed(shared(), None));
    }

    /// The account has a key of its own listed for the id: only its device will
    /// do, though the list of devices has none under it, or has kim's.
    #[test]
    fn an_id_with_an_own_key_is_the_own_devices_alone() {
        for listed in [None, Some(None), Some(Some("kim".to_string()))] {
            let own = |proven: Option<Peer>| {
                super::proven_as_listed(listed.clone(), true, true, proven.as_ref())
            };
            assert!(own(Some(Peer::Own)), "{listed:?}");
            assert!(!own(Some(Peer::Shared("kim".into()))), "{listed:?}");
            assert!(!own(None), "{listed:?}");
        }
    }
}
