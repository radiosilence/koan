//! Sharing this device's library: koan-server, on the engine's own player.
//!
//! While it runs, the account settings that administer a server (people,
//! invites, devices, pairing) administer this one, over loopback with the
//! server's host key, through the same Subsonic calls a remote server gets.
//!
//! Where invites send phones is `share.invite_to`, and the engine is the only
//! writer of it, of `server.url` (Funnel's address, or a custom one: this
//! device's one public address, which invites and share links are both
//! built on) and of `share.funnel` (the Funnel it published), so Settings
//! never saves an older copy over a change made here.

use std::sync::Arc;

use koan_core::config::{Config, InviteTo as Target};
use koan_core::db::pool::Pool;
use koan_core::remote::client::{Credential, SubsonicAuth, SubsonicClient};
use koan_server::graphql::{ApiServer, ApiServerOpts, Profile};
use parking_lot::RwLock;

use crate::offload;
use crate::{KoanEngine, KoanError};

/// Where the library is being served, while it is.
#[derive(Debug, Clone, PartialEq)]
pub struct Sharing {
    pub port: u16,
    /// Where a phone on this network reaches it, e.g.
    /// `http://192.168.1.20:4000`. `None` with no network to be reached on.
    pub lan_url: Option<String>,
}

/// Tailscale on this device, for Settings.
#[derive(Debug, Clone, PartialEq)]
pub struct TailscaleStatus {
    /// The device's name on the tailnet, `mac.tailnet.ts.net`.
    pub name: String,
    /// The tailnet lets this device use Funnel.
    pub funnel_allowed: bool,
}

/// Where invites send phones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InviteTo {
    /// The device's address on the local network.
    Network,
    /// Its Tailscale name, for phones with Tailscale, anywhere.
    Tailnet,
    /// Its NetBird name, for phones with NetBird, anywhere.
    Netbird,
    /// Its address on the internet through Tailscale Funnel, published
    /// whenever it serves.
    Funnel,
    /// A tunnel's address, typed in Settings.
    Custom,
}

impl From<Target> for InviteTo {
    fn from(t: Target) -> Self {
        match t {
            Target::Network => Self::Network,
            Target::Tailnet => Self::Tailnet,
            Target::Netbird => Self::Netbird,
            Target::Funnel => Self::Funnel,
            Target::Custom => Self::Custom,
        }
    }
}

impl From<InviteTo> for Target {
    fn from(t: InviteTo) -> Self {
        match t {
            InviteTo::Network => Self::Network,
            InviteTo::Tailnet => Self::Tailnet,
            InviteTo::Netbird => Self::Netbird,
            InviteTo::Funnel => Self::Funnel,
            InviteTo::Custom => Self::Custom,
        }
    }
}

/// Where invites go and the addresses Settings shows, as the engine works
/// them out, read together so the page never mixes two moments.
#[derive(Debug, Clone, PartialEq)]
pub struct ShareStatus {
    /// The choice made. `None` goes by what runs.
    pub choice: Option<InviteTo>,
    /// Where they go: the choice, or with none made the tailnet, else
    /// NetBird, else the network, by which of them runs.
    pub to: InviteTo,
    /// Tailscale on this device, while it is running and signed in.
    pub tailscale: Option<TailscaleStatus>,
    /// The device's name on its NetBird network, `mac.netbird.cloud`, while
    /// it is connected.
    pub netbird: Option<String>,
    /// Where invites send phones now. The addresses are `None` while not
    /// serving.
    pub current: Option<String>,
    /// Where they go with no custom address typed: the tailnet's, else
    /// NetBird's, else the network's.
    pub fallback: Option<String>,
    /// Where Funnel publishes the library, while it does.
    pub funnel: Option<String>,
}

fn funnel_error(e: koan_core::tailscale::FunnelError) -> KoanError {
    KoanError::Refused {
        message: e.to_string(),
    }
}

/// The running server's port and its client. Set once it has started and
/// cleared as it begins to stop, so a read never waits on a stop's drain.
struct Serving {
    port: u16,
    /// The server administered as its first admin, made once per run.
    client: Arc<SubsonicClient>,
    /// What the server said of itself when it started: the extensions
    /// Settings offers its sections by.
    profile: Option<koan_core::remote::profile::ServerProfile>,
}

static SERVING: RwLock<Option<Serving>> = RwLock::new(None);

fn serving_port() -> Option<u16> {
    SERVING.read().as_ref().map(|s| s.port)
}

fn sharing(port: u16) -> Sharing {
    Sharing {
        port,
        lan_url: koan_core::remote::devices::lan_address().map(|ip| format!("http://{ip}:{port}")),
    }
}

fn client(port: u16, key: &str) -> Arc<SubsonicClient> {
    Arc::new(SubsonicClient::from_auth(SubsonicAuth::with(
        &format!("http://127.0.0.1:{port}"),
        "",
        Credential::ApiKey(key.to_owned()),
    )))
}

/// The running server, administered as its first admin. `None` while not
/// sharing.
pub(crate) fn loopback_client() -> Option<Arc<SubsonicClient>> {
    Some(SERVING.read().as_ref()?.client.clone())
}

/// The running server's own profile, which stands in for a remote's while
/// sharing. Kept here, apart from `profile`'s, which belongs to the server
/// this device signs in to.
pub(crate) fn own_profile() -> Option<koan_core::remote::profile::ServerProfile> {
    SERVING.read().as_ref()?.profile.clone()
}

/// Signing in to a server is refused while this device serves its own
/// library: its account settings would administer one while it played the
/// other's.
pub(crate) fn refuse_while_sharing() -> Result<(), KoanError> {
    match SERVING.read().is_some() {
        true => Err(KoanError::Refused {
            message: "this device is sharing its library; stop sharing to sign in to a server"
                .into(),
        }),
        false => Ok(()),
    }
}

/// Tailscale and NetBird on this device, asked at once: each is a process
/// that can take a while to answer.
fn private_networks() -> (Option<koan_core::tailscale::Tailscale>, Option<String>) {
    std::thread::scope(|scope| {
        let netbird = scope.spawn(koan_core::netbird::status);
        let tailscale = koan_core::tailscale::status();
        (tailscale, netbird.join().ok().flatten())
    })
}

/// Where invites go: the choice made, whatever runs, or with none made by
/// what does.
fn towards(choice: Option<Target>, tailscale: bool, netbird: bool) -> Target {
    choice.unwrap_or(match (tailscale, netbird) {
        (true, _) => Target::Tailnet,
        (false, true) => Target::Netbird,
        (false, false) => Target::Network,
    })
}

/// Where invites go, and the addresses for `port` while serving.
fn status(port: Option<u16>) -> ShareStatus {
    let cfg = Config::cached();
    let (tailscale, netbird) = private_networks();
    let choice = cfg.share.invite_to.map(Into::into);
    let to = towards(cfg.share.invite_to, tailscale.is_some(), netbird.is_some());
    let Some(port) = port else {
        return ShareStatus {
            choice,
            to: to.into(),
            tailscale: tailscale.map(Into::into),
            netbird,
            current: None,
            fallback: None,
            funnel: None,
        };
    };
    let at = |name: &str| format!("http://{name}:{port}");
    let tailnet = tailscale.as_ref().map(|t| at(&t.name));
    let on_netbird = netbird.as_deref().map(at);
    let fallback = tailnet
        .clone()
        .or_else(|| on_netbird.clone())
        .or_else(|| sharing(port).lan_url);
    let funnel = (to == Target::Funnel)
        .then(|| {
            let t = tailscale.as_ref()?;
            koan_core::tailscale::funnel_port(port).map(|on| t.url_on(on))
        })
        .flatten();
    let current = match to {
        Target::Network => None,
        Target::Tailnet => tailnet,
        Target::Netbird => on_netbird,
        Target::Funnel => funnel.clone().or_else(|| fallback.clone()),
        Target::Custom => cfg.server_url().or_else(|| fallback.clone()),
    }
    .or_else(|| sharing(port).lan_url);
    ShareStatus {
        choice,
        to: to.into(),
        tailscale: tailscale.map(Into::into),
        netbird,
        current,
        fallback,
        funnel,
    }
}

impl From<koan_core::tailscale::Tailscale> for TailscaleStatus {
    fn from(t: koan_core::tailscale::Tailscale) -> Self {
        Self {
            name: t.name,
            funnel_allowed: t.funnel_allowed,
        }
    }
}

/// Whether this device is serving its library.
pub(crate) fn serving() -> bool {
    SERVING.read().is_some()
}

/// The address invites send phones to while sharing.
pub(crate) fn invite_base() -> Option<String> {
    status(Some(serving_port()?)).current
}

/// The host in `url`, `https://host:port/path` -> `host`.
fn host_of(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next()?,
        None => authority.rsplit_once(':').map_or(authority, |(h, _)| h),
    };
    (!host.is_empty()).then(|| host.to_owned())
}

/// Publish on Funnel for `port`, recorded as kōan's, and keep `server.url` on
/// its address, which share links and the server's own idea of where it is
/// reached are built on. The address moves with the machine's tailnet name
/// and Funnel's port.
fn publish(port: u16) -> Result<(), KoanError> {
    let ours = recorded()
        .filter(|&[_, p]| p == port)
        .map(|[funnel_port, _]| funnel_port);
    let (url, funnel_port) = koan_core::tailscale::funnel(port, ours).map_err(funnel_error)?;
    let cfg = Config::cached();
    if cfg.server.url.as_deref() != Some(&url) || cfg.share.funnel != Some([funnel_port, port]) {
        Config::persist(move |cfg| {
            cfg.server.url = Some(url);
            cfg.share.funnel = Some([funnel_port, port]);
        })
        .map_err(persist_error)?;
    }
    Ok(())
}

/// The Funnel kōan published, as Funnel's port and the local one. 0.69.0
/// recorded none and left its Funnel up at quit: where Funnel is the choice
/// and nothing is recorded, the one publishing the sharing port is taken as
/// that.
fn recorded() -> Option<[u16; 2]> {
    let cfg = Config::cached();
    cfg.share.funnel.or_else(|| {
        (cfg.share.invite_to == Some(Target::Funnel))
            .then(|| koan_core::tailscale::funnel_port(cfg.share.port))
            .flatten()
            .map(|funnel_port| [funnel_port, cfg.share.port])
    })
}

/// Take down the Funnel kōan published, if there is one, and forget it.
fn take_down() -> Result<(), KoanError> {
    let Some([funnel_port, port]) = recorded() else {
        return Ok(());
    };
    koan_core::tailscale::funnel_off(funnel_port, port).map_err(funnel_error)?;
    Config::persist(|cfg| cfg.share.funnel = None).map_err(persist_error)
}

/// `take_down` where a failure is only worth a line in the log: it is tried
/// again at the next start or stop.
fn take_down_quietly() {
    if let Err(e) = take_down() {
        log::warn!("share: Funnel not taken down: {e}");
    }
}

fn persist_error(e: koan_core::config::ConfigError) -> KoanError {
    KoanError::BadArgument {
        message: e.to_string(),
    }
}

/// Give `username` `password` in this library, as its host, and end its
/// devices' links, as the server does for a password it changes.
pub(crate) fn reset_password(
    conn: &rusqlite::Connection,
    username: &str,
    password: &str,
) -> Result<(), KoanError> {
    koan_core::invite::set_password(conn, username, Some(password)).map_err(|e| {
        KoanError::BadArgument {
            message: e.to_string(),
        }
    })?;
    koan_server::clients::registry().disconnect(username);
    Ok(())
}

/// The account the library is shared under: its first admin.
fn admin(conn: &rusqlite::Connection) -> Result<Option<String>, KoanError> {
    use koan_core::db::queries::auth;
    let Some(id) = auth::first_admin(conn).map_err(crate::db_err)? else {
        return Ok(None);
    };
    Ok(auth::get_user_by_id(conn, id)
        .map_err(crate::db_err)?
        .map(|u| u.username))
}

/// Whether `username` is the account this device shares its library under,
/// while it shares: a password change for it goes through `reset_password`,
/// since the server would take the host key's caller for the account itself.
pub(crate) fn is_shared_admin(conn: &rusqlite::Connection, username: &str) -> bool {
    SERVING.read().is_some() && admin(conn).ok().flatten().as_deref() == Some(username)
}

/// The names a shared library answers to that move while it is served:
/// this device's Tailscale and NetBird names while those run, and the host of
/// the address invites send phones to (Funnel's or a tunnel's). Blocking: it
/// asks their CLIs.
fn moving_names() -> Vec<String> {
    let (tailscale, netbird) = private_networks();
    let mut names: Vec<String> = tailscale
        .map(|t| t.name)
        .into_iter()
        .chain(netbird)
        .collect();
    names.extend(Config::cached().server_url().as_deref().and_then(host_of));
    names
}

impl KoanEngine {
    /// Serve the library on every interface, on `port` (0 for any free one).
    /// `names` are what else the server answers to as a host, such as this
    /// Mac's Bonjour name. A server already running is stopped first, so a
    /// start that fails, on a port taken, leaves nothing serving.
    pub async fn start_server(
        self: Arc<Self>,
        port: u16,
        names: Vec<String>,
    ) -> Result<Sharing, KoanError> {
        offload::offload(move || {
            if koan_core::helpers::remote_credential(&Config::cached()).is_some() {
                return Err(KoanError::Refused {
                    message:
                        "this device is signed in to a server; sign out to share its own library"
                            .into(),
                });
            }
            // Held throughout, so a start and a stop never interleave.
            let mut server = self.server.lock();
            SERVING.write().take();
            if let Some(running) = server.take() {
                running.stop();
            }
            // Down before the start, which may fail and leave the port to
            // another process; put back below once this server holds it. One
            // left by a crash, or a choice made since, goes with it.
            take_down_quietly();
            let started = ApiServer::start(ApiServerOpts {
                state: self.state.clone(),
                cmd_tx: self.tx.clone(),
                pool: Arc::new(Pool::new(koan_core::config::db_path())),
                port: Some(port),
                bind: Some(std::net::Ipv4Addr::UNSPECIFIED.into()),
                subsonic_port: None,
                playground: false,
                viz: Some(self.viz.clone()),
                profile: Profile::Embedded,
                hosts: names,
                session: Some(self.session),
            })
            .map_err(|message| {
                // The server that ran is down: the device list says so.
                koan_core::remote::devices::touch();
                KoanError::Refused { message }
            })?;
            // Phones on the tailnet or a NetBird network reach this device by
            // its name there, and a tunnel's or Funnel's by its address. Both
            // move while the server runs: Tailscale comes up or goes down,
            // Funnel is published on another port. Asked again when a request
            // names a host the server does not know.
            started.follow_hosts(moving_names);
            let port = started.addr().port();
            let key = started
                .host_key()
                .expect("an embedded server has a host key");
            let client = client(port, key);
            *SERVING.write() = Some(Serving {
                port,
                profile: client.profile().ok(),
                client,
            });
            *server = Some(started);
            // Settings offers its sections by the connection slice, which is
            // published again when this moves.
            koan_core::remote::devices::touch();
            // A Funnel does not survive Tailscale restarting, and the port
            // may have moved: published again wherever it was chosen.
            if Config::cached().share.invite_to == Some(Target::Funnel)
                && let Err(e) = publish(port)
            {
                log::warn!("share: Funnel not published: {e}");
            }
            Ok(sharing(port))
        })
        .await
    }

    /// Stop serving, closing every open connection. Nothing if no server
    /// runs. Can take as long as the server's drain; nothing waits on it at
    /// quit, when the process closing does the same.
    pub async fn stop_server(self: Arc<Self>) {
        offload::offload(move || {
            let mut server = self.server.lock();
            SERVING.write().take();
            koan_core::remote::devices::touch();
            // Taken down with the server, which it would otherwise answer for
            // with errors, and put back on the next start.
            take_down_quietly();
            if let Some(running) = server.take() {
                running.stop();
            }
        })
        .await
    }

    /// Where the library is served, while it is, with the network address
    /// worked out afresh: it moves when the Mac changes network.
    pub async fn server_sharing(self: Arc<Self>) -> Option<Sharing> {
        offload::offload(move || Some(sharing(serving_port()?))).await
    }

    /// Where invites go, Tailscale, NetBird, and the addresses Settings shows.
    pub async fn share_status(self: Arc<Self>) -> ShareStatus {
        offload::offload(move || status(serving_port())).await
    }

    /// Whether Tailscale is installed on this machine, running or not: what
    /// the setup's checklist tells apart from it not running.
    pub async fn tailscale_installed(self: Arc<Self>) -> bool {
        offload::offload(koan_core::tailscale::installed).await
    }

    /// Start taking down the Funnel kōan published, as the app quits: the
    /// server is not stopped then, so nothing else would. Returns at once;
    /// the next start publishes it again where it is wanted.
    pub fn release_funnel(&self) {
        // Only while sharing: otherwise what is on that port now may not be
        // kōan's, and the next start checks before taking anything down.
        if SERVING.read().is_some()
            && let Some([funnel_port, _]) = Config::cached().share.funnel
        {
            koan_core::tailscale::funnel_off_detached(funnel_port);
        }
    }

    /// Where invites send phones (`share.invite_to`); `None` goes by what
    /// runs. `Funnel` publishes the library on the internet through
    /// Tailscale Funnel, now and whenever it is served; any other choice
    /// stops publishing. `Custom` sends them to
    /// `address` (`server.url`), kept as it was when `None`; any other choice
    /// clears it, since the server tells phones it is the address it is known
    /// by.
    pub async fn set_invite_to(
        self: Arc<Self>,
        to: Option<InviteTo>,
        address: Option<String>,
    ) -> Result<(), KoanError> {
        offload::offload(move || {
            let address = address
                .map(|a| a.trim().trim_end_matches('/').to_owned())
                .map(|a| {
                    match a.is_empty() || a.starts_with("https://") || a.starts_with("http://") {
                        true => Ok(a),
                        false => Err(KoanError::BadArgument {
                            message: "an address starts with https:// or http://".into(),
                        }),
                    }
                })
                .transpose()?;
            let was_funnel = Config::cached().share.invite_to == Some(Target::Funnel);
            if to == Some(InviteTo::Funnel) {
                let port = serving_port().ok_or_else(|| KoanError::Refused {
                    message: "start sharing first".into(),
                })?;
                publish(port)?;
            } else if was_funnel {
                // A failure is the library left on the internet, so it is said.
                take_down()?;
            } else {
                take_down_quietly();
            }
            Config::persist(move |cfg| {
                cfg.share.invite_to = to.map(Into::into);
                match (to, address) {
                    (Some(InviteTo::Custom), Some(a)) => {
                        cfg.server.url = (!a.is_empty()).then_some(a)
                    }
                    // Funnel's address is not a custom one to keep.
                    (Some(InviteTo::Custom), None) if was_funnel => cfg.server.url = None,
                    // Funnel's was written by `publish`; a custom one kept.
                    (Some(InviteTo::Custom | InviteTo::Funnel), None) => {}
                    _ => cfg.server.url = None,
                }
            })
            .map_err(persist_error)
        })
        .await
    }

    /// Give the account the library is shared under a new password. This
    /// device is the server's host, so the old one is not asked for. Signs
    /// the account's other devices out.
    pub async fn reset_server_admin_password(
        self: Arc<Self>,
        password: String,
    ) -> Result<(), KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            let username = admin(&db.conn)?.ok_or_else(|| KoanError::NotFound {
                message: "this library has no account yet".into(),
            })?;
            reset_password(&db.conn, &username, &password)
        })
        .await
    }

    /// The account the library is shared under, its first admin: the one
    /// this device administers the server as. `None` until one is made, and
    /// sharing starts only once there is one, since nobody could sign in.
    pub async fn server_admin(self: Arc<Self>) -> Result<Option<String>, KoanError> {
        offload::offload(move || admin(&self.db()?.conn)).await
    }

    /// Make the first account, an admin, in this library's database: the one
    /// sharing begins with, and the one this device administers it as.
    /// Refused once any account exists, with the server's own rules for names
    /// and passwords.
    pub async fn create_first_server_account(
        self: Arc<Self>,
        username: String,
        password: String,
    ) -> Result<(), KoanError> {
        offload::offload(move || {
            let db = self.db()?;
            koan_core::invite::create_first_admin(&db.conn, &username, &password)
                .map(|_| ())
                .map_err(|e| KoanError::BadArgument {
                    message: e.to_string(),
                })
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::{Target, host_of, towards};

    #[test]
    fn invites_go_by_what_runs_until_a_choice_is_made() {
        assert_eq!(towards(None, false, true), Target::Netbird);
        assert_eq!(towards(None, true, true), Target::Tailnet);
        assert_eq!(towards(None, true, false), Target::Tailnet);
        assert_eq!(towards(None, false, false), Target::Network);
        for choice in [
            Target::Network,
            Target::Tailnet,
            Target::Netbird,
            Target::Funnel,
            Target::Custom,
        ] {
            assert_eq!(towards(Some(choice), false, true), choice);
            assert_eq!(towards(Some(choice), true, false), choice);
        }
    }

    #[test]
    fn a_custom_address_names_its_host() {
        assert_eq!(
            host_of("https://mac.example.ts.net").as_deref(),
            Some("mac.example.ts.net")
        );
        assert_eq!(
            host_of("https://music.example.com:8443/koan?x=1").as_deref(),
            Some("music.example.com")
        );
        assert_eq!(
            host_of("https://user:secret@music.example.com/").as_deref(),
            Some("music.example.com")
        );
        assert_eq!(host_of("http://[fd7a::1]:4000").as_deref(), Some("fd7a::1"));
        assert_eq!(host_of("music.example.com"), None);
        assert_eq!(host_of("https://"), None);
    }
}
