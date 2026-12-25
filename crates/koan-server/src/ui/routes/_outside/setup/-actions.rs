//! Making the first admin.

use askamastar::{Address as _, post};
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::middleware::from_fn_with_state;
use axum::response::{IntoResponse, Response};
use koan_core::invite::{self, AccountError};

use crate::auth::routes::{ClientIp, SignedIn, authenticate, login_rate_limit};
use crate::share::blocking;
use crate::ui::routes::_outside::Frame;
use crate::ui::routes::_outside::auth::signed_in;
use crate::ui::routes::_outside::login::Login;
use crate::ui::routes::_outside::setup::{SetupPage, open_for_setup};
use crate::ui::{UiState, capitalised, open};

/// Checking a password is deliberately expensive, and so is hashing the first
/// admin's, so these share the JSON login's per-address window.
pub fn layer(router: Router<UiState>, state: &UiState) -> Router<UiState> {
    router.layer(from_fn_with_state(state.auth.clone(), login_rate_limit))
}

#[post("/setup")]
pub struct Create {
    #[serde(default)]
    code: String,
    username: String,
    password: String,
    confirm: String,
}

pub async fn create(State(s): State<UiState>, ClientIp(from): ClientIp, f: Create) -> Response {
    let Some(code) = open_for_setup(&s).await else {
        return Login::at().redirect().into_response();
    };
    let again = |status: StatusCode, why: String| {
        let page = SetupPage {
            frame: Frame::new(&s, "Set up"),
            code: f.code.clone(),
            username: f.username.clone(),
            error: Some(why),
        };
        (status, page).into_response()
    };
    if !code.matches(&f.code) {
        log::warn!("web UI: a wrong setup code was entered at /setup, from {from}");
        let why =
            "That is not the setup code. The server writes it to its log while this page is open.";
        return again(StatusCode::FORBIDDEN, why.into());
    }
    if f.password != f.confirm {
        let why = "The passwords do not match.";
        return again(StatusCode::BAD_REQUEST, why.into());
    }
    let pool = s.pool.clone();
    let (username, password) = (f.username.clone(), f.password.clone());
    let made = blocking(move || {
        let db = open(&pool)?;
        Some(invite::create_first_admin(&db.conn, &username, &password))
    })
    .await;
    match made {
        Some(Ok(_)) => {}
        // Someone else finished first: theirs is the server now.
        Some(Err(AccountError::AlreadySetUp)) => return Login::at().redirect().into_response(),
        Some(Err(e)) => return again(StatusCode::BAD_REQUEST, capitalised(&e.to_string())),
        None => {
            let why = "The account could not be made.";
            return again(StatusCode::INTERNAL_SERVER_ERROR, why.into());
        }
    }
    let username = f.username.trim();
    log::warn!("web UI: {username:?} made the first admin account through /setup, from {from}");
    match authenticate(&s.auth, username, &f.password, None, from).await {
        Ok(SignedIn::Session(_, access, refresh)) => signed_in(&s, "/", &access, &refresh),
        // Made, but not signed in: the sign-in form will do it.
        Ok(SignedIn::NeedsSecond { .. }) | Err(_) => Login::at().redirect().into_response(),
    }
}
