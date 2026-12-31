//! API keys (OpenSubsonic `apiKeyAuthentication`), from `koan-auth`, and the
//! device a key signed in, which kōan's link binds it to.

use rusqlite::{Connection, OptionalExtension, params};

pub use koan_auth::api_keys::{
    ApiKeyRow, authenticate_api_key, create_api_key, id_of, list_api_keys, replace_api_key,
    revoke_api_key, revoke_api_key_value, revoke_user_api_keys,
};

use crate::auth;

/// A device's public key, as the account's devices are sent it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceKey {
    pub device: String,
    /// The device's public key as it registered it, which may be one no
    /// longer accepted: see `remote::link::valid_device_key`.
    pub key: String,
    /// The account it belongs to, for a device shared with `username`;
    /// `None` for its own.
    pub owner: Option<String>,
}

/// Record that the API key `raw_key` signed in `device`, which proves itself
/// with `public_key`. Whether it was kept.
///
/// A key row is bound to the first device it records, so a thief holding one
/// device's key cannot link as another device's id and have its own public
/// key published in that device's place. A key not yet bound to a device is
/// one just made by signing in, and it takes the device over: the account's
/// other keys for that device are revoked, since signing in again by any
/// route (password, invite, pairing) leaves the device holding only the new
/// one. A new keypair on the same key replaces the old public key.
///
/// A public key another account's device has registered is refused, and
/// nothing changes: the key is no secret, and registered a second time it
/// would name one device as two accounts'. The device itself, moved to this
/// account with the key it had, finds its key missing from the list it is sent
/// and makes another (`remote::proof::renew`). That is all it is told.
pub fn set_device_key(
    conn: &Connection,
    raw_key: &str,
    device: &str,
    public_key: &str,
) -> rusqlite::Result<bool> {
    // One at a time, reads included: two accounts registering the same key at
    // once would each find it free.
    let retired = super::atomically(conn, || {
        let Some((id, user_id, bound)) = conn
            .query_row(
                "SELECT id, user_id, device FROM api_keys WHERE key_hash = ?1",
                [auth::sha256_hex(raw_key)],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .optional()?
        else {
            return Ok(None);
        };
        if bound.as_deref().is_some_and(|b| b != device) {
            return Ok(None);
        }
        let taken: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM api_keys WHERE device_key = ?1 AND user_id != ?2)",
            params![public_key, user_id],
            |r| r.get(0),
        )?;
        if taken {
            log::warn!("link: {device} sent a device key registered to another account");
            return Ok(None);
        }
        let retired = conn.execute(
            "DELETE FROM api_keys WHERE user_id = ?1 AND device = ?2 AND id != ?3",
            params![user_id, device, id],
        )?;
        conn.execute(
            "UPDATE api_keys SET device = ?1, device_key = ?2 WHERE id = ?3",
            params![device, public_key, id],
        )?;
        Ok::<_, rusqlite::Error>(Some((user_id, retired)))
    })?;
    let Some((user_id, retired)) = retired else {
        return Ok(false);
    };
    if retired > 0 {
        auth::account_changed(user_id);
    }
    Ok(true)
}

/// The public keys `username`'s devices prove themselves with, and those of
/// the devices other accounts share with `username`: the newest key each
/// device registered under a key still standing. A share of a device under an
/// id `username` has a device of its own under is left out: see
/// `queries::link::is_own`.
pub fn device_keys(conn: &Connection, username: &str) -> rusqlite::Result<Vec<DeviceKey>> {
    let mut stmt = conn.prepare_cached(
        "SELECT k.device, k.device_key, u.username
           FROM api_keys k JOIN users u ON u.id = k.user_id
          WHERE k.device IS NOT NULL AND k.device_key IS NOT NULL
            AND (u.username = ?1
                 OR (EXISTS (SELECT 1 FROM link_grants g
                              WHERE g.grantee = ?1 AND g.owner = u.username
                                AND g.device = k.device)
                     AND NOT EXISTS (SELECT 1 FROM link_devices d
                                      WHERE d.device = k.device AND d.username = ?1)
                     AND NOT EXISTS (SELECT 1 FROM api_keys o JOIN users ou ON ou.id = o.user_id
                                      WHERE o.device = k.device AND ou.username = ?1)))
          ORDER BY k.created_at, k.id",
    )?;
    let rows = stmt.query_map([username], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    // Oldest first, so a later key for the same device replaces it.
    let mut keys: Vec<DeviceKey> = Vec::new();
    for row in rows {
        let (device, key, owner) = row?;
        let owner = (owner != username).then_some(owner);
        keys.retain(|k| !(k.device == device && k.owner == owner));
        keys.push(DeviceKey { device, key, owner });
    }
    Ok(keys)
}

#[cfg(test)]
mod device_key_tests {
    use super::*;

    fn db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::schema::create_tables(&conn).unwrap();
        for name in ["jo", "kim"] {
            crate::db::queries::auth::create_user(&conn, name, "pw", auth::Role::User).unwrap();
        }
        conn
    }

    fn user(conn: &Connection, name: &str) -> i64 {
        crate::db::queries::auth::get_user_by_username(conn, name)
            .unwrap()
            .unwrap()
            .id
    }

    #[test]
    fn a_key_records_its_device_and_is_published_until_revoked() {
        let conn = db();
        let jo = user(&conn, "jo");
        let (_, phone) = create_api_key(&conn, jo, "phone").unwrap();
        let (mac_id, mac) = create_api_key(&conn, jo, "mac").unwrap();
        assert!(set_device_key(&conn, &phone, "dev-phone", "PHONE1").unwrap());
        assert!(set_device_key(&conn, &mac, "dev-mac", "MAC").unwrap());
        assert!(!set_device_key(&conn, "not a key", "dev-x", "X").unwrap());
        // Signing in again on the phone: its key replaced, a new keypair.
        let (_, phone2) = replace_api_key(&conn, jo, "phone").unwrap();
        assert!(set_device_key(&conn, &phone2, "dev-phone", "PHONE2").unwrap());

        let keys = device_keys(&conn, "jo").unwrap();
        let of = |d: &str| keys.iter().find(|k| k.device == d).map(|k| k.key.as_str());
        assert_eq!(of("dev-phone"), Some("PHONE2"));
        assert_eq!(of("dev-mac"), Some("MAC"));
        assert!(keys.iter().all(|k| k.owner.is_none()));
        assert!(device_keys(&conn, "kim").unwrap().is_empty());

        revoke_api_key(&conn, mac_id, None).unwrap();
        let keys = device_keys(&conn, "jo").unwrap();
        assert_eq!(keys.len(), 1, "the Mac's key went with its API key");
    }

    /// The phone's key, stolen, cannot take the Mac's place: a key row
    /// belongs to the device it first recorded.
    #[test]
    fn a_key_cannot_claim_another_devices_id() {
        let conn = db();
        let jo = user(&conn, "jo");
        let (_, phone) = create_api_key(&conn, jo, "phone").unwrap();
        let (_, mac) = create_api_key(&conn, jo, "mac").unwrap();
        assert!(set_device_key(&conn, &mac, "dev-mac", "MAC").unwrap());
        assert!(set_device_key(&conn, &phone, "dev-phone", "PHONE").unwrap());
        assert!(!set_device_key(&conn, &phone, "dev-mac", "THIEF").unwrap());
        assert!(!set_device_key(&conn, &phone, "dev-new", "THIEF").unwrap());
        // Its own id, with a new keypair, is still its to change.
        assert!(set_device_key(&conn, &phone, "dev-phone", "PHONE2").unwrap());
        let keys = device_keys(&conn, "jo").unwrap();
        let of = |d: &str| keys.iter().find(|k| k.device == d).map(|k| k.key.as_str());
        assert_eq!(of("dev-mac"), Some("MAC"));
        assert_eq!(of("dev-phone"), Some("PHONE2"));
        assert_eq!(keys.len(), 2);
    }

    /// kim has seen the phone's public key and registers it as a device of
    /// kim's. It stays jo's, and what kim had is untouched.
    #[test]
    fn a_key_registered_to_another_account_is_refused() {
        let conn = db();
        let (jo, kim) = (user(&conn, "jo"), user(&conn, "kim"));
        let (phone_id, phone) = create_api_key(&conn, jo, "phone").unwrap();
        let (_, theirs) = create_api_key(&conn, kim, "phone").unwrap();
        let (_, fresh) = create_api_key(&conn, kim, "phone again").unwrap();
        assert!(set_device_key(&conn, &phone, "dev-phone", "PHONE").unwrap());
        assert!(set_device_key(&conn, &theirs, "dev-phone", "KIM").unwrap());
        // Under an id of its own, the phone's, and by a key not yet bound,
        // which would otherwise take the device over.
        for (raw, id) in [
            (&theirs, "dev-phone"),
            (&fresh, "dev-phone"),
            (&fresh, "evil"),
        ] {
            assert!(!set_device_key(&conn, raw, id, "PHONE").unwrap(), "{id}");
        }
        let one = |of: &str| {
            let keys = device_keys(&conn, of).unwrap();
            assert_eq!(keys.len(), 1);
            keys[0].key.clone()
        };
        assert_eq!((one("jo"), one("kim")), ("PHONE".into(), "KIM".into()));

        // The phone linking again, as it does each time it opens, and signed
        // in afresh with the key it has.
        assert!(set_device_key(&conn, &phone, "dev-phone", "PHONE").unwrap());
        let (_, again) = create_api_key(&conn, jo, "phone").unwrap();
        assert!(set_device_key(&conn, &again, "dev-phone", "PHONE").unwrap());
        assert!(
            id_of(&conn, &phone).unwrap().is_none(),
            "{phone_id} retired"
        );
        // Signed out of jo's account, it may be kim's.
        revoke_api_key_value(&conn, &again).unwrap();
        assert!(set_device_key(&conn, &fresh, "dev-phone", "PHONE").unwrap());
        assert_eq!(one("kim"), "PHONE");
    }

    /// Two accounts at once, on connections of their own: one of them has it.
    #[test]
    fn a_key_registered_twice_at_once_is_kept_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("koan.db");
        let conn = crate::db::connection::Database::open(&path).unwrap().conn;
        let raws: Vec<String> = ["ann", "bob", "cat", "dan"]
            .iter()
            .map(|name| {
                crate::db::queries::auth::create_user(&conn, name, "pw", auth::Role::User).unwrap();
                create_api_key(&conn, user(&conn, name), "phone").unwrap().1
            })
            .collect();
        for round in 0..20 {
            let key = format!("KEY{round}");
            let start = std::sync::Barrier::new(raws.len());
            let kept: Vec<bool> = std::thread::scope(|s| {
                let racers: Vec<_> = raws
                    .iter()
                    .map(|raw| {
                        let (path, key, start) = (&path, &key, &start);
                        s.spawn(move || {
                            let conn = crate::db::connection::Database::open(path).unwrap().conn;
                            start.wait();
                            set_device_key(&conn, raw, "dev", key).unwrap()
                        })
                    })
                    .collect();
                racers.into_iter().map(|r| r.join().unwrap()).collect()
            });
            assert_eq!(kept.iter().filter(|k| **k).count(), 1, "{round}: {kept:?}");
        }
    }

    #[test]
    fn a_shared_device_is_published_to_its_grantee_with_its_owner() {
        let conn = db();
        let jo = user(&conn, "jo");
        let (_, phone) = create_api_key(&conn, jo, "phone").unwrap();
        let (_, mac) = create_api_key(&conn, jo, "mac").unwrap();
        set_device_key(&conn, &phone, "dev-phone", "PHONE").unwrap();
        set_device_key(&conn, &mac, "dev-mac", "MAC").unwrap();
        conn.execute(
            "INSERT INTO link_grants (device, owner, grantee, created_at)
             VALUES ('dev-phone', 'jo', 'kim', 0)",
            [],
        )
        .unwrap();
        assert_eq!(
            device_keys(&conn, "kim").unwrap(),
            vec![DeviceKey {
                device: "dev-phone".into(),
                key: "PHONE".into(),
                owner: Some("jo".into()),
            }]
        );
    }

    /// kim gives a client the id of jo's Mac and shares it with jo. jo's own
    /// Mac is the only one listed under it, whether jo signed it in with a key
    /// or with a password.
    #[test]
    fn a_shared_device_never_stands_beside_an_own_one_of_the_same_id() {
        let conn = db();
        let kim = user(&conn, "kim");
        let (_, theirs) = create_api_key(&conn, kim, "mac").unwrap();
        set_device_key(&conn, &theirs, "dev-mac", "KIM").unwrap();
        conn.execute(
            "INSERT INTO link_grants (device, owner, grantee, created_at)
             VALUES ('dev-mac', 'kim', 'jo', 0)",
            [],
        )
        .unwrap();
        let listed = || -> Vec<(String, Option<String>)> {
            let keys = device_keys(&conn, "jo").unwrap();
            keys.into_iter().map(|k| (k.key, k.owner)).collect()
        };
        assert_eq!(listed(), [("KIM".into(), Some("kim".into()))]);

        let jo = user(&conn, "jo");
        let (id, own) = create_api_key(&conn, jo, "mac").unwrap();
        set_device_key(&conn, &own, "dev-mac", "MAC").unwrap();
        assert_eq!(listed(), [("MAC".into(), None)]);

        crate::db::queries::link::record_device(&conn, "dev-mac", "jo", "Mac", "macos", 1).unwrap();
        revoke_api_key(&conn, id, None).unwrap();
        assert_eq!(listed(), []);
        crate::db::queries::link::forget_device(&conn, "dev-mac", "jo").unwrap();
        assert_eq!(listed(), [("KIM".into(), Some("kim".into()))]);
    }

    /// Signed out and in again by a route that mints a key beside the old
    /// one: the new key takes the device, and the old key goes.
    #[test]
    fn a_new_key_takes_its_device_from_the_old_one() {
        let conn = db();
        let jo = user(&conn, "jo");
        let kim = user(&conn, "kim");
        let (_, old) = create_api_key(&conn, jo, "phone").unwrap();
        let (_, theirs) = create_api_key(&conn, kim, "phone").unwrap();
        assert!(set_device_key(&conn, &old, "dev-phone", "PHONE1").unwrap());
        assert!(set_device_key(&conn, &theirs, "dev-phone", "KIM").unwrap());

        let (_, new) = create_api_key(&conn, jo, "iPhone").unwrap();
        assert!(set_device_key(&conn, &new, "dev-phone", "PHONE2").unwrap());
        assert!(
            id_of(&conn, &old).unwrap().is_none(),
            "the old key is retired"
        );
        assert!(
            id_of(&conn, &theirs).unwrap().is_some(),
            "another account's is not"
        );
        let keys = device_keys(&conn, "jo").unwrap();
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].key, "PHONE2");
    }
}
