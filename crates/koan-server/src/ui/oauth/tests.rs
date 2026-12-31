use base64::Engine as _;
use sha2::{Digest, Sha256};

use crate::ui::fixture::*;

const CALLBACK: &str = "https://claude.ai/api/mcp/auth_callback";
const VERIFIER: &str = "a-verifier-of-at-least-forty-three-characters-long";

fn challenge() -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(VERIFIER))
}

fn query(pairs: &[(&str, &str)]) -> String {
    form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish()
}

fn json(r: &Reply) -> serde_json::Value {
    serde_json::from_str(&r.body).unwrap_or_else(|_| panic!("not JSON: {}", r.body))
}

async fn register(f: &Fixture, redirect: &str) -> Reply {
    send(
        &f.app,
        Request::post("/oauth/register")
            .header(header::HOST, HOST)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                serde_json::json!({ "redirect_uris": [redirect], "client_name": "Claude" })
                    .to_string(),
            ))
            .unwrap(),
    )
    .await
}

fn authorize_params<'a>(client_id: &'a str, challenge: &'a str) -> Vec<(&'a str, &'a str)> {
    vec![
        ("response_type", "code"),
        ("client_id", client_id),
        ("redirect_uri", CALLBACK),
        ("code_challenge", challenge),
        ("code_challenge_method", "S256"),
        ("state", "xyz"),
        ("resource", "https://koan.test/mcp"),
    ]
}

/// Approve as alice; the reply is the redirect to the client.
async fn approve(f: &Fixture, params: &[(&str, &str)], origin: &str) -> Reply {
    let mut params = params.to_vec();
    params.push(("decision", "allow"));
    send(
        &f.app,
        Request::post("/oauth/authorize")
            .header(header::HOST, HOST)
            .header(header::ORIGIN, origin)
            .header(
                header::COOKIE,
                format!("koan_access={}", access_token(&f.state)),
            )
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(query(&params)))
            .unwrap(),
    )
    .await
}

fn code_of(location: &str) -> String {
    let url = reqwest::Url::parse(location).unwrap();
    let get = |k: &str| {
        url.query_pairs()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.into_owned())
    };
    assert_eq!(get("state").as_deref(), Some("xyz"));
    assert_eq!(get("iss").as_deref(), Some(ORIGIN));
    get("code").expect("a code")
}

async fn token(f: &Fixture, pairs: &[(&str, &str)]) -> Reply {
    let mut req = form("/oauth/token", &query(pairs));
    req.headers_mut().remove(header::ORIGIN);
    send(&f.app, req).await
}

#[tokio::test]
async fn keys_are_used_off_the_async_thread() {
    let watched = crate::auth::WatchedKeys::new();
    let f = setup_under("https://koan.test/", watched.keys.clone());

    let r = send(&f.app, form("/login", "username=alice&password=hunter2")).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    watched.assert_used_off_this_thread("signing in");
    let session = format!("koan_access={}", r.cookie("koan_access"));

    let asked = |uri: &str| {
        get(uri)
            .header(header::COOKIE, &session)
            .body(Body::empty())
            .unwrap()
    };
    let r = send(&f.app, asked("/albums")).await;
    assert_eq!(r.status, StatusCode::OK);
    watched.assert_used_off_this_thread("a page");

    let r = register(&f, CALLBACK).await;
    assert_eq!(r.status, StatusCode::CREATED);
    watched.assert_used_off_this_thread("registering a client");
    let client_id = json(&r)["client_id"].as_str().unwrap().to_owned();

    let challenge = challenge();
    let params = authorize_params(&client_id, &challenge);
    let uri = format!("/oauth/authorize?{}", query(&params));
    assert_eq!(send(&f.app, asked(&uri)).await.status, StatusCode::OK);
    watched.assert_used_off_this_thread("asking for approval");

    let mut approved = params.clone();
    approved.push(("decision", "allow"));
    let mut req = form("/oauth/authorize", &query(&approved));
    let cookie = HeaderValue::from_str(&session).unwrap();
    req.headers_mut().insert(header::COOKIE, cookie);
    let r = send(&f.app, req).await;
    assert!(r.location().starts_with(CALLBACK));
    watched.assert_used_off_this_thread("approving");

    let r = token(
        &f,
        &[
            ("grant_type", "authorization_code"),
            ("code", &code_of(r.location())),
            ("redirect_uri", CALLBACK),
            ("client_id", &client_id),
            ("code_verifier", VERIFIER),
            ("resource", "https://koan.test/mcp"),
        ],
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    watched.assert_used_off_this_thread("exchanging a code");
}

#[tokio::test]
async fn an_mcp_client_signs_in_and_refreshes() {
    let f = setup_at(true, Some("https://koan.test/"));
    let meta = send(
        &f.app,
        get("/.well-known/oauth-authorization-server")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(json(&meta)["issuer"], ORIGIN);
    let resource = send(
        &f.app,
        get(crate::ui::RESOURCE_METADATA)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(json(&resource)["resource"], "https://koan.test/mcp");

    let reg = register(&f, CALLBACK).await;
    assert_eq!(reg.status, StatusCode::CREATED);
    let client_id = json(&reg)["client_id"].as_str().unwrap().to_owned();
    let challenge = challenge();
    let params = authorize_params(&client_id, &challenge);
    let uri = format!("/oauth/authorize?{}", query(&params));

    // Signed out: through sign-in and back.
    let r = send(&f.app, get(&uri).body(Body::empty()).unwrap()).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert!(
        r.location()
            .starts_with("/auth/resume?next=%2Foauth%2Fauthorize")
    );

    let r = send(&f.app, authed(&f.state, &uri).body(Body::empty()).unwrap()).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(
        r.body
            .contains("Connect kōan to <span class=\"normal-case\">claude.ai</span>?"),
        "{}",
        r.body
    );
    let csp = r.headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
    assert!(csp.contains("form-action 'self' https://claude.ai"));
    assert!(csp.contains("frame-ancestors 'none'"));

    let r = approve(&f, &params, ORIGIN).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert!(r.location().starts_with(CALLBACK));
    let code = code_of(r.location());

    let exchange = [
        ("grant_type", "authorization_code"),
        ("code", code.as_str()),
        ("redirect_uri", CALLBACK),
        ("client_id", client_id.as_str()),
        ("code_verifier", VERIFIER),
        ("resource", "https://koan.test/mcp"),
    ];
    let r = token(&f, &exchange).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let t = json(&r);
    // Good at /mcp and nowhere else.
    let access = t["access_token"].as_str().unwrap();
    let claims = auth::validate_scoped_token(&f.state.keys, access, Some(auth::MCP_SCOPE)).unwrap();
    assert_eq!(claims.username, "alice");
    assert!(auth::validate_access_token(&f.state.keys, access).is_err());
    let r = send(
        &f.app,
        get("/albums")
            .header(header::COOKIE, format!("koan_access={access}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_ne!(r.status, StatusCode::OK);
    let refresh = t["refresh_token"].as_str().unwrap().to_owned();

    let r = token(
        &f,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh.as_str()),
            ("client_id", client_id.as_str()),
        ],
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let refreshed = json(&r)["access_token"].as_str().unwrap().to_owned();
    assert!(auth::validate_access_token(&f.state.keys, &refreshed).is_err());
    let rotated = json(&r)["refresh_token"].as_str().unwrap().to_owned();

    // The code again: refused, and the grant it made is revoked.
    let r = token(&f, &exchange).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = token(
        &f,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", rotated.as_str()),
        ],
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_redirect_uri_is_matched_as_registered_and_may_be_left_out() {
    let f = setup_at(true, Some(ORIGIN));
    // Re-serialised, this gains a trailing slash.
    let registered = "http://localhost:33418";
    let reg = register(&f, registered).await;
    let client_id = json(&reg)["client_id"].as_str().unwrap().to_owned();
    let challenge = challenge();
    for given in ["", registered] {
        let mut params = authorize_params(&client_id, &challenge);
        params[2] = ("redirect_uri", given);
        let uri = format!("/oauth/authorize?{}", query(&params));
        let r = send(&f.app, authed(&f.state, &uri).body(Body::empty()).unwrap()).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        let r = approve(&f, &params, ORIGIN).await;
        assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
        let code = code_of(r.location());
        let r = token(
            &f,
            &[
                ("grant_type", "authorization_code"),
                ("code", code.as_str()),
                ("redirect_uri", given),
                ("client_id", client_id.as_str()),
                ("code_verifier", VERIFIER),
            ],
        )
        .await;
        assert_eq!(r.status, StatusCode::OK, "{given:?}: {}", r.body);
    }
}

#[tokio::test]
async fn requests_that_do_not_hold_are_refused() {
    let f = setup_at(true, Some(ORIGIN));
    assert_eq!(
        register(&f, "http://evil.example/cb").await.status,
        StatusCode::BAD_REQUEST
    );
    let client_id = json(&register(&f, CALLBACK).await)["client_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let challenge = challenge();

    // Not this client's redirect, or not a client: a page, never a redirect.
    let mut params = authorize_params(&client_id, &challenge);
    params[2] = ("redirect_uri", "https://evil.example/cb");
    let uri = format!("/oauth/authorize?{}", query(&params));
    let r = send(&f.app, authed(&f.state, &uri).body(Body::empty()).unwrap()).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(!r.headers.contains_key(header::LOCATION));
    let uri = format!(
        "/oauth/authorize?{}",
        query(&authorize_params("forged", &challenge))
    );
    let r = send(&f.app, authed(&f.state, &uri).body(Body::empty()).unwrap()).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);

    // No PKCE: back to the client with an error.
    let mut params = authorize_params(&client_id, &challenge);
    params[4] = ("code_challenge_method", "plain");
    let uri = format!("/oauth/authorize?{}", query(&params));
    let r = send(&f.app, authed(&f.state, &uri).body(Body::empty()).unwrap()).await;
    assert!(r.location().contains("error=invalid_request"));

    // Another site's form.
    let params = authorize_params(&client_id, &challenge);
    let r = approve(&f, &params, "https://evil.example").await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);

    // A wrong verifier.
    let code = code_of(approve(&f, &params, ORIGIN).await.location());
    let r = token(
        &f,
        &[
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", CALLBACK),
            ("client_id", client_id.as_str()),
            ("code_verifier", "not-the-verifier"),
        ],
    )
    .await;
    assert_eq!(json(&r)["error"], "invalid_grant");

    // An unknown client is told to register again.
    let r = token(
        &f,
        &[
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("client_id", "forged"),
        ],
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert_eq!(json(&r)["error"], "invalid_client");
}

#[tokio::test]
async fn the_assistants_page_gives_the_address_once_there_is_one() {
    let f = setup_at(true, Some(ORIGIN));
    let r = send(
        &f.app,
        authed(&f.state, "/assistants").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(
        r.body.contains("value=\"https://koan.test/mcp\""),
        "{}",
        r.body
    );
    let f = setup(true);
    let r = send(
        &f.app,
        authed(&f.state, "/assistants").body(Body::empty()).unwrap(),
    )
    .await;
    assert!(
        r.body.contains("needs to know its own address"),
        "{}",
        r.body
    );
}

#[tokio::test]
async fn without_a_server_url_there_is_no_oauth() {
    let f = setup(true);
    for uri in [
        "/.well-known/oauth-authorization-server",
        crate::ui::RESOURCE_METADATA,
    ] {
        let r = send(&f.app, get(uri).body(Body::empty()).unwrap()).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND);
    }
    assert_eq!(register(&f, CALLBACK).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn under_a_path_the_metadata_is_also_where_rfc_8414_puts_it() {
    let f = setup_at(true, Some("https://koan.test/koan"));
    for uri in [
        "/.well-known/oauth-authorization-server",
        "/.well-known/oauth-authorization-server/koan",
    ] {
        let r = send(&f.app, get(uri).body(Body::empty()).unwrap()).await;
        assert_eq!(json(&r)["issuer"], "https://koan.test/koan", "{uri}");
        assert_eq!(
            json(&r)["token_endpoint"],
            "https://koan.test/koan/oauth/token"
        );
    }
    let r = send(
        &f.app,
        get("/.well-known/oauth-protected-resource/koan/mcp")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(json(&r)["resource"], "https://koan.test/koan/mcp");
}
