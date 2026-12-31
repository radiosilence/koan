//! API keys: what a Subsonic client that supports them signs in with in place
//! of the account's password.

use askamastar::post;
use koan_core::db::connection::DbError;
use koan_core::db::queries::api_keys;
use rusqlite::Connection;

use crate::ui::cx::{Cx, Failed};
use crate::ui::routes::_signed_in::_shell::account::_credentials::Credential;
use crate::ui::routes::_signed_in::_shell::account::_credentials::Credentials;
use crate::ui::routes::_signed_in::_shell::account::_credentials::Kind;
use crate::ui::routes::_signed_in::_shell::account::_credentials::Listed;
use crate::ui::routes::_signed_in::_shell::account::_credentials::named;

const KIND: Kind = Kind {
    id: "keys",
    heading: "API keys",
    about: "A Subsonic client that supports API keys can sign in with one instead of your password. It acts as you, with your permissions, until you revoke it.",
    what: "key",
    create: "Create key",
    label: "Key name",
    placeholder: "Name, e.g. phone",
    empty: "No keys yet.",
    question: "Revoke this key? Clients using it will stop working.",
    make: || CreateKey::at(),
    revoke: |id| RevokeKey::at(id),
};

/// `user`'s keys.
pub fn section(conn: &Connection, user: i64) -> Result<Credentials, DbError> {
    Ok(Credentials::new(list(conn, user)?, None))
}

fn list(conn: &Connection, user: i64) -> Result<Listed, DbError> {
    let keys = api_keys::list_api_keys(conn, Some(user))?.into_iter();
    let rows = keys.map(|k| Credential {
        id: k.id,
        name: k.name,
        created: k.created_at,
        used: k.last_used_at,
    });
    Ok(Listed::new(&KIND, rows))
}

#[post("/account/keys")]
pub struct CreateKey {
    name: String,
}

pub async fn create(cx: Cx, CreateKey { name }: CreateKey) -> Result<Credentials, Failed> {
    let name = named(&cx, &name, KIND.what)?;
    let made = cx.act(move |db, cx| {
        let user = cx.user.user_id;
        let made = api_keys::create_api_key(&db.conn, user, &name)?;
        Ok(Credentials::new(list(&db.conn, user)?, Some(made)))
    });
    made.await
}

#[post("/account/keys/{id}/revoke")]
pub struct RevokeKey {
    id: i64,
}

pub async fn revoke(cx: Cx, RevokeKey { id }: RevokeKey) -> Result<Listed, Failed> {
    let left = cx.act(move |db, cx| {
        let user = cx.user.user_id;
        api_keys::revoke_api_key(&db.conn, id, Some(user))?;
        Ok(list(&db.conn, user)?.without(id))
    });
    left.await
}

#[cfg(test)]
mod tests {
    use crate::ui::fixture::*;

    #[tokio::test]
    async fn api_keys_are_shown_once_listed_and_revoked() {
        let f = setup(true);
        let r = send(
            &f.app,
            authed(&f.state, "/account").body(Body::empty()).unwrap(),
        )
        .await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(r.body.contains("No keys yet."), "{}", r.body);

        let r = send(&f.app, post_form(&f.state, "/account/keys", "name=phone")).await;
        let key = copied(r.body.as_str())
            .unwrap_or_else(|| panic!("no key in {}", r.body))
            .to_owned();
        let db = Database::open(f.state.pool.path()).unwrap();
        let user = queries::api_keys::authenticate_api_key(&db.conn, &key)
            .unwrap()
            .unwrap();
        assert_eq!(user.username, "alice");

        let r = send(
            &f.app,
            authed(&f.state, "/account").body(Body::empty()).unwrap(),
        )
        .await;
        assert!(
            r.body.contains("phone") && r.body.contains("last used"),
            "{}",
            r.body
        );
        assert!(!r.body.contains(&key));

        queries::api_keys::set_device_key(&db.conn, &key, "dev-phone", "PHONE").unwrap();
        queries::link::record_device(&db.conn, "dev-phone", "alice", "phone", "ios", 1).unwrap();
        // Another is made in its place, and it revoked before that is copied.
        let id = queries::api_keys::list_api_keys(&db.conn, Some(user.id)).unwrap()[0].id;
        let r = send(&f.app, post_form(&f.state, "/account/keys", "name=tablet")).await;
        assert!(copied(&r.body).is_some(), "{}", r.body);
        let r = send(
            &f.app,
            post_form(&f.state, &format!("/account/keys/{id}/revoke"), ""),
        )
        .await;
        assert!(r.body.contains("id=\"keys-list\""), "{}", r.body);
        assert!(
            r.body.contains("tablet") && !r.body.contains("phone"),
            "{}",
            r.body
        );
        // The form, and what was made with it, stay as they are.
        assert!(
            !r.body.contains("id=\"keys\"") && !r.body.contains("name=\"name\""),
            "{}",
            r.body
        );
        assert!(
            queries::api_keys::authenticate_api_key(&db.conn, &key)
                .unwrap()
                .is_none()
        );
        assert!(!queries::link::is_own(&db.conn, "alice", "dev-phone").unwrap());
    }
}
