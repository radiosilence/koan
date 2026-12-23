//! API keys: what a Subsonic client that supports them signs in with in place
//! of the account's password.

use askamastar::post;
use koan_core::db::connection::DbError;
use koan_core::db::queries::api_keys;
use rusqlite::Connection;

use super::credentials::{Credential, Credentials, Kind, named};
use crate::ui::cx::{Cx, Failed};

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
pub(super) fn section(conn: &Connection, user: i64) -> Result<Credentials, DbError> {
    let keys = api_keys::list_api_keys(conn, Some(user))?.into_iter();
    Ok(Credentials {
        of: &KIND,
        rows: keys
            .map(|k| Credential {
                id: k.id,
                name: k.name,
                created: k.created_at,
                used: k.last_used_at,
            })
            .collect(),
        made: None,
    })
}

#[post("/account/keys")]
pub(in crate::ui) struct CreateKey {
    name: String,
}

pub(in crate::ui) async fn create(
    cx: Cx,
    CreateKey { name }: CreateKey,
) -> Result<Credentials, Failed> {
    let name = named(&cx, &name, KIND.what)?;
    let made = cx.act(move |db, cx| {
        let user = cx.user.user_id;
        let (_, key) = api_keys::create_api_key(&db.conn, user, &name)?;
        Ok(section(&db.conn, user)?.made(key))
    });
    made.await
}

#[post("/account/keys/{id}/revoke")]
pub(in crate::ui) struct RevokeKey {
    id: i64,
}

pub(in crate::ui) async fn revoke(
    cx: Cx,
    RevokeKey { id }: RevokeKey,
) -> Result<Credentials, Failed> {
    let left = cx.act(move |db, cx| {
        let user = cx.user.user_id;
        api_keys::revoke_api_key(&db.conn, id, Some(user))?;
        Ok(section(&db.conn, user)?)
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

        let id = queries::api_keys::list_api_keys(&db.conn, Some(user.id)).unwrap()[0].id;
        let r = send(
            &f.app,
            post_form(&f.state, &format!("/account/keys/{id}/revoke"), ""),
        )
        .await;
        assert!(r.body.contains("No keys yet."), "{}", r.body);
        assert!(
            queries::api_keys::authenticate_api_key(&db.conn, &key)
                .unwrap()
                .is_none()
        );
    }
}
