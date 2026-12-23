//! The browser's session: kept going by its refresh cookie, and ended.

use std::net::IpAddr;

use askamastar::post;
use axum::Form;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use koan_core::db::queries::auth as auth_queries;

use super::{NextParam, cross_site, local_path, same_origin};
use crate::auth::routes::{ClientIp, refresh_token_from, rotate};
use crate::ui::{Logged, UiState, encode, open, paths, see_other};

/// Ends the session, and goes back to sign in.
#[post("/auth/signout")]
pub(in crate::ui) struct SignOut;

/// A fresh session for the refresh cookie, for a page that stays open.
#[post("/auth/renew")]
pub(in crate::ui) struct Renew;

/// Signed in: on to `next`, with the session's cookies.
pub(in crate::ui) fn signed_in(s: &UiState, next: &str, access: &str, refresh: &str) -> Response {
    (
        StatusCode::SEE_OTHER,
        [(header::LOCATION, next.to_owned())],
        s.auth.session_cookies(access, refresh),
    )
        .into_response()
}

/// Spend the refresh cookie for a new session. A page load lands here when its
/// access cookie has lapsed.
pub(in crate::ui) async fn resume(
    State(s): State<UiState>,
    ClientIp(from): ClientIp,
    Query(q): Query<NextParam>,
    headers: HeaderMap,
) -> Response {
    let next = local_path(&q.next).to_owned();
    if !s.auth_enabled {
        return see_other(&next);
    }
    match rotate_from(&s, &headers, from).await {
        Some((access, refresh)) => (
            StatusCode::SEE_OTHER,
            [
                (header::LOCATION, next),
                (header::CACHE_CONTROL, "no-store".to_owned()),
            ],
            s.auth.session_cookies(&access, &refresh),
        )
            .into_response(),
        None => see_other(&format!("{}?next={}", paths::LOGIN, encode(&next))),
    }
}

/// Keep an open page's session alive past the access token's lifetime. Unlike
/// `/auth/refresh` it answers with cookies only, so the tokens stay out of
/// page script.
pub(in crate::ui) async fn renew(
    State(s): State<UiState>,
    ClientIp(from): ClientIp,
    headers: HeaderMap,
) -> Response {
    if !same_origin(&headers) {
        return cross_site();
    }
    if !s.auth_enabled {
        return StatusCode::NO_CONTENT.into_response();
    }
    match rotate_from(&s, &headers, from).await {
        Some((access, refresh)) => (
            StatusCode::NO_CONTENT,
            s.auth.session_cookies(&access, &refresh),
        )
            .into_response(),
        None => StatusCode::UNAUTHORIZED.into_response(),
    }
}

async fn rotate_from(s: &UiState, headers: &HeaderMap, from: IpAddr) -> Option<(String, String)> {
    let supplied = refresh_token_from(None, headers)?;
    let auth = s.auth.clone();
    tokio::task::spawn_blocking(move || rotate(&auth, &supplied, Some(from)).ok())
        .await
        .ok()
        .flatten()
}

pub(in crate::ui) async fn signout(
    State(s): State<UiState>,
    headers: HeaderMap,
    Form(q): Form<NextParam>,
) -> Response {
    if !same_origin(&headers) {
        return cross_site();
    }
    if let Some(token) = refresh_token_from(None, &headers) {
        let pool = s.pool.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let db = open(&pool)?;
            auth_queries::revoke_refresh_token(&db.conn, &token).logged()
        })
        .await;
    }
    // Back to sign in, and then to where the user was: the consent page signs
    // out to let another account approve.
    let to = match local_path(&q.next) {
        "/" => paths::LOGIN.to_owned(),
        next => format!("{}?next={}", paths::LOGIN, encode(next)),
    };
    (
        StatusCode::SEE_OTHER,
        [(header::LOCATION, to)],
        s.auth.cleared_cookies(),
    )
        .into_response()
}

#[cfg(test)]
mod tests;
