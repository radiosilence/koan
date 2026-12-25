//! Signing in, with a password or with a passkey on its own.

use askamastar::{Address as _, post};
use axum::Router;
use axum::extract::State;
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::middleware::from_fn_with_state;
use axum::response::{IntoResponse, Response};
use koan_auth::second_factor::Purpose;

use crate::auth::routes::{ClientIp, SignedIn, authenticate, login_rate_limit, passkey_sign_in};
use crate::ui::UiState;
use crate::ui::routes::_outside::auth::signed_in;
use crate::ui::routes::_outside::local_path;
use crate::ui::routes::_outside::login::_actions::second_step::SecondStep;
use crate::ui::routes::_outside::login::LoginPage;
use crate::ui::routes::_outside::ui::{ProxyResume, Vouch, vouched};

const FAILED: &str = "Signing in failed. Try again.";

/// Checking a password is deliberately expensive, and so is hashing the first
/// admin's, so these share the JSON login's per-address window.
pub fn layer(router: Router<UiState>, state: &UiState) -> Router<UiState> {
    router.layer(from_fn_with_state(state.auth.clone(), login_rate_limit))
}

#[post("/login")]
pub struct SignIn {
    username: String,
    password: String,
    #[serde(default)]
    next: String,
}

pub async fn sign_in(
    State(s): State<UiState>,
    ClientIp(from): ClientIp,
    headers: HeaderMap,
    ext: Extensions,
    f: SignIn,
) -> Response {
    let next = local_path(&f.next);
    // Through the proxy, the proxy says who is signed in, not a password.
    if vouched(&s, &headers, &ext) != Vouch::Absent {
        return ProxyResume::at().next(next).redirect().into_response();
    }
    let (status, error) = match authenticate(&s.auth, &f.username, &f.password, None, from).await {
        Ok(SignedIn::Session(_, access, refresh)) => return signed_in(&s, next, &access, &refresh),
        Ok(SignedIn::NeedsSecond { user, .. }) => {
            let tickets = s.auth.users.tickets();
            match tickets.open(user.id, &user.username, Purpose::SignIn) {
                Ok((ticket, held)) => {
                    let page = SecondStep::new(&s, next, ticket, &held, None).await;
                    return page.into_response();
                }
                Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, FAILED),
            }
        }
        Err(refused) => {
            let status = refused.status();
            let error = match status {
                StatusCode::UNAUTHORIZED => "Wrong username or password.",
                StatusCode::TOO_MANY_REQUESTS => {
                    "Too many failed sign-ins for this account. Try again in a minute."
                }
                _ => FAILED,
            };
            (status, error)
        }
    };
    (status, LoginPage::new(&s, next, Some(error))).into_response()
}

/// A passkey signing in on its own, from the sign-in page.
#[post("/login/passkey")]
pub struct WithPasskey {
    ticket: String,
    /// The passkey's answer, as the page's script wrote it.
    assertion: String,
    #[serde(default)]
    next: String,
}

pub async fn with_passkey(
    State(s): State<UiState>,
    ClientIp(from): ClientIp,
    f: WithPasskey,
) -> Response {
    let next = local_path(&f.next);
    let (status, error) = match (s.relying_party(), serde_json::from_str(&f.assertion)) {
        (Some(rp), Ok(assertion)) => {
            match passkey_sign_in(&s.auth, f.ticket, assertion, rp, from).await {
                Ok((_, access, refresh)) => return signed_in(&s, next, &access, &refresh),
                Err(refused) => {
                    let status = refused.status();
                    let error = match status {
                        StatusCode::UNAUTHORIZED => {
                            "That passkey does not sign in to this server, or did not check it was you."
                        }
                        StatusCode::GONE => "That took too long. Try again.",
                        _ => FAILED,
                    };
                    (status, error)
                }
            }
        }
        _ => (StatusCode::BAD_REQUEST, FAILED),
    };
    (status, LoginPage::new(&s, next, Some(error))).into_response()
}
