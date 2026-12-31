//! Devices proving on the local network that they are the account's own,
//! without the server in the room.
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
//! A nearby connection proves both ends: the listening end's `Hello` carries
//! a nonce, the dialling end answers with its own and a signature over both,
//! and the listening end signs back. Both signatures name both devices, both
//! nonces and which end made them, so a recorded handshake fails against a
//! fresh nonce and one end's signature cannot be passed off as the other's.
//! Nearby connections are not encrypted, so every command after a proven
//! handshake is signed too, over the handshake and a sequence number: one
//! slipped into the stream, replayed, or taken from another session is
//! refused. So are the listening end's reports back (acks, state, levels),
//! when both ends sign them: each says so by the mark on its nonce, which
//! both signatures cover, so the mark cannot be stripped to have reports
//! taken unsigned without the handshake failing. Each signature is 4.4 KB as
//! it is sent.
//!
//! A peer that proves nothing, because it is older, signed out, or on another
//! server, is classed as it always was.

use std::sync::Arc;

use aws_lc_rs::encoding::AsDer as _;
use aws_lc_rs::signature::{
    KeyPair as _, ML_DSA_65, ML_DSA_65_SIGNING, ParsedPublicKey, PqdsaKeyPair,
};
use base64::Engine as _;
use parking_lot::Mutex;
use ring::rand::SecureRandom as _;
use serde::{Deserialize, Serialize};

use crate::config::{Config, ConfigError, RemoteConfig};
use crate::remote::link::LinkDeviceKey;

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// A kept key list older than this is not trusted: it may hold a device
/// revoked while this one was away from the server.
const KEYS_TRUSTED_FOR: i64 = 30 * 24 * 60 * 60;

const DIAL: &str = "koan-nearby-v1 dial";
const LISTEN: &str = "koan-nearby-v1 listen";
const SESSION: &str = "koan-nearby-v1 session";
const COMMAND: &str = "koan-nearby-v1 command";
const REPORT: &str = "koan-nearby-v1 report";

/// Begins the nonce of a device that signs its reports and checks the other
/// end's. A device that predates it reads the nonce as any other.
const SIGNS_REPORTS: &str = "reports.";

/// A fresh keypair, as kept in `remote.device_key`: base64 of its PKCS#8.
pub fn new_device_key() -> Option<String> {
    let pair = PqdsaKeyPair::generate(&ML_DSA_65_SIGNING).ok()?;
    Some(B64.encode(pair.to_pkcs8v1().ok()?.as_ref()))
}

/// The keypair in `kept`. PKCS#8 names the algorithm, so an Ed25519 key, as
/// devices had before, is not read as one.
fn keypair_from(kept: &str) -> Option<PqdsaKeyPair> {
    let pkcs8 = B64.decode(kept).ok()?;
    PqdsaKeyPair::from_pkcs8(&ML_DSA_65_SIGNING, &pkcs8).ok()
}

/// The keypair last read from the config, and what it was read from: reading
/// one works out the whole key from its seed, and levels are signed at the
/// display's rate.
static READ: Mutex<Option<(String, Arc<PqdsaKeyPair>)>> = Mutex::new(None);

fn read(kept: &str) -> Option<Arc<PqdsaKeyPair>> {
    let mut held = READ.lock();
    if let Some((from, pair)) = held.as_ref()
        && from == kept
    {
        return Some(pair.clone());
    }
    let pair = Arc::new(keypair_from(kept)?);
    *held = Some((kept.to_owned(), pair.clone()));
    Some(pair)
}

/// This device's keypair, while it is signed in with an API key. One with
/// none, or with a key for another algorithm, is given one here, kept as a
/// sign-in would; the link registers it under the API key it already has.
fn keypair() -> Option<Arc<PqdsaKeyPair>> {
    let cfg = Config::cached();
    if !signed_in(&cfg.remote) {
        return None;
    }
    if let Some(pair) = read(&cfg.remote.device_key) {
        return Some(pair);
    }
    if let Err(e) = keep_key(new_device_key()?) {
        log::warn!("proof: could not keep a device key: {e}");
        return None;
    }
    read(&Config::cached().remote.device_key)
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
        if still && keypair_from(&files.remote.device_key).is_none() {
            files.remote.device_key = made;
        }
    })
}

/// `pair`'s public half as devices are sent it: base64 of its
/// SubjectPublicKeyInfo (RFC 9881), which names the algorithm.
fn published(pair: &PqdsaKeyPair) -> Option<String> {
    Some(B64.encode(pair.public_key().as_der().ok()?.as_ref()))
}

/// The public key the link registers, base64.
pub fn public_key() -> Option<String> {
    keypair().and_then(|pair| published(&pair))
}

/// A device's public key as [`public_key`] writes it, and nothing else: not
/// another algorithm's, another parameter set's, or the same key encoded
/// another way.
pub(crate) fn read_public_key(key: &str) -> Option<ParsedPublicKey> {
    let der = B64.decode(key).ok()?;
    let read = ParsedPublicKey::new(&ML_DSA_65, &der).ok()?;
    (read.as_der().ok()?.as_ref() == der).then_some(read)
}

/// A fresh nonce: base64 of 32 random bytes, marked as this device's
/// (`SIGNS_REPORTS`). `None` if the system cannot give random bytes: a nonce
/// that is not fresh would let a recorded handshake, and the commands signed
/// after it, be replayed, so without one nothing is proven.
pub fn nonce() -> Option<String> {
    let mut bytes = [0u8; 32];
    ring::rand::SystemRandom::new().fill(&mut bytes).ok()?;
    Some(format!("{SIGNS_REPORTS}{}", B64.encode(bytes)))
}

/// Whether both ends of the handshake over these nonces sign reports.
pub fn signs_reports(listen_nonce: &str, dial_nonce: &str) -> bool {
    listen_nonce.starts_with(SIGNS_REPORTS) && dial_nonce.starts_with(SIGNS_REPORTS)
}

/// `label` and each field, each preceded by its length, so no two lists of
/// fields read the same.
fn message(label: &str, fields: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    for field in std::iter::once(label.as_bytes()).chain(fields.iter().copied()) {
        out.extend_from_slice(&(field.len() as u32).to_be_bytes());
        out.extend_from_slice(field);
    }
    out
}

/// What the dialling end signs: it, the device it dialled, and both nonces.
fn dial_message(listener: &str, dialer: &str, listen_nonce: &str, dial_nonce: &str) -> Vec<u8> {
    message(
        DIAL,
        &[
            listener.as_bytes(),
            dialer.as_bytes(),
            listen_nonce.as_bytes(),
            dial_nonce.as_bytes(),
        ],
    )
}

/// What the listening end signs: the same, from its side, and whether it
/// took the dialler for the account's or a shared device.
fn listen_message(
    dialer: &str,
    listener: &str,
    dial_nonce: &str,
    listen_nonce: &str,
    verified: bool,
) -> Vec<u8> {
    message(
        LISTEN,
        &[
            dialer.as_bytes(),
            listener.as_bytes(),
            dial_nonce.as_bytes(),
            listen_nonce.as_bytes(),
            &[verified as u8],
        ],
    )
}

fn sign(pair: &PqdsaKeyPair, msg: &[u8]) -> Option<String> {
    let mut sig = vec![0; ML_DSA_65_SIGNING.signature_len()];
    let len = pair.sign(msg, &mut sig).ok()?;
    Some(B64.encode(&sig[..len]))
}

/// The dialling end's signature, or `None` with no keypair.
pub fn sign_dial(
    listener: &str,
    dialer: &str,
    listen_nonce: &str,
    dial_nonce: &str,
) -> Option<String> {
    let pair = keypair()?;
    sign(
        &pair,
        &dial_message(listener, dialer, listen_nonce, dial_nonce),
    )
}

/// The listening end's signature, or `None` with no keypair.
pub fn sign_listen(
    dialer: &str,
    listener: &str,
    dial_nonce: &str,
    listen_nonce: &str,
    verified: bool,
) -> Option<String> {
    let pair = keypair()?;
    sign(
        &pair,
        &listen_message(dialer, listener, dial_nonce, listen_nonce, verified),
    )
}

/// Who a peer proved to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Peer {
    /// One of this account's devices.
    Own,
    /// A device another account shares with this one.
    Shared(String),
}

/// A peer that proved itself: who, and the key it proved with, which its
/// signed commands are checked against.
#[derive(Debug, Clone)]
pub struct Proven {
    pub peer: Peer,
    key: ParsedPublicKey,
}

/// The peer claiming `id` that signed `msg` with `sig`, by the keys `keys`
/// lists for it. A device id is the client's own choice, so another account
/// can list one of this account's ids as its own: every key for the id is
/// tried, and one with an owner proves a shared device, never this account's.
fn verify_with(keys: &[LinkDeviceKey], id: &str, msg: &[u8], sig: &str) -> Option<Proven> {
    let sig = B64.decode(sig).ok()?;
    keys.iter().filter(|k| k.id == id).find_map(|k| {
        let key = read_public_key(&k.key)?;
        key.verify_sig(msg, &sig).ok()?;
        Some(Proven {
            peer: match &k.owner {
                None => Peer::Own,
                Some(owner) => Peer::Shared(owner.clone()),
            },
            key,
        })
    })
}

/// Whether the dialler `dialer` proved itself to this listener.
pub fn verify_dial(
    listener: &str,
    dialer: &str,
    listen_nonce: &str,
    dial_nonce: &str,
    sig: &str,
) -> Option<Proven> {
    verify_with(
        &kept(),
        dialer,
        &dial_message(listener, dialer, listen_nonce, dial_nonce),
        sig,
    )
}

/// Whether the listener `listener` proved itself to this dialler.
pub fn verify_listen(
    dialer: &str,
    listener: &str,
    dial_nonce: &str,
    listen_nonce: &str,
    verified: bool,
    sig: &str,
) -> Option<Proven> {
    verify_with(
        &kept(),
        listener,
        &listen_message(dialer, listener, dial_nonce, listen_nonce, verified),
        sig,
    )
}

/// The signed half of a proven connection, one way: what binds each message
/// (a command, or a report) to this connection and puts it in order.
pub struct Session {
    transcript: [u8; 32],
    /// What the messages are, so one kind is never taken for the other.
    label: &'static str,
    /// The sender's: the last sequence number signed. The receiver's: the
    /// last accepted.
    seq: u64,
}

impl Session {
    /// The session for the dialler's commands, as both ends compute it from
    /// the handshake.
    pub fn new(listener: &str, dialer: &str, listen_nonce: &str, dial_nonce: &str) -> Self {
        Self::of(COMMAND, listener, dialer, listen_nonce, dial_nonce)
    }

    /// The session for the listener's reports.
    pub fn reports(listener: &str, dialer: &str, listen_nonce: &str, dial_nonce: &str) -> Self {
        Self::of(REPORT, listener, dialer, listen_nonce, dial_nonce)
    }

    fn of(
        label: &'static str,
        listener: &str,
        dialer: &str,
        listen_nonce: &str,
        dial_nonce: &str,
    ) -> Self {
        let digest = ring::digest::digest(
            &ring::digest::SHA256,
            &message(
                SESSION,
                &[
                    listener.as_bytes(),
                    dialer.as_bytes(),
                    listen_nonce.as_bytes(),
                    dial_nonce.as_bytes(),
                ],
            ),
        );
        let mut transcript = [0u8; 32];
        transcript.copy_from_slice(digest.as_ref());
        Self {
            transcript,
            label,
            seq: 0,
        }
    }

    fn signed_message(&self, seq: u64, text: &str) -> Vec<u8> {
        message(
            self.label,
            &[&self.transcript, &seq.to_be_bytes(), text.as_bytes()],
        )
    }

    /// Sign `text` (a command's or report's JSON) as the next in this
    /// session. `None` with no keypair.
    pub fn sign(&mut self, text: &str) -> Option<(u64, String)> {
        let pair = keypair()?;
        self.sign_with(&pair, text)
    }

    fn sign_with(&mut self, pair: &PqdsaKeyPair, text: &str) -> Option<(u64, String)> {
        self.seq += 1;
        let sig = sign(pair, &self.signed_message(self.seq, text))?;
        Some((self.seq, sig))
    }

    /// Whether `text` was signed by `by` for this session, later in it than
    /// anything accepted so far. Accepting it moves the session on.
    pub fn accept(&mut self, by: &Proven, seq: u64, sig: &str, text: &str) -> bool {
        if seq <= self.seq {
            return false;
        }
        let Ok(sig) = B64.decode(sig) else {
            return false;
        };
        let ok = by
            .key
            .verify_sig(&self.signed_message(seq, text), &sig)
            .is_ok();
        if ok {
            self.seq = seq;
        }
        ok
    }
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
}

/// The keys to check a peer against: the last list kept for the server this
/// device is signed in to, while it is recent enough to trust.
fn kept() -> Vec<LinkDeviceKey> {
    let mut held = KEPT.lock();
    if held.is_none() {
        *held = std::fs::read_to_string(kept_path())
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok());
    }
    let Some(kept) = held.as_ref() else {
        return Vec::new();
    };
    let account = account_of(&Config::cached());
    trusted(kept, account.as_deref(), crate::clock::unix_secs())
}

fn trusted(kept: &Kept, account: Option<&str>, now: i64) -> Vec<LinkDeviceKey> {
    if account.is_none() || kept.account.as_deref() != account || now - kept.at > KEYS_TRUSTED_FOR {
        return Vec::new();
    }
    kept.keys.clone()
}

/// Forget the kept keys: at sign-in and sign-out, so another account signed
/// in here never checks peers against the last one's devices. This device's
/// own keypair goes with them.
pub fn forget() {
    *READ.lock() = None;
    *KEPT.lock() = Some(Kept::default());
    let _ = std::fs::remove_file(kept_path());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> (PqdsaKeyPair, String) {
        let made = new_device_key().unwrap();
        let pair = keypair_from(&made).unwrap();
        let public = published(&pair).unwrap();
        (pair, public)
    }

    fn sign(pair: &PqdsaKeyPair, msg: &[u8]) -> String {
        super::sign(pair, msg).unwrap()
    }

    /// A keypair as devices had before ML-DSA: what the config kept, the
    /// public key as it was registered, and the pair to sign with.
    fn ed25519() -> (String, String, ring::signature::Ed25519KeyPair) {
        use ring::signature::{Ed25519KeyPair, KeyPair as _};
        let der = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(der.as_ref()).unwrap();
        let public = B64.encode(pair.public_key().as_ref());
        (B64.encode(der.as_ref()), public, pair)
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
        assert_eq!(published(&pair).unwrap(), public);
        // C.1.2.1: PKCS#8 with the seed alone, tagged [0].
        let head = [
            0x30, 0x34, 0x02, 0x01, 0x00, 0x30, 0x0b, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65,
            0x03, 0x04, 0x03, 0x12, 0x04, 0x22, 0x80, 0x20,
        ];
        let kept = B64.encode([&head[..], &seed].concat());
        assert_eq!(published(&keypair_from(&kept).unwrap()).unwrap(), public);
        assert_eq!(B64.encode(pair.to_pkcs8v1().unwrap().as_ref()), kept);
    }

    #[test]
    fn a_dialler_proves_itself_with_its_own_key_only() {
        let (phone, phone_pub) = pair();
        let (thief, thief_pub) = pair();
        let keys = vec![key("phone", &phone_pub, None)];
        let msg = dial_message("mac", "phone", "nl", "nd");
        let proven = verify_with(&keys, "phone", &msg, &sign(&phone, &msg)).unwrap();
        assert_eq!(proven.peer, Peer::Own);
        // Another key, an id not listed, a damaged signature.
        assert!(verify_with(&keys, "phone", &msg, &sign(&thief, &msg)).is_none());
        assert!(
            verify_with(
                &[key("x", &thief_pub, None)],
                "phone",
                &msg,
                &sign(&thief, &msg)
            )
            .is_none()
        );
        assert!(verify_with(&keys, "phone", &msg, "AAAA").is_none());
        assert!(verify_with(&keys, "phone", &msg, "not base64!").is_none());
    }

    #[test]
    fn a_recorded_handshake_fails_against_a_fresh_nonce() {
        let (phone, phone_pub) = pair();
        let keys = vec![key("phone", &phone_pub, None)];
        let recorded = sign(&phone, &dial_message("mac", "phone", "old", "nd"));
        let fresh = dial_message("mac", "phone", "new", "nd");
        assert!(verify_with(&keys, "phone", &fresh, &recorded).is_none());
        // Nor is it good for another listener.
        let elsewhere = dial_message("tv", "phone", "old", "nd");
        assert!(verify_with(&keys, "phone", &elsewhere, &recorded).is_none());
    }

    #[test]
    fn one_ends_signature_cannot_pass_as_the_others() {
        let (mac, mac_pub) = pair();
        let keys = vec![key("mac", &mac_pub, None)];
        // The Mac, listening, signed this for a phone dialling it; replayed
        // to the phone listening, with the Mac's id as the dialler, it fails.
        let listened = sign(&mac, &listen_message("phone", "mac", "nd", "nl", true));
        let as_dial = dial_message("phone", "mac", "nd", "nl");
        assert!(verify_with(&keys, "mac", &as_dial, &listened).is_none());
    }

    /// Another account can list one of this account's device ids as its own
    /// and share it. Its key proves a shared device, never this account's.
    #[test]
    fn a_key_with_an_owner_never_proves_an_own_device() {
        let (own, own_pub) = pair();
        let (theirs, theirs_pub) = pair();
        let keys = vec![
            key("phone", &own_pub, None),
            key("phone", &theirs_pub, Some("kim")),
        ];
        let msg = dial_message("mac", "phone", "nl", "nd");
        assert_eq!(
            verify_with(&keys, "phone", &msg, &sign(&theirs, &msg))
                .unwrap()
                .peer,
            Peer::Shared("kim".into())
        );
        assert_eq!(
            verify_with(&keys, "phone", &msg, &sign(&own, &msg))
                .unwrap()
                .peer,
            Peer::Own
        );
    }

    #[test]
    fn a_public_key_is_read_only_as_it_is_published() {
        use aws_lc_rs::signature::{ML_DSA_44_SIGNING, ML_DSA_87_SIGNING};

        let (pair, public) = pair();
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
            assert!(read_public_key(&published(&other).unwrap()).is_none());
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

    /// A key list from before ML-DSA, kept or still in the server's database,
    /// lets nobody in, though the signature is that key's.
    #[test]
    fn an_ed25519_key_proves_nothing() {
        let (_, public, old) = ed25519();
        let msg = dial_message("mac", "phone", "nl", "nd");
        let sig = B64.encode(old.sign(&msg).as_ref());
        assert!(verify_with(&[key("phone", &public, None)], "phone", &msg, &sig).is_none());
        // Nor does its signature pass beside the key the phone has now.
        let (new, new_public) = pair();
        let both = [key("phone", &public, None), key("phone", &new_public, None)];
        assert!(verify_with(&both, "phone", &msg, &sig).is_none());
        assert!(verify_with(&both, "phone", &msg, &sign(&new, &msg)).is_some());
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
        let (old, _, _) = ed25519();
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
        forget();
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
        assert!(kept().is_empty(), "jo's link, kim signed in");
        keep(vec![key("phone", "K", None)], account_of(&Config::cached()));
        assert_eq!(kept().len(), 1, "kim's own link");
        forget();
        assert!(kept().is_empty());
    }

    #[test]
    fn signed_commands_are_bound_to_their_session_and_order() {
        let (phone, phone_pub) = pair();
        let keys = vec![key("phone", &phone_pub, None)];
        let msg = dial_message("mac", "phone", "nl", "nd");
        let proven = verify_with(&keys, "phone", &msg, &sign(&phone, &msg)).unwrap();

        let mut sending = Session::new("mac", "phone", "nl", "nd");
        let mut receiving = Session::new("mac", "phone", "nl", "nd");
        let (s1, sig1) = sending.sign_with(&phone, r#"{"type":"pause"}"#).unwrap();
        let (s2, sig2) = sending.sign_with(&phone, r#"{"type":"next"}"#).unwrap();

        assert!(
            !receiving.accept(&proven, s1, &sig1, r#"{"type":"sync"}"#),
            "altered"
        );
        assert!(receiving.accept(&proven, s1, &sig1, r#"{"type":"pause"}"#));
        assert!(
            !receiving.accept(&proven, s1, &sig1, r#"{"type":"pause"}"#),
            "replayed"
        );
        assert!(receiving.accept(&proven, s2, &sig2, r#"{"type":"next"}"#));
        assert!(
            !receiving.accept(&proven, s1, &sig1, r#"{"type":"pause"}"#),
            "out of order"
        );

        // Signed for another session: refused.
        let mut other = Session::new("mac", "phone", "nl2", "nd");
        let (s, sig) = other.sign_with(&phone, r#"{"type":"pause"}"#).unwrap();
        let mut fresh = Session::new("mac", "phone", "nl", "nd");
        assert!(!fresh.accept(&proven, s, &sig, r#"{"type":"pause"}"#));
    }

    #[test]
    fn a_signed_command_is_never_taken_for_a_report() {
        let (mac, mac_pub) = pair();
        let keys = vec![key("mac", &mac_pub, None)];
        let msg = listen_message("phone", "mac", "nd", "nl", true);
        let proven = verify_with(&keys, "mac", &msg, &sign(&mac, &msg)).unwrap();
        let text = r#"{"type":"state"}"#;
        let (seq, sig) = Session::new("mac", "phone", "nl", "nd")
            .sign_with(&mac, text)
            .unwrap();
        assert!(!Session::reports("mac", "phone", "nl", "nd").accept(&proven, seq, &sig, text));
        let (seq, sig) = Session::reports("mac", "phone", "nl", "nd")
            .sign_with(&mac, text)
            .unwrap();
        assert!(Session::reports("mac", "phone", "nl", "nd").accept(&proven, seq, &sig, text));
    }

    #[test]
    fn reports_are_signed_only_when_both_nonces_say_so() {
        let (a, b) = (nonce().unwrap(), nonce().unwrap());
        assert!(signs_reports(&a, &b));
        // An older device's nonce is bare base64.
        let older = B64.encode([7u8; 32]);
        assert!(!signs_reports(&a, &older));
        assert!(!signs_reports(&older, &b));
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
        assert_eq!(trusted(&kept, jo.as_deref(), 1_000_000 + 60).len(), 1);
        assert_eq!(
            trusted(&kept, cfg("http://KOAN.test/", "jo").as_deref(), 1_000_000).len(),
            1,
            "the same server, spelt differently"
        );
        assert!(
            trusted(&kept, cfg("http://koan.test", "Jo").as_deref(), 1_000_000).is_empty(),
            "usernames are matched exactly, as the server matches them"
        );
        let kim = cfg("http://koan.test", "kim");
        assert!(
            trusted(&kept, kim.as_deref(), 1_000_000).is_empty(),
            "another account"
        );
        let elsewhere = cfg("http://other.test", "jo");
        assert!(
            trusted(&kept, elsewhere.as_deref(), 1_000_000).is_empty(),
            "another server"
        );
        assert!(trusted(&kept, None, 1_000_000).is_empty(), "signed out");
        assert!(
            trusted(&kept, jo.as_deref(), 1_000_000 + KEYS_TRUSTED_FOR + 1).is_empty(),
            "too old"
        );
    }
}
