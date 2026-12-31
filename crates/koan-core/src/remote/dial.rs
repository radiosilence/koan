//! Opening a WebSocket to the server, bounded as a whole and given up on
//! request. `tungstenite::connect` waits for as long as the other end does at
//! every step: a connection that is taken and never answered, as one opened
//! while the network changes can be, holds its caller for good.
//!
//! The steps block, so they run on a thread of their own while the caller
//! waits for the answer, for the limit or for `Attempt::give_up`. Giving up
//! shuts the socket down, which ends the step that was waiting on it. A name
//! lookup cannot be cut short, and is left to end by itself.

use std::fmt;
use std::io::{Error as IoError, ErrorKind};
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};
use tungstenite::client::IntoClientRequest;
use tungstenite::error::{TlsError, UrlError};
use tungstenite::handshake::HandshakeError;
use tungstenite::stream::{MaybeTlsStream, Mode};

/// How long opening a socket may take, from the name lookup to the answer to
/// the upgrade.
pub(crate) const LIMIT: Duration = Duration::from_secs(20);

pub(crate) type Socket = tungstenite::WebSocket<MaybeTlsStream<TcpStream>>;

/// What a dial was doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    Lookup,
    Connect,
    Tls,
    Upgrade,
}

impl fmt::Display for Stage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Lookup => "looking up the address",
            Self::Connect => "connecting",
            Self::Tls => "setting up TLS",
            Self::Upgrade => "opening the WebSocket",
        })
    }
}

/// Why a dial opened nothing. Its text never holds the URL, whose query
/// carries credentials.
#[derive(Debug)]
pub(crate) enum DialError {
    Failed(Stage, Box<tungstenite::Error>),
    /// The limit passed with no answer.
    Stalled(Stage),
    /// `Attempt::give_up` was called.
    GivenUp(Stage),
}

impl fmt::Display for DialError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Failed(stage, e) => write!(f, "{stage}: {e}"),
            Self::Stalled(stage) => write!(f, "{stage}: no answer"),
            Self::GivenUp(stage) => write!(f, "{stage}: given up"),
        }
    }
}

/// Why `Attempt::run` has no answer.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Unanswered {
    Late,
    GivenUp,
}

impl fmt::Display for Unanswered {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Late => "no answer",
            Self::GivenUp => "given up",
        })
    }
}

/// Blocking work that another thread can give up on.
#[derive(Default)]
pub(crate) struct Attempt {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    given_up: bool,
    stage: Option<Stage>,
    /// The connection being opened, to shut down on giving up.
    tcp: Option<TcpStream>,
}

impl State {
    fn give_up(&mut self) {
        self.given_up = true;
        if let Some(tcp) = self.tcp.take() {
            let _ = tcp.shutdown(Shutdown::Both);
        }
    }
}

impl Attempt {
    /// Whatever this attempt is running ends unanswered, as does anything it
    /// is asked to run after.
    pub(crate) fn give_up(&self) {
        self.state.lock().give_up();
        self.changed.notify_all();
    }

    /// `work`'s answer, unless `limit` passes or the attempt is given up
    /// first. `work` then ends in its own time and its answer is dropped.
    pub(crate) fn run<T: Send + 'static>(
        self: &Arc<Self>,
        limit: Duration,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, Unanswered> {
        let until = Instant::now() + limit;
        let answer = Arc::new(Mutex::new(None));
        let mut state = self.state.lock();
        if !state.given_up {
            let (attempt, answer) = (self.clone(), answer.clone());
            std::thread::Builder::new()
                .name("koan-dial".into())
                .spawn(move || {
                    let out = work();
                    let _state = attempt.state.lock();
                    *answer.lock() = Some(out);
                    attempt.changed.notify_all();
                })
                .expect("failed to spawn a dial thread");
        }
        loop {
            if state.given_up {
                return Err(Unanswered::GivenUp);
            }
            if let Some(out) = answer.lock().take() {
                state.tcp = None;
                return Ok(out);
            }
            if self.changed.wait_until(&mut state, until).timed_out() && answer.lock().is_none() {
                state.give_up();
                return Err(Unanswered::Late);
            }
        }
    }

    /// Say what is being done, and on which connection. An error once the
    /// attempt is given up, so that nothing more is done for it.
    fn at(&self, stage: Stage, tcp: Option<&TcpStream>) -> Result<(), IoError> {
        let mut state = self.state.lock();
        if state.given_up {
            return Err(ErrorKind::Interrupted.into());
        }
        state.stage = Some(stage);
        if let Some(tcp) = tcp {
            state.tcp = Some(tcp.try_clone()?);
        }
        Ok(())
    }

    fn stage(&self) -> Stage {
        self.state.lock().stage.unwrap_or(Stage::Lookup)
    }
}

/// Open `url`, `ws` or `wss`, within `limit`. The socket comes back blocking,
/// with no timeouts set. Redirects are not followed.
pub(crate) fn open(
    attempt: &Arc<Attempt>,
    url: &str,
    limit: Duration,
) -> Result<Socket, DialError> {
    let system = Net {
        lookup: |host: &str, port: u16| Ok((host, port).to_socket_addrs()?.collect()),
        connect: TcpStream::connect_timeout,
    };
    open_on(system, attempt, url, limit)
}

/// The two steps that ask the system rather than the server.
struct Net<L, C> {
    lookup: L,
    connect: C,
}

fn open_on<L, C>(
    net: Net<L, C>,
    attempt: &Arc<Attempt>,
    url: &str,
    limit: Duration,
) -> Result<Socket, DialError>
where
    L: Fn(&str, u16) -> Result<Vec<SocketAddr>, IoError> + Send + 'static,
    C: Fn(&SocketAddr, Duration) -> Result<TcpStream, IoError> + Send + 'static,
{
    let until = Instant::now() + limit;
    let (dialling, url) = (attempt.clone(), url.to_owned());
    match attempt.run(limit, move || steps(&net, &dialling, &url, until)) {
        Ok(Ok(socket)) => Ok(socket),
        Ok(Err(tungstenite::Error::Io(e))) if e.kind() == ErrorKind::TimedOut => {
            Err(DialError::Stalled(attempt.stage()))
        }
        Ok(Err(e)) => Err(DialError::Failed(attempt.stage(), Box::new(e))),
        Err(Unanswered::Late) => Err(DialError::Stalled(attempt.stage())),
        Err(Unanswered::GivenUp) => Err(DialError::GivenUp(attempt.stage())),
    }
}

#[allow(clippy::result_large_err)]
fn steps<L, C>(
    net: &Net<L, C>,
    attempt: &Attempt,
    url: &str,
    until: Instant,
) -> Result<Socket, tungstenite::Error>
where
    L: Fn(&str, u16) -> Result<Vec<SocketAddr>, IoError>,
    C: Fn(&SocketAddr, Duration) -> Result<TcpStream, IoError>,
{
    let request = url.into_client_request()?;
    let mode = tungstenite::client::uri_mode(request.uri())?;
    let host = request.uri().host().ok_or(UrlError::NoHostName)?;
    let host = host.trim_matches(['[', ']']).to_owned();
    let port = request.uri().port_u16().unwrap_or(match mode {
        Mode::Plain => 80,
        Mode::Tls => 443,
    });

    attempt.at(Stage::Lookup, None)?;
    let addrs = (net.lookup)(&host, port)?;

    attempt.at(Stage::Connect, None)?;
    let mut tcp = first_to_answer(&net.connect, attempt, &addrs, until)?;
    tcp.set_nodelay(true)?;

    let stream = match mode {
        Mode::Plain => MaybeTlsStream::Plain(tcp),
        Mode::Tls => {
            attempt.at(Stage::Tls, None)?;
            let name = rustls::pki_types::ServerName::try_from(host)
                .map_err(|_| TlsError::InvalidDnsName)?;
            let mut tls = rustls::ClientConnection::new(tls()?, name).map_err(TlsError::from)?;
            while tls.is_handshaking() {
                tls.complete_io(&mut tcp)?;
            }
            MaybeTlsStream::Rustls(rustls::StreamOwned::new(tls, tcp))
        }
    };

    attempt.at(Stage::Upgrade, None)?;
    match tungstenite::client::client_with_config(request, stream, None) {
        Ok((socket, _)) => Ok(socket),
        Err(HandshakeError::Failure(e)) => Err(e),
        // Only a socket with a timeout, or one that does not block.
        Err(HandshakeError::Interrupted(_)) => Err(IoError::from(ErrorKind::TimedOut).into()),
    }
}

/// The first of `addrs` to answer. Each has an even share of the time left,
/// so that one that swallows packets leaves some for the next.
fn first_to_answer(
    connect: &impl Fn(&SocketAddr, Duration) -> Result<TcpStream, IoError>,
    attempt: &Attempt,
    addrs: &[SocketAddr],
    until: Instant,
) -> Result<TcpStream, IoError> {
    let mut last = IoError::new(ErrorKind::NotFound, "the name has no address");
    for (i, addr) in addrs.iter().enumerate() {
        let left = until.saturating_duration_since(Instant::now());
        let share = left / (addrs.len() - i) as u32;
        match connect(addr, share.max(Duration::from_millis(1))) {
            Ok(tcp) => {
                attempt.at(Stage::Connect, Some(&tcp))?;
                return Ok(tcp);
            }
            Err(e) => last = e,
        }
        attempt.at(Stage::Connect, None)?;
    }
    Err(last)
}

/// Certificates checked against the web's roots.
fn tls() -> Result<Arc<rustls::ClientConfig>, TlsError> {
    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    if let Some(config) = CONFIG.get() {
        return Ok(config.clone());
    }
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(CONFIG.get_or_init(|| Arc::new(config)).clone())
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::{Read, Write};
    use std::net::{IpAddr, Ipv4Addr, TcpListener};
    use std::sync::mpsc;

    use super::*;

    const SHORT: Duration = Duration::from_millis(400);

    /// `f`'s answer, or a failure if it is still waiting long after it should
    /// have stopped.
    pub(crate) fn answered<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || tx.send(f()));
        rx.recv_timeout(Duration::from_secs(8))
            .expect("still waiting on a server that says nothing")
    }

    /// A server that takes every connection and says nothing. Each one it has
    /// taken comes down the channel once it has sent something.
    pub(crate) fn silent() -> (SocketAddr, mpsc::Receiver<TcpStream>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for tcp in listener.incoming() {
                let mut tcp = tcp.unwrap();
                let _ = tcp.read(&mut [0; 4096]);
                if tx.send(tcp).is_err() {
                    return;
                }
            }
        });
        (addr, rx)
    }

    fn stalled_at(url: String) -> Stage {
        match answered(move || open(&Arc::default(), &url, SHORT)) {
            Err(DialError::Stalled(stage)) => stage,
            Err(e) => panic!("{e}"),
            Ok(_) => panic!("connected"),
        }
    }

    /// Longer than anything here waits.
    fn never<T>() -> T {
        std::thread::sleep(Duration::from_secs(60));
        unreachable!("waited for")
    }

    const NOWHERE: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 9);

    #[test]
    fn a_lookup_with_no_answer_is_given_up() {
        let net = Net {
            lookup: |_: &str, _| never(),
            connect: |_: &SocketAddr, _| never(),
        };
        let e = answered(|| open_on(net, &Arc::default(), "ws://music.invalid/", SHORT));
        assert!(matches!(e, Err(DialError::Stalled(Stage::Lookup))));
    }

    #[test]
    fn a_connection_nothing_takes_is_given_up() {
        let net = Net {
            lookup: |_: &str, _| Ok(vec![NOWHERE]),
            connect: |_: &SocketAddr, _| never(),
        };
        let e = answered(|| open_on(net, &Arc::default(), "ws://music.invalid/", SHORT));
        assert!(matches!(e, Err(DialError::Stalled(Stage::Connect))));
    }

    #[test]
    fn a_tls_handshake_with_no_answer_is_given_up() {
        let (addr, _taken) = silent();
        assert_eq!(stalled_at(format!("wss://{addr}/")), Stage::Tls);
    }

    #[test]
    fn an_upgrade_with_no_answer_is_given_up_and_the_connection_closed() {
        let (addr, taken) = silent();
        assert_eq!(stalled_at(format!("ws://{addr}/")), Stage::Upgrade);
        let mut tcp = taken.recv().unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        assert_eq!(tcp.read(&mut [0; 16]).unwrap(), 0);
    }

    /// A timeout on each read would let this go on for as long as it liked.
    #[test]
    fn an_answer_that_only_trickles_is_given_up() {
        let (addr, taken) = silent();
        std::thread::spawn(move || {
            let mut tcp = taken.recv().unwrap();
            let _ = tcp.write_all(b"HTTP/1.1 101 Switching Protocols\r\nX: ");
            while tcp.write_all(b"x").is_ok() {
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        assert_eq!(stalled_at(format!("ws://{addr}/")), Stage::Upgrade);
    }

    #[test]
    fn an_address_that_swallows_packets_leaves_time_for_the_next() {
        let live = TcpListener::bind("127.0.0.1:0").unwrap();
        let addrs = vec![NOWHERE, live.local_addr().unwrap()];
        std::thread::spawn(move || {
            let mut socket = tungstenite::accept(live.accept().unwrap().0).unwrap();
            let _ = socket.send("hello".into());
            let _ = socket.read();
        });
        let net = Net {
            lookup: move |_: &str, _| Ok(addrs.clone()),
            connect: |addr: &SocketAddr, limit| {
                if *addr == NOWHERE {
                    std::thread::sleep(limit);
                    return Err(ErrorKind::TimedOut.into());
                }
                TcpStream::connect_timeout(addr, limit)
            },
        };
        let limit = Duration::from_secs(3);
        let dial = move || open_on(net, &Arc::default(), "ws://music.invalid/", limit);
        let mut socket = answered(dial).unwrap();
        assert_eq!(socket.read().unwrap().into_text().unwrap(), "hello");
    }

    #[test]
    fn a_dial_is_given_up_when_asked() {
        let (addr, taken) = silent();
        let attempt = Arc::new(Attempt::default());
        let dialling = attempt.clone();
        std::thread::spawn(move || {
            let _held = taken.recv();
            dialling.give_up();
            std::thread::sleep(Duration::from_secs(60));
        });
        let (again, url) = (attempt.clone(), format!("ws://{addr}/"));
        let e = answered(move || open(&attempt, &url, LIMIT));
        assert!(matches!(e, Err(DialError::GivenUp(Stage::Upgrade))));
        assert_eq!(
            again.run(LIMIT, || panic!("ran for an attempt given up")),
            Err::<(), _>(Unanswered::GivenUp)
        );
    }
}
