//! Access tokens: short-lived JWTs only this server can make or check, naming
//! an account and what it was when the token was made.
//!
//! A token's claims hold for its whole life, so a service that takes one reads
//! the account again rather than trusting its role (a demoted admin would
//! otherwise keep the role until the token lapsed).
//!
//! Every JWT here is HS256: an HMAC-SHA-256 under the key its kind has
//! ([`ServerKeys`]). The algorithm is this code's and never the token's: a
//! header that names another, EdDSA among them, is refused before any key is
//! used.

use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::keys::{ServerKeys, Token};
use crate::{AuthError, Role};

const ALGORITHM: Algorithm = Algorithm::HS256;

/// `claims` as a JWT of `kind`.
pub(crate) fn mint(
    keys: &ServerKeys,
    kind: Token,
    claims: &impl Serialize,
) -> Result<String, jsonwebtoken::errors::Error> {
    jsonwebtoken::encode(
        &Header::new(ALGORITHM),
        claims,
        &EncodingKey::from_secret(&keys.token(kind))?,
    )
}

/// The claims of a JWT of `kind` that this server made. `leeway` is the
/// seconds past its `exp` it is still good for; `None` is for a kind that does
/// not expire.
pub(crate) fn read<T: DeserializeOwned>(
    keys: &ServerKeys,
    kind: Token,
    token: &str,
    leeway: Option<u64>,
) -> Result<T, jsonwebtoken::errors::Error> {
    let mut validation = Validation::new(ALGORITHM);
    match leeway {
        Some(leeway) => {
            validation.set_required_spec_claims(&["exp"]);
            validation.leeway = leeway;
        }
        None => {
            validation.set_required_spec_claims::<&str>(&[]);
            validation.validate_exp = false;
        }
    }
    let key = DecodingKey::from_secret(&keys.token(kind))?;
    Ok(jsonwebtoken::decode::<T>(token, &key, &validation)?.claims)
}

/// How long past its expiry an access token is still taken, for clocks that
/// disagree.
const LEEWAY_SECS: u64 = 60;

#[derive(Debug, Serialize, Deserialize)]
pub struct Claims {
    /// The account's id.
    pub sub: i64,
    pub username: String,
    pub role: String,
    /// Issued at (unix seconds).
    pub iat: u64,
    /// Expires at (unix seconds).
    pub exp: u64,
    /// The one resource a scoped token is good for. An unscoped token is a
    /// session's, and goes anywhere a session does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
}

/// A session's access token.
pub fn mint_access_token(
    keys: &ServerKeys,
    user_id: i64,
    username: &str,
    role: Role,
    ttl_secs: u64,
) -> Result<String, AuthError> {
    mint_scoped_token(keys, user_id, username, role, ttl_secs, None)
}

/// An access token, limited to `scope` when there is one.
pub fn mint_scoped_token(
    keys: &ServerKeys,
    user_id: i64,
    username: &str,
    role: Role,
    ttl_secs: u64,
    scope: Option<&str>,
) -> Result<String, AuthError> {
    let now = crate::clock::unix_secs() as u64;
    let claims = Claims {
        sub: user_id,
        username: username.to_string(),
        role: role.as_str().to_string(),
        iat: now,
        // A lifetime set near `u64::MAX` would otherwise wrap round to a
        // token that is born expired, or panic in a debug build.
        exp: now.saturating_add(ttl_secs),
        scope: scope.map(str::to_owned),
    };
    Ok(mint(keys, Token::Access, &claims)?)
}

/// A session's access token's claims. A scoped token is refused: it is good
/// only where its scope is asked for.
pub fn validate_access_token(keys: &ServerKeys, token: &str) -> Result<Claims, AuthError> {
    validate_scoped_token(keys, token, None)
}

/// The claims of an access token whose scope is exactly `scope`.
pub fn validate_scoped_token(
    keys: &ServerKeys,
    token: &str,
    scope: Option<&str>,
) -> Result<Claims, AuthError> {
    let claims: Claims = read(keys, Token::Access, token, Some(LEEWAY_SECS))?;
    if claims.scope.as_deref() != scope {
        return Err(AuthError::Other("token not valid here".into()));
    }
    Ok(claims)
}

/// A duration such as "15m", "7d", "24h" or "3600s" (or bare seconds), in
/// seconds.
pub fn parse_duration_secs(s: &str) -> Option<u64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let (num, multiplier) = if let Some(n) = s.strip_suffix('d') {
        (n, 86400)
    } else if let Some(n) = s.strip_suffix('h') {
        (n, 3600)
    } else if let Some(n) = s.strip_suffix('m') {
        (n, 60)
    } else if let Some(n) = s.strip_suffix('s') {
        (n, 1)
    } else {
        (s, 1)
    };
    num.parse::<u64>().ok()?.checked_mul(multiplier)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;

    fn keys() -> ServerKeys {
        ServerKeys::generate().unwrap()
    }

    fn claims(ttl: i64) -> Claims {
        let now = crate::clock::unix_secs();
        Claims {
            sub: 1,
            username: "user".into(),
            role: "admin".into(),
            iat: now as u64,
            exp: (now + ttl) as u64,
            scope: None,
        }
    }

    #[test]
    fn a_scoped_token_is_good_only_where_its_scope_is_asked_for() {
        let keys = keys();
        let scoped = mint_scoped_token(&keys, 1, "user", Role::Admin, 900, Some("mcp")).unwrap();
        assert!(validate_access_token(&keys, &scoped).is_err());
        assert!(validate_scoped_token(&keys, &scoped, Some("mcp")).is_ok());
        let session = mint_access_token(&keys, 1, "user", Role::Admin, 900).unwrap();
        assert!(validate_scoped_token(&keys, &session, Some("mcp")).is_err());
    }

    #[test]
    fn a_token_reads_back_as_it_was_made() {
        let keys = keys();
        let token = mint_access_token(&keys, 42, "testuser", Role::Admin, 3600).unwrap();
        let claims = validate_access_token(&keys, &token).unwrap();
        assert_eq!(claims.sub, 42);
        assert_eq!(claims.username, "testuser");
        assert_eq!(claims.role, "admin");
    }

    #[test]
    fn a_token_of_another_server_is_refused() {
        let token = mint_access_token(&keys(), 1, "user", Role::User, 60).unwrap();
        assert!(validate_access_token(&keys(), &token).is_err());
    }

    /// A cookie holds 4096 bytes at least and no more in most browsers (RFC
    /// 6265 §6.1), its name and attributes among them.
    #[test]
    fn a_token_fits_a_cookie() {
        let token = mint_access_token(&keys(), i64::MAX, &"n".repeat(64), Role::Readonly, 900);
        assert!(token.unwrap().len() < 512);
    }

    #[test]
    fn an_altered_token_is_refused() {
        let keys = keys();
        let token = mint_access_token(&keys, 1, "user", Role::User, 60).unwrap();
        let parts: Vec<&str> = token.split('.').collect();
        let mut raised = claims(60);
        raised.role = "admin".into();
        let body = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&raised).unwrap());
        for altered in [
            format!("{}.{body}.{}", parts[0], parts[2]),
            format!("{}.{}.", parts[0], parts[1]),
            format!("{}.{}", parts[0], parts[1]),
            format!("{}.{}.{}", parts[0], parts[1], "A".repeat(43)),
            // A MAC cut short is not a MAC.
            format!("{}.{}.{}", parts[0], parts[1], &parts[2][..22]),
        ] {
            assert!(validate_access_token(&keys, &altered).is_err(), "{altered}");
        }
    }

    /// The token names its algorithm in its header, and an attacker writes
    /// the header. Only HS256 under the server's own key is ever taken.
    #[test]
    fn a_token_cannot_choose_its_algorithm() {
        let keys = keys();
        let body = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims(60)).unwrap());
        for alg in [
            "none",
            "None",
            "HS384",
            "HS512",
            "EdDSA",
            "ES256",
            "RS256",
            "ML-DSA-65",
        ] {
            let header = URL_SAFE_NO_PAD.encode(format!(r#"{{"typ":"JWT","alg":"{alg}"}}"#));
            for sig in ["", "AAAA"] {
                let token = format!("{header}.{body}.{sig}");
                assert!(validate_access_token(&keys, &token).is_err(), "{alg}");
            }
        }
        // A true MAC of the right key, under a hash that was not asked for.
        for alg in [Algorithm::HS384, Algorithm::HS512] {
            let key = EncodingKey::from_secret(&keys.token(Token::Access)).unwrap();
            let token = jsonwebtoken::encode(&Header::new(alg), &claims(60), &key).unwrap();
            assert!(validate_access_token(&keys, &token).is_err());
        }
    }

    /// A server that signed with Ed25519 keeps the PEM for what is sealed
    /// under it. A token signed with that key, as every one was before the
    /// move, is refused; so is one with the public or the private half used
    /// as a MAC key.
    #[test]
    fn a_token_signed_with_the_servers_old_ed25519_key_is_refused() {
        use ring::signature::KeyPair as _;

        let dir = tempfile::tempdir().unwrap();
        let rng = ring::rand::SystemRandom::new();
        let der = ring::signature::Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let private = pem::encode(&pem::Pem::new("PRIVATE KEY", der.as_ref()));
        std::fs::write(dir.path().join("ed25519.pem"), &private).unwrap();
        let keys = crate::keys::load_or_generate(dir.path()).unwrap();

        let signed = jsonwebtoken::encode(
            &Header::new(Algorithm::EdDSA),
            &claims(60),
            &EncodingKey::from_ed_pem(private.as_bytes()).unwrap(),
        )
        .unwrap();
        assert!(validate_access_token(&keys, &signed).is_err());

        let pair = ring::signature::Ed25519KeyPair::from_pkcs8(der.as_ref()).unwrap();
        for secret in [private.as_bytes(), der.as_ref(), pair.public_key().as_ref()] {
            let forged = jsonwebtoken::encode(
                &Header::new(Algorithm::HS256),
                &claims(60),
                &EncodingKey::from_secret(secret).unwrap(),
            )
            .unwrap();
            assert!(validate_access_token(&keys, &forged).is_err());
        }
    }

    /// Claims that would read as an access token's, made as another kind.
    #[test]
    fn one_kind_of_token_is_never_taken_for_another() {
        let keys = keys();
        for kind in [Token::Invite, Token::OAuthClient] {
            let token = mint(&keys, kind, &claims(60)).unwrap();
            assert!(read::<Claims>(&keys, kind, &token, Some(0)).is_ok());
            assert!(validate_access_token(&keys, &token).is_err());
        }
    }

    #[test]
    fn expired_token_rejected() {
        let keys = keys();
        let token = mint(&keys, Token::Access, &claims(-600)).unwrap();
        assert!(validate_access_token(&keys, &token).is_err());
    }

    #[test]
    fn a_lifetime_too_long_to_count_still_makes_a_live_token() {
        let keys = keys();
        let token = mint_access_token(&keys, 1, "user", Role::User, u64::MAX).unwrap();
        assert_eq!(validate_access_token(&keys, &token).unwrap().exp, u64::MAX);
    }

    #[test]
    fn parse_duration() {
        assert_eq!(parse_duration_secs("15m"), Some(900));
        assert_eq!(parse_duration_secs("7d"), Some(604800));
        assert_eq!(parse_duration_secs("24h"), Some(86400));
        assert_eq!(parse_duration_secs("3600s"), Some(3600));
        assert_eq!(parse_duration_secs("3600"), Some(3600));
        assert_eq!(parse_duration_secs(""), None);
        assert_eq!(parse_duration_secs("99999999999999999999d"), None);
    }
}
