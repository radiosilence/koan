//! Registering a passkey or a security key from the Account page. The page's
//! passkey script asks for a challenge, has the browser make a key for it, and
//! sends what it made with the form.

use askamastar::post;
use axum::Json;
use axum::http::StatusCode;
use axum::response::Response;
use koan_auth::second_factor::{self as factor, Added, Purpose, SecondFactorError};
use koan_auth::webauthn;
use koan_core::db::queries::api_keys::signing_out;
use serde_json::json;

use crate::ui::cx::{Cx, Failed};
use crate::ui::routes::_signed_in::_shell::account::_two_step::TwoStep;
use crate::ui::routes::_signed_in::_shell::account::_two_step::added;
use crate::ui::routes::_signed_in::_shell::account::_two_step::allowed;

fn key_name(name: &str) -> Result<String, Failed> {
    let words = "Give the key a name of up to 100 characters.";
    factor::key_name(name).ok_or_else(|| Failed::refused(words))
}

/// Starts registering a key: a ticket, and `navigator.credentials.create`'s
/// options.
#[post("/account/two-step/keys/begin")]
pub struct BeginKey {
    name: String,
}

pub async fn begin(cx: Cx, BeginKey { name }: BeginKey) -> Result<Json<serde_json::Value>, Failed> {
    allowed(&cx)?;
    let rp = cx.ui.relying_party().ok_or_else(|| {
        let words = "Security keys need the server's address (server.url) to be https://.";
        Failed(StatusCode::CONFLICT, words.into())
    })?;
    key_name(&name)?;
    let (user, username) = (cx.user.user_id, &cx.user.username);
    let tickets = cx.ui.auth.users.registrations();
    let (ticket, held) = tickets
        .open(user, username, Purpose::Register)
        .map_err(|e| Failed::broken(&e))?;
    let exclude = cx.act(move |db, _| Ok(factor::key_ids(&db.conn, user)?));
    let options = webauthn::creation_options(
        &rp,
        &factor::user_handle(user),
        username,
        &held.challenge,
        &exclude.await?,
    );
    Ok(Json(json!({ "ticket": ticket, "options": options })))
}

/// Registers the key that the browser made: `registration` is a
/// [`webauthn::Registration`] as JSON.
#[post("/account/two-step/keys")]
pub struct AddKey {
    name: String,
    ticket: String,
    registration: String,
}

pub async fn add(
    cx: Cx,
    AddKey {
        name,
        ticket,
        registration,
    }: AddKey,
) -> Result<Response, Failed> {
    allowed(&cx)?;
    let tickets = cx.ui.auth.users.registrations();
    let held = tickets.get(&ticket, Purpose::Register);
    let held = held.filter(|t| t.user_id == cx.user.user_id);
    tickets.close(&ticket);
    let (Some(held), Some(rp)) = (held, cx.ui.relying_party()) else {
        return Err(Failed::refused("That took too long. Try again."));
    };
    let name = key_name(&name)?;
    let registration = serde_json::from_str(&registration)
        .map_err(|_| Failed::refused("The key's answer could not be read."))?;
    let credential =
        webauthn::register(&rp, &held.challenge, &registration).map_err(SecondFactorError::from)?;
    let registered = cx.act(move |db, cx| {
        let user = cx.user.user_id;
        // The first factor revokes the account's API keys.
        let added = signing_out(&db.conn, user, None, None, || {
            factor::add_key(&db.conn, user, &name, &credential)
        });
        let Added { recovery_codes } = added?;
        Ok(TwoStep::showing(&db.conn, cx, recovery_codes)?)
    });
    Ok(added(&cx, registered.await?).await)
}
