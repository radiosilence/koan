//! Users, for admins: make an account, change its access or password, turn
//! off its two-step sign-in, delete it, and produce an invite for it. Every
//! route here sits behind the admin layer.

use std::collections::HashSet;

use askamastar::{Page, get, post, view};
use axum::http::StatusCode;
use axum::response::Result;
use koan_core::auth::Role;
use koan_core::db::connection::DbError;
use koan_core::db::queries::auth::{self as accounts, UserRow};
use koan_core::invite::{self, AccountError};
use koan_kit_web as kit;
use rusqlite::Connection;

use crate::clients::registry;
use crate::ui::Logged;
use crate::ui::cx::{Cx, Failed};
use crate::ui::frame::Frame;
use crate::ui::frame::Section;
use crate::ui::routes::_signed_in::_shell::_admin::users::_invites::Invited;
use crate::ui::routes::_signed_in::_shell::_admin::users::_invites::Reissue;
use crate::ui::routes::_signed_in::_shell::_admin::users::_password::AskPassword;
use crate::ui::routes::_signed_in::_shell::_admin::users::_password::PasswordForm;

/// The access levels, as the UI names them.
const ROLES: [(Role, &str); 3] = [
    (Role::Readonly, "Listen only"),
    (Role::User, "Listen and edit"),
    (Role::Admin, "Admin"),
];

fn role(selected: Role) -> kit::Select<'static> {
    kit::Select::new(SetRole::ROLE)
        .options(ROLES.iter().map(|(r, label)| (r.as_str(), *label)))
        .selected(selected.as_str())
        .label("Access")
}

#[get("/users")]
pub struct Users;

#[view("_signed-in/_shell/_admin/users/page.html")]
pub struct UsersPage {
    frame: Frame,
    /// Absent on a server without sign-in, which has no accounts.
    list: Option<List>,
}

/// Every account, with its access, an invite, and for others a new password,
/// two-step sign-in turned off, or deletion.
#[view("_signed-in/_shell/_admin/users/-list.html")]
pub struct List {
    /// None where the accounts could not be read, which the list says.
    rows: Option<Vec<Listed>>,
}

struct Listed {
    id: i64,
    username: String,
    role: Role,
    is_me: bool,
    has_two_step: bool,
}

impl List {
    fn read(conn: &Connection, cx: &Cx) -> Result<Self, DbError> {
        let two_step: HashSet<i64> = koan_auth::second_factor::enabled_users(conn)?;
        let rows = accounts::list_users(conn)?.into_iter().map(|u| Listed {
            is_me: u.id == cx.user.user_id,
            has_two_step: two_step.contains(&u.id),
            id: u.id,
            username: u.username,
            role: u.role,
        });
        Ok(Self {
            rows: Some(rows.collect()),
        })
    }

    /// Beside what an action did, which is told even where the accounts cannot
    /// be read back.
    fn after(conn: &Connection, cx: &Cx) -> Self {
        Self::read(conn, cx).logged().unwrap_or(Self { rows: None })
    }
}

/// What was done to an account, and the list with it. An invite that is open
/// stays, since it may hold the only copy of a password.
#[view("_signed-in/_shell/_admin/users/-changed.html")]
pub struct Changed {
    said: String,
    /// The account that is no more, whose own invite goes with it.
    gone: Option<i64>,
    list: List,
}

impl Changed {
    fn said(&self) -> kit::Flash<'static> {
        kit::Flash::ok(self.said.clone())
    }
}

impl Listed {
    /// Chosen is sent. What cannot be done goes back to what is stored.
    fn role(&self) -> kit::Select<'static> {
        role(self.role)
            .compact()
            .datastar("on:change", "el.form.requestSubmit()")
            .datastar(
                "on:datastar-fetch",
                "evt.detail.el === el.form && evt.detail.type == 'error' && el.form.reset()",
            )
    }

    fn two_step_off(&self) -> kit::Button<'static> {
        let question = format!(
            "Turn off two-step sign-in for {}? Their browsers are signed out, and their password alone signs them in.",
            self.username
        );
        kit::Button::quiet("Two-step off")
            .post(TurnOffTwoStep::at(self.id))
            .confirm(question, "Turn it off")
    }

    fn delete(&self) -> kit::Button<'static> {
        let question = format!(
            "Delete {}? Their devices stop working and their playlists and favourites go.",
            self.username
        );
        kit::Button::quiet("Delete")
            .bad()
            .post(Delete::at(self.id))
            .confirm(question, "Delete")
    }
}

impl Page for Users {
    type Cx = Cx;
    type View = UsersPage;

    async fn load(&self, cx: &Cx) -> Result<UsersPage> {
        let list = if cx.ui.auth_enabled {
            Some(cx.read(Section::Account, List::read).await?)
        } else {
            None
        };
        Ok(UsersPage {
            frame: Frame::of(cx, Section::Account, "Users"),
            list,
        })
    }
}

/// The form making accounts.
#[view("_signed-in/_shell/_admin/users/-new.html")]
pub struct NewUser {
    /// The account it made last.
    made: Option<i64>,
}

impl NewUser {
    fn after(&self) -> String {
        self.made.map_or_else(String::new, |id| id.to_string())
    }

    fn username(&self) -> kit::Input<'static> {
        kit::Input::text(Create::USERNAME)
            .placeholder("Username")
            .label("Username")
            .attr("maxlength", "64")
            .attr("autocapitalize", "none")
            .attr("spellcheck", "false")
            .autocomplete("off")
            .required()
            .class("flex-1")
    }
}

/// Where an invite or a password form opens, under the form making accounts.
#[view("_signed-in/_shell/_admin/users/-panel.html")]
pub struct Panel {
    /// What is open, and for which account.
    open: Option<(i64, Shown)>,
}

pub enum Shown {
    Invite(Box<Invited>),
    Password(PasswordForm),
}

impl Panel {
    pub fn of(id: i64, shown: Shown) -> Self {
        Self {
            open: Some((id, shown)),
        }
    }
}

#[post("/users")]
pub struct Create {
    username: String,
    role: Role,
}

/// An account just made: its invite, the list with it, and the form as it
/// was before anything was typed into it.
#[view("_signed-in/_shell/_admin/users/-made.html")]
pub struct Made {
    new: NewUser,
    panel: Panel,
    list: List,
}

/// The invite is the answer whatever reading the list back does, since it
/// holds the only copy of the password.
pub async fn create(cx: Cx, Create { username, role }: Create) -> Result<Made, Failed> {
    if !cx.ui.auth_enabled {
        let words = "This server runs without sign-in, so it has no accounts.";
        return Err(Failed::refused(words));
    }
    let made = cx.act(move |db, cx| {
        let (server, username) = (
            crate::ui::routes::_signed_in::_shell::_admin::users::_invites::address(cx)?,
            username.trim(),
        );
        let made = invite::create_account(&db.conn, username, role)?;
        let password = Some(made.password.as_str());
        let invited = Invited::new(&db.conn, server, made.id, username, password)?;
        Ok(Made {
            new: NewUser {
                made: Some(made.id),
            },
            panel: Panel::of(made.id, Shown::Invite(Box::new(invited))),
            list: List::after(&db.conn, cx),
        })
    });
    made.await
}

/// Account `id`, which may have gone since the page was drawn.
pub fn account(conn: &Connection, id: i64) -> Result<UserRow, Failed> {
    let found = accounts::get_user_by_id(conn, id)?;
    found.ok_or(Failed(StatusCode::NOT_FOUND, "No such account.".into()))
}

#[post("/users/{id}/role")]
pub struct SetRole {
    id: i64,
    role: Role,
}

/// Answered with the list alone, which leaves an invite that is open where it
/// is.
pub async fn set_role(cx: Cx, SetRole { id, role }: SetRole) -> Result<List, Failed> {
    let set = cx.act(move |db, cx| {
        let row = account(&db.conn, id)?;
        invite::set_role(&db.conn, &row.username, role)?;
        Ok(List::read(&db.conn, cx)?)
    });
    set.await
}

#[post("/users/{id}/delete")]
pub struct Delete {
    id: i64,
}

pub async fn delete(cx: Cx, Delete { id }: Delete) -> Result<Changed, Failed> {
    if id == cx.user.user_id {
        let words = "You cannot delete your own account here.";
        return Err(Failed::refused(words));
    }
    let deleted = cx.act(move |db, cx| {
        let UserRow { username, .. } = account(&db.conn, id)?;
        invite::delete_account(&db.conn, &username)?;
        registry().disconnect(&username);
        Ok(Changed {
            said: format!("{username} is deleted."),
            gone: Some(id),
            list: List::after(&db.conn, cx),
        })
    });
    deleted.await
}

/// Turns an account's two-step sign-in off, for someone who lost their app
/// and keys: their factors and recovery codes go, and so do their browsers'
/// sessions. Their apps, signed in with keys, stay signed in.
#[post("/users/{id}/two-step/remove")]
pub struct TurnOffTwoStep {
    id: i64,
}

pub async fn turn_off_two_step(
    cx: Cx,
    TurnOffTwoStep { id }: TurnOffTwoStep,
) -> Result<Changed, Failed> {
    let turned_off = cx.act(move |db, cx| {
        let UserRow { id, username, .. } = account(&db.conn, id)?;
        koan_auth::second_factor::turn_off(&db.conn, id)?;
        Ok(Changed {
            said: format!(
                "{username} signs in with a password alone again, and their browsers are signed out."
            ),
            gone: None,
            list: List::after(&db.conn, cx),
        })
    });
    turned_off.await
}

impl From<AccountError> for Failed {
    fn from(e: AccountError) -> Self {
        Self::refused(e.to_string())
    }
}
