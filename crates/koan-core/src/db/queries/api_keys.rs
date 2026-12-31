//! API keys (OpenSubsonic `apiKeyAuthentication`), from `koan-auth`, and the
//! device a key signed in, which kōan's link binds it to.

use rusqlite::{Connection, OptionalExtension, params};

pub use koan_auth::api_keys::{
    ApiKeyRow, authenticate_api_key, create_api_key, id_of, list_api_keys, replace_api_key,
    revoke_api_key_value,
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

/// The device `raw_key` is bound to, if it is a live key that has bound one.
pub fn device_of(conn: &Connection, raw_key: &str) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        "SELECT device FROM api_keys WHERE key_hash = ?1",
        [auth::sha256_hex(raw_key)],
        |r| r.get(0),
    )
    .optional()
    .map(Option::flatten)
}

/// The devices the standing API keys of `user_id` name.
fn keyed_devices(conn: &Connection, user_id: i64) -> rusqlite::Result<Vec<String>> {
    conn.prepare_cached(
        "SELECT DISTINCT device FROM api_keys WHERE user_id = ?1 AND device IS NOT NULL",
    )?
    .query_map([user_id], |r| r.get(0))?
    .collect()
}

/// Run `revoke`, which ends API keys of the account `user_id`, and forget each
/// device it leaves with none, as one unit. Such a device has left the account:
/// were it still recorded, it would go on being the account's own
/// (`link::is_own`) and could not be shared with it. Every way of ending a key
/// goes through here but the ones that replace it on its device. The shares the
/// account made of the device end with it; those made to the account stand.
///
/// `leaving` is a device that says it is leaving, forgotten too whether or not
/// it ever bound its key. `staying` is one that is given another key, and is
/// not forgotten though none names it until it links. The account's other
/// devices are told when they next link, which is at once for those linked to
/// this process: the account change closes their links.
///
/// A device signed in with a password has no key to go, and stays.
pub fn signing_out<T, E: From<rusqlite::Error>>(
    conn: &Connection,
    user_id: i64,
    leaving: Option<&str>,
    staying: Option<&str>,
    revoke: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    let mark = auth::account_mark();
    let done = super::atomically(conn, || {
        // Read first: deleting the account takes its name.
        let username: Option<String> = conn
            .query_row("SELECT username FROM users WHERE id = ?1", [user_id], |r| {
                r.get(0)
            })
            .optional()?;
        let mut gone = keyed_devices(conn, user_id)?;
        let done = revoke()?;
        let kept = keyed_devices(conn, user_id)?;
        gone.extend(leaving.map(str::to_owned));
        gone.sort();
        gone.dedup();
        gone.retain(|d| !kept.contains(d) && staying != Some(d));
        if let Some(username) = username {
            super::link::forget_signed_out(conn, &username, &gone)?;
        }
        Ok::<_, E>(done)
    })?;
    // `revoke` announced its change before this committed, and a link closed
    // by that could have opened again against the account as it was.
    if auth::account_mark() != mark {
        auth::account_changed(user_id);
    }
    Ok(done)
}

/// Revoke a key, and forget its device if no other key names it. With
/// `user_id`, only that user's key can go. Returns whether one did.
pub fn revoke_api_key(conn: &Connection, id: i64, user_id: Option<i64>) -> rusqlite::Result<bool> {
    let owner: Option<i64> = conn
        .query_row(
            "SELECT user_id FROM api_keys WHERE id = ?1 AND (?2 IS NULL OR user_id = ?2)",
            params![id, user_id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(owner) = owner else {
        return Ok(false);
    };
    signing_out(conn, owner, None, None, || {
        koan_auth::api_keys::revoke_api_key(conn, id, Some(owner))
    })
}

/// Make a key for `user_id` in place of any it has named `name`, for `device`,
/// which is signing in: see `replace_api_key`. Another device of that name is
/// signed out by it, and forgotten.
pub fn replace_api_key_on(
    conn: &Connection,
    user_id: i64,
    name: &str,
    device: &str,
) -> rusqlite::Result<(i64, String)> {
    signing_out(conn, user_id, None, Some(device), || {
        replace_api_key(conn, user_id, name)
    })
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
    use crate::db::queries::link;
    use crate::remote::link::LinkCommand;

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

    /// `jo`'s phone, Mac and TV, each with a key, a push handle and a pairing,
    /// and something waiting for it. Their key ids and keys.
    fn signed_in(conn: &Connection) -> [(i64, String); 3] {
        let jo = user(conn, "jo");
        ["phone", "mac", "tv"].map(|name| {
            let device = format!("dev-{name}");
            let made = create_api_key(conn, jo, name).unwrap();
            assert!(set_device_key(conn, &made.1, &device, name).unwrap());
            link::record_device(conn, &device, "jo", name, "ios", 1).unwrap();
            link::save_push(conn, "jo", &device, name, 1).unwrap();
            conn.execute(
                "INSERT INTO link_outbox (device, username, command, created_at)
                 VALUES (?1, 'jo', '{}', 1)",
                [&device],
            )
            .unwrap();
            made
        })
    }

    /// The devices recorded as `jo`'s, having checked that nothing is left of
    /// any other.
    fn recorded(conn: &Connection) -> Vec<String> {
        let of = |table: &str| -> Vec<String> {
            conn.prepare(&format!(
                "SELECT DISTINCT device FROM {table} WHERE username = 'jo' ORDER BY device"
            ))
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
        };
        let devices = of("link_devices");
        assert_eq!(of("link_handles"), devices);
        assert_eq!(of("link_outbox"), devices);
        devices
    }

    /// What `device` is told when it next links, but for what waited before.
    fn told(conn: &Connection, device: &str) -> Vec<LinkCommand> {
        let waiting = link::take_waiting(conn, device, "jo").unwrap();
        waiting.into_iter().map(|e| e.command).collect()
    }

    #[test]
    fn a_device_is_forgotten_with_its_last_key() {
        let conn = db();
        let [(phone, _), (_, mac), _] = signed_in(&conn);
        let jo = user(&conn, "jo");
        assert!(!revoke_api_key(&conn, phone, Some(user(&conn, "kim"))).unwrap());
        assert_eq!(recorded(&conn).len(), 3);

        assert!(revoke_api_key(&conn, phone, Some(jo)).unwrap());
        assert_eq!(recorded(&conn), ["dev-mac", "dev-tv"]);
        assert!(!link::is_own(&conn, "jo", "dev-phone").unwrap());
        let gone = |device: &str| LinkCommand::Forgotten {
            device: device.into(),
        };
        assert_eq!(told(&conn, "dev-tv"), [gone("dev-phone")]);

        // Another key names the Mac, as one from an older server can.
        conn.execute(
            "UPDATE api_keys SET device = 'dev-mac' WHERE name = 'tv'",
            [],
        )
        .unwrap();
        let revoke = |leaving, key: &str| {
            signing_out(&conn, jo, leaving, None, || {
                revoke_api_key_value(&conn, key)
            })
        };
        assert!(revoke(None, &mac).unwrap());
        assert!(link::is_own(&conn, "jo", "dev-mac").unwrap());
        assert_eq!(told(&conn, "dev-mac").len(), 1, "the phone's going alone");

        // One that says it is leaving, under a key it never bound.
        let unbound = create_api_key(&conn, jo, "tablet").unwrap().1;
        link::record_device(&conn, "dev-tablet", "jo", "tablet", "ios", 1).unwrap();
        assert!(revoke(Some("dev-tablet"), &unbound).unwrap());
        assert!(!link::is_own(&conn, "jo", "dev-tablet").unwrap());
        assert_eq!(told(&conn, "dev-mac"), [gone("dev-tablet")]);
    }

    /// A key replaced on its device leaves everything of it; another device's,
    /// replaced for having the same name, does not.
    #[test]
    fn a_device_given_another_key_is_not_forgotten() {
        let conn = db();
        signed_in(&conn);
        let jo = user(&conn, "jo");
        let (_, again) = replace_api_key_on(&conn, jo, "phone", "dev-phone").unwrap();
        assert_eq!(recorded(&conn).len(), 3);
        assert!(set_device_key(&conn, &again, "dev-phone", "NEW").unwrap());
        assert_eq!(recorded(&conn).len(), 3);

        crate::invite::set_password_from(&conn, "jo", Some("battery staple"), Some("dev-mac"))
            .unwrap();
        assert_eq!(recorded(&conn), ["dev-mac"]);

        signed_in(&conn);
        replace_api_key_on(&conn, jo, "phone", "dev-other").unwrap();
        assert_eq!(recorded(&conn), ["dev-mac", "dev-tv"]);
    }

    fn share(conn: &Connection, device: &str, owner: &str, grantee: &str) -> link::Grant {
        let grant = link::Grant {
            device: device.into(),
            owner: owner.into(),
            grantee: grantee.into(),
        };
        link::save_grant(conn, &grant, 1).unwrap();
        grant
    }

    /// The phone leaves jo, and what jo let kim do with it ends. What was
    /// shared with jo under its id stands, as do shares of jo's other devices,
    /// and all of them while its key is only replaced.
    #[test]
    fn the_shares_an_account_made_of_a_device_end_with_its_last_key() {
        let conn = db();
        signed_in(&conn);
        let jo = user(&conn, "jo");
        let made = share(&conn, "dev-phone", "jo", "kim");
        let others = [
            share(&conn, "dev-phone", "kim", "jo"),
            share(&conn, "dev-mac", "jo", "kim"),
        ];
        let all = [&[made], &others[..]].concat();
        let (_, again) = replace_api_key_on(&conn, jo, "phone", "dev-phone").unwrap();
        assert!(set_device_key(&conn, &again, "dev-phone", "NEW").unwrap());
        assert_eq!(link::grants(&conn).unwrap(), all);

        let phone = id_of(&conn, &again).unwrap().unwrap();
        revoke_api_key(&conn, phone, Some(jo)).unwrap();
        assert_eq!(link::grants(&conn).unwrap(), others);
    }

    /// Devices no key names go too, and nothing of another account's.
    #[test]
    fn a_later_account_of_a_deleted_ones_name_inherits_nothing() {
        type Delete = fn(&Connection, i64);
        let ways: [Delete; 2] = [
            |conn, jo| assert!(crate::db::queries::auth::delete_user(conn, jo).unwrap()),
            |conn, _| crate::invite::delete_account(conn, "jo").unwrap(),
        ];
        for delete in ways {
            let conn = db();
            signed_in(&conn);
            for (name, device) in [("jo", "dev-old"), ("kim", "dev-kim")] {
                link::record_device(&conn, device, name, "TV", "tvos", 1).unwrap();
                link::save_push(&conn, name, device, "handle", 1).unwrap();
                conn.execute(
                    "INSERT INTO link_tv (device, username, pairing, updated_at)
                     VALUES (?1, ?2, '{}', 1)",
                    [device, name],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO link_outbox (device, username, command, created_at)
                     VALUES (?1, ?2, '{}', 1)",
                    [device, name],
                )
                .unwrap();
            }
            share(&conn, "dev-old", "jo", "kim");
            share(&conn, "dev-kim", "kim", "jo");
            let stands = share(&conn, "dev-kim", "kim", "lee");

            delete(&conn, user(&conn, "jo"));
            for table in ["link_devices", "link_handles", "link_tv", "link_outbox"] {
                let left: Vec<String> = conn
                    .prepare(&format!("SELECT username FROM {table}"))
                    .unwrap()
                    .query_map([], |r| r.get(0))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap();
                assert_eq!(left, ["kim"], "{table}");
            }
            assert_eq!(link::grants(&conn).unwrap(), [stands]);
        }
    }

    /// Every other way an account loses its keys.
    #[test]
    fn a_password_reset_or_a_deletion_forgets_the_devices() {
        use crate::db::queries::auth as users;
        let conn = db();
        let jo = user(&conn, "jo");
        let ways: [(&str, &dyn Fn()); 4] = [
            ("reset", &|| {
                crate::invite::set_password(&conn, "jo", None).unwrap();
            }),
            ("reset by the CLI", &|| {
                assert!(users::update_password(&conn, "jo", "battery staple").unwrap());
            }),
            ("refused", &|| {
                assert!(crate::invite::set_password(&conn, "jo", Some("x")).is_err());
            }),
            ("deleted", &|| {
                assert!(users::delete_user(&conn, jo).unwrap());
            }),
        ];
        for (way, run) in ways {
            if way != "deleted" {
                signed_in(&conn);
            }
            assert_eq!(recorded(&conn).len(), 3, "{way}");
            run();
            let left = if way == "refused" { 3 } else { 0 };
            assert_eq!(recorded(&conn).len(), left, "{way}");
        }
    }

    /// A link checked its key just before the key was revoked, and is
    /// recorded just after.
    #[test]
    fn a_link_under_a_revoked_key_is_not_recorded() {
        let conn = db();
        let [(phone, key), ..] = signed_in(&conn);
        let link = |key: &str| {
            link::record_device_signed(&conn, "dev-phone", "jo", "phone", "ios", Some(key), 2)
                .unwrap();
            link::is_own(&conn, "jo", "dev-phone").unwrap()
        };
        assert!(link(&key));
        revoke_api_key(&conn, phone, None).unwrap();
        assert!(!link(&key));
        let again = create_api_key(&conn, user(&conn, "jo"), "phone").unwrap().1;
        assert!(link(&again));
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
        let (_, own) = create_api_key(&conn, jo, "mac").unwrap();
        set_device_key(&conn, &own, "dev-mac", "MAC").unwrap();
        assert_eq!(listed(), [("MAC".into(), None)]);

        crate::db::queries::link::record_device(&conn, "dev-mac", "jo", "Mac", "macos", 1).unwrap();
        // Its key replaced by one it has yet to link with.
        revoke_api_key_value(&conn, &own).unwrap();
        assert_eq!(listed(), []);
        let (id, own) = create_api_key(&conn, jo, "mac").unwrap();
        set_device_key(&conn, &own, "dev-mac", "MAC").unwrap();
        revoke_api_key(&conn, id, None).unwrap();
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
