//! What a passkey signs to sign in on its own.

use std::sync::Arc;

use askamastar::post;
use axum::extract::State;
use axum::http::StatusCode;
use axum::middleware::from_fn_with_state;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use koan_auth::second_factor::Purpose;

use crate::auth::routes::{RateLimiter, rate_limit};
use crate::ui::UiState;

pub fn layer(router: Router<UiState>) -> Router<UiState> {
    let limiter = Arc::new(RateLimiter::new(60, 30));
    router.layer(from_fn_with_state(limiter, rate_limit))
}

/// A challenge for a passkey to sign in with on its own: the ticket that
/// holds it and `navigator.credentials.get`'s options. Asked by the sign-in
/// page's script, under a per-address limit, so that loading the page
/// stores nothing and nobody can crowd out others' challenges by loading it.
#[post("/login/passkey/challenge")]
pub struct Challenge;

pub async fn challenge(State(s): State<UiState>, _: Challenge) -> Response {
    let Some(rp) = s.relying_party().filter(|_| s.auth_enabled) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match s.auth.users.passkeys().open(0, "", Purpose::Passkey) {
        Ok((ticket, held)) => Json(serde_json::json!({
            "ticket": ticket,
            "options": koan_auth::webauthn::passkey_options(&rp, &held.challenge),
        }))
        .into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}
