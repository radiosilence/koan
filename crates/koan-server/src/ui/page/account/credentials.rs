//! What Subsonic apps sign in with in place of the account's password: API
//! keys and app passwords, which are listed, made and revoked alike.

use askamastar::{Action, view};
use koan_core::db::queries::app_passwords::app_password_name;
use koan_kit_web as kit;

use crate::ui::cx::{Cx, Failed};
use crate::ui::parts::day;

/// The most a credential's name may be.
const MAX_NAME: usize = 100;

/// One kind of credential, in the words of its section.
pub(super) struct Kind {
    pub(super) id: &'static str,
    pub(super) heading: &'static str,
    pub(super) about: &'static str,
    pub(super) what: &'static str,
    pub(super) create: &'static str,
    pub(super) label: &'static str,
    pub(super) placeholder: &'static str,
    pub(super) empty: &'static str,
    pub(super) question: &'static str,
    pub(super) make: fn() -> Action,
    pub(super) revoke: fn(i64) -> Action,
}

/// The account's credentials of one kind.
#[view("account/credentials.html")]
pub(in crate::ui) struct Credentials {
    pub(super) of: &'static Kind,
    pub(super) rows: Vec<Credential>,
    /// One just made, shown this once.
    pub(super) made: Option<String>,
}

pub(in crate::ui) struct Credential {
    pub(super) id: i64,
    pub(super) name: String,
    pub(super) created: i64,
    pub(super) used: Option<i64>,
}

impl Credentials {
    pub(super) fn made(self, secret: String) -> Self {
        Self {
            made: Some(secret),
            ..self
        }
    }

    fn name(&self) -> kit::Input<'static> {
        kit::Input::text("name")
            .placeholder(self.of.placeholder)
            .label(self.of.label)
            .attr("maxlength", MAX_NAME.to_string())
            .autocomplete("off")
            .required()
            .class("flex-1")
    }

    fn copy(&self, secret: &str) -> kit::CopyField<'static> {
        kit::CopyField::new(format!("New {}", self.of.what), secret.to_owned(), "Copy")
            .copied("Copied")
    }

    fn revoke(&self, c: &Credential) -> kit::Button<'static> {
        kit::Button::quiet("Revoke")
            .bad()
            .post((self.of.revoke)(c.id))
            .confirm(self.of.question, "Revoke")
    }
}

impl Credential {
    fn detail(&self) -> String {
        let created = day(self.created);
        match self.used {
            Some(used) => format!("Created {created} · last used {}", day(used)),
            None => format!("Created {created} · never used"),
        }
    }
}

/// The name posted for a credential, trimmed. Credentials belong to
/// accounts, so a server without sign-in makes none.
pub(super) fn named(cx: &Cx, name: &str, what: &str) -> Result<String, Failed> {
    if !cx.ui.auth_enabled {
        return Err(Failed::refused(
            "Keys and app passwords belong to accounts, and this server runs without sign-in.",
        ));
    }
    app_password_name(name).ok_or_else(|| {
        Failed::refused(format!(
            "Give the {what} a name of up to {MAX_NAME} characters."
        ))
    })
}
