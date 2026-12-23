//! Registering a passkey or a security key from the Account page.

use axum::Extension;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use koan_auth::second_factor::{self as factor, Added, Purpose, SecondFactorError};
use koan_auth::webauthn::{self, Registration};
use serde::Deserialize;

use super::{answer, refused, section};
use crate::auth::AuthUser;
use crate::share::blocking;
use crate::ui::{Logged, Sent, UiState, capitalised, flash_bad, open};

fn json_error(status: StatusCode, message: &str) -> Response {
    (
        status,
        axum::Json(serde_json::json!({ "message": message })),
    )
        .into_response()
}

#[derive(Deserialize)]
pub(in crate::ui) struct BeginKey {
    name: String,
}

/// Start registering a security key: a ticket and `navigator.credentials
/// .create`'s options, for the page's script.
pub(in crate::ui) async fn begin_key(
    State(s): State<UiState>,
    Extension(user): Extension<AuthUser>,
    axum::Json(req): axum::Json<BeginKey>,
) -> Response {
    if let Some(why) = refused(&s, &user) {
        return json_error(StatusCode::FORBIDDEN, why);
    }
    let Some(rp) = s.relying_party() else {
        return json_error(
            StatusCode::CONFLICT,
            "Security keys need the server's address (server.url) to be https://.",
        );
    };
    if factor::key_name(&req.name).is_none() {
        return json_error(
            StatusCode::BAD_REQUEST,
            "Give the key a name of up to 100 characters.",
        );
    }
    let Ok((ticket, held)) =
        s.auth
            .users
            .registrations()
            .open(user.user_id, &user.username, Purpose::Register)
    else {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "That did not work.");
    };
    let (st, id) = (s.clone(), user.user_id);
    let exclude = blocking(move || factor::key_ids(&open(&st.pool)?.conn, id).logged())
        .await
        .unwrap_or_default();
    let options = webauthn::creation_options(
        &rp,
        &factor::user_handle(user.user_id),
        &user.username,
        &held.challenge,
        &exclude,
    );
    axum::Json(serde_json::json!({ "ticket": ticket, "options": options })).into_response()
}

#[derive(Deserialize)]
pub(in crate::ui) struct FinishKey {
    ticket: String,
    name: String,
    registration: Registration,
}

/// Register the security key the page's script made, which it sends through
/// Datastar, and answer with the section redrawn.
pub(in crate::ui) async fn finish_key(
    State(s): State<UiState>,
    Extension(user): Extension<AuthUser>,
    Sent(req): Sent<FinishKey>,
) -> Response {
    if let Some(why) = refused(&s, &user) {
        return flash_bad(why);
    }
    let tickets = s.auth.users.registrations();
    let held = tickets
        .get(&req.ticket, Purpose::Register)
        .filter(|t| t.user_id == user.user_id);
    tickets.close(&req.ticket);
    let (Some(held), Some(rp)) = (held, s.relying_party()) else {
        return flash_bad("That took too long. Try again.");
    };
    let Some(name) = factor::key_name(&req.name) else {
        return flash_bad("Give the key a name of up to 100 characters.");
    };
    let credential = match webauthn::register(&rp, &held.challenge, &req.registration) {
        Ok(c) => c,
        Err(e) => return flash_bad(&capitalised(&e.to_string())),
    };
    let (st, id) = (s.clone(), user.user_id);
    let done = blocking(move || {
        let db = open(&st.pool)?;
        Some(match factor::add_key(&db.conn, id, &name, &credential) {
            Ok(Added { recovery_codes }) => {
                let first = recovery_codes.is_some();
                Ok((section(&st, &db.conn, id, recovery_codes, None), first))
            }
            Err(e @ (SecondFactorError::TooManyKeys | SecondFactorError::KeyTaken)) => {
                Err(capitalised(&e.to_string()))
            }
            Err(e) => {
                log::error!("web UI: registering a security key: {e}");
                Err("The key could not be registered.".to_owned())
            }
        })
    })
    .await;
    match done {
        Some(Ok((html, first))) => {
            if first {
                crate::clients::registry().disconnect(&user.username);
            }
            answer(&s, &user, html, first).await
        }
        Some(Err(message)) => flash_bad(&message),
        None => flash_bad("That did not work."),
    }
}
