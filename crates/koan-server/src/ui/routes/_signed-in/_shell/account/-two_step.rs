//! Two-step sign-in on the Account page: setting up an authenticator app, new
//! recovery codes, and removing a factor; [`keys`] adds passkeys and security
//! keys. The rules are `koan_auth::second_factor`'s; this draws them.
//!
//! The first factor added ends every session, key and app password the
//! account had, this browser's session included, so the response that adds it
//! carries a new session for this browser, which has just shown both. Removing
//! the last one ends the sessions too, and likewise signs this browser in
//! again.

use askamastar::{post, view};
use axum::response::{IntoResponse, Response};
use koan_auth::second_factor::{self as factor, Added, Factors, KeyRow, SecondFactorError};
use koan_core::db::connection::DbError;
use koan_core::db::queries::api_keys::signing_out;
use koan_kit_web as kit;
use rusqlite::Connection;

use crate::ui::capitalised;
use crate::ui::cx::{Cx, Failed};
use crate::ui::parts::day;
use crate::ui::routes::_signed_in::_shell::account::_two_step::keys::AddKey;
use crate::ui::routes::_signed_in::_shell::account::_two_step::keys::BeginKey;

/// The section, as the account's factors stand.
#[view("_signed-in/_shell/account/-two_step.html")]
pub struct TwoStep {
    pub factors: Factors,
    setup: Option<Setup>,
    /// Security keys need `server.url` at an address browsers allow them on.
    keys_possible: bool,
    /// Recovery codes just made, shown this once.
    codes: Option<Vec<String>>,
}

/// An authenticator app being set up: its QR code, and the secret to type
/// instead, grouped in fours as apps show it.
struct Setup {
    qr: Option<kit::Qr<'static>>,
    secret: String,
}

impl TwoStep {
    pub fn read(conn: &Connection, cx: &Cx) -> Result<Self, DbError> {
        let factors = factor::factors(conn, cx.user.user_id)?;
        let pending = if factors.totp {
            None
        } else {
            let key = factor::totp_key(&cx.ui.auth.keys);
            factor::pending_totp(conn, &key, cx.user.user_id)?
        };
        Ok(Self {
            factors,
            setup: pending.map(|secret| Setup::of(cx, &secret)),
            keys_possible: cx.ui.relying_party().is_some(),
            codes: None,
        })
    }

    /// With `codes` in it, where there are any.
    pub fn showing(
        conn: &Connection,
        cx: &Cx,
        codes: Option<Vec<String>>,
    ) -> Result<Self, DbError> {
        Ok(Self {
            codes,
            ..Self::read(conn, cx)?
        })
    }

    fn code(&self) -> kit::Input<'static> {
        kit::Input::text(ConfirmTotp::CODE)
            .placeholder("Code from the app")
            .label("Code from the app")
            .attr("inputmode", "numeric")
            .attr("maxlength", "6")
            .autocomplete("one-time-code")
            .required()
            .class("flex-1")
    }

    fn key_name(&self) -> kit::Input<'static> {
        kit::Input::text(AddKey::NAME)
            .placeholder("Name, e.g. iPhone or YubiKey")
            .label("Passkey or security key name")
            .attr("maxlength", factor::MAX_NAME.to_string())
            .autocomplete("off")
            .required()
            .class("flex-1")
    }

    fn key_detail(&self, k: &KeyRow) -> String {
        let added = day(k.created_at);
        match k.last_used_at {
            Some(used) => format!("Added {added} · last used {}", day(used)),
            None => format!("Added {added} · never used"),
        }
    }

    fn remove_totp(&self) -> kit::Button<'static> {
        self.remove(RemoveTotp::at(), "Remove the authenticator app?")
    }

    fn remove_key(&self, k: &KeyRow) -> kit::Button<'static> {
        self.remove(RemoveKey::at(k.id), "Remove this security key?")
    }

    fn remove(&self, at: askamastar::Action, question: &'static str) -> kit::Button<'static> {
        let is_last = usize::from(self.factors.totp) + self.factors.keys.len() == 1;
        let question = if is_last {
            "This is your last second factor: removing it turns two-step sign-in off and signs out your other browsers."
        } else {
            question
        };
        kit::Button::quiet("Remove")
            .bad()
            .post(at)
            .confirm(question, "Remove")
    }

    fn new_codes(&self) -> kit::Button<'static> {
        kit::Button::standard("Make new codes")
            .post(NewCodes::at())
            .confirm(
                "Make new recovery codes? The ones you have stop working.",
                "Make new codes",
            )
    }
}

impl Setup {
    fn of(cx: &Cx, secret: &[u8]) -> Self {
        let uri = koan_auth::totp::key_uri(&issuer(cx), &cx.user.username, secret);
        let plain = koan_auth::totp::base32(secret);
        let fours = plain.as_bytes().chunks(4).map(String::from_utf8_lossy);
        Self {
            qr: kit::Qr::new(&uri).map(|q| q.label("Authenticator app setup as a QR code")),
            secret: fours.collect::<Vec<_>>().join(" "),
        }
    }
}

/// How an authenticator app lists this server: kōan, and the host when there
/// is one, so that two servers' entries can be told apart.
fn issuer(cx: &Cx) -> String {
    let url = cx.ui.server_url.as_deref();
    url.and_then(|u| reqwest::Url::parse(u).ok())
        .and_then(|u| u.host_str().map(str::to_owned))
        .map_or_else(|| "kōan".to_owned(), |host| format!("kōan ({host})"))
}

/// Why the caller may not change their second factor, if they may not: a
/// server without accounts, or the demo's shared account, which a visitor
/// would otherwise lock everyone out of.
pub fn refused(cx: &Cx) -> Option<&'static str> {
    if !cx.ui.auth_enabled {
        return Some("This server runs without sign-in.");
    }
    let is_shared = crate::demo::enabled() && cx.user.username == crate::demo::USERNAME;
    is_shared.then_some("The demo's shared account cannot have two-step sign-in.")
}

pub fn allowed(cx: &Cx) -> Result<(), Failed> {
    refused(cx).map_or(Ok(()), |why| Err(Failed::forbidden(why)))
}

/// The section, with a new session for this browser where the change `ended`
/// the account's.
async fn answer(cx: &Cx, section: TwoStep, ended: bool) -> Response {
    let auth = &cx.ui.auth;
    let session = if ended {
        crate::auth::routes::session_for(auth, cx.user.user_id).await
    } else {
        None
    };
    let cookies = session.map(|(access, refresh)| auth.session_cookies(&access, &refresh));
    (cookies, section).into_response()
}

/// The section after a factor was added to it. The first comes with recovery
/// codes, and signs out the devices that are linked.
pub async fn added(cx: &Cx, section: TwoStep) -> Response {
    let is_first = section.codes.is_some();
    if is_first {
        let username = cx.user.username.clone();
        let _ = tokio::task::spawn_blocking(move || {
            crate::clients::registry().disconnect(&username);
        })
        .await;
    }
    answer(cx, section, is_first).await
}

/// The section after `remove` took a factor from it.
async fn removed(
    cx: Cx,
    remove: impl FnOnce(&Connection, i64) -> rusqlite::Result<bool> + Send + 'static,
) -> Result<Response, Failed> {
    allowed(&cx)?;
    let done = cx.act(move |db, cx| {
        let was_on = factor::enabled(&db.conn, cx.user.user_id)?;
        remove(&db.conn, cx.user.user_id)?;
        let section = TwoStep::read(&db.conn, cx)?;
        let is_off = was_on && !section.factors.enabled();
        Ok((section, is_off))
    });
    let (section, is_off) = done.await?;
    Ok(answer(&cx, section, is_off).await)
}

#[post("/account/two-step/totp")]
pub struct BeginTotp;

pub async fn begin_totp(cx: Cx, _: BeginTotp) -> Result<TwoStep, Failed> {
    allowed(&cx)?;
    let begun = cx.act(|db, cx| {
        let key = factor::totp_key(&cx.ui.auth.keys);
        factor::begin_totp(&db.conn, &key, cx.user.user_id)?;
        Ok(TwoStep::read(&db.conn, cx)?)
    });
    begun.await
}

/// Turns the authenticator app on, with the code that it shows.
#[post("/account/two-step/totp/confirm")]
pub struct ConfirmTotp {
    code: String,
}

pub async fn confirm_totp(cx: Cx, ConfirmTotp { code }: ConfirmTotp) -> Result<Response, Failed> {
    allowed(&cx)?;
    if cx.ui.auth.users.codes_spent(&cx.user.username) {
        let words = "Too many wrong codes. Try again in a minute.";
        return Err(Failed::refused(words));
    }
    let confirmed = cx.act(move |db, cx| {
        let key = factor::totp_key(&cx.ui.auth.keys);
        let user = cx.user.user_id;
        // The first factor revokes the account's API keys.
        let added = signing_out(&db.conn, user, None, None, || {
            factor::confirm_totp(&db.conn, &key, user, &code)
        });
        if matches!(added, Err(SecondFactorError::WrongCode)) {
            cx.ui.auth.users.code_failed(&cx.user.username);
        }
        let Added { recovery_codes } = added?;
        Ok(TwoStep::showing(&db.conn, cx, recovery_codes)?)
    });
    Ok(added(&cx, confirmed.await?).await)
}

#[post("/account/two-step/totp/remove")]
pub struct RemoveTotp;

pub async fn remove_totp(cx: Cx, _: RemoveTotp) -> Result<Response, Failed> {
    removed(cx, factor::remove_totp).await
}

#[post("/account/two-step/keys/{id}/remove")]
pub struct RemoveKey {
    id: i64,
}

pub async fn remove_key(cx: Cx, RemoveKey { id }: RemoveKey) -> Result<Response, Failed> {
    removed(cx, move |conn, user| factor::remove_key(conn, user, id)).await
}

#[post("/account/two-step/recovery-codes")]
pub struct NewCodes;

pub async fn new_codes(cx: Cx, _: NewCodes) -> Result<TwoStep, Failed> {
    allowed(&cx)?;
    let made = cx.act(|db, cx| {
        let user = cx.user.user_id;
        if !factor::enabled(&db.conn, user)? {
            return Err(Failed::refused("Turn two-step sign-in on first."));
        }
        let codes = factor::replace_recovery_codes(&db.conn, user)?;
        Ok(TwoStep::showing(&db.conn, cx, Some(codes))?)
    });
    made.await
}

impl From<SecondFactorError> for Failed {
    fn from(e: SecondFactorError) -> Self {
        use SecondFactorError as E;
        match e {
            E::AlreadyOn => Self::refused("The authenticator app is already set up."),
            E::NothingPending => Self::refused("Nothing is waiting to be confirmed. Start again."),
            E::WrongCode => Self::refused(
                "That code is not right. Check the app's clock, and try the next code.",
            ),
            E::TooManyKeys | E::KeyTaken | E::WebAuthn(_) => {
                Self::refused(capitalised(&e.to_string()))
            }
            E::Db(e) => e.into(),
            E::Auth(_) => Self::broken(&e),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::ui::fixture::*;

    /// The first factor revokes the account's API keys, and what they signed
    /// in is forgotten with them.
    #[tokio::test]
    async fn turning_two_step_on_forgets_the_devices_it_signs_out() {
        let f = setup(true);
        let db = Database::open(f.state.pool.path()).unwrap();
        let alice = queries::auth::get_user_by_username(&db.conn, "alice")
            .unwrap()
            .unwrap()
            .id;
        let (_, phone) = queries::api_keys::create_api_key(&db.conn, alice, "phone").unwrap();
        queries::api_keys::set_device_key(&db.conn, &phone, "dev-phone", "PHONE").unwrap();
        queries::link::record_device(&db.conn, "dev-phone", "alice", "phone", "ios", 1).unwrap();
        let ours = || queries::link::is_own(&db.conn, "alice", "dev-phone").unwrap();

        let key = koan_auth::second_factor::totp_key(&f.state.keys);
        let secret = koan_auth::second_factor::begin_totp(&db.conn, &key, alice).unwrap();
        let confirm = |code: String| {
            let form = format!("code={code}");
            let request = post_form(&f.state, "/account/two-step/totp/confirm", &form);
            send(&f.app, request)
        };
        confirm("not a code".into()).await;
        assert!(ours(), "nothing was turned on");
        let step = koan_auth::totp::step(koan_core::clock::unix_secs());
        let r = confirm(format!(
            "{:06}",
            koan_auth::totp::hotp(&secret, step as u64)
        ))
        .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        assert!(koan_auth::second_factor::enabled(&db.conn, alice).unwrap());
        assert!(!ours());
    }
}
