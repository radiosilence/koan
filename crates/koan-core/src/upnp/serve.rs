//! The HTTP listener a renderer fetches tracks from and sends events to.
//!
//! It runs only while a renderer is the output. Each track it serves is named
//! by a random token minted for it, which grants that one file and nothing
//! else: library paths and credentials never go on the network. Renderers
//! seek by byte range, and several will not seek at all without it.
//!
//! Hand-rolled over `TcpListener`: three routes, each a single request per
//! connection, from clients that are all simple HTTP/1.1 implementations.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use super::stream::{self, Pipe};

/// What the listener will serve, by token: a file, or a stream koan is
/// making. Either way `art` is where the cover comes from.
#[derive(Clone)]
pub enum Served {
    File { path: PathBuf, mime: String },
    Stream { pipe: Arc<Pipe>, art: PathBuf },
}

impl Served {
    fn art(&self) -> &std::path::Path {
        match self {
            Self::File { path, .. } => path,
            Self::Stream { art, .. } => art,
        }
    }
}

/// What a `NOTIFY` delivered: the subscription it is for and its body.
pub type EventSink = Box<dyn Fn(&str, String) + Send + Sync>;

/// The listener is open to the whole network while it runs, so what any one
/// client can make it hold is bounded: connections, the request head, and a
/// `NOTIFY` body.
const MAX_CONNECTIONS: usize = 32;

/// Have the system drop an idle connection whose renderer has gone. There
/// is no write timeout and no TCP user timeout: a paused renderer stops
/// reading for as long as it likes, and the processed stream relies on that
/// backpressure. A connection blocked writing to a renderer that has gone is
/// ended with its session instead (`Listener::retain`).
fn notice_departure(stream: &std::net::TcpStream) {
    let socket = socket2::SockRef::from(stream);
    let keepalive = socket2::TcpKeepalive::new()
        .with_time(Duration::from_secs(30))
        .with_interval(Duration::from_secs(10));
    if let Err(e) = socket.set_tcp_keepalive(&keepalive) {
        log::debug!("upnp http: keepalive: {e}");
    }
    // Written is then nearly received, which is what `Sent` is read as.
    if let Err(e) = socket.set_send_buffer_size(SEND_BUFFER) {
        log::debug!("upnp http: send buffer: {e}");
    }
}

/// Enough for a 24/192 WAV over Wi-Fi that sleeps between packets.
const SEND_BUFFER: usize = 256 * 1024;

/// Tries at taking the listener's port again, which its last connections can
/// hold for a moment.
const REOPEN_TRIES: u32 = 8;
const REOPEN_GAP: Duration = Duration::from_millis(250);
/// Between tries once no port at all can be had.
const REOPEN_LONG: Duration = Duration::from_secs(5);
const MAX_HEAD: u64 = 8 * 1024;
const MAX_BODY: usize = 64 * 1024;

/// How far into a track or a stream the renderer has been sent, and how much
/// there is: bytes of a file, milliseconds of a stream, whose end is
/// `u64::MAX` until it is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sent {
    pub to: u64,
    pub of: u64,
}

impl Sent {
    pub fn whole(&self) -> bool {
        self.to >= self.of
    }
}

/// The parts of a file that have been sent, apart from each other: a renderer
/// reads its tail for tags before it plays it from the top.
#[derive(Default)]
struct Parts {
    len: u64,
    runs: Vec<(u64, u64)>,
}

impl Parts {
    fn add(&mut self, mut start: u64, mut end: u64) {
        self.runs.retain(|&(s, e)| {
            let joined = s <= end && start <= e;
            if joined {
                start = start.min(s);
                end = end.max(e);
            }
            !joined
        });
        self.runs.push((start, end));
    }

    /// Where the part holding `from` ends. `from` is reckoned from a time, so
    /// a part beginning just after it holds it too.
    fn reach(&self, from: u64) -> u64 {
        let near = from + self.len / 50;
        self.runs
            .iter()
            .filter(|&&(s, e)| s <= near && from <= e)
            .map(|&(_, e)| e)
            .max()
            .unwrap_or(from)
    }
}

/// A file being sent, noting how far it has got as each piece is asked for:
/// all before it has been written by then.
struct Noted<'a> {
    file: std::io::Take<File>,
    start: u64,
    at: u64,
    len: u64,
    token: &'a str,
    shared: &'a Shared,
}

impl Read for Noted<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.at > self.start {
            let mut sent = self.shared.sent.lock();
            let parts = sent.entry(self.token.to_owned()).or_default();
            parts.len = self.len;
            parts.add(self.start, self.at);
        }
        let n = self.file.read(buf)?;
        self.at += n as u64;
        Ok(n)
    }
}

struct Shared {
    tracks: Mutex<HashMap<String, Served>>,
    /// What each file's token has been sent of it.
    sent: Mutex<HashMap<String, Parts>>,
    port: Arc<AtomicU16>,
    /// Told when `port` is another one.
    on_moved: Mutex<Option<Box<dyn Fn() + Send>>>,
    /// Has the listener find its own port taken when it opens it again.
    #[cfg(test)]
    port_taken: AtomicBool,
    on_event: EventSink,
    stopped: AtomicBool,
    connections: AtomicUsize,
    /// The connections serving a track, by token, so that dropping the token
    /// ends them: a write blocked on a renderer that has gone would otherwise
    /// hold its connection slot until TCP gives up. Never locked with `tracks`.
    open: Mutex<Vec<(String, u64, TcpStream)>>,
    next_open: std::sync::atomic::AtomicU64,
}

impl Shared {
    /// Stop serving every token but those in `keep`; the ones dropped.
    fn drop_tokens(&self, keep: &[&str]) -> Vec<String> {
        let mut dropped = Vec::new();
        self.tracks.lock().retain(|token, _| {
            let kept = keep.contains(&token.as_str());
            if !kept {
                dropped.push(token.clone());
            }
            kept
        });
        self.sent.lock().retain(|token, _| !dropped.contains(token));
        dropped
    }

    /// Shut the connections serving these tokens.
    fn end(&self, tokens: &[String]) {
        for (token, _, stream) in self.open.lock().iter() {
            if tokens.contains(token) {
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
        }
    }

    /// List a connection under the token it serves, for as long as it does.
    fn serving(&self, stream: &TcpStream, token: &str) -> Serving<'_> {
        let id = self.next_open.fetch_add(1, Ordering::Relaxed);
        if let Ok(clone) = stream.try_clone() {
            self.open.lock().push((token.to_owned(), id, clone));
        }
        Serving { shared: self, id }
    }
}

/// A connection listed in `Shared::open` for as long as it serves.
struct Serving<'a> {
    shared: &'a Shared,
    id: u64,
}

impl Drop for Serving<'_> {
    fn drop(&mut self) {
        self.shared.open.lock().retain(|(_, id, _)| *id != self.id);
    }
}

pub struct Listener {
    shared: Arc<Shared>,
    /// The socket it began with, for a test to break.
    #[cfg(test)]
    socket: Mutex<Option<TcpListener>>,
}

/// Listen again, on the same port if it can be had, since every URL handed out
/// names it, and on another if not, which `on_moved` is told of. `None` once
/// the listener is stopped.
fn reopen(shared: &Shared) -> Option<TcpListener> {
    let port = shared.port.load(Ordering::Acquire);
    for tries in 0.. {
        if shared.stopped.load(Ordering::Acquire) {
            return None;
        }
        #[cfg(test)]
        let tries = if shared.port_taken.load(Ordering::Acquire) {
            REOPEN_TRIES
        } else {
            tries
        };
        let wanted = if tries < REOPEN_TRIES { port } else { 0 };
        let opened =
            TcpListener::bind(("0.0.0.0", wanted)).and_then(|l| Ok((l.local_addr()?.port(), l)));
        match opened {
            Ok((now, listener)) => {
                if now != port {
                    log::info!("upnp http: port {port} is taken; serving on {now}");
                    shared.port.store(now, Ordering::Release);
                    if let Some(moved) = shared.on_moved.lock().as_ref() {
                        moved();
                    }
                }
                return Some(listener);
            }
            Err(e) => log::warn!("upnp http: port {wanted}: {e}"),
        }
        thread::sleep(if tries < REOPEN_TRIES {
            REOPEN_GAP
        } else {
            REOPEN_LONG
        });
    }
    None
}

impl Listener {
    /// Bind an ephemeral port on every interface. Which address a renderer
    /// reaches it on is worked out per renderer: see `local_ip_towards`.
    pub fn start(on_event: EventSink) -> std::io::Result<Self> {
        let listener = TcpListener::bind(("0.0.0.0", 0))?;
        let port = listener.local_addr()?.port();
        let shared = Arc::new(Shared {
            tracks: Mutex::new(HashMap::new()),
            sent: Mutex::default(),
            port: Arc::new(AtomicU16::new(port)),
            on_moved: Mutex::new(None),
            #[cfg(test)]
            port_taken: AtomicBool::new(false),
            on_event,
            stopped: AtomicBool::new(false),
            connections: AtomicUsize::new(0),
            open: Mutex::new(Vec::new()),
            next_open: Default::default(),
        });
        #[cfg(test)]
        let socket = listener.try_clone()?;
        let accept = shared.clone();
        thread::Builder::new()
            .name("koan-upnp-http".into())
            .spawn(move || {
                let mut listener = listener;
                loop {
                    let accepted = listener.accept();
                    if accept.stopped.load(Ordering::Acquire) {
                        break;
                    }
                    let stream = match accepted {
                        Ok((stream, _)) => stream,
                        // iOS takes the sockets of a suspended app, and one
                        // it took accepts nothing again.
                        Err(e) => {
                            log::info!("upnp http: {e}; listening again");
                            drop(listener);
                            let Some(again) = reopen(&accept) else {
                                break;
                            };
                            listener = again;
                            continue;
                        }
                    };
                    notice_departure(&stream);
                    if accept.connections.fetch_add(1, Ordering::AcqRel) >= MAX_CONNECTIONS {
                        accept.connections.fetch_sub(1, Ordering::AcqRel);
                        continue;
                    }
                    let shared = accept.clone();
                    let spawned =
                        thread::Builder::new()
                            .name("koan-upnp-conn".into())
                            .spawn(move || {
                                if let Err(e) = handle(&shared, stream) {
                                    log::debug!("upnp http: {e}");
                                }
                                shared.connections.fetch_sub(1, Ordering::AcqRel);
                            });
                    if spawned.is_err() {
                        accept.connections.fetch_sub(1, Ordering::AcqRel);
                    }
                }
            })?;
        log::info!("upnp: serving on port {port}");
        Ok(Self {
            shared,
            #[cfg(test)]
            socket: Mutex::new(Some(socket)),
        })
    }

    pub fn port(&self) -> u16 {
        self.shared.port.load(Ordering::Acquire)
    }

    /// The port, as it is whenever read.
    pub fn port_now(&self) -> Arc<AtomicU16> {
        self.shared.port.clone()
    }

    /// Call `moved` when the listener had to take another port: the URLs
    /// handed out no longer lead to it.
    pub fn on_moved(&self, moved: impl Fn() + Send + 'static) {
        *self.shared.on_moved.lock() = Some(Box::new(moved));
    }

    /// How much of what `token` names has been sent, following on from the
    /// share `from` of a file; `None` before any has.
    pub fn sent(&self, token: &str, from: f64) -> Option<Sent> {
        if let Some(Served::Stream { pipe, .. }) = self.shared.tracks.lock().get(token) {
            return Some(pipe.sent());
        }
        let sent = self.shared.sent.lock();
        let parts = sent.get(token)?;
        Some(Sent {
            to: parts.reach((from.clamp(0.0, 1.0) * parts.len as f64) as u64),
            of: parts.len,
        })
    }

    /// Break its socket, as iOS does to a suspended app's, with its port to be
    /// had again or not.
    #[cfg(test)]
    pub(crate) fn break_socket(&self, port_taken: bool) {
        self.shared.port_taken.store(port_taken, Ordering::Release);
        // Every accept from here on fails, the one under way excepted.
        let socket = self.socket.lock().take().expect("broken once");
        socket.set_nonblocking(true).unwrap();
        drop(socket);
        let _ = TcpStream::connect(("127.0.0.1", self.port()));
    }

    /// Mint a token for `served`. The token alone names the file; the
    /// extension on the path is there for renderers that look at one.
    pub fn add(&self, served: Served) -> String {
        let token = token();
        self.shared.tracks.lock().insert(token.clone(), served);
        token
    }

    pub fn remove(&self, token: &str) {
        if self.shared.tracks.lock().remove(token).is_some() {
            self.shared.end(&[token.to_owned()]);
        }
    }

    /// Drop every token but those in `keep`, ending their connections.
    /// Keeping none ends every connection, those of revoked tokens too.
    pub fn retain(&self, keep: &[&str]) {
        let dropped = self.shared.drop_tokens(keep);
        if keep.is_empty() {
            for (_, _, stream) in self.shared.open.lock().iter() {
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
        } else {
            self.shared.end(&dropped);
        }
    }

    /// Drop every token but those in `keep`, leaving their connections to
    /// finish: a renderer moving on to the next track may still be reading
    /// the end of the last.
    pub fn revoke(&self, keep: &[&str]) {
        self.shared.drop_tokens(keep);
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.shared.stopped.store(true, Ordering::Release);
        // Wake the accept loop so it sees the flag.
        let _ = TcpStream::connect_timeout(
            &SocketAddr::from(([127, 0, 0, 1], self.port())),
            Duration::from_millis(200),
        );
    }
}

/// 128 random bits, hex.
fn token() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("system randomness");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The address of this machine on the interface that routes to `peer`.
/// Connecting a UDP socket sends nothing; it only asks the routing table.
pub fn local_ip_towards(peer: IpAddr) -> Option<IpAddr> {
    let socket = std::net::UdpSocket::bind(("0.0.0.0", 0)).ok()?;
    socket.connect((peer, 9)).ok()?;
    Some(socket.local_addr().ok()?.ip())
}

pub(crate) struct Request {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// How long a client has to send a whole request. A timeout on the socket
/// alone bounds each read, and a byte every few seconds would hold one of the
/// listener's connections for hours.
const REQUEST_TIME: Duration = Duration::from_secs(10);

/// A socket read against one deadline for however many reads it takes.
struct Timed<'a> {
    stream: &'a TcpStream,
    until: Instant,
}

impl Read for Timed<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = self.until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        self.stream.set_read_timeout(Some(left))?;
        (&mut self.stream).read(buf)
    }
}

pub(crate) fn read_request(stream: &TcpStream) -> std::io::Result<Request> {
    let mut reader = BufReader::new(Timed {
        stream,
        until: Instant::now() + REQUEST_TIME,
    });
    // The request line and headers together.
    let mut head = (&mut reader).take(MAX_HEAD);
    let mut line = String::new();
    head.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let path = parts.next().unwrap_or_default().to_string();
    let mut headers = Vec::new();
    loop {
        line.clear();
        if head.read_line(&mut line)? == 0 {
            if head.limit() == 0 {
                return Err(std::io::Error::other("request head too large"));
            }
            break;
        }
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
        if headers.len() > 100 {
            return Err(std::io::Error::other("too many headers"));
        }
    }
    let length: usize = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(0)
        .min(MAX_BODY);
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    stream.set_read_timeout(Some(REQUEST_TIME))?;
    Ok(Request {
        method,
        path,
        headers,
        body,
    })
}

fn handle(shared: &Shared, mut stream: TcpStream) -> std::io::Result<()> {
    let req = read_request(&stream)?;
    let path = req.path.split('?').next().unwrap_or_default();
    let mut segments = path.trim_start_matches('/').splitn(2, '/');
    let route = segments.next().unwrap_or_default();
    let rest = segments.next().unwrap_or_default();
    match (req.method.as_str(), route) {
        ("GET" | "HEAD", "t") => {
            let token = rest.split('.').next().unwrap_or_default();
            // Listed before the token is looked up, so a token dropped in
            // between is either missing here or ends this connection.
            let _serving = shared.serving(&stream, token);
            let served = shared.tracks.lock().get(token).cloned();
            match served {
                Some(Served::File { path, mime }) => {
                    serve_file(shared, token, &mut stream, &req, &path, &mime)
                }
                Some(Served::Stream { pipe, .. }) => stream::serve(&mut stream, &req, &pipe),
                None => status(&mut stream, 404, "Not Found"),
            }
        }
        ("GET" | "HEAD", "art") => {
            // Original covers run to megabytes: a renderer that stops reading
            // one holds its connection as a track's would.
            let _serving = shared.serving(&stream, rest);
            let served = shared.tracks.lock().get(rest).cloned();
            let art = served.and_then(|s| crate::index::folder_art::cover_art(s.art()));
            match art {
                Some(bytes) => {
                    let mime = crate::index::folder_art::image_mime(&bytes).unwrap_or("image/jpeg");
                    write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        bytes.len()
                    )?;
                    if req.method == "GET" {
                        stream.write_all(&bytes)?;
                    }
                    Ok(())
                }
                None => status(&mut stream, 404, "Not Found"),
            }
        }
        ("NOTIFY", "events") => {
            let sid = req.header("SID").unwrap_or_default().to_string();
            status(&mut stream, 200, "OK")?;
            (shared.on_event)(&sid, String::from_utf8_lossy(&req.body).into_owned());
            Ok(())
        }
        _ => status(&mut stream, 404, "Not Found"),
    }
}

fn status(stream: &mut TcpStream, code: u16, reason: &str) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {code} {reason}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )
}

/// `bytes=a-b`, `bytes=a-` or `bytes=-n` against a file of `len` bytes, as an
/// inclusive range. `Err` for one that cannot be satisfied.
fn parse_range(header: &str, len: u64) -> Option<Result<(u64, u64), ()>> {
    let spec = header.trim().strip_prefix("bytes=")?;
    // Only the first range; nobody streaming audio asks for several.
    let spec = spec.split(',').next()?.trim();
    let (start, end) = spec.split_once('-')?;
    let range = match (start.trim(), end.trim()) {
        ("", "") => return None,
        ("", n) => {
            let n: u64 = n.parse().ok()?;
            (len.saturating_sub(n), len.saturating_sub(1))
        }
        (a, "") => (a.parse().ok()?, len.saturating_sub(1)),
        (a, b) => (
            a.parse().ok()?,
            b.parse::<u64>().ok()?.min(len.saturating_sub(1)),
        ),
    };
    Some(if range.0 >= len || range.0 > range.1 {
        Err(())
    } else {
        Ok(range)
    })
}

fn serve_file(
    shared: &Shared,
    token: &str,
    stream: &mut TcpStream,
    req: &Request,
    path: &std::path::Path,
    mime: &str,
) -> std::io::Result<()> {
    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(_) => return status(stream, 404, "Not Found"),
    };
    let len = file.metadata()?.len();
    let dlna = "transferMode.dlna.org: Streaming\r\ncontentFeatures.dlna.org: DLNA.ORG_OP=01;DLNA.ORG_CI=0;DLNA.ORG_FLAGS=01700000000000000000000000000000\r\n";
    let (start, end, head) = match req.header("Range").map(|r| parse_range(r, len)) {
        Some(Some(Ok((start, end)))) => (
            start,
            end,
            format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{len}\r\n"),
        ),
        Some(Some(Err(()))) => {
            return write!(
                stream,
                "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{len}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
        }
        _ => (0, len.saturating_sub(1), "HTTP/1.1 200 OK\r\n".to_string()),
    };
    let count = if len == 0 { 0 } else { end - start + 1 };
    write!(
        stream,
        "{head}Content-Type: {}\r\nContent-Length: {count}\r\nAccept-Ranges: bytes\r\n{dlna}Connection: close\r\n\r\n",
        mime
    )?;
    if req.method == "HEAD" || count == 0 {
        return Ok(());
    }
    file.seek(SeekFrom::Start(start))?;
    let mut noted = Noted {
        file: file.take(count),
        start,
        at: start,
        len,
        token,
        shared,
    };
    std::io::copy(&mut noted, stream)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(port: u16, request: &str) -> Vec<u8> {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut out = Vec::new();
        stream.read_to_end(&mut out).unwrap();
        out
    }

    fn split(response: &[u8]) -> (String, Vec<u8>) {
        let at = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        (
            String::from_utf8_lossy(&response[..at]).into_owned(),
            response[at + 4..].to_vec(),
        )
    }

    /// A renderer that stops reading mid-file holds its connection until its
    /// session lets the token go, and no longer.
    #[test]
    fn dropping_a_token_ends_a_connection_blocked_on_a_reader_that_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.flac");
        std::fs::write(&path, vec![0u8; 16 << 20]).unwrap();
        let listener = Listener::start(Box::new(|_, _| {})).unwrap();
        let token = listener.add(Served::File {
            path,
            mime: "audio/flac".into(),
        });
        let mut stalled = TcpStream::connect(("127.0.0.1", listener.port())).unwrap();
        write!(stalled, "GET /t/{token}.flac HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let wait_for = |want: usize| {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while listener.shared.connections.load(Ordering::Acquire) != want {
                assert!(
                    std::time::Instant::now() < deadline,
                    "connections never reached {want}"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        wait_for(1);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(
            listener.shared.connections.load(Ordering::Acquire),
            1,
            "still writing"
        );
        // Revoked, the connection finishes; another track's token dropping
        // leaves it; stopping altogether ends it.
        let other = listener.add(Served::File {
            path: dir.path().join("big.flac"),
            mime: "audio/flac".into(),
        });
        listener.revoke(&[other.as_str()]);
        listener.retain(&[]);
        let _ = token;
        wait_for(0);
        assert!(listener.shared.open.lock().is_empty());
    }

    #[test]
    fn a_revoked_token_refuses_new_requests_and_leaves_open_ones() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.flac");
        std::fs::write(&path, vec![0u8; 16 << 20]).unwrap();
        let listener = Listener::start(Box::new(|_, _| {})).unwrap();
        let token = listener.add(Served::File {
            path: path.clone(),
            mime: "audio/flac".into(),
        });
        let keep = listener.add(Served::File {
            path,
            mime: "audio/flac".into(),
        });
        let mut stalled = TcpStream::connect(("127.0.0.1", listener.port())).unwrap();
        write!(stalled, "GET /t/{token}.flac HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while listener.shared.open.lock().is_empty() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        listener.revoke(&[keep.as_str()]);
        listener.retain(&[keep.as_str()]);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(listener.shared.connections.load(Ordering::Acquire), 1);
        let (head, _) = split(&get(
            listener.port(),
            &format!("GET /t/{token}.flac HTTP/1.1\r\nHost: x\r\n\r\n"),
        ));
        assert!(head.starts_with("HTTP/1.1 404"), "{head}");
        listener.retain(&[]);
    }

    /// iOS closes a suspended app's sockets: the URLs already handed out
    /// work again once it runs.
    #[test]
    fn a_listener_that_lost_its_socket_serves_the_same_urls_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.flac");
        std::fs::write(&path, b"0123456789").unwrap();
        let listener = Listener::start(Box::new(|_, _| {})).unwrap();
        let token = listener.add(Served::File {
            path,
            mime: "audio/flac".into(),
        });
        let request = format!("GET /t/{token}.flac HTTP/1.1\r\nHost: x\r\n\r\n");

        listener.break_socket(false);
        let deadline = Instant::now() + Duration::from_secs(5);
        let response = loop {
            assert!(Instant::now() < deadline, "the port never came back");
            if let Ok(mut stream) = TcpStream::connect(("127.0.0.1", listener.port())) {
                let mut out = Vec::new();
                if stream.write_all(request.as_bytes()).is_ok()
                    && stream.read_to_end(&mut out).is_ok()
                    && !out.is_empty()
                {
                    break out;
                }
            }
            thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(split(&response).1, b"0123456789");
    }

    #[test]
    fn what_was_sent_is_what_follows_on_from_where_it_plays() {
        let mut parts = Parts {
            len: 1_000,
            runs: Vec::new(),
        };
        assert_eq!(parts.reach(0), 0);
        parts.add(0, 200);
        // The tail, read for tags, does not make it whole.
        parts.add(900, 1_000);
        assert_eq!(parts.reach(100), 200);
        parts.add(200, 300);
        assert_eq!(parts.reach(100), 300);
        // A seek, to a byte a little after where the time reckons it.
        parts.add(610, 700);
        assert_eq!(parts.reach(600), 700);
        parts.add(290, 950);
        assert_eq!(parts.reach(0), 1_000);
        assert_eq!(parts.runs.len(), 1);
    }

    #[test]
    fn ranges_parse() {
        assert_eq!(parse_range("bytes=0-", 10), Some(Ok((0, 9))));
        assert_eq!(parse_range("bytes=2-4", 10), Some(Ok((2, 4))));
        assert_eq!(parse_range("bytes=-3", 10), Some(Ok((7, 9))));
        assert_eq!(parse_range("bytes=5-100", 10), Some(Ok((5, 9))));
        assert_eq!(parse_range("bytes=10-", 10), Some(Err(())));
        assert_eq!(parse_range("items=0-1", 10), None);
    }

    #[test]
    fn a_token_serves_its_file_whole_and_by_range_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.flac");
        std::fs::write(&path, b"0123456789").unwrap();
        let listener = Listener::start(Box::new(|_, _| {})).unwrap();
        let token = listener.add(Served::File {
            path,
            mime: "audio/flac".into(),
        });
        let port = listener.port();

        let (head, body) = split(&get(
            port,
            &format!("GET /t/{token}.flac HTTP/1.1\r\nHost: x\r\n\r\n"),
        ));
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert!(head.contains("Content-Type: audio/flac"));
        assert!(head.contains("Accept-Ranges: bytes"));
        assert_eq!(body, b"0123456789");

        let (head, body) = split(&get(
            port,
            &format!("GET /t/{token}.flac HTTP/1.1\r\nRange: bytes=3-5\r\n\r\n"),
        ));
        assert!(head.starts_with("HTTP/1.1 206"), "{head}");
        assert!(head.contains("Content-Range: bytes 3-5/10"));
        assert_eq!(body, b"345");

        let (head, body) = split(&get(port, &format!("HEAD /t/{token} HTTP/1.1\r\n\r\n")));
        assert!(head.contains("Content-Length: 10"));
        assert!(body.is_empty());

        let (head, _) = split(&get(port, "GET /t/0000 HTTP/1.1\r\n\r\n"));
        assert!(head.starts_with("HTTP/1.1 404"));

        listener.retain(&[]);
        let (head, _) = split(&get(port, &format!("GET /t/{token}.flac HTTP/1.1\r\n\r\n")));
        assert!(head.starts_with("HTTP/1.1 404"));
    }

    #[test]
    fn notify_reaches_the_sink() {
        let (tx, rx) = crossbeam_channel::bounded(1);
        let listener = Listener::start(Box::new(move |sid, body| {
            tx.send((sid.to_string(), body)).unwrap();
        }))
        .unwrap();
        let body = "<e:propertyset/>";
        let (head, _) = split(&get(
            listener.port(),
            &format!(
                "NOTIFY /events/x HTTP/1.1\r\nSID: uuid:sub-1\r\nNT: upnp:event\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        ));
        assert!(head.starts_with("HTTP/1.1 200"));
        assert_eq!(
            rx.recv().unwrap(),
            ("uuid:sub-1".to_string(), body.to_string())
        );
    }
}
