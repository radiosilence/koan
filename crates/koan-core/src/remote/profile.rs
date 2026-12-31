//! What the server this client signs in to turns out to be.
//!
//! koan's own additions to Subsonic are listed as OpenSubsonic extensions, and
//! a client decides what to offer from that list rather than from the server
//! calling itself koan: a koan server older than an extension does not list it,
//! and a server that is not koan can list one (the hub puts devices in front of
//! Navidrome). Probed once per sign-in and kept; an extension list that
//! could not be read is asked for again by the next sync.

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::remote::client::SubsonicAuth;

/// The standing connection a server can command a client over:
/// `/rest/koanLink`. See `remote::link`.
pub const LINK: &str = "koanLink";
/// A person's devices seeing and commanding each other through the server:
/// the account's other devices sent down the link, commands relayed between
/// them, handoff, and `/rest/koanCommand` for a device whose link is down.
pub const DEVICES: &str = "koanDevices";
/// Invite links: `/rest/koanJoin` trades the token one carries for an API
/// key. See `crate::invite`.
pub const INVITE: &str = "koanInvite";
/// Sharing a device with other accounts on the server: `LinkReport::Share`
/// from the device, `LinkCommand::Shares` back, and shared devices in a
/// grantee's list.
pub const SHARES: &str = "koanShares";
/// Signing in a device without a keyboard: `/rest/koanPair` holds the device
/// open until someone approves it with `/rest/koanPairApprove`. See
/// `remote::pair`.
pub const PAIR: &str = "koanPair";
/// The account's play history as the record every device reads:
/// `/rest/koanHistory` pages it, `/rest/koanForgetPlays` forgets from it, and
/// `LinkCommand::HistoryChanged` says when it moved. See `remote::history`.
pub const HISTORY: &str = "koanHistory";
/// Signing in with a password ends in an API key: `/rest/koanSignIn`, signed
/// with the account's own password, makes a key for the device, which keeps
/// the key and not the password. See `helpers::set_remote_credentials`.
pub const SIGN_IN: &str = "koanSignIn";
/// Setting passwords: `/rest/koanSetUserPassword`, for an admin any account's
/// and for anyone their own, given the current one.
pub const PASSWORDS: &str = "koanPasswords";
/// The account's own API keys: `/rest/koanApiKeys` lists them (never the
/// keys themselves), `/rest/koanCreateApiKey` and `/rest/koanRevokeApiKey`
/// make and revoke one.
pub const API_KEYS: &str = "koanApiKeys";
/// The account's own app passwords, for Subsonic apps that sign in only with
/// a token: `/rest/koanAppPasswords` lists them (never the passwords),
/// `/rest/koanCreateAppPassword` and `/rest/koanRevokeAppPassword` make and
/// revoke one. Listed only where the server can seal them.
pub const APP_PASSWORDS: &str = "koanAppPasswords";
/// Assistants connect to this server's `/mcp`: `/rest/koanMcp` gives its
/// address and the page explaining how. Listed only where the server knows
/// the address it is reached at (`server.url`), which MCP's sign-in
/// needs.
pub const MCP: &str = "koanMcp";
/// The server pushes to the iOS app through kōan's push relay: wakes it once
/// suspended, asks it to play, updates its Live Activities. Listed only where
/// `[push]` is enabled. Where it is, the app asks to show notifications,
/// registers with the relay and gives the server the relay's handles; where
/// it is not, the app asks for nothing and gives the server nothing.
pub const PUSH: &str = "koanPush";

/// The server keeps an Apple TV's Companion pairing for the account and hands
/// it to the account's devices: `LinkReport::TvPairing` up, `tvPairing` on
/// each device in `LinkCommand::Devices`. See `remote::companion`.
pub const TV_PAIRING: &str = "koanTvPairing";
/// The server relays devices' answers to commands sent with an id, and
/// answers `koanCommand` with how it went: see `remote::acks`.
pub const ACK: &str = "koanAck";

/// Devices proving to each other on the local network that they belong to
/// the same account: a linking device registers its public key with
/// `deviceKey`, and links that did are sent the account's keys as
/// `LinkCommand::DeviceKeys`.
pub const DEVICE_KEYS: &str = "koanDeviceKeys";

/// The account's scrobbling, set up from an app: `/rest/koanScrobbling`
/// reports it, `/rest/koanScrobblingConnect` checks and stores a ListenBrainz
/// token, `/rest/koanScrobblingDisconnect` removes it. See `remote::scrobbling`.
pub const SCROBBLING: &str = "koanScrobbling";
/// The account's EQ profiles kept everywhere: `/rest/koanDspProfiles` reads
/// what changed after a cursor, `/rest/koanDspProfileSave` and
/// `/rest/koanDspProfileDelete` change one, `/rest/koanDspFile` moves the
/// files a profile names, and `/rest/koanDspDismiss` turns an AutoEQ
/// suggestion down everywhere. `LinkCommand::DspProfilesChanged` says when
/// they moved. See `remote::dsp_sync`.
pub const DSP_PROFILES: &str = "koanDspProfiles";
/// EQ profiles deleted in the last thirty days, which the server keeps:
/// `/rest/koanDspDeleted` lists the account's, `/rest/koanDspRestore` saves
/// one again as a new edit, which every device then adopts.
pub const DSP_DELETED: &str = "koanDspDeleted";
/// The account's order of its playlists, kept on the server: `getPlaylists`
/// lists them in it, and `/rest/koanPlaylistOrder` sets it from a client's
/// reorder. See `crate::playlists::push_order`.
pub const PLAYLIST_ORDER: &str = "koanPlaylistOrder";
/// Many records' covers in one answer: `/rest/koanCovers` streams the covers
/// the server already holds at a size, and says which it does not. What the
/// preload asks first (`crate::remote::covers`).
pub const COVERS: &str = "koanCovers";
/// Artist biographies and photographs the server resolves for its library
/// ahead of time, by MusicBrainz id: `getArtistInfo2` with koan's fields, and
/// `/rest/koanArtistImage` for the photograph it keeps. What
/// `crate::artist_info` asks before metamuse.
pub const ARTIST_INFO: &str = "koanArtistInfo";
/// What has been written about the server's albums, looked up ahead of time:
/// `getAlbumInfo2` with koan's fields. What `crate::album_info` asks before
/// looking an album up itself. A server that also offers `METAMUSE` asks it
/// about albums it does not hold, at `/rest/koanMetamuseAlbum`.
pub const ALBUM_INFO: &str = "koanAlbumInfo";
/// `refresh=true` on `getArtistInfo2`, `getAlbumInfo2`, `/rest/koanMetamuseArtist`
/// and `/rest/koanMetamuseAlbum` looks the artist or album up again, past what
/// the server and its metamuse hold.
pub const INFO_REFRESH: &str = "koanInfoRefresh";
/// The server keeps a metamuse service's address and key for its devices:
/// `/rest/koanMetamuse` says whether it has one, `/rest/koanMetamuseConnect`
/// and `/rest/koanMetamuseDisconnect` set it (admins), and
/// `/rest/koanMetamuseArtist` asks it about any artist, for music the server
/// does not hold. See `remote::metamuse`.
pub const METAMUSE: &str = "koanMetamuse";
/// `/rest/koanGathered`: what else the server's metamuse has gathered about any
/// artist or album, which is reviews, pictures and controversies. See
/// `crate::gathered`.
pub const GATHERED: &str = "koanGathered";
/// The server keeps what its metamuse gathers about its artists and albums,
/// for a device to hold a copy of: `/rest/koanGatheredChanges` says what
/// changed since a position, `LinkCommand::GatheredVersion` when there is
/// more, and `/rest/koanGatheredOf` asks for one ahead of the rest. See
/// `crate::gathered`.
pub const GATHERED_FEED: &str = "koanGatheredFeed";
/// `/rest/koanPicture`: the pictures of an artist that `koanGatheredFeed`
/// lists, from the server's own copies. See `crate::gathered::pictures`.
pub const PICTURES: &str = "koanPictures";
/// What changed in the library since a version: `/rest/koanChanges`, so a
/// sync fetches that rather than walking every album and song. See
/// `remote::sync::sync_changes`.
pub const CHANGES: &str = "koanChanges";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerProfile {
    /// OpenSubsonic's `type`: `koan`, `navidrome`. `None` from a server that
    /// predates OpenSubsonic.
    pub kind: Option<String>,
    pub version: Option<String>,
    pub open_subsonic: bool,
    /// Each extension's name and the versions offered.
    pub extensions: Vec<(String, Vec<i64>)>,
    /// The list could not be read, so `extensions` being empty says nothing.
    /// The next sync asks for it again.
    #[serde(default)]
    pub extensions_unread: bool,
    /// The address the server says it is reached at, its `server.url`, from
    /// `ping`'s `serverUrl`. `None` from a server that does not say.
    pub url: Option<String>,
}

impl ServerProfile {
    pub fn offers(&self, extension: &str) -> bool {
        self.extensions.iter().any(|(name, _)| name == extension)
    }

    /// Whether `extension` is worth trying: offered, or not known not to be.
    pub fn may_offer(&self, extension: &str) -> bool {
        self.extensions_unread || self.offers(extension)
    }

    /// Whether a client should link. koan servers linked before the link was
    /// listed as an extension, so the name still counts.
    pub fn links(&self) -> bool {
        self.offers(LINK) || self.kind.as_deref() == Some("koan")
    }

    /// Whether the server can keep an ML-DSA device key. A kōan server from
    /// before 0.90 keeps Ed25519 ones alone, and offers `koanDeviceKeys` in the
    /// same words, so only its version tells. One that does not say is taken to.
    pub fn keeps_device_keys(&self) -> bool {
        let minor = || {
            let mut parts = self.version.as_deref()?.split('.');
            let major: u64 = parts.next()?.parse().ok()?;
            Some((major, parts.next()?.parse::<u64>().ok()?))
        };
        self.kind.as_deref() != Some("koan") || minor().is_none_or(|at| at >= (0, 90))
    }
}

/// The last profile probed, whose credentials it was for, and whether it is
/// still to be trusted without asking again.
static PROFILE: Mutex<Option<(SubsonicAuth, ServerProfile, bool)>> = Mutex::new(None);

/// The profile of the server `auth` signs in to, probing it on first ask.
/// `None` while it cannot be reached; asked again next time.
pub fn for_auth(auth: &SubsonicAuth) -> Option<ServerProfile> {
    if let Some((held, profile, true)) = PROFILE.lock().as_ref()
        && held == auth
    {
        return Some(profile.clone());
    }
    let client = crate::remote::client::SubsonicClient::from_auth(auth.clone());
    let probed = client.profile();
    crate::remote::refusal::observe(auth, &probed);
    let profile = match probed {
        Ok(p) => p,
        Err(e) => {
            log::info!("profile: {} did not answer: {e}", auth.base_url);
            return None;
        }
    };
    log::info!(
        "profile: {} is {} {} ({} extensions)",
        auth.base_url,
        profile.kind.as_deref().unwrap_or("a Subsonic server"),
        profile.version.as_deref().unwrap_or(""),
        profile.extensions.len()
    );
    // Kept before the profile is, so that whoever finds the one finds the other.
    adopt_url(auth, profile.url.as_deref());
    if keep(auth, &profile) {
        crate::remote::devices::touch();
    }
    Some(profile)
}

/// Keep `profile` as the signed-in server's, if `auth` still is what this
/// device signs in with: an answer can come after somebody else has signed in
/// and their server's profile has been kept. False if it is not.
fn keep(auth: &SubsonicAuth, profile: &ServerProfile) -> bool {
    // Held while the config is read, so that no newer profile comes between.
    let mut held = PROFILE.lock();
    let cfg = crate::config::Config::cached();
    let current = crate::helpers::subsonic_auth(&cfg).as_ref() == Some(auth);
    if current {
        *held = Some((auth.clone(), profile.clone(), true));
    }
    current
}

/// [`for_auth`], reading an extension list that could not be read before. Only
/// a sync does: it waits on the server anyway, and one runs at a time.
pub fn for_sync(client: &crate::remote::client::SubsonicClient) -> Option<ServerProfile> {
    let auth = client.auth();
    let unread = probed(auth).filter(|p| p.extensions_unread);
    let Some(mut profile) = unread else {
        return for_auth(auth);
    };
    if let Ok(extensions) = client.extensions() {
        profile.extensions = extensions;
        profile.extensions_unread = false;
        if let Some((_, held, _)) = PROFILE.lock().as_mut().filter(|(held, ..)| held == auth) {
            *held = profile.clone();
        }
        crate::remote::devices::touch();
    }
    Some(profile)
}

/// Keep the address the signed-in server gives for itself, which
/// `link::library_fingerprint` knows it by. Written only when it changed, and
/// only for the server this device is signed in to.
fn adopt_url(auth: &SubsonicAuth, url: Option<&str>) {
    use crate::config::Config;
    let url = url.map(|u| u.trim().trim_end_matches('/')).unwrap_or("");
    let Ok(cfg) = Config::load() else { return };
    if crate::helpers::subsonic_auth(&cfg).as_ref() != Some(auth) || cfg.remote.server_url == url {
        return;
    }
    if let Err(e) = Config::persist(|c| c.remote.server_url = url.to_owned()) {
        log::warn!("profile: could not keep the server's address: {e}");
    }
}

/// Probe again on next ask: the server may have changed under a dropped link.
/// What was found stays on show until then.
pub fn forget() {
    if let Some(held) = PROFILE.lock().as_mut() {
        held.2 = false;
    }
}

/// The profile last probed for the server `auth` signs in to, without
/// asking it or reading the config: `None` if it has not been probed.
pub fn probed(auth: &SubsonicAuth) -> Option<ServerProfile> {
    PROFILE
        .lock()
        .as_ref()
        .filter(|(held, _, _)| held == auth)
        .map(|(_, p, _)| p.clone())
}

/// The configured server's profile as last probed, without asking it.
pub fn current() -> Option<ServerProfile> {
    let cfg = crate::config::Config::cached();
    let auth = crate::helpers::subsonic_auth(&cfg)?;
    PROFILE
        .lock()
        .as_ref()
        .filter(|(held, _, _)| *held == auth)
        .map(|(_, p, _)| p.clone())
}

/// Why the server cannot do what `to` names ("invite people"), for a person
/// to read: a koan server older than the feature is told apart from a server
/// that is not koan, which no update brings it to.
pub fn lacking(profile: Option<&ServerProfile>, to: &str) -> String {
    match profile {
        None => format!("could not reach the server to see whether it can {to}"),
        Some(p) if p.kind.as_deref() == Some("koan") => {
            format!("this server is older than this app: update it to {to}")
        }
        // Older than OpenSubsonic, so it does not say what it is.
        Some(p) if p.kind.is_none() => format!("this server cannot {to}"),
        Some(_) => format!("only a kōan server can {to}"),
    }
}

/// Whether the configured server is koan, probing it if it has not been.
pub fn is_koan(auth: &SubsonicAuth) -> bool {
    for_auth(auth).is_some_and(|p| p.kind.as_deref() == Some("koan"))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A server of `kind` whose extension list answers with `status` and no
    /// list. Its address, and how many requests it has had.
    pub(crate) fn unread_list(kind: &'static str, status: u16) -> (String, Arc<AtomicUsize>) {
        serving(kind, status, || {})
    }

    /// [`unread_list`], doing `first` before each answer.
    fn serving(
        kind: &'static str,
        status: u16,
        first: impl Fn() + Send + 'static,
    ) -> (String, Arc<AtomicUsize>) {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::new(AtomicUsize::new(0));
        let counted = asked.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut head = BufReader::new(stream.try_clone().unwrap()).lines();
                let request = head.next().unwrap().unwrap();
                while head.next().is_some_and(|l| l.is_ok_and(|l| !l.is_empty())) {}
                counted.fetch_add(1, Ordering::SeqCst);
                first();
                let (status, body) = if request.contains("getOpenSubsonicExtensions") {
                    (status, "{}".to_owned())
                } else {
                    (
                        200,
                        format!(
                            r#"{{"subsonic-response":{{"status":"ok","type":"{kind}","openSubsonic":true}}}}"#
                        ),
                    )
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        (url, asked)
    }

    fn auth(url: &str) -> SubsonicAuth {
        crate::remote::client::SubsonicClient::new(url, "u", "p")
            .auth()
            .clone()
    }

    /// Sign this device in to `url`, in the config alone.
    fn sign_in(url: &str) -> SubsonicAuth {
        crate::config::Config::persist(|c| {
            c.remote.enabled = true;
            c.remote.url = url.into();
            c.remote.username = "u".into();
            c.remote.password = "p".into();
        })
        .unwrap();
        crate::helpers::subsonic_auth(&crate::config::Config::cached()).unwrap()
    }

    #[test]
    fn a_late_answer_does_not_replace_the_next_sign_ins_profile() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        crate::config::set_config_dir(dir.path());
        let (asked, was_asked) = std::sync::mpsc::channel();
        let (answer, may_answer) = std::sync::mpsc::channel::<()>();
        let (slow, _) = serving("navidrome", 503, move || {
            let _ = asked.send(());
            let _ = may_answer.recv();
        });
        let last = sign_in(&slow);
        let asking = std::thread::spawn(move || for_auth(&last));
        was_asked.recv().unwrap();

        let next = sign_in(&unread_list("koan", 503).0);
        assert!(for_auth(&next).is_some());
        drop(answer);
        let late = asking.join().unwrap().unwrap();
        assert_eq!(late.kind.as_deref(), Some("navidrome"));
        assert_eq!(current().unwrap().kind.as_deref(), Some("koan"));
    }

    #[test]
    fn a_koan_server_whose_list_failed_still_links() {
        let (url, _) = unread_list("koan", 503);
        assert!(for_auth(&auth(&url)).unwrap().links());
    }

    #[test]
    fn a_list_that_keeps_failing_is_not_asked_for_on_every_call() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        crate::config::set_config_dir(dir.path());
        let (url, asked) = unread_list("navidrome", 503);
        let auth = sign_in(&url);
        for _ in 0..20 {
            assert!(for_auth(&auth).is_some());
        }
        let asked = asked.load(Ordering::SeqCst);
        assert!(asked < 20, "{asked} requests for twenty calls");
    }

    #[test]
    fn an_older_koan_server_still_links() {
        let old = ServerProfile {
            kind: Some("koan".into()),
            open_subsonic: true,
            ..Default::default()
        };
        assert!(old.links());
        assert!(!old.offers(DEVICES));
        let hub = ServerProfile {
            kind: Some("navidrome".into()),
            extensions: vec![(LINK.into(), vec![1]), (DEVICES.into(), vec![1])],
            ..Default::default()
        };
        assert!(hub.links() && hub.offers(DEVICES));
        assert!(!ServerProfile::default().links());
    }

    #[test]
    fn a_koan_server_before_0_90_keeps_no_ml_dsa_keys() {
        let keeps = |kind: &str, version: Option<&str>| {
            ServerProfile {
                kind: Some(kind.into()),
                version: version.map(Into::into),
                ..Default::default()
            }
            .keeps_device_keys()
        };
        for older in ["0.89.1", "0.89.2-main.4", "0.9.0"] {
            assert!(!keeps("koan", Some(older)), "{older}");
        }
        for newer in ["0.90.0", "0.90.0-main.1", "0.100.2", "1.0.0"] {
            assert!(keeps("koan", Some(newer)), "{newer}");
        }
        assert!(keeps("koan", None) && keeps("koan", Some("dev")));
        assert!(keeps("navidrome", Some("0.53.3")));
    }

    #[test]
    fn a_missing_feature_names_its_cause() {
        let koan = ServerProfile {
            kind: Some("koan".into()),
            ..Default::default()
        };
        let navidrome = ServerProfile {
            kind: Some("navidrome".into()),
            ..Default::default()
        };
        assert_eq!(
            lacking(Some(&koan), "invite people"),
            "this server is older than this app: update it to invite people"
        );
        assert_eq!(
            lacking(Some(&navidrome), "invite people"),
            "only a kōan server can invite people"
        );
        assert_eq!(
            lacking(Some(&ServerProfile::default()), "invite people"),
            "this server cannot invite people"
        );
        assert!(lacking(None, "invite people").starts_with("could not reach"));
    }
}
