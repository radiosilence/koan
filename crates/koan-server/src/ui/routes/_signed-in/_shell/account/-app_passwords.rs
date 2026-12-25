//! App passwords: what a Subsonic app that only signs in with a username and
//! password is given in place of the account's own.

use askamastar::post;
use koan_core::db::connection::DbError;
use koan_core::db::queries::app_passwords::{self, CreateAppPasswordError};
use rusqlite::Connection;

use crate::ui::cx::{Cx, Failed};
use crate::ui::routes::_signed_in::_shell::account::_credentials::Credential;
use crate::ui::routes::_signed_in::_shell::account::_credentials::Credentials;
use crate::ui::routes::_signed_in::_shell::account::_credentials::Kind;
use crate::ui::routes::_signed_in::_shell::account::_credentials::Listed;
use crate::ui::routes::_signed_in::_shell::account::_credentials::named;

const KIND: Kind = Kind {
    id: "app-passwords",
    heading: "App passwords",
    about: "For a Subsonic app that only signs in with a username and password: give it your username and an app password in place of yours. Make one per app. kōan keeps it encrypted, never shows it again, and it stops working when you revoke it or change your password.",
    what: "app password",
    create: "Create app password",
    label: "App password name",
    placeholder: "Name, e.g. Arpeggi",
    empty: "No app passwords yet.",
    question: "Revoke this app password? The app using it will stop working.",
    make: || CreateAppPassword::at(),
    revoke: |id| RevokeAppPassword::at(id),
};

/// `user`'s app passwords.
pub fn section(conn: &Connection, user: i64) -> Result<Credentials, DbError> {
    Ok(Credentials::new(list(conn, user)?, None))
}

fn list(conn: &Connection, user: i64) -> Result<Listed, DbError> {
    let passwords = app_passwords::list_app_passwords(conn, user)?.into_iter();
    let rows = passwords.map(|p| Credential {
        id: p.id,
        name: p.name,
        created: p.created_at,
        used: p.last_used_at,
    });
    Ok(Listed::new(&KIND, rows))
}

#[post("/account/app-passwords")]
pub struct CreateAppPassword {
    name: String,
}

pub async fn create(
    cx: Cx,
    CreateAppPassword { name }: CreateAppPassword,
) -> Result<Credentials, Failed> {
    let name = named(&cx, &name, KIND.what)?;
    let made = cx.act(move |db, cx| {
        let user = cx.user.user_id;
        let key = koan_core::auth::app_password_key(&cx.ui.auth.private_pem);
        let made = app_passwords::create_app_password(&db.conn, &key, user, &name)?;
        Ok(Credentials::new(list(&db.conn, user)?, Some(made)))
    });
    made.await
}

#[post("/account/app-passwords/{id}/revoke")]
pub struct RevokeAppPassword {
    id: i64,
}

pub async fn revoke(cx: Cx, RevokeAppPassword { id }: RevokeAppPassword) -> Result<Listed, Failed> {
    let left = cx.act(move |db, cx| {
        let user = cx.user.user_id;
        app_passwords::revoke_app_password(&db.conn, id, user)?;
        Ok(list(&db.conn, user)?.without(id))
    });
    left.await
}

impl From<CreateAppPasswordError> for Failed {
    fn from(e: CreateAppPasswordError) -> Self {
        match e {
            CreateAppPasswordError::TooMany => Self::refused(e.to_string()),
            e => Self::broken(&e),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::ui::fixture::*;

    #[tokio::test]
    async fn app_passwords_are_shown_once_sealed_and_revoked() {
        let f = setup(true);
        let r = send(
            &f.app,
            authed(&f.state, "/account").body(Body::empty()).unwrap(),
        )
        .await;
        assert!(r.body.contains("No app passwords yet."), "{}", r.body);

        let r = send(
            &f.app,
            post_form(&f.state, "/account/app-passwords", "name=Arpeggi"),
        )
        .await;
        let password = copied(r.body.as_str())
            .unwrap_or_else(|| panic!("no app password in {}", r.body))
            .to_owned();

        // Sealed in the database, never kept or listed as itself.
        let db = Database::open(f.state.pool.path()).unwrap();
        let stored: Vec<u8> = db
            .conn
            .query_row("SELECT sealed FROM app_passwords", [], |row| row.get(0))
            .unwrap();
        assert!(
            !stored
                .windows(password.len())
                .any(|w| w == password.as_bytes())
        );
        let r = send(
            &f.app,
            authed(&f.state, "/account").body(Body::empty()).unwrap(),
        )
        .await;
        assert!(r.body.contains("Arpeggi") && !r.body.contains(&password));

        let key = koan_core::auth::app_password_key(&f.state.private_pem);
        let signed_in = |db: &Database| {
            matches!(
                queries::app_passwords::authenticate_app_password(&db.conn, &key, "alice", |p| {
                    p == password
                })
                .unwrap(),
                queries::app_passwords::AppPasswordAuth::Matched(_)
            )
        };
        assert!(signed_in(&db));

        let user = queries::auth::get_user_by_username(&db.conn, "alice")
            .unwrap()
            .unwrap();
        let id = queries::app_passwords::list_app_passwords(&db.conn, user.id).unwrap()[0].id;
        let r = send(
            &f.app,
            post_form(&f.state, &format!("/account/app-passwords/{id}/revoke"), ""),
        )
        .await;
        assert!(r.body.contains("No app passwords yet."), "{}", r.body);
        assert!(!signed_in(&db));
    }
}
