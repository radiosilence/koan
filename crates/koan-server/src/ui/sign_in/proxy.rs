//! Signing in by what an authenticating reverse proxy says, whose header names
//! the account signed in to it.

use std::net::SocketAddr;

use askamastar::{Address as _, get, post};
use axum::extract::{ConnectInfo, State};
use axum::http::{Extensions, HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};

use super::local_path;
use super::session::Resume;
use crate::auth::routes::proxied_access;
use crate::ui::UiState;

/// An authenticating reverse proxy in front of the web UI, whose header names
/// the account signed in to it: `koan_auth::net::ProxyAuth`, configured by
/// kōan's settings.
#[derive(Clone)]
pub struct ProxyAuth(koan_auth::net::ProxyAuth);

impl ProxyAuth {
    /// From `graphql.proxy_auth_header` and `graphql.proxy_auth_from`. Off
    /// when neither is set; on when both are; anything between is refused.
    pub fn from_config(header: &str, from: &[String]) -> Result<Option<Self>, String> {
        koan_auth::net::ProxyAuth::from_config(
            header,
            from,
            ("graphql.proxy_auth_header", "graphql.proxy_auth_from"),
        )
        .map(|proxy| proxy.map(Self))
    }

    /// What the proxy says about who is signed in: heard only from the
    /// proxy's own address.
    pub(in crate::ui) fn user<'a>(&self, headers: &'a HeaderMap, ext: &Extensions) -> Vouch<'a> {
        let peer = ext
            .get::<ConnectInfo<SocketAddr>>()
            .map(|ConnectInfo(peer)| peer.ip());
        self.0.user(peer, headers)
    }
}

pub(in crate::ui) use koan_auth::net::Vouch;

/// What a request's proxy says about who is signed in.
pub(in crate::ui) fn vouched<'a>(
    s: &UiState,
    headers: &'a HeaderMap,
    ext: &Extensions,
) -> Vouch<'a> {
    s.proxy_auth
        .as_ref()
        .map_or(Vouch::Absent, |proxy| proxy.user(headers, ext))
}

/// Where a page load goes for a session when an authenticating proxy is
/// trusted: signed in as the account it names, over whatever session the
/// browser held. A UI path, so the proxy covers it: the paths operators exempt
/// from the proxy (`/auth/login`, `/oauth/token`…) never read the header, and
/// a client's own header reaching them through an exemption signs in no one.
#[get("/ui/resume")]
pub(in crate::ui) struct ProxyResume {
    next: String,
}

pub(super) async fn resume(
    State(s): State<UiState>,
    headers: HeaderMap,
    ext: Extensions,
    ProxyResume { next }: ProxyResume,
) -> Response {
    let next = local_path(&next);
    if !s.auth_enabled {
        return Redirect::to(next).into_response();
    }
    let vouch = vouched(&s, &headers, &ext);
    if vouch == Vouch::Absent {
        return Resume::at().next(next).redirect().into_response();
    }
    match proxied(&s, vouch).await {
        Ok(access) => (s.auth.proxied_cookies(&access), Redirect::to(next)).into_response(),
        Err(refused) => *refused,
    }
}

/// An access token for the account the proxy names, or a refusal that signs
/// the browser out. Never a refresh token: the session is derived again from
/// the header on the next page load, so it cannot outlast the proxy's say-so,
/// and a switch of account at the proxy needs nothing revoked.
async fn proxied(s: &UiState, vouch: Vouch<'_>) -> Result<String, Box<Response>> {
    let Vouch::Named(name) = vouch else {
        return Err(Box::new(unusable_header(s)));
    };
    proxied_access(&s.auth, name).await.ok_or_else(|| {
        log::info!("web UI: the sign-in proxy named {name:?}, who has no account");
        Box::new(refused_by_proxy(
            s,
            "Your sign-in proxy names an account this server does not have. Ask an admin to create it.",
        ))
    })
}

/// Keeps an open page's session alive behind an authenticating proxy, which
/// issues no refresh cookie: a fresh access cookie for the account the header
/// names. A UI path, as [`ProxyResume`] is.
#[post("/ui/renew")]
pub(in crate::ui) struct ProxyRenew;

pub(super) async fn renew(
    State(s): State<UiState>,
    headers: HeaderMap,
    ext: Extensions,
    _: ProxyRenew,
) -> Response {
    match vouched(&s, &headers, &ext) {
        Vouch::Absent => StatusCode::UNAUTHORIZED.into_response(),
        vouch => match proxied(&s, vouch).await {
            Ok(access) => (StatusCode::NO_CONTENT, s.auth.proxied_cookies(&access)).into_response(),
            Err(refused) => *refused,
        },
    }
}

/// The proxy sent its header but named no one account in it.
pub(in crate::ui) fn unusable_header(s: &UiState) -> Response {
    log::warn!("web UI: the sign-in proxy sent a header that names no one account");
    refused_by_proxy(
        s,
        "Your sign-in proxy did not name one account. Ask an admin to check its configuration.",
    )
}

/// The proxy signed in no one this server has an account for: a name it does
/// not know (accounts are made by an admin; a proxy cannot create one), or a
/// header that names no one. The browser's own session goes too.
fn refused_by_proxy(s: &UiState, message: &'static str) -> Response {
    (
        StatusCode::FORBIDDEN,
        [(header::CACHE_CONTROL, "no-store")],
        s.auth.cleared_cookies(),
        message,
    )
        .into_response()
}

#[cfg(test)]
mod tests;
