//! Authentication layer for the koan server.
//!
//! When `auth_enabled = true`:
//!   - GraphQL requests must carry a JWT, an API key or the introspection key
//!     (see `middleware` for where each is read from); the web UI takes a JWT
//!     only as the `koan_access` cookie
//!   - Auth routes (/auth/login, /auth/refresh, /auth/logout, and the web
//!     UI's /auth/resume, /auth/renew and /auth/signout) are always accessible
//!
//! When `auth_enabled = false` (opt-in, not the default):
//!   - All requests are treated as admin — no auth required.

pub mod middleware;
pub mod password;
pub mod routes;

use std::sync::Arc;

use parking_lot::RwLock;

use koan_core::auth::{Claims, Role, ServerKeys};
use koan_core::db::pool::Pool;
use koan_core::db::queries::auth as auth_queries;

static KEYS: RwLock<Option<Arc<ServerKeys>>> = RwLock::new(None);

/// Set at each start to the keys sessions are made with, so invite tokens are
/// made and checked with the same ones on every path.
pub(crate) fn set_server_keys(keys: Arc<ServerKeys>) {
    *KEYS.write() = Some(keys);
}

/// The keys `set_server_keys` was given; read from disk, once, where nothing
/// set them, as in tests and in `koan mcp`, which starts no server.
pub(crate) fn server_keys(
    conn: &rusqlite::Connection,
) -> Result<Arc<ServerKeys>, koan_core::auth::AuthError> {
    if let Some(keys) = KEYS.read().clone() {
        return Ok(keys);
    }
    let keys = Arc::new(koan_core::auth::open_keys(conn)?);
    Ok(KEYS.write().get_or_insert(keys).clone())
}

/// Authenticated user context injected into request extensions and GraphQL context.
#[derive(Debug, Clone)]
pub struct AuthUser {
    pub user_id: i64,
    pub username: String,
    pub role: Role,
}

/// The account an access token of `scope` names, as it stands now.
///
/// Checked on the blocking pool, as [`credential_user`] is: the server's keys
/// are looked for on the disk at each use, and the account in the database.
pub(crate) async fn token_user(
    pool: &Arc<Pool>,
    keys: &Arc<ServerKeys>,
    token: String,
    scope: Option<&'static str>,
) -> Option<AuthUser> {
    let (pool, keys) = (pool.clone(), keys.clone());
    tokio::task::spawn_blocking(move || {
        let claims = koan_core::auth::validate_scoped_token(&keys, &token, scope).ok()?;
        current_user(&pool, &claims)
    })
    .await
    .ok()
    .flatten()
}

/// The account an access token names, or failing that an API key, which a
/// device or a script was given and acts as its account until it is revoked;
/// and when the token expires, which a key does not.
pub(crate) async fn credential_user(
    pool: &Arc<Pool>,
    keys: &Arc<ServerKeys>,
    credential: String,
) -> Option<(AuthUser, Option<u64>)> {
    let (pool, keys) = (pool.clone(), keys.clone());
    tokio::task::spawn_blocking(move || {
        match koan_core::auth::validate_access_token(&keys, &credential) {
            Ok(claims) => current_user(&pool, &claims).map(|user| (user, Some(claims.exp))),
            Err(_) => key_user(&pool, &credential).map(|user| (user, None)),
        }
    })
    .await
    .ok()
    .flatten()
}

/// The account a token names, as it stands now.
///
/// A token's claims hold for its whole lifetime, so taken at their word a role
/// change or a deletion would not reach GraphQL or the web UI until it
/// expired: time enough for a demoted admin to restore the role. `None` once
/// the account is gone, or when its id now belongs to another account.
fn current_user(pool: &Pool, claims: &Claims) -> Option<AuthUser> {
    let db = pool.get().ok()?;
    let user = auth_queries::get_user_by_id(&db.conn, claims.sub).ok()??;
    (user.username == claims.username).then_some(AuthUser {
        user_id: user.id,
        username: user.username,
        role: user.role,
    })
}

/// The account an API key belongs to, as it stands now. `None` for a key
/// that is not live.
fn key_user(pool: &Pool, key: &str) -> Option<AuthUser> {
    let db = pool.get().ok()?;
    let user = koan_core::db::queries::api_keys::authenticate_api_key(&db.conn, key).ok()??;
    Some(AuthUser {
        user_id: user.id,
        username: user.username,
        role: user.role,
    })
}

/// What a socket opened with a credential is held under: see
/// `koan_auth::changes::Lease`.
pub(crate) use koan_auth::changes::Lease;

/// Numbers the accounts made in this database from here on apart from every
/// other test's. A `Lease` goes by the account's row id, and changes are
/// announced to the whole process, so where each test's own database starts
/// its ids at 1, one test's change to an account ends another's sockets.
#[cfg(test)]
pub(crate) fn own_user_ids(conn: &rusqlite::Connection) {
    use std::sync::atomic::{AtomicI64, Ordering};
    static DATABASES: AtomicI64 = AtomicI64::new(1);
    let from = DATABASES.fetch_add(1, Ordering::Relaxed) * 1000;
    conn.execute(
        "INSERT INTO sqlite_sequence (name, seq) VALUES ('users', ?1)",
        [from],
    )
    .unwrap();
}

/// Keys that note the thread each use of them looks at the disk and the
/// database on.
#[cfg(test)]
pub(crate) struct WatchedKeys {
    pub keys: Arc<ServerKeys>,
    used_on: Arc<parking_lot::Mutex<Vec<std::thread::ThreadId>>>,
    _dir: tempfile::TempDir,
}

#[cfg(test)]
impl WatchedKeys {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = koan_core::db::connection::Database::open(&dir.path().join("koan.db")).unwrap();
        let used_on = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let noted = used_on.clone();
        let keys = koan_auth::keys::open(dir.path(), &db.conn)
            .unwrap()
            // A check that cannot be read is asked for again at the next use.
            .following(dir.path(), move || {
                noted.lock().push(std::thread::current().id());
                Err(koan_core::auth::AuthError::Other("not read".into()))
            });
        Self {
            keys: Arc::new(keys),
            used_on,
            _dir: dir,
        }
    }

    /// Forget the uses so far, such as a test's own.
    pub fn forget(&self) {
        self.used_on.lock().clear();
    }

    /// That the keys were used since, and never on this thread: a
    /// `#[tokio::test]`'s own, which every request in it is polled on.
    #[track_caller]
    pub fn assert_used_off_this_thread(&self, by: &str) {
        let used_on = std::mem::take(&mut *self.used_on.lock());
        assert!(!used_on.is_empty(), "{by} used no key");
        assert!(
            !used_on.contains(&std::thread::current().id()),
            "{by} blocked the async thread"
        );
    }
}

impl AuthUser {
    /// Anonymous admin user for when auth is disabled.
    pub fn anonymous_admin() -> Self {
        Self {
            user_id: 0,
            username: koan_core::auth::ANONYMOUS.into(),
            role: Role::Admin,
        }
    }
}
