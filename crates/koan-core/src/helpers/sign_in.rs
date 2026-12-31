//! Signing in to the remote server, the credentials kept for it, and the client built from them.

use std::sync::Arc;

use crate::config::Config;
use crate::remote::client::{Credential, SubsonicAuth, SubsonicClient, SubsonicError};

/// What signs in to the remote server, from `config.local.toml` or a
/// `KOAN_REMOTE__*` variable layered over it: the API key when there is one,
/// else the password.
pub fn remote_credential(cfg: &Config) -> Option<Credential> {
    if !cfg.remote.api_key.is_empty() {
        return Some(Credential::ApiKey(cfg.remote.api_key.clone()));
    }
    (!cfg.remote.password.is_empty()).then(|| Credential::Password(cfg.remote.password.clone()))
}

/// Why signing in to a remote server failed.
#[derive(Debug, thiserror::Error)]
pub enum SignInError {
    #[error("the server did not accept those credentials: {0}")]
    Rejected(crate::remote::client::SubsonicError),
    /// Nothing answered at the address: the request never reached a server,
    /// so it says nothing of the credentials. `address` is the server's
    /// origin, without the query that carries them.
    #[error("could not reach {address}: {cause}")]
    Unreachable { address: String, cause: String },
    /// Subsonic's error 41: the server cannot check the token a client signs
    /// with over plain HTTP against the account's password, and wants an app
    /// password or an API key instead.
    #[error(
        "this server needs an app password or API key: make one in the server's web UI and sign in with it"
    )]
    NeedsKey,
    /// koan's error 45: the account has two-step sign-in, and the sign-in
    /// wants a code from its authenticator app or a recovery code. `message`
    /// is the server's, which says when a code given was wrong.
    #[error("{message}")]
    NeedsSecondFactor { message: String },
    #[error("could not write the configuration: {0}")]
    Config(#[from] crate::config::ConfigError),
}

/// Forget the server: its credentials, its library (`forget_server`), the
/// shares and proof this device held for being signed in to it, and offline
/// mode, which is from that server. A signed-out device holds nothing from a
/// server; tracks from local files stay. A sync from it stops where it is.
/// The link and the network advert follow, and the API key it was given by
/// signing in is revoked in the background (`give_up_key`).
pub fn sign_out() -> Result<(), crate::config::ConfigError> {
    sign_out_then().map(|forget| forget())
}

/// `sign_out`, returning once the device is signed out and the front end has
/// let go of the server's queue, with the forgetting of its library left to
/// the closure returned, for a caller that shows the change before that work
/// is done. The forgetting waits for a sync still finishing its page, and
/// deleting a large library takes seconds. Until the closure has run, the old
/// rows are still there and a sign-in waits for it.
pub fn sign_out_then() -> Result<impl FnOnce() + Send + 'static, crate::config::ConfigError> {
    let cfg = Config::load()?;
    retire_push(&cfg);
    crate::remote::devices::forget_shares();
    let left = crate::remote::sync::left_now();
    if !cfg.remote.url.is_empty() {
        crate::remote::sync::cancel(&cfg.remote.url, &cfg.remote.username);
    }
    Config::persist(|cfg| {
        cfg.remote.enabled = false;
        cfg.remote.password = String::new();
        cfg.remote.api_key = String::new();
        cfg.remote.issued_key = String::new();
        cfg.remote.device_key = String::new();
        cfg.remote.forget_owed = true;
    })
    .inspect_err(|_| crate::remote::sync::restore_left(left))?;
    give_up_key(&cfg, true);
    let forgetting = Forgetting::start();
    crate::playlists::forget_unsent_order();
    let hook = ON_LEAVE.read().clone();
    if let Some(hook) = hook {
        hook();
    }
    crate::remote::proof::forget();
    crate::remote::offline::set_manual(false);
    crate::remote::link::relink();
    crate::remote::nearby::readvertise();
    // The apps' banner reads the credentials, which no link event announces.
    crate::remote::devices::touch();
    Ok(move || forget_owed(forgetting, &cfg))
}

/// A forget a sign-out owes and did not finish, as the last run left it:
/// the closure that finishes it, for the front end to run off its main
/// thread, or `None` when nothing is owed. Until it has run, a sign-in and
/// the writes `wait_for_forget` guards wait for it.
pub fn resume_forget() -> Option<impl FnOnce() + Send + 'static> {
    let cfg = Config::load().ok()?;
    if !cfg.remote.forget_owed {
        return None;
    }
    let forgetting = Forgetting::start();
    log::info!("finishing the forgetting of a server signed out of");
    Some(move || forget_owed(forgetting, &cfg))
}

/// Forget the library of the server signed out of, then clear the marker
/// that says it is owed; a forget that fails stays owed for the next launch.
fn forget_owed(forgetting: Forgetting, cfg: &Config) {
    let _syncs = crate::helpers::hold_syncs();
    let forgotten = crate::db::pool::shared()
        .get()
        .and_then(|db| crate::helpers::forget_server(&db, cfg));
    match forgotten {
        Ok(_) => {
            if let Err(e) = Config::persist(|c| c.remote.forget_owed = false) {
                log::warn!("could not record the server's library as forgotten: {e}");
            }
        }
        Err(e) => log::warn!("could not forget the server's library: {e}"),
    }
    drop(forgetting);
}

/// Libraries signed out of and not yet forgotten.
static FORGETTING: parking_lot::Mutex<usize> = parking_lot::Mutex::new(0);
static FORGOTTEN: parking_lot::Condvar = parking_lot::Condvar::new();

/// One library waiting to be forgotten; dropped once it is, or once its
/// closure is dropped unrun.
struct Forgetting;

impl Forgetting {
    fn start() -> Self {
        *FORGETTING.lock() += 1;
        Self
    }
}

impl Drop for Forgetting {
    fn drop(&mut self) {
        *FORGETTING.lock() -= 1;
        FORGOTTEN.notify_all();
    }
}

/// Wait until no library signed out of is still being forgotten. The
/// forgetting deletes the account's hearts, plays, playlists and saved
/// queue wholesale, so a person's write of those made in the seconds it
/// takes calls this first and lands after it, rather than being wiped by
/// it. Never call it from a sync: the forgetting waits for syncs to stop.
pub fn wait_for_forget() {
    wait_for_forgetting();
}

/// Whether a library signed out of is still being forgotten, for a reader
/// of what the forgetting deletes that should not wait for it.
pub fn forget_pending() -> bool {
    *FORGETTING.lock() > 0
}

fn wait_for_forgetting() {
    let mut pending = FORGETTING.lock();
    while *pending > 0 {
        FORGOTTEN.wait(&mut pending);
    }
}

/// What a front end that owns a player does when this device leaves a server:
/// let go of the queue and transfers that were that server's.
type OnLeave = Arc<dyn Fn() + Send + Sync>;
static ON_LEAVE: parking_lot::RwLock<Option<OnLeave>> = parking_lot::RwLock::new(None);

/// Run `hook` each time this device leaves a server, by signing out or by
/// signing in as another account: once the change is kept and before the
/// server's library is forgotten, which on a large library takes seconds the
/// queue should not be on screen for. Set by the front end that owns the
/// player; `None` removes it. It runs on the signing-out or signing-in path,
/// and on signing in with every sync held off, so it must not block for long.
pub fn on_leaving_server(hook: Option<OnLeave>) {
    *ON_LEAVE.write() = hook;
}

/// Stop the syncs of the account `old` is signed in to, write `change`, then
/// forget that server's library. Forgotten only once the change is kept, so
/// a write that fails leaves the server and its library as they were; the
/// syncs are held off throughout, so none writes under the forgetting.
/// `joining` is the account signed in to instead, whose syncs may run again
/// from before the write: the write is what wakes the automatic one. Which
/// accounts are left goes back as it was if the write fails.
fn leave(
    old: &Config,
    joining: Option<(&str, &str)>,
    change: impl FnOnce(&mut Config),
) -> Result<(), crate::config::ConfigError> {
    let left = crate::remote::sync::left_now();
    if !old.remote.url.is_empty() {
        crate::remote::sync::cancel(&old.remote.url, &old.remote.username);
    }
    if let Some((url, username)) = joining {
        crate::remote::sync::resume(url, username);
    }
    let _syncs = crate::helpers::hold_syncs();
    Config::persist(change).inspect_err(|_| crate::remote::sync::restore_left(left))?;
    // An order not yet sent names the playlists about to be forgotten: sent
    // to the next account, it would overwrite that account's order.
    crate::playlists::forget_unsent_order();
    let hook = ON_LEAVE.read().clone();
    if let Some(hook) = hook {
        hook();
    }
    let forgotten = crate::db::pool::shared()
        .get()
        .and_then(|db| crate::helpers::forget_server(&db, old));
    if let Err(e) = forgotten {
        log::warn!("could not forget the server's library: {e}");
    }
    Ok(())
}

/// Retire the push relay's handles for the server `cfg` is signed in to, so
/// it holds none that still reach this device once the account is gone. The
/// device registers afresh for whichever server it is signed in to next.
fn retire_push(cfg: &Config) {
    let Some(server) = crate::remote::link::library_fingerprint(cfg) else {
        return;
    };
    let _ = std::thread::Builder::new()
        .name("koan-push-revoke".into())
        .spawn(move || {
            crate::remote::relay::revoke(&server);
            crate::remote::link::forget_handles();
        });
}

/// Revokes under way: see `give_up_key`.
static GIVING_UP: parking_lot::Mutex<Vec<std::thread::JoinHandle<()>>> =
    parking_lot::Mutex::new(Vec::new());

/// Revoke the API key this device was given for the account `left` signs in
/// to, which it has just left, and if it is `leaving` for good, have the server
/// forget the device there. Either left standing would keep the device that
/// account's own, which could then not have it shared with it.
///
/// On a thread of its own, and tried once: leaving does not wait for a server
/// out of reach, whose key then stands until it is revoked by hand. Never a key
/// a person put in the files or the environment (`RemoteConfig::issued_key`).
fn give_up_key(left: &Config, leaving: bool) {
    let key = &left.remote.api_key;
    if key.is_empty() || *key != left.remote.issued_key {
        return;
    }
    // Still what this device signs in with: it is in the environment too.
    if !Config::load().is_ok_and(|now| now.remote.api_key != *key) {
        return;
    }
    let credential = Credential::ApiKey(key.clone());
    let auth = SubsonicAuth::with(&left.remote.url, &left.remote.username, credential);
    let this = leaving.then(|| crate::remote::link::LinkIdentity::current().device_id);
    let revoking = std::thread::Builder::new()
        .name("koan-key-revoke".into())
        .spawn(move || {
            if let Err(e) = SubsonicClient::from_auth(auth).koan_revoke_own_key(this.as_deref()) {
                log::warn!("could not revoke the API key of the account left: {e}");
            }
        });
    if let Ok(revoking) = revoking {
        let mut all = GIVING_UP.lock();
        all.retain(|r| !r.is_finished());
        all.push(revoking);
    }
}

/// Wait for the keys being revoked for accounts just left, some seconds at
/// most: for a command that ends once it has signed in.
pub fn wait_for_keys_given_up() {
    let all = std::mem::take(&mut *GIVING_UP.lock());
    for revoking in all {
        let _ = revoking.join();
    }
}

/// Sign in to a Subsonic server with a password and remember it.
///
/// A koan server that offers `profile::SIGN_IN` is sent the password once and
/// answers with an API key for this device, which is what is kept, as joining
/// with an invite keeps one: the password never goes over the wire again, and
/// the key can be revoked on its own. An app password or the shared secret is
/// refused that trade, and is kept as typed. Any other server keeps the password in
/// `config.local.toml`, gitignored and written `0600`; Subsonic signs every
/// request with it or a salted MD5 of it, so what is kept is
/// password-equivalent wherever it is kept.
///
/// The credentials are checked against the server before anything is written; a
/// stored password that does not work is worse than none.
///
/// Shared by the CLI and the app so the two cannot disagree about where
/// credentials live.
pub fn set_remote_credentials(
    url: &str,
    username: &str,
    password: &str,
    code: Option<&str>,
) -> Result<(), SignInError> {
    use crate::remote::client::{koan_sign_in, offers_unsigned};
    let url = url.trim_end_matches('/');
    // Asked first, without credentials: the password goes as `p=enc:` only to
    // a server that will trade it for a key.
    if offers_unsigned(url, crate::remote::profile::SIGN_IN).unwrap_or(false) {
        let this = crate::remote::link::LinkIdentity::current();
        match koan_sign_in(url, username, password, code, &this.name, &this.device_id) {
            Ok(joined) => return adopt_api_key(url, &joined.username, &joined.api_key),
            // Error 50: what was typed is a credential of its own, an app
            // password or the shared secret, which the server will not trade
            // for a key. It is kept as a password is anywhere else.
            Err(SubsonicError::Api { code: 50, .. }) => {}
            Err(e) => return Err(rejected(e)),
        }
    }
    SubsonicClient::new(url, username, password)
        .ping()
        .map_err(rejected)?;

    remember_remote(
        url,
        username,
        Credential::Password(password.to_string()),
        false,
    )
}

/// Sign in with an API key made elsewhere — the server's web UI, or another
/// device — for a device where typing a password is the harder thing. Checked
/// against the server before anything is written, as a password is.
pub fn set_remote_api_key(url: &str, username: &str, api_key: &str) -> Result<(), SignInError> {
    let url = url.trim_end_matches('/');
    let credential = Credential::ApiKey(api_key.to_string());
    SubsonicClient::from_auth(SubsonicAuth::with(url, username, credential.clone())).ping()?;
    remember_remote(url, username, credential, false)
}

/// Change the signed-in account's password on its koan server, keeping this
/// device signed in. The change revokes every key the account had, so the
/// server answers with a new one for this device, which is kept as a sign-in's
/// is.
pub fn change_own_password(current: &str, password: &str) -> Result<(), SignInError> {
    let cfg = Config::load()?;
    let client = subsonic_client(&cfg).ok_or(SignInError::Rejected(SubsonicError::BadResponse))?;
    let device = crate::remote::link::LinkIdentity::current().name;
    let joined = client.koan_change_own_password(current, password, &device)?;
    adopt_api_key(&cfg.remote.url, &joined.username, &joined.api_key)
}

/// A server's refusal, with errors 41 and 45 told apart: see
/// `SignInError::NeedsKey` and `SignInError::NeedsSecondFactor`.
fn rejected(e: SubsonicError) -> SignInError {
    match e {
        SubsonicError::Api { code: 41, .. } => SignInError::NeedsKey,
        SubsonicError::Api { code: 45, message } => SignInError::NeedsSecondFactor { message },
        e => e.into(),
    }
}

impl From<SubsonicError> for SignInError {
    /// A request that got no answer (refused, timed out, no route, a name
    /// that does not resolve) is the server out of reach; anything the
    /// server answered is its refusal.
    fn from(e: SubsonicError) -> Self {
        match e {
            SubsonicError::Http(ref http) if http.status().is_none() && !http.is_decode() => {
                let address = http
                    .url()
                    .map(|u| u.origin().ascii_serialization())
                    .unwrap_or_else(|| "the server".into());
                let mut cause: &dyn std::error::Error = http;
                while let Some(inner) = cause.source() {
                    cause = inner;
                }
                let cause = if http.is_timeout() {
                    "it did not answer in time".to_owned()
                } else {
                    cause.to_string()
                };
                SignInError::Unreachable { address, cause }
            }
            e => SignInError::Rejected(e),
        }
    }
}

/// Join a server with an invite. A token is traded for an API key named after
/// this device; an address with the account in it carries the password, which
/// signs in as `set_remote_credentials` does.
pub fn join_with_invite(invite: &crate::invite::Invite) -> Result<(), SignInError> {
    let url = invite.server.trim_end_matches('/');
    match (&invite.token, &invite.password) {
        (Some(token), _) => {
            let device = crate::remote::link::LinkIdentity::current().name;
            let joined = crate::remote::client::redeem_invite(url, token, &device)?;
            adopt_api_key(url, &joined.username, &joined.api_key)
        }
        (None, Some(password)) => set_remote_credentials(url, &invite.username, password, None),
        (None, None) => Err(SignInError::Rejected(SubsonicError::BadResponse)),
    }
}

/// Sign in with an API key the server just made for this device: by an
/// invite, or by pairing. The key this device was given on the same account is
/// revoked, since left valid it would sit in the key list unused; so is the new
/// one if it cannot be stored. A key a person set is left
/// (`RemoteConfig::issued_key`), though the server revokes one bound to this
/// device once the new key links (`set_device_key`).
pub(crate) fn adopt_api_key(url: &str, username: &str, api_key: &str) -> Result<(), SignInError> {
    let url = url.trim_end_matches('/');
    let replaced = Config::load()
        .ok()
        .filter(|c| same_account(&c.remote, url, username))
        .filter(|c| c.remote.api_key == c.remote.issued_key)
        .map(|c| c.remote.api_key)
        .filter(|k| !k.is_empty() && k != api_key);
    // Revoked best-effort: a key signs in to give itself up.
    let revoke = |key: &str| {
        let credential = Credential::ApiKey(key.to_string());
        let client = SubsonicClient::from_auth(SubsonicAuth::with(url, username, credential));
        if let Err(e) = client.koan_revoke_own_key(None) {
            log::warn!("could not revoke an unused API key: {e}");
        }
    };
    let credential = Credential::ApiKey(api_key.to_string());
    if let Err(e) = remember_remote(url, username, credential, true) {
        revoke(api_key);
        return Err(e);
    }
    if let Some(old) = replaced {
        revoke(&old);
    }
    Ok(())
}

/// Store a credential already checked against the server, replacing whichever
/// kind was there. `issued` is a key the server made for this device as it
/// signed in.
///
/// Signing in as another account, or to another server, signs out of the
/// last one first: its library is forgotten (`leave`) and the key it gave this
/// device revoked, so the device starts from the new server's library alone.
/// Signing in again as the same account keeps what is there.
fn remember_remote(
    url: &str,
    username: &str,
    credential: Credential,
    issued: bool,
) -> Result<(), SignInError> {
    // A library still being forgotten would be forgotten under the sign-in.
    wait_for_forgetting();
    let before = Config::load()?;
    let keep = |cfg: &mut Config| {
        cfg.remote.enabled = true;
        cfg.remote.forget_owed = false;
        cfg.remote.server_url = String::new();
        cfg.remote.url = url.to_string();
        cfg.remote.username = username.to_string();
        (cfg.remote.password, cfg.remote.api_key) = match &credential {
            Credential::Password(p) => (p.clone(), String::new()),
            Credential::ApiKey(k) => (String::new(), k.clone()),
        };
        cfg.remote.issued_key = if issued {
            cfg.remote.api_key.clone()
        } else {
            String::new()
        };
        // A new keypair with each sign-in, registered against the new API
        // key; a password has no key row to register it on.
        cfg.remote.device_key = match &credential {
            Credential::ApiKey(_) => crate::remote::proof::new_device_key().unwrap_or_default(),
            Credential::Password(_) => String::new(),
        };
    };
    // A forget owed and not resumed in this run (a front end that never
    // calls `resume_forget`) is finished by the sign-in, whichever account.
    if same_account(&before.remote, url, username) && !before.remote.forget_owed {
        // Signed out of earlier: its syncs may run again, from before the
        // write that wakes the automatic one, unless the write fails.
        let left = crate::remote::sync::left_now();
        crate::remote::sync::resume(url, username);
        Config::persist(keep).inspect_err(|_| crate::remote::sync::restore_left(left))?;
    } else {
        retire_push(&before);
        leave(&before, Some((url, username)), keep)?;
        // The same username at another address may be the same account at
        // another address of its server. Nothing here says so for certain: a
        // server need not publish an address, and asking with either key would
        // show it to a server that may not be its own. Forgotten there, the
        // device would lose its record and an Apple TV its pairing, so it is
        // not said to be leaving. The cost is on moving to a different server
        // under the same name: the last one keeps the device as that account's,
        // unable to be shared with it, for up to thirty days.
        let same_name = before.remote.username.eq_ignore_ascii_case(username);
        give_up_key(&before, !same_name);
    }
    // Whatever account was here before, its devices are not this one's, and
    // the link it had open closes, to open again as this one.
    crate::remote::proof::forget();
    // The server at this address may not be the one probed last.
    crate::remote::profile::forget();
    crate::remote::link::relink();
    // This device's announcement names the server it is signed in to.
    crate::remote::nearby::readvertise();
    Ok(())
}

/// Whether signing in as `username` at `url` is the account already kept,
/// whose waiting plays and hearts are still its own. Usernames are compared
/// as servers do, without case: a server may answer with another spelling of
/// the one typed.
fn same_account(kept: &crate::config::RemoteConfig, url: &str, username: &str) -> bool {
    kept.url.trim_end_matches('/') == url.trim_end_matches('/')
        && kept.username.eq_ignore_ascii_case(username)
}

/// Shared secret for koan's own Subsonic API.
///
/// Deliberately not the same secret as `remote_credential` — see `SubsonicConfig`.
pub fn get_subsonic_password(cfg: &Config) -> Option<String> {
    (!cfg.subsonic.password.is_empty()).then(|| cfg.subsonic.password.clone())
}

/// Upstream Subsonic credentials from the merged config, returning `None` if
/// remote is disabled or has no URL configured.
///
/// Prefer this over `subsonic_client` when only a signed URL is needed:
/// building a client constructs blocking `reqwest` clients, which panics from
/// inside a tokio runtime.
pub fn subsonic_auth(cfg: &Config) -> Option<SubsonicAuth> {
    if !cfg.remote.enabled || cfg.remote.url.is_empty() {
        return None;
    }
    Some(SubsonicAuth::with(
        &cfg.remote.url,
        &cfg.remote.username,
        remote_credential(cfg)?,
    ))
}

/// One `SubsonicClient` per set of credentials, shared process-wide.
///
/// Constructing one builds two blocking `reqwest` clients, each carrying its
/// own runtime on its own thread, and each starting with a cold connection
/// pool — so a client per call means a fresh TLS handshake for every cover art
/// request.
///
/// Keyed on the credentials, so logging in as someone else replaces the client
/// rather than serving the old one. Never call from async code: building the
/// inner clients panics inside a tokio runtime.
pub fn subsonic_client(cfg: &Config) -> Option<Arc<SubsonicClient>> {
    let auth = subsonic_auth(cfg)?;

    let mut slot = SUBSONIC_CLIENT.lock();
    if let Some((cached, client)) = slot.as_ref()
        && *cached == auth
    {
        return Some(client.clone());
    }

    let client = Arc::new(SubsonicClient::from_auth(auth.clone()));
    *slot = Some((auth, client.clone()));
    Some(client)
}

/// Whether this device cannot reach its server at all (`Outage::is_cut_off`).
/// Reads only the client already made, and copies nothing: asked on every
/// wake of the engine's signal.
pub fn server_cut_off() -> bool {
    let client = SUBSONIC_CLIENT.lock().as_ref().map(|(_, c)| c.clone());
    client.is_some_and(|c| c.outage().is_cut_off())
}

/// The server was heard from by some other way than a download: the link
/// came up. Downloads waiting out an outage try at once, and the server is
/// in reach again.
pub fn server_answered() {
    let client = SUBSONIC_CLIENT.lock().as_ref().map(|(_, c)| c.clone());
    if let Some(client) = client {
        client.outage().answered();
    }
}

/// Why the signed-in server is not answering downloads, while it is not. Reads
/// only the client already made.
pub fn server_unreachable() -> Option<String> {
    let client = SUBSONIC_CLIENT.lock().as_ref().map(|(_, c)| c.clone())?;
    client.outage().reason()
}

/// The device moved to another network, or lost or regained one: what was
/// learnt about reaching the server belongs to the last one. Connections are
/// made afresh, a server that was not answering is tried now, and the other
/// devices are looked for again where `quiet` and `devices.nearby` allow it,
/// as renderers are if they have been asked for.
pub fn network_changed() {
    let client = SUBSONIC_CLIENT.lock().as_ref().map(|(_, c)| c.clone());
    if let Some(client) = client {
        client.renew();
    }
    // Whatever its age, an attempt to link was made on the last network.
    crate::remote::link::redial();
    crate::remote::devices::resume();
    // Asleep, waking searches from whatever network it is then on.
    if crate::quiet::awake() {
        crate::upnp::discovery::search_again();
    }
    // The renderer in use, awake or not: it plays on with the app behind
    // others.
    crate::upnp::session::check_open();
}

type CachedClient = Option<(SubsonicAuth, Arc<SubsonicClient>)>;

static SUBSONIC_CLIENT: std::sync::LazyLock<parking_lot::Mutex<CachedClient>> =
    std::sync::LazyLock::new(|| parking_lot::Mutex::new(None));

/// Why there is no remote client, in words worth showing someone.
///
/// Every caller of `subsonic_client` gets `None` for three different reasons,
/// and reporting one for all of them makes "koan has no password", which sends
/// you to sign in, look like a server that is merely down.
pub fn remote_unavailable(cfg: &Config) -> String {
    if !cfg.remote.enabled {
        return "no remote server is configured".into();
    }
    if cfg.remote.url.is_empty() {
        return "the remote server has no address".into();
    }
    if remote_credential(cfg).is_none() {
        return "no password or API key is stored for the remote server".into();
    }
    // A credential resolved, so the client should have built. Nothing else
    // returns `None`, but saying so beats claiming a cause that is wrong.
    "the remote server could not be reached".into()
}

/// What every front end says when the server refused the stored credential.
pub const SIGN_IN_REFUSED: &str = "the remote server refused the stored sign-in; sign in again";

/// Why the configured server cannot be used, if it cannot: no credential, or
/// one the server has refused since (a revoked API key, a changed password).
/// `None` when no server is configured, or the one that is works as far as
/// anything has heard.
pub fn remote_problem(cfg: &Config) -> Option<String> {
    if !cfg.remote.enabled || cfg.remote.url.is_empty() {
        return None;
    }
    match subsonic_auth(cfg) {
        None => Some(remote_unavailable(cfg)),
        Some(auth) if crate::remote::refusal::refused(&auth) => Some(SIGN_IN_REFUSED.into()),
        Some(_) => None,
    }
}

/// Whether the server refused the configured credential when it was last used.
pub fn sign_in_refused(cfg: &Config) -> bool {
    subsonic_auth(cfg).is_some_and(|auth| crate::remote::refusal::refused(&auth))
}

/// Where this device stands with its server, for the banner every app shows
/// while it is set up for one and cannot use it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerStanding {
    /// Signed in and reachable, no server set up (never signed in, or signed
    /// out of on purpose), this device serving its own library, or offline
    /// because the person asked to be.
    Fine,
    /// Set up for a server, yet no credential for it is held: lost, not
    /// signed out of.
    SignedOut,
    /// The server refused the credential held for it.
    Refused,
    /// Signed in, but the link to the server has been down for
    /// `offline::GRACE` with the app awake.
    Unreachable,
}

pub fn server_standing(cfg: &Config) -> ServerStanding {
    if crate::remote::offline::manual()
        || cfg.share.enabled
        || !cfg.remote.enabled
        || cfg.remote.url.is_empty()
    {
        ServerStanding::Fine
    } else if remote_credential(cfg).is_none() {
        ServerStanding::SignedOut
    } else if sign_in_refused(cfg) {
        ServerStanding::Refused
    } else if crate::remote::offline::link_lost() {
        ServerStanding::Unreachable
    } else {
        ServerStanding::Fine
    }
}

#[cfg(test)]
mod client_cache_tests {
    use super::*;

    #[test]
    fn one_subsonic_client_is_shared_per_credentials() {
        crate::config::isolate_config_for_tests();
        let mut cfg = Config::default();
        cfg.remote.enabled = true;
        cfg.remote.url = "https://shared-client.invalid".into();
        cfg.remote.username = "koan".into();
        cfg.remote.password = "first".into();

        let first = subsonic_client(&cfg).expect("a configured remote yields a client");
        let again = subsonic_client(&cfg).expect("a configured remote yields a client");
        assert!(
            Arc::ptr_eq(&first, &again),
            "rebuilding drops the connection pool and re-handshakes TLS per request"
        );

        cfg.remote.password = "second".into();
        let relogged = subsonic_client(&cfg).expect("a configured remote yields a client");
        assert!(
            !Arc::ptr_eq(&first, &relogged),
            "new credentials must not keep serving the client signed with the old ones"
        );
    }
}

#[cfg(test)]
mod sign_in_tests {
    use super::*;

    /// A koan server as `set_remote_credentials` meets it over plain HTTP:
    /// `mate`'s account password is traded for a key, while `mate`'s app
    /// password and `testuser`'s shared secret are refused that trade with
    /// error 50 and accepted as tokens.
    fn serve() -> String {
        use std::io::{BufRead, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                let mut request = String::new();
                reader.read_line(&mut request).unwrap();
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap_or(0) > 2 {
                    line.clear();
                }
                let target = request.split_whitespace().nth(1).unwrap_or("");
                let (path, query) = target.split_once('?').unwrap_or((target, ""));
                let param = |name: &str| {
                    query
                        .split('&')
                        .filter_map(|kv| kv.split_once('='))
                        .find(|(k, _)| *k == name)
                        .map(|(_, v)| v.replace("%3A", ":"))
                        .unwrap_or_default()
                };
                let secret = match param("u").as_str() {
                    "mate" => "app-secret",
                    "testuser" => "shared-secret",
                    _ => "",
                };
                let ok = r#"{"subsonic-response":{"status":"ok"}}"#.to_owned();
                let refused = |code: i32| {
                    format!(
                        r#"{{"subsonic-response":{{"status":"failed","error":{{"code":{code},"message":"refused"}}}}}}"#
                    )
                };
                let body = match path.rsplit('/').next().unwrap() {
                    "getOpenSubsonicExtensions" => r#"{"subsonic-response":{"status":"ok","openSubsonicExtensions":[{"name":"koanSignIn","versions":[1]}]}}"#.to_owned(),
                    "koanSignIn" => {
                        let hex = param("p").trim_start_matches("enc:").to_owned();
                        let typed: String = (0..hex.len())
                            .step_by(2)
                            .filter_map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
                            .map(char::from)
                            .collect();
                        match (param("u").as_str(), typed.as_str()) {
                            ("mate", "hunter22") => r#"{"subsonic-response":{"status":"ok","join":{"username":"mate","apiKey":"minted"}}}"#.to_owned(),
                            (_, typed) if typed == secret => refused(50),
                            _ => refused(40),
                        }
                    }
                    "ping" if param("apiKey") == "minted" => ok,
                    "ping" => {
                        let expected =
                            format!("{:x}", md5::compute(format!("{secret}{}", param("s"))));
                        if !secret.is_empty() && param("t") == expected {
                            ok
                        } else {
                            refused(40)
                        }
                    }
                    _ => ok,
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        url
    }

    #[test]
    fn a_password_ends_in_a_key_and_other_credentials_are_kept_as_typed() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        crate::config::set_config_dir(dir.path());
        let url = serve();
        let kept = || {
            let remote = Config::load().unwrap().remote;
            (remote.username, remote.password, remote.api_key)
        };

        set_remote_credentials(&url, "mate", "hunter22", None).unwrap();
        assert_eq!(kept(), ("mate".into(), String::new(), "minted".into()));

        set_remote_credentials(&url, "mate", "app-secret", None).unwrap();
        assert_eq!(
            kept(),
            ("mate".into(), "app-secret".into(), String::new()),
            "an app password is refused a key and kept"
        );

        set_remote_credentials(&url, "testuser", "shared-secret", None).unwrap();
        assert_eq!(
            kept(),
            ("testuser".into(), "shared-secret".into(), String::new()),
            "the shared secret is refused a key and kept"
        );

        assert!(matches!(
            set_remote_credentials(&url, "mate", "wrong", None),
            Err(SignInError::Rejected(SubsonicError::Api { code: 40, .. }))
        ));
        assert_eq!(
            kept().1,
            "shared-secret",
            "a refused sign-in writes nothing"
        );
    }
}

#[cfg(test)]
mod refusal_tests {
    use super::*;
    use crate::db::connection::Database;
    use crate::helpers::*;
    use std::collections::HashSet;
    use std::sync::Mutex;

    /// A koan server holding API keys that can be revoked. `koanSignIn` with
    /// `mate`'s password mints `second`. A device that says it is leaving as it
    /// revokes its key is kept as `left <id>`.
    fn serve(keys: Arc<Mutex<HashSet<String>>>) -> String {
        use std::io::{BufRead, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                let mut request = String::new();
                reader.read_line(&mut request).unwrap();
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap_or(0) > 2 {
                    line.clear();
                }
                let target = request.split_whitespace().nth(1).unwrap_or("");
                let (path, query) = target.split_once('?').unwrap_or((target, ""));
                let param = |name: &str| {
                    query
                        .split('&')
                        .filter_map(|kv| kv.split_once('='))
                        .find(|(k, _)| *k == name)
                        .map(|(_, v)| v.to_owned())
                        .unwrap_or_default()
                };
                let endpoint = path.rsplit('/').next().unwrap();
                let body = if endpoint == "koanSignIn" {
                    keys.lock().unwrap().insert("second".into());
                    r#"{"subsonic-response":{"status":"ok","join":{"username":"mate","apiKey":"second"}}}"#.to_owned()
                } else if endpoint == "getOpenSubsonicExtensions" {
                    r#"{"subsonic-response":{"status":"ok","openSubsonicExtensions":[{"name":"koanSignIn","versions":[1]}]}}"#.to_owned()
                } else if endpoint == "koanRevokeKey"
                    && keys.lock().unwrap().remove(&param("apiKey"))
                {
                    if !param("device").is_empty() {
                        let left = format!("left {}", param("device"));
                        keys.lock().unwrap().insert(left);
                    }
                    r#"{"subsonic-response":{"status":"ok"}}"#.to_owned()
                } else if !keys.lock().unwrap().contains(&param("apiKey")) {
                    r#"{"subsonic-response":{"status":"failed","error":{"code":44,"message":"invalid API key"}}}"#.to_owned()
                } else {
                    r#"{"subsonic-response":{"status":"ok","indexes":{"lastModified":1}}}"#
                        .to_owned()
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        url
    }

    #[test]
    fn another_server_or_account_is_not_the_one_kept() {
        let kept = crate::config::RemoteConfig {
            url: "https://music.example.com/".into(),
            username: "mate".into(),
            ..Default::default()
        };
        assert!(same_account(&kept, "https://music.example.com", "mate"));
        assert!(!same_account(&kept, "https://other.example.com", "mate"));
        assert!(same_account(&kept, "https://music.example.com", "Mate"));
        assert!(!same_account(&kept, "https://music.example.com", "owner"));
    }

    /// Waiting plays, forgettings and hearts name one server's ids: none of
    /// them, a clear above all, may reach the next server signed in to.
    #[test]
    fn forgetting_the_account_leaves_nothing_for_the_next_one() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("koan.db")).unwrap();
        crate::db::queries::queue_scrobble(&db.conn, "tr-1", 1_000).unwrap();
        crate::db::queries::queue_clear(&db.conn, 2_000).unwrap();
        db.conn
            .execute(
                "INSERT INTO favourite_outbox (kind, remote_id, star) VALUES ('track', 'tr-1', 1)",
                [],
            )
            .unwrap();

        forget_account_state(&db.conn).unwrap();
        assert!(
            crate::db::queries::history_outbox(&db.conn, 10)
                .unwrap()
                .is_empty()
        );
        let hearts: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM favourite_outbox", [], |r| r.get(0))
            .unwrap();
        assert_eq!(hearts, 0);
    }

    /// Offline mode is from a server: signing out of it ends it, so the next
    /// account signs in online.
    #[test]
    fn signing_out_forgets_the_account_and_offline_mode() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        crate::config::set_config_dir(dir.path());
        Config::persist(|c| {
            c.remote.enabled = true;
            c.remote.url = "https://music.example.com".into();
            c.remote.username = "mate".into();
            c.remote.api_key = "key".into();
        })
        .unwrap();
        crate::remote::offline::set_manual(true);

        sign_out().unwrap();
        let cfg = Config::load().unwrap();
        assert!(!cfg.remote.enabled);
        assert!(cfg.remote.api_key.is_empty());
        assert_eq!(remote_credential(&cfg).map(|_| ()), None);
        assert!(!crate::remote::offline::manual());
    }

    /// Signed out before the library is forgotten, and a sign-in waits for
    /// the forgetting.
    #[test]
    fn signed_out_before_the_library_is_forgotten() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        crate::config::set_config_dir(dir.path());
        Config::persist(|c| {
            c.remote.enabled = true;
            c.remote.url = "https://music.example.com".into();
            c.remote.username = "mate".into();
            c.remote.api_key = "key".into();
        })
        .unwrap();

        let forget = sign_out_then().unwrap();
        assert!(!Config::load().unwrap().remote.enabled);
        assert_eq!(*FORGETTING.lock(), 1, "the forgetting is still to come");
        let waited = std::thread::spawn(wait_for_forgetting);
        forget();
        waited.join().unwrap();
        assert_eq!(*FORGETTING.lock(), 0);
    }

    /// A forget cut short by a quit is owed in the config and finished by
    /// the next launch, and owed no longer once it is done.
    #[test]
    fn a_forget_cut_short_is_finished_at_the_next_launch() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        crate::config::set_config_dir(dir.path());
        Config::persist(|c| {
            c.remote.enabled = true;
            c.remote.url = "https://music.example.com".into();
            c.remote.username = "mate".into();
            c.remote.api_key = "key".into();
        })
        .unwrap();
        assert!(resume_forget().is_none(), "nothing owed while signed in");

        // The app quits before the forgetting runs.
        drop(sign_out_then().unwrap());
        assert!(Config::load().unwrap().remote.forget_owed);
        assert!(!forget_pending());

        let forget = resume_forget().expect("the next launch finds it owed");
        assert!(forget_pending(), "sign-ins and guarded writes wait for it");
        forget();
        assert!(!forget_pending());
        assert!(!Config::load().unwrap().remote.forget_owed);
        assert!(resume_forget().is_none());
    }

    /// A heart, play, playlist or session save made while the forgetting
    /// runs lands after its blanket deletes, so they do not wipe it.
    #[test]
    fn writes_made_during_the_forgetting_land_after_it() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        crate::config::set_config_dir(dir.path());
        Config::persist(|c| {
            c.remote.enabled = true;
            c.remote.url = "https://music.example.com".into();
            c.remote.username = "mate".into();
            c.remote.api_key = "key".into();
        })
        .unwrap();

        let order = Arc::new(Mutex::new(Vec::new()));
        let forget = sign_out_then().unwrap();
        let wrote = order.clone();
        let writer = std::thread::spawn(move || {
            wait_for_forget();
            wrote.lock().unwrap().push("write");
        });
        std::thread::sleep(std::time::Duration::from_millis(50));
        order.lock().unwrap().push("forget");
        forget();
        writer.join().unwrap();
        assert_eq!(*order.lock().unwrap(), ["forget", "write"]);
    }

    /// The front end hears that the server is left once the config says so,
    /// and not at all when that write fails.
    #[test]
    fn leaving_tells_the_front_end_once_the_change_is_kept() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        struct Unhook;
        impl Drop for Unhook {
            fn drop(&mut self) {
                on_leaving_server(None);
            }
        }
        let _unhook = Unhook;
        let dir = tempfile::tempdir().unwrap();
        crate::config::set_config_dir(dir.path());
        let signed_in = |c: &mut Config| {
            c.remote.enabled = true;
            c.remote.url = "https://music.example.com".into();
            c.remote.username = "mate".into();
            c.remote.api_key = "key".into();
        };
        Config::persist(signed_in).unwrap();
        // Whether the config still had the server enabled when it was heard.
        let heard = Arc::new(Mutex::new(Vec::new()));
        let told = heard.clone();
        on_leaving_server(Some(Arc::new(move || {
            told.lock()
                .unwrap()
                .push(Config::load().unwrap().remote.enabled);
        })));

        sign_out().unwrap();
        assert_eq!(*heard.lock().unwrap(), [false], "once, after the write");

        use std::os::unix::fs::PermissionsExt;
        Config::persist(signed_in).unwrap();
        crate::remote::sync::resume("https://music.example.com", "mate");
        heard.lock().unwrap().clear();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o500)).unwrap();
        let failed = sign_out();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(failed.is_err(), "the write was refused");
        assert!(
            heard.lock().unwrap().is_empty(),
            "not heard when nothing was left"
        );
        assert!(
            !crate::remote::sync::Running::enter("https://music.example.com", "mate")
                .cancel
                .load(std::sync::atomic::Ordering::Relaxed),
            "still signed in, so still syncing"
        );
    }

    /// Signing in to an account left earlier lets its syncs run from before
    /// the config write, which is what wakes the automatic sync: whether
    /// another account was signed in or this one was signed out of.
    #[test]
    fn an_account_signed_back_in_to_syncs_from_the_write() {
        use crate::remote::sync::{Running, cancel};
        use std::sync::atomic::Ordering;
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        struct Unhook;
        impl Drop for Unhook {
            fn drop(&mut self) {
                on_leaving_server(None);
            }
        }
        let _unhook = Unhook;
        let dir = tempfile::tempdir().unwrap();
        crate::config::set_config_dir(dir.path());
        Config::persist(|c| {
            c.remote.enabled = true;
            c.remote.url = "https://one.example.com".into();
            c.remote.username = "mate".into();
            c.remote.password = "secret".into();
        })
        .unwrap();
        let password = || Credential::Password("secret".into());

        let joining = "https://two.example.com";
        cancel(joining, "other");
        let cancelled_then = Arc::new(Mutex::new(Vec::new()));
        let told = cancelled_then.clone();
        on_leaving_server(Some(Arc::new(move || {
            let entered = Running::enter(joining, "other");
            told.lock()
                .unwrap()
                .push(entered.cancel.load(Ordering::Relaxed));
        })));
        remember_remote(joining, "Other", password(), false).unwrap();
        assert_eq!(
            *cancelled_then.lock().unwrap(),
            [false],
            "resumed before the write, across a switch of account"
        );

        on_leaving_server(None);
        sign_out().unwrap();
        assert!(
            Running::enter(joining, "other")
                .cancel
                .load(Ordering::Relaxed)
        );
        remember_remote(joining, "other", password(), false).unwrap();
        assert!(
            !Running::enter(joining, "other")
                .cancel
                .load(Ordering::Relaxed),
            "resumed when signing back in as the account signed out of"
        );
    }

    /// The key signing in gave this device goes with the sign-in, whether it
    /// signs out or in to another account. One typed in, or written over the
    /// one it was given, stands.
    #[test]
    fn leaving_an_account_revokes_the_key_it_gave_and_no_other() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        crate::config::set_config_dir(dir.path());
        let keys = Arc::new(Mutex::new(HashSet::from(["typed".to_owned()])));
        let url = serve(keys.clone());
        let stands = |key: &str| {
            wait_for_keys_given_up();
            keys.lock().unwrap().contains(key)
        };
        let sign_in = || set_remote_credentials(&url, "mate", "hunter22", None).unwrap();
        let this = crate::remote::link::LinkIdentity::current().device_id;
        let left = format!("left {this}");

        sign_in();
        assert!(stands("second"));
        assert!(!stands(&left));
        sign_out().unwrap();
        assert!(!stands("second"), "signed out");
        assert!(stands(&left), "the server is told the device has left");
        assert_eq!(Config::load().unwrap().remote.issued_key, "");

        sign_in();
        set_remote_api_key(&url, "other", "typed").unwrap();
        assert!(!stands("second"), "signed in as another");
        sign_out().unwrap();
        assert!(stands("typed"), "typed in");

        // The same name at another address: the account may be the same one.
        keys.lock().unwrap().remove(&left);
        sign_in();
        set_remote_api_key(&format!("{url}/koan"), "Mate", "typed").unwrap();
        assert!(!stands("second"), "signed in at another address");
        assert!(!stands(&left), "it may be staying");
        set_remote_credentials(&url, "mate", "hunter22", None).unwrap();
        set_remote_api_key(&url, "other", "typed").unwrap();
        assert!(!stands("second") && stands(&left), "signed in as another");

        sign_in();
        Config::persist(|c| c.remote.api_key = "typed".into()).unwrap();
        sign_out().unwrap();
        assert!(stands("typed"), "written in the file");
    }

    /// Signing in again on the same account gives up the key the last sign-in
    /// was given, and leaves one a person set. The device is not leaving.
    #[test]
    fn signing_in_again_revokes_only_a_key_it_was_given() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        crate::config::set_config_dir(dir.path());
        let keys = Arc::new(Mutex::new(HashSet::new()));
        let url = serve(keys.clone());
        for (issued, stands) in [("first", None), ("", Some("first"))] {
            *keys.lock().unwrap() = HashSet::from(["first".to_owned()]);
            Config::persist(|c| {
                c.remote.enabled = true;
                c.remote.url = url.clone();
                c.remote.username = "mate".into();
                c.remote.api_key = "first".into();
                c.remote.issued_key = issued.into();
            })
            .unwrap();
            set_remote_credentials(&url, "mate", "hunter22", None).unwrap();
            assert_eq!(Config::load().unwrap().remote.api_key, "second");
            let expected = stands.into_iter().chain(["second"]).map(str::to_owned);
            assert_eq!(*keys.lock().unwrap(), expected.collect());
        }
    }

    /// A server that takes the request and never answers it.
    #[test]
    fn signing_out_does_not_wait_for_the_server() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        crate::config::set_config_dir(dir.path());
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        Config::persist(|c| {
            c.remote.enabled = true;
            c.remote.url = format!("http://{}", silent.local_addr().unwrap());
            c.remote.username = "mate".into();
            c.remote.api_key = "given".into();
            c.remote.issued_key = "given".into();
        })
        .unwrap();
        let started = std::time::Instant::now();
        sign_out().unwrap();
        assert!(started.elapsed() < std::time::Duration::from_secs(3));
        assert!(!Config::load().unwrap().remote.enabled);
        // It is being asked, and is given up on.
        silent.accept().unwrap();
        wait_for_keys_given_up();
        assert!(started.elapsed() < std::time::Duration::from_secs(15));
    }

    /// In a process of its own, since the environment is read there.
    #[test]
    fn a_key_also_in_the_environment_is_not_revoked() {
        for key in ["second", "mine"] {
            let dir = tempfile::tempdir().unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "helpers::sign_in::refusal_tests::a_key_in_the_environment_child",
                    "--ignored",
                    "--quiet",
                ])
                .env("KOAN_CONFIG_DIR", dir.path())
                .env("KOAN_REMOTE__API_KEY", key)
                .status()
                .unwrap();
            assert!(status.success(), "{key}");
        }
    }

    #[test]
    #[ignore = "run by a_key_also_in_the_environment_is_not_revoked"]
    fn a_key_in_the_environment_child() {
        let set = std::env::var("KOAN_REMOTE__API_KEY").unwrap();
        let keys = Arc::new(Mutex::new(HashSet::from([set.clone()])));
        let url = serve(keys.clone());
        Config::persist(|c| {
            c.remote.enabled = true;
            c.remote.url = url.clone();
            c.remote.username = "mate".into();
        })
        .unwrap();
        set_remote_credentials(&url, "mate", "hunter22", None).unwrap();
        assert_eq!(Config::load().unwrap().remote.issued_key, "second");
        assert!(keys.lock().unwrap().contains(&set), "signed in over it");
        sign_out().unwrap();
        wait_for_keys_given_up();
        assert!(keys.lock().unwrap().contains(&set), "signed out");
    }

    #[test]
    fn a_revoked_key_is_reported_until_signing_in_again() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        crate::config::set_config_dir(dir.path());
        let keys = Arc::new(Mutex::new(HashSet::from(["first".to_owned()])));
        let url = serve(keys.clone());
        Config::persist(|c| {
            c.remote.enabled = true;
            c.remote.url = url.clone();
            c.remote.username = "mate".into();
            c.remote.api_key = "first".into();
        })
        .unwrap();

        let db = Database::open(&dir.path().join("koan.db")).unwrap();
        let sync = || {
            let cfg = Config::load().unwrap();
            let client = SubsonicClient::from_auth(subsonic_auth(&cfg).unwrap());
            let _ = sync_remote(&db, &client, Walk::IfChanged, &url, "mate", &|_| {});
        };

        sync();
        assert_eq!(remote_problem(&Config::load().unwrap()), None);

        keys.lock().unwrap().remove("first");
        sync();
        let cfg = Config::load().unwrap();
        assert_eq!(remote_problem(&cfg).as_deref(), Some(SIGN_IN_REFUSED));
        assert!(sign_in_refused(&cfg));

        set_remote_credentials(&url, "mate", "hunter22", None).unwrap();
        let cfg = Config::load().unwrap();
        assert_eq!(cfg.remote.api_key, "second");
        assert_eq!(remote_problem(&cfg), None, "a new credential starts clean");
        sync();
        assert_eq!(remote_problem(&Config::load().unwrap()), None);
    }
}

#[cfg(test)]
mod standing_tests {
    use super::*;

    /// The banner is for a device set up for a server that it cannot use:
    /// never one with no server, one signed out of on purpose, or one that
    /// is the server.
    #[test]
    fn only_a_server_set_up_and_unusable_stands_badly() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut cfg = Config::default();
        cfg.remote.url = "https://standing.invalid".into();
        cfg.remote.username = "koan".into();
        assert_eq!(
            server_standing(&cfg),
            ServerStanding::Fine,
            "signed out of: the server is remembered, not set up"
        );
        cfg.remote.enabled = true;
        assert_eq!(server_standing(&cfg), ServerStanding::SignedOut);
        cfg.share.enabled = true;
        assert_eq!(
            server_standing(&cfg),
            ServerStanding::Fine,
            "this device is the server"
        );
    }

    #[test]
    fn a_remembered_server_without_a_credential_is_signed_out() {
        // Offline mode is process-wide, and another test turns it on under
        // this lock.
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut cfg = Config::default();
        assert_eq!(
            server_standing(&cfg),
            ServerStanding::Fine,
            "never signed in"
        );
        cfg.remote.enabled = true;
        cfg.remote.url = "https://standing.invalid".into();
        cfg.remote.username = "koan".into();
        assert_eq!(server_standing(&cfg), ServerStanding::SignedOut);
    }
}

#[cfg(test)]
mod unreachable_tests {
    use super::*;

    /// A sign-in nothing answered says the server could not be reached, and
    /// where, rather than blaming the credentials.
    #[test]
    fn a_server_that_never_answered_is_unreachable_not_refusing() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        crate::config::set_config_dir(dir.path());
        // A port nothing listens on.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let url = format!("http://127.0.0.1:{port}");
        let err = set_remote_credentials(&url, "mate", "secret", None).unwrap_err();
        match &err {
            SignInError::Unreachable { address, .. } => assert_eq!(address, &url),
            other => panic!("expected unreachable, got {other:?}"),
        }
        let said = err.to_string();
        assert!(
            said.starts_with(&format!("could not reach {url}")),
            "{said}"
        );
        assert!(!said.contains("credentials"), "{said}");
        assert!(!said.contains("secret"), "{said}");
    }
}
