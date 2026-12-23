use crate::ui::fixture::*;

mod settings;

#[tokio::test]
async fn the_proxy_signs_in_the_account_it_names() {
    let f = setup_behind_proxy();
    let r = send(
        &f.app,
        from_peer(get("/login?next=/artists"), "10.0.0.1")
            .header("remote-user", "alice")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(r.location(), "/ui/resume?next=%2Fartists");

    let r = send(
        &f.app,
        from_peer(get("/ui/resume?next=/artists"), "10.0.0.1")
            .header("remote-user", "alice")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(r.location(), "/artists");
    let access = r.cookie("koan_access");
    let claims = auth::validate_access_token(&f.state.public_pem, &access).unwrap();
    assert_eq!(claims.username, "alice");
}

#[tokio::test]
async fn page_loads_behind_the_proxy_resume_through_it() {
    let f = setup_behind_proxy();
    let r = send(
        &f.app,
        get("/oauth/authorize?x=y").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(r.location(), "/ui/resume?next=%2Foauth%2Fauthorize%3Fx%3Dy");

    // Without the header it falls back to the refresh cookie.
    let r = send(
        &f.app,
        get("/ui/resume?next=/queue").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(r.location(), "/auth/resume?next=%2Fqueue");
    assert!(r.cookies().is_empty());
}

#[tokio::test]
async fn the_header_counts_only_from_the_proxy_with_one_value() {
    let f = setup_behind_proxy();
    let stranger = from_peer(get("/ui/resume"), "203.0.113.9")
        .header("remote-user", "alice")
        .body(Body::empty())
        .unwrap();
    let unknown_peer = get("/ui/resume")
        .header("remote-user", "alice")
        .body(Body::empty())
        .unwrap();
    for req in [stranger, unknown_peer] {
        let r = send(&f.app, req).await;
        assert_eq!(r.status, StatusCode::SEE_OTHER);
        assert_eq!(r.location(), "/auth/resume?next=%2F");
        assert!(r.cookies().is_empty());
    }
    // From the proxy, a header naming no one account signs in no one, and
    // ends the browser's own session rather than falling back to it.
    for req in unusable_headers() {
        let r = send(&f.app, req.uri("/ui/resume").body(Body::empty()).unwrap()).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN);
        assert_signed_out(&r);
    }
    let r = send(
        &f.app,
        from_peer(get("/login"), "203.0.113.9")
            .header("remote-user", "alice")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
}

/// The paths the docs tell operators to exempt from the proxy, where a
/// client's own header arrives from the proxy's address unchecked, sign in
/// no one.
///
/// Only the web UI and the auth routes are mounted here. `/rest`, `/graphql`,
/// `/mcp`, `/share` and `/push` are other routers, none of which reads the
/// header at all.
#[tokio::test]
async fn paths_exempt_from_the_proxy_ignore_the_header() {
    let f = setup_behind_proxy();
    let app = f
        .app
        .clone()
        .merge(crate::auth::routes::auth_router(f.state.clone()));
    let json = |uri: &str, body: &str| {
        from_peer(Request::post(uri), "10.0.0.1")
            .header(header::HOST, HOST)
            .header(header::ORIGIN, ORIGIN)
            .header(header::CONTENT_TYPE, "application/json")
            .header("remote-user", "alice")
            .body(Body::from(body.to_owned()))
            .unwrap()
    };
    let form = |uri: &str, body: &str| {
        from_peer(Request::post(uri), "10.0.0.1")
            .header(header::HOST, HOST)
            .header(header::ORIGIN, ORIGIN)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header("remote-user", "alice")
            .body(Body::from(body.to_owned()))
            .unwrap()
    };
    let page = |uri: &str| {
        from_peer(get(uri), "10.0.0.1")
            .header("remote-user", "alice")
            .body(Body::empty())
            .unwrap()
    };
    for req in [
        json("/auth/login", r#"{"username":"alice","password":"wrong"}"#),
        json("/auth/refresh", r#"{"refresh_token":"nope"}"#),
        json("/auth/logout", r#"{"refresh_token":"nope"}"#),
        form(
            "/oauth/token",
            "grant_type=refresh_token&refresh_token=nope",
        ),
        json(
            "/oauth/register",
            r#"{"redirect_uris":["https://claude.ai/api/mcp/auth_callback"]}"#,
        ),
        page("/auth/resume"),
        form("/auth/renew", ""),
        page("/.well-known/oauth-authorization-server"),
    ] {
        let uri = req.uri().to_string();
        let r = send(&app, req).await;
        let minted = r
            .cookies()
            .iter()
            .any(|c| c.starts_with("koan_access=") && !c.starts_with("koan_access=;"));
        assert!(!minted, "{uri} signed in: {:?}", r.cookies());
        assert!(!r.body.contains("\"access_token\":\""), "{uri}: {}", r.body);
    }
}

/// Requests from the proxy whose `Remote-User` names no one account: sent
/// twice, merged, or not text.
fn unusable_headers() -> Vec<axum::http::request::Builder> {
    let from_proxy = || from_peer(get("/"), "10.0.0.1");
    vec![
        from_proxy()
            .header("remote-user", "mallory")
            .header("remote-user", "alice"),
        from_proxy().header("remote-user", "alice, mallory"),
        from_proxy().header(
            "remote-user",
            axum::http::HeaderValue::from_bytes(b"al\xffice").unwrap(),
        ),
    ]
}

/// The reply cleared both session cookies and set no new ones.
fn assert_signed_out(r: &Reply) {
    for name in ["koan_access", "koan_refresh"] {
        assert!(
            r.cookies()
                .iter()
                .any(|c| c.starts_with(&format!("{name}=;")) && c.contains("Max-Age=0")),
            "{name} not cleared: {:?}",
            r.cookies()
        );
        assert!(
            !r.cookies()
                .iter()
                .any(|c| c.starts_with(&format!("{name}="))
                    && !c.starts_with(&format!("{name}=;"))),
            "{name} set: {:?}",
            r.cookies()
        );
    }
}

#[tokio::test]
async fn an_account_the_server_lacks_is_refused() {
    let f = setup_behind_proxy();
    let r = send(
        &f.app,
        from_peer(get("/ui/resume"), "10.0.0.1")
            .header("remote-user", "bob")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert_signed_out(&r);
}

#[tokio::test]
async fn an_account_named_in_utf8_signs_in() {
    let f = setup_behind_proxy();
    {
        let db = Database::open(&f.dir.path().join("koan.db")).unwrap();
        queries::auth::create_user(&db.conn, "josé", "pw", Role::User).unwrap();
    }
    let r = send(
        &f.app,
        from_peer(get("/ui/resume"), "10.0.0.1")
            .header(
                "remote-user",
                axum::http::HeaderValue::from_bytes("josé".as_bytes()).unwrap(),
            )
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let claims =
        auth::validate_access_token(&f.state.public_pem, &r.cookie("koan_access")).unwrap();
    assert_eq!(claims.username, "josé");
}

#[tokio::test]
async fn a_header_from_the_proxy_naming_no_one_lets_no_session_through() {
    let f = setup_behind_proxy();
    for req in unusable_headers() {
        let r = send(
            &f.app,
            req.uri("/albums")
                .header(
                    header::COOKIE,
                    format!("koan_access={}", access_token(&f.state)),
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(r.status, StatusCode::FORBIDDEN);
        assert_signed_out(&r);
    }
    for req in unusable_headers() {
        let r = send(
            &f.app,
            req.method("POST")
                .uri("/ui/renew")
                .header(header::ORIGIN, ORIGIN)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(r.status, StatusCode::FORBIDDEN);
        assert_signed_out(&r);
    }
}

/// The comparison with the proxy's account holds for script requests too, not
/// only page loads.
#[tokio::test]
async fn a_script_request_for_another_account_than_the_proxy_names_is_refused() {
    let f = setup_behind_proxy();
    let post = |user: &str| {
        from_peer(Request::post("/history/forget"), "10.0.0.1")
            .header(header::HOST, HOST)
            .header(header::ORIGIN, ORIGIN)
            .header("datastar-request", "true")
            .header(
                header::COOKIE,
                format!("koan_access={}", access_token(&f.state)),
            )
            .header("remote-user", user)
            .body(Body::empty())
            .unwrap()
    };
    assert_eq!(
        send(&f.app, post("bob")).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_ne!(
        send(&f.app, post("alice")).await.status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn a_session_for_another_account_than_the_proxy_names_is_resumed() {
    let f = setup_behind_proxy();
    let r = send(
        &f.app,
        from_peer(authed(&f.state, "/albums"), "10.0.0.1")
            .header("remote-user", "bob")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(r.location(), "/ui/resume?next=%2Falbums");

    let r = send(
        &f.app,
        from_peer(authed(&f.state, "/albums"), "10.0.0.1")
            .header("remote-user", "alice")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
}

/// Every way a browser through the proxy gets a session.
fn proxied_requests(user: &str) -> Vec<Request<Body>> {
    let from_proxy = |req: axum::http::request::Builder| {
        from_peer(req, "10.0.0.1")
            .header(header::HOST, HOST)
            .header(header::ORIGIN, ORIGIN)
            .header("remote-user", user)
    };
    vec![
        from_proxy(Request::get("/ui/resume?next=%2Falbums"))
            .body(Body::empty())
            .unwrap(),
        from_proxy(Request::get("/login"))
            .body(Body::empty())
            .unwrap(),
        from_proxy(Request::post("/login"))
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from("username=alice&password=hunter2"))
            .unwrap(),
        from_proxy(Request::post("/ui/renew"))
            .body(Body::empty())
            .unwrap(),
    ]
}

fn refresh_tokens(f: &Fixture) -> i64 {
    let db = Database::open(&f.dir.path().join("koan.db")).unwrap();
    db.conn
        .query_row("SELECT COUNT(*) FROM refresh_tokens", [], |r| r.get(0))
        .unwrap()
}

/// A session through the proxy is an access token alone, derived again from
/// the header on each page load: nothing outlives what the proxy says.
#[tokio::test]
async fn no_refresh_cookie_is_issued_through_the_proxy() {
    let f = setup_behind_proxy();
    for req in proxied_requests("alice") {
        let uri = req.uri().clone();
        let r = send(&f.app, req).await;
        assert!(
            !r.cookies()
                .iter()
                .any(|c| c.starts_with("koan_refresh=") && !c.starts_with("koan_refresh=;")),
            "{uri} set a refresh cookie: {:?}",
            r.cookies()
        );
    }
    assert_eq!(refresh_tokens(&f), 0, "no refresh token stored");
}

/// The proxy switching the browser from alice to bob ends alice's access
/// within one access token's lifetime: her session is the access token the
/// proxy's say-so minted, and nothing renews it once the proxy names bob.
#[tokio::test]
async fn a_switch_at_the_proxy_ends_the_previous_account_within_one_access_ttl() {
    let f = setup_behind_proxy();
    {
        let db = Database::open(&f.dir.path().join("koan.db")).unwrap();
        queries::auth::create_user(&db.conn, "bob", "pw", Role::User).unwrap();
    }
    let resume = |user: &str| {
        from_peer(get("/ui/resume?next=%2Falbums"), "10.0.0.1")
            .header("remote-user", user)
            .body(Body::empty())
            .unwrap()
    };
    let alice = send(&f.app, resume("alice")).await.cookie("koan_access");
    let claims = auth::validate_access_token(&f.state.public_pem, &alice).unwrap();
    assert!(claims.exp - claims.iat <= f.state.access_ttl_secs);

    // Alice's cookie, the proxy now naming bob: a page load hands over, and
    // neither it nor a renewal gives alice anything more.
    let page = send(
        &f.app,
        from_peer(get("/albums"), "10.0.0.1")
            .header(header::COOKIE, format!("koan_access={alice}"))
            .header("remote-user", "bob")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(page.location(), "/ui/resume?next=%2Falbums");
    for req in [resume("bob")]
        .into_iter()
        .chain(proxied_requests("bob").into_iter().skip(3))
    {
        let r = send(&f.app, req).await;
        let access = r.cookie("koan_access");
        let claims = auth::validate_access_token(&f.state.public_pem, &access).unwrap();
        assert_eq!(claims.username, "bob");
    }
    assert_eq!(refresh_tokens(&f), 0, "nothing to renew alice with");
}

#[tokio::test]
async fn a_cross_site_renewal_through_the_proxy_is_refused() {
    let f = setup_behind_proxy();
    let r = send(
        &f.app,
        from_peer(Request::post("/ui/renew"), "10.0.0.1")
            .header(header::HOST, HOST)
            .header(header::ORIGIN, "https://evil.example")
            .header("remote-user", "alice")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert!(r.cookies().is_empty());
}

/// Pages behind the proxy tell the script to renew from the proxy first, so a
/// refresh cookie from before proxy mode cannot keep a session going.
#[tokio::test]
async fn pages_say_when_the_proxy_renews_them() {
    let f = setup_behind_proxy();
    let r = send(
        &f.app,
        from_peer(authed(&f.state, "/albums"), "10.0.0.1")
            .header("remote-user", "alice")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("data-renew=\"/ui/renew\""), "{}", r.body);

    let f = setup(true);
    let r = send(
        &f.app,
        authed(&f.state, "/albums").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("data-renew=\"/auth/renew\""), "{}", r.body);
}

/// Off the proxy, a password sign-in keeps its refresh cookie.
#[tokio::test]
async fn a_password_sign_in_off_the_proxy_still_refreshes() {
    let f = setup_behind_proxy();
    let r = send(&f.app, form("/login", "username=alice&password=hunter2")).await;
    assert!(!r.cookie("koan_refresh").is_empty());
}
