//! An invite: the link, as text and a QR code, and the email to send it in.

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::response::Response;
use koan_core::db::queries::auth as users;
use koan_core::invite::{self, AccountError, Invite};
use koan_kit_web as kit;

use super::panel;
use crate::html::{Html, Render};
use crate::share::blocking;
use crate::ui::{Logged, UiState, flash_bad, open};

pub(super) const NO_ADDRESS: &str = "The server's address is unknown: set server.url.";

/// An invite: the link, as text and a QR code, and the email to send it in.
#[derive(Template)]
#[template(path = "users/invite.html")]
struct InvitePanel<'a> {
    invite: &'a Invite,
    link: String,
    qr: Option<kit::Qr<'static>>,
    /// The email as rich text, for the clipboard.
    email: Html,
}

impl InvitePanel<'_> {
    fn copy(&self) -> kit::CopyField<'static> {
        kit::CopyField::new("Invite link", self.link.clone(), "Copy link").copied("Copied")
    }
}

/// The invite email, with the link as a button, for pasting into a mail
/// client as rich text. A template, so every value in it is escaped as a
/// page's is.
#[derive(Template)]
#[template(path = "users/email.html")]
struct Email<'a> {
    invite: &'a Invite,
    link: &'a str,
}

impl Email<'_> {
    fn app_store(&self) -> &'static str {
        invite::APP_STORE
    }

    fn mac(&self) -> &'static str {
        invite::MAC_DOWNLOAD
    }
}

pub(super) fn invite_panel(invite: &Invite) -> Html {
    let link = invite.link();
    InvitePanel {
        invite,
        qr: kit::Qr::new(invite.qr_link()).map(|q| q.label("Invite link as a QR code")),
        email: Email {
            invite,
            link: &link,
        }
        .html(),
        link,
    }
    .html()
}

/// An invite carrying tokens signed with this server's key: the link's, and
/// the QR code's, which is short-lived.
pub(super) fn token_invite(
    s: &UiState,
    server: &str,
    id: i64,
    username: &str,
    password: Option<&str>,
) -> Result<Invite, AccountError> {
    let keys = crate::auth::signing_keys().map_err(|e| AccountError::Other(Box::new(e)))?;
    let db = open(&s.pool).ok_or_else(|| AccountError::Other("no database".into()))?;
    let token = invite::mint_token(&db.conn, &keys.0, id, invite::TOKEN_TTL_SECS)?;
    let qr_token = invite::mint_token(&db.conn, &keys.0, id, invite::QR_TOKEN_TTL_SECS)?;
    Ok(Invite::with_token(server, username, &token, password).with_qr_token(Some(&qr_token)))
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
pub(in crate::ui) struct InviteQuery {
    reset: bool,
}

pub(in crate::ui) async fn invite(
    State(s): State<UiState>,
    Path(id): Path<i64>,
    Query(q): Query<InviteQuery>,
) -> Response {
    let Some(server) = s.server_url.clone() else {
        return flash_bad(NO_ADDRESS);
    };
    let made = blocking(move || {
        let db = open(&s.pool)?;
        let row = users::get_user_by_id(&db.conn, id).logged()??;
        let password = if q.reset {
            match invite::set_password(&db.conn, &row.username, None) {
                Ok(p) => {
                    crate::clients::registry().disconnect(&row.username);
                    Some(p)
                }
                Err(e) => return Some(Err(e)),
            }
        } else {
            None
        };
        drop(db);
        Some(token_invite(
            &s,
            &server,
            row.id,
            &row.username,
            password.as_deref(),
        ))
    })
    .await;
    match made {
        Some(Ok(i)) => askama_datastar::events([panel(invite_panel(&i))]),
        Some(Err(e)) => flash_bad(&e.to_string()),
        None => flash_bad("No such account."),
    }
}
