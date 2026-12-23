//! Every address the UI answers, in one place: the route patterns the router
//! declares (the constants), and the functions that write an address for a
//! page or a template (relative, since pages link from their `<base href>`,
//! the base path a proxy may put the UI under). Nothing else spells an
//! address: a template or script that needs one reads it from here, through
//! the page that writes it into a `data-` attribute.

// Pages
pub(crate) const HOME: &str = "/";

// Icons
pub(crate) const FAVICON: &str = "/favicon.ico";
pub(crate) const TOUCH_ICON: &str = "/apple-touch-icon.png";

// Signing in
pub(crate) const LOGIN: &str = "/login";
pub(crate) const LOGIN_SECOND: &str = "/login/second";
pub(crate) const LOGIN_PASSKEY: &str = "/login/passkey";
pub(crate) const LOGIN_PASSKEY_CHALLENGE: &str = "/login/passkey/challenge";
pub(crate) const SETUP: &str = "/setup";
pub(crate) const RESUME: &str = "/auth/resume";
/// Where a page load goes for a session when an authenticating proxy is
/// trusted. A UI path, so the proxy covers it: the paths operators exempt
/// from the proxy (`/auth/login`, `/oauth/token`…) never read the header, and
/// a client's own header reaching them through an exemption signs in no one.
pub(crate) const PROXY_RESUME: &str = "/ui/resume";
pub(crate) const PAIR: &str = "/pair";
pub(crate) const PAIRING: &str = "/pair/{pair}";
pub(crate) const PAIR_APPROVE: &str = "/pair/{pair}/approve";
pub(crate) const PAIR_DECLINE: &str = "/pair/{pair}/decline";

// OAuth
pub(crate) const AUTHORIZE: &str = "/oauth/authorize";
pub(crate) const REGISTER: &str = "/oauth/register";
pub(crate) const TOKEN: &str = "/oauth/token";
pub(crate) const PROTECTED_RESOURCE: &str = "/.well-known/oauth-protected-resource";
pub(crate) const AUTHORIZATION_SERVER: &str = "/.well-known/oauth-authorization-server";

/// A route's address as a page links it: relative, from the `<base href>`.
fn rel(route: &str) -> &str {
    match route.trim_start_matches('/') {
        "" => "./",
        r => r,
    }
}

/// `route` with its one `{…}` parameter filled.
fn fill(route: &str, value: impl std::fmt::Display) -> String {
    let (head, rest) = route.split_once('{').expect("a route with a parameter");
    let (_, tail) = rest.split_once('}').expect("a closed parameter");
    format!("{}{value}{tail}", rel(head))
}

pub(crate) fn login() -> &'static str {
    rel(LOGIN)
}
pub(crate) fn login_second() -> &'static str {
    rel(LOGIN_SECOND)
}
pub(crate) fn login_passkey() -> &'static str {
    rel(LOGIN_PASSKEY)
}
pub(crate) fn login_passkey_challenge() -> &'static str {
    rel(LOGIN_PASSKEY_CHALLENGE)
}
pub(crate) fn setup() -> &'static str {
    rel(SETUP)
}
pub(crate) fn pair() -> &'static str {
    rel(PAIR)
}
pub(crate) fn pairing(pair: &str) -> String {
    fill(PAIRING, encode(pair))
}
pub(crate) fn pair_approve(pair: &str) -> String {
    fill(PAIR_APPROVE, encode(pair))
}
pub(crate) fn pair_decline(pair: &str) -> String {
    fill(PAIR_DECLINE, encode(pair))
}
pub(crate) fn authorize() -> &'static str {
    rel(AUTHORIZE)
}

/// One path segment, percent-encoded.
fn encode(segment: &str) -> String {
    form_urlencoded::byte_serialize(segment.as_bytes()).collect()
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    /// Every address the functions write reaches the route it is for: a
    /// misspelt address fails here rather than as a dead link.
    #[tokio::test]
    async fn every_address_matches_its_route() {
        use super::*;
        let written: Vec<(&str, String)> = vec![
            (LOGIN, login().into()),
            (LOGIN_SECOND, login_second().into()),
            (LOGIN_PASSKEY, login_passkey().into()),
            (LOGIN_PASSKEY_CHALLENGE, login_passkey_challenge().into()),
            (SETUP, setup().into()),
            (PAIR, pair().into()),
            (PAIRING, pairing("AB-12")),
            (PAIR_APPROVE, pair_approve("AB-12")),
            (PAIR_DECLINE, pair_decline("AB-12")),
            (AUTHORIZE, authorize().into()),
        ];
        let mut router = axum::Router::new();
        let mut routes: Vec<&str> = written.iter().map(|(r, _)| *r).collect();
        routes.sort_unstable();
        routes.dedup();
        for route in routes {
            router = router.route(route, axum::routing::any(move || async move { route }));
        }
        for (route, address) in written {
            assert!(!address.starts_with('/'), "{address} is relative");
            let uri = format!("/{}", address.trim_start_matches("./"));
            let res = router
                .clone()
                .oneshot(Request::get(&uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            let body = axum::body::to_bytes(res.into_body(), 1024).await.unwrap();
            assert_eq!(body, route.as_bytes(), "{uri} reaches {route}");
        }
    }
}
