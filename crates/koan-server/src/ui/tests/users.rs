use crate::ui::fixture::*;

#[tokio::test]
async fn admins_create_invite_and_remove_accounts() {
    static CONFIG: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    koan_core::config::set_config_dir(CONFIG.get_or_init(|| tempfile::tempdir().unwrap()).path());
    let f = setup_at(true, Some(ORIGIN));
    let db = Database::open(f.state.pool.path()).unwrap();
    let boss = queries::auth::create_user(&db.conn, "boss", "sesame", Role::Admin).unwrap();
    let token = |id: i64, name: &str, role: Role| {
        auth::mint_access_token(&f.state.private_pem, id, name, role, 900).unwrap()
    };
    let admin = token(boss, "boss", Role::Admin);
    let post = |uri: &str, body: &str, access: &str| {
        let kind = "application/x-www-form-urlencoded";
        Request::post(uri)
            .header(header::HOST, HOST)
            .header(header::COOKIE, format!("koan_access={access}"))
            .header(header::CONTENT_TYPE, kind)
            .header("datastar-request", "true")
            .body(Body::from(body.to_owned()))
            .unwrap()
    };
    let page = |access: &str| {
        get("/users")
            .header(header::COOKIE, format!("koan_access={access}"))
            .body(Body::empty())
            .unwrap()
    };

    let r = send(&f.app, page(&access_token(&f.state))).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = send(
        &f.app,
        post(
            "/users",
            "username=x&role=readonly",
            &access_token(&f.state),
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    // A token minted while alice was an admin: the account's role now governs.
    let r = send(&f.app, page(&token(1, "alice", Role::Admin))).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);

    let r = send(&f.app, page(&admin)).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(
        r.body.contains("alice") && r.body.contains("boss"),
        "{}",
        r.body
    );

    let r = send(
        &f.app,
        post("/users", "username=sarita&role=readonly", &admin),
    )
    .await;
    let link = copied(&r.body)
        .unwrap_or_else(|| panic!("no link in {}", r.body))
        .replace("&#38;", "&");
    let invite = koan_core::invite::Invite::parse(&link).unwrap();
    assert_eq!(invite.server, ORIGIN);
    assert_eq!(invite.username, "sarita");
    assert_eq!(invite.password, None);
    let password = r
        .body
        .split("<dt>Password</dt><dd>")
        .nth(1)
        .and_then(|rest| rest.split('<').next())
        .unwrap_or_else(|| panic!("no password in {}", r.body))
        .to_owned();
    let row = queries::auth::get_user_by_username(&db.conn, "sarita")
        .unwrap()
        .unwrap();
    assert_eq!(row.role, Role::Readonly);
    auth::verify_password(&password, &row.password_hash).unwrap();

    // The link's token is signed with this server's key and redeems for a key.
    let joined = koan_core::invite::redeem(
        &db.conn,
        &crate::auth::signing_keys().unwrap().1,
        invite.token.as_deref().unwrap(),
        "phone",
    )
    .unwrap();
    assert_eq!(joined.username, "sarita");

    // Inviting again shows no password: the server cannot read one back.
    let r = send(
        &f.app,
        post(&format!("/users/{}/invite", row.id), "", &admin),
    )
    .await;
    assert!(copied(&r.body).is_some(), "{}", r.body);
    let open = format!("<div id=\"panel-{}\">", row.id);
    assert!(r.body.contains(&open), "{}", r.body);
    assert!(r.body.contains("Invite link as a QR code"), "{}", r.body);
    assert!(!r.body.contains("<dt>Password</dt>"), "{}", r.body);

    // A reset does show one, and signs the account's devices out.
    let alice_link = open_link("alice");
    let r = send(&f.app, post("/users/1/password/reset", "", &admin)).await;
    assert!(r.body.contains("<dt>Password</dt>"), "{}", r.body);
    assert_closed(alice_link);

    // So does a password the admin chooses. The row's button asks for the
    // form, which is the account's own: nothing typed elsewhere reaches it.
    let before = queries::auth::get_user_by_id(&db.conn, 1)
        .unwrap()
        .unwrap()
        .password_hash;
    let r = send(&f.app, post("/users/1/password/form", "", &admin)).await;
    assert!(r.body.contains("name=\"password\""), "{}", r.body);
    assert!(r.body.contains("id=\"user-panel\""), "{}", r.body);
    let after = queries::auth::get_user_by_id(&db.conn, 1)
        .unwrap()
        .unwrap()
        .password_hash;
    assert_eq!(before, after);
    let r = send(&f.app, post("/users/1/password", "password=short", &admin)).await;
    assert!(r.body.contains("at least 8"), "{}", r.body);
    let r = send(
        &f.app,
        post("/users/1/password", "password=correct+horse", &admin),
    )
    .await;
    assert!(r.body.contains("password is changed"), "{}", r.body);
    let alice = queries::auth::get_user_by_id(&db.conn, 1).unwrap().unwrap();
    auth::verify_password("correct horse", &alice.password_hash).unwrap();
    assert!(
        queries::api_keys::authenticate_api_key(&db.conn, &joined.api_key)
            .unwrap()
            .is_some()
    );

    let r = send(
        &f.app,
        post(&format!("/users/{}/role", row.id), "role=user", &admin),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    let r = send(
        &f.app,
        post(&format!("/users/{boss}/role"), "role=user", &admin),
    )
    .await;
    assert!(r.body.contains("last admin"), "{}", r.body);
    assert_eq!(
        queries::auth::get_user_by_username(&db.conn, "sarita")
            .unwrap()
            .unwrap()
            .role,
        Role::User
    );

    // An invite holds the only copy of a password, so what is done to another
    // account leaves the panel out of its answer.
    let key = koan_auth::second_factor::totp_key(&f.state.private_pem);
    koan_auth::second_factor::begin_totp(&db.conn, &key, row.id).unwrap();
    db.conn
        .execute("UPDATE totp SET confirmed = 1 WHERE user_id = ?1", [row.id])
        .unwrap();
    let off = format!("/users/{}/two-step/remove", row.id);
    let r = send(&f.app, post(&off, "", &admin)).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("id=\"users\""), "{}", r.body);
    assert!(
        r.body.contains("sarita signs in with a password alone"),
        "{}",
        r.body
    );
    assert!(!r.body.contains("user-panel"), "{}", r.body);
    assert!(!koan_auth::second_factor::enabled(&db.conn, row.id).unwrap());

    let r = send(&f.app, post(&format!("/users/{boss}/delete"), "", &admin)).await;
    assert!(r.body.contains("own account"), "{}", r.body);
    // The page stays as it is but for the list, and what is open for the
    // account that goes.
    let sarita_link = open_link("sarita");
    let r = send(
        &f.app,
        post(&format!("/users/{}/delete", row.id), "", &admin),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("sarita is deleted."), "{}", r.body);
    assert!(r.body.contains(&format!("{open}</div>")), "{}", r.body);
    assert!(
        r.body.contains("id=\"users\"") && !r.body.contains("user-panel"),
        "{}",
        r.body
    );
    assert!(
        queries::auth::get_user_by_username(&db.conn, "sarita")
            .unwrap()
            .is_none()
    );
    assert_closed(sarita_link);
}

#[tokio::test]
async fn a_username_reaches_the_delete_confirmation_as_data() {
    let f = setup(true);
    let db = Database::open(f.state.pool.path()).unwrap();
    let boss = queries::auth::create_user(&db.conn, "boss", "sesame", Role::Admin).unwrap();
    queries::auth::create_user(&db.conn, "x');alert(1)//", "sesame", Role::User).unwrap();
    let admin =
        auth::mint_access_token(&f.state.private_pem, boss, "boss", Role::Admin, 900).unwrap();
    let r = send(
        &f.app,
        get("/users")
            .header(header::COOKIE, format!("koan_access={admin}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    // The question names the account in an attribute the kit's
    // expression reads, never in the expression itself.
    let button = r
        .body
        .split("<button")
        .find(|b| b.contains("data-ask=\"Delete x&#39;);alert(1)//?"))
        .unwrap_or_else(|| panic!("{}", r.body));
    for expression in button.split("data-on:").skip(1) {
        assert!(!expression.contains("alert"), "{expression}");
    }
}

/// An account made whose list cannot be read back still answers with its
/// invite, which holds the only copy of its password; the list says it
/// could not be read. Acting on an account that is not there says so, and
/// a failure after finding it is never reported as its absence.
#[tokio::test]
async fn an_outcome_is_drawn_whatever_reading_the_list_back_does() {
    let f = setup_at(true, Some(ORIGIN));
    let db = Database::open(f.state.pool.path()).unwrap();
    let boss = queries::auth::create_user(&db.conn, "boss", "sesame", Role::Admin).unwrap();
    let admin =
        auth::mint_access_token(&f.state.private_pem, boss, "boss", Role::Admin, 900).unwrap();
    let post = |uri: &str, body: &str| {
        Request::post(uri)
            .header(header::HOST, HOST)
            .header(header::COOKIE, format!("koan_access={admin}"))
            .header("datastar-request", "true")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(body.to_owned()))
            .unwrap()
    };
    let r = send(&f.app, post("/users/999/delete", "")).await;
    assert!(r.body.contains("No such account."), "{}", r.body);

    // The list reads who has two-step sign-in; without that table it
    // cannot be read, though accounts can still be made.
    db.conn.execute_batch("DROP TABLE security_keys").unwrap();
    let r = send(&f.app, post("/users", "username=sarita&role=readonly")).await;
    assert!(copied(&r.body).is_some(), "the invite is drawn: {}", r.body);
    assert!(r.body.contains("<dt>Password</dt>"), "{}", r.body);
    assert!(
        r.body.contains("The accounts could not be read."),
        "{}",
        r.body
    );
    assert!(!r.body.contains("could not be made"), "{}", r.body);

    let sarita = queries::auth::get_user_by_username(&db.conn, "sarita")
        .unwrap()
        .unwrap()
        .id;
    // With the table gone the delete fails too: it says its own failure,
    // never that the account is not there.
    let r = send(&f.app, post(&format!("/users/{sarita}/delete"), "")).await;
    assert!(r.body.contains("event: datastar-failed"), "{}", r.body);
    assert!(!r.body.contains("No such account."), "{}", r.body);
}
