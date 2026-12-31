//! WebSockets that sleep until there is something to do.
//!
//! A link carries two kinds of traffic: what arrives from the other end, and
//! what this end has to say because something here moved — the player, the
//! queue, a command the user gave. The socket's descriptor answers the first;
//! a [`Waker`] (a pipe) answers the second. One `poll` on both, and a quiet
//! link schedules nothing between its keep-alive pings.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tungstenite::protocol::WebSocketConfig;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

/// A pipe a thread can be woken through while it waits on a socket.
pub struct Waker {
    read: OwnedFd,
    write: OwnedFd,
}

impl Waker {
    pub fn new() -> std::io::Result<Arc<Self>> {
        let mut fds = [0; 2];
        // SAFETY: `fds` has room for the two descriptors pipe writes.
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        for fd in fds {
            // SAFETY: both are descriptors pipe just returned.
            unsafe {
                libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK);
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
        }
        // SAFETY: each descriptor is owned by exactly one OwnedFd from here.
        Ok(Arc::new(unsafe {
            Self {
                read: OwnedFd::from_raw_fd(fds[0]),
                write: OwnedFd::from_raw_fd(fds[1]),
            }
        }))
    }

    /// Wake whoever waits. A full pipe already says so, so it is not an error.
    pub fn wake(&self) {
        let b = [1u8];
        // SAFETY: writes one byte from a live buffer to a descriptor we own.
        unsafe { libc::write(self.write.as_raw_fd(), b.as_ptr().cast(), 1) };
    }

    /// The end to wait on for a wake.
    pub fn read_fd(&self) -> RawFd {
        self.read.as_raw_fd()
    }

    pub fn drain(&self) {
        let mut buf = [0u8; 64];
        // SAFETY: reads into a live buffer of the length given.
        while unsafe { libc::read(self.read.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) } > 0 {
        }
    }
}

static ON_ENGINE: Mutex<Vec<Weak<Waker>>> = Mutex::new(Vec::new());

/// Wake `waker` whenever the engine says something moved, for as long as it
/// lives. One thread serves every waker in the process.
pub fn wake_on_engine_change(waker: &Arc<Waker>) {
    ON_ENGINE.lock().push(Arc::downgrade(waker));
    // Once for the process: the thread never exits, so spawning whenever the
    // list happened to be empty leaked one per connect after every link dropped.
    static SPAWN: std::sync::Once = std::sync::Once::new();
    SPAWN.call_once(|| {
        std::thread::Builder::new()
            .name("koan-wire".into())
            .spawn(|| {
                let signal = crate::signal::engine_changed();
                let mut seen = signal.generation();
                loop {
                    seen = signal.wait(seen);
                    ON_ENGINE.lock().retain(|w| match w.upgrade() {
                        Some(w) => {
                            w.wake();
                            true
                        }
                        None => false,
                    });
                }
            })
            .expect("failed to spawn the wire thread");
    });
}

/// One end of a conversation over a socket.
pub trait Session {
    /// What to send now. Asked on every wake and after every message read.
    fn outgoing(&mut self) -> Vec<String>;
    fn incoming(&mut self, text: &str);
    /// Whether to hang up. Asked on every wake.
    fn done(&self) -> bool {
        false
    }
    /// When to wake next even if nothing arrives, so a deadline of the
    /// session's own is checked on time.
    fn deadline(&self) -> Option<Instant> {
        None
    }
    /// The longest message to take now, asked before each is read. `None`
    /// leaves the socket's own limits.
    fn max_message(&self) -> Option<usize> {
        None
    }
}

/// How many messages are read before the session is asked what it has to say
/// and whether it is done: a peer that never pauses is answered, and can be
/// hung up on.
const TURN: usize = 32;

/// How much may wait to be sent, whatever the longest message.
const UNSENT: usize = 1024 * 1024;

/// `config` for messages of up to `max` bytes. What may wait to be sent holds
/// one, or `UNSENT`: a peer that stops reading is hung up on, not queued for.
pub(crate) fn limit(config: &mut WebSocketConfig, max: usize) {
    config.max_message_size = Some(max);
    config.max_frame_size = Some(max);
    config.max_write_buffer_size = config.write_buffer_size + max.max(UNSENT);
}

/// A link that has heard nothing for this long pings, so a dead connection is
/// noticed rather than waited on forever.
pub const IDLE: Duration = Duration::from_secs(45);

/// How long a connection has to answer a probe.
const PROBE_WAIT: Duration = Duration::from_secs(2);

static PROBES: AtomicU64 = AtomicU64::new(0);
static SESSIONS: Mutex<Vec<Weak<Waker>>> = Mutex::new(Vec::new());

/// Have every connection prove it is alive now, and drop those that do not
/// answer within two seconds. For an app coming back from suspension: its
/// sockets look open, but the far end gave up on them long ago, and waiting
/// for the idle ping to find out keeps the other devices out of sight.
pub fn probe_all() {
    PROBES.fetch_add(1, Ordering::Relaxed);
    SESSIONS.lock().retain(|w| match w.upgrade() {
        Some(w) => {
            w.wake();
            true
        }
        None => false,
    });
}

/// The descriptor under a client's socket, and put it in non-blocking mode.
pub fn prepare(stream: &mut MaybeTlsStream<TcpStream>) -> Result<RawFd, String> {
    let tcp = match stream {
        MaybeTlsStream::Plain(s) => &*s,
        MaybeTlsStream::Rustls(s) => {
            // At its limit rustls takes nothing of a write that would block,
            // when something has arrived meanwhile, and tungstenite reads that
            // as a reset. What waits to go up is bounded no more than this by
            // tungstenite, which holds it otherwise.
            s.conn.set_buffer_limit(None);
            s.get_ref()
        }
        _ => return Err("unsupported stream".into()),
    };
    tcp.set_nonblocking(true).map_err(|e| e.to_string())?;
    let _ = tcp.set_nodelay(true);
    Ok(tcp.as_raw_fd())
}

/// Have `socket` take messages of up to `max` bytes, unless `limited` says it
/// does already.
fn take_up_to<S>(max: Option<usize>, socket: &mut WebSocket<S>, limited: &mut Option<usize>) {
    if let Some(bytes) = max
        && max != *limited
    {
        socket.set_config(|config| limit(config, bytes));
        *limited = max;
    }
}

/// Run `session` over `socket` until either end goes. `fd` is the socket's
/// descriptor, already non-blocking; `waker` interrupts the wait.
pub fn drive<S: Read + Write>(
    socket: &mut WebSocket<S>,
    fd: RawFd,
    waker: &Arc<Waker>,
    session: &mut impl Session,
) -> Result<(), String> {
    let mut heard = Instant::now();
    let mut pinged = false;
    let mut probes = PROBES.load(Ordering::Relaxed);
    let mut probed: Option<Instant> = None;
    let mut limited = None;
    {
        let mut sessions = SESSIONS.lock();
        sessions.retain(|w| w.strong_count() > 0);
        sessions.push(Arc::downgrade(waker));
    }
    loop {
        if session.done() {
            let _ = socket.close(None);
            let _ = socket.flush();
            return Ok(());
        }
        take_up_to(session.max_message(), socket, &mut limited);
        for text in session.outgoing() {
            match socket.write(Message::Text(text.into())) {
                Ok(()) => {}
                Err(tungstenite::Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        let mut read_any = false;
        let mut read = 0;
        let more = loop {
            if read == TURN {
                break true;
            }
            // What the last message said may have changed it.
            take_up_to(session.max_message(), socket, &mut limited);
            match socket.read() {
                Ok(Message::Text(text)) => {
                    (heard, pinged, read_any) = (Instant::now(), false, true);
                    session.incoming(&text);
                }
                Ok(Message::Close(_)) => return Err("closed by the other end".into()),
                Ok(_) => (heard, pinged) = (Instant::now(), false),
                Err(tungstenite::Error::Io(e)) => match e.kind() {
                    std::io::ErrorKind::WouldBlock => break false,
                    // The stream has had its turn: `nearby_tls::Turns`.
                    std::io::ErrorKind::Interrupted => break true,
                    _ => return Err(e.to_string()),
                },
                Err(e) => return Err(e.to_string()),
            }
            read += 1;
        };
        // A message read may have something to answer at once.
        if read_any && !more {
            continue;
        }
        let blocked = match socket.flush() {
            Ok(()) => false,
            Err(tungstenite::Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => true,
            Err(e) => return Err(e.to_string()),
        };
        if more {
            continue;
        }
        let now = PROBES.load(Ordering::Relaxed);
        if now != probes {
            probes = now;
            let _ = socket.write(Message::Ping(Vec::new().into()));
            let _ = socket.flush();
            probed = Some(Instant::now());
            continue;
        }
        let mut left = IDLE.saturating_sub(heard.elapsed());
        if let Some(at) = probed {
            if heard >= at {
                probed = None;
            } else {
                let wait = PROBE_WAIT.saturating_sub(at.elapsed());
                if wait.is_zero() {
                    return Err("no answer after waking".into());
                }
                left = left.min(wait);
            }
        }
        if left.is_zero() {
            if pinged {
                return Err("no answer to a ping".into());
            }
            let _ = socket.write(Message::Ping(Vec::new().into()));
            (heard, pinged) = (Instant::now(), true);
            continue;
        }
        let mut fds = [
            libc::pollfd {
                fd,
                events: libc::POLLIN | if blocked { libc::POLLOUT } else { 0 },
                revents: 0,
            },
            libc::pollfd {
                fd: waker.read.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        if let Some(at) = session.deadline() {
            // A millisecond past it, so the wake finds it passed.
            left =
                left.min(at.saturating_duration_since(Instant::now()) + Duration::from_millis(1));
        }
        let ms = left.as_millis().min(i32::MAX as u128) as i32;
        // SAFETY: `fds` is a live array of the length given.
        unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, ms) };
        waker.drain();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_waker_can_be_woken_more_than_it_is_read() {
        let waker = Waker::new().unwrap();
        for _ in 0..100_000 {
            waker.wake();
        }
        waker.drain();
        let mut fds = [libc::pollfd {
            fd: waker.read.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        // SAFETY: as above.
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), 1, 0) };
        assert_eq!(ready, 0, "drained");
    }

    /// The same frame for as long as it is read.
    struct Endless(&'static [u8]);

    impl Read for Endless {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = buf.len() / self.0.len() * self.0.len();
            for frame in buf[..n].chunks_mut(self.0.len()) {
                frame.copy_from_slice(self.0);
            }
            Ok(n)
        }
    }

    impl Write for Endless {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_peer_that_never_pauses_is_answered_and_can_be_hung_up_on() {
        #[derive(Default)]
        struct Counting {
            read: usize,
            unanswered: usize,
            answered: usize,
        }
        impl Session for Counting {
            fn outgoing(&mut self) -> Vec<String> {
                self.answered += std::mem::take(&mut self.unanswered);
                Vec::new()
            }
            fn incoming(&mut self, _: &str) {
                self.read += 1;
                self.unanswered += 1;
                assert!(self.unanswered <= TURN, "never asked for its answers");
            }
            fn done(&self) -> bool {
                self.answered >= 10 * TURN
            }
        }
        let waker = Waker::new().unwrap();
        // A text frame, final and unmasked, of two bytes.
        let peer = Endless(b"\x81\x02hi");
        let role = tungstenite::protocol::Role::Client;
        let mut socket = WebSocket::from_raw_socket(peer, role, None);
        let mut session = Counting::default();
        drive(&mut socket, waker.read_fd(), &waker, &mut session).unwrap();
        // The turn it read before it was asked again.
        assert_eq!(session.read, 11 * TURN);
    }

    /// The server link over TLS: a long queue going up as news comes down,
    /// with the server slow to read. rustls takes nothing of a write made
    /// while its buffer is full, which was taken for a reset.
    #[test]
    fn a_link_that_cannot_send_yet_is_not_taken_for_reset() {
        use tungstenite::protocol::Role;
        const LONG: usize = 6 * 1024 * 1024;
        let (server, client) = crate::remote::nearby_tls::tests::plain_rustls();
        let mut server = WebSocket::from_raw_socket(server, Role::Server, None);
        let mut stream = MaybeTlsStream::Rustls(client);
        prepare(&mut stream).unwrap();
        let mut client = WebSocket::from_raw_socket(stream, Role::Client, None);
        let waits = |r: tungstenite::Result<()>| match r {
            Ok(()) => false,
            Err(tungstenite::Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => true,
            Err(e) => panic!("{e}"),
        };
        waits(client.write(Message::text("x".repeat(LONG))));
        for _ in 0..4 {
            server.send(Message::text("news")).unwrap();
            std::thread::sleep(Duration::from_millis(50));
            waits(client.flush());
            while client.read().is_ok() {}
        }
        let reading = std::thread::spawn(move || server.read().unwrap().len());
        while waits(client.flush()) {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(reading.join().unwrap(), LONG);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_wire_thread_is_spawned_once_however_often_links_come_and_go() {
        fn wire_threads() -> usize {
            std::fs::read_dir("/proc/self/task")
                .unwrap()
                .filter_map(|t| std::fs::read_to_string(t.ok()?.path().join("comm")).ok())
                .filter(|name| name.trim() == "koan-wire")
                .count()
        }
        for _ in 0..3 {
            // Every link dropped: the list is empty again.
            ON_ENGINE.lock().clear();
            let waker = Waker::new().unwrap();
            wake_on_engine_change(&waker);
        }
        // Threads name themselves once they start running.
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(wire_threads(), 1);
    }
}
