use crate::ui::fixture::*;

#[tokio::test]
async fn the_sign_in_page_offers_passkeys_only_where_browsers_allow_them() {
    let f = setup_at(true, Some("https://music.example.org"));
    let r = send(&f.app, get("/login").body(Body::empty()).unwrap()).await;
    assert!(r.body.contains("data-passkey-login"), "{}", r.body);
    assert!(r.body.contains("username webauthn"));
    let r = send(&f.app, form("/login/passkey/challenge", "")).await;
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(v["options"]["userVerification"], "required", "{}", r.body);
    assert_eq!(v["options"]["rpId"], "music.example.org");
    assert!(v["ticket"].as_str().is_some_and(|t| !t.is_empty()));

    let f = setup(true);
    let r = send(&f.app, get("/login").body(Body::empty()).unwrap()).await;
    assert!(!r.body.contains("data-passkey-login"));
    let r = send(&f.app, form("/login/passkey/challenge", "")).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn signing_in_sets_http_only_cookies_and_goes_only_to_local_paths() {
    let f = setup(true);
    let r = send(
        &f.app,
        form("/login", "username=alice&password=hunter2&next=%2Fartists"),
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(r.location(), "/artists");
    assert!(!r.body.contains(&r.cookie("koan_access")));
    let cookies = r.cookies();
    assert_eq!(cookies.len(), 3);
    for c in &cookies {
        assert!(c.contains("HttpOnly") && c.contains("SameSite=Lax") && c.contains("Secure"));
    }
    assert!(
        cookies
            .iter()
            .any(|c| c.starts_with("koan_access=") && c.contains("Path=/;"))
    );
    assert!(
        cookies
            .iter()
            .any(|c| c.starts_with("koan_refresh=") && c.contains("Path=/auth;"))
    );

    for next in [
        "%2F%2Fevil.example",
        "https%3A%2F%2Fevil.example",
        "%2F%5Cevil.example",
        "%2Fauth%2Fresume",
    ] {
        let r = send(
            &f.app,
            form(
                "/login",
                &format!("username=alice&password=hunter2&next={next}"),
            ),
        )
        .await;
        assert_eq!(
            (r.status, r.location()),
            (StatusCode::SEE_OTHER, "/"),
            "{next}"
        );
    }
}

#[tokio::test]
async fn wrong_passwords_and_cross_site_forms_do_not_sign_in() {
    let f = setup(true);
    let r = send(
        &f.app,
        form("/login", "username=alice&password=nope&next=%2F"),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert!(r.body.contains("Wrong username or password."));
    assert!(r.cookies().is_empty());

    let req = Request::post("/login")
        .header(header::HOST, HOST)
        .header(header::ORIGIN, "https://evil.example")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from("username=alice&password=hunter2"))
        .unwrap();
    let r = send(&f.app, req).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert!(r.cookies().is_empty());
}

#[tokio::test]
async fn an_app_password_does_not_sign_in_to_the_web_ui() {
    let f = setup(true);
    let password = {
        let db = Database::open(f.state.pool.path()).unwrap();
        let user = queries::auth::get_user_by_username(&db.conn, "alice")
            .unwrap()
            .unwrap();
        let key = koan_core::auth::app_password_key(&f.state.private_pem);
        queries::app_passwords::create_app_password(&db.conn, &key, user.id, "arpeggi")
            .unwrap()
            .1
    };
    // Apps only: the web sign-in, and with it GraphQL, MCP and OAuth, takes
    // the account's own password.
    let r = send(
        &f.app,
        form(
            "/login",
            &format!("username=alice&password={password}&next=%2F"),
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert!(r.cookies().is_empty());
}

#[tokio::test]
async fn a_spent_username_budget_refuses_strangers_but_not_the_accounts_network() {
    let f = setup(true);
    let from = |ip: [u8; 4]| {
        let mut req = form("/login", "username=alice&password=hunter2");
        req.extensions_mut()
            .insert(axum::extract::ConnectInfo(std::net::SocketAddr::from((
                ip, 1234,
            ))));
        req
    };
    let home = [198, 51, 100, 4];
    assert_eq!(send(&f.app, from(home)).await.status, StatusCode::SEE_OTHER);
    // Spent by guesses from elsewhere.
    for _ in 0..crate::auth::password::FAILURES_PER_USERNAME_PER_MINUTE {
        f.state.users.failed("alice");
    }
    let r = send(&f.app, from([203, 0, 113, 9])).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(
        r.body
            .contains("Too many failed sign-ins for this account.")
    );
    assert!(r.cookies().is_empty());
    // The network alice signed in from still signs in.
    assert_eq!(send(&f.app, from(home)).await.status, StatusCode::SEE_OTHER);
}
