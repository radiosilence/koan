//! Serving under a path: `https://host/koan` rather than a host of its own.
//!
//! The path is `server.url`'s. The routes are nested at it, so handlers are
//! written as if there were none. A proxy may forward the path or strip it;
//! [`edge`] puts it on a request that lacks it, and on what a response names
//! by path: its `Location` and its cookies' `Path`.
//!
//! An app's server reads its address as asked, since the app changes it as it
//! runs. Its routes stay at the root, and [`edge`] takes the path off instead.

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, Uri, header};
use axum::middleware::Next;
use axum::response::Response;

use crate::ServerUrl;

/// The path part of a server address, without its trailing slash: `/koan`
/// for `https://host/koan/`, empty for a server at the root.
pub(crate) fn path_of(url: Option<&str>) -> String {
    let Some(url) = url else {
        return String::new();
    };
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    match rest.find('/') {
        Some(at) => rest[at..].trim_end_matches('/').to_owned(),
        None => String::new(),
    }
}

/// `routes` at `path`, or at the root where that is empty.
pub(crate) fn at(path: &str, routes: Router) -> Router {
    if path.is_empty() {
        routes
    } else {
        Router::new().nest(path, routes)
    }
}

/// What a page's `<base href>` names: the base path with its slash.
pub(crate) fn href(url: Option<&str>) -> String {
    format!("{}/", path_of(url))
}

/// The first segments of the routes. A base path starting with one would be
/// ambiguous through a proxy that strips it: `/library/scan` could be the
/// scan route, or the library page under `/library`.
const ROUTES: &[&str] = &[
    ".well-known",
    "account",
    "album",
    "albums",
    "apple-touch-icon.png",
    "artist",
    "artists",
    "assistants",
    "auth",
    "connect",
    "datastar.js",
    "favicon.ico",
    "favourite",
    "favourites",
    "graphql",
    "history",
    "keys",
    "library",
    "login",
    "mcp",
    "oauth",
    "pair",
    "playlist",
    "playlists",
    "queue",
    "recent",
    "rest",
    "scrobbling",
    "search",
    "setup",
    "share",
    "track",
    "tracks",
    "ui",
    "users",
];

/// Why a server cannot be served under `url`'s path, if it cannot.
pub(crate) fn problem(url: &str) -> Option<String> {
    let path = path_of(Some(url));
    if !path
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"/-._~".contains(&b))
    {
        return Some(format!(
            "the path {path:?} may use only letters, digits, '/', '-', '.', '_' and '~'"
        ));
    }
    let first = path.trim_start_matches('/').split('/').next().unwrap_or("");
    ROUTES.contains(&first).then(|| {
        format!("the path {path:?} begins with /{first}, which is one of kōan's own routes")
    })
}

/// The base path the edge works with: read once from an address fixed at
/// start, or as asked for an app's server, which changes it as it runs.
#[derive(Clone)]
pub(crate) enum Base {
    Fixed(std::sync::Arc<str>),
    Live,
}

impl Base {
    pub(crate) fn of(url: &ServerUrl) -> Self {
        match url {
            ServerUrl::Fixed(url) => Self::Fixed(path_of(url.as_deref()).into()),
            ServerUrl::Live => Self::Live,
        }
    }
}

/// Wraps the whole router, outside routing, so that a request reaches the same
/// route with the base path or without.
pub(crate) async fn edge(State(base): State<Base>, mut req: Request, next: Next) -> Response {
    let (path, change): (_, fn(&Uri, &str) -> Option<Uri>) = match base {
        Base::Fixed(path) => (path, add),
        Base::Live => (path_of(ServerUrl::Live.get().as_deref()).into(), strip),
    };
    if path.is_empty() {
        return next.run(req).await;
    }
    if let Some(uri) = change(req.uri(), &path) {
        *req.uri_mut() = uri;
    }
    let mut response = next.run(req).await;
    restore(&mut response, &path);
    response
}

/// What is left of `address` after `base`, or `None` where it is not under it.
fn beneath<'a>(address: &'a str, base: &str) -> Option<&'a str> {
    let rest = address.strip_prefix(base)?;
    (rest.is_empty() || rest.starts_with(['/', '?'])).then_some(rest)
}

/// The request's address with `base`, or `None` when it has it already.
fn add(uri: &Uri, base: &str) -> Option<Uri> {
    match beneath(uri.path(), base) {
        Some(_) => None,
        None => with_path(uri, &format!("{base}{}", uri.path())),
    }
}

/// The request's address without `base`, or `None` when it lacks it.
fn strip(uri: &Uri, base: &str) -> Option<Uri> {
    match beneath(uri.path(), base)? {
        "" => with_path(uri, "/"),
        path => with_path(uri, path),
    }
}

fn with_path(uri: &Uri, path: &str) -> Option<Uri> {
    let mut parts = uri.clone().into_parts();
    let path_and_query = match uri.query() {
        Some(q) => format!("{path}?{q}"),
        None => path.to_owned(),
    };
    parts.path_and_query = Some(path_and_query.parse().ok()?);
    Uri::from_parts(parts).ok()
}

/// Puts `base` on what `response` names by path, but for a `Location` written
/// with it.
fn restore(response: &mut Response, base: &str) {
    let headers = response.headers_mut();
    if let Some(location) = headers.get(header::LOCATION).and_then(|v| v.to_str().ok())
        && location.starts_with('/')
        && !location.starts_with("//")
        && beneath(location, base).is_none()
        && let Ok(v) = HeaderValue::from_str(&format!("{base}{location}"))
    {
        headers.insert(header::LOCATION, v);
    }
    let cookies: Vec<HeaderValue> = headers
        .get_all(header::SET_COOKIE)
        .iter()
        .flat_map(|v| {
            let Some(c) = v.to_str().ok() else {
                return vec![v.clone()];
            };
            let scoped = HeaderValue::from_str(&cookie_path(c, base)).unwrap_or_else(|_| v.clone());
            // A cookie cleared is cleared at the root too, where a server
            // that once had no path left it, and where it would still be sent.
            if c.to_ascii_lowercase().contains("max-age=0") {
                vec![scoped, v.clone()]
            } else {
                vec![scoped]
            }
        })
        .collect();
    if !cookies.is_empty() {
        headers.remove(header::SET_COOKIE);
        for c in cookies {
            headers.append(header::SET_COOKIE, c);
        }
    }
}

/// A cookie scoped to `/auth` becomes one scoped to `/koan/auth`; one scoped
/// to the root, to `/koan`, which matches `/koan` and everything under it.
fn cookie_path(cookie: &str, base: &str) -> String {
    cookie
        .split(';')
        .map(|attr| {
            let trimmed = attr.trim_start();
            match trimmed.get(..5) {
                Some(name) if name.eq_ignore_ascii_case("path=") => {
                    let path = &trimmed[5..];
                    let lead = &attr[..attr.len() - trimmed.len()];
                    match path {
                        "/" => format!("{lead}Path={base}"),
                        p if p.starts_with('/') => format!("{lead}Path={base}{p}"),
                        p => format!("{lead}Path={p}"),
                    }
                }
                _ => attr.to_owned(),
            }
        })
        .collect::<Vec<_>>()
        .join(";")
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::routing::get;
    use tower::ServiceExt;

    #[test]
    fn the_path_comes_from_the_address() {
        assert_eq!(path_of(None), "");
        assert_eq!(path_of(Some("https://host")), "");
        assert_eq!(path_of(Some("https://host/")), "");
        assert_eq!(path_of(Some("https://host/koan")), "/koan");
        assert_eq!(path_of(Some("https://host/koan/")), "/koan");
        assert_eq!(path_of(Some("https://host:8443/a/b?x=1")), "/a/b");
        assert_eq!(href(Some("https://host")), "/");
        assert_eq!(href(Some("https://host/koan")), "/koan/");
    }

    #[test]
    fn a_path_that_routes_could_mistake_is_refused() {
        assert_eq!(problem("https://host"), None);
        assert_eq!(problem("https://host/koan/music"), None);
        assert!(problem("https://host/library").is_some());
        assert!(problem("https://host/ui/koan").is_some());
        assert!(problem("https://host/{koan}").is_some());
        assert!(problem("https://host/music/*x").is_some());
    }

    #[tokio::test]
    async fn a_cleared_cookie_is_cleared_at_the_root_too() {
        let mut r = Response::new(axum::body::Body::empty());
        r.headers_mut().append(
            header::SET_COOKIE,
            HeaderValue::from_static("a=; Path=/; Max-Age=0"),
        );
        restore(&mut r, "/koan");
        let set: Vec<_> = r.headers().get_all(header::SET_COOKIE).iter().collect();
        assert_eq!(set, ["a=; Path=/koan; Max-Age=0", "a=; Path=/; Max-Age=0"]);
    }

    #[test]
    fn cookies_are_scoped_under_the_path() {
        assert_eq!(
            cookie_path("r=1; HttpOnly; Path=/auth; Max-Age=3", "/koan"),
            "r=1; HttpOnly; Path=/koan/auth; Max-Age=3"
        );
        assert_eq!(cookie_path("s=1; Path=/", "/koan"), "s=1; Path=/koan");
        assert_eq!(cookie_path("s=1; Secure", "/koan"), "s=1; Secure");
    }

    fn routes() -> Router {
        Router::new()
            .route("/", get(|| async { "root" }))
            .route(
                "/go",
                get(|uri: Uri| async move {
                    (
                        axum::http::StatusCode::SEE_OTHER,
                        [
                            (header::LOCATION, "/login?next=/go".to_owned()),
                            (header::SET_COOKIE, "a=1; Path=/auth".to_owned()),
                        ],
                        uri.to_string(),
                    )
                }),
            )
            .route(
                "/written",
                get(|| async { axum::response::Redirect::to("/koan/go?x=1") }),
            )
    }

    async fn call(base: &str, path: &str) -> Response {
        let url = ServerUrl::Fixed(Some(format!("https://host{base}")));
        let wrapped = tower::Layer::layer(
            &axum::middleware::from_fn_with_state(Base::of(&url), edge),
            at(base, routes()),
        );
        wrapped
            .oneshot(Request::get(path).body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    async fn text(r: Response) -> String {
        let bytes = axum::body::to_bytes(r.into_body(), usize::MAX)
            .await
            .unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn a_forwarded_path_and_a_stripped_one_reach_the_same_route() {
        for path in ["/koan/go?x=1", "/go?x=1"] {
            let r = call("/koan", path).await;
            assert_eq!(r.headers()[header::LOCATION], "/koan/login?next=/go");
            assert_eq!(r.headers()[header::SET_COOKIE], "a=1; Path=/koan/auth");
            assert_eq!(text(r).await, "/go?x=1");
        }
        assert_eq!(text(call("/koan", "/koan").await).await, "root");
    }

    #[tokio::test]
    async fn a_location_written_with_the_path_keeps_it_once() {
        let r = call("/koan", "/written").await;
        assert_eq!(r.headers()[header::LOCATION], "/koan/go?x=1");
    }

    #[tokio::test]
    async fn a_neighbouring_path_is_not_taken_for_the_base() {
        let r = call("/koan", "/koanx/go").await;
        assert_eq!(r.status(), axum::http::StatusCode::NOT_FOUND);
    }

    #[test]
    fn an_apps_server_takes_the_path_off() {
        let off = |path: &str| strip(&path.parse().unwrap(), "/koan").map(|uri| uri.to_string());
        assert_eq!(off("/koan/go?x=1").as_deref(), Some("/go?x=1"));
        assert_eq!(off("/koan?x=1").as_deref(), Some("/?x=1"));
        assert_eq!(off("/go"), None);
        assert_eq!(off("/koanx/go"), None);
    }

    #[tokio::test]
    async fn at_the_root_nothing_changes() {
        let r = call("", "/go").await;
        assert_eq!(r.headers()[header::LOCATION], "/login?next=/go");
        assert_eq!(r.headers()[header::SET_COOKIE], "a=1; Path=/auth");
    }
}
