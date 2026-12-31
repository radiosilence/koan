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
//! own ([`open`]); one given a secret another way, such as from its
//! environment, makes the keys from it ([`ServerKeys::from_secret`]).
//!
//! # `server.key`
//!
//! Three lines of ASCII, each ended by a line feed, and nothing else:
//!
//! ```text
//! tokens <32 bytes>
//! sealing <32 bytes, or every byte of the PEM file an older server had>
//! sha256 <SHA-256 of the two lines above, line feeds included>
//! ```
//!
//! Bytes are lowercase hex. The digest is there to notice a file that was cut
//! short or damaged; whoever can change the file can write another.
//!
//! # The check on the sealing secret
//!
//! A sealing secret that is not the one the database was sealed under opens
//! nothing and says nothing. So the database holds a value only the right
//! secret gives, in the one row of `koan_auth_sealing`, as lowercase hex:
//!
//! ```text
//! HKDF-SHA256(IKM = sealing, salt = "koan", info = "sealing key check v1", L = 32)
//! ```
//!
//! It is an output of the derivation that makes the sealing keys, under a label
//! of its own, and an output for one label says nothing of another's (RFC 5869
//! §3.2). Any program with an HKDF can work it out from `server.key` and
//! compare. The table has no version of its own and an older build ignores it,
//! so it stands in the way of no return to one.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use parking_lot::{Mutex, RwLock};
use rusqlite::{Connection, OptionalExtension};

use crate::AuthError;

const SECRET: &str = "server.key";
/// The Ed25519 private key of a server set up before `server.key`, whose app
/// passwords and authenticator app secrets are sealed under it. Read only to
/// make a `server.key` where there is none: one that turns up later is an
/// older version's doing, and what that version seals under it does not open
/// here ([`Sealed::warning`]).
const SEALED_UNDER: &str = "ed25519.pem";
/// The public half of that key, which nothing reads.
const RETIRED_PUBLIC: &str = "ed25519.pub.pem";

/// The size of a secret made here, and the least one made elsewhere may be.
const SECRET_LEN: usize = 32;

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
    held: Arc<RwLock<Secrets>>,
    follow: Option<Arc<Follow>>,
}

#[derive(Clone, PartialEq, Eq)]
struct Secrets {
    tokens: Vec<u8>,
    sealing: Vec<u8>,
}

/// Where a running server looks for keys made in place of its own.
struct Follow {
    dir: PathBuf,
    recorded: Box<dyn Fn() -> Result<Option<String>, AuthError> + Send + Sync>,
    /// The file last looked at.
    seen: Mutex<Option<Written>>,
}

/// What tells one `server.key` from another put in its place: when it was
/// written and, a clock's tick being long enough for two, its inode.
type Written = (SystemTime, u64);

fn written(dir: &Path) -> std::io::Result<Written> {
    let file = fs::metadata(dir.join(SECRET))?;
    #[cfg(unix)]
    let inode = std::os::unix::fs::MetadataExt::ino(&file);
    #[cfg(not(unix))]
    let inode = 0;
    Ok((file.modified()?, inode))
}

impl std::fmt::Debug for ServerKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ServerKeys(..)")
    }
}

impl ServerKeys {
    /// New keys, kept nowhere: what they sign or seal ends with them.
    pub fn generate() -> Result<Self, AuthError> {
        Ok(Secrets::generate()?.into())
    }

    /// The keys of a secret kept elsewhere: at least 32 bytes, all of them
    /// from a random source.
    pub fn from_secret(secret: &[u8]) -> Result<Self, AuthError> {
        if secret.len() < SECRET_LEN || is_zero(secret) {
            return Err(AuthError::Other(format!(
                "the server's secret must be at least {SECRET_LEN} random bytes"
            )));
        }
        Ok(Secrets {
            tokens: secret.to_vec(),
            sealing: secret.to_vec(),
        }
        .into())
    }

    /// These keys, changing with `server.key` in `dir` for as long as they are
    /// held: a server that is running when [`regenerate`] replaces the file
    /// takes the new keys at the next use, and the old ones stop working then.
    ///
    /// `recorded` reads the database's check ([`recorded`]). A file that does
    /// not match it, or cannot be read, changes nothing.
    pub fn following(
        self,
        dir: &Path,
        recorded: impl Fn() -> Result<Option<String>, AuthError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            held: self.held,
            follow: Some(Arc::new(Follow {
                dir: dir.to_owned(),
                recorded: Box::new(recorded),
                seen: Mutex::new(None),
            })),
        }
    }

    pub(crate) fn token(&self, kind: Token) -> [u8; 32] {
        self.refresh();
        derive(
            &self.held.read().tokens,
            match kind {
                Token::Access => b"access tokens v1",
                Token::Invite => b"invite tokens v1",
                Token::OAuthClient => b"oauth clients v1",
            },
        )
    }

    /// The key a kind of stored credential is sealed under.
    pub(crate) fn sealing(&self, label: &[u8]) -> [u8; 32] {
        self.refresh();
        self.held.read().sealing(label)
    }

    /// Take the keys in the file followed, if it has been replaced since it was
    /// last looked at.
    fn refresh(&self) {
        let Some(follow) = &self.follow else { return };
        // Whoever else is looking will take what is there. Waiting for them
        // could hold the database handle they are waiting for.
        let (Ok(written), Some(mut seen)) = (written(&follow.dir), follow.seen.try_lock()) else {
            return;
        };
        if *seen == Some(written) {
            return;
        }
        let found = match read(&follow.dir) {
            Ok(found) => found,
            Err(e) => {
                log::error!("the server's keys were replaced, and the new ones not taken: {e}");
                *seen = Some(written);
                return;
            }
        };
        let recorded = match (follow.recorded)() {
            Ok(recorded) => recorded,
            Err(e) => {
                log::warn!("the server's keys were replaced, and could not be checked: {e}");
                return;
            }
        };
        // With no check, new keys are being made, and nothing is sealed. The
        // file is in place before the check is, and is what the next start
        // goes by if that is cut off, so what is sealed from here on is sealed
        // under it.
        if recorded.is_some_and(|recorded| !found.gives(&recorded)) {
            log::error!(
                "the server's keys were replaced, and the new ones not taken: {}",
                not_this_databases()
            );
        } else if *self.held.read() != found {
            *self.held.write() = found;
            log::info!("the server's keys were replaced: the new ones are in use");
        }
        *seen = Some(written);
    }
}

impl From<Secrets> for ServerKeys {
    fn from(secrets: Secrets) -> Self {
        Self {
            held: Arc::new(RwLock::new(secrets)),
            follow: None,
        }
    }
}

impl Secrets {
    fn generate() -> Result<Self, AuthError> {
        let secret = || -> Result<_, AuthError> {
            Ok(unhex(&crate::secret::random_token()?).expect("hex of 32 bytes"))
        };
        Ok(Self {
            tokens: secret()?,
            sealing: secret()?,
        })
    }

    /// What `server.key` holds.
    fn to_text(&self) -> String {
        let secrets = format!(
            "tokens {}\nsealing {}\n",
            hex(&self.tokens),
            hex(&self.sealing)
        );
        let digest = crate::secret::sha256_hex(&secrets);
        format!("{secrets}sha256 {digest}\n")
    }

    /// The secrets in `text`, if it is exactly what [`Secrets::to_text`] writes
    /// for them.
    fn from_text(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        let mut secret = |name: &str| unhex(lines.next()?.strip_prefix(name)?);
        let secrets = Self {
            tokens: secret("tokens ")?,
            sealing: secret("sealing ")?,
        };
        let sound = secrets.tokens.len() == SECRET_LEN
            && !is_zero(&secrets.tokens)
            && (secrets.sealing.len() == SECRET_LEN || is_ed25519_pem(&secrets.sealing))
            && !is_zero(&secrets.sealing);
        (sound && secrets.to_text() == text).then_some(secrets)
    }

    fn sealing(&self, label: &[u8]) -> [u8; 32] {
        derive(&self.sealing, label)
    }

    /// What the database keeps to know the sealing secret by.
    fn check(&self) -> String {
        hex(&self.sealing(b"sealing key check v1"))
    }

    fn gives(&self, recorded: &str) -> bool {
        use subtle::ConstantTimeEq;
        self.check().as_bytes().ct_eq(recorded.as_bytes()).into()
    }

    /// How much the database holds sealed, and how much of it opens under
    /// these.
    fn opens(&self, conn: &Connection) -> rusqlite::Result<Sealed> {
        let mut found = Sealed::default();
        // An authenticator app not confirmed is not in use yet, so its account
        // is not named.
        for (rows, label) in [
            (
                "SELECT user_id, sealed, (SELECT username FROM users WHERE id = user_id)
                 FROM app_passwords",
                crate::app_passwords::SEALING,
            ),
            (
                "SELECT user_id, sealed,
                        (SELECT username FROM users WHERE id = user_id AND confirmed = 1)
                 FROM totp",
                crate::second_factor::SEALING,
            ),
        ] {
            let key = self.sealing(label);
            let mut rows = conn.prepare(rows)?;
            let mut rows = rows.query([])?;
            while let Some(row) = rows.next()? {
                let sealed: Vec<u8> = row.get(1)?;
                found.all += 1;
                if crate::app_passwords::open(&key, row.get(0)?, &sealed).is_some() {
                    found.open += 1;
                    continue;
                }
                let shut = if label == crate::app_passwords::SEALING {
                    &mut found.app_passwords
                } else {
                    &mut found.authenticators
                };
                shut.extend(row.get::<_, Option<String>>(2)?);
            }
        }
        Ok(found)
    }
}

/// What a database holds sealed, by whether some secrets open it.
#[derive(Default)]
struct Sealed {
    all: usize,
    open: usize,
    /// The account of each app password that does not open.
    app_passwords: Vec<String>,
    /// And of each authenticator app that does not, where it is in use.
    authenticators: Vec<String>,
}

impl Sealed {
    /// What to tell the server's owner of what does not open: each is answered
    /// as a wrong password or code, which says nothing of why.
    fn warning(&self) -> Option<String> {
        let shut: Vec<_> = [
            ("app passwords", &self.app_passwords),
            ("authenticator apps", &self.authenticators),
        ]
        .into_iter()
        .filter(|(_, of)| !of.is_empty())
        .map(|(what, of)| {
            let accounts: std::collections::BTreeSet<_> = of.iter().map(String::as_str).collect();
            let accounts: Vec<_> = accounts.into_iter().collect();
            format!("{} {what} (of {})", of.len(), accounts.join(", "))
        })
        .collect();
        (!shut.is_empty()).then(|| {
            format!(
                "some of what the database holds was sealed under a key other than {SECRET}, such \
                 as one an older version made while it ran here, and is refused: {}. Revoke \
                 those app passwords and make them again, and turn two-step sign-in off for \
                 those accounts to set their authenticator apps up again",
                shut.join("; ")
            )
        })
    }
}

/// HKDF-SHA256 of `secret` for the one use `label` names.
fn derive(secret: &[u8], label: &[u8]) -> [u8; 32] {
    hkdf(b"koan", secret, label)
}

/// The first 32 bytes of HKDF-SHA256 (RFC 5869).
fn hkdf(salt: &[u8], secret: &[u8], info: &[u8]) -> [u8; 32] {
    use ring::hkdf;

    let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, salt).extract(secret);
    let mut key = [0u8; 32];
    prk.expand(&[info], hkdf::HKDF_SHA256)
        .and_then(|okm| okm.fill(&mut key))
        .expect("HKDF-SHA256 yields 32 bytes");
    key
}

fn is_zero(secret: &[u8]) -> bool {
    secret.iter().all(|b| *b == 0)
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).ok())
        .collect()
}

/// Whether `pem` is an Ed25519 private key in PKCS#8, by the check the version
/// that signed with it made.
fn is_ed25519_pem(pem: &[u8]) -> bool {
    pem::parse(pem).is_ok_and(|p| {
        p.tag() == "PRIVATE KEY"
            && ring::signature::Ed25519KeyPair::from_pkcs8_maybe_unchecked(p.contents()).is_ok()
    })
}

/// The PEM an older version sealed under, when `dir` has one. As bytes, since
/// that is how it was derived from: a file re-encoded, or its line endings
/// changed, would open nothing.
fn sealed_under(dir: &Path) -> Result<Option<Vec<u8>>, AuthError> {
    match fs::read(dir.join(SEALED_UNDER)) {
        Ok(pem) if is_ed25519_pem(&pem) => Ok(Some(pem)),
        Ok(_) => Err(AuthError::Other(format!(
            "{SEALED_UNDER} is not an Ed25519 private key: it is damaged. Restore it from a \
             backup, or make new keys, which removes every app password and authenticator app"
        ))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// `secrets` in a file beside `server.key`, readable by its owner alone and
/// whole on the disk, for [`publish`] to put in its place.
fn staged(dir: &Path, secrets: &Secrets) -> std::io::Result<tempfile::NamedTempFile> {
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
    file.write_all(secrets.to_text().as_bytes())?;
    file.as_file().sync_all()?;
    Ok(file)
}

/// Put a [`staged`] file in `server.key`'s place in one step, so that a write
/// that fails or is cut off leaves what was there.
fn publish(dir: &Path, file: tempfile::NamedTempFile) -> std::io::Result<()> {
    file.persist(dir.join(SECRET)).map_err(|e| e.error)?;
    // The new name outlives a loss of power once its directory is written too.
    #[cfg(unix)]
    match fs::File::open(dir)?.sync_all() {
        // Some network filesystems cannot, and have no more to offer.
        Err(e)
            if !matches!(
                e.kind(),
                std::io::ErrorKind::InvalidInput | std::io::ErrorKind::Unsupported
            ) =>
        {
            return Err(e);
        }
        _ => {}
    }
    Ok(())
}

fn read(dir: &Path) -> Result<Secrets, AuthError> {
    let text = match fs::read(dir.join(SECRET)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(AuthError::NoKeys),
        Err(e) => return Err(e.into()),
    };
    let secrets = std::str::from_utf8(&text).ok().and_then(Secrets::from_text);
    secrets.ok_or_else(|| {
        // What is sealed is worth more than the tokens, so nobody is told to
        // give it up while the PEM may still bring it back.
        let otherwise = match sealed_under(dir) {
            Ok(Some(_)) => format!(
                "move it out of the directory, keeping it, and start again: a new one is made \
                 from {SEALED_UNDER} if that is what the database was sealed under"
            ),
            _ => NEW_KEYS.to_owned(),
        };
        AuthError::Other(format!(
            "{SECRET} is damaged. Restore it from a backup; without one, {otherwise}"
        ))
    })
}

const NEW_KEYS: &str = "make new keys, which removes every app password and authenticator app";

fn not_this_databases() -> String {
    format!(
        "{SECRET} is not the one this database's app passwords and authenticator apps were sealed \
         under. Put back the one that was, from the backup the database came from; without it, \
         {NEW_KEYS}"
    )
}

/// The database's check on the sealing secret, once a server has recorded it.
pub fn recorded(conn: &Connection) -> Result<Option<String>, AuthError> {
    let known: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'koan_auth_sealing')",
        [],
        |r| r.get(0),
    )?;
    if !known {
        return Ok(None);
    }
    Ok(conn
        .query_row("SELECT verifier FROM koan_auth_sealing", [], |r| r.get(0))
        .optional()?)
}

/// Record what `secrets` are known by, or with `None` that nothing is.
fn record(conn: &Connection, secrets: Option<&Secrets>) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS koan_auth_sealing (
             id       INTEGER PRIMARY KEY CHECK (id = 1),
             verifier TEXT NOT NULL
         );
         DELETE FROM koan_auth_sealing;",
    )?;
    if let Some(secrets) = secrets {
        conn.execute(
            "INSERT INTO koan_auth_sealing (id, verifier) VALUES (1, ?1)",
            [secrets.check()],
        )?;
    }
    Ok(())
}

/// Whether `dir` has a `server.key`, whatever is in it.
pub fn exist(dir: &Path) -> bool {
    dir.join(SECRET).exists()
}

/// The keys in `dir`, which must be the ones `conn`'s database was sealed
/// under. Where there are none they are made, unless something in the database
/// is sealed under keys that are lost.
///
/// This is also how a server that signed with Ed25519 moves: it gets a new
/// secret for its tokens, those signed before are refused, and its PEM's bytes
/// become its sealing secret. The PEM is left for a return to that version.
///
/// Anything sealed under other keys all the same, as an older version seals
/// under the PEM it makes, is named in the log at every start.
///
/// Keys are made and recorded under the database's write lock, so servers
/// starting at once on one database agree on them. `conn` must not be in a
/// transaction.
pub fn open(dir: &Path, conn: &Connection) -> Result<ServerKeys, AuthError> {
    let secrets = matched(dir, conn)?;
    match secrets.opens(conn) {
        Ok(sealed) => {
            if let Some(warning) = sealed.warning() {
                log::warn!("{warning}");
            }
        }
        Err(e) => log::warn!("what the database holds sealed could not be looked at: {e}"),
    }
    Ok(secrets.into())
}

/// The secrets in `dir` and the database's check, agreeing.
fn matched(dir: &Path, conn: &Connection) -> Result<Secrets, AuthError> {
    // The usual start, which writes nothing.
    match read(dir) {
        Ok(secrets) => {
            if let Some(recorded) = recorded(conn)? {
                return check(secrets, &recorded);
            }
        }
        Err(AuthError::NoKeys) => {}
        Err(e) => return Err(e),
    }
    loop {
        if let Some(secrets) = durably(conn, || settle(dir, conn))? {
            return Ok(secrets);
        }
    }
}

/// A step towards that, under the database's write lock: `None` when there is
/// another to take.
fn settle(dir: &Path, conn: &Connection) -> Result<Option<Secrets>, AuthError> {
    let recorded = recorded(conn)?;
    match read(dir) {
        Ok(secrets) => {
            if let Some(recorded) = recorded {
                return check(secrets, &recorded).map(Some);
            }
            // A database from before the check. What it holds sealed says
            // whose it is, unless all of it was sealed under keys retired
            // before the move from the PEM.
            let sealed = secrets.opens(conn)?;
            if sealed.all > 0
                && sealed.open == 0
                && !sealed_under(dir).is_ok_and(|pem| pem.as_ref() == Some(&secrets.sealing))
            {
                return Err(AuthError::Other(not_this_databases()));
            }
            record(conn, Some(&secrets))?;
            Ok(Some(secrets))
        }
        Err(AuthError::NoKeys) => {
            let secrets = successor(dir, conn, recorded.as_deref())?;
            // The check on keys that are gone goes first, on its own: cut off
            // after the new file is in place, it would have that refused.
            if recorded.is_some_and(|recorded| !secrets.gives(&recorded)) {
                record(conn, None)?;
                return Ok(None);
            }
            let file = staged(dir, &secrets)?;
            record(conn, Some(&secrets))?;
            publish(dir, file)?;
            Ok(Some(secrets))
        }
        Err(e) => Err(e),
    }
}

fn check(secrets: Secrets, recorded: &str) -> Result<Secrets, AuthError> {
    match secrets.gives(recorded) {
        true => Ok(secrets),
        false => Err(AuthError::Other(not_this_databases())),
    }
}

/// The secrets of a server with none, which are refused it while it needs the
/// ones that are gone.
fn successor(dir: &Path, conn: &Connection, recorded: Option<&str>) -> Result<Secrets, AuthError> {
    let mut secrets = Secrets::generate()?;
    let pem = sealed_under(dir)?;
    let had_pem = pem.is_some();
    if let Some(pem) = pem {
        secrets.sealing = pem;
    }
    let sealed = secrets.opens(conn)?;
    // What a PEM must be to stand in for a key that is gone. With no check yet,
    // the database is an older version's, and the PEM what it sealed under.
    let the_same = had_pem
        && match recorded {
            Some(recorded) => {
                secrets.gives(recorded) || (sealed.all > 0 && sealed.open == sealed.all)
            }
            None => true,
        };
    if !the_same && sealed.all > 0 {
        return Err(AuthError::Other(format!(
            "{SECRET} is missing, and the database holds app passwords or authenticator apps \
             sealed under it. Restore it from the backup the database came from; without one, \
             {NEW_KEYS}"
        )));
    }
    if !the_same && recorded.is_some() {
        log::warn!(
            "{SECRET} is missing. Nothing was sealed under it, so new keys are made: invites are \
             sent again, and OAuth clients register again"
        );
    }
    Ok(secrets)
}

/// What [`regenerate`] ended besides every token.
#[derive(Debug)]
pub struct Regenerated {
    /// The accounts whose authenticator app was turned off.
    pub authenticators: Vec<i64>,
    /// How many app passwords were removed.
    pub app_passwords: usize,
    /// Files holding the keys an older version used that could not be removed.
    pub left: Vec<(PathBuf, std::io::Error)>,
}

/// New keys in `dir` in place of any there, damaged and missing ones included.
/// Every token is refused from then on, and what was sealed is removed, since
/// nothing could open it: app passwords are made again, and authenticator apps
/// set up again ([`crate::second_factor::forget_totp`]).
///
/// Cut off at any point, it can be run again to finish it. Until then the
/// server starts, with the old keys if they were sound or with the new. For
/// that, what was sealed goes first, and the database's check with it, to come
/// back with the new file: no account is left asking for a code nothing can
/// check, and no file is refused for a check that is not its own.
pub fn regenerate(dir: &Path, conn: &Connection) -> Result<Regenerated, AuthError> {
    let secrets = Secrets::generate()?;
    // Written before anything is given up, so that a full disk or a directory
    // that cannot be written to costs nothing.
    let file = staged(dir, &secrets)?;
    let mut ended = durably(conn, || retire(conn))?;
    let more = durably(conn, || {
        // A server still running may have sealed something since.
        let more = retire(conn)?;
        record(conn, Some(&secrets))?;
        publish(dir, file)?;
        Ok::<_, AuthError>(more)
    })?;
    ended.authenticators.extend(more.authenticators);
    ended.app_passwords += more.app_passwords;
    for retired in [SEALED_UNDER, RETIRED_PUBLIC].map(|name| dir.join(name)) {
        match fs::remove_file(&retired) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => ended.left.push((retired, e)),
            _ => {}
        }
    }
    Ok(ended)
}

/// Delete every account and all it signs in by, and then the keys in `dir`, for
/// a server to begin again.
///
/// The accounts go first: a server without the keys to what it holds sealed
/// does not start. So does the check on the keys, so that whichever are made
/// next are taken. A server that is running has the old ones until there are
/// new, and is best restarted: what it seals under them is lost.
pub fn reset(dir: &Path, conn: &Connection) -> Result<(), AuthError> {
    durably(conn, || {
        crate::users::delete_all_users(conn)?;
        Ok(record(conn, None)?)
    })?;
    match fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(AuthError::Other(format!(
            "the accounts are deleted, and the keys in {} could not be: {e}",
            dir.display()
        ))),
        _ => Ok(()),
    }
}

/// Remove everything sealed, and the check on what it was sealed under.
fn retire(conn: &Connection) -> Result<Regenerated, AuthError> {
    let authenticators = crate::second_factor::forget_totp(conn)?;
    let app_passwords = crate::app_passwords::forget_app_passwords(conn)?;
    record(conn, None)?;
    Ok(Regenerated {
        authenticators,
        app_passwords,
        left: Vec::new(),
    })
}

/// Run `f` as one transaction that is on the disk when this returns, however
/// little the connection otherwise asks for.
fn durably<T>(conn: &Connection, f: impl FnOnce() -> Result<T, AuthError>) -> Result<T, AuthError> {
    let usual: i64 = conn.query_row("PRAGMA synchronous", [], |r| r.get(0))?;
    conn.pragma_update(None, "synchronous", "FULL")?;
    let done = crate::sql::atomically(conn, f);
    conn.pragma_update(None, "synchronous", usual)?;
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Role;
    use crate::app_passwords::{app_password_key, create_app_password};
    use crate::schema::{test_db, test_file_db};
    use crate::second_factor::totp_key;

    /// The file a server that signed with Ed25519 has, as `pem` writes it: the
    /// PKCS#8 of the seed that is 32 sevens.
    fn old_pem() -> String {
        let mut der = unhex("302e020100300506032b657004220420").unwrap();
        der.extend([7; 32]);
        pem::encode(&pem::Pem::new("PRIVATE KEY", der))
    }

    fn text(dir: &Path) -> String {
        fs::read_to_string(dir.join(SECRET)).unwrap()
    }

    fn refused(dir: &Path, conn: &Connection) -> String {
        open(dir, conn).unwrap_err().to_string()
    }

    fn same(a: &ServerKeys, b: &ServerKeys) -> bool {
        *a.held.read() == *b.held.read()
    }

    /// An account with an app password and an authenticator app, sealed under
    /// `keys`, and a session.
    fn seal_something(conn: &Connection, keys: &ServerKeys, name: &str) -> i64 {
        let user = crate::users::create_user(conn, name, "a password", Role::Admin).unwrap();
        let secret = crate::second_factor::begin_totp(conn, &totp_key(keys), user).unwrap();
        let step = crate::totp::step(crate::clock::unix_secs());
        let code = format!("{:06}", crate::totp::hotp(&secret, step as u64));
        crate::second_factor::confirm_totp(conn, &totp_key(keys), user, &code).unwrap();
        create_app_password(conn, &app_password_key(keys), user, "phone").unwrap();
        let later = crate::clock::unix_secs() + 3600;
        crate::sessions::store_refresh_token(conn, name, user, later).unwrap();
        user
    }

    fn sealed(conn: &Connection) -> i64 {
        conn.query_row(
            "SELECT (SELECT COUNT(*) FROM app_passwords) + (SELECT COUNT(*) FROM totp)",
            [],
            |r| r.get(0),
        )
        .unwrap()
    }

    /// Run `f` with the database losing its last write: the transaction that
    /// records a check does not commit, its file already in place. It is what
    /// a loss of power between the two leaves.
    fn losing_the_check<T>(conn: &Connection, f: impl FnOnce() -> T) -> T {
        conn.execute_batch(
            "CREATE TABLE lost (x INTEGER REFERENCES users(id) DEFERRABLE INITIALLY DEFERRED);
             CREATE TRIGGER lose AFTER INSERT ON koan_auth_sealing
             BEGIN INSERT INTO lost VALUES (-1); END",
        )
        .unwrap();
        let done = f();
        conn.execute_batch("DROP TRIGGER lose; DROP TABLE lost")
            .unwrap();
        done
    }

    /// What `f` logs as a warning, on the thread it is called on.
    fn warned<T>(f: impl FnOnce() -> T) -> (T, Vec<String>) {
        use std::cell::RefCell;
        thread_local!(static WARNED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) });
        struct Keep;
        impl log::Log for Keep {
            fn enabled(&self, _: &log::Metadata) -> bool {
                true
            }
            fn log(&self, record: &log::Record) {
                if record.level() == log::Level::Warn {
                    WARNED.with_borrow_mut(|all| all.push(record.args().to_string()));
                }
            }
            fn flush(&self) {}
        }
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            log::set_logger(&Keep).expect("no other test in this binary sets a logger");
            log::set_max_level(log::LevelFilter::Warn);
        });
        WARNED.take();
        let done = f();
        (done, WARNED.take())
    }

    /// The digests were computed apart from this code, by SHA-256 and RFC 5869.
    #[test]
    fn the_file_and_the_databases_check_are_as_documented() {
        let secrets = Secrets {
            tokens: vec![1; 32],
            sealing: vec![7; 32],
        };
        let written = format!(
            "tokens {}\nsealing {}\nsha256 \
             4e944432d7f399ea9d5969b17994815c5b87c11b4d630a839f4e67bb57358762\n",
            "01".repeat(32),
            "07".repeat(32)
        );
        assert_eq!(secrets.to_text(), written);
        assert!(Secrets::from_text(&written).unwrap() == secrets);
        let check = "8523cb93366dd989b51e0cb8cfbef513cd0607e434edce5bdb8451e74ee9848a";
        assert_eq!(secrets.check(), check);

        let conn = test_db();
        assert_eq!(recorded(&conn).unwrap(), None);
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(SECRET), &written).unwrap();
        open(dir.path(), &conn).unwrap();
        assert_eq!(recorded(&conn).unwrap().as_deref(), Some(check));
        let row: (i64, String) = conn
            .query_row("SELECT id, verifier FROM koan_auth_sealing", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(row, (1, check.to_owned()));
    }

    /// RFC 5869 Appendix A, the first 32 bytes of each.
    #[test]
    fn rfc_5869_sha_256_examples() {
        let range = |from: u8, to: u8| (from..=to).collect::<Vec<u8>>();
        for (salt, secret, info, okm) in [
            (
                range(0, 0x0c),
                vec![0x0b; 22],
                range(0xf0, 0xf9),
                "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf",
            ),
            (
                range(0x60, 0xaf),
                range(0, 0x4f),
                range(0xb0, 0xff),
                "b11e398dc80327a1c8e7f78c596a49344f012eda2d4efad8a050cc4c19afa97c",
            ),
            (
                vec![],
                vec![0x0b; 22],
                vec![],
                "8da4e775a563c18f715f802a063c5a31b8a11f5c5ee1879ec3454e5f3c738d2d",
            ),
        ] {
            assert_eq!(hex(&hkdf(&salt, &secret, &info)), okm);
        }
    }

    #[test]
    fn a_secret_is_written_once_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let auth = dir.path().join("auth");
        let conn = test_db();
        assert!(!exist(&auth));
        let made = open(&auth, &conn).unwrap();
        assert!(exist(&auth));
        assert!(same(&made, &open(&auth, &conn).unwrap()));
        assert_ne!(made.held.read().tokens, made.held.read().sealing);
        assert!(!auth.join(SEALED_UNDER).exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&auth.join(SECRET)), 0o600);
            assert_eq!(mode(&auth), 0o700);
        }
        let other = open(&dir.path().join("other"), &test_db()).unwrap();
        assert!(!same(&made, &other));
    }

    /// The expected keys were computed apart from this code, by RFC 5869 over
    /// the PEM, so a change here that would lose what servers have sealed
    /// fails.
    #[test]
    fn a_server_that_signed_with_ed25519_still_opens_what_it_sealed() {
        let dir = tempfile::tempdir().unwrap();
        let conn = test_db();
        fs::write(dir.path().join(SEALED_UNDER), old_pem()).unwrap();
        let old = ServerKeys::from_secret(old_pem().as_bytes()).unwrap();
        seal_something(&conn, &old, "ann");
        let moved = open(dir.path(), &conn).unwrap();
        assert_eq!(
            hex(&app_password_key(&moved)),
            "a76d1e0edd08febfac344f5789d40a9e0c8c35a96509a9fd4faadc273b8f143e"
        );
        assert_eq!(
            hex(&totp_key(&moved)),
            "d56e18a1bb82980b4a2744b069369f0c92c3db32da8a5d59f27095bb533df6c0"
        );
        assert_eq!(
            recorded(&conn).unwrap().as_deref(),
            Some("60f45e7a5e4a1a488a003291191ce07c9579f48a556c37ae4adf453710fe6373")
        );
        // Its tokens' key is new, and owes nothing to the old one.
        assert_ne!(moved.held.read().tokens, moved.held.read().sealing);
        assert_eq!(moved.held.read().tokens.len(), 32);
        assert_eq!(
            fs::read_to_string(dir.path().join(SEALED_UNDER)).unwrap(),
            old_pem(),
            "the file is left as it was"
        );
        // Started again, without the file now, it is the same server.
        fs::remove_file(dir.path().join(SEALED_UNDER)).unwrap();
        assert!(same(&moved, &open(dir.path(), &conn).unwrap()));
    }

    /// Making new keys on an older version left app passwords in the database
    /// that no key opens. They hold up no upgrade, whichever step it stops at.
    #[test]
    fn what_an_older_version_retired_does_not_stop_the_move() {
        let dir = tempfile::tempdir().unwrap();
        let conn = test_db();
        fs::write(dir.path().join(SEALED_UNDER), old_pem()).unwrap();
        seal_something(&conn, &ServerKeys::generate().unwrap(), "ann");
        let moved = open(dir.path(), &conn).unwrap();
        // The file put in place, and the power lost before the database's
        // write.
        record(&conn, None).unwrap();
        assert!(same(&moved, &open(dir.path(), &conn).unwrap()));
        assert!(recorded(&conn).unwrap().is_some());
    }

    /// An older version started on a newer one's directory makes itself a PEM.
    #[test]
    fn a_pem_that_turns_up_later_does_not_change_the_keys() {
        let dir = tempfile::tempdir().unwrap();
        let conn = test_db();
        let made = open(dir.path(), &conn).unwrap();
        seal_something(&conn, &made, "ann");
        fs::write(dir.path().join(SEALED_UNDER), old_pem()).unwrap();
        assert!(same(&made, &open(dir.path(), &conn).unwrap()));
        // Nor does it stand in for them once they are lost.
        fs::remove_file(dir.path().join(SECRET)).unwrap();
        assert!(refused(dir.path(), &conn).contains("is missing"));
    }

    #[test]
    fn servers_starting_at_once_agree_on_the_keys() {
        for pem in [None, Some(old_pem())] {
            let home = tempfile::tempdir().unwrap();
            let (dir, db) = (home.path().join("auth"), home.path().join("koan.db"));
            drop(test_file_db(&db));
            let mut expected = vec![".gitignore", SECRET];
            if let Some(pem) = pem {
                fs::create_dir(&dir).unwrap();
                fs::write(dir.join(SEALED_UNDER), pem).unwrap();
                expected.insert(1, SEALED_UNDER);
            }
            let start = std::sync::Barrier::new(8);
            let made: Vec<_> = std::thread::scope(|s| {
                let started: Vec<_> = (0..8)
                    .map(|_| {
                        s.spawn(|| {
                            let conn = Connection::open(&db).unwrap();
                            conn.busy_timeout(std::time::Duration::from_secs(30))
                                .unwrap();
                            start.wait();
                            open(&dir, &conn).unwrap()
                        })
                    })
                    .collect();
                started.into_iter().map(|t| t.join().unwrap()).collect()
            });
            assert!(made.iter().all(|keys| same(keys, &made[0])));
            assert!(read(&dir).unwrap() == *made[0].held.read());
            let check = recorded(&Connection::open(&db).unwrap()).unwrap();
            assert_eq!(check, Some(made[0].held.read().check()));
            let mut left: Vec<_> = fs::read_dir(&dir)
                .unwrap()
                .map(|f| f.unwrap().file_name())
                .collect();
            left.sort();
            assert_eq!(left, expected);
        }
    }

    #[test]
    fn a_file_cut_short_anywhere_or_altered_is_refused_and_kept() {
        for pem in [None, Some(old_pem())] {
            let dir = tempfile::tempdir().unwrap();
            let conn = test_db();
            if let Some(pem) = &pem {
                fs::write(dir.path().join(SEALED_UNDER), pem).unwrap();
            }
            let made = open(dir.path(), &conn).unwrap();
            let check = recorded(&conn).unwrap();
            let whole = text(dir.path());
            let mut bad: Vec<Vec<u8>> = (0..whole.len())
                .map(|len| whole.as_bytes()[..len].to_vec())
                .collect();
            for at in 0..whole.len() {
                let mut altered = whole.clone().into_bytes();
                altered[at] = if altered[at] == b'0' { b'1' } else { b'0' };
                bad.push(altered);
            }
            bad.extend([
                whole.to_uppercase().into_bytes(),
                whole.replace('\n', "\r\n").into_bytes(),
                format!("{whole}\n").into_bytes(),
                format!(" {whole}").into_bytes(),
                vec![0; whole.len()],
                vec![0xff; whole.len()],
            ]);
            for bad in bad {
                fs::write(dir.path().join(SECRET), &bad).unwrap();
                let said = refused(dir.path(), &conn);
                assert!(said.contains("server.key is damaged"), "{said}");
                assert_eq!(said.contains("make new keys"), pem.is_none(), "{said}");
                assert_eq!(said.contains("keeping it"), pem.is_some(), "{said}");
                assert_eq!(fs::read(dir.path().join(SECRET)).unwrap(), bad);
                assert_eq!(recorded(&conn).unwrap(), check);
            }
            // Doing as it says loses nothing sealed.
            if pem.is_some() {
                seal_something(&conn, &made, "ann");
                fs::rename(dir.path().join(SECRET), dir.path().join("server.key.bad")).unwrap();
                let again = open(dir.path(), &conn).unwrap();
                assert_eq!(app_password_key(&again), app_password_key(&made));
                assert_ne!(again.held.read().tokens, made.held.read().tokens);
            }
        }
    }

    /// Whole files, their digests right, that hold no usable secret.
    #[test]
    fn a_secret_of_the_wrong_kind_is_refused() {
        let ok = vec![7u8; 32];
        for (tokens, sealing) in [
            (vec![0; 32], ok.clone()),
            (ok.clone(), vec![0; 32]),
            (vec![7; 31], ok.clone()),
            (vec![7; 33], ok.clone()),
            (ok.clone(), vec![7; 31]),
            (ok.clone(), vec![7; 64]),
            (ok.clone(), old_pem().into_bytes()[..60].to_vec()),
            (old_pem().into_bytes(), ok.clone()),
            (vec![], ok.clone()),
            (ok.clone(), vec![]),
        ] {
            assert!(Secrets::from_text(&Secrets { tokens, sealing }.to_text()).is_none());
        }
        let moved = Secrets {
            tokens: ok,
            sealing: old_pem().into_bytes(),
        };
        assert!(Secrets::from_text(&moved.to_text()).unwrap() == moved);

        assert!(ServerKeys::from_secret(&[]).is_err());
        assert!(ServerKeys::from_secret(&[7; 31]).is_err());
        assert!(ServerKeys::from_secret(&[0; 64]).is_err());
        assert!(ServerKeys::from_secret(&[7; 32]).is_ok());
    }

    #[test]
    fn a_pem_that_is_not_an_ed25519_private_key_is_not_moved() {
        let dir = tempfile::tempdir().unwrap();
        let conn = test_db();
        let rng = ring::rand::SystemRandom::new();
        let p256 = ring::signature::EcdsaKeyPair::generate_pkcs8(
            &ring::signature::ECDSA_P256_SHA256_ASN1_SIGNING,
            &rng,
        )
        .unwrap();
        let der = pem::parse(old_pem()).unwrap().into_contents();
        let encoded = |tag: &str, der: &[u8]| pem::encode(&pem::Pem::new(tag, der)).into_bytes();
        let mut bad = vec![
            Vec::new(),
            encoded("PRIVATE KEY", p256.as_ref()),
            encoded("PRIVATE KEY", &[7; 48]),
            encoded("PUBLIC KEY", &der),
        ];
        // Cut short in the file, and cut short before it was encoded. All but
        // the line ending is needed for it to be read as a PEM at all.
        let ends = old_pem().trim_end().len();
        bad.extend((0..ends).map(|len| old_pem().into_bytes()[..len].to_vec()));
        bad.extend((0..der.len()).map(|len| encoded("PRIVATE KEY", &der[..len])));
        for bad in bad {
            fs::write(dir.path().join(SEALED_UNDER), &bad).unwrap();
            let said = refused(dir.path(), &conn);
            assert!(said.contains(SEALED_UNDER), "{said}");
            assert!(!exist(dir.path()));
            assert_eq!(recorded(&conn).unwrap(), None);
        }
        // What `ring` writes, with the public key beside the private.
        let v2 = ring::signature::Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let v2 = encoded("PRIVATE KEY", v2.as_ref());
        fs::write(dir.path().join(SEALED_UNDER), &v2).unwrap();
        assert_eq!(open(dir.path(), &conn).unwrap().held.read().sealing, v2);
    }

    #[test]
    fn another_databases_key_is_refused() {
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (db_a, db_b) = (test_db(), test_db());
        let keys = open(a.path(), &db_a).unwrap();
        open(b.path(), &db_b).unwrap();
        let (text_a, text_b) = (text(a.path()), text(b.path()));

        // Refused before anything is sealed, and after.
        for sealed in [false, true] {
            if sealed {
                seal_something(&db_a, &keys, "ann");
            }
            fs::write(a.path().join(SECRET), &text_b).unwrap();
            assert!(refused(a.path(), &db_a).contains("not the one this database's"));
            assert_eq!(text(a.path()), text_b);
            fs::write(a.path().join(SECRET), &text_a).unwrap();
            assert!(same(&keys, &open(a.path(), &db_a).unwrap()));
        }

        // A database from before the check is known by what it holds, and one
        // that holds nothing takes the key it is given.
        record(&db_a, None).unwrap();
        fs::write(a.path().join(SECRET), &text_b).unwrap();
        assert!(refused(a.path(), &db_a).contains("not the one this database's"));
        assert_eq!(recorded(&db_a).unwrap(), None);
        fs::write(a.path().join(SECRET), &text_a).unwrap();
        open(a.path(), &db_a).unwrap();
        assert_eq!(recorded(&db_a).unwrap(), Some(keys.held.read().check()));
        open(b.path(), &test_db()).unwrap();
    }

    #[test]
    fn lost_keys_are_made_again_only_when_nothing_was_sealed_under_them() {
        let dir = tempfile::tempdir().unwrap();
        let conn = test_db();
        let first = open(dir.path(), &conn).unwrap();
        fs::remove_file(dir.path().join(SECRET)).unwrap();
        let second = open(dir.path(), &conn).unwrap();
        assert!(!same(&first, &second));
        assert_eq!(recorded(&conn).unwrap(), Some(second.held.read().check()));

        seal_something(&conn, &second, "ann");
        let kept = text(dir.path());
        fs::remove_dir_all(dir.path()).unwrap();
        // With the check, and in a database that has lost it.
        for _ in 0..2 {
            let said = refused(dir.path(), &conn);
            assert!(said.contains("server.key is missing"), "{said}");
            assert!(!dir.path().exists());
            assert_eq!(sealed(&conn), 2);
            record(&conn, None).unwrap();
        }
        fs::create_dir(dir.path()).unwrap();
        fs::write(dir.path().join(SECRET), kept).unwrap();
        assert!(same(&second, &open(dir.path(), &conn).unwrap()));
    }

    /// A PEM damaged before the move, so that nothing opened under it, and put
    /// right since.
    #[test]
    fn a_pem_that_opens_everything_sealed_is_the_right_one() {
        let dir = tempfile::tempdir().unwrap();
        let conn = test_db();
        let old = ServerKeys::from_secret(old_pem().as_bytes()).unwrap();
        seal_something(&conn, &old, "ann");
        fs::write(dir.path().join(SEALED_UNDER), old_pem().trim_end()).unwrap();
        assert_ne!(
            app_password_key(&open(dir.path(), &conn).unwrap()),
            app_password_key(&old)
        );
        fs::write(dir.path().join(SEALED_UNDER), old_pem()).unwrap();
        fs::remove_file(dir.path().join(SECRET)).unwrap();
        let again = open(dir.path(), &conn).unwrap();
        assert_eq!(app_password_key(&again), app_password_key(&old));
        assert!(same(&again, &open(dir.path(), &conn).unwrap()));
    }

    #[test]
    fn new_keys_leave_nothing_of_the_old() {
        let dir = tempfile::tempdir().unwrap();
        let conn = test_db();
        fs::write(dir.path().join(SEALED_UNDER), old_pem()).unwrap();
        fs::write(dir.path().join(RETIRED_PUBLIC), "public").unwrap();
        let before = open(dir.path(), &conn).unwrap();
        let ann = seal_something(&conn, &before, "ann");
        let ended = regenerate(dir.path(), &conn).unwrap();
        assert_eq!((ended.authenticators, ended.app_passwords), (vec![ann], 1));
        assert!(ended.left.is_empty());
        assert_eq!(sealed(&conn), 0);
        // Its authenticator app was its only second factor.
        assert!(!crate::second_factor::enabled(&conn, ann).unwrap());
        assert!(
            crate::sessions::get_valid_refresh_token(&conn, "ann")
                .unwrap()
                .is_none()
        );
        let after = open(dir.path(), &conn).unwrap();
        let (before, after) = (before.held.read(), after.held.read());
        assert_ne!(before.tokens, after.tokens);
        assert_ne!(before.sealing, after.sealing);
        assert!(!dir.path().join(SEALED_UNDER).exists());
        assert!(!dir.path().join(RETIRED_PUBLIC).exists());
    }

    /// The way out of every refusal [`open`] makes.
    #[test]
    fn new_keys_are_made_whatever_became_of_the_old() {
        let dir = tempfile::tempdir().unwrap();
        let conn = test_db();
        let keys = open(dir.path(), &conn).unwrap();
        for (n, broken) in [None, Some("tokens 00"), Some(""), Some("swapped")]
            .into_iter()
            .enumerate()
        {
            seal_something(&conn, &keys, &format!("user {n}"));
            match broken {
                None => fs::remove_file(dir.path().join(SECRET)).unwrap(),
                Some("swapped") => {
                    let other = Secrets::generate().unwrap().to_text();
                    fs::write(dir.path().join(SECRET), other).unwrap();
                }
                Some(text) => fs::write(dir.path().join(SECRET), text).unwrap(),
            }
            refused(dir.path(), &conn);
            assert_eq!(regenerate(dir.path(), &conn).unwrap().app_passwords, 1);
            open(dir.path(), &conn).unwrap();
        }
    }

    /// Cut off after each step it takes, a server starts, nobody is asked for
    /// a code that cannot be checked, and running it again finishes it.
    #[test]
    fn making_new_keys_can_be_cut_off_anywhere() {
        type Step = fn(&Path, &Connection, &Secrets);
        let steps: [Step; 4] = [
            |dir, _, new| {
                staged(dir, new).unwrap().keep().unwrap();
            },
            |_, conn, _| {
                durably(conn, || retire(conn)).unwrap();
            },
            // The file is in place, and the database's write lost.
            |dir, _, new| publish(dir, staged(dir, new).unwrap()).unwrap(),
            |_, conn, new| record(conn, Some(new)).unwrap(),
        ];
        for done in 0..=steps.len() {
            let dir = tempfile::tempdir().unwrap();
            let conn = test_db();
            fs::write(dir.path().join(SEALED_UNDER), old_pem()).unwrap();
            let before = open(dir.path(), &conn).unwrap();
            let ann = seal_something(&conn, &before, "ann");
            let new = Secrets::generate().unwrap();
            for step in &steps[..done] {
                step(dir.path(), &conn, &new);
            }

            let started = open(dir.path(), &conn).unwrap();
            assert_eq!(same(&started, &before), done < 3, "{done}");
            assert_eq!(*started.held.read() == new, done >= 3, "{done}");
            assert_eq!(
                crate::second_factor::enabled(&conn, ann).unwrap(),
                done < 2,
                "{done}"
            );
            let opens = started.held.read().opens(&conn).unwrap();
            assert_eq!(opens.open, opens.all, "{done}");

            regenerate(dir.path(), &conn).unwrap();
            let after = open(dir.path(), &conn).unwrap();
            assert!(!same(&after, &started) && !same(&after, &before));
            assert_eq!(sealed(&conn), 0);
            assert!(!dir.path().join(SEALED_UNDER).exists());
            assert!(!crate::second_factor::enabled(&conn, ann).unwrap());
        }
    }

    /// The same of `regenerate` itself, stopped as it gives up what was sealed
    /// and as it records the new key.
    #[test]
    fn new_keys_the_database_does_not_take_are_not_put_in_place() {
        for (table, change) in [("totp", "DELETE"), ("koan_auth_sealing", "INSERT")] {
            let dir = tempfile::tempdir().unwrap();
            let conn = test_db();
            let before = open(dir.path(), &conn).unwrap();
            let ann = seal_something(&conn, &before, "ann");
            conn.execute_batch(&format!(
                "CREATE TRIGGER stop BEFORE {change} ON {table}
                 BEGIN SELECT RAISE(ABORT, 'stopped'); END"
            ))
            .unwrap();
            assert!(regenerate(dir.path(), &conn).is_err(), "{table}");
            conn.execute_batch("DROP TRIGGER stop").unwrap();

            let started = open(dir.path(), &conn).unwrap();
            assert!(same(&started, &before), "{table}");
            let opens = started.held.read().opens(&conn).unwrap();
            assert_eq!(opens.open, opens.all, "{table}");
            // Asked for a code only while there is a secret to check it by.
            assert_eq!(
                crate::second_factor::enabled(&conn, ann).unwrap(),
                opens.all > 0,
                "{table}"
            );

            regenerate(dir.path(), &conn).unwrap();
            assert!(!same(&open(dir.path(), &conn).unwrap(), &before));
            assert_eq!(sealed(&conn), 0);
        }
    }

    #[test]
    fn new_keys_that_cannot_be_written_cost_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let conn = test_db();
        let auth = dir.path().join("auth");
        let keys = open(&auth, &conn).unwrap();
        seal_something(&conn, &keys, "ann");
        // Nowhere to write to.
        fs::rename(&auth, dir.path().join("kept")).unwrap();
        fs::write(&auth, "in the way").unwrap();
        assert!(regenerate(&auth, &conn).is_err());
        fs::remove_file(&auth).unwrap();
        fs::rename(dir.path().join("kept"), &auth).unwrap();
        assert_eq!(sealed(&conn), 2);
        assert!(same(&keys, &open(&auth, &conn).unwrap()));

        // Written, and not to be put in place: a directory, which no file
        // replaces, stands there. The PEM is not given up for it.
        fs::write(auth.join(SEALED_UNDER), old_pem()).unwrap();
        fs::remove_file(auth.join(SECRET)).unwrap();
        fs::create_dir_all(auth.join(SECRET).join("in the way")).unwrap();
        assert!(regenerate(&auth, &conn).is_err());
        assert!(auth.join(SEALED_UNDER).exists());
        assert!(auth.join(SECRET).join("in the way").exists());
        assert_eq!(recorded(&conn).unwrap(), None);
    }

    #[test]
    fn an_old_key_that_cannot_be_removed_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let conn = test_db();
        open(dir.path(), &conn).unwrap();
        fs::create_dir_all(dir.path().join(SEALED_UNDER)).unwrap();
        let ended = regenerate(dir.path(), &conn).unwrap();
        let left: Vec<_> = ended.left.iter().map(|(path, _)| path.clone()).collect();
        assert_eq!(left, [dir.path().join(SEALED_UNDER)]);
        open(dir.path(), &conn).unwrap();
    }

    /// On every way through `open` that accepts the keys, an older version
    /// having sealed something under a PEM of its own.
    #[test]
    fn what_does_not_open_is_named_at_every_start() {
        let older = ServerKeys::from(Secrets {
            tokens: vec![1; 32],
            sealing: old_pem().into_bytes(),
        });
        let expected = |warnings: Vec<String>, case: &str| {
            let [warning] = &warnings[..] else {
                panic!("{case}: {warnings:?}");
            };
            assert!(
                warning
                    .contains("refused: 2 app passwords (of bob); 1 authenticator apps (of bob)."),
                "{case}: {warning}"
            );
        };

        // Set up here, then run on an older version, which made the PEM.
        let dir = tempfile::tempdir().unwrap();
        let conn = test_db();
        let (keys, said) = warned(|| open(dir.path(), &conn).unwrap());
        seal_something(&conn, &keys, "ann");
        assert!(said.is_empty(), "{said:?}");
        assert!(warned(|| open(dir.path(), &conn).unwrap()).1.is_empty());
        fs::write(dir.path().join(SEALED_UNDER), old_pem()).unwrap();
        let bob = seal_something(&conn, &older, "bob");
        create_app_password(&conn, &app_password_key(&older), bob, "tablet").unwrap();
        for _ in 0..2 {
            let (again, said) = warned(|| open(dir.path(), &conn).unwrap());
            assert!(same(&again, &keys));
            expected(said, "a key and its check");
        }
        record(&conn, None).unwrap();
        expected(
            warned(|| open(dir.path(), &conn).unwrap()).1,
            "a key and no check",
        );

        // An authenticator app never finished is nobody's second factor.
        crate::app_passwords::revoke_user_app_passwords(&conn, bob).unwrap();
        conn.execute("UPDATE totp SET confirmed = 0 WHERE user_id = ?1", [bob])
            .unwrap();
        assert!(warned(|| open(dir.path(), &conn).unwrap()).1.is_empty());

        // Moved from a PEM the older version had not always had.
        let dir = tempfile::tempdir().unwrap();
        let conn = test_db();
        fs::write(dir.path().join(SEALED_UNDER), old_pem()).unwrap();
        seal_something(&conn, &older, "ann");
        let lost = ServerKeys::generate().unwrap();
        let bob = seal_something(&conn, &lost, "bob");
        create_app_password(&conn, &app_password_key(&lost), bob, "tablet").unwrap();
        expected(
            warned(|| open(dir.path(), &conn).unwrap()).1,
            "made from a PEM",
        );
    }

    /// With the file in place and the database's record of it lost, which the
    /// real functions are made to do here.
    #[test]
    fn a_cut_off_between_the_file_and_its_check_does_not_stop_the_next_start() {
        let home = tempfile::tempdir().unwrap();
        let (dir, db) = (home.path().join("auth"), home.path().join("koan.db"));
        let conn = test_file_db(&db);

        // Lost keys, nothing sealed under them, made again.
        let lost = open(&dir, &conn).unwrap();
        fs::remove_file(dir.join(SECRET)).unwrap();
        assert!(losing_the_check(&conn, || open(&dir, &conn)).is_err());
        assert!(read(&dir).unwrap() != *lost.held.read());
        let keys = open(&dir, &conn).unwrap();
        assert!(read(&dir).unwrap() == *keys.held.read());

        // New keys, with a server running that seals something meanwhile.
        let serving = keys.following(&dir, move || recorded(&Connection::open(&db).unwrap()));
        seal_something(&conn, &serving, "ann");
        let before = read(&dir).unwrap();
        assert!(losing_the_check(&conn, || regenerate(&dir, &conn)).is_err());
        assert!(read(&dir).unwrap() != before);
        assert_eq!(recorded(&conn).unwrap(), None);
        seal_something(&conn, &serving, "bob");
        let started = open(&dir, &conn).unwrap();
        assert!(same(&started, &serving));
        let opens = started.held.read().opens(&conn).unwrap();
        assert_eq!((opens.open, opens.all), (2, 2));
    }

    #[test]
    fn a_reset_leaves_nothing_the_next_keys_are_held_to() {
        let home = tempfile::tempdir().unwrap();
        let (dir, db) = (home.path().join("auth"), home.path().join("koan.db"));
        let conn = test_file_db(&db);
        let keys = open(&dir, &conn).unwrap();
        let ann = seal_something(&conn, &keys, "ann");
        crate::api_keys::create_api_key(&conn, ann, "script").unwrap();
        let serving = keys.following(&dir, move || recorded(&Connection::open(&db).unwrap()));

        // Nothing is given up where the accounts cannot be.
        conn.execute_batch(
            "CREATE TRIGGER stop BEFORE DELETE ON users BEGIN SELECT RAISE(ABORT, 'stopped'); END",
        )
        .unwrap();
        assert!(reset(&dir, &conn).is_err());
        conn.execute_batch("DROP TRIGGER stop").unwrap();
        assert!(same(&serving, &open(&dir, &conn).unwrap()));
        assert_eq!(sealed(&conn), 2);

        reset(&dir, &conn).unwrap();
        assert!(!dir.exists());
        assert_eq!(recorded(&conn).unwrap(), None);
        assert!(crate::users::list_users(&conn).unwrap().is_empty());
        for table in ["refresh_tokens", "api_keys", "app_passwords", "totp"] {
            let left: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(left, 0, "{table}");
        }

        // The keys made next are the running server's too, looked at while
        // they are in place and not yet in the database.
        let old = serving.token(Token::Access);
        assert!(losing_the_check(&conn, || open(&dir, &conn)).is_err());
        assert_ne!(serving.token(Token::Access), old);
        assert!(same(&serving, &open(&dir, &conn).unwrap()));
        reset(&dir, &conn).unwrap();
        reset(&dir, &conn).unwrap();
    }

    #[test]
    fn a_running_server_takes_new_keys_and_no_others() {
        let home = tempfile::tempdir().unwrap();
        let (dir, db) = (home.path().join("auth"), home.path().join("koan.db"));
        let conn = test_file_db(&db);
        let serving = open(&dir, &conn)
            .unwrap()
            .following(&dir, move || recorded(&Connection::open(&db).unwrap()));
        // The copies a server hands out are the one set of keys.
        let handed_out = serving.clone();
        let token = || handed_out.token(Token::Access);
        let first = token();
        assert_eq!(first, token());

        // Another's key, a damaged one and none at all change nothing.
        let own = text(&dir);
        let other = Secrets::generate().unwrap().to_text();
        for unfit in [&other, &own[..90].to_owned()] {
            fs::write(dir.join(SECRET), unfit).unwrap();
            assert_eq!(token(), first);
        }
        fs::remove_file(dir.join(SECRET)).unwrap();
        assert_eq!(token(), first);
        fs::write(dir.join(SECRET), &own).unwrap();
        assert_eq!(token(), first);

        // New ones do, as soon as they are in place.
        let new = Secrets::generate().unwrap();
        retire(&conn).unwrap();
        assert_eq!(token(), first);
        publish(&dir, staged(&dir, &new).unwrap()).unwrap();
        assert_ne!(token(), first);
        assert!(*serving.held.read() == new);
        record(&conn, Some(&new)).unwrap();
        assert!(*serving.held.read() == new);

        let sealing = totp_key(&serving);
        regenerate(&dir, &conn).unwrap();
        assert_ne!(totp_key(&serving), sealing);
        assert!(same(&serving, &open(&dir, &conn).unwrap()));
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
            app_password_key(&keys),
            totp_key(&keys),
            unhex(&keys.held.read().check())
                .unwrap()
                .try_into()
                .unwrap(),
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
