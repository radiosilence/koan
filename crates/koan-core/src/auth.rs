//! Authentication, from `koan-auth`, and where kōan keeps its server's keys:
//! the config directory's `auth/`, which is never committed.

use std::path::PathBuf;
use std::sync::Arc;

use rusqlite::Connection;

pub use koan_auth::app_passwords::{app_password_key, open_app_password, seal_app_password};
pub use koan_auth::changes::{
    account_changed, account_changed_since, account_mark, any_account_changed_since,
};
pub use koan_auth::keys::{Regenerated, ServerKeys};
pub use koan_auth::password::{hash_password, verify_password};
pub use koan_auth::second_factor;
pub use koan_auth::secret::{random_api_key, random_app_password, random_token, sha256_hex};
pub use koan_auth::token::{
    Claims, mint_access_token, mint_scoped_token, parse_duration_secs, validate_access_token,
    validate_scoped_token,
};
pub use koan_auth::{ANONYMOUS, AuthError, Role};

use crate::config;
use crate::db::pool::Pool;

/// The scope of a token granted to an MCP client through OAuth: valid at
/// `/mcp` and nowhere else, so the limits the MCP sets on what a client may do
/// cannot be stepped round by presenting the same token to GraphQL.
pub const MCP_SCOPE: &str = "mcp";

pub fn keys_dir() -> PathBuf {
    config::config_dir().join("auth")
}

/// Whether [`keys_dir`] has the server's keys. A server set up before
/// `server.key` has none until it starts, or [`open_keys`] is asked for them.
pub fn keys_exist() -> bool {
    koan_auth::keys::exist(&keys_dir())
}

/// The server's keys, made in [`keys_dir`] if there are none, and refused if
/// they are not the ones `conn`'s database was sealed under: see
/// `koan_auth::keys::open`.
pub fn open_keys(conn: &Connection) -> Result<ServerKeys, AuthError> {
    koan_auth::keys::open(&keys_dir(), conn)
}

/// [`open_keys`] for a running server, which takes new keys as soon as
/// [`regenerate_keys`] makes them, here or in another process.
pub fn serve_keys(pool: &Arc<Pool>) -> Result<ServerKeys, AuthError> {
    let failed = |e: crate::db::connection::DbError| AuthError::Other(e.to_string());
    let keys = open_keys(&pool.get().map_err(failed)?.conn)?;
    let pool = pool.clone();
    Ok(keys.following(&keys_dir(), move || {
        koan_auth::keys::recorded(&pool.get().map_err(failed)?.conn)
    }))
}

/// Delete every account, and the keys in [`keys_dir`]: see
/// `koan_auth::keys::reset`.
pub fn reset(conn: &Connection) -> Result<(), AuthError> {
    koan_auth::keys::reset(&keys_dir(), conn)
}

/// New keys in [`keys_dir`] in place of any there: see
/// `koan_auth::keys::regenerate` for what stops working.
pub fn regenerate_keys(conn: &Connection) -> Result<Regenerated, AuthError> {
    koan_auth::keys::regenerate(&keys_dir(), conn)
}
