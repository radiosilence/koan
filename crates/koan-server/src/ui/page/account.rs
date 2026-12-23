//! Account: who is signed in; linking a device by its camera; two-step
//! sign-in; the API keys and app passwords Subsonic apps sign in with; and
//! the account's other pages.

use askamastar::{Address as _, Page, get, view};
use axum::response::{Redirect, Result};
use koan_core::invite::{self, Invite};
use koan_kit_web as kit;

use self::credentials::Credentials;
use self::two_step::TwoStep;
use super::Section;
use super::assistants::Assistants;
use super::scrobbling::Scrobbling;
use super::users::Users;
use crate::auth::AuthUser;
use crate::ui::cx::Cx;
use crate::ui::frame::Frame;
use crate::ui::sign_in::session::SignOut;
use crate::ui::{Logged, is_admin};

pub(in crate::ui) mod app_passwords;
mod credentials;
pub(in crate::ui) mod keys;
pub(in crate::ui) mod two_step;

#[get("/account")]
pub(in crate::ui) struct Account;

#[view("account/page.html")]
pub(in crate::ui) struct AccountPage {
    frame: Frame,
    username: String,
    admin: bool,
    /// Absent on a server without sign-in, which has no accounts.
    signing_in: Option<SigningIn>,
}

/// What the account signs in with.
struct SigningIn {
    link: Option<LinkDevice>,
    /// Absent for the demo's shared account.
    two_step: Option<TwoStep>,
    keys: Credentials,
    app_passwords: Credentials,
}

/// The sign-in link as a QR code, for a phone to scan off this screen.
struct LinkDevice {
    qr: Option<kit::Qr<'static>>,
    link: String,
}

impl Page for Account {
    type Cx = Cx;
    type View = AccountPage;

    async fn load(&self, cx: &Cx) -> Result<AccountPage> {
        let signing_in = if cx.ui.auth_enabled {
            let read = cx.read(Section::Account, |conn, cx| {
                let server = cx.ui.server_url.as_deref();
                let has_factors = two_step::refused(cx).is_none();
                Ok(SigningIn {
                    link: server.and_then(|server| link_device(conn, server, &cx.user)),
                    two_step: has_factors.then(|| TwoStep::read(conn, cx)).transpose()?,
                    keys: keys::section(conn, cx.user.user_id)?,
                    app_passwords: app_passwords::section(conn, cx.user.user_id)?,
                })
            });
            Some(read.await?)
        } else {
            None
        };
        Ok(AccountPage {
            frame: Frame::of(cx, Section::Account, "Account"),
            username: cx.user.username.clone(),
            admin: is_admin(&cx.user),
            signing_in,
        })
    }
}

fn link_device(conn: &rusqlite::Connection, server: &str, user: &AuthUser) -> Option<LinkDevice> {
    let keys = crate::auth::signing_keys().logged()?;
    let token =
        invite::mint_token(conn, &keys.0, user.user_id, invite::QR_TOKEN_TTL_SECS).logged()?;
    let link = Invite::with_token(server, &user.username, &token, None).qr_link();
    Some(LinkDevice {
        qr: kit::Qr::new(&link).map(|q| q.label("Sign-in link as a QR code")),
        link,
    })
}

/// Where the keys were before they were a part of Account.
#[get("/keys")]
pub(in crate::ui) struct Before;

pub(in crate::ui) async fn moved(_: Before) -> Redirect {
    Account::at().redirect()
}
