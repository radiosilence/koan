//! Mutual TLS 1.3 between kōan devices on one network.
//!
//! rustls does all of it: the handshake, the ciphers, the signatures and the
//! checking of them. This module is its configuration, and the reading and
//! writing around it. Each end presents its device key (`remote::proof`) as a
//! raw public key (RFC 7250) with no certificate and no name, signs the
//! handshake with ML-DSA-65, and agrees a key by X25519MLKEM768, the one
//! group offered. There is no resumption, no early data and no server name.
//!
//! What a finished handshake says is that the other end holds the private half
//! of the key it showed, and nothing about whose key that is: any device's is
//! let through, since a stranger may connect too. Who holds it is
//! `proof::listed`, asked with the id the peer states inside the connection,
//! and a peer not listed is encrypted to but not authenticated: someone
//! relaying between two strangers can read what they say.
//!
//! An app from before this speaks a plain WebSocket. A listener tells the two
//! apart by the first byte, and a dialler falls back when the other end answers
//! nothing in TLS. A plain connection carries no key, so its peer is a
//! stranger, and forcing the fallback gains no more than that.

use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::ops::DerefMut;
use std::os::fd::{AsRawFd, RawFd};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{
    CryptoProvider, WebPkiSupportedAlgorithms, aws_lc_rs, verify_tls13_signature_with_raw_key,
};
use rustls::pki_types::{
    CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, SubjectPublicKeyInfoDer,
    UnixTime,
};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::sign::CertifiedKey;
use rustls::{
    ClientConfig, ClientConnection, ConnectionCommon, DigitallySignedStruct, DistinguishedName,
    Error, PeerIncompatible, ServerConfig, ServerConnection, SideData, SignatureScheme,
    StreamOwned,
};
use tungstenite::WebSocket;
use tungstenite::handshake::{HandshakeError, HandshakeRole};

use crate::remote::wire;

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// The one signature a device makes or takes. Never negotiated down.
const SCHEMES: &[SignatureScheme] = &[SignatureScheme::ML_DSA_65];

/// The largest message taken from one of this account's devices, or one
/// shared with it. The largest real one is a command naming every track it
/// plays: about 42 bytes a track, so this is room for some 200,000. A state
/// carries only the part of a long queue around the current track.
pub(crate) const MAX_MESSAGE: usize = 8 * 1024 * 1024;

/// The largest message taken from any other peer, and from each until it has
/// proved which device it is: some 6,000 tracks, or a state that `nearby` has
/// cut to fit.
pub(crate) const STRANGER_MESSAGE: usize = 256 * 1024;

/// How much rustls holds that the socket has not taken: a whole message, with
/// what its records and the messages around it add.
const TLS_BUFFER: usize = MAX_MESSAGE + 256 * 1024;

/// A first byte of a TLS connection: a handshake record (RFC 9846, 5.1). A
/// WebSocket's is the `G` of its `GET`.
const TLS_HANDSHAKE: u8 = 0x16;

/// What a WebSocket runs over: TLS, or a bare socket.
pub(crate) trait Io: Read + Write + Send {}
impl<T: Read + Write + Send> Io for T {}

/// A stream that says it was interrupted each time it has read `TURN` bytes,
/// and carries on when read again. One message can come in any number of empty
/// parts, all read in one call: without this a peer sending them would keep
/// `wire::drive` from ever asking whether the connection is over.
pub(crate) struct Turns {
    io: Box<dyn Io>,
    left: usize,
}

const TURN: usize = 1024 * 1024;

impl Turns {
    fn new(io: Box<dyn Io>) -> Self {
        Self { io, left: TURN }
    }
}

impl Read for Turns {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.left == 0 {
            self.left = TURN;
            return Err(ErrorKind::Interrupted.into());
        }
        let read = self.io.read(buf)?;
        self.left = self.left.saturating_sub(read);
        Ok(read)
    }
}

impl Write for Turns {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.io.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.io.flush()
    }
}

pub(crate) type Socket = WebSocket<Turns>;

/// A nearby connection, with its WebSocket open and its descriptor
/// non-blocking.
pub(crate) struct Opened {
    pub socket: Socket,
    pub fd: RawFd,
    /// The public key the other end proved it holds, base64 as
    /// `proof::public_key` writes it. `None` over a plain WebSocket, and from
    /// a dialler that showed none.
    pub key: Option<String>,
}

impl std::fmt::Debug for Opened {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Opened").field("key", &self.key).finish()
    }
}

/// The key a device presents.
pub(crate) struct Identity {
    key: Arc<CertifiedKey>,
    /// Its public half: base64 of its SubjectPublicKeyInfo (RFC 9881).
    pub public: String,
}

impl Identity {
    /// From an ML-DSA-65 private key as PKCS#8.
    pub fn from_pkcs8(pkcs8: &[u8]) -> Option<Self> {
        let der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(pkcs8.to_vec()));
        let key = PROVIDER.key_provider.load_private_key(der).ok()?;
        key.choose_scheme(SCHEMES)?;
        let public = key.public_key()?.to_vec();
        Some(Self {
            public: B64.encode(&public),
            key: Arc::new(CertifiedKey::new(vec![CertificateDer::from(public)], key)),
        })
    }
}

static PROVIDER: LazyLock<Arc<CryptoProvider>> = LazyLock::new(|| {
    Arc::new(CryptoProvider {
        kx_groups: vec![aws_lc_rs::kx_group::X25519MLKEM768],
        ..aws_lc_rs::default_provider()
    })
});

/// Takes any ML-DSA-65 key whose holder signed this handshake with it. The
/// signature is rustls's to check, and nothing here says who the holder is.
#[derive(Debug)]
struct AnyDevice(WebPkiSupportedAlgorithms);

impl AnyDevice {
    fn new() -> Arc<Self> {
        Arc::new(Self(PROVIDER.signature_verification_algorithms))
    }

    fn check(
        &self,
        message: &[u8],
        key: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        if !SCHEMES.contains(&signed.scheme) {
            return Err(PeerIncompatible::NoSignatureSchemesInCommon.into());
        }
        let key = SubjectPublicKeyInfoDer::from(key.as_ref());
        verify_tls13_signature_with_raw_key(message, &key, signed, &self.0)
    }
}

/// Only TLS 1.3 is configured, so rustls never asks.
fn no_tls12() -> Result<HandshakeSignatureValid, Error> {
    Err(Error::General("TLS 1.3 only".into()))
}

impl ServerCertVerifier for AnyDevice {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        no_tls12()
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        key: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.check(message, key, signed)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        SCHEMES.to_vec()
    }

    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

impl ClientCertVerifier for AnyDevice {
    /// A dialler that can sign with nothing taken here is a stranger rather
    /// than refused. kōan's own always sends a key.
    fn client_auth_mandatory(&self) -> bool {
        false
    }

    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        no_tls12()
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        key: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.check(message, key, signed)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        SCHEMES.to_vec()
    }

    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

fn server_config(me: &Identity) -> Result<ServerConfig, Error> {
    let mut config = ServerConfig::builder_with_provider(PROVIDER.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_client_cert_verifier(AnyDevice::new())
        .with_cert_resolver(Arc::new(
            rustls::server::AlwaysResolvesServerRawPublicKeys::new(me.key.clone()),
        ));
    config.send_tls13_tickets = 0;
    config.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
    config.max_early_data_size = 0;
    Ok(config)
}

fn client_config(me: &Identity) -> Result<ClientConfig, Error> {
    let mut config = ClientConfig::builder_with_provider(PROVIDER.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(AnyDevice::new())
        .with_client_cert_resolver(Arc::new(
            rustls::client::AlwaysResolvesClientRawPublicKeys::new(me.key.clone()),
        ));
    config.enable_sni = false;
    config.enable_early_data = false;
    config.resumption = rustls::client::Resumption::disabled();
    Ok(config)
}

/// A TLS connection as a non-blocking stream.
///
/// Reading is rustls's own. Writing is not, since `StreamOwned` reads whatever
/// has arrived when a write would block, and then takes nothing of what it was
/// given if its buffer is full: tungstenite takes that for a reset and drops
/// the connection. Here a write that has to wait says so.
struct Tls<C>(StreamOwned<C, TcpStream>);

impl<C, S> Tls<C>
where
    C: DerefMut<Target = ConnectionCommon<S>>,
    S: SideData,
{
    /// Hand the socket every record waiting for it.
    fn send(&mut self) -> std::io::Result<()> {
        while self.0.conn.wants_write() {
            match self.0.conn.write_tls(&mut self.0.sock) {
                Ok(0) => return Err(ErrorKind::WriteZero.into()),
                Ok(_) => {}
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

impl<C, S> Read for Tls<C>
where
    C: DerefMut<Target = ConnectionCommon<S>>,
    S: SideData,
{
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf)
    }
}

impl<C, S> Write for Tls<C>
where
    C: DerefMut<Target = ConnectionCommon<S>>,
    S: SideData,
{
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.send()?;
        let taken = self.0.conn.writer().write(buf)?;
        // Taken whether it goes now or not. The next write or flush sends what
        // is left, and finds any error that lasts.
        let _ = self.send();
        Ok(taken)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.send()?;
        self.0.sock.flush()
    }
}

/// Wait for `fd` to be ready for `events`, or for `until`, and no longer than
/// `most`.
fn wait(fd: RawFd, events: i16, until: Instant, most: Duration) -> Result<(), String> {
    let left = until.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err("timed out: no handshake in time".into());
    }
    let mut fds = [libc::pollfd {
        fd,
        events,
        revents: 0,
    }];
    // Rounded up, so that a wait that ran its time finds it passed.
    let ms = (left.min(most).as_millis() + 1) as i32;
    // SAFETY: a live array of the length given.
    unsafe { libc::poll(fds.as_mut_ptr(), 1, ms) };
    Ok(())
}

/// Why a TLS handshake did not finish.
enum NoTls {
    /// The other end answered with something else, or hung up: an app from
    /// before TLS.
    NotSpoken(String),
    Failed(String),
}

/// Run `conn`'s handshake over `sock` by `until`, however slowly the other end
/// sends its part.
fn shake<C, S>(mut conn: C, mut sock: TcpStream, until: Instant) -> Result<Tls<C>, NoTls>
where
    C: DerefMut<Target = ConnectionCommon<S>>,
    S: SideData,
{
    conn.set_buffer_limit(Some(TLS_BUFFER));
    while conn.is_handshaking() || conn.wants_write() {
        let Err(e) = conn.complete_io(&mut sock) else {
            continue;
        };
        if e.kind() == ErrorKind::WouldBlock {
            let events = libc::POLLIN | if conn.wants_write() { libc::POLLOUT } else { 0 };
            wait(sock.as_raw_fd(), events, until, Duration::MAX).map_err(NoTls::Failed)?;
            continue;
        }
        let alerted = e
            .get_ref()
            .and_then(|e| e.downcast_ref::<Error>())
            .is_some_and(|e| matches!(e, Error::AlertReceived(_)));
        return Err(if alerted || conn.protocol_version().is_some() {
            NoTls::Failed(format!("TLS: {e}"))
        } else {
            NoTls::NotSpoken(e.to_string())
        });
    }
    Ok(Tls(StreamOwned::new(conn, sock)))
}

/// The key the other end of `tls` signed the handshake with.
fn proved<C, S>(tls: &Tls<C>) -> Option<String>
where
    C: DerefMut<Target = ConnectionCommon<S>>,
    S: SideData,
{
    let key = tls.0.conn.peer_certificates()?.first()?;
    Some(B64.encode(key))
}

/// Both ends' WebSocket limits, from the first byte: a stranger's, until
/// `wire::Session::max_message` says otherwise.
fn socket_config() -> tungstenite::protocol::WebSocketConfig {
    let mut config = tungstenite::protocol::WebSocketConfig::default();
    wire::limit(&mut config, STRANGER_MESSAGE);
    config
}

/// Carry a WebSocket handshake on until it is done or it is `until`.
fn finish<R: HandshakeRole>(
    mut attempt: Result<R::FinalResult, HandshakeError<R>>,
    fd: RawFd,
    until: Instant,
) -> Result<R::FinalResult, String> {
    loop {
        match attempt {
            Ok(done) => return Ok(done),
            Err(HandshakeError::Failure(e)) => return Err(e.to_string()),
            Err(HandshakeError::Interrupted(mid)) => {
                // Only reads wait on the peer; what is written is a few
                // hundred bytes, so a write that would block is retried soon
                // after.
                wait(fd, libc::POLLIN, until, Duration::from_millis(100))?;
                attempt = mid.handshake();
            }
        }
    }
}

/// Serve the connection a peer opened as `sock`: TLS, presenting `me`, or a
/// plain WebSocket, whichever it began. Done within `deadline`, however slowly
/// the peer sends.
pub(crate) fn accept(
    sock: TcpStream,
    me: Option<&Identity>,
    deadline: Duration,
) -> Result<Opened, String> {
    let until = Instant::now() + deadline;
    sock.set_nonblocking(true).map_err(|e| e.to_string())?;
    let _ = sock.set_nodelay(true);
    let fd = sock.as_raw_fd();
    let mut first = [0u8; 1];
    loop {
        match sock.peek(&mut first) {
            Ok(0) => return Err("hung up".into()),
            Ok(_) => break,
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                wait(fd, libc::POLLIN, until, Duration::MAX)?;
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    let (io, key): (Box<dyn Io>, _) = if first[0] == TLS_HANDSHAKE {
        let me = me.ok_or("no key to present")?;
        let config = Arc::new(server_config(me).map_err(|e| e.to_string())?);
        let conn = ServerConnection::new(config).map_err(|e| e.to_string())?;
        match shake(conn, sock, until) {
            Ok(tls) => {
                let key = proved(&tls);
                (Box::new(tls), key)
            }
            Err(NoTls::NotSpoken(e) | NoTls::Failed(e)) => return Err(e),
        }
    } else {
        (Box::new(sock), None)
    };
    let attempt = tungstenite::accept_with_config(Turns::new(io), Some(socket_config()));
    let socket = finish(attempt, fd, until)?;
    Ok(Opened { socket, fd, key })
}

/// How long to wait for a device to take a connection.
const CONNECT: Duration = Duration::from_secs(3);

/// Why a device was not reached.
pub(crate) enum Unreached {
    /// Nothing took the connection at this address.
    Connect(String),
    /// It was taken, and failed after that.
    After(String),
}

/// Dial `target`, named `host` in the request: TLS, presenting `me`, and a
/// plain WebSocket on a second connection if the other end speaks none.
pub(crate) fn dial(
    target: &SocketAddr,
    host: &str,
    me: &Identity,
    deadline: Duration,
) -> Result<Opened, Unreached> {
    let connect = || {
        let sock = TcpStream::connect_timeout(target, CONNECT)?;
        sock.set_nonblocking(true)?;
        let _ = sock.set_nodelay(true);
        Ok::<_, std::io::Error>(sock)
    };
    let sock = connect().map_err(|e| Unreached::Connect(e.to_string()))?;
    let after = |e: &dyn std::fmt::Display| Unreached::After(e.to_string());
    let until = Instant::now() + deadline;
    let config = Arc::new(client_config(me).map_err(|e| after(&e))?);
    // rustls wants a name to check a certificate against. There is neither.
    let name = ServerName::try_from("koan.invalid").map_err(|e| after(&e))?;
    let conn = ClientConnection::new(config, name).map_err(|e| after(&e))?;
    let (fd, io, key): (_, Box<dyn Io>, _) = match shake(conn, sock, until) {
        Ok(tls) => {
            let key = proved(&tls);
            (tls.0.sock.as_raw_fd(), Box::new(tls), key)
        }
        Err(NoTls::Failed(e)) => return Err(Unreached::After(e)),
        Err(NoTls::NotSpoken(e)) => {
            log::debug!("nearby: {target} speaks no TLS ({e}); a plain WebSocket");
            let sock = connect().map_err(|e| after(&e))?;
            (sock.as_raw_fd(), Box::new(sock), None)
        }
    };
    let url = format!("ws://{host}/");
    let attempt = tungstenite::client::client_with_config(
        url.as_str(),
        Turns::new(io),
        Some(socket_config()),
    );
    let (socket, _) = finish(attempt, fd, until).map_err(Unreached::After)?;
    Ok(Opened { socket, fd, key })
}

#[cfg(test)]
pub(crate) mod tests {
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use rustls::HandshakeKind;
    use tungstenite::Message;

    use super::*;
    use crate::remote::proof;
    use crate::remote::wire::Waker;

    const LONG: Duration = Duration::from_secs(20);

    fn device() -> Arc<Identity> {
        proof::made_now().unwrap()
    }

    /// `victim`'s public key, over the private key of a device that wants to
    /// pass for it.
    fn forged(victim: &Identity) -> Identity {
        Identity {
            key: Arc::new(CertifiedKey::new(
                victim.key.cert.clone(),
                device().key.key.clone(),
            )),
            public: victim.public.clone(),
        }
    }

    /// A key as devices had before ML-DSA.
    fn ed25519() -> Identity {
        let der = ring::signature::Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new());
        let der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(der.unwrap().as_ref().to_vec()));
        let key = PROVIDER.key_provider.load_private_key(der).unwrap();
        let public = key.public_key().unwrap().to_vec();
        Identity {
            public: B64.encode(&public),
            key: Arc::new(CertifiedKey::new(vec![CertificateDer::from(public)], key)),
        }
    }

    /// Hand what one end has written to the other.
    fn pass<A: SideData, B: SideData>(
        from: &mut ConnectionCommon<A>,
        to: &mut ConnectionCommon<B>,
    ) -> Result<bool, Error> {
        let mut flight = Vec::new();
        while from.wants_write() {
            from.write_tls(&mut flight).unwrap();
        }
        let mut left = &flight[..];
        while !left.is_empty() {
            to.read_tls(&mut left).unwrap();
            to.process_new_packets()?;
        }
        Ok(!flight.is_empty())
    }

    /// A handshake in memory, with the error of whichever end refused it.
    fn shaken(
        listener: ServerConfig,
        dialler: ClientConfig,
    ) -> Result<(ServerConnection, ClientConnection), Error> {
        let name = ServerName::try_from("koan.invalid").unwrap();
        let mut client = ClientConnection::new(Arc::new(dialler), name).unwrap();
        let mut server = ServerConnection::new(Arc::new(listener)).unwrap();
        while pass(&mut client, &mut server)? | pass(&mut server, &mut client)? {}
        Ok((server, client))
    }

    fn connect(listener: &Identity, dialler: &Identity) -> Result<(), Error> {
        shaken(
            server_config(listener).unwrap(),
            client_config(dialler).unwrap(),
        )
        .map(|_| ())
    }

    #[test]
    fn a_connection_is_post_quantum_mutual_and_made_afresh() {
        let (mac, phone) = (device(), device());
        for _ in 0..2 {
            let (server, client) =
                shaken(server_config(&mac).unwrap(), client_config(&phone).unwrap()).unwrap();
            for conn in [&**server, &**client] {
                assert_eq!(
                    conn.negotiated_key_exchange_group().unwrap().name(),
                    rustls::NamedGroup::X25519MLKEM768
                );
                assert_eq!(
                    conn.protocol_version(),
                    Some(rustls::ProtocolVersion::TLSv1_3)
                );
                assert_eq!(conn.handshake_kind(), Some(HandshakeKind::Full));
            }
            assert_eq!(server.server_name(), None);
            assert_eq!(client.tls13_tickets_received(), 0);
            let shown = |certs: Option<&[CertificateDer<'_>]>| B64.encode(&certs.unwrap()[0]);
            assert_eq!(shown(server.peer_certificates()), phone.public);
            assert_eq!(shown(client.peer_certificates()), mac.public);
        }
    }

    /// The fault that would undo the rest: a public key is no secret, so
    /// showing one must be worth nothing without its private half.
    #[test]
    fn a_key_shown_without_its_private_half_is_refused_at_either_end() {
        let (mac, phone) = (device(), device());
        let bad = |r: Result<(), Error>| {
            matches!(
                r,
                Err(Error::InvalidCertificate(
                    rustls::CertificateError::BadSignature
                ))
            )
        };
        assert!(connect(&mac, &phone).is_ok());
        assert!(bad(connect(&mac, &forged(&phone))), "a dialler");
        assert!(bad(connect(&forged(&mac), &phone)), "a listener");
    }

    #[test]
    fn classical_key_exchange_is_refused_at_either_end() {
        let (mac, phone) = (device(), device());
        let classical = || {
            Arc::new(CryptoProvider {
                kx_groups: vec![
                    aws_lc_rs::kx_group::X25519,
                    aws_lc_rs::kx_group::SECP256R1,
                    aws_lc_rs::kx_group::SECP384R1,
                ],
                ..aws_lc_rs::default_provider()
            })
        };
        let dialler = ClientConfig::builder_with_provider(classical())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(AnyDevice::new())
            .with_client_cert_resolver(Arc::new(
                rustls::client::AlwaysResolvesClientRawPublicKeys::new(phone.key.clone()),
            ));
        let refused = shaken(server_config(&mac).unwrap(), dialler);
        assert!(matches!(
            refused.map(|_| ()),
            Err(Error::PeerIncompatible(
                PeerIncompatible::NoKxGroupsInCommon
            ))
        ));
        let listener = ServerConfig::builder_with_provider(classical())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_client_cert_verifier(AnyDevice::new())
            .with_cert_resolver(Arc::new(
                rustls::server::AlwaysResolvesServerRawPublicKeys::new(mac.key.clone()),
            ));
        assert!(shaken(listener, client_config(&phone).unwrap()).is_err());
    }

    /// An Ed25519 key signs nothing either end takes: a dialler with one
    /// connects as nobody, and a listener with one is not connected to.
    #[test]
    fn an_ed25519_key_proves_nothing() {
        let (mac, older) = (device(), ed25519());
        let (server, _) =
            shaken(server_config(&mac).unwrap(), client_config(&older).unwrap()).unwrap();
        assert!(server.peer_certificates().is_none());
        assert!(connect(&older, &mac).is_err());
    }

    /// A signature by a scheme that was not offered is refused, whatever
    /// rustls can check.
    #[test]
    fn only_ml_dsa_65_is_offered_and_taken() {
        let verifier = AnyDevice::new();
        assert_eq!(
            ServerCertVerifier::supported_verify_schemes(&*verifier),
            [SignatureScheme::ML_DSA_65]
        );
        assert_eq!(
            ClientCertVerifier::supported_verify_schemes(&*verifier),
            [SignatureScheme::ML_DSA_65]
        );
        let older = ed25519();
        assert!(older.key.key.choose_scheme(SCHEMES).is_none());
        let der = ring::signature::Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new());
        assert!(Identity::from_pkcs8(der.unwrap().as_ref()).is_none());
    }

    fn listen() -> (TcpListener, SocketAddr) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        (listener, addr)
    }

    fn dialled(addr: SocketAddr, me: &Identity, deadline: Duration) -> Result<Opened, String> {
        dial(&addr, &addr.to_string(), me, deadline).map_err(|e| match e {
            Unreached::Connect(e) | Unreached::After(e) => e,
        })
    }

    /// Both ends of one connection over loopback, as the app opens them.
    fn met(listener: &Arc<Identity>, dialler: &Identity) -> (Opened, Opened) {
        let (at, addr) = listen();
        let me = listener.clone();
        let serving = std::thread::spawn(move || accept(at.accept().unwrap().0, Some(&me), LONG));
        let dialled = dialled(addr, dialler, LONG).unwrap();
        (serving.join().unwrap().unwrap(), dialled)
    }

    #[test]
    fn each_end_learns_the_key_the_other_holds() {
        let (mac, phone) = (device(), device());
        let (listener, dialler) = met(&mac, &phone);
        assert_eq!(listener.key.as_deref(), Some(&*phone.public));
        assert_eq!(dialler.key.as_deref(), Some(&*mac.public));
    }

    #[test]
    fn a_plain_websocket_on_the_same_port_carries_no_key() {
        let (at, addr) = listen();
        let older = std::thread::spawn(move || {
            let stream = TcpStream::connect(addr).unwrap();
            tungstenite::client(format!("ws://{addr}/"), stream).is_ok()
        });
        let opened = accept(at.accept().unwrap().0, Some(&device()), LONG).unwrap();
        assert_eq!(opened.key, None);
        assert!(older.join().unwrap());
    }

    /// An older listener hangs up on TLS, and so can anybody who wants the
    /// fallback: what it opens has no key.
    #[test]
    fn a_listener_with_no_tls_is_dialled_plain() {
        let (at, addr) = listen();
        let older = std::thread::spawn(move || {
            assert!(tungstenite::accept(at.accept().unwrap().0).is_err());
            tungstenite::accept(at.accept().unwrap().0).is_ok()
        });
        let started = Instant::now();
        assert_eq!(dialled(addr, &device(), LONG).unwrap().key, None);
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(older.join().unwrap());
    }

    /// A listener that speaks TLS and fails it is not dialled another way.
    #[test]
    fn a_listener_that_fails_tls_is_not_dialled_plain() {
        let (at, addr) = listen();
        let forger = std::thread::spawn(move || {
            let bad = accept(at.accept().unwrap().0, Some(&forged(&device())), LONG).is_err();
            at.set_nonblocking(true).unwrap();
            std::thread::sleep(Duration::from_millis(200));
            bad && at.accept().is_err()
        });
        let error = dialled(addr, &device(), LONG).unwrap_err();
        assert!(error.starts_with("TLS"), "{error}");
        assert!(forger.join().unwrap());
    }

    /// Copy from `from` to `to` a byte at a time.
    fn trickle(mut from: TcpStream, mut to: TcpStream) {
        let mut byte = [0u8; 1];
        while matches!(from.read(&mut byte), Ok(1)) && to.write_all(&byte).is_ok() {}
    }

    #[test]
    fn a_handshake_sent_a_byte_at_a_time_is_finished() {
        let (mac, phone) = (device(), device());
        let (at, addr) = listen();
        let (relay, relayed) = listen();
        std::thread::spawn(move || {
            let near = relay.accept().unwrap().0;
            let far = TcpStream::connect(addr).unwrap();
            near.set_nodelay(true).unwrap();
            far.set_nodelay(true).unwrap();
            let (n, f) = (near.try_clone().unwrap(), far.try_clone().unwrap());
            std::thread::spawn(move || trickle(near, far));
            trickle(f, n);
        });
        let me = mac.clone();
        let serving = std::thread::spawn(move || accept(at.accept().unwrap().0, Some(&me), LONG));
        let dialler = dialled(relayed, &phone, LONG).unwrap();
        assert_eq!(dialler.key.as_deref(), Some(&*mac.public));
        let listener = serving.join().unwrap().unwrap();
        assert_eq!(listener.key.as_deref(), Some(&*phone.public));
    }

    /// Nothing sent, a handshake begun and left, and one kept going a byte at
    /// a time for longer than there is: each is given up on, at either end.
    #[test]
    fn a_stalled_handshake_runs_out_of_time() {
        const SHORT: Duration = Duration::from_millis(300);
        let gives_up = |act: &dyn Fn() -> Result<Opened, String>| {
            let started = Instant::now();
            let error = act().unwrap_err();
            assert!(error.contains("timed out"), "{error}");
            assert!(started.elapsed() < Duration::from_secs(3));
        };
        // A TLS record that says 16 KB follow, and an HTTP request line.
        for start in [
            &b""[..],
            &[0x16, 3, 1, 0x3f, 0xff],
            b"GET / HTTP/1.1\r\nX: ",
        ] {
            for drip in [false, true] {
                let (at, addr) = listen();
                let done = Arc::new(AtomicBool::new(false));
                let over = done.clone();
                let staller = std::thread::spawn(move || {
                    let mut stream = TcpStream::connect(addr).unwrap();
                    stream.write_all(start).unwrap();
                    while !over.load(Ordering::Relaxed) {
                        if drip && !start.is_empty() && stream.write_all(b"G").is_err() {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(20));
                    }
                });
                let me = device();
                gives_up(&|| accept(at.accept().unwrap().0, Some(&me), SHORT));
                done.store(true, Ordering::Relaxed);
                staller.join().unwrap();
            }
        }
        // A listener that takes the connection and says nothing. No plain
        // connection follows: there is no saying what it speaks.
        let (at, addr) = listen();
        gives_up(&|| dialled(addr, &device(), SHORT));
        at.set_nonblocking(true).unwrap();
        assert!(at.accept().is_ok() && at.accept().is_err());
    }

    /// Sends what it has at once, and is done when both ends have all of the
    /// other's.
    struct Bulk {
        out: Vec<String>,
        /// The lengths still to come, and how many ends have had them all.
        want: Vec<usize>,
        full: Arc<AtomicUsize>,
        /// An end has stopped, which on its own the other may never hear.
        over: Arc<AtomicBool>,
        wakers: [Arc<Waker>; 2],
    }

    impl wire::Session for Bulk {
        fn outgoing(&mut self) -> Vec<String> {
            std::mem::take(&mut self.out)
        }
        fn incoming(&mut self, text: &str) {
            assert_eq!(text.len(), self.want.remove(0));
            if self.want.is_empty() {
                self.full.fetch_add(1, Ordering::SeqCst);
                self.wakers.iter().for_each(|w| w.wake());
            }
        }
        fn done(&self) -> bool {
            self.full.load(Ordering::SeqCst) == 2 || self.over.load(Ordering::SeqCst)
        }
        fn max_message(&self) -> Option<usize> {
            Some(MAX_MESSAGE)
        }
    }

    /// Send `sizes` each way at once, to a listener that starts reading late.
    fn both_ways<A, B>(
        mut listener: (WebSocket<A>, RawFd),
        mut dialler: (WebSocket<B>, RawFd),
        sizes: &[usize],
    ) where
        A: Read + Write + Send,
        B: Read + Write + Send,
    {
        let wakers = [Waker::new().unwrap(), Waker::new().unwrap()];
        let full = Arc::new(AtomicUsize::new(0));
        let over = Arc::new(AtomicBool::new(false));
        let stop = || {
            over.store(true, Ordering::SeqCst);
            wakers.iter().for_each(|w| w.wake());
        };
        let session = || Bulk {
            out: sizes.iter().map(|n| "x".repeat(*n)).collect(),
            want: sizes.to_vec(),
            full: full.clone(),
            over: over.clone(),
            wakers: wakers.clone(),
        };
        std::thread::scope(|s| {
            let late = s.spawn(|| {
                std::thread::sleep(Duration::from_millis(200));
                let mut session = session();
                let end = wire::drive(&mut listener.0, listener.1, &wakers[0], &mut session);
                stop();
                end
            });
            let mut session = session();
            let near = wire::drive(&mut dialler.0, dialler.1, &wakers[1], &mut session);
            stop();
            let far = late.join().unwrap();
            // Whichever is done first closes; the other may see that instead.
            assert_eq!(full.load(Ordering::SeqCst), 2, "{near:?}, {far:?}");
        });
    }

    #[test]
    fn the_largest_messages_pass_both_ways_at_once() {
        let (mac, phone) = (device(), device());
        for sizes in [
            &[MAX_MESSAGE][..],
            // More than one waiting, so that rustls's buffer fills.
            &[MAX_MESSAGE - 1024 * 1024, 900 * 1024, 100 * 1024, 7],
        ] {
            for _ in 0..3 {
                let (l, d) = met(&mac, &phone);
                both_ways((l.socket, l.fd), (d.socket, d.fd), sizes);
            }
        }
    }

    /// One message, begun and never finished, in parts with nothing in them.
    #[test]
    fn a_message_that_never_ends_does_not_hold_the_connection_open() {
        struct Parts(usize);
        impl Read for Parts {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                // Text, not final, then continuations, not final; all empty.
                let frame: [u8; 2] = [u8::from(self.0 == 0), 0];
                buf[..2].copy_from_slice(&frame);
                self.0 += 2;
                assert!(self.0 <= 4 * TURN, "read without end");
                Ok(2)
            }
        }
        impl Write for Parts {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        struct Ends(std::cell::Cell<usize>);
        impl wire::Session for Ends {
            fn outgoing(&mut self) -> Vec<String> {
                Vec::new()
            }
            fn incoming(&mut self, _: &str) {}
            fn done(&self) -> bool {
                self.0.replace(self.0.get() + 1) == 2
            }
        }
        let waker = Waker::new().unwrap();
        let mut socket = WebSocket::from_raw_socket(
            Turns::new(Box::new(Parts(0))),
            tungstenite::protocol::Role::Client,
            Some(socket_config()),
        );
        let mut session = Ends(Default::default());
        wire::drive(&mut socket, waker.read_fd(), &waker, &mut session).unwrap();
    }

    #[test]
    fn a_message_over_the_limit_is_refused() {
        let (mut listener, mut dialler) = met(&device(), &device());
        let reading = std::thread::spawn(move || {
            loop {
                match listener.socket.read() {
                    Err(tungstenite::Error::Io(e)) if e.kind() == ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    other => return other,
                }
            }
        });
        // In two halves, each within the limit.
        use tungstenite::protocol::frame::{
            Frame,
            coding::{Data, OpCode},
        };
        let half = vec![b'x'; STRANGER_MESSAGE / 2 + 1];
        for (op, last) in [(Data::Text, false), (Data::Continue, true)] {
            let part = Frame::message(half.clone(), OpCode::Data(op), last);
            let _ = dialler.socket.write(Message::Frame(part));
            while let Err(tungstenite::Error::Io(e)) = dialler.socket.flush()
                && e.kind() == ErrorKind::WouldBlock
            {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        assert!(matches!(
            reading.join().unwrap(),
            Err(tungstenite::Error::Capacity(_))
        ));
    }

    /// The two ends of a TLS connection as rustls gives them, for the server
    /// link, which is the same type over other certificates.
    pub(crate) fn plain_rustls() -> (
        StreamOwned<ServerConnection, TcpStream>,
        StreamOwned<ClientConnection, TcpStream>,
    ) {
        let (at, addr) = listen();
        let server = std::thread::spawn(move || {
            let mut sock = at.accept().unwrap().0;
            let config = Arc::new(server_config(&device()).unwrap());
            let mut conn = ServerConnection::new(config).unwrap();
            while conn.is_handshaking() {
                conn.complete_io(&mut sock).unwrap();
            }
            StreamOwned::new(conn, sock)
        });
        let mut sock = TcpStream::connect(addr).unwrap();
        let config = Arc::new(client_config(&device()).unwrap());
        let name = ServerName::try_from("koan.invalid").unwrap();
        let mut conn = ClientConnection::new(config, name).unwrap();
        while conn.is_handshaking() || conn.wants_write() {
            conn.complete_io(&mut sock).unwrap();
        }
        (server.join().unwrap(), StreamOwned::new(conn, sock))
    }
}
