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
//! A peer that proves it is one of this account's devices, or one shared with
//! it, is trusted as that rather than by the connection it came over: the
//! listener's `Hello` carries a nonce, and the two ends sign each other's
//! (`remote::proof`). After that every command is signed, and every report
//! back when both ends know to. A peer that proves nothing is a stranger or,
//! under Full control, a nearby device, as before.

use std::collections::HashMap;
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use crate::config::{Config, DEVICES_PORT};
use crate::remote::acks::{AckOutcome, Envelope};
use crate::remote::devices;
use crate::remote::link::{CommandSource, LinkCommand, LinkHello, LinkReport, LinkState, Local};
use crate::remote::proof::{self, Peer, Proven};
use crate::remote::wire::{self, Waker};

pub const SERVICE: &str = "_koan._tcp";

/// The proof's frames, beside the link's messages on a nearby connection.
/// Tagged apart from every `LinkCommand` and `LinkReport`, and sent only to a
/// peer whose part in the handshake shows it knows them: the listener's
/// `Hello` nonce, the dialler's `NearbyAuth`.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub(crate) enum ProofFrame {
    /// The dialler: who it is, its nonce, and its signature over both nonces.
    #[serde(rename = "nearbyAuth")]
    Auth {
        id: String,
        nonce: String,
        sig: String,
    },
    /// The listener's answer: whether it took the dialler for the account's
    /// or a shared device, and its own signature, when it has a key.
    #[serde(rename = "nearbyProof")]
    Proof {
        verified: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sig: Option<String>,
    },
    /// A command from a proven dialler, as JSON, signed for this session.
    #[serde(rename = "nearbySigned")]
    Signed {
        seq: u64,
        sig: String,
        command: String,
    },
    /// A report from a listener that signs them, as JSON, signed for this
    /// session.
    #[serde(rename = "nearbySignedReport")]
    SignedReport {
        seq: u64,
        sig: String,
        report: String,
    },
}

fn frame(f: &ProofFrame) -> Option<String> {
    serde_json::to_string(f).ok()
}

/// A connection this app made to another, once it has said who it is.
struct Conn {
    outbox: Vec<Envelope>,
    waker: Arc<Waker>,
    /// Who the listener proved to be, if it proved anything.
    proven: Option<proof::Peer>,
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
    /// Its device id: as its proof or its `Hello` gave it. `None` from a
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

/// Whether connections from `ip` are refused.
fn refused(ip: &std::net::IpAddr) -> bool {
    let ip = ip.to_canonical().to_string();
    Config::cached().devices.refused.contains(&ip)
}

/// A connection to this device, listed for as long as it is held.
struct Listed(u64);

impl Listed {
    fn new(addr: &std::net::SocketAddr, waker: &Arc<Waker>) -> (Self, Arc<AtomicBool>) {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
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
    // Asked before the connections are held: the device store is not to be
    // locked under them.
    queue(id, devices::listed_owner(id), envelope)
}

/// `send_envelope`, for a device the server lists as `listed`.
fn queue(id: &str, listed: Option<Option<String>>, envelope: Envelope) -> bool {
    let mut conns = CONNS.lock();
    let Some(conn) = conns.as_mut().and_then(|c| c.get_mut(id)) else {
        return false;
    };
    // Anyone on the network can say it is the account's phone. What is meant
    // for one of the account's devices, or one shared with it, goes only to a
    // listener that proved it is that device; otherwise by the link.
    if !proven_as_listed(listed, conn.proven.as_ref()) {
        log::info!("nearby: {id} has not proved it is that device; not sent here");
        return false;
    }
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
                let Some(host) = HostSlot::take(addr.ip()) else {
                    log::warn!("nearby: {addr} has {MAX_PER_HOST} connections already; hung up");
                    continue;
                };
                let Some(slot) = Slot::take(&CONNECTIONS, MAX_CONNECTIONS) else {
                    log::warn!("nearby: {addr} connected past {MAX_CONNECTIONS} others; hung up");
                    continue;
                };
                log::info!("nearby: {addr} connected");
                let (local, stop) = (local.clone(), stop.clone());
                let _ = std::thread::Builder::new()
                    .name("koan-nearby-peer".into())
                    .spawn(move || {
                        let _slots = (host, slot);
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
/// `MAX_CONNECTIONS`, at most `MAX_PER_HOST` of them from one address, and at
/// most `MAX_STRANGERS` that stay once they have proved nothing. The rest are
/// only ever held for a handshake and the proof that follows, each under its
/// own deadline, so a device that can prove itself finds room unless many
/// hosts are churning connections at once.
const MAX_CONNECTIONS: usize = 32;
const MAX_STRANGERS: usize = 16;
const MAX_PER_HOST: usize = 4;

/// How long a connection has to complete the WebSocket handshake.
const HANDSHAKE: Duration = Duration::from_secs(10);

/// How long a connection has to prove itself before it counts as a stranger.
const PROVE_WINDOW: Duration = Duration::from_secs(10);

/// The largest message either end of a nearby connection may send. The
/// largest real one is a command naming every track it plays, signed: about
/// 42 bytes a track, so this is room for some 200,000. A state carries only
/// the part of a long queue around the current track.
const MAX_MESSAGE: usize = 8 * 1024 * 1024;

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

/// Both ends' WebSocket limits. The write buffer holds one message beyond
/// the usual buffer: a peer that stops reading is hung up on, not queued for.
fn socket_config() -> tungstenite::protocol::WebSocketConfig {
    let config = tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE));
    let cap = config.write_buffer_size + MAX_MESSAGE;
    config.max_write_buffer_size(cap)
}

/// Complete the server side of the WebSocket handshake within `deadline`,
/// however slowly the request arrives. Leaves the socket non-blocking.
fn handshake(
    stream: TcpStream,
    deadline: Duration,
) -> Result<tungstenite::WebSocket<TcpStream>, String> {
    use tungstenite::HandshakeError;
    let started = Instant::now();
    stream.set_nonblocking(true).map_err(|e| e.to_string())?;
    let fd = stream.as_raw_fd();
    let mut attempt = tungstenite::accept_with_config(stream, Some(socket_config()));
    loop {
        match attempt {
            Ok(socket) => return Ok(socket),
            Err(HandshakeError::Failure(e)) => return Err(e.to_string()),
            Err(HandshakeError::Interrupted(mid)) => {
                let left = deadline
                    .checked_sub(started.elapsed())
                    .filter(|left| !left.is_zero())
                    .ok_or("no handshake in time")?;
                // Only reads wait on the peer; the response is a few hundred
                // bytes, so a write that would block is retried soon after.
                let mut fds = [libc::pollfd {
                    fd,
                    events: libc::POLLIN,
                    revents: 0,
                }];
                let ms = left.as_millis().min(100) as i32;
                // SAFETY: a live array of the length given.
                unsafe { libc::poll(fds.as_mut_ptr(), 1, ms) };
                attempt = mid.handshake();
            }
        }
    }
}

/// Serve one device that connected to this one.
fn serve(
    stream: TcpStream,
    addr: std::net::SocketAddr,
    local: &Local,
    stop: &Arc<Stop>,
) -> Result<(), String> {
    let mut socket = handshake(stream, HANDSHAKE)?;
    let fd = socket.get_ref().as_raw_fd();
    let _ = socket.get_ref().set_nodelay(true);
    let waker = Waker::new().map_err(|e| e.to_string())?;
    wire::wake_on_engine_change(&waker);
    stop.also_wake(&waker);
    let mut session = Serving {
        listed: Some(Listed::new(&addr, &waker)),
        local,
        stop,
        greeted: false,
        sent: Default::default(),
        budget: Budget::tracks(),
        flood: Budget::commands(),
        waker: waker.clone(),
        levels: None,
        answers: Default::default(),
        nonce: proof::nonce(),
        answered: false,
        proven: None,
        reports: None,
        pending: Vec::new(),
        since: Instant::now(),
        stranger: None,
        crowded: false,
    };
    wire::drive(&mut socket, fd, &waker, &mut session)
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
    /// What the dialler is asked to sign over: `None` asks for no proof, as
    /// when the system has no random bytes to give.
    nonce: Option<String>,
    /// Its `NearbyAuth` has been answered; a second is ignored.
    answered: bool,
    /// The dialler, once proven, and the session its commands are signed for.
    proven: Option<(Proven, proof::Session)>,
    /// The session this end's reports are signed for, once the handshake
    /// says both ends sign them.
    reports: Option<proof::Session>,
    /// Proof frames to send.
    pending: Vec<String>,
    /// This connection as Settings lists it, and the flag that ends it.
    listed: Option<(Listed, Arc<AtomicBool>)>,
    /// When the handshake finished.
    since: Instant,
    /// Its place among `MAX_STRANGERS`, once it has proved nothing.
    stranger: Option<Slot>,
    /// It proved nothing and there was no room for another stranger.
    crowded: bool,
}

impl Serving<'_> {
    /// Count the dialler among the strangers once it has proved nothing, by
    /// answer or by silence, and hang up when they are full.
    fn place(&mut self) {
        if self.proven.is_some() || self.stranger.is_some() || self.crowded {
            return;
        }
        if !self.answered && self.since.elapsed() < PROVE_WINDOW {
            return;
        }
        match Slot::take(&STRANGERS, MAX_STRANGERS) {
            Some(slot) => self.stranger = Some(slot),
            None => {
                log::warn!("nearby: {MAX_STRANGERS} unproven devices connected already; hung up");
                self.crowded = true;
            }
        }
    }

    fn proof(&mut self, frame_in: ProofFrame) {
        match frame_in {
            ProofFrame::Auth { id, nonce, sig } => {
                if std::mem::replace(&mut self.answered, true) {
                    return;
                }
                let Some(listen_nonce) = self.nonce.clone() else {
                    return;
                };
                let me = &self.local.identity.device_id;
                let proven = proof::verify_dial(me, &id, &listen_nonce, &nonce, &sig);
                let verified = proven.is_some();
                match &proven {
                    Some(p) => log::info!("nearby: {id} proved itself: {:?}", p.peer),
                    None => log::info!("nearby: {id} proved nothing; trusted as the network is"),
                }
                if let Some((listed, ended)) = &self.listed {
                    listed.said(&id, proven.as_ref().map(|p| p.peer.clone()));
                    if held_id(&id) {
                        ended.store(true, Ordering::Relaxed);
                    }
                }
                self.proven =
                    proven.map(|p| (p, proof::Session::new(me, &id, &listen_nonce, &nonce)));
                if self.proven.is_some() {
                    self.stranger = None;
                }
                let sig = proof::sign_listen(&id, me, &nonce, &listen_nonce, verified);
                if sig.is_some() && proof::signs_reports(&listen_nonce, &nonce) {
                    self.reports = Some(proof::Session::reports(me, &id, &listen_nonce, &nonce));
                    // Sent again, signed: a state slipped in ahead of the
                    // handshake would otherwise stand until the next change.
                    self.sent = Default::default();
                }
                self.pending
                    .extend(frame(&ProofFrame::Proof { verified, sig }));
            }
            ProofFrame::Signed { seq, sig, command } => {
                let Some((by, session)) = self.proven.as_mut() else {
                    log::warn!("nearby: a signed command from a peer that proved nothing; refused");
                    return;
                };
                if !session.accept(by, seq, &sig, &command) {
                    log::warn!("nearby: a command not signed for this connection; refused");
                    return;
                }
                let envelope = match Envelope::parse(&command) {
                    Ok(envelope) => envelope,
                    Err(e) => {
                        log::warn!(
                            "nearby: not a command ({e}): {}",
                            crate::helpers::truncate_bytes(&command, 200)
                        );
                        crate::remote::acks::refuse_unread(&command, self.answer());
                        return;
                    }
                };
                let peer = by.peer.clone();
                self.run(envelope, &peer);
            }
            ProofFrame::Proof { .. } | ProofFrame::SignedReport { .. } => {}
        }
    }

    /// A command from a proven peer: from one of the account's devices,
    /// what one device may have another do, with the account's powers; from a
    /// shared device, the playback set, as that account's request.
    fn run(&mut self, envelope: Envelope, peer: &Peer) {
        let source_of = |cmd: &LinkCommand| match peer {
            Peer::Own if cmd.relayable() => Some(CommandSource::Account),
            Peer::Shared(_) if cmd.allowed_playback() => Some(CommandSource::Shared),
            _ => None,
        };
        let admitted = admit(envelope, source_of, self.answer());
        self.dispatch(admitted);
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

    fn dispatch(&mut self, admitted: Admitted) {
        match admitted {
            Admitted::Levels(on, pending) => {
                self.levels = on.then(|| crate::remote::levels::feed().watch(&self.waker));
                if let Some(pending) = pending {
                    pending.finish(AckOutcome::Done);
                }
            }
            Admitted::Command(mut cmd, source, pending) => {
                if !self.flood.take() || (!cmd.track_ids_mut().is_empty() && !self.budget.take()) {
                    log::warn!("nearby: commands arriving too fast; refused");
                    if let Some(pending) = pending {
                        pending.finish(AckOutcome::Failed {
                            error: "too many commands at once".into(),
                        });
                    }
                    return;
                }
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
    fn deadline(&self) -> Option<Instant> {
        let placed = self.proven.is_some() || self.stranger.is_some() || self.crowded;
        (!placed).then(|| self.since + PROVE_WINDOW)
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
                nonce: self.nonce.clone(),
            }));
            self.greeted = true;
        }
        out.append(&mut self.answers.lock());
        if let Some(now) = self
            .sent
            .next(|| for_the_network((self.local.state)(), full_control()))
        {
            out.push(LinkReport::State(now));
        }
        if let Some(f) = self.levels.as_mut().and_then(|w| w.take()) {
            out.push(LinkReport::Levels { f });
        }
        // The proof goes first: the dialler checks what follows against it.
        let mut texts = std::mem::take(&mut self.pending);
        for report in out {
            let Ok(json) = serde_json::to_string(&report) else {
                continue;
            };
            match &mut self.reports {
                Some(session) => match session.sign(&json) {
                    Some((seq, sig)) => texts.extend(frame(&ProofFrame::SignedReport {
                        seq,
                        sig,
                        report: json,
                    })),
                    // Signed out since: the dialler refuses anything unsigned.
                    None => log::warn!("nearby: no key to sign a report with; dropped"),
                },
                None => texts.push(json),
            }
        }
        texts
    }

    fn incoming(&mut self, text: &str) {
        if let Ok(f) = serde_json::from_str::<ProofFrame>(text) {
            return self.proof(f);
        }
        let envelope = match Envelope::parse(text) {
            Ok(envelope) => envelope,
            Err(e) => {
                log::warn!(
                    "nearby: not a command ({e}): {}",
                    crate::helpers::truncate_bytes(text, 200)
                );
                // A proven peer's commands come signed; this is not one.
                if self.proven.is_none() {
                    crate::remote::acks::refuse_unread(text, self.answer());
                }
                return;
            }
        };
        // A proven peer signs everything; an unsigned command on its
        // connection is one slipped into the stream.
        if self.proven.is_some() {
            log::warn!(
                "nearby: an unsigned command on a proven connection; refused: {:?}",
                envelope.command
            );
            return;
        }
        let full = full_control();
        let admitted = admit(envelope, |cmd| cmd.from_the_network(full), self.answer());
        self.dispatch(admitted);
    }

    fn done(&self) -> bool {
        self.crowded
            || self.stop.stopped()
            || self
                .listed
                .as_ref()
                .is_some_and(|(_, ended)| ended.load(Ordering::Relaxed))
    }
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

/// Admit a command from the network: checked against what this device lets
/// the network do (`full` control or a stranger's set) before its id is
/// taken, so a refused command answers `refused` and leaves the id free. A
/// stranger who has seen one of this person's ids then cannot spend it ahead
/// of the real command.
fn admit(
    envelope: Envelope,
    source_of: impl FnOnce(&LinkCommand) -> Option<crate::remote::link::CommandSource>,
    answer: impl FnOnce(u64, AckOutcome) + Send + 'static,
) -> Admitted {
    let source = match &envelope.command {
        LinkCommand::WatchLevels { .. } => None,
        cmd => match source_of(cmd) {
            Some(source) => Some(source),
            None => {
                log::warn!("nearby: refused {cmd:?}");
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
        match connect(&addr) {
            Ok(mut socket) => {
                let fd = socket.get_ref().as_raw_fd();
                let Ok(waker) = Waker::new() else { return };
                stop.also_wake(&waker);
                let mut session = Controlling {
                    stop: &stop,
                    waker: waker.clone(),
                    key: &key,
                    addr: &addr,
                    id: None,
                    this_device: false,
                    duplicate: false,
                    handshake: Handshake::Plain,
                    proven: None,
                    reports: None,
                    pending: Vec::new(),
                };
                let result = wire::drive(&mut socket, fd, &waker, &mut session);
                // It answered with a hello: it is on this network, even if it
                // was hung up on as a duplicate of a connection it made here.
                reached |= session.id.is_some();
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

fn connect(addr: &str) -> Result<tungstenite::WebSocket<TcpStream>, String> {
    let host_port = if addr
        .rsplit_once(':')
        .is_some_and(|(_, p)| p.parse::<u16>().is_ok())
        && !addr.ends_with(']')
    {
        addr.to_string()
    } else {
        format!("{addr}:{DEVICES_PORT}")
    };
    let targets = host_port.to_socket_addrs().map_err(|e| e.to_string())?;
    let mut last = "no address".to_string();
    for target in targets {
        match TcpStream::connect_timeout(&target, Duration::from_secs(3)) {
            Ok(stream) => {
                stream
                    .set_read_timeout(Some(Duration::from_secs(10)))
                    .map_err(|e| e.to_string())?;
                let url = format!("ws://{host_port}/");
                let (socket, _) = tungstenite::client::client_with_config(
                    url.as_str(),
                    stream,
                    Some(socket_config()),
                )
                .map_err(|e| e.to_string())?;
                socket
                    .get_ref()
                    .set_nonblocking(true)
                    .map_err(|e| e.to_string())?;
                let _ = socket.get_ref().set_nodelay(true);
                return Ok(socket);
            }
            Err(e) => last = e.to_string(),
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
    id: Option<String>,
    this_device: bool,
    /// Already connected to this device another way: announced and typed in.
    duplicate: bool,
    handshake: Handshake,
    /// Who the listener proved to be, if it proved anything.
    proven: Option<proof::Peer>,
    /// The listener, and the session its reports are signed for, once it has
    /// proved itself and the handshake says it signs them: from then on an
    /// unsigned report is one slipped into the stream.
    reports: Option<(Proven, proof::Session)>,
    /// Proof frames to send.
    pending: Vec<String>,
}

/// Where this end of a connection is in proving itself.
enum Handshake {
    /// Nothing proven, as with a listener that predates proofs or a device
    /// with no key: commands go as they are, and are trusted as the network
    /// is.
    Plain,
    /// Signed and sent; commands wait for the answer, so none goes out
    /// before the connection is settled.
    Awaiting {
        listener: String,
        me: String,
        listen_nonce: String,
        dial_nonce: String,
    },
    /// Proven: every command is signed for this session.
    Signed(proof::Session),
}

impl Controlling<'_> {
    /// Answer a listener that asked for proof, if this device has one to give.
    fn prove(&mut self, listener: &str, listen_nonce: String) {
        let Some(me) = devices::this_id() else { return };
        let Some(dial_nonce) = proof::nonce() else {
            return;
        };
        let Some(sig) = proof::sign_dial(listener, &me, &listen_nonce, &dial_nonce) else {
            return;
        };
        self.pending.extend(frame(&ProofFrame::Auth {
            id: me.clone(),
            nonce: dial_nonce.clone(),
            sig,
        }));
        self.handshake = Handshake::Awaiting {
            listener: listener.to_owned(),
            me,
            listen_nonce,
            dial_nonce,
        };
    }

    fn answered(&mut self, verified: bool, sig: Option<String>) {
        let Handshake::Awaiting {
            listener,
            me,
            listen_nonce,
            dial_nonce,
        } = &self.handshake
        else {
            return;
        };
        let listener_is = sig.and_then(|sig| {
            proof::verify_listen(me, listener, dial_nonce, listen_nonce, verified, &sig)
        });
        log::info!(
            "nearby: {listener} {} us; it proved itself: {:?}",
            if verified { "took" } else { "did not take" },
            listener_is.as_ref().map(|p| &p.peer)
        );
        self.reports = listener_is
            .clone()
            .filter(|_| proof::signs_reports(listen_nonce, dial_nonce))
            .map(|p| {
                let session = proof::Session::reports(listener, me, listen_nonce, dial_nonce);
                (p, session)
            });
        self.proven = listener_is.map(|p| p.peer);
        if let Some(id) = &self.id
            && let Some(conn) = CONNS.lock().as_mut().and_then(|c| c.get_mut(id))
        {
            conn.proven = self.proven.clone();
        }
        devices::touch();
        self.handshake = if verified {
            Handshake::Signed(proof::Session::new(listener, me, listen_nonce, dial_nonce))
        } else {
            Handshake::Plain
        };
    }
}

impl wire::Session for Controlling<'_> {
    fn outgoing(&mut self) -> Vec<String> {
        let mut out = std::mem::take(&mut self.pending);
        if matches!(self.handshake, Handshake::Awaiting { .. }) {
            return out;
        }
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
        for command in commands {
            let Ok(json) = serde_json::to_string(&command) else {
                continue;
            };
            match &mut self.handshake {
                Handshake::Signed(session) => match session.sign(&json) {
                    Some((seq, sig)) => out.extend(frame(&ProofFrame::Signed {
                        seq,
                        sig,
                        command: json,
                    })),
                    // Signed out since: a proven listener refuses anything
                    // unsigned, so there is nothing to send it.
                    None => log::warn!("nearby: no key to sign with; {command:?} dropped"),
                },
                _ => out.push(json),
            }
        }
        out
    }

    fn incoming(&mut self, text: &str) {
        if let Ok(ProofFrame::Proof { verified, sig }) = serde_json::from_str(text) {
            return self.answered(verified, sig);
        }
        if let Some(report) = self.checked(text) {
            self.report(&report);
        }
    }

    fn done(&self) -> bool {
        self.this_device
            || self.duplicate
            || self.stop.stopped()
            || self.id.as_deref().is_some_and(held_id)
    }
}

impl Controlling<'_> {
    /// The report `text` is or carries, if it is one to read. Once the
    /// listener signs its reports, only those it signed for this connection,
    /// in order. Before then, or from a listener this end cannot check, a
    /// report signed or not is trusted as the network is.
    fn checked<'t>(&mut self, text: &'t str) -> Option<std::borrow::Cow<'t, str>> {
        if let Ok(ProofFrame::SignedReport { seq, sig, report }) = serde_json::from_str(text) {
            if let Some((by, session)) = self.reports.as_mut()
                && !session.accept(by, seq, &sig, &report)
            {
                log::warn!("nearby: a report not signed for this connection; refused");
                return None;
            }
            return Some(report.into());
        }
        if self.reports.is_some() {
            log::warn!("nearby: an unsigned report on a connection that signs them; refused");
            return None;
        }
        Some(text.into())
    }

    /// The listener's id, if what it reports can be taken as that device's:
    /// see `proven_as_listed`.
    fn vouched(&self) -> Option<&str> {
        let id = self.id.as_deref()?;
        let vouched = proven_as_listed(devices::listed_owner(id), self.proven.as_ref());
        if !vouched {
            log::debug!("nearby: a report from {id}, which did not prove it is; ignored");
        }
        vouched.then_some(id)
    }

    fn report(&mut self, text: &str) {
        match serde_json::from_str::<LinkReport>(text) {
            Ok(LinkReport::Hello(mut hello)) => {
                if devices::this_id().as_deref() == Some(hello.id.as_str()) {
                    self.this_device = true;
                    return;
                }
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
                        proven: None,
                        addr: self.addr.to_string(),
                        since: chrono::Utc::now().timestamp(),
                    },
                );
                self.id = Some(hello.id.clone());
                log::info!("nearby: found {} ({})", hello.name, hello.platform);
                // The nonce is this connection's, and not to be remembered.
                if let Some(nonce) = hello.nonce.take() {
                    self.prove(&hello.id, nonce);
                }
                drop(guard);
                set_blocked(false);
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
            // From a listed device that did not prove it is that device, the
            // link's word stands: a Hello stripped of its nonce on the way
            // would otherwise have this end take anything for that device's.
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

/// Whether a listener is the device it said it is in its `Hello`, which
/// anyone can say, as far as commands to it and answers from it go. One of
/// the account's devices (`listed` is `Some(None)`) or one shared with it
/// (`Some(Some(owner))`) must have proved it is that device, under that
/// account; a stranger's word is all there is of a stranger.
fn proven_as_listed(listed: Option<Option<String>>, proven: Option<&proof::Peer>) -> bool {
    match listed {
        None => true,
        Some(None) => proven == Some(&proof::Peer::Own),
        Some(Some(owner)) => matches!(proven, Some(proof::Peer::Shared(o)) if *o == owner),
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

    #[test]
    fn a_served_connection_refuses_oversized_messages() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = std::thread::spawn(move || {
            let stream = TcpStream::connect(addr).unwrap();
            let (mut socket, _) = tungstenite::client(format!("ws://{addr}/"), stream).unwrap();
            socket
                .send(tungstenite::Message::text("x".repeat(1024)))
                .unwrap();
            let _ = socket.send(tungstenite::Message::text("x".repeat(MAX_MESSAGE + 1)));
        });
        let (stream, _) = listener.accept().unwrap();
        let mut socket = tungstenite::accept_with_config(stream, Some(socket_config())).unwrap();
        assert_eq!(socket.read().unwrap().len(), 1024);
        assert!(matches!(
            socket.read(),
            Err(tungstenite::Error::Capacity(_))
        ));
        // Hanging up frees the client from the rest of its write.
        drop(socket);
        client.join().unwrap();
    }

    #[test]
    fn a_trickled_handshake_runs_out_of_time() {
        use std::io::Write as _;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let done = Arc::new(AtomicBool::new(false));
        let trickle = {
            let done = done.clone();
            std::thread::spawn(move || {
                let mut stream = TcpStream::connect(addr).unwrap();
                while !done.load(Ordering::Relaxed) {
                    if stream.write_all(b"G").is_err() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            })
        };
        let (stream, _) = listener.accept().unwrap();
        let started = Instant::now();
        assert!(handshake(stream, Duration::from_millis(300)).is_err());
        assert!(started.elapsed() < Duration::from_secs(2));
        done.store(true, Ordering::Relaxed);
        trickle.join().unwrap();

        // A whole request in time is a socket.
        let client = std::thread::spawn(move || {
            let stream = TcpStream::connect(addr).unwrap();
            tungstenite::client(format!("ws://{addr}/"), stream).is_ok()
        });
        let (stream, _) = listener.accept().unwrap();
        assert!(handshake(stream, Duration::from_secs(5)).is_ok());
        assert!(client.join().unwrap());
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

    // --- Proof, from the listening end -------------------------------------

    use super::*;
    use crate::remote::link::LinkDeviceKey;
    use crate::remote::wire::Session as _;

    /// A listener "mac", signed in and holding a key list, with what it ran.
    struct Rig {
        _dir: tempfile::TempDir,
        local: Local,
        stop: Arc<Stop>,
        ran: Arc<Mutex<Vec<(LinkCommand, CommandSource)>>>,
    }

    /// This process's keypair stands for every device: `keys` lists who holds
    /// it, as the server would.
    fn rig(keys: &[(&str, Option<&str>)]) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        crate::config::set_config_dir(dir.path());
        Config::persist(|c| {
            c.remote.enabled = true;
            c.remote.url = "http://koan.test".into();
            c.remote.username = "jo".into();
            c.remote.api_key = "key".into();
            c.remote.device_key = proof::new_device_key().unwrap();
        })
        .unwrap();
        let public = proof::public_key().unwrap();
        proof::keep(
            keys.iter()
                .map(|(id, owner)| LinkDeviceKey {
                    id: (*id).into(),
                    key: public.clone(),
                    owner: owner.map(Into::into),
                })
                .collect(),
            proof::account_of(&Config::cached()),
        );
        let ran = Arc::new(Mutex::new(Vec::new()));
        let seen = ran.clone();
        Rig {
            _dir: dir,
            local: Local {
                identity: crate::remote::link::LinkIdentity {
                    name: "Mac".into(),
                    platform: "macos".into(),
                    device_id: "mac".into(),
                    files: "",
                },
                state: Arc::new(LinkState::default),
                on_command: Arc::new(move |cmd, source, _| seen.lock().push((cmd, source))),
            },
            stop: Stop::new().unwrap(),
            ran,
        }
    }

    fn serving<'a>(r: &'a Rig) -> Serving<'a> {
        Serving {
            local: &r.local,
            stop: &r.stop,
            greeted: false,
            sent: Default::default(),
            budget: Budget::tracks(),
            flood: Budget::commands(),
            waker: Waker::new().unwrap(),
            levels: None,
            answers: Default::default(),
            nonce: proof::nonce(),
            answered: false,
            proven: None,
            reports: None,
            pending: Vec::new(),
            listed: None,
            since: Instant::now(),
            stranger: None,
            crowded: false,
        }
    }

    fn json(f: &ProofFrame) -> String {
        frame(f).unwrap()
    }

    /// The dialler `dialer`'s half of the handshake, from this process's key.
    fn auth(s: &mut Serving, dialer: &str) -> (String, proof::Session) {
        auth_with(s, dialer, proof::nonce().unwrap())
    }

    /// The same, over the nonce `dial_nonce`.
    fn auth_with(s: &mut Serving, dialer: &str, dial_nonce: String) -> (String, proof::Session) {
        let listen_nonce = s.nonce.clone().unwrap();
        let sig = proof::sign_dial("mac", dialer, &listen_nonce, &dial_nonce).unwrap();
        let session = proof::Session::new("mac", dialer, &listen_nonce, &dial_nonce);
        s.incoming(&json(&ProofFrame::Auth {
            id: dialer.into(),
            nonce: dial_nonce.clone(),
            sig,
        }));
        (dial_nonce, session)
    }

    fn signed(session: &mut proof::Session, cmd: &LinkCommand) -> String {
        let command = serde_json::to_string(cmd).unwrap();
        let (seq, sig) = session.sign(&command).unwrap();
        json(&ProofFrame::Signed { seq, sig, command })
    }

    fn answer(s: &mut Serving) -> (bool, Option<String>) {
        let out = wire::Session::outgoing(s);
        out.iter()
            .find_map(|t| match serde_json::from_str::<ProofFrame>(t) {
                Ok(ProofFrame::Proof { verified, sig }) => Some((verified, sig)),
                _ => None,
            })
            .expect("an answer")
    }

    #[test]
    fn an_own_device_that_proves_itself_runs_with_the_accounts_powers() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let r = rig(&[("phone", None), ("mac", None)]);
        let mut s = serving(&r);
        let hello = wire::Session::outgoing(&mut s);
        let listen_nonce = s.nonce.clone().unwrap();
        assert!(
            hello[0].contains(&listen_nonce),
            "the Hello carries the nonce"
        );

        let (dial_nonce, mut session) = auth(&mut s, "phone");
        let (verified, sig) = answer(&mut s);
        assert!(verified);
        // The listener proves itself back.
        let proven = proof::verify_listen(
            "phone",
            "mac",
            &dial_nonce,
            &listen_nonce,
            true,
            &sig.unwrap(),
        );
        assert_eq!(proven.map(|p| p.peer), Some(proof::Peer::Own));

        let sync = LinkCommand::Sync { full: true };
        let frame = signed(&mut session, &sync);
        s.incoming(&frame);
        // Replayed: refused.
        s.incoming(&frame);
        // Unsigned, on a proven connection: refused, whatever it is.
        s.incoming(&serde_json::to_string(&LinkCommand::Pause).unwrap());
        // The server's news, signed by the account's own device: refused.
        s.incoming(&signed(
            &mut session,
            &LinkCommand::DeviceKeys { keys: vec![] },
        ));
        s.incoming(&signed(&mut session, &LinkCommand::Next));

        let ran = r.ran.lock();
        assert_eq!(
            *ran,
            vec![
                (sync, CommandSource::Account),
                (LinkCommand::Next, CommandSource::Account),
            ]
        );
    }

    #[test]
    fn a_listener_signs_its_reports_when_both_ends_do() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let r = rig(&[("phone", None), ("mac", None)]);
        let mut s = serving(&r);
        wire::Session::outgoing(&mut s);
        let listen_nonce = s.nonce.clone().unwrap();
        let (dial_nonce, _) = auth(&mut s, "phone");
        let out = wire::Session::outgoing(&mut s);
        let Ok(ProofFrame::Proof { sig, .. }) = serde_json::from_str(&out[0]) else {
            panic!("the proof goes first: {out:?}");
        };
        let mac = proof::verify_listen(
            "phone",
            "mac",
            &dial_nonce,
            &listen_nonce,
            true,
            &sig.unwrap(),
        )
        .unwrap();
        let mut session = proof::Session::reports("mac", "phone", &listen_nonce, &dial_nonce);
        let reports: Vec<String> = out[1..]
            .iter()
            .map(|t| match serde_json::from_str(t) {
                Ok(ProofFrame::SignedReport { seq, sig, report }) => {
                    assert!(session.accept(&mac, seq, &sig, &report));
                    report
                }
                _ => panic!("unsigned: {t}"),
            })
            .collect();
        assert!(
            reports.iter().any(|r| r.contains(r#""type":"state""#)),
            "the state is sent again, signed: {reports:?}"
        );
    }

    #[test]
    fn a_listener_reports_unsigned_to_an_older_dialler() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let r = rig(&[("phone", None), ("mac", None)]);
        let mut s = serving(&r);
        wire::Session::outgoing(&mut s);
        // An older dialler's nonce carries no mark.
        auth_with(&mut s, "phone", "b2xkZXI=".into());
        assert!(answer(&mut s).0);
        s.sent = Default::default();
        let out = wire::Session::outgoing(&mut s);
        assert!(!out.is_empty());
        assert!(
            out.iter()
                .all(|t| serde_json::from_str::<LinkReport>(t).is_ok()),
            "{out:?}"
        );
    }

    fn controlling<'a>(stop: &'a Arc<Stop>) -> Controlling<'a> {
        Controlling {
            stop,
            waker: Waker::new().unwrap(),
            key: "id:mac",
            addr: "10.0.0.2:7979",
            id: None,
            this_device: false,
            duplicate: false,
            handshake: Handshake::Plain,
            proven: None,
            reports: None,
            pending: Vec::new(),
        }
    }

    /// The dialler's side: the listener "mac" answers its proof, signed.
    fn answered(c: &mut Controlling, listen_nonce: &str, dial_nonce: &str) {
        c.handshake = Handshake::Awaiting {
            listener: "mac".into(),
            me: "phone".into(),
            listen_nonce: listen_nonce.into(),
            dial_nonce: dial_nonce.into(),
        };
        let sig = proof::sign_listen("phone", "mac", dial_nonce, listen_nonce, true);
        c.answered(true, sig);
    }

    #[test]
    fn a_dialler_reads_only_reports_signed_for_its_connection() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _r = rig(&[("phone", None), ("mac", None)]);
        let stop = Stop::new().unwrap();
        let mut c = controlling(&stop);
        let (listen_nonce, dial_nonce) = (proof::nonce().unwrap(), proof::nonce().unwrap());
        answered(&mut c, &listen_nonce, &dial_nonce);
        assert_eq!(c.proven, Some(Peer::Own));

        let state = serde_json::to_string(&LinkReport::State(LinkState::default())).unwrap();
        assert!(c.checked(&state).is_none(), "unsigned");
        let mut session = proof::Session::reports("mac", "phone", &listen_nonce, &dial_nonce);
        let (seq, sig) = session.sign(&state).unwrap();
        let signed = json(&ProofFrame::SignedReport {
            seq,
            sig: sig.clone(),
            report: state.clone(),
        });
        assert_eq!(c.checked(&signed).as_deref(), Some(state.as_str()));
        assert!(c.checked(&signed).is_none(), "replayed");
        let forged = serde_json::to_string(&LinkReport::Ack {
            ack: 1,
            outcome: AckOutcome::Done,
        })
        .unwrap();
        let altered = json(&ProofFrame::SignedReport {
            seq: seq + 1,
            sig,
            report: forged,
        });
        assert!(c.checked(&altered).is_none(), "altered");
        // Signed for another connection.
        let mut other = proof::Session::reports("mac", "phone", &dial_nonce, &listen_nonce);
        let (seq, sig) = other.sign(&state).unwrap();
        let elsewhere = json(&ProofFrame::SignedReport {
            seq: seq + 5,
            sig,
            report: state.clone(),
        });
        assert!(c.checked(&elsewhere).is_none(), "another session");
    }

    /// A Hello stripped of its nonce leaves the listener unproven. For one
    /// of the account's devices, its nearby reports are then not taken.
    #[test]
    fn an_account_device_that_proves_nothing_is_not_mirrored() {
        let _store = crate::remote::devices::tests::STORE_LOCK.lock();
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _r = rig(&[("phone", None), ("mac", None)]);
        let id = "unproven-mac";
        devices::set_account(
            vec![crate::remote::link::LinkDevice {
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
            }],
            None,
        );
        let stop = Stop::new().unwrap();
        let mut c = controlling(&stop);
        let hello = LinkHello {
            id: id.into(),
            name: id.into(),
            platform: "macos".into(),
            library: None,
            acks: true,
            nonce: None,
        };
        c.incoming(&serde_json::to_string(&LinkReport::Hello(hello)).unwrap());
        assert_eq!(c.id.as_deref(), Some(id));
        let forged = LinkState {
            playing: true,
            ..Default::default()
        };
        c.incoming(&serde_json::to_string(&LinkReport::State(forged)).unwrap());
        assert_eq!(devices::last_report(id), None);
        CONNS.lock().as_mut().unwrap().remove(id);
        devices::set_account(Vec::new(), None);
    }

    #[test]
    fn a_dialler_reads_an_older_listeners_reports_unsigned() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _r = rig(&[("phone", None), ("mac", None)]);
        let stop = Stop::new().unwrap();
        let mut c = controlling(&stop);
        answered(&mut c, "b2xkZXI=", &proof::nonce().unwrap());
        assert_eq!(c.proven, Some(Peer::Own));
        let state = serde_json::to_string(&LinkReport::State(LinkState::default())).unwrap();
        assert_eq!(c.checked(&state).as_deref(), Some(state.as_str()));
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

    /// A connection is proven once. A second `nearbyAuth`, from a device
    /// that holds a key the first did not, changes nothing.
    #[test]
    fn a_second_proof_on_one_connection_is_ignored() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let r = rig(&[("phone", Some("kim"))]);
        let mut s = serving(&r);
        let (_, _) = auth(&mut s, "stranger");
        assert!(!answer(&mut s).0);
        let (_, mut session) = auth(&mut s, "phone");
        assert!(
            wire::Session::outgoing(&mut s)
                .iter()
                .all(|t| !t.contains("nearbyProof")),
            "no second answer"
        );
        s.incoming(&signed(&mut session, &LinkCommand::Pause));
        assert!(r.ran.lock().is_empty(), "still unproven");
    }

    #[test]
    fn a_shared_device_gets_the_playback_set_as_its_account() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let r = rig(&[("phone", Some("kim"))]);
        let mut s = serving(&r);
        let (_, mut session) = auth(&mut s, "phone");
        assert!(answer(&mut s).0);
        s.incoming(&signed(&mut session, &LinkCommand::Sync { full: false }));
        s.incoming(&signed(&mut session, &LinkCommand::Pause));
        assert_eq!(
            *r.ran.lock(),
            vec![(LinkCommand::Pause, CommandSource::Shared)]
        );
    }

    #[test]
    fn a_peer_that_proves_nothing_is_trusted_as_the_network_is() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // The list does not hold the dialler's id.
        let r = rig(&[("mac", None)]);
        Config::persist(|c| c.devices.nearby_control = crate::config::NearbyControl::Playback)
            .unwrap();
        let mut s = serving(&r);
        let (_, mut session) = auth(&mut s, "phone");
        assert!(!answer(&mut s).0);
        // Its signed frames are refused; plain commands are a stranger's.
        s.incoming(&signed(&mut session, &LinkCommand::Pause));
        s.incoming(&serde_json::to_string(&LinkCommand::Sync { full: false }).unwrap());
        s.incoming(&serde_json::to_string(&LinkCommand::Pause).unwrap());
        assert_eq!(
            *r.ran.lock(),
            vec![(LinkCommand::Pause, CommandSource::Stranger)]
        );
    }

    #[test]
    fn a_peer_that_never_asks_is_trusted_as_before() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let r = rig(&[("phone", None)]);
        let mut s = serving(&r);
        // An older dialler: no NearbyAuth, plain commands.
        s.incoming(&serde_json::to_string(&LinkCommand::Pause).unwrap());
        assert_eq!(r.ran.lock().len(), 1);
        assert_ne!(r.ran.lock()[0].1, CommandSource::Account);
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
            admit(real, |cmd| cmd.from_the_network(false), |_, _| {}),
            Admitted::Command(LinkCommand::Pause, _, Some(_))
        ));
    }
}

#[cfg(test)]
mod proof_tests {
    use super::*;
    use crate::remote::proof::Peer;

    #[test]
    fn a_listed_devices_name_needs_its_proof() {
        // A stranger is taken at its word: there is nothing else.
        assert!(proven_as_listed(None, None));
        // The account's own phone, proven, and an impostor using its id.
        assert!(proven_as_listed(Some(None), Some(&Peer::Own)));
        assert!(!proven_as_listed(Some(None), None));
        assert!(!proven_as_listed(
            Some(None),
            Some(&Peer::Shared("b".into()))
        ));
        // A device shared by account b, proven as b's, and not as another's.
        let shared = || Some(Some("b".to_string()));
        assert!(proven_as_listed(shared(), Some(&Peer::Shared("b".into()))));
        assert!(!proven_as_listed(shared(), Some(&Peer::Shared("c".into()))));
        assert!(!proven_as_listed(shared(), Some(&Peer::Own)));
        assert!(!proven_as_listed(shared(), None));
    }

    #[test]
    fn a_listed_device_is_sent_nothing_until_it_proves_it_is_that_device() {
        let id = "impostor-of-the-phone";
        let waker = Waker::new().unwrap();
        CONNS.lock().get_or_insert_with(HashMap::new).insert(
            id.into(),
            Conn {
                outbox: Vec::new(),
                waker,
                proven: None,
                addr: String::new(),
                since: 0,
            },
        );
        let outbox = || CONNS.lock().as_ref().unwrap()[id].outbox.len();

        // Claiming the account's phone's id, unproven: nothing goes, so the
        // sender takes the link.
        assert!(!queue(id, Some(None), LinkCommand::Pause.into()));
        assert_eq!(outbox(), 0);
        // A stranger, as it always was.
        assert!(queue(id, None, LinkCommand::Pause.into()));
        assert_eq!(outbox(), 1);
        // Proven as the account's own.
        CONNS.lock().as_mut().unwrap().get_mut(id).unwrap().proven = Some(Peer::Own);
        assert!(queue(id, Some(None), LinkCommand::Pause.into()));
        assert_eq!(outbox(), 2);

        CONNS.lock().as_mut().unwrap().remove(id);
    }
}
