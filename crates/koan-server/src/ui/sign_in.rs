//! Signing in and out of the web UI, on kōan's own login and refresh tokens:
//! the session ([`session`], and [`proxy`] behind an authenticating proxy),
//! and the pages that stand outside the shell: sign-in, its second step,
//! setup, pairing a device, and OAuth's consent.
//!
//! These are documents of their own, which their handlers answer with, and
//! plain forms, which need no script. No page is followed into one of them in
//! place.

use std::sync::Arc;

use askamastar::{Route as _, RouterExt as _};
use axum::Router;
use axum::extract::Request;
use axum::http::{Method, StatusCode};
use axum::middleware::{Next, from_fn, from_fn_with_state, map_response};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use koan_kit_web as kit;

use self::login::Login;
use super::UiState;
use super::assets::Assets;
use crate::auth::routes::{RateLimiter, login_rate_limit, rate_limit};

pub(super) mod consent;
pub(super) mod login;
pub(super) mod pair;
pub(super) mod proxy;
pub(super) mod second_step;
pub(super) mod session;
pub(super) mod setup;

/// The routes outside the shell. Approving an app or a device is behind the
/// gate; the rest is how to get past it.
pub(super) fn routes(state: &UiState) -> Router<UiState> {
    // Checking a password is deliberately expensive, and so is hashing the
    // first admin's, so these share the JSON login's per-address window.
    let passwords = Router::new()
        .handle(login::sign_in)
        .handle(login::with_passkey)
        .handle(second_step::answer)
        .handle(setup::create)
        .layer(from_fn(from_this_site))
        .layer(from_fn_with_state(state.auth.clone(), login_rate_limit));
    let challenges = Router::new()
        .handle(login::challenge)
        .layer(from_fn(from_this_site))
        .layer(from_fn_with_state(
            Arc::new(RateLimiter::new(60, 30)),
            rate_limit,
        ));
    let approvals = Router::new()
        .route(
            consent::Authorize::PATH,
            get(consent::ask).post(consent::settle),
        )
        .handle(pair::code)
        .handle(pair::confirm)
        .handle(pair::approve)
        .handle(pair::decline)
        .layer(from_fn(from_this_site))
        .layer(from_fn_with_state(state.clone(), super::gate));
    let sessions = Router::new()
        .handle(login::form)
        .handle(setup::form)
        .handle(session::resume)
        .handle(session::renew)
        .handle(session::sign_out)
        .handle(proxy::resume)
        .handle(proxy::renew)
        .layer(from_fn(from_this_site));
    passwords
        .merge(challenges)
        .merge(approvals)
        .merge(sessions)
        .layer(map_response(super::unstored))
        .layer(askama_datastar::SecurityHeaders::new(&state.assets.csp()))
}

/// Refuses a POST that no page of this site is known to have sent. A browser
/// says so of the forms here, which carry nothing else to tell by.
async fn from_this_site(req: Request, next: Next) -> Response {
    if req.method() == Method::POST && !koan_auth::web::same_origin(req.headers()) {
        return (StatusCode::FORBIDDEN, "cross-site request refused").into_response();
    }
    next.run(req).await
}

/// What every page outside the shell has around its own content, drawn by
/// `sign_in/frame.html`, which their templates extend.
pub(super) struct Frame {
    assets: Arc<Assets>,
    title: &'static str,
}

impl Frame {
    fn new(s: &UiState, title: &'static str) -> Self {
        Self {
            assets: s.assets.clone(),
            title,
        }
    }

    fn head(&self) -> kit::Head<'_> {
        self.assets.head().title(format!("{} · kōan", self.title))
    }
}

/// Where to go after signing in: a path on this server, or the albums. Not
/// the auth routes themselves, which would loop.
fn local_path(next: &str) -> &str {
    koan_auth::web::local_path(next)
        .filter(|p| !p.starts_with("/auth/") && !p.starts_with(Login::PATH))
        .unwrap_or("/")
}
