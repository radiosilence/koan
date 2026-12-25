//! An invite: the link, as text and a QR code, and the email to send it in.
//! The server sends nothing itself; the admin sends the email from their own
//! client.

use askamastar::{post, view};
use koan_core::invite::{self, Invite};
use koan_kit_web as kit;
use rusqlite::Connection;

use crate::clients::registry;
use crate::ui::cx::{Cx, Failed};
use crate::ui::routes::_signed_in::_shell::_admin::users::Panel;
use crate::ui::routes::_signed_in::_shell::_admin::users::Shown;
use crate::ui::routes::_signed_in::_shell::_admin::users::account;

#[view("_signed-in/_shell/_admin/users/-invite.html")]
pub struct Invited {
    invite: Invite,
    qr: Option<kit::Qr<'static>>,
    email: Email,
}

/// The email as rich text, with the link as a button, for pasting into a mail
/// client.
#[view("_signed-in/_shell/_admin/users/-email.html")]
pub struct Email {
    link: String,
    server: String,
    username: String,
    password: Option<String>,
}

impl Invited {
    /// Carries tokens signed with this server's key: the link's, and the QR
    /// code's, which is short-lived.
    pub fn new(
        conn: &Connection,
        server: &str,
        id: i64,
        username: &str,
        password: Option<&str>,
    ) -> Result<Self, Failed> {
        let keys = crate::auth::signing_keys().map_err(|e| Failed::broken(&e))?;
        let token = invite::mint_token(conn, &keys.0, id, invite::TOKEN_TTL_SECS)?;
        let qr_token = invite::mint_token(conn, &keys.0, id, invite::QR_TOKEN_TTL_SECS)?;
        let invite =
            Invite::with_token(server, username, &token, password).with_qr_token(Some(&qr_token));
        let qr = kit::Qr::new(invite.qr_link());
        Ok(Self {
            qr: qr.map(|q| q.label("Invite link as a QR code")),
            email: Email {
                link: invite.link(),
                server: invite.server.clone(),
                username: invite.username.clone(),
                password: invite.password.clone(),
            },
            invite,
        })
    }
}

/// The address an invite leads to.
pub fn address(cx: &Cx) -> Result<&str, Failed> {
    let address = cx.ui.server_url.as_deref();
    address.ok_or_else(|| Failed::refused("The server's address is unknown: set server.url."))
}

#[post("/users/{id}/invite")]
pub struct Reissue {
    id: i64,
}

/// An invite for an account that has a password, which it does not show: the
/// server cannot read one back.
pub async fn reissue(cx: Cx, Reissue { id }: Reissue) -> Result<Panel, Failed> {
    let invited = cx.act(move |db, cx| {
        let (server, row) = (address(cx)?, account(&db.conn, id)?);
        let invited = Invited::new(&db.conn, server, row.id, &row.username, None)?;
        Ok(Panel::of(row.id, Shown::Invite(Box::new(invited))))
    });
    invited.await
}

/// Gives an account a password made up here, and an invite with it.
#[post("/users/{id}/password/reset")]
pub struct Reset {
    id: i64,
}

pub async fn reset(cx: Cx, Reset { id }: Reset) -> Result<Panel, Failed> {
    let invited = cx.act(move |db, cx| {
        let (server, row) = (address(cx)?, account(&db.conn, id)?);
        let password = invite::set_password(&db.conn, &row.username, None)?;
        registry().disconnect(&row.username);
        let invited = Invited::new(&db.conn, server, row.id, &row.username, Some(&password))?;
        Ok(Panel::of(row.id, Shown::Invite(Box::new(invited))))
    });
    invited.await
}
