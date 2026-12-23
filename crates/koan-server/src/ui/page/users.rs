//! Users, for admins: make an account, change its access or password, turn
//! off its two-step sign-in, delete it, and produce an invite for it: the
//! link and the email to send it in. The server sends nothing itself; the
//! admin sends the email from their own client. Every route here sits behind
//! the admin layer.

use askama::Template;
use axum::Extension;
use axum::extract::{Path, State};
use axum::response::Response;
use axum::response::sse::Event;
use koan_core::auth::Role;
use koan_core::db::queries::auth::{self as users, UserRow};
use koan_core::invite;
use koan_kit_web as kit;

use self::invites::{NO_ADDRESS, invite_panel, token_invite};
use super::{Body, Page, Refusal, Section};
use crate::auth::AuthUser;
use crate::html::{Html, Render};
use crate::share::blocking;
use crate::ui::{Logged, Sent, UiState, flash_bad, open, patch, paths};

pub(in crate::ui) mod invites;
pub(in crate::ui) mod password;

/// The access levels, as the UI names them.
const ROLES: [(Role, &str); 3] = [
    (Role::Readonly, "Listen only"),
    (Role::User, "Listen and edit"),
    (Role::Admin, "Admin"),
];

/// The list of accounts.
const LIST: &str = "users";
/// Where an invite or a password form opens, under the form making accounts.
const PANEL: &str = "user-panel";
/// The form making accounts.
const NEW: &str = "user-new";

pub(in crate::ui) struct Users;

/// Every account, and which have a second factor.
#[derive(Default)]
struct Listing {
    rows: Vec<UserRow>,
    two_step: std::collections::HashSet<i64>,
}

fn listing(s: &UiState) -> Option<Listing> {
    let db = open(&s.pool)?;
    Some(Listing {
        rows: users::list_users(&db.conn).logged()?,
        two_step: koan_auth::second_factor::enabled_users(&db.conn).logged()?,
    })
}

/// Every account, with its access, an invite, and for others a new password,
/// two-step sign-in turned off, or deletion.
#[derive(Template)]
#[template(path = "users/list.html")]
struct List<'a> {
    /// None when the accounts could not be read, which the list says.
    listing: Option<&'a Listing>,
    me: i64,
}

impl List<'_> {
    fn id(&self) -> &'static str {
        LIST
    }

    fn two_step(&self, u: &UserRow) -> bool {
        self.listing.is_some_and(|l| l.two_step.contains(&u.id))
    }

    fn role(&self, u: &UserRow) -> kit::Select<'static> {
        kit::Select::new("role")
            .options(ROLES.iter().map(|(r, label)| (r.as_str(), *label)))
            .selected(u.role.as_str())
            .label("Access")
            .compact()
            .data("url", paths::user_role(u.id))
            .datastar(
                "on:change",
                "@post(el.dataset.url, {payload: {role: el.value}})",
            )
    }

    fn invite(&self, u: &UserRow) -> kit::Button<'static> {
        kit::Button::standard("Invite").post(paths::user_invite(u.id, false))
    }

    fn password(&self, u: &UserRow) -> kit::Button<'static> {
        kit::Button::quiet("Password").post(paths::user_password_form(u.id))
    }

    fn two_step_off(&self, u: &UserRow) -> kit::Button<'static> {
        kit::Button::quiet("Two-step off")
            .post(paths::user_two_step_remove(u.id))
            .confirm(
                format!(
                    "Turn off two-step sign-in for {}? Their browsers are signed out, and their password alone signs them in.",
                    u.username
                ),
                "Turn it off",
            )
    }

    fn delete(&self, u: &UserRow) -> kit::Button<'static> {
        kit::Button::quiet("Delete")
            .bad()
            .post(paths::user_delete(u.id))
            .confirm(
                format!(
                    "Delete {}? Their devices stop working and their playlists and favourites go.",
                    u.username
                ),
                "Delete",
            )
    }
}

fn list(listing: Option<&Listing>, me: i64) -> Html {
    List { listing, me }.html()
}

/// The form making accounts: its own region, replaced once it is used so the
/// name typed into it goes.
#[derive(Template)]
#[template(path = "users/new.html")]
struct New;

impl New {
    fn id(&self) -> &'static str {
        NEW
    }

    fn form(&self) -> kit::Form<'static> {
        kit::Form::post(paths::users())
    }

    fn username(&self) -> kit::Input<'static> {
        kit::Input::text("username")
            .placeholder("Username")
            .label("Username")
            .attr("maxlength", "64")
            .attr("autocapitalize", "none")
            .attr("spellcheck", "false")
            .autocomplete("off")
            .required()
            .class("flex-1")
    }

    fn role(&self) -> kit::Select<'static> {
        kit::Select::new("role")
            .options(ROLES.iter().map(|(r, label)| (r.as_str(), *label)))
            .selected(Role::Readonly.as_str())
            .label("Access")
    }
}

/// Where an invite or a password form opens: empty, or one of them.
#[derive(Template)]
#[template(path = "users/panel.html")]
struct Panel {
    shown: Html,
}

impl Panel {
    fn id(&self) -> &'static str {
        PANEL
    }
}

fn panel(shown: Html) -> Event {
    patch(&Panel { shown }.html())
}

/// The page. `list` is the rendered account list, absent when the server
/// runs without sign-in.
#[derive(Template)]
#[template(path = "users/page.html")]
struct UsersPage {
    list: Option<Html>,
}

impl UsersPage {
    fn new_user(&self) -> Html {
        New.html()
    }

    fn panel(&self) -> Html {
        Panel {
            shown: Html::default(),
        }
        .html()
    }
}

impl Page for Users {
    const SECTION: Section = Section::Account;
    type Args = ();

    async fn body(s: &UiState, user: &AuthUser, (): ()) -> Result<Body, Refusal> {
        let list = if s.auth_enabled {
            let st = s.clone();
            let rows = blocking(move || listing(&st))
                .await
                .ok_or(Refusal::Unavailable)?;
            Some(self::list(Some(&rows), user.user_id))
        } else {
            None
        };
        Ok(Body::of("Users", &UsersPage { list }))
    }
}

#[derive(serde::Deserialize)]
pub(in crate::ui) struct NewUser {
    username: String,
    role: String,
}

pub(in crate::ui) async fn create(
    State(s): State<UiState>,
    Extension(user): Extension<AuthUser>,
    axum::Form(f): axum::Form<NewUser>,
) -> Response {
    if !s.auth_enabled {
        return flash_bad("This server runs without sign-in, so it has no accounts.");
    }
    let Ok(role) = f.role.parse::<Role>() else {
        return flash_bad("Unknown access level.");
    };
    let Some(server) = s.server_url.clone() else {
        return flash_bad(NO_ADDRESS);
    };
    let username = f.username.trim().to_owned();
    let me = user.user_id;
    // The account made and its invite are the answer whatever reading the
    // list back does: the invite holds the only copy of the password.
    let made = blocking(move || {
        let db = open(&s.pool)?;
        let made = invite::create_account(&db.conn, &username, role)
            .and_then(|made| token_invite(&s, &server, made.id, &username, Some(&made.password)));
        drop(db);
        Some((made, listing(&s)))
    })
    .await;
    let Some((made, rows)) = made else {
        return flash_bad("The account could not be made.");
    };
    match made {
        Ok(i) => askama_datastar::events([
            panel(invite_panel(&i)),
            patch(&list(rows.as_ref(), me)),
            New.html()
                .patch()
                .mode(askama_datastar::ElementPatchMode::Replace)
                .into(),
        ]),
        Err(e) => flash_bad(&e.to_string()),
    }
}

/// What acting on one account came to: the library unreadable, no such
/// account, or what the action did. Told apart, so a failure after the
/// change is never reported as the account not being there.
enum Account<T> {
    Unavailable,
    Missing,
    Done(T),
}

impl<T> Account<T> {
    /// The flash for an account that could not be acted on.
    fn refused(self) -> Response {
        match self {
            Account::Missing => flash_bad("No such account."),
            _ => flash_bad("The library is unavailable."),
        }
    }
}

/// `act` on account `id`. Blocking.
fn on_account<T>(
    s: &UiState,
    id: i64,
    act: impl FnOnce(&rusqlite::Connection, &UserRow) -> T,
) -> Account<T> {
    let Some(db) = open(&s.pool) else {
        return Account::Unavailable;
    };
    match users::get_user_by_id(&db.conn, id).logged() {
        None => Account::Unavailable,
        Some(None) => Account::Missing,
        Some(Some(row)) => Account::Done(act(&db.conn, &row)),
    }
}

#[derive(serde::Deserialize)]
pub(in crate::ui) struct NewRole {
    role: String,
}

pub(in crate::ui) async fn set_role(
    State(s): State<UiState>,
    Extension(user): Extension<AuthUser>,
    Path(id): Path<i64>,
    Sent(NewRole { role }): Sent<NewRole>,
) -> Response {
    let Ok(role) = role.parse::<Role>() else {
        return flash_bad("Unknown access level.");
    };
    let me = user.user_id;
    let done = blocking(move || {
        let done = on_account(&s, id, |conn, row| {
            invite::set_role(conn, &row.username, role)
        });
        Some((done, listing(&s)))
    })
    .await
    .unwrap_or((Account::Unavailable, None));
    match done {
        (Account::Done(Ok(())), rows) => askama_datastar::events([patch(&list(rows.as_ref(), me))]),
        // The list drawn again too, so the select goes back to what is stored.
        (Account::Done(Err(e)), rows) => askama_datastar::events([
            patch(&list(rows.as_ref(), me)),
            kit::Flash::bad(e.to_string()).html().patch().into(),
        ]),
        (missing, _) => missing.refused(),
    }
}

pub(in crate::ui) async fn delete(
    State(s): State<UiState>,
    Extension(user): Extension<AuthUser>,
    Path(id): Path<i64>,
) -> Response {
    if id == user.user_id {
        return flash_bad("You cannot delete your own account here.");
    }
    let me = user.user_id;
    let done = blocking(move || {
        let done = on_account(&s, id, |conn, row| {
            let done = invite::delete_account(conn, &row.username);
            if done.is_ok() {
                crate::clients::registry().disconnect(&row.username);
            }
            done
        });
        Some((done, listing(&s)))
    })
    .await
    .unwrap_or((Account::Unavailable, None));
    match done {
        (Account::Done(Ok(())), rows) => askama_datastar::events([
            patch(&list(rows.as_ref(), me)),
            panel(Html::default()),
            kit::Confirm::close().into(),
        ]),
        (Account::Done(Err(e)), _) => flash_bad(&e.to_string()),
        (missing, _) => missing.refused(),
    }
}

/// Turn an account's two-step sign-in off, for someone who lost their app and
/// keys: their factors and recovery codes go, and so do their browsers'
/// sessions. Their apps, signed in with keys, stay signed in.
pub(in crate::ui) async fn remove_second_factor(
    State(s): State<UiState>,
    Extension(user): Extension<AuthUser>,
    Path(id): Path<i64>,
) -> Response {
    let me = user.user_id;
    let done = blocking(move || {
        let done = on_account(&s, id, |conn, row| {
            koan_auth::second_factor::turn_off(conn, row.id)
                .logged()
                .map(|_| row.username.clone())
        });
        Some((done, listing(&s)))
    })
    .await
    .unwrap_or((Account::Unavailable, None));
    match done {
        (Account::Done(None), _) => flash_bad("Two-step sign-in could not be turned off."),
        (Account::Done(Some(username)), rows) => askama_datastar::events([
            patch(&list(rows.as_ref(), me)),
            kit::Confirm::close().into(),
            kit::Flash::ok(format!(
                "{username} signs in with a password alone again, and their browsers are signed out."
            ))
            .html()
            .patch()
            .into(),
        ]),
        (missing, _) => missing.refused(),
    }
}

#[cfg(test)]
mod tests;
