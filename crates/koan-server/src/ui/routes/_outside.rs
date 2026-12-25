//! Signing in and out of the web UI, on kōan's own login and refresh tokens:
//! the session (`auth.rs`, and `ui.rs` behind an authenticating proxy), and the
//! pages that stand outside the shell: sign-in, its second step, setup, and in
//! `_approvals/` pairing a device and OAuth's consent.
//!
//! These are documents of their own, which their handlers answer with, and
//! plain forms, which need no script. No page is followed into one of them in
//! place.

use std::sync::Arc;

use askama_datastar::SecurityHeaders;
use askamastar::Route as _;
use axum::Router;
use axum::extract::Request;
use axum::http::{Method, StatusCode};
use axum::middleware::{Next, from_fn, map_response};
use axum::response::{IntoResponse, Response};
use koan_kit_web as kit;

use crate::ui::routes::_outside::login::Login;
use crate::ui::routes::ui::assets::Assets;
use crate::ui::{UiState, unstored};

/// The gate is around `_approvals/`, and what checks a password or asks for a
/// challenge has a limit of its own around it.
pub fn layer(router: Router<UiState>, state: &UiState) -> Router<UiState> {
    router
        .layer(from_fn(from_this_site))
        .layer(map_response(unstored))
        .layer(SecurityHeaders::new(&state.assets.csp()))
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
/// `_outside/frame.html`, which their templates extend.
pub struct Frame {
    pub assets: Arc<Assets>,
    title: &'static str,
}

impl Frame {
    pub fn new(s: &UiState, title: &'static str) -> Self {
        Self {
            assets: s.assets.clone(),
            title,
        }
    }

    pub fn head(&self) -> kit::Head<'_> {
        self.assets.head().title(format!("{} · kōan", self.title))
    }
}

/// Where to go after signing in: a path on this server, or the albums. Not
/// the auth routes themselves, which would loop.
pub fn local_path(next: &str) -> &str {
    koan_auth::web::local_path(next)
        .filter(|p| !p.starts_with("/auth/") && !p.starts_with(Login::PATH))
        .unwrap_or("/")
}
