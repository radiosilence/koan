//! Signing in and out of the web UI, on kōan's own login and refresh tokens:
//! the session ([`session`], and [`proxy`] behind an authenticating proxy),
//! and the pages that stand outside the shell (sign-in, its second step,
//! setup, pairing a device, and OAuth's consent), each drawn in the sign-in
//! frame.

use std::sync::Arc;

use askama::Template;
use askamastar::Route as _;
use axum::http::StatusCode;
use axum::middleware::from_fn_with_state;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use koan_kit_web as kit;
use serde::Deserialize;

use self::proxy::ProxyRenew;
use self::session::{Renew, SignOut};
use super::{UiState, document, paths};
use crate::auth::routes::{RateLimiter, login_rate_limit, rate_limit};
use crate::html::{Html, Render};

pub(super) mod consent;
pub(super) mod login;
pub(super) mod pair;
pub(super) mod proxy;
pub(super) mod second_step;
pub(super) mod session;
pub(super) mod setup;

/// The routes outside the gate: signing in, renewing and signing out. The
/// consent and pairing pages sit behind it, as plain forms that prove their
/// origin themselves.
pub(super) fn routes(state: &UiState) -> axum::Router<UiState> {
    let gate = || from_fn_with_state(state.clone(), super::gate);
    // Checking a password is deliberately expensive, so the form shares the
    // JSON login's per-IP window.
    let limited = || from_fn_with_state(state.auth.clone(), login_rate_limit);
    let consent = axum::Router::new()
        .route(
            paths::AUTHORIZE,
            get(consent::authorize).post(consent::approve),
        )
        .layer(gate());
    let pairing = axum::Router::new()
        .route(paths::PAIR, get(pair::form))
        .route(paths::PAIRING, get(pair::confirm))
        .route(paths::PAIR_APPROVE, post(pair::approve))
        .route(paths::PAIR_DECLINE, post(pair::decline))
        .layer(gate());
    axum::Router::new()
        .merge(consent)
        .merge(pairing)
        .route(
            paths::LOGIN,
            get(login::form).merge(post(login::login).layer(limited())),
        )
        .route(
            paths::LOGIN_SECOND,
            post(second_step::second).layer(limited()),
        )
        .route(paths::LOGIN_PASSKEY, post(login::passkey).layer(limited()))
        .route(
            paths::LOGIN_PASSKEY_CHALLENGE,
            post(login::passkey_challenge).layer(from_fn_with_state(
                Arc::new(RateLimiter::new(60, 30)),
                rate_limit,
            )),
        )
        // Making the first admin hashes a password, so it shares sign-in's window.
        .route(
            paths::SETUP,
            get(setup::form).merge(post(setup::create).layer(limited())),
        )
        .route(paths::RESUME, get(session::resume))
        .route(paths::PROXY_RESUME, get(proxy::proxy_resume))
        .route(ProxyRenew::PATH, post(proxy::proxy_renew))
        .route(Renew::PATH, post(session::renew))
        .route(SignOut::PATH, post(session::signout))
}

/// The frame every page outside the shell is drawn in: the head, kōan's name
/// and the page's own body.
#[derive(Template)]
#[template(path = "sign_in/frame.html")]
pub(super) struct Frame<'a> {
    base: String,
    assets: &'a super::assets::Assets,
    title: &'a str,
    body: Html,
    /// The passkey script, for a page with a passkey form.
    passkey: bool,
}

impl Frame<'_> {
    fn head(&self) -> kit::Head<'_> {
        self.assets.head().title(format!("{} · kōan", self.title))
    }
}

/// A page outside the shell, whole, with `status`.
pub(super) fn framed(
    s: &UiState,
    status: StatusCode,
    title: &str,
    body: Html,
    passkey: bool,
) -> Response {
    let frame = Frame {
        base: s.base(),
        assets: &s.assets,
        title,
        body,
        passkey,
    };
    document(s, status, &frame.html())
}

/// Where to go after signing in: a path on this server, or the albums. Not
/// the auth routes themselves, which would loop.
pub(super) fn local_path(next: &str) -> &str {
    koan_auth::web::local_path(next)
        .filter(|p| !p.starts_with("/auth/") && !p.starts_with("/login"))
        .unwrap_or("/")
}

/// A form cannot carry Datastar's header, so these POSTs prove they came from
/// this origin the way a browser does: see `koan_auth::web::same_origin`.
pub(super) use koan_auth::web::same_origin;

pub(super) fn cross_site() -> Response {
    (StatusCode::FORBIDDEN, "cross-site request refused").into_response()
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct NextParam {
    pub(super) next: String,
}
