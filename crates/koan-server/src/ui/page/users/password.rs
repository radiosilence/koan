//! The password an admin sets for somebody else's account.

use askamastar::{Back, Said, post, said, view};
use koan_core::invite;
use koan_kit_web as kit;

use super::invites::Reset;
use super::{Panel, Shown, account};
use crate::clients::registry;
use crate::ui::cx::{Cx, Failed};

/// The form asking for an account's new password. Its own route and its own
/// form, so a value typed for one account and never sent cannot reach
/// another's.
#[view("users/password.html")]
pub(in crate::ui) struct PasswordForm {
    id: i64,
    name: String,
}

impl PasswordForm {
    fn field(&self) -> kit::Input<'static> {
        kit::Input::password(SetPassword::PASSWORD)
            .placeholder(format!("New password for {}", self.name))
            .label(format!("New password for {}", self.name))
            .attr("minlength", "8")
            .autocomplete("new-password")
            .required()
            .class("flex-1")
    }
}

#[post("/users/{id}/password/form")]
pub(in crate::ui) struct AskPassword {
    id: i64,
}

pub(in crate::ui) async fn ask(cx: Cx, AskPassword { id }: AskPassword) -> Result<Panel, Failed> {
    let row = cx.act(move |db, _| account(&db.conn, id)).await?;
    let name = row.username;
    Ok(Panel::of(id, Shown::Password(PasswordForm { id, name })))
}

#[post("/users/{id}/password")]
pub(in crate::ui) struct SetPassword {
    id: i64,
    password: String,
}

pub(in crate::ui) async fn set(
    cx: Cx,
    back: Back,
    SetPassword { id, password }: SetPassword,
) -> Result<(Said, Back), Failed> {
    let set = cx.act(move |db, _| {
        let row = account(&db.conn, id)?;
        invite::set_password(&db.conn, &row.username, Some(&password))?;
        registry().disconnect(&row.username);
        Ok(row.username)
    });
    let words = format!(
        "{}'s password is changed, and their devices are signed out.",
        set.await?
    );
    Ok((said(words), back))
}
