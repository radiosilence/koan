//! The sign-in page: a password, or a passkey on its own.

use askamastar::{Address as _, get, post, view};
use axum::Json;
use axum::extract::State;
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use koan_auth::second_factor::Purpose;
use koan_kit_web as kit;

use super::proxy::{ProxyResume, Vouch, vouched};
use super::second_step::SecondStep;
use super::session::signed_in;
use super::setup::{Setup, open_for_setup};
use super::{Frame, local_path};
use crate::auth::routes::{ClientIp, SignedIn, authenticate, passkey_sign_in};
use crate::ui::UiState;

const FAILED: &str = "Signing in failed. Try again.";

#[get("/login")]
pub(in crate::ui) struct Login {
    next: String,
}

/// The sign-in form, with what went wrong last time.
#[view("sign_in/login.html")]
pub(super) struct LoginPage {
    frame: Frame,
    next: String,
    error: Option<&'static str>,
    /// On a demo server, the shared account, filled in.
    demo: Option<(&'static str, &'static str)>,
    /// Whether a passkey can sign in here: not where the server's address
    /// allows none. The page's script asks for a challenge as it loads.
    passkey: bool,
}

impl LoginPage {
    pub(super) fn new(s: &UiState, next: &str, error: Option<&'static str>) -> Self {
        Self {
            frame: Frame::new(s, "Sign in"),
            next: next.to_owned(),
            error,
            demo: crate::demo::enabled().then_some((crate::demo::USERNAME, crate::demo::PASSWORD)),
            passkey: s.relying_party().is_some(),
        }
    }

    fn username(&self) -> kit::Field<'static> {
        let mut input = kit::Input::text(SignIn::USERNAME)
            .autocomplete(if self.passkey {
                "username webauthn"
            } else {
                "username"
            })
            .attr("autocapitalize", "none")
            .attr("spellcheck", "false")
            .required()
            .autofocus();
        if let Some((name, _)) = self.demo {
            input = input.value(name);
        }
        kit::Field::new("username", input)
    }

    fn password(&self) -> kit::Field<'static> {
        let mut input = kit::Input::password(SignIn::PASSWORD)
            .autocomplete("current-password")
            .required();
        if let Some((_, password)) = self.demo {
            input = input.value(password);
        }
        kit::Field::new("password", input)
    }
}

pub(super) async fn form(
    State(s): State<UiState>,
    headers: HeaderMap,
    ext: Extensions,
    Login { next }: Login,
) -> Response {
    let next = local_path(&next);
    if !s.auth_enabled {
        return Redirect::to(next).into_response();
    }
    if vouched(&s, &headers, &ext) != Vouch::Absent {
        return ProxyResume::at().next(next).redirect().into_response();
    }
    // Nobody to sign in as yet: make the admin first.
    if open_for_setup(&s).await.is_some() {
        return Setup::at().redirect().into_response();
    }
    LoginPage::new(&s, next, None).into_response()
}

#[post("/login")]
pub(in crate::ui) struct SignIn {
    username: String,
    password: String,
    #[serde(default)]
    next: String,
}

pub(super) async fn sign_in(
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

/// A challenge for a passkey to sign in with on its own: the ticket that
/// holds it and `navigator.credentials.get`'s options. Asked by the sign-in
/// page's script, under a per-address limit, so that loading the page
/// stores nothing and nobody can crowd out others' challenges by loading it.
#[post("/login/passkey/challenge")]
pub(in crate::ui) struct Challenge;

pub(super) async fn challenge(State(s): State<UiState>, _: Challenge) -> Response {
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

/// A passkey signing in on its own, from the sign-in page.
#[post("/login/passkey")]
pub(in crate::ui) struct WithPasskey {
    ticket: String,
    /// The passkey's answer, as the page's script wrote it.
    assertion: String,
    #[serde(default)]
    next: String,
}

pub(super) async fn with_passkey(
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

#[cfg(test)]
mod tests;
