//! The browser's session: kept going by its refresh cookie, and ended.

use std::net::IpAddr;

use askamastar::{Address as _, get, post};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use koan_core::db::queries::auth as auth_queries;

use super::local_path;
use super::login::Login;
use crate::auth::routes::{ClientIp, refresh_token_from, rotate};
use crate::share::blocking;
use crate::ui::{Logged, UiState, open};

/// Signed in: on to `next`, with the session's cookies.
pub(super) fn signed_in(s: &UiState, next: &str, access: &str, refresh: &str) -> Response {
    let cookies = s.auth.session_cookies(access, refresh);
    (cookies, Redirect::to(next)).into_response()
}

/// Where a page load goes when its access cookie has lapsed: a new session for
/// the refresh cookie, which is spent, and back.
#[get("/auth/resume")]
pub(in crate::ui) struct Resume {
    next: String,
}

pub(super) async fn resume(
    State(s): State<UiState>,
    ClientIp(from): ClientIp,
    headers: HeaderMap,
    Resume { next }: Resume,
) -> Response {
    let next = local_path(&next);
    if !s.auth_enabled {
        return Redirect::to(next).into_response();
    }
    match rotate_from(&s, &headers, from).await {
        Some((access, refresh)) => signed_in(&s, next, &access, &refresh),
        None => Login::at().next(next).redirect().into_response(),
    }
}

/// Keeps an open page's session alive past the access token's lifetime. Unlike
/// `/auth/refresh` it answers with cookies only, so the tokens stay out of
/// page script.
#[post("/auth/renew")]
pub(in crate::ui) struct Renew;

pub(super) async fn renew(
    State(s): State<UiState>,
    ClientIp(from): ClientIp,
    headers: HeaderMap,
    _: Renew,
) -> Response {
    if !s.auth_enabled {
        return StatusCode::NO_CONTENT.into_response();
    }
    match rotate_from(&s, &headers, from).await {
        Some((access, refresh)) => {
            let cookies = s.auth.session_cookies(&access, &refresh);
            (StatusCode::NO_CONTENT, cookies).into_response()
        }
        None => StatusCode::UNAUTHORIZED.into_response(),
    }
}

async fn rotate_from(s: &UiState, headers: &HeaderMap, from: IpAddr) -> Option<(String, String)> {
    let supplied = refresh_token_from(None, headers)?;
    let auth = s.auth.clone();
    blocking(move || rotate(&auth, &supplied, Some(from)).ok()).await
}

/// Ends the session, and goes back to sign in, and from there to `next`: the
/// pages that approve an app or a device sign out to let another account do it.
#[post("/auth/signout")]
pub(in crate::ui) struct SignOut {
    #[serde(default)]
    next: String,
}

pub(super) async fn sign_out(
    State(s): State<UiState>,
    headers: HeaderMap,
    SignOut { next }: SignOut,
) -> Response {
    if let Some(token) = refresh_token_from(None, &headers) {
        let pool = s.pool.clone();
        blocking(move || {
            let db = open(&pool)?;
            auth_queries::revoke_refresh_token(&db.conn, &token).logged()
        })
        .await;
    }
    let to = match local_path(&next) {
        "/" => Login::at(),
        next => Login::at().next(next),
    };
    (s.auth.cleared_cookies(), to.redirect()).into_response()
}

#[cfg(test)]
mod tests;
