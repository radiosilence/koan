//! The secrets a server keeps, and the keys it derives from them.
//!
//! Every token here is made and checked by one server, so nothing needs a
//! public key: tokens carry an HMAC-SHA-256 under a key of the first secret's.
//! Unlike Ed25519, which a large quantum computer breaks, a MAC with a
//! 256-bit key is not expected to need replacing (NIST IR 8547 §2.1.3), and
//! it is small enough for a cookie and a QR code, which a post-quantum
//! signature is not.
//!
//! A second secret seals the credentials a server must read back: app
//! passwords and authenticator app secrets. A server set up when tokens were
//! signed with Ed25519 has those sealed under its PEM, so the PEM's bytes are
//! what its sealing secret is, copied once into `server.key`; no token is made
//! or checked with them. They stay a sound secret for sealing. Breaking
//! Ed25519 finds the signing scalar from the public key, not the seed in the
//! file, which SHA-512 stands between.
//!
//! A server that keeps its secrets on disk keeps them in a directory of its
//! own ([`load_or_generate`]); one given a secret another way, such as from its
//! environment, makes the keys from it ([`ServerKeys::from_secret`]).

use std::fs;
use std::path::Path;

use crate::AuthError;

const SECRET: &str = "server.key";
/// The Ed25519 private key of a server set up before `server.key`, whose app
/// passwords and authenticator app secrets are sealed under it. Read only to
/// make a `server.key` where there is none: one that turns up later is an
/// older version's doing, and nothing here is sealed under it.
const SEALED_UNDER: &str = "ed25519.pem";
/// The public half of that key, which nothing reads.
const RETIRED_PUBLIC: &str = "ed25519.pub.pem";

/// The least a secret may hold: 256 bits.
const MIN_SECRET: usize = 32;
/// The shortest PKCS#8 encoding of an Ed25519 private key.
const MIN_PKCS8: usize = 48;

/// What a token is for. Each kind has a key of its own, so one is never taken
/// for another, whatever its claims say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Token {
    Access,
    Invite,
    OAuthClient,
}

/// A server's keys. There is no way to make them from less than 32 bytes, so
/// a missing or damaged file is an error rather than a key anyone can guess.
#[derive(Clone)]
pub struct ServerKeys {
    tokens: Vec<u8>,
    sealing: Vec<u8>,
}

impl std::fmt::Debug for ServerKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ServerKeys(..)")
    }
}

impl ServerKeys {
    /// New keys, kept nowhere: what they sign or seal ends with them.
    pub fn generate() -> Result<Self, AuthError> {
        let secret = || -> Result<_, AuthError> {
            Ok(unhex(&crate::secret::random_token()?).expect("hex of 32 bytes"))
        };
        Ok(Self {
            tokens: secret()?,
            sealing: secret()?,
        })
    }

    /// The keys of a secret kept elsewhere: at least 32 bytes, all of them
    /// from a random source.
    pub fn from_secret(secret: &[u8]) -> Result<Self, AuthError> {
        if secret.len() < MIN_SECRET {
            return Err(AuthError::Other(format!(
                "the server's secret must be at least {MIN_SECRET} random bytes, not {}",
                secret.len()
            )));
        }
        Ok(Self {
            tokens: secret.to_vec(),
            sealing: secret.to_vec(),
        })
    }

    /// What `server.key` holds: each secret on a line that names it, so that a
    /// file with one of them missing is not taken for a whole one.
    fn to_text(&self) -> String {
        format!(
            "tokens {}\nsealing {}\n",
            hex(&self.tokens),
            hex(&self.sealing)
        )
    }

    fn from_text(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        let mut secret = |name: &str| {
            let secret = unhex(lines.next()?.strip_prefix(name)?.trim())?;
            (secret.len() >= MIN_SECRET).then_some(secret)
        };
        let keys = Self {
            tokens: secret("tokens ")?,
            sealing: secret("sealing ")?,
        };
        lines.all(|rest| rest.trim().is_empty()).then_some(keys)
    }

    pub(crate) fn token(&self, kind: Token) -> [u8; 32] {
        derive(
            &self.tokens,
            match kind {
                Token::Access => b"access tokens v1",
                Token::Invite => b"invite tokens v1",
                Token::OAuthClient => b"oauth clients v1",
            },
        )
    }

    /// The key a kind of stored credential is sealed under.
    pub(crate) fn sealing(&self, label: &[u8]) -> [u8; 32] {
        derive(&self.sealing, label)
    }
}

/// HKDF-SHA256 of `secret` for the one use `label` names.
fn derive(secret: &[u8], label: &[u8]) -> [u8; 32] {
    use ring::hkdf;

    let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, b"koan").extract(secret);
    let mut key = [0u8; 32];
    prk.expand(&[label], hkdf::HKDF_SHA256)
        .and_then(|okm| okm.fill(&mut key))
        .expect("HKDF-SHA256 yields 32 bytes");
    key
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).ok())
        .collect()
}

/// The PEM an older version sealed under, when `dir` has one. As bytes, since
/// that is how it was derived from: a file re-encoded, or its line endings
/// changed, would open nothing.
fn sealed_under(dir: &Path) -> Result<Option<Vec<u8>>, AuthError> {
    match fs::read(dir.join(SEALED_UNDER)) {
        Ok(pem) if pem::parse(&pem).is_ok_and(|p| p.contents().len() >= MIN_PKCS8) => Ok(Some(pem)),
        Ok(_) => Err(AuthError::Other(format!(
            "{SEALED_UNDER} is empty or damaged; restore it from a backup, or make new keys"
        ))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// `keys` in a file beside `server.key`, readable by its owner alone and whole
/// on the disk, to be put in its place in one step: a write that fails, or is
/// cut off, leaves `server.key` as it was.
fn staged(dir: &Path, keys: &ServerKeys) -> std::io::Result<tempfile::NamedTempFile> {
    use std::io::Write;

    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    // The directory is never committed, wherever it lies.
    let gitignore = dir.join(".gitignore");
    if !gitignore.exists() {
        let _ = fs::write(&gitignore, "*\n");
    }
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(keys.to_text().as_bytes())?;
    file.as_file().sync_all()?;
    Ok(file)
}

/// The keys in `dir`.
pub fn load(dir: &Path) -> Result<ServerKeys, AuthError> {
    let text = match fs::read_to_string(dir.join(SECRET)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(AuthError::NoKeys),
        Err(e) => return Err(e.into()),
    };
    ServerKeys::from_text(&text).ok_or_else(|| {
        // What is sealed is worth more than the tokens, so nobody is told to
        // give it up while the PEM can still bring it back.
        let otherwise = match sealed_under(dir) {
            Ok(Some(_)) => {
                "delete it and start again, which ends access tokens and invites but \
                 keeps app passwords and authenticator apps"
            }
            _ => "make new keys",
        };
        AuthError::Other(format!(
            "{SECRET} is empty or damaged; restore it from a backup, or {otherwise}"
        ))
    })
}

/// The keys in `dir`, made there first if there are none.
///
/// This is also how a server that signed with Ed25519 moves: it gets a new
/// secret for its tokens, those signed before are refused, and its PEM's bytes
/// become its sealing secret. The PEM is left for a return to that version.
pub fn load_or_generate(dir: &Path) -> Result<ServerKeys, AuthError> {
    match load(dir) {
        Err(AuthError::NoKeys) => {}
        loaded => return loaded,
    }
    let mut keys = ServerKeys::generate()?;
    if let Some(pem) = sealed_under(dir)? {
        keys.sealing = pem;
    }
    let secret = dir.join(SECRET);
    match staged(dir, &keys)?.persist_noclobber(&secret) {
        Ok(_) => {}
        // Another process made them in the meantime: those are the server's.
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {}
        // Some filesystems have no way to refuse to replace a file.
        Err(e) => {
            e.file.persist(&secret).map_err(|e| e.error)?;
        }
    }
    load(dir)
}

/// New keys in `dir` in place of any there. Every token is refused from then
/// on, and nothing sealed before opens: app passwords are made again, and
/// authenticator apps set up again ([`crate::second_factor::forget_totp`]).
/// If this fails, the keys are as they were.
pub fn regenerate(dir: &Path) -> Result<ServerKeys, AuthError> {
    let keys = ServerKeys::generate()?;
    staged(dir, &keys)?
        .persist(dir.join(SECRET))
        .map_err(|e| e.error)?;
    // Nothing reads these now, so one that cannot be removed is no failure.
    for retired in [SEALED_UNDER, RETIRED_PUBLIC] {
        let _ = fs::remove_file(dir.join(retired));
    }
    Ok(keys)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The file a server that signed with Ed25519 has, as `pem` writes it: the
    /// PKCS#8 of the seed that is 32 sevens.
    fn old_pem() -> String {
        let mut der = unhex("302e020100300506032b657004220420").unwrap();
        der.extend([7; 32]);
        pem::encode(&pem::Pem::new("PRIVATE KEY", der))
    }

    fn message(e: AuthError) -> String {
        e.to_string()
    }

    #[test]
    fn a_secret_is_written_once_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let auth = dir.path().join("auth");
        assert!(matches!(load(&auth), Err(AuthError::NoKeys)));
        let made = load_or_generate(&auth).unwrap();
        let again = load_or_generate(&auth).unwrap();
        assert_eq!(made.tokens, again.tokens);
        assert_eq!(made.sealing, again.sealing);
        assert_ne!(made.tokens, made.sealing);
        assert!(!auth.join(SEALED_UNDER).exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&auth.join(SECRET)), 0o600);
            assert_eq!(mode(&auth), 0o700);
        }
        let other = load_or_generate(&dir.path().join("other")).unwrap();
        assert_ne!(made.tokens, other.tokens);
    }

    /// The expected keys were computed apart from this code, by RFC 5869 over
    /// the PEM, so a change here that would lose what servers have sealed
    /// fails.
    #[test]
    fn a_server_that_signed_with_ed25519_still_opens_what_it_sealed() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(SEALED_UNDER), old_pem()).unwrap();
        let moved = load_or_generate(dir.path()).unwrap();
        assert_eq!(
            hex(&crate::app_passwords::app_password_key(&moved)),
            "a76d1e0edd08febfac344f5789d40a9e0c8c35a96509a9fd4faadc273b8f143e"
        );
        assert_eq!(
            hex(&crate::second_factor::totp_key(&moved)),
            "d56e18a1bb82980b4a2744b069369f0c92c3db32da8a5d59f27095bb533df6c0"
        );
        // Its tokens' key is new, and owes nothing to the old one.
        assert_ne!(moved.tokens, moved.sealing);
        assert_eq!(moved.tokens.len(), 32);
        assert_eq!(
            fs::read_to_string(dir.path().join(SEALED_UNDER)).unwrap(),
            old_pem(),
            "the file is left as it was"
        );
        // Started again, without the file now, it is the same server.
        fs::remove_file(dir.path().join(SEALED_UNDER)).unwrap();
        let again = load_or_generate(dir.path()).unwrap();
        assert_eq!((again.tokens, again.sealing), (moved.tokens, moved.sealing));
    }

    /// An older version started on a newer one's directory makes itself a PEM.
    #[test]
    fn a_pem_that_turns_up_later_does_not_change_the_keys() {
        let dir = tempfile::tempdir().unwrap();
        let made = load_or_generate(dir.path()).unwrap();
        fs::write(dir.path().join(SEALED_UNDER), old_pem()).unwrap();
        let again = load_or_generate(dir.path()).unwrap();
        assert_eq!((again.tokens, again.sealing), (made.tokens, made.sealing));
    }

    #[test]
    fn servers_starting_at_once_agree_on_the_keys() {
        let dir = tempfile::tempdir().unwrap();
        let start = std::sync::Barrier::new(8);
        let made: Vec<_> = std::thread::scope(|s| {
            let started: Vec<_> = (0..8)
                .map(|_| {
                    s.spawn(|| {
                        start.wait();
                        load_or_generate(dir.path()).unwrap()
                    })
                })
                .collect();
            started.into_iter().map(|t| t.join().unwrap()).collect()
        });
        assert!(made.iter().all(|k| k.tokens == made[0].tokens));
        let mut left: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|f| f.unwrap().file_name())
            .collect();
        left.sort();
        assert_eq!(left, [".gitignore", SECRET]);
    }

    #[test]
    fn a_damaged_file_is_refused_rather_than_used_or_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let secret = "7".repeat(64);
        for bad in [
            String::new(),
            "\n".into(),
            secret.clone(),
            format!("tokens {secret}\n"),
            format!("tokens {secret}\nsealing 77\n"),
            format!("tokens\nsealing {secret}\n"),
            format!("sealing {secret}\ntokens {secret}\n"),
            format!("tokens {secret}\nsealing {}\n", "x".repeat(64)),
            format!("tokens {secret}\nsealing {secret}\nmore\n"),
        ] {
            fs::write(dir.path().join(SECRET), &bad).unwrap();
            let said = message(load_or_generate(dir.path()).unwrap_err());
            assert!(
                said.contains(SECRET) && said.contains("make new keys"),
                "{said}"
            );
            assert_eq!(fs::read_to_string(dir.path().join(SECRET)).unwrap(), bad);
        }
        // With the PEM still there, nobody is told to make new keys, which
        // would lose what is sealed; and doing as it says does not.
        fs::write(dir.path().join(SEALED_UNDER), old_pem()).unwrap();
        let said = message(load(dir.path()).unwrap_err());
        assert!(
            said.contains("delete it") && !said.contains("new keys"),
            "{said}"
        );
        fs::remove_file(dir.path().join(SECRET)).unwrap();
        let moved = load_or_generate(dir.path()).unwrap();
        assert_eq!(moved.sealing, old_pem().as_bytes());

        fs::remove_file(dir.path().join(SECRET)).unwrap();
        let cut_short = pem::encode(&pem::Pem::new("PRIVATE KEY", [0x30, 0]));
        for bad in ["", &cut_short] {
            fs::write(dir.path().join(SEALED_UNDER), bad).unwrap();
            assert!(message(load_or_generate(dir.path()).unwrap_err()).contains(SEALED_UNDER));
            assert!(!dir.path().join(SECRET).exists());
        }
    }

    #[test]
    fn new_keys_leave_nothing_of_the_old() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(SEALED_UNDER), old_pem()).unwrap();
        fs::write(dir.path().join(RETIRED_PUBLIC), "public").unwrap();
        let before = load_or_generate(dir.path()).unwrap();
        let after = regenerate(dir.path()).unwrap();
        assert_ne!(before.tokens, after.tokens);
        assert_ne!(before.sealing, after.sealing);
        assert_eq!(load(dir.path()).unwrap().sealing, after.sealing);
        assert!(!dir.path().join(SEALED_UNDER).exists());
        assert!(!dir.path().join(RETIRED_PUBLIC).exists());
    }

    #[test]
    fn new_keys_that_cannot_be_written_leave_the_old() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(SEALED_UNDER), old_pem()).unwrap();
        // A directory, which no file can be put in the place of.
        fs::create_dir_all(dir.path().join(SECRET).join("in the way")).unwrap();
        assert!(regenerate(dir.path()).is_err());
        assert!(dir.path().join(SEALED_UNDER).exists());
        assert!(dir.path().join(SECRET).join("in the way").exists());
    }

    #[test]
    fn a_short_secret_makes_no_keys() {
        assert!(ServerKeys::from_secret(&[]).is_err());
        assert!(ServerKeys::from_secret(&[7; 31]).is_err());
        assert!(ServerKeys::from_secret(&[7; 32]).is_ok());
    }

    #[test]
    fn each_use_has_a_key_of_its_own() {
        let keys = ServerKeys::from_secret(&[7; 32]).unwrap();
        assert_eq!(
            hex(&keys.token(Token::Access)),
            "6ffe41b80a5529feed5445010335aa148dddcf84f11195aaea606ed9952fe72c"
        );
        let all = [
            keys.token(Token::Access),
            keys.token(Token::Invite),
            keys.token(Token::OAuthClient),
            crate::app_passwords::app_password_key(&keys),
            crate::second_factor::totp_key(&keys),
        ];
        for (n, key) in all.iter().enumerate() {
            assert!(!all[..n].contains(key));
        }
    }

    #[test]
    fn keys_do_not_print() {
        let keys = ServerKeys::from_secret(&[7; 32]).unwrap();
        assert_eq!(format!("{keys:?}"), "ServerKeys(..)");
    }
}
