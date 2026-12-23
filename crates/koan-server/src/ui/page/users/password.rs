//! The password an admin sets for somebody else's account.

use askama::Template;
use axum::extract::{Path, State};
use axum::response::Response;
use koan_core::db::queries::auth as users;
use koan_core::invite;
use koan_kit_web as kit;

use super::panel;
use crate::html::{Html, Render};
use crate::share::blocking;
use crate::ui::{Logged, UiState, flash_bad, open, paths};

/// The form asking for an account's new password. Its own route and its own
/// form, so a value typed for one account and never sent cannot reach
/// another's.
#[derive(Template)]
#[template(path = "users/password.html")]
struct PasswordForm<'a> {
    id: i64,
    name: &'a str,
}

impl PasswordForm<'_> {
    fn form(&self) -> kit::Form<'static> {
        kit::Form::post(paths::user_password(self.id))
    }

    fn field(&self) -> kit::Input<'static> {
        kit::Input::password("password")
            .placeholder(format!("New password for {}", self.name))
            .label(format!("New password for {}", self.name))
            .attr("minlength", "8")
            .autocomplete("new-password")
            .required()
            .class("flex-1")
    }

    fn generate(&self) -> kit::Button<'static> {
        kit::Button::quiet("Generate one and invite").post(paths::user_invite(self.id, true))
    }
}

pub(in crate::ui) async fn password_form(
    State(s): State<UiState>,
    Path(id): Path<i64>,
) -> Response {
    let row = blocking(move || users::get_user_by_id(&open(&s.pool)?.conn, id).logged()?).await;
    let Some(row) = row else {
        return flash_bad("No such account.");
    };
    let form = PasswordForm {
        id,
        name: &row.username,
    };
    askama_datastar::events([panel(form.html())])
}

#[derive(serde::Deserialize)]
pub(in crate::ui) struct NewPassword {
    password: String,
}

/// Set the password the form posts.
pub(in crate::ui) async fn set_password(
    State(s): State<UiState>,
    Path(id): Path<i64>,
    axum::Form(NewPassword { password }): axum::Form<NewPassword>,
) -> Response {
    let done = blocking(move || {
        let db = open(&s.pool)?;
        let row = users::get_user_by_id(&db.conn, id).logged()??;
        let done = invite::set_password(&db.conn, &row.username, Some(&password));
        if done.is_ok() {
            crate::clients::registry().disconnect(&row.username);
        }
        Some((row, done))
    })
    .await;
    match done {
        Some((row, Ok(_))) => askama_datastar::events([
            panel(Html::default()),
            kit::Flash::ok(format!(
                "{}'s password is changed, and their devices are signed out.",
                row.username
            ))
            .html()
            .patch()
            .into(),
        ]),
        Some((_, Err(e))) => flash_bad(&e.to_string()),
        None => flash_bad("No such account."),
    }
}
