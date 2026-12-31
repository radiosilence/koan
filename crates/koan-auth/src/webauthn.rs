//! WebAuthn (W3C Level 3) for security keys and passkeys: the options a
//! browser is given, and the checks on what it sends back.
//!
//! No attestation is asked for, since kōan trusts whatever authenticator its
//! account's owner chooses, and none that names an authenticator is taken.
//! What is checked is that the response is for this server and this challenge,
//! that a person was present, and on sign-in that the signature is the
//! registered key's.
//!
//! The standard's checks left out are those on a credential's backup state
//! (§7.2): nothing here depends on it, and keys registered so far have none
//! recorded to compare with.
//!
//! ML-DSA keys (FIPS 204, by RFC 9964) are asked for first, then ES256, EdDSA
//! and RS256, which cover every FIDO2 key and platform passkey in use. Which
//! kind is made is the authenticator's choice, and most cannot make ML-DSA
//! yet. A key keeps the algorithm it was registered with, and its signatures
//! are checked by that one alone: an assertion does not name one.
//!
//! As a second factor, user verification is asked for (`preferred`) but not
//! required: a key without a PIN is still a second factor beside the
//! password. A passkey signing in on its own ([`passkey_options`]) must
//! verify the person, by PIN or biometrics, since it then stands for both
//! factors: the device, and the person who unlocked it.

use aws_lc_rs::signature::{
    ML_DSA_44_SIGNING, ML_DSA_65_SIGNING, ML_DSA_87_SIGNING, PqdsaSigningAlgorithm,
};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use serde_json::json;

use crate::cbor::{self, Value};

/// COSE algorithm ids.
const ML_DSA_44: i128 = -48;
const ML_DSA_65: i128 = -49;
const ML_DSA_87: i128 = -50;
const ES256: i128 = -7;
const EDDSA: i128 = -8;
const RS256: i128 = -257;

/// What a new key may use, most preferred first: ML-DSA-65 is NIST's default
/// parameter set, and the classical ones are for authenticators without any.
const OFFERED: [i128; 6] = [ML_DSA_65, ML_DSA_87, ML_DSA_44, ES256, EDDSA, RS256];

/// How long a browser is given to finish a ceremony, in milliseconds.
const TIMEOUT_MS: u64 = 120_000;

/// Authenticator data flags.
const USER_PRESENT: u8 = 0x01;
const USER_VERIFIED: u8 = 0x04;
const BACKUP_ELIGIBLE: u8 = 0x08;
const BACKED_UP: u8 = 0x10;
const ATTESTED: u8 = 0x40;
const EXTENSIONS: u8 = 0x80;

/// The longest credential ID accepted (WebAuthn Level 3 §7.1).
const MAX_CREDENTIAL_ID: usize = 1023;

/// The smallest RSA modulus a key may have, in bytes: what ring verifies.
const MIN_RSA_MODULUS: usize = 256;

/// The server as WebAuthn knows it: its ID, the host credentials are scoped
/// to, and the origin pages are served from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelyingParty {
    pub id: String,
    pub origin: String,
    pub name: String,
}

impl RelyingParty {
    /// The relying party a server at `url` is: its host for the ID, its
    /// origin. `None` for an address browsers do not allow WebAuthn on, which
    /// is anything but HTTPS and `localhost`, or an IP address, which cannot
    /// be an RP ID.
    pub fn from_url(url: &str, name: &str) -> Option<Self> {
        let parsed = url::Url::parse(url).ok()?;
        let host = parsed.host()?;
        let url::Host::Domain(domain) = host else {
            return None;
        };
        let local = domain == "localhost" || domain.ends_with(".localhost");
        if parsed.scheme() != "https" && !(parsed.scheme() == "http" && local) {
            return None;
        }
        Some(Self {
            id: domain.to_ascii_lowercase(),
            origin: parsed.origin().ascii_serialization(),
            name: name.to_owned(),
        })
    }
}

/// Why a WebAuthn response was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WebAuthnError {
    #[error("the response could not be read")]
    Malformed,
    #[error("the response is for another ceremony, challenge or site")]
    Mismatch,
    #[error("the authenticator did not register a credential")]
    NoCredential,
    #[error("no person was present at the authenticator")]
    NotPresent,
    #[error("the authenticator did not verify the person with a PIN or biometrics")]
    NotVerified,
    #[error("the key uses an algorithm this server does not accept")]
    Unsupported,
    #[error("the authenticator attested to its make, which this server did not ask for")]
    Attested,
    #[error("the signature does not verify")]
    BadSignature,
    #[error("the key's counter went backwards, as a cloned key's would")]
    Cloned,
}

/// What `navigator.credentials.create` is given as `publicKey`, with its
/// binary fields as base64url for the page to decode. `user_handle` is the
/// account's opaque handle, `exclude` the IDs of keys it already has.
pub fn creation_options(
    rp: &RelyingParty,
    user_handle: &[u8],
    username: &str,
    challenge: &[u8],
    exclude: &[Vec<u8>],
) -> serde_json::Value {
    let params = OFFERED.map(|alg| json!({ "type": "public-key", "alg": alg as i64 }));
    json!({
        "rp": { "id": rp.id, "name": rp.name },
        "user": {
            "id": URL_SAFE_NO_PAD.encode(user_handle),
            "name": username,
            "displayName": username,
        },
        "challenge": URL_SAFE_NO_PAD.encode(challenge),
        "pubKeyCredParams": params,
        "timeout": TIMEOUT_MS,
        "excludeCredentials": descriptors(exclude),
        "authenticatorSelection": {
            "residentKey": "preferred",
            "userVerification": "preferred",
        },
        "attestation": "none",
    })
}

/// What `navigator.credentials.get` is given as `publicKey`: `allow` is the
/// IDs of the account's keys.
pub fn request_options(
    rp: &RelyingParty,
    challenge: &[u8],
    allow: &[Vec<u8>],
) -> serde_json::Value {
    json!({
        "rpId": rp.id,
        "challenge": URL_SAFE_NO_PAD.encode(challenge),
        "timeout": TIMEOUT_MS,
        "allowCredentials": descriptors(allow),
        "userVerification": "preferred",
    })
}

/// `navigator.credentials.get`'s options for signing in with a passkey alone:
/// no credentials listed, since the account is not known until the passkey
/// names it, and user verification required.
pub fn passkey_options(rp: &RelyingParty, challenge: &[u8]) -> serde_json::Value {
    json!({
        "rpId": rp.id,
        "challenge": URL_SAFE_NO_PAD.encode(challenge),
        "timeout": TIMEOUT_MS,
        "allowCredentials": [],
        "userVerification": "required",
    })
}

fn descriptors(ids: &[Vec<u8>]) -> Vec<serde_json::Value> {
    ids.iter()
        .map(|id| json!({ "type": "public-key", "id": URL_SAFE_NO_PAD.encode(id) }))
        .collect()
}

/// A browser's answer to `create`, its binary fields as base64url.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Registration {
    pub client_data_json: String,
    pub attestation_object: String,
}

/// A browser's answer to `get`, its binary fields as base64url.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Assertion {
    /// The credential's ID.
    pub id: String,
    pub client_data_json: String,
    pub authenticator_data: String,
    pub signature: String,
    /// The account's handle, which a discoverable credential returns: how a
    /// passkey names its account when none was given.
    #[serde(default)]
    pub user_handle: Option<String>,
}

/// A credential registered: what is kept to check its signatures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewCredential {
    pub id: Vec<u8>,
    /// The COSE key, as the authenticator encoded it.
    pub public_key: Vec<u8>,
    pub sign_count: u32,
}

fn b64(text: &str) -> Result<Vec<u8>, WebAuthnError> {
    URL_SAFE_NO_PAD
        .decode(text.trim_end_matches('='))
        .map_err(|_| WebAuthnError::Malformed)
}

/// The credential ID an assertion names.
pub fn assertion_id(assertion: &Assertion) -> Result<Vec<u8>, WebAuthnError> {
    b64(&assertion.id)
}

/// The user handle an assertion carries, if any.
pub fn assertion_user_handle(assertion: &Assertion) -> Result<Option<Vec<u8>>, WebAuthnError> {
    assertion
        .user_handle
        .as_deref()
        .filter(|h| !h.is_empty())
        .map(b64)
        .transpose()
}

#[derive(Deserialize)]
struct ClientData {
    #[serde(rename = "type")]
    kind: String,
    challenge: String,
    origin: String,
    #[serde(default, rename = "crossOrigin")]
    cross_origin: bool,
    #[serde(default, rename = "topOrigin")]
    top_origin: Option<String>,
}

/// Check the client data is this ceremony's, for this challenge, from this
/// server's own pages, and not from one framed by another site's.
fn check_client_data(
    rp: &RelyingParty,
    kind: &str,
    challenge: &[u8],
    json: &[u8],
) -> Result<(), WebAuthnError> {
    let data: ClientData = serde_json::from_slice(json).map_err(|_| WebAuthnError::Malformed)?;
    let given = b64(&data.challenge)?;
    let same_challenge = bool::from(subtle::ConstantTimeEq::ct_eq(&given[..], challenge));
    let framed = data.cross_origin || data.top_origin.is_some();
    if data.kind != kind || !same_challenge || data.origin != rp.origin || framed {
        return Err(WebAuthnError::Mismatch);
    }
    Ok(())
}

struct AuthData<'a> {
    verified: bool,
    sign_count: u32,
    /// The credential ID and COSE key, when the data carries one.
    attested: Option<(&'a [u8], &'a [u8])>,
}

fn auth_data<'a>(rp: &RelyingParty, data: &'a [u8]) -> Result<AuthData<'a>, WebAuthnError> {
    if data.len() < 37 {
        return Err(WebAuthnError::Malformed);
    }
    let rp_hash = ring::digest::digest(&ring::digest::SHA256, rp.id.as_bytes());
    if data[..32] != *rp_hash.as_ref() {
        return Err(WebAuthnError::Mismatch);
    }
    let flags = data[32];
    if flags & USER_PRESENT == 0 {
        return Err(WebAuthnError::NotPresent);
    }
    // A credential cannot be backed up without being eligible for it.
    if flags & BACKED_UP != 0 && flags & BACKUP_ELIGIBLE == 0 {
        return Err(WebAuthnError::Malformed);
    }
    let sign_count = u32::from_be_bytes(data[33..37].try_into().expect("four bytes"));
    let attested = if flags & ATTESTED != 0 {
        // AAGUID (16), then the ID's length (2) and the ID, then the key.
        let rest = data.get(37 + 16..).ok_or(WebAuthnError::Malformed)?;
        let len = u16::from_be_bytes(
            rest.get(..2)
                .ok_or(WebAuthnError::Malformed)?
                .try_into()
                .expect("two bytes"),
        ) as usize;
        if len == 0 || len > MAX_CREDENTIAL_ID {
            return Err(WebAuthnError::Malformed);
        }
        let id = rest.get(2..2 + len).ok_or(WebAuthnError::Malformed)?;
        let key_bytes = &rest[2 + len..];
        let (_, key_len) = cbor::decode(key_bytes).ok_or(WebAuthnError::Malformed)?;
        // Extensions may follow the key; nothing else may.
        if flags & EXTENSIONS == 0 && key_len != key_bytes.len() {
            return Err(WebAuthnError::Malformed);
        }
        Some((id, &key_bytes[..key_len]))
    } else {
        if flags & EXTENSIONS == 0 && data.len() != 37 {
            return Err(WebAuthnError::Malformed);
        }
        None
    };
    Ok(AuthData {
        verified: flags & USER_VERIFIED != 0,
        sign_count,
        attested,
    })
}

/// Check a registration made for `challenge`, and the credential it made.
pub fn register(
    rp: &RelyingParty,
    challenge: &[u8],
    response: &Registration,
) -> Result<NewCredential, WebAuthnError> {
    let client_data = b64(&response.client_data_json)?;
    check_client_data(rp, "webauthn.create", challenge, &client_data)?;
    let object_bytes = b64(&response.attestation_object)?;
    let (object, used) = cbor::decode(&object_bytes).ok_or(WebAuthnError::Malformed)?;
    if used != object_bytes.len() {
        return Err(WebAuthnError::Malformed);
    }
    let data = object
        .text("authData")
        .and_then(Value::as_bytes)
        .ok_or(WebAuthnError::Malformed)?;
    let parsed = auth_data(rp, data)?;
    let (id, key) = parsed.attested.ok_or(WebAuthnError::NoCredential)?;
    // Required of an authenticator (§6.5.1), and asked only of new keys: one
    // already registered goes on signing in however it was written.
    if !cbor::is_canonical(key) {
        return Err(WebAuthnError::Malformed);
    }
    check_attestation(&object, key, &signed(data, &client_data))?;
    Ok(NewCredential {
        id: id.to_vec(),
        public_key: key.to_vec(),
        sign_count: parsed.sign_count,
    })
}

/// What an authenticator signs: its data, then the client data's hash.
fn signed(data: &[u8], client_data: &[u8]) -> Vec<u8> {
    let hash = ring::digest::digest(&ring::digest::SHA256, client_data);
    [data, hash.as_ref()].concat()
}

/// Check that an attestation object carries the attestation asked for, which
/// is none, and that `key` is one this server can check signatures with.
///
/// A browser asked for none takes out whatever the authenticator made, except
/// that it may pass on a self attestation (§5.1.3): a signature by the new key
/// itself, which names no make. That is checked as §8.2 says.
fn check_attestation(object: &Value, key: &[u8], signed: &[u8]) -> Result<(), WebAuthnError> {
    // Read here, so that a key of a kind or size this server cannot check is
    // refused at registration rather than at every sign-in after it.
    let public = public_key(key)?;
    let (Some(Value::Text(format)), Some(statement @ Value::Map(entries))) =
        (object.text("fmt"), object.text("attStmt"))
    else {
        return Err(WebAuthnError::Malformed);
    };
    match format.as_str() {
        "none" if entries.is_empty() => Ok(()),
        "packed" if entries.len() == 2 => {
            let signature = statement.text("sig").and_then(Value::as_bytes);
            let alg = cbor::decode(key).and_then(|(key, _)| key.int(3).cloned());
            if alg.is_none() || statement.text("alg") != alg.as_ref() {
                return Err(WebAuthnError::Malformed);
            }
            public.verify(signed, signature.ok_or(WebAuthnError::Malformed)?)
        }
        _ => Err(WebAuthnError::Attested),
    }
}

/// Check an assertion made for `challenge` by the credential whose COSE key
/// is `key` and whose counter last stood at `count`. The counter it stands at
/// now, to keep.
///
/// A counter that does not move past the last one marks a cloned key, except
/// when both are zero, which is how a passkey synced between devices reports.
/// `verified` requires the authenticator to have verified the person.
pub fn verify(
    rp: &RelyingParty,
    challenge: &[u8],
    assertion: &Assertion,
    key: &[u8],
    count: u32,
    verified: bool,
) -> Result<u32, WebAuthnError> {
    let client_data = b64(&assertion.client_data_json)?;
    check_client_data(rp, "webauthn.get", challenge, &client_data)?;
    let data = b64(&assertion.authenticator_data)?;
    let parsed = auth_data(rp, &data)?;
    // An assertion carries no credential (§6.1).
    if parsed.attested.is_some() {
        return Err(WebAuthnError::Malformed);
    }
    if verified && !parsed.verified {
        return Err(WebAuthnError::NotVerified);
    }
    public_key(key)?.verify(&signed(&data, &client_data), &b64(&assertion.signature)?)?;
    if (parsed.sign_count != 0 || count != 0) && parsed.sign_count <= count {
        return Err(WebAuthnError::Cloned);
    }
    Ok(parsed.sign_count)
}

enum PublicKey {
    MlDsa(&'static PqdsaSigningAlgorithm, Vec<u8>),
    Ecdsa(Vec<u8>),
    Ed25519(Vec<u8>),
    Rsa { n: Vec<u8>, e: Vec<u8> },
}

impl PublicKey {
    fn verify(&self, message: &[u8], signature: &[u8]) -> Result<(), WebAuthnError> {
        use ring::signature::{
            ECDSA_P256_SHA256_ASN1, ED25519, RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents,
            UnparsedPublicKey,
        };
        let checked = match self {
            PublicKey::MlDsa(set, key) => {
                let key =
                    aws_lc_rs::signature::UnparsedPublicKey::new(set.verification_algorithm(), key);
                return key
                    .verify(message, signature)
                    .map_err(|_| WebAuthnError::BadSignature);
            }
            PublicKey::Ecdsa(point) => {
                UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, point).verify(message, signature)
            }
            PublicKey::Ed25519(key) => {
                UnparsedPublicKey::new(&ED25519, key).verify(message, signature)
            }
            PublicKey::Rsa { n, e } => RsaPublicKeyComponents { n, e }.verify(
                &RSA_PKCS1_2048_8192_SHA256,
                message,
                signature,
            ),
        };
        checked.map_err(|_| WebAuthnError::BadSignature)
    }
}

/// A COSE key (RFC 9053, and RFC 9964 for ML-DSA) this server can check
/// signatures with.
fn public_key(cose: &[u8]) -> Result<PublicKey, WebAuthnError> {
    let (key_map, used) = cbor::decode(cose).ok_or(WebAuthnError::Malformed)?;
    if used != cose.len() {
        return Err(WebAuthnError::Malformed);
    }
    let field = |k: i128| key_map.int(k).ok_or(WebAuthnError::Malformed);
    let bytes = |k: i128| field(k)?.as_bytes().ok_or(WebAuthnError::Malformed);
    let kty = field(1)?.as_int();
    let alg = field(3)?.as_int();
    match (kty, alg) {
        (Some(7), Some(alg @ (ML_DSA_44 | ML_DSA_65 | ML_DSA_87))) => {
            let set = match alg {
                ML_DSA_44 => &ML_DSA_44_SIGNING,
                ML_DSA_65 => &ML_DSA_65_SIGNING,
                _ => &ML_DSA_87_SIGNING,
            };
            let key = bytes(-1)?;
            // The library also reads other encodings of a key, so the length
            // is what says this is the raw one. Nothing may stand beside the
            // three fields (§6.5.1): not `key_ops`, nor a private key.
            let bare = matches!(&key_map, Value::Map(fields) if fields.len() == 3);
            if key.len() != set.public_key_len() || !bare {
                return Err(WebAuthnError::Malformed);
            }
            Ok(PublicKey::MlDsa(set, key.to_vec()))
        }
        (Some(2), Some(ES256)) if field(-1)?.as_int() == Some(1) => {
            let (x, y) = (bytes(-2)?, bytes(-3)?);
            if x.len() != 32 || y.len() != 32 {
                return Err(WebAuthnError::Malformed);
            }
            Ok(PublicKey::Ecdsa([&[4u8][..], x, y].concat()))
        }
        (Some(1), Some(EDDSA)) if field(-1)?.as_int() == Some(6) => {
            let x = bytes(-2)?;
            if x.len() != 32 {
                return Err(WebAuthnError::Malformed);
            }
            Ok(PublicKey::Ed25519(x.to_vec()))
        }
        (Some(3), Some(RS256)) => {
            let n = bytes(-1)?;
            let n = &n[n.iter().take_while(|b| **b == 0).count()..];
            if n.len() < MIN_RSA_MODULUS {
                return Err(WebAuthnError::Unsupported);
            }
            Ok(PublicKey::Rsa {
                n: n.to_vec(),
                e: bytes(-2)?.to_vec(),
            })
        }
        _ => Err(WebAuthnError::Unsupported),
    }
}

/// An authenticator played in software, for this crate's tests.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use aws_lc_rs::signature::PqdsaKeyPair;
    use ring::rand::SystemRandom;
    use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, Ed25519KeyPair, KeyPair};

    enum Pair {
        Ecdsa(EcdsaKeyPair),
        Ed25519(Ed25519KeyPair),
        MlDsa(i128, PqdsaKeyPair),
    }

    pub(crate) struct Authenticator {
        pair: Pair,
        pub(crate) id: Vec<u8>,
        pub(crate) count: u32,
        /// Whether it verifies the person, and the account handle it keeps.
        pub(crate) verifies: bool,
        pub(crate) handle: Option<Vec<u8>>,
    }

    impl Authenticator {
        /// One that makes ES256 keys, as most do.
        pub(crate) fn new() -> Self {
            Self::making(ES256)
        }

        /// One that makes keys for the COSE algorithm `alg`.
        pub(crate) fn making(alg: i128) -> Self {
            let rng = SystemRandom::new();
            let pair = match alg {
                ES256 => {
                    let sort = &ECDSA_P256_SHA256_ASN1_SIGNING;
                    let pkcs8 = EcdsaKeyPair::generate_pkcs8(sort, &rng).unwrap();
                    Pair::Ecdsa(EcdsaKeyPair::from_pkcs8(sort, pkcs8.as_ref(), &rng).unwrap())
                }
                EDDSA => {
                    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
                    Pair::Ed25519(Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap())
                }
                ML_DSA_44 => Pair::MlDsa(alg, PqdsaKeyPair::generate(&ML_DSA_44_SIGNING).unwrap()),
                ML_DSA_65 => Pair::MlDsa(alg, PqdsaKeyPair::generate(&ML_DSA_65_SIGNING).unwrap()),
                ML_DSA_87 => Pair::MlDsa(alg, PqdsaKeyPair::generate(&ML_DSA_87_SIGNING).unwrap()),
                _ => unreachable!("no such authenticator"),
            };
            Self {
                pair,
                id: vec![7; 16],
                count: 0,
                verifies: false,
                handle: None,
            }
        }

        pub(crate) fn cose(&self) -> Vec<u8> {
            let fields: Vec<(i128, Value)> = match &self.pair {
                Pair::Ecdsa(pair) => {
                    let point = pair.public_key().as_ref();
                    vec![
                        (1, Value::Int(2)),
                        (3, Value::Int(ES256)),
                        (-1, Value::Int(1)),
                        (-2, Value::Bytes(point[1..33].to_vec())),
                        (-3, Value::Bytes(point[33..].to_vec())),
                    ]
                }
                Pair::Ed25519(pair) => vec![
                    (1, Value::Int(1)),
                    (3, Value::Int(EDDSA)),
                    (-1, Value::Int(6)),
                    (-2, Value::Bytes(pair.public_key().as_ref().to_vec())),
                ],
                Pair::MlDsa(alg, _) => vec![
                    (1, Value::Int(7)),
                    (3, Value::Int(*alg)),
                    (-1, Value::Bytes(self.raw_key())),
                ],
            };
            cbor::encode(&Value::Map(
                fields
                    .into_iter()
                    .map(|(k, v)| (Value::Int(k), v))
                    .collect(),
            ))
        }

        /// An ML-DSA key's public half, as FIPS 204 encodes it.
        pub(crate) fn raw_key(&self) -> Vec<u8> {
            use aws_lc_rs::signature::KeyPair as _;
            match &self.pair {
                Pair::MlDsa(_, pair) => pair.public_key().as_ref().to_vec(),
                _ => unreachable!("not an ML-DSA key"),
            }
        }

        pub(crate) fn sign(&self, message: &[u8]) -> Vec<u8> {
            match &self.pair {
                Pair::Ecdsa(pair) => {
                    let signature = pair.sign(&SystemRandom::new(), message).unwrap();
                    signature.as_ref().to_vec()
                }
                Pair::Ed25519(pair) => pair.sign(message).as_ref().to_vec(),
                Pair::MlDsa(_, pair) => {
                    let mut signature = vec![0; pair.algorithm().signature_len()];
                    let len = pair.sign(message, &mut signature).unwrap();
                    signature.truncate(len);
                    signature
                }
            }
        }

        fn client_data(kind: &str, origin: &str, challenge: &[u8]) -> Vec<u8> {
            json!({
                "type": kind,
                "challenge": URL_SAFE_NO_PAD.encode(challenge),
                "origin": origin,
            })
            .to_string()
            .into_bytes()
        }

        pub(crate) fn data(&self, rp_id: &str, flags: u8, attested: bool) -> Vec<u8> {
            let mut data = ring::digest::digest(&ring::digest::SHA256, rp_id.as_bytes())
                .as_ref()
                .to_vec();
            data.push(flags | if attested { ATTESTED } else { 0 });
            data.extend(self.count.to_be_bytes());
            if attested {
                data.extend([0u8; 16]);
                data.extend((self.id.len() as u16).to_be_bytes());
                data.extend(&self.id);
                data.extend(self.cose());
            }
            data
        }

        pub(crate) fn create(&self, rp: &RelyingParty, challenge: &[u8]) -> Registration {
            self.create_as(rp, challenge, &self.cose(), "none", |_| vec![])
        }

        /// A registration of the COSE key `cose`, with the statement `attest`
        /// makes in the format `fmt`, given the bytes one signs.
        pub(crate) fn create_as(
            &self,
            rp: &RelyingParty,
            challenge: &[u8],
            cose: &[u8],
            fmt: &str,
            attest: impl FnOnce(&[u8]) -> Vec<(Value, Value)>,
        ) -> Registration {
            let mut data = self.data(&rp.id, USER_PRESENT, true);
            data.truncate(data.len() - self.cose().len());
            data.extend(cose);
            let client_data = Self::client_data("webauthn.create", &rp.origin, challenge);
            let statement = attest(&signed(&data, &client_data));
            let object = cbor::encode(&Value::Map(vec![
                (Value::Text("fmt".into()), Value::Text(fmt.into())),
                (Value::Text("attStmt".into()), Value::Map(statement)),
                (Value::Text("authData".into()), Value::Bytes(data)),
            ]));
            Registration {
                client_data_json: URL_SAFE_NO_PAD.encode(client_data),
                attestation_object: URL_SAFE_NO_PAD.encode(object),
            }
        }

        /// An assertion for `challenge` as `origin` and `rp_id` say, the
        /// counter moved on by one when `count` is set.
        pub(crate) fn get_as(
            &mut self,
            rp_id: &str,
            origin: &str,
            challenge: &[u8],
            count: bool,
        ) -> Assertion {
            if count {
                self.count += 1;
            }
            let client_data = Self::client_data("webauthn.get", origin, challenge);
            let flags = USER_PRESENT | if self.verifies { USER_VERIFIED } else { 0 };
            let data = self.data(rp_id, flags, false);
            self.assertion(data, client_data)
        }

        /// The assertion of these bytes, signed.
        pub(crate) fn assertion(&self, data: Vec<u8>, client_data: Vec<u8>) -> Assertion {
            Assertion {
                id: URL_SAFE_NO_PAD.encode(&self.id),
                signature: URL_SAFE_NO_PAD.encode(self.sign(&signed(&data, &client_data))),
                client_data_json: URL_SAFE_NO_PAD.encode(client_data),
                authenticator_data: URL_SAFE_NO_PAD.encode(data),
                user_handle: self.handle.as_ref().map(|h| URL_SAFE_NO_PAD.encode(h)),
            }
        }

        pub(crate) fn get(&mut self, rp: &RelyingParty, challenge: &[u8]) -> Assertion {
            self.get_as(&rp.id.clone(), &rp.origin.clone(), challenge, true)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::Authenticator;
    use super::*;

    fn rp() -> RelyingParty {
        RelyingParty::from_url("https://music.example.org/koan", "kōan").unwrap()
    }

    #[test]
    fn the_relying_party_is_the_servers_host() {
        assert_eq!(
            rp(),
            RelyingParty {
                id: "music.example.org".into(),
                origin: "https://music.example.org".into(),
                name: "kōan".into(),
            }
        );
        assert!(RelyingParty::from_url("http://localhost:4000", "k").is_some());
        assert!(RelyingParty::from_url("http://music.example.org", "k").is_none());
        assert!(RelyingParty::from_url("https://192.168.1.4", "k").is_none());
    }

    #[test]
    fn a_registered_key_signs_in() {
        let rp = rp();
        let mut key = Authenticator::new();
        let made = register(&rp, b"challenge one", &key.create(&rp, b"challenge one")).unwrap();
        assert_eq!(made.id, key.id);
        let assertion = key.get(&rp, b"challenge two");
        assert_eq!(assertion_id(&assertion).unwrap(), key.id);
        assert_eq!(
            verify(
                &rp,
                b"challenge two",
                &assertion,
                &made.public_key,
                0,
                false
            ),
            Ok(1)
        );
    }

    /// The kinds a server offers, and so must be able to check: RS256 has no
    /// authenticator here, ring having no way to make an RSA key.
    #[test]
    fn a_key_of_each_kind_signs_in_and_an_altered_response_does_not() {
        let rp = rp();
        for alg in OFFERED.into_iter().filter(|alg| *alg != RS256) {
            let mut key = Authenticator::making(alg);
            let made = register(&rp, b"c", &key.create(&rp, b"c")).unwrap();
            let assertion = key.get(&rp, b"c");
            let check = |a: &Assertion| verify(&rp, b"c", a, &made.public_key, 0, false);
            assert_eq!(check(&assertion), Ok(1), "{alg}");

            let mut data = b64(&assertion.authenticator_data).unwrap();
            data[36] ^= 0x40;
            let counter = Assertion {
                authenticator_data: URL_SAFE_NO_PAD.encode(data),
                ..assertion.clone()
            };
            let mut signature = b64(&assertion.signature).unwrap();
            signature.pop();
            let short = Assertion {
                signature: URL_SAFE_NO_PAD.encode(&signature),
                ..assertion.clone()
            };
            let none = Assertion {
                signature: String::new(),
                ..assertion.clone()
            };
            let anothers = Authenticator::making(alg).get(&rp, b"c");
            for bad in [counter, short, none, anothers] {
                assert_eq!(check(&bad), Err(WebAuthnError::BadSignature), "{alg}");
            }
        }
    }

    /// What is checked is the kind the key was registered as, whatever the
    /// signature is.
    #[test]
    fn a_signature_of_another_kind_is_refused() {
        let rp = rp();
        let kinds = [ML_DSA_44, ML_DSA_65, ML_DSA_87, ES256, EDDSA];
        for registered in kinds {
            let key = Authenticator::making(registered);
            let made = register(&rp, b"c", &key.create(&rp, b"c")).unwrap();
            for signing in kinds {
                let assertion = Authenticator::making(signing).get(&rp, b"c");
                assert_eq!(
                    verify(&rp, b"c", &assertion, &made.public_key, 0, false),
                    Err(WebAuthnError::BadSignature)
                );
            }
        }
    }

    #[test]
    fn an_ml_dsa_key_is_read_only_as_rfc_9964_writes_it() {
        let raw = Authenticator::making(ML_DSA_65).raw_key();
        let cose = |fields: &[(i128, Value)]| {
            let fields = fields.iter().map(|(k, v)| (Value::Int(*k), v.clone()));
            cbor::encode(&Value::Map(fields.collect()))
        };
        let key = |kty: i128, alg: i128, bytes: Vec<u8>| {
            cose(&[
                (1, Value::Int(kty)),
                (3, Value::Int(alg)),
                (-1, Value::Bytes(bytes)),
            ])
        };
        assert!(public_key(&key(7, ML_DSA_65, raw.clone())).is_ok());

        // The key of one parameter set under the name of another.
        for alg in [ML_DSA_44, ML_DSA_87] {
            assert!(matches!(
                public_key(&key(7, alg, raw.clone())),
                Err(WebAuthnError::Malformed)
            ));
        }
        // A key cut short, one with more after it, and none.
        let long = [&raw[..], &[0]].concat();
        for bytes in [raw[1..].to_vec(), long, Vec::new()] {
            assert!(public_key(&key(7, ML_DSA_65, bytes)).is_err());
        }
        // An algorithm under another's key type, and one that is not offered.
        for (kty, alg) in [
            (2, ML_DSA_65),
            (1, ML_DSA_65),
            (7, ES256),
            (7, EDDSA),
            (7, -51),
        ] {
            assert!(matches!(
                public_key(&key(kty, alg, raw.clone())),
                Err(WebAuthnError::Unsupported)
            ));
        }
        // No algorithm; and a private key, `key_ops` or a key id beside the
        // public key.
        assert!(
            public_key(&cose(&[
                (1, Value::Int(7)),
                (-1, Value::Bytes(raw.clone()))
            ]))
            .is_err()
        );
        for beside in [
            (-2, Value::Bytes(vec![7; 32])),
            (4, Value::Array(vec![Value::Int(2)])),
            (2, Value::Bytes(vec![7; 32])),
        ] {
            let fields = [
                (1, Value::Int(7)),
                (3, Value::Int(ML_DSA_65)),
                (-1, Value::Bytes(raw.clone())),
                beside,
            ];
            assert!(public_key(&cose(&fields)).is_err());
        }
    }

    /// Registration is where a key's encoding is held to the standard: one
    /// already kept goes on being read.
    #[test]
    fn a_new_key_out_of_canonical_order_is_refused_and_a_kept_one_is_not() {
        let rp = rp();
        for alg in [ES256, EDDSA, ML_DSA_65] {
            let mut key = Authenticator::making(alg);
            let Some((Value::Map(mut fields), _)) = cbor::decode(&key.cose()) else {
                panic!("not a map");
            };
            fields.reverse();
            let kept = cbor::encode(&Value::Map(fields));
            let made = key.create_as(&rp, b"c", &kept, "none", |_| vec![]);
            assert_eq!(register(&rp, b"c", &made), Err(WebAuthnError::Malformed));
            let assertion = key.get(&rp, b"c");
            assert_eq!(verify(&rp, b"c", &assertion, &kept, 0, false), Ok(1));
        }
    }

    /// What makes a statement for the bytes one signs.
    type Attest<'a> = dyn Fn(&[u8]) -> Vec<(Value, Value)> + 'a;

    #[test]
    fn only_the_attestation_asked_for_is_taken() {
        let rp = rp();
        let text = |t: &str| Value::Text(t.into());
        for alg in [ES256, ML_DSA_65] {
            let key = Authenticator::making(alg);
            let with = |fmt: &str, attest: &Attest<'_>| {
                register(
                    &rp,
                    b"c",
                    &key.create_as(&rp, b"c", &key.cose(), fmt, attest),
                )
                .map(|_| ())
            };
            let own = |signed: &[u8]| {
                vec![
                    (text("alg"), Value::Int(alg)),
                    (text("sig"), Value::Bytes(key.sign(signed))),
                ]
            };
            assert_eq!(with("none", &|_| vec![]), Ok(()));
            assert_eq!(with("packed", &own), Ok(()));

            // A self attestation signed by another key, or for other bytes, or
            // under another algorithm's name.
            let other = Authenticator::making(alg);
            let forged = |signed: &[u8]| {
                vec![
                    (text("alg"), Value::Int(alg)),
                    (text("sig"), Value::Bytes(other.sign(signed))),
                ]
            };
            assert_eq!(with("packed", &forged), Err(WebAuthnError::BadSignature));
            assert_eq!(
                with("packed", &|_| own(b"other bytes")),
                Err(WebAuthnError::BadSignature)
            );
            let misnamed = |signed: &[u8]| {
                vec![
                    (text("alg"), Value::Int(RS256)),
                    (text("sig"), Value::Bytes(key.sign(signed))),
                ]
            };
            assert_eq!(with("packed", &misnamed), Err(WebAuthnError::Malformed));

            // One that names a make, one that says it is none and is not, and
            // formats that always name one.
            let certified = |signed: &[u8]| {
                let mut statement = own(signed);
                statement.push((text("x5c"), Value::Array(vec![])));
                statement
            };
            for (fmt, attest) in [
                ("packed", &certified as &dyn Fn(&[u8]) -> Vec<_>),
                ("packed", &|_| vec![]),
                ("none", &own),
                ("fido-u2f", &own),
                ("tpm", &|_| vec![]),
                ("", &|_| vec![]),
            ] {
                assert_eq!(with(fmt, attest), Err(WebAuthnError::Attested), "{fmt}");
            }
        }
    }

    #[test]
    fn an_assertion_that_carries_a_credential_is_refused() {
        let rp = rp();
        let key = Authenticator::new();
        let made = register(&rp, b"c", &key.create(&rp, b"c")).unwrap();
        let client_data = |challenge: &[u8]| {
            json!({
                "type": "webauthn.get",
                "challenge": URL_SAFE_NO_PAD.encode(challenge),
                "origin": rp.origin,
            })
            .to_string()
            .into_bytes()
        };
        let check = |attested| {
            let data = key.data(&rp.id, USER_PRESENT, attested);
            let assertion = key.assertion(data, client_data(b"c"));
            verify(&rp, b"c", &assertion, &made.public_key, 0, false)
        };
        assert_eq!(check(false), Ok(0));
        assert_eq!(check(true), Err(WebAuthnError::Malformed));
    }

    #[test]
    fn client_data_of_another_kind_or_from_a_framed_page_is_refused() {
        let rp = rp();
        let check = |kind: &str, more: serde_json::Value| {
            let mut data = json!({
                "type": kind,
                "challenge": URL_SAFE_NO_PAD.encode(b"c"),
                "origin": rp.origin,
            });
            let more = more.as_object().unwrap().clone();
            data.as_object_mut().unwrap().extend(more);
            check_client_data(&rp, "webauthn.get", b"c", data.to_string().as_bytes())
        };
        assert_eq!(check("webauthn.get", json!({})), Ok(()));
        // What a browser may add, now and later.
        let extra = json!({ "crossOrigin": false, "other_keys_can_be_added_here": "" });
        assert_eq!(check("webauthn.get", extra), Ok(()));
        for (kind, more) in [
            ("webauthn.create", json!({})),
            ("", json!({})),
            ("webauthn.get", json!({ "crossOrigin": true })),
            (
                "webauthn.get",
                json!({ "topOrigin": "https://evil.example" }),
            ),
            (
                "webauthn.get",
                json!({ "origin": "https://music.example.org:8443" }),
            ),
            ("webauthn.get", json!({ "challenge": "" })),
        ] {
            assert_eq!(check(kind, more), Err(WebAuthnError::Mismatch));
        }
    }

    fn vectors(json: &str) -> serde_json::Value {
        serde_json::from_str(json).unwrap()
    }

    fn bytes(hex: &serde_json::Value) -> Vec<u8> {
        crate::keys::unhex(hex.as_str().unwrap()).unwrap()
    }

    /// WebAuthn Level 3's own examples: each credential registered, unless its
    /// page was framed or its authenticator named its make, and each signing
    /// in.
    #[test]
    fn the_standards_examples() {
        let rp = RelyingParty::from_url("https://example.org", "example").unwrap();
        let all = vectors(include_str!("testdata/webauthn-level-3.json"));
        let mut seen = 0;
        for example in all["examples"].as_array().unwrap() {
            let title = example["title"].as_str().unwrap();
            let (create, get) = (&example["create"], &example["get"]);
            let b64 = |v: &serde_json::Value| URL_SAFE_NO_PAD.encode(bytes(v));
            let registered = register(
                &rp,
                &bytes(&create["challenge"]),
                &Registration {
                    client_data_json: b64(&create["clientDataJSON"]),
                    attestation_object: b64(&create["attestationObject"]),
                },
            )
            .map(|made| made.public_key);
            let object = cbor::decode(&bytes(&create["attestationObject"]))
                .unwrap()
                .0;
            let data = object.text("authData").unwrap().as_bytes().unwrap();
            let (_, key) = auth_data(&rp, data).unwrap().attested.unwrap();
            assert!(cbor::is_canonical(key), "{title}");
            let framed = title.contains("Origin");
            let expected = match title {
                _ if framed => Err(WebAuthnError::Mismatch),
                t if t.starts_with("Packed Attestation") => Err(WebAuthnError::Attested),
                _ => Ok(key.to_vec()),
            };
            assert_eq!(registered, expected, "{title}");

            let assertion = Assertion {
                id: String::new(),
                client_data_json: b64(&get["clientDataJSON"]),
                authenticator_data: b64(&get["authenticatorData"]),
                signature: b64(&get["signature"]),
                user_handle: None,
            };
            let signed_in = verify(&rp, &bytes(&get["challenge"]), &assertion, key, 0, false);
            let expected = if framed {
                Err(WebAuthnError::Mismatch)
            } else {
                Ok(0)
            };
            assert_eq!(signed_in, expected, "{title}");
            // The signature itself, whatever the page was.
            let signed = signed(
                &bytes(&get["authenticatorData"]),
                &bytes(&get["clientDataJSON"]),
            );
            let key = public_key(key).unwrap();
            assert_eq!(key.verify(&signed, &bytes(&get["signature"])), Ok(()));
            assert!(key.verify(&signed[1..], &bytes(&get["signature"])).is_err());
            seen += 1;
        }
        assert_eq!(seen, 7);
    }

    /// The COSE key of an ML-DSA public key, as RFC 9964 writes it.
    fn ml_dsa(alg: i128, raw: Vec<u8>) -> PublicKey {
        let cose = cbor::encode(&Value::Map(vec![
            (Value::Int(1), Value::Int(7)),
            (Value::Int(3), Value::Int(alg)),
            (Value::Int(-1), Value::Bytes(raw)),
        ]));
        public_key(&cose).unwrap()
    }

    /// RFC 9964 Appendix A.2, one signature for each parameter set.
    #[test]
    fn rfc_9964_examples() {
        let all = vectors(include_str!("testdata/rfc9964.json"));
        let examples = all["examples"].as_array().unwrap();
        assert_eq!(examples.len(), 3);
        for example in examples {
            let alg = example["alg"].as_i64().unwrap() as i128;
            let key = ml_dsa(alg, bytes(&example["publicKey"]));
            let (message, signature) = (bytes(&example["message"]), bytes(&example["signature"]));
            assert_eq!(key.verify(&message, &signature), Ok(()), "{alg}");
            let mut altered = signature.clone();
            altered[40] ^= 1;
            for (message, signature) in [(&message[1..], &signature), (&message[..], &altered)] {
                assert!(key.verify(message, signature).is_err(), "{alg}");
            }
        }
    }

    /// NIST's vectors for ML-DSA-65: a key from its seed, a signature with no
    /// context, as WebAuthn's are, and one NIST altered.
    #[test]
    fn nist_ml_dsa_65_vectors() {
        use aws_lc_rs::signature::{KeyPair as _, PqdsaKeyPair};

        let all = vectors(include_str!("testdata/nist-ml-dsa-65.json"));
        let seed = bytes(&all["keyGen"]["seed"]);
        let pair = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &seed).unwrap();
        let public = bytes(&all["keyGen"]["publicKey"]);
        assert_eq!(pair.public_key().as_ref(), public);
        ml_dsa(ML_DSA_65, public);

        let check = |case: &serde_json::Value| {
            ml_dsa(ML_DSA_65, bytes(&case["publicKey"]))
                .verify(&bytes(&case["message"]), &bytes(&case["signature"]))
        };
        assert_eq!(check(&all["signed"]), Ok(()));
        assert_eq!(check(&all["altered"]), Err(WebAuthnError::BadSignature));
    }

    #[test]
    fn a_response_for_another_challenge_or_site_is_refused() {
        let rp = rp();
        let mut key = Authenticator::new();
        assert_eq!(
            register(&rp, b"mine", &key.create(&rp, b"theirs")),
            Err(WebAuthnError::Mismatch)
        );
        let made = register(&rp, b"mine", &key.create(&rp, b"mine")).unwrap();
        let wrong_challenge = key.get(&rp, b"theirs");
        assert_eq!(
            verify(&rp, b"mine", &wrong_challenge, &made.public_key, 0, false),
            Err(WebAuthnError::Mismatch)
        );
        let phished = key.get_as(&rp.id, "https://evil.example", b"mine", true);
        assert_eq!(
            verify(&rp, b"mine", &phished, &made.public_key, 0, false),
            Err(WebAuthnError::Mismatch)
        );
        let other_rp = key.get_as("evil.example", &rp.origin, b"mine", true);
        assert_eq!(
            verify(&rp, b"mine", &other_rp, &made.public_key, 0, false),
            Err(WebAuthnError::Mismatch)
        );
    }

    #[test]
    fn another_keys_signature_or_a_stale_counter_is_refused() {
        let rp = rp();
        let mut key = Authenticator::new();
        let mut other = Authenticator::new();
        let made = register(&rp, b"c", &key.create(&rp, b"c")).unwrap();
        let forged = other.get(&rp, b"c");
        assert_eq!(
            verify(&rp, b"c", &forged, &made.public_key, 0, false),
            Err(WebAuthnError::BadSignature)
        );
        let assertion = key.get(&rp, b"c");
        assert_eq!(
            verify(&rp, b"c", &assertion, &made.public_key, 5, false),
            Err(WebAuthnError::Cloned)
        );
        // A synced passkey's counter stays at zero.
        key.count = 0;
        let zero = key.get_as(&rp.id, &rp.origin, b"c", false);
        assert_eq!(verify(&rp, b"c", &zero, &made.public_key, 0, false), Ok(0));
    }

    #[test]
    fn a_passkey_alone_must_verify_the_person() {
        let rp = rp();
        let mut key = Authenticator::new();
        let made = register(&rp, b"c", &key.create(&rp, b"c")).unwrap();
        let unverified = key.get(&rp, b"c");
        assert_eq!(
            verify(&rp, b"c", &unverified, &made.public_key, 1, true),
            Err(WebAuthnError::NotVerified)
        );
        key.verifies = true;
        let verified = key.get(&rp, b"c");
        assert_eq!(
            verify(&rp, b"c", &verified, &made.public_key, 1, true),
            Ok(2)
        );
        let options = passkey_options(&rp, b"c");
        assert_eq!(options["userVerification"], "required");
        assert_eq!(options["allowCredentials"], json!([]));
    }

    #[test]
    fn options_carry_the_challenge_and_keys() {
        let rp = rp();
        let create = creation_options(&rp, &[1, 2], "mate", b"chal", &[vec![9]]);
        assert_eq!(create["rp"]["id"], "music.example.org");
        assert_eq!(create["challenge"], URL_SAFE_NO_PAD.encode(b"chal"));
        assert_eq!(create["excludeCredentials"][0]["id"], "CQ");
        let algs: Vec<i64> = create["pubKeyCredParams"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["alg"].as_i64().unwrap())
            .collect();
        assert_eq!(algs, [-49, -50, -48, -7, -8, -257]);
        let get = request_options(&rp, b"chal", &[vec![9]]);
        assert_eq!(get["allowCredentials"][0]["id"], "CQ");
        assert_eq!(get["rpId"], "music.example.org");
    }
}
