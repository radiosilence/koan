//! The keys devices prove themselves with on the local network, without the
//! server in the room, and the list saying whose each one is.
//!
//! Each device signed in with an API key holds an ML-DSA-65 keypair (FIPS
//! 204), kept with its credentials in `config.local.toml` and made afresh at
//! each sign-in. A signature is needed here, and not a shared secret, because
//! devices of different accounts prove themselves to each other. ML-DSA-65 is
//! the parameter set NIST recommends by default, and stands against a quantum
//! computer, where Ed25519 does not. Every key says which algorithm it is for,
//! and any other than this one is not read, so no peer and no older list can
//! bring a weaker one back.
//!
//! A device's public key goes up the link (`deviceKey`), and the server sends
//! every device the account's keys, and those of devices shared with it
//! (`LinkCommand::DeviceKeys`), which are kept here so that the check works
//! with the server out of reach.
//!
//! TLS (`remote::nearby_tls`) proves that a peer holds the key it shows. Whose
//! it is takes the id the peer states as well: a peer is one of the account's
//! devices, or one shared with it, only when that id and that key are listed
//! together (`listed`). A key alone would not do, since another account can
//! register one of this account's public keys, which are no secret, under an
//! id of its own: RFC 9846, appendix F.9, calls it misbinding. The server
//! refuses that as a key is registered (`api_keys::set_device_key`), and can
//! hold two registered before it did.
//!
//! A device with no keypair presents one made for this run of the app, which
//! no list has, and is a stranger. So does one whose key the server has not
//! listed as its own yet: whoever saw the key on the network before then could
//! register it first, for another account.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};

use aws_lc_rs::encoding::AsDer as _;
use aws_lc_rs::signature::{ML_DSA_65, ML_DSA_65_SIGNING, ParsedPublicKey, PqdsaKeyPair};
use base64::Engine as _;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::config::{Config, ConfigError, RemoteConfig};
use crate::remote::link::LinkDeviceKey;
use crate::remote::nearby_tls::Identity;

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// A kept key list older than this is not trusted: it may hold a device
/// revoked while this one was away from the server.
const KEYS_TRUSTED_FOR: i64 = 30 * 24 * 60 * 60;

/// A fresh keypair, as kept in `remote.device_key`: base64 of its PKCS#8.
pub fn new_device_key() -> Option<String> {
    let pair = PqdsaKeyPair::generate(&ML_DSA_65_SIGNING).ok()?;
    Some(B64.encode(pair.to_pkcs8v1().ok()?.as_ref()))
}

/// The PKCS#8 in `kept`, if it is an ML-DSA-65 keypair's. PKCS#8 names the
/// algorithm, so an Ed25519 key, as devices had before, is not read as one.
fn pkcs8_from(kept: &str) -> Option<Vec<u8>> {
    let pkcs8 = B64.decode(kept).ok()?;
    PqdsaKeyPair::from_pkcs8(&ML_DSA_65_SIGNING, &pkcs8).ok()?;
    Some(pkcs8)
}

/// The keypair last read from the config, and what it was read from: reading
/// one works out the whole key from its seed.
static READ: Mutex<Option<(String, Arc<Identity>)>> = Mutex::new(None);

fn read(kept: &str) -> Option<Arc<Identity>> {
    let mut held = READ.lock();
    if let Some((from, identity)) = held.as_ref()
        && from == kept
    {
        return Some(identity.clone());
    }
    let identity = Arc::new(Identity::from_pkcs8(&pkcs8_from(kept)?)?);
    *held = Some((kept.to_owned(), identity.clone()));
    Some(identity)
}

/// This device's keypair, while it is signed in with an API key. One with
/// none, or with a key for another algorithm, is given one here, kept as a
/// sign-in would; the link registers it under the API key it already has.
fn device_key() -> Option<Arc<Identity>> {
    let cfg = Config::cached();
    if !signed_in(&cfg.remote) {
        return None;
    }
    if let Some(identity) = read(&cfg.remote.device_key) {
        return Some(identity);
    }
    // Asked at every message: a config that cannot be written is not tried
    // again until the next sign-in.
    if UNKEPT.load(Ordering::Relaxed) {
        return None;
    }
    if let Err(e) = keep_key(new_device_key()?) {
        log::warn!("proof: could not keep a device key: {e}");
    }
    let made = read(&Config::cached().remote.device_key);
    UNKEPT.store(made.is_none(), Ordering::Relaxed);
    made
}

/// A device key was made and could not be kept.
static UNKEPT: AtomicBool = AtomicBool::new(false);

/// What this device presents on the local network: its own keypair once the
/// server lists it as this device's, and until then one made for this run,
/// which proves nothing to anybody. `None` only if the system cannot give
/// random bytes.
pub(crate) fn identity() -> Option<Arc<Identity>> {
    static THROWAWAY: LazyLock<Option<Arc<Identity>>> = LazyLock::new(made_now);
    device_key()
        .filter(|me| {
            let id = crate::remote::devices::this_id();
            // However old the list: the key was registered by then, and is no
            // less this device's for the server having been away.
            with_account(|kept| registered(&kept.keys, id.as_deref(), &me.public))
        })
        .or_else(|| THROWAWAY.clone())
}

/// Whether the server lists `key` as the key of the account's device `id`, or
/// of any of its devices while this one has no id.
fn registered(keys: &[LinkDeviceKey], id: Option<&str>, key: &str) -> bool {
    keys.iter()
        .any(|k| k.owner.is_none() && k.key == key && id.is_none_or(|id| k.id == id))
}

/// A keypair nobody has seen, kept nowhere.
pub(crate) fn made_now() -> Option<Arc<Identity>> {
    Identity::from_pkcs8(&pkcs8_from(&new_device_key()?)?).map(Arc::new)
}

fn signed_in(remote: &RemoteConfig) -> bool {
    remote.enabled && !remote.api_key.is_empty()
}

/// Keep `made` as this device's key, if it is still signed in and has none.
/// Both are looked at under the config's lock, so that threads which each find
/// no key end up with the same one, and a sign-out in between leaves none.
fn keep_key(made: String) -> Result<(), ConfigError> {
    Config::persist(|files| {
        // The API key may come from the environment, which the files do not
        // show.
        let still = Config::load().is_ok_and(|now| signed_in(&now.remote));
        if still && pkcs8_from(&files.remote.device_key).is_none() {
            files.remote.device_key = made;
        }
    })
}

/// The public key the link registers: base64 of its SubjectPublicKeyInfo
/// (RFC 9881), which names the algorithm.
pub fn public_key() -> Option<String> {
    device_key().map(|identity| identity.public.clone())
}

/// Give this device a new keypair in place of the one with the public half
/// `refused`, which the server was sent and does not list: another account
/// has it registered, as when this device was moved to this account by an API
/// key written into its config or environment. Whether it did, for the caller
/// to link again.
///
/// Once a run: a server that keeps no key at all looks the same from here.
pub(crate) fn renew(refused: &str) -> bool {
    static RENEWED: AtomicBool = AtomicBool::new(false);
    if public_key().as_deref() != Some(refused) || RENEWED.swap(true, Ordering::Relaxed) {
        return false;
    }
    let Some(made) = new_device_key() else {
        return false;
    };
    let old = Config::cached().remote.device_key.clone();
    let mut changed = false;
    let kept = Config::persist(|files| {
        changed = files.remote.device_key == old;
        if changed {
            files.remote.device_key = made;
        }
    });
    if let Err(e) = kept {
        log::warn!("proof: could not keep a new device key: {e}");
        return false;
    }
    if changed {
        log::info!("proof: the server does not list this device's key; made another");
        crate::remote::nearby::recheck();
    }
    changed
}

/// A device's public key as [`public_key`] writes it, and nothing else: not
/// another algorithm's, another parameter set's, or the same key encoded
/// another way.
pub(crate) fn read_public_key(key: &str) -> Option<ParsedPublicKey> {
    let der = B64.decode(key).ok()?;
    let read = ParsedPublicKey::new(&ML_DSA_65, &der).ok()?;
    (read.as_der().ok()?.as_ref() == der).then_some(read)
}

/// Who a peer proved to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Peer {
    /// One of this account's devices.
    Own,
    /// A device another account shares with this one.
    Shared(String),
}

/// Who the peer is that states it is `id` and has proved it holds `key`: the
/// two must be listed together. A device id is the client's own choice, so
/// another account can list one of this account's ids as its own, and one with
/// an owner is a shared device, never this account's. Where the account has a
/// device of its own under the id, the id is that device's, and another
/// account's under it is nobody.
///
/// Asked each time it matters and not only as a connection opens, so that a
/// key revoked, and a list grown too old, end what an open one may do.
pub(crate) fn listed(id: &str, key: &str) -> Option<Peer> {
    with_kept(|keys| listed_in(keys, id, key))
}

fn listed_in(keys: &[LinkDeviceKey], id: &str, key: &str) -> Option<Peer> {
    let own = own_id_in(keys, id);
    let owners: Vec<_> = keys
        .iter()
        .filter(|k| k.id == id && k.key == key && k.owner.is_none() == own)
        .map(|k| k.owner.as_deref())
        .collect();
    if owners.contains(&None) {
        return Some(Peer::Own);
    }
    let owner = (*owners.first()?)?;
    // Two accounts sharing the one device: nothing here says whose it is.
    owners
        .iter()
        .all(|o| *o == Some(owner))
        .then(|| Peer::Shared(owner.to_owned()))
}

/// Whether the list has `key` at all, under whatever id.
pub(crate) fn lists_key(key: &str) -> bool {
    with_kept(|keys| keys.iter().any(|k| k.key == key))
}

/// Whether the list has a key for the device `id`.
pub(crate) fn lists_id(id: &str) -> bool {
    with_kept(|keys| keys.iter().any(|k| k.id == id))
}

/// Whether the list has a key for a device `id` of this account's own.
pub(crate) fn own_id(id: &str) -> bool {
    with_kept(|keys| own_id_in(keys, id))
}

fn own_id_in(keys: &[LinkDeviceKey], id: &str) -> bool {
    keys.iter().any(|k| k.id == id && k.owner.is_none())
}

// --- The kept key list ------------------------------------------------------

/// The account's device keys as the server last sent them, for the account
/// they were sent to, and when.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Kept {
    /// The server and account they are for (`account_of`): keys from one
    /// prove nothing for another, a second account signed in to the same
    /// server on this device included.
    account: Option<String>,
    at: i64,
    keys: Vec<LinkDeviceKey>,
}

/// Which account on which server `cfg` signs in to, as kept keys are tagged
/// with: the server's `library_fingerprint` and the username, compared as the
/// server compares it, exactly.
pub fn account_of(cfg: &Config) -> Option<String> {
    let server = crate::remote::link::library_fingerprint(cfg)?;
    Some(format!("{server}/{}", cfg.remote.username))
}

static KEPT: Mutex<Option<Kept>> = Mutex::new(None);

fn kept_path() -> std::path::PathBuf {
    crate::config::config_dir().join("device-keys.json")
}

/// Keep the key list the server just sent to the link signed in as
/// `account`, replacing the last whole: a key revoked is a key no longer
/// listed. Tagged with the link's account, not whoever is signed in now, so a
/// list that reaches a link still open for the last account is never taken
/// for the next one's.
pub fn keep(keys: Vec<LinkDeviceKey>, account: Option<String>) {
    let kept = Kept {
        account,
        at: crate::clock::unix_secs(),
        keys,
    };
    if let Ok(json) = serde_json::to_string(&kept) {
        let _ = std::fs::write(kept_path(), json);
    }
    *KEPT.lock() = Some(kept);
    crate::remote::nearby::recheck();
}

/// Ask `f` of the keys to check a peer against: the last list kept for the
/// server this device is signed in to, while it is recent enough to trust.
fn with_kept<T>(f: impl FnOnce(&[LinkDeviceKey]) -> T) -> T {
    with_account(|kept| f(trusted(kept, crate::clock::unix_secs())))
}

/// Ask `f` of the last list kept for the account this device is signed in to,
/// however old: empty without one.
fn with_account<T>(f: impl FnOnce(&Kept) -> T) -> T {
    let account = account_of(&Config::cached());
    let mut held = KEPT.lock();
    let kept = held.get_or_insert_with(|| {
        std::fs::read_to_string(kept_path())
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    });
    match kept.is_for(account.as_deref()) {
        true => f(kept),
        false => f(&Kept::default()),
    }
}

impl Kept {
    fn is_for(&self, account: Option<&str>) -> bool {
        account.is_some() && self.account.as_deref() == account
    }
}

fn trusted(kept: &Kept, now: i64) -> &[LinkDeviceKey] {
    if now - kept.at > KEYS_TRUSTED_FOR {
        return &[];
    }
    &kept.keys
}

/// As if the list had been kept `secs` earlier than it was.
#[cfg(test)]
pub(crate) fn age(secs: i64) {
    KEPT.lock().as_mut().unwrap().at -= secs;
}

/// Forget the kept keys: at sign-in and sign-out, so another account signed
/// in here never checks peers against the last one's devices. This device's
/// own keypair goes with them.
pub fn forget() {
    *READ.lock() = None;
    UNKEPT.store(false, Ordering::Relaxed);
    *KEPT.lock() = Some(Kept::default());
    let _ = std::fs::remove_file(kept_path());
    crate::remote::nearby::recheck();
}

#[cfg(test)]
mod tests {
    use aws_lc_rs::signature::KeyPair as _;

    use super::*;

    /// `pair`'s public half, as devices are sent it.
    fn published(pair: &PqdsaKeyPair) -> String {
        B64.encode(pair.public_key().as_der().unwrap().as_ref())
    }

    /// A keypair as devices had before ML-DSA: what the config kept, and the
    /// public key as it was registered.
    fn ed25519() -> (String, String) {
        use ring::signature::{Ed25519KeyPair, KeyPair as _};
        let der = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(der.as_ref()).unwrap();
        (
            B64.encode(der.as_ref()),
            B64.encode(pair.public_key().as_ref()),
        )
    }

    fn key(id: &str, public: &str, owner: Option<&str>) -> LinkDeviceKey {
        LinkDeviceKey {
            id: id.into(),
            key: public.into(),
            owner: owner.map(Into::into),
        }
    }

    #[test]
    fn a_key_is_kept_only_while_signed_in_and_without_one() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        crate::config::set_config_dir(dir.path());
        let (made, other) = (new_device_key().unwrap(), new_device_key().unwrap());
        let kept = |enabled, api_key: &str, device_key: &str| {
            Config::persist(|c| {
                c.remote.enabled = enabled;
                c.remote.api_key = api_key.into();
                c.remote.device_key = device_key.into();
            })
            .unwrap();
            keep_key(made.clone()).unwrap();
            Config::cached().remote.device_key.clone()
        };
        assert_eq!(kept(true, "key", ""), made);
        assert_eq!(kept(true, "key", "an older kind"), made);
        assert_eq!(kept(true, "key", &other), other);
        // Signed out since the key was made.
        assert_eq!(kept(false, "key", ""), "");
        assert_eq!(kept(true, "", ""), "");
    }

    /// In a process of its own, since the environment is read there: changing
    /// this one's would race every other test that reads it.
    #[test]
    fn a_device_signed_in_from_the_environment_keeps_a_key() {
        let dir = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "remote::proof::tests::signed_in_from_the_environment_child",
                "--ignored",
                "--quiet",
            ])
            .env("KOAN_CONFIG_DIR", dir.path())
            .env("KOAN_REMOTE__API_KEY", "from-the-environment")
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    #[ignore = "run by a_device_signed_in_from_the_environment_keeps_a_key"]
    fn signed_in_from_the_environment_child() {
        let enabled = |on| Config::persist(|c| c.remote.enabled = on).unwrap();
        assert_eq!(public_key(), None);
        enabled(true);
        let key = public_key().unwrap();
        assert_eq!(public_key(), Some(key));
        // The key is on disk for the next run, and the API key is not.
        let files = std::fs::read_dir(crate::config::config_dir()).unwrap();
        let written: String = files
            .filter_map(|f| std::fs::read_to_string(f.unwrap().path()).ok())
            .collect();
        assert!(written.contains(&Config::cached().remote.device_key));
        assert!(!written.contains("from-the-environment"));

        // Signed out since one was made.
        let made = new_device_key().unwrap();
        Config::persist(|c| {
            c.remote.enabled = false;
            c.remote.device_key = String::new();
        })
        .unwrap();
        keep_key(made).unwrap();
        assert_eq!(Config::cached().remote.device_key, "");
    }

    /// RFC 9881 Appendix C: the public key as devices publish one, a
    /// certificate it signed, and the private key, which is the seed 00 to 1f,
    /// as a device keeps one.
    #[test]
    fn rfc_9881_examples() {
        let file = include_str!("testdata/rfc9881-ml-dsa-65.txt");
        let block = |kind: &str| -> String {
            let (begin, end) = (
                format!("-----BEGIN {kind}-----"),
                format!("-----END {kind}-----"),
            );
            let from = file.split_once(&begin).unwrap().1;
            from.split_once(&end)
                .unwrap()
                .0
                .split_whitespace()
                .collect()
        };
        let public = block("PUBLIC KEY");
        let key = read_public_key(&public).unwrap();

        // SEQUENCE { the part signed, an algorithm, a bit string }, each long
        // enough to have a two-byte length.
        let certificate = B64.decode(block("CERTIFICATE")).unwrap();
        let length = u16::from_be_bytes([certificate[6], certificate[7]]) as usize;
        let signed = &certificate[4..8 + length];
        let signature = &certificate[certificate.len() - ML_DSA_65_SIGNING.signature_len()..];
        assert!(key.verify_sig(signed, signature).is_ok());
        assert!(key.verify_sig(&signed[1..], signature).is_err());

        let seed: Vec<u8> = (0..32).collect();
        let pair = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &seed).unwrap();
        assert_eq!(published(&pair), public);
        // C.1.2.1: PKCS#8 with the seed alone, tagged [0].
        let head = [
            0x30, 0x34, 0x02, 0x01, 0x00, 0x30, 0x0b, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65,
            0x03, 0x04, 0x03, 0x12, 0x04, 0x22, 0x80, 0x20,
        ];
        let kept = B64.encode([&head[..], &seed].concat());
        assert_eq!(read(&kept).unwrap().public, public);
        assert_eq!(B64.encode(pair.to_pkcs8v1().unwrap().as_ref()), kept);
    }

    #[test]
    fn a_peer_is_who_its_id_and_key_are_listed_as_together() {
        let keys = [
            key("phone", "PHONE", None),
            key("mac", "MAC", None),
            // kim's device, with an id this account uses too.
            key("phone", "KIM", Some("kim")),
        ];
        let who = |id, k| listed_in(&keys, id, k);
        assert_eq!(who("phone", "PHONE"), Some(Peer::Own));
        assert_eq!(who("phone", "KIM"), None);
        // kim's, where this account has none of its own under the id.
        assert_eq!(
            listed_in(&keys[1..], "phone", "KIM"),
            Some(Peer::Shared("kim".into()))
        );
        // Each is listed, and not together.
        assert_eq!(who("mac", "PHONE"), None);
        assert_eq!(who("mac", "KIM"), None);
        // Neither, and one of them.
        assert_eq!(who("tv", "TV"), None);
        assert_eq!(who("phone", "TV"), None);
        assert_eq!(who("tv", "PHONE"), None);
    }

    /// kim registers the phone's public key, which is no secret, as a device
    /// of kim's: under an id of its own, or under the phone's.
    #[test]
    fn a_key_two_accounts_list_is_never_taken_for_the_wrong_ones() {
        let other_id = [
            key("evil", "PHONE", Some("kim")),
            key("phone", "PHONE", None),
        ];
        assert_eq!(listed_in(&other_id, "phone", "PHONE"), Some(Peer::Own));
        let same_id = [
            key("phone", "PHONE", Some("kim")),
            key("phone", "PHONE", None),
        ];
        assert_eq!(listed_in(&same_id, "phone", "PHONE"), Some(Peer::Own));
        // Shared by both: whose request it is cannot be told, so nobody's.
        let shared = [
            key("phone", "PHONE", Some("kim")),
            key("phone", "PHONE", Some("lee")),
        ];
        assert_eq!(listed_in(&shared, "phone", "PHONE"), None);
    }

    /// Another of the account's devices can have this one's key, as one set up
    /// from a copy of its config does.
    #[test]
    fn a_key_is_registered_under_this_devices_own_id() {
        let keys = [key("phone", "KEY", None), key("mac", "KIM", Some("kim"))];
        assert!(registered(&keys, Some("phone"), "KEY"));
        assert!(!registered(&keys, Some("mac"), "KEY"));
        assert!(!registered(&keys, Some("mac"), "KIM"));
        assert!(registered(&keys, None, "KEY") && !registered(&keys, None, "KIM"));
    }

    #[test]
    fn a_public_key_is_read_only_as_it_is_published() {
        use aws_lc_rs::signature::{ML_DSA_44_SIGNING, ML_DSA_87_SIGNING};

        let pair = PqdsaKeyPair::generate(&ML_DSA_65_SIGNING).unwrap();
        let public = published(&pair);
        assert_eq!(
            read_public_key(&public).unwrap().as_ref(),
            B64.decode(&public).unwrap()
        );
        let der = B64.decode(&public).unwrap();
        assert_eq!(der.len(), 1974);
        // The bare key, which says nothing of its algorithm.
        assert!(read_public_key(&B64.encode(pair.public_key().as_ref())).is_none());
        // Cut short, and with a byte more.
        assert!(read_public_key(&B64.encode(&der[..der.len() - 1])).is_none());
        assert!(read_public_key(&B64.encode([&der[..], &[0]].concat())).is_none());
        // Another parameter set's key.
        for set in [&ML_DSA_44_SIGNING, &ML_DSA_87_SIGNING] {
            let other = PqdsaKeyPair::generate(set).unwrap();
            assert!(read_public_key(&published(&other)).is_none());
        }
        // This key under the name of another set: the last byte of the OID.
        let mut renamed = der.clone();
        assert_eq!(renamed[16], 18, "id-ml-dsa-65");
        renamed[16] = 17;
        assert!(read_public_key(&B64.encode(&renamed)).is_none());
        for not_a_key in [String::new(), "not base64!".into(), ed25519().1] {
            assert!(read_public_key(&not_a_key).is_none());
        }
    }

    /// A device signed in with an Ed25519 key is given an ML-DSA one the
    /// first time it is asked for, once, and stays signed in.
    #[test]
    fn an_ed25519_keypair_is_replaced_and_the_sign_in_kept() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        crate::config::set_config_dir(dir.path());
        let (old, _) = ed25519();
        Config::persist(|c| {
            c.remote.enabled = true;
            c.remote.url = "http://koan.test".into();
            c.remote.username = "jo".into();
            c.remote.api_key = "k".into();
            c.remote.device_key = old.clone();
        })
        .unwrap();
        let made: Vec<_> = std::thread::scope(|s| {
            let threads: Vec<_> = (0..4).map(|_| s.spawn(|| public_key().unwrap())).collect();
            threads.into_iter().map(|t| t.join().unwrap()).collect()
        });
        assert!(read_public_key(&made[0]).is_some());
        assert!(made.iter().all(|k| *k == made[0]), "one key between them");
        let cfg = Config::cached();
        assert_ne!(cfg.remote.device_key, old);
        assert_eq!(cfg.remote.api_key, "k");
        assert_eq!(public_key().unwrap(), made[0], "and it is kept");

        // Presented once the server lists it as this account's, and until
        // then the key of a stranger.
        let account = account_of(&cfg);
        let list = |keys| keep(keys, account.clone());
        let presented = || identity().unwrap().public.clone();
        let throwaway = presented();
        assert!(read_public_key(&throwaway).is_some() && throwaway != made[0]);
        list(vec![key("mac", &made[0], Some("kim"))]);
        assert_eq!(presented(), throwaway, "registered by another account");
        list(vec![key("mac", "another key", None)]);
        assert_eq!(presented(), throwaway, "the last key it had");
        list(vec![key("mac", &made[0], None)]);
        assert_eq!(presented(), made[0]);
        age(KEYS_TRUSTED_FOR + 1);
        assert_eq!(presented(), made[0], "the server long out of reach");
        keep(
            vec![key("mac", &made[0], None)],
            Some("elsewhere/jo".into()),
        );
        assert_eq!(presented(), throwaway, "another server's list");

        // The server lists another key than the one sent: replaced once, and
        // only while it is still the one in use.
        assert!(!renew("a key from the last sign-in"));
        assert!(renew(&made[0]));
        let fresh = public_key().unwrap();
        assert_ne!(fresh, made[0]);
        assert_eq!(presented(), throwaway, "not listed yet");
        assert!(!renew(&fresh), "once a run");
        assert_eq!(public_key().unwrap(), fresh);

        // Signed out: a key of no account's, the same one until the app quits.
        Config::persist(|c| c.remote.enabled = false).unwrap();
        forget();
        assert_eq!(public_key(), None);
        let stranger = identity().unwrap().public.clone();
        assert_ne!(stranger, fresh);
        assert_eq!(identity().unwrap().public, stranger);
    }

    /// jo signs out and kim signs in, and a key list reaches the link still
    /// open as jo: kept as jo's, it proves nothing for kim.
    #[test]
    fn keys_from_the_last_accounts_link_prove_nothing_for_the_next() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        crate::config::set_config_dir(dir.path());
        let sign_in = |user: &str| {
            Config::persist(|c| {
                c.remote.enabled = true;
                c.remote.url = "http://koan.test".into();
                c.remote.username = user.into();
                c.remote.api_key = "k".into();
            })
            .unwrap();
        };
        sign_in("jo");
        let jo = account_of(&Config::cached());
        sign_in("kim");
        keep(vec![key("phone", "K", None)], jo);
        assert_eq!(listed("phone", "K"), None, "jo's link, kim signed in");
        keep(vec![key("phone", "K", None)], account_of(&Config::cached()));
        assert_eq!(listed("phone", "K"), Some(Peer::Own), "kim's own link");
        assert!(lists_key("K") && lists_id("phone"));
        forget();
        assert_eq!(listed("phone", "K"), None);
        assert!(!lists_key("K") && !lists_id("phone"));
    }

    #[test]
    fn kept_keys_hold_for_their_account_and_a_month() {
        let cfg = |url: &str, user: &str| {
            let mut c = Config::default();
            c.remote.enabled = true;
            c.remote.url = url.into();
            c.remote.username = user.into();
            c.remote.api_key = "k".into();
            account_of(&c)
        };
        let jo = cfg("http://koan.test", "jo");
        let kept = Kept {
            account: jo.clone(),
            at: 1_000_000,
            keys: vec![key("phone", "K", None)],
        };
        let is_for = |url, user| kept.is_for(cfg(url, user).as_deref());
        assert!(is_for("http://koan.test", "jo"));
        assert!(
            is_for("http://KOAN.test/", "jo"),
            "the same server, spelt differently"
        );
        assert!(
            !is_for("http://koan.test", "Jo"),
            "usernames are matched exactly, as the server matches them"
        );
        assert!(!is_for("http://koan.test", "kim"), "another account");
        assert!(!is_for("http://other.test", "jo"), "another server");
        assert!(!kept.is_for(None), "signed out");
        assert!(!Kept::default().is_for(None), "and with nothing kept");
        assert_eq!(trusted(&kept, 1_000_000 + 60).len(), 1);
        assert!(
            trusted(&kept, 1_000_000 + KEYS_TRUSTED_FOR + 1).is_empty(),
            "too old"
        );
    }
}
