//! Account: who is signed in; linking a device by its camera; two-step
//! sign-in; the API keys and app passwords Subsonic apps sign in with; and
//! the account's other pages.

use askamastar::{Address as _, Page, get, view};
use axum::response::Result;
use koan_core::invite::{self, Invite};
use koan_kit_web as kit;

use crate::auth::AuthUser;
use crate::ui::cx::Cx;
use crate::ui::frame::Frame;
use crate::ui::frame::Section;
use crate::ui::routes::_outside::auth::SignOut;
use crate::ui::routes::_signed_in::_shell::_admin::users::Users;
use crate::ui::routes::_signed_in::_shell::account::_credentials::Credentials;
use crate::ui::routes::_signed_in::_shell::account::_two_step::TwoStep;
use crate::ui::routes::_signed_in::_shell::assistants::Assistants;
use crate::ui::routes::_signed_in::_shell::scrobbling::Scrobbling;
use crate::ui::{Logged, is_admin};

#[get("/account")]
pub struct Account;

#[view("_signed-in/_shell/account/page.html")]
pub struct AccountPage {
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
                let has_factors =
                    crate::ui::routes::_signed_in::_shell::account::_two_step::refused(cx)
                        .is_none();
                Ok(SigningIn {
                    link: server.and_then(|server| link_device(conn, server, &cx.user)),
                    two_step: has_factors.then(|| TwoStep::read(conn, cx)).transpose()?,
                    keys: crate::ui::routes::_signed_in::_shell::account::_keys::section(
                        conn,
                        cx.user.user_id,
                    )?,
                    app_passwords:
                        crate::ui::routes::_signed_in::_shell::account::_app_passwords::section(
                            conn,
                            cx.user.user_id,
                        )?,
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
    let keys = crate::auth::server_keys(conn).logged()?;
    let token =
        invite::mint_token(conn, &keys, user.user_id, invite::QR_TOKEN_TTL_SECS).logged()?;
    let link = Invite::with_token(server, &user.username, &token, None).qr_link();
    Some(LinkDevice {
        qr: kit::Qr::new(&link).map(|q| q.label("Sign-in link as a QR code")),
        link,
    })
}
