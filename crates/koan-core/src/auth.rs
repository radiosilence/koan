//! Authentication, from `koan-auth`, and where kōan keeps its server's keys:
//! the config directory's `auth/`, which is never committed.

use std::path::PathBuf;

pub use koan_auth::app_passwords::{app_password_key, open_app_password, seal_app_password};
pub use koan_auth::changes::{
    account_changed, account_changed_since, account_mark, any_account_changed_since,
};
pub use koan_auth::keys::ServerKeys;
pub use koan_auth::password::{hash_password, verify_password};
pub use koan_auth::second_factor;
pub use koan_auth::secret::{random_api_key, random_app_password, random_token, sha256_hex};
pub use koan_auth::token::{
    Claims, mint_access_token, mint_scoped_token, parse_duration_secs, validate_access_token,
    validate_scoped_token,
};
pub use koan_auth::{ANONYMOUS, AuthError, Role};

use crate::config;

/// The scope of a token granted to an MCP client through OAuth: valid at
/// `/mcp` and nowhere else, so the limits the MCP sets on what a client may do
/// cannot be stepped round by presenting the same token to GraphQL.
pub const MCP_SCOPE: &str = "mcp";

pub fn keys_dir() -> PathBuf {
    config::config_dir().join("auth")
}

/// The server's keys, from [`keys_dir`]. A server set up before `server.key`
/// has none until it starts, or `load_or_generate_keys` is asked for them.
pub fn load_keys() -> Result<ServerKeys, AuthError> {
    koan_auth::keys::load(&keys_dir())
}

/// The server's keys, made in [`keys_dir`] if there are none.
pub fn load_or_generate_keys() -> Result<ServerKeys, AuthError> {
    koan_auth::keys::load_or_generate(&keys_dir())
}

/// New keys in [`keys_dir`] in place of any there: see
/// `koan_auth::keys::regenerate` for what stops working.
pub fn regenerate_keys() -> Result<ServerKeys, AuthError> {
    koan_auth::keys::regenerate(&keys_dir())
}
