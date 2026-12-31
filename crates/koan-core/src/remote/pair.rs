//! Pairing: signing in a device that has no keyboard to type a password with.
//!
//! The device knows only the server's address. It opens a WebSocket at
//! `/rest/koanPair` and is given a pairing: an unguessable id for a link, and
//! a short code to read off the screen. Someone signed in elsewhere — the
//! phone, the Mac, the server's web page — approves it, and the server makes
//! an API key on their account and sends it down the waiting socket. Nothing
//! asks the server whether it has happened yet: the answer arrives when it
//! does. A koan extension, `koanPair`.
//!
//! The link carries the server and the id in the fragment of a koan.rocks
//! address, as invites do, so the site serving the page never sees them.
//!
//! RFC 8628's device grant in shape (code for user code, link for
//! `verification_uri_complete`, the socket for the device code) but not its
//! protocol: see the RFC 8628 section of the pairing protocol reference.

use std::net::{Shutdown, TcpStream};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tungstenite::stream::MaybeTlsStream;
use url::{Url, form_urlencoded};

use crate::config::Config;
use crate::helpers::SignInError;
use crate::remote::client::SubsonicError;
use crate::remote::dial::{self, DialError, Socket};

pub const PAIR_PAGE: &str = "https://koan.rocks/pair/";

/// Crockford's base32 codes, which the server and the device must agree on.
pub use koan_auth::pair::{CODE_ALPHABET, CODE_LEN};

/// The server pings a waiting device every half minute. Three missed mean
/// the connection is gone.
const SILENCE: Duration = Duration::from_secs(90);

/// What the server sends down a pairing socket: `Pending` once it is open,
/// then one outcome before it closes.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum PairMessage {
    #[serde(rename_all = "camelCase")]
    Pending {
        id: String,
        /// `XXXX-XXXX`, for someone to type.
        code: String,
        /// Seconds until the pairing lapses.
        expires_in: u64,
    },
    #[serde(rename_all = "camelCase")]
    Approved {
        username: String,
        api_key: String,
    },
    Declined,
    Expired,
}

impl From<koan_auth::pair::Outcome> for PairMessage {
    fn from(outcome: koan_auth::pair::Outcome) -> Self {
        use koan_auth::pair::Outcome;
        match outcome {
            Outcome::Approved { username, api_key } => Self::Approved { username, api_key },
            Outcome::Declined => Self::Declined,
            Outcome::Expired => Self::Expired,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PairError {
    #[error("not an http(s) server address: {0}")]
    BadUrl(String),
    #[error("could not reach the server: {0}")]
    Connect(String),
    /// The server answered, and has no pairing to offer: not koan, or a koan
    /// from before pairing.
    #[error("this server does not pair devices")]
    Unsupported,
    #[error("too many devices are waiting to pair from this network; try again in a few minutes")]
    TooMany,
    #[error("the server answered with something unexpected")]
    BadResponse,
    #[error("the sign-in was declined")]
    Declined,
    #[error("the code expired before anyone approved it")]
    Expired,
    #[error("the connection to the server closed")]
    Closed,
    #[error("no server is signed in")]
    NotSignedIn,
    /// No device is waiting on that id or code: it was mistyped, lapsed, or
    /// the device stopped waiting.
    #[error(
        "no device is waiting with that code; codes last ten minutes, so check the device for a new one"
    )]
    NotWaiting,
    /// Signed in with a credential that may not sign devices in: an app
    /// password.
    #[error("signing a device in needs this account's password or an API key, not an app password")]
    NotAllowed,
    #[error(transparent)]
    Remote(#[from] SubsonicError),
    #[error(transparent)]
    SignIn(#[from] SignInError),
}

/// A pairing the server is holding open for this device.
pub struct Pending {
    pub id: String,
    pub code: String,
    /// The universal link that opens the approval in the app, or the server's
    /// own page for someone without it.
    pub link: String,
    server: String,
    socket: Socket,
}

/// Ends a wait from another thread.
pub struct Cancel(TcpStream);

impl Cancel {
    pub fn cancel(&self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

/// Ask the server at `url` to pair this device, which approvers will see
/// called `device`. The id it links with goes too, so the approver can tell
/// it among the account's devices once it is signed in.
pub fn start(url: &str, device: &str) -> Result<Pending, PairError> {
    let server = url.trim().trim_end_matches('/').to_owned();
    let id = crate::remote::link::LinkIdentity::current().device_id;
    let socket_url = pair_url(&server, device, &id)?;
    let mut socket = open(&socket_url, dial::LIMIT)?;
    if let Some(tcp) = tcp(&socket) {
        let _ = tcp.set_read_timeout(Some(SILENCE));
    }
    match read(&mut socket)? {
        PairMessage::Pending { id, code, .. } => Ok(Pending {
            link: link(&server, &id),
            id,
            code,
            server,
            socket,
        }),
        _ => Err(PairError::BadResponse),
    }
}

fn open(url: &Url, limit: Duration) -> Result<Socket, PairError> {
    dial::open(&Default::default(), url.as_str(), limit).map_err(|e| match e {
        // Any answer but an upgrade is a server without pairing, except a
        // koan turning away a busy address and a proxy whose server is down.
        DialError::Failed(_, ref failed) => match &**failed {
            tungstenite::Error::Http(response) => match response.status().as_u16() {
                429 => PairError::TooMany,
                300..=399 | 502..=504 => PairError::Connect(e.to_string()),
                _ => PairError::Unsupported,
            },
            _ => PairError::Connect(e.to_string()),
        },
        e => PairError::Connect(e.to_string()),
    })
}

impl Pending {
    /// What stops `wait`, for whoever gives up on it.
    pub fn canceller(&self) -> Option<Cancel> {
        tcp(&self.socket)?.try_clone().ok().map(Cancel)
    }

    /// Block until the pairing is approved, declined or lapses. Approved, the
    /// key it brings is stored as an invite's is, and the app is signed in.
    pub fn wait(mut self) -> Result<(), PairError> {
        let outcome = read(&mut self.socket);
        let _ = self.socket.close(None);
        match outcome? {
            PairMessage::Approved { username, api_key } => {
                crate::helpers::adopt_api_key(&self.server, &username, &api_key)?;
                Ok(())
            }
            PairMessage::Declined => Err(PairError::Declined),
            PairMessage::Expired => Err(PairError::Expired),
            PairMessage::Pending { .. } => Err(PairError::BadResponse),
        }
    }
}

/// The next message, answering pings while it waits.
fn read(socket: &mut Socket) -> Result<PairMessage, PairError> {
    loop {
        match socket.read() {
            Ok(tungstenite::Message::Text(text)) => {
                if let Some(message) = message(&text)? {
                    return Ok(message);
                }
            }
            Ok(tungstenite::Message::Close(_)) => return Err(PairError::Closed),
            Ok(_) => {}
            Err(_) => return Err(PairError::Closed),
        }
    }
}

/// A message from the server; `None` for one of a type from a newer server,
/// which is passed over. A known type that does not read, or anything that is
/// not a message at all, is a bad response.
fn message(text: &str) -> Result<Option<PairMessage>, PairError> {
    if let Ok(message) = serde_json::from_str(text) {
        return Ok(Some(message));
    }
    let value = serde_json::from_str::<serde_json::Value>(text).ok();
    match value.as_ref().and_then(|v| v.get("type")?.as_str()) {
        Some("pending" | "approved" | "declined" | "expired") | None => Err(PairError::BadResponse),
        Some(_) => Ok(None),
    }
}

fn tcp(socket: &Socket) -> Option<&TcpStream> {
    match socket.get_ref() {
        MaybeTlsStream::Plain(s) => Some(s),
        MaybeTlsStream::Rustls(s) => Some(s.get_ref()),
        _ => None,
    }
}

fn pair_url(server: &str, device: &str, device_id: &str) -> Result<Url, PairError> {
    let bad = || PairError::BadUrl(server.to_owned());
    let mut url = Url::parse(&format!("{server}/rest/koanPair")).map_err(|_| bad())?;
    let scheme = match url.scheme() {
        "https" => "wss",
        "http" => "ws",
        _ => return Err(bad()),
    };
    url.set_scheme(scheme).map_err(|()| bad())?;
    url.query_pairs_mut()
        .append_pair("name", device)
        .append_pair("device", device_id);
    Ok(url)
}

/// A code as it is being typed or pasted, as the device shows it: capitals,
/// the letters Crockford reads as digits turned into them, anything outside the
/// alphabet dropped, and the dash after the fourth symbol once there is a fifth.
pub fn format_code(typed: &str) -> String {
    let mut code: String = typed
        .chars()
        .map(|c| match c.to_ascii_uppercase() {
            'I' | 'L' => '1',
            'O' => '0',
            c => c,
        })
        .filter(|c| c.is_ascii() && CODE_ALPHABET.contains(&(*c as u8)))
        .take(CODE_LEN)
        .collect();
    if code.len() > CODE_LEN / 2 {
        code.insert(CODE_LEN / 2, '-');
    }
    code
}

/// The link that approves pairing `id` on `server`.
pub fn link(server: &str, id: &str) -> String {
    let fragment = form_urlencoded::Serializer::new(String::new())
        .append_pair("s", server)
        .append_pair("p", id)
        .finish();
    format!("{PAIR_PAGE}#{fragment}")
}

/// A pairing link's server and pairing id. `None` for anything else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairLink {
    pub server: String,
    pub id: String,
}

impl PairLink {
    pub fn parse(link: &str) -> Option<Self> {
        let url = Url::parse(link.trim()).ok()?;
        let params = match (url.scheme(), url.host_str()) {
            ("https", Some("koan.rocks")) if url.path().trim_end_matches('/') == "/pair" => {
                url.fragment()?
            }
            // The same link through the app's own scheme, where the universal
            // link cannot reach the app: a simulator, an unsigned build.
            ("koan", Some("pair")) => url.fragment().or(url.query())?,
            _ => return None,
        };
        let (mut server, mut id) = (None, None);
        for (k, v) in form_urlencoded::parse(params.as_bytes()) {
            let v = Some(v.trim().to_owned()).filter(|v| !v.is_empty());
            match &*k {
                "s" => server = v,
                "p" => id = v,
                _ => {}
            }
        }
        let server = server?.trim_end_matches('/').to_owned();
        if !matches!(Url::parse(&server).ok()?.scheme(), "http" | "https") {
            return None;
        }
        Some(Self { server, id: id? })
    }
}

fn client() -> Result<std::sync::Arc<crate::remote::client::SubsonicClient>, PairError> {
    crate::helpers::subsonic_client(&Config::cached()).ok_or(PairError::NotSignedIn)
}

/// The device waiting on `pair` (an id or a code) on the signed-in server,
/// and where it asked from.
pub fn info(pair: &str) -> Result<crate::remote::client::KoanPair, PairError> {
    client()?.koan_pair_info(pair).map_err(refused)
}

/// Sign the device waiting on `pair` in as the signed-in account. Answers
/// with the device's name.
pub fn approve(pair: &str) -> Result<String, PairError> {
    client()?.koan_pair_approve(pair, false).map_err(refused)
}

/// Turn the device waiting on `pair` away.
pub fn decline(pair: &str) -> Result<String, PairError> {
    client()?.koan_pair_approve(pair, true).map_err(refused)
}

/// The server's refusals that the person can act on, as their own errors.
/// Anything else, such as too many codes tried, keeps the server's words.
fn refused(e: SubsonicError) -> PairError {
    match e {
        SubsonicError::Api { code: 70, .. } => PairError::NotWaiting,
        SubsonicError::Api { code: 50, .. } => PairError::NotAllowed,
        e => PairError::Remote(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_that_never_answers_is_given_up() {
        let (addr, _taken) = dial::tests::silent();
        let url = pair_url(&format!("http://{addr}"), "Phone", "abc").unwrap();
        let e = dial::tests::answered(move || open(&url, Duration::from_millis(400)).err());
        assert!(matches!(e, Some(PairError::Connect(_))), "{e:?}");
    }

    #[test]
    fn a_code_is_formatted_as_it_is_typed() {
        for (typed, shown) in [
            ("", ""),
            ("7tem", "7TEM"),
            ("7temx", "7TEM-X"),
            ("7temexh6", "7TEM-EXH6"),
            ("7TEM-EXH6", "7TEM-EXH6"),
            (" 7tem exh6 ", "7TEM-EXH6"),
            ("7TEM-", "7TEM"),
            ("ilou", "110"),
            ("7temexh6zz", "7TEM-EXH6"),
            ("7te!m€exh6", "7TEM-EXH6"),
        ] {
            assert_eq!(format_code(typed), shown, "{typed:?}");
        }
    }

    #[test]
    fn a_message_from_a_newer_server_is_passed_over() {
        assert_eq!(
            message(r#"{"type":"declined"}"#).unwrap(),
            Some(PairMessage::Declined)
        );
        assert_eq!(message(r#"{"type":"somethingNew","x":1}"#).unwrap(), None);
        assert!(matches!(
            message(r#"{"type":"approved","key":"renamed"}"#),
            Err(PairError::BadResponse)
        ));
        assert!(matches!(message("<html>"), Err(PairError::BadResponse)));
    }

    #[test]
    fn a_link_reads_back() {
        let made = link("https://music.example.com:8443/koan", "abc_-123");
        assert!(made.starts_with("https://koan.rocks/pair/#s=https%3A%2F%2Fmusic"));
        assert_eq!(
            PairLink::parse(&made),
            Some(PairLink {
                server: "https://music.example.com:8443/koan".into(),
                id: "abc_-123".into(),
            })
        );
        assert!(PairLink::parse("https://koan.rocks/pair#s=https%3A%2F%2Fa.example&p=x").is_some());
    }

    #[test]
    fn the_apps_own_scheme_carries_the_same_link() {
        let expected = Some(PairLink {
            server: "https://a.example".into(),
            id: "x".into(),
        });
        assert_eq!(
            PairLink::parse("koan://pair#s=https%3A%2F%2Fa.example&p=x"),
            expected
        );
        assert_eq!(
            PairLink::parse("koan://pair?s=https%3A%2F%2Fa.example&p=x"),
            expected
        );
        assert_eq!(
            PairLink::parse("koan://join?s=https%3A%2F%2Fa.example&p=x"),
            None
        );
    }

    #[test]
    fn other_links_are_not_pairings() {
        for link in [
            "https://koan.rocks/join/#s=https%3A%2F%2Fa.example&p=x",
            "https://evil.example/pair/#s=https%3A%2F%2Fa.example&p=x",
            "https://koan.rocks/pair/#s=javascript%3Aalert(1)&p=x",
            "https://koan.rocks/pair/#s=https%3A%2F%2Fa.example",
            "https://koan.rocks/pair/#p=x",
        ] {
            assert_eq!(PairLink::parse(link), None, "{link}");
        }
    }

    #[test]
    fn the_socket_address_follows_the_scheme() {
        let url = pair_url("https://music.example.com/koan", "Living room TV", "0192-a").unwrap();
        assert_eq!(
            url.as_str(),
            "wss://music.example.com/koan/rest/koanPair?name=Living+room+TV&device=0192-a"
        );
        let url = pair_url("http://10.0.0.2:4533", "tv", "0192-a").unwrap();
        assert_eq!(url.scheme(), "ws");
        assert!(pair_url("ftp://x", "tv", "0192-a").is_err());
    }

    #[test]
    fn info_carries_where_the_request_came_from() {
        let info: crate::remote::client::KoanPair =
            serde_json::from_str(r#"{"device":"Den TV","from":"192.168.1.20","local":true}"#)
                .unwrap();
        assert_eq!((info.from.as_str(), info.local), ("192.168.1.20", true));
        assert_eq!(info.device_id, None);
        let info: crate::remote::client::KoanPair =
            serde_json::from_str(r#"{"device":"Den TV","deviceId":"0192-den"}"#).unwrap();
        assert_eq!(info.device_id.as_deref(), Some("0192-den"));
    }

    #[test]
    fn messages_are_the_wire_format() {
        let pending: PairMessage = serde_json::from_str(
            r#"{"type":"pending","id":"i","code":"ABCD-EFGH","expiresIn":600}"#,
        )
        .unwrap();
        assert_eq!(
            pending,
            PairMessage::Pending {
                id: "i".into(),
                code: "ABCD-EFGH".into(),
                expires_in: 600
            }
        );
        let approved = PairMessage::Approved {
            username: "alice".into(),
            api_key: "k".into(),
        };
        assert_eq!(
            serde_json::to_string(&approved).unwrap(),
            r#"{"type":"approved","username":"alice","apiKey":"k"}"#
        );
        assert_eq!(
            serde_json::to_string(&PairMessage::Expired).unwrap(),
            r#"{"type":"expired"}"#
        );
    }
}
