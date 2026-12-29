//! The web UI: sign in, browse the library and play it in the browser.
//!
//! Server-rendered pages on askamastar. What answers at an address is in the
//! file of [`routes`] named for it, and draws its templates in the folder of the
//! same name, inside what every page has around it ([`frame`]). `sdo` writes the
//! router from those files. A link or a form puts what it leads to in the place of
//! the page shown, so the player, which no page draws, plays on. Playback
//! happens in the browser, streaming from `/ui/stream`: a headless server has
//! no speakers.
//!
//! What changes on its own is a part of its page, read, drawn and sent again
//! alone ([`live`]). Markup comes from templates and the kit's components
//! alone, so every value is escaped exactly once, where a template writes it.
//!
//! Sign-in is kōan's own session: the same `HttpOnly` access and refresh
//! cookies the JSON login sets, so tokens never reach page script. The gate
//! accepts a valid access cookie; a page load without one goes through
//! `/auth/resume`, which spends the refresh cookie (scoped to `/auth`, so only
//! that route sees it) for fresh cookies, or on to the sign-in form
//! (`routes/_outside/`). The routes behind the gate are those in
//! `routes/_signed-in/`, and the admin's those in its `_shell/_admin/`, whose
//! layer refuses everyone else.

#[cfg(test)]
mod cost;
mod cx;
#[cfg(test)]
mod escaping;
#[cfg(test)]
mod fixture;
mod frame;
mod live;
mod oauth;
mod parts;
mod routes;
#[cfg(test)]
mod tests;

pub use oauth::RESOURCE_METADATA;
pub use routes::_outside::setup::SetupGate;
pub use routes::_outside::ui::ProxyAuth;
pub(crate) use routes::ui::assets::icons;

use std::sync::Arc;

use askamastar::{Address as _, RouterExt as _, Topics};
use axum::extract::{Request, State};
use axum::http::{Extensions, HeaderMap, HeaderValue, Method, StatusCode, Version, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use koan_core::auth::{self, Role};
use koan_core::db::pool::{Handle, Pool};
use koan_core::db::queries::gathered::GatheredKind;
use koan_core::gathered::GatheredError;
use tower_http::compression::CompressionLayer;
use tower_http::compression::predicate::{NotForContentType, Predicate, SizeAbove};

use self::routes::_outside::auth::Resume;
use self::routes::_outside::ui::{self as proxy, ProxyResume};
use self::routes::ui::assets;
use crate::auth::AuthUser;
use crate::auth::routes::AuthRouteState;
use crate::covers::Covers;
use crate::share::not_found;

/// Where a browser that opens `/mcp` is sent.
pub(crate) const ASSISTANTS: &str =
    <routes::_signed_in::_shell::assistants::Assistants as askamastar::Route>::PATH;

/// Whether anything can still be gathered about an artist or album:
/// `koan_core::gathered::may_come`.
pub(crate) type MayCome = fn(&Pool, GatheredKind, i64) -> Result<bool, GatheredError>;

#[derive(Clone)]
pub struct UiState {
    pool: Arc<Pool>,
    covers: Arc<Covers>,
    /// The codecs and genres the filters offer, with the `library_stamp` they
    /// were read at.
    options: Arc<std::sync::Mutex<Option<(u64, parts::browse::Options)>>>,
    auth: AuthRouteState,
    auth_enabled: bool,
    /// What `/setup` asks for, when `graphql.setup_wizard` lets it make the
    /// first admin.
    setup: Option<SetupGate>,
    /// `server.url`, the address invites point clients at.
    server_url: Option<String>,
    /// OAuth codes awaiting their token request.
    codes: oauth::Codes,
    /// `mcp.redirect_hosts`.
    redirect_hosts: Arc<Vec<String>>,
    /// `graphql.proxy_auth_header`, when an authenticating proxy is trusted.
    proxy_auth: Option<ProxyAuth>,
    /// GraphQL's background jobs, which a rescan started here joins.
    jobs: crate::graphql::jobs::JobRegistry,
    /// What changes on its own, for the parts of open pages that show it.
    topics: Topics<live::Topic>,
    may_come: MayCome,
    assets: Arc<assets::Assets>,
}

impl UiState {
    /// This server as WebAuthn knows it, from `server.url`: none without one,
    /// or for an address browsers allow no security keys on.
    fn relying_party(&self) -> Option<koan_auth::webauthn::RelyingParty> {
        koan_auth::webauthn::RelyingParty::from_url(self.server_url.as_deref()?, "kōan")
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn router(
    pool: Arc<Pool>,
    auth: AuthRouteState,
    auth_enabled: bool,
    setup: Option<SetupGate>,
    covers: Arc<Covers>,
    server_url: Option<String>,
    redirect_hosts: Vec<String>,
    proxy_auth: Option<ProxyAuth>,
    jobs: crate::graphql::jobs::JobRegistry,
    may_come: MayCome,
) -> axum::Router {
    let path = crate::base::path_of(server_url.as_deref());
    let ui = UiState {
        pool,
        covers,
        options: Arc::default(),
        auth,
        auth_enabled,
        setup,
        server_url,
        codes: oauth::Codes::default(),
        redirect_hosts: Arc::new(redirect_hosts),
        proxy_auth,
        jobs,
        topics: Topics::default(),
        may_come,
        assets: Arc::new(assets::Assets::under(&path)),
    };
    tokio::spawn(live::tell(&ui));
    app(ui)
}

/// What stands around the router that `sdo` writes: OAuth's own endpoints, the
/// icons, and what every answer is sent through.
fn app(state: UiState) -> axum::Router {
    let base = crate::base::path_of(state.server_url.as_deref());
    axum::Router::new()
        .merge(routes::router(&state))
        .merge(oauth::routes(&base))
        .datastar()
        // Where anything that wants an icon for this host looks first, before
        // reading a page: without it, a favicon service settles for the parent
        // domain's.
        .route(
            "/favicon.ico",
            get(|| async { crate::share::binary_asset("icon-192.png").ok_or_else(not_found) }),
        )
        .route(
            "/apple-touch-icon.png",
            get(|| async {
                crate::share::binary_asset("apple-touch-icon.png").ok_or_else(not_found)
            }),
        )
        // The events of an open page too: an encoder passes on what it has as
        // soon as there is nothing more for the moment. A stream keeps its
        // encoder for as long as the page is open, so this is gzip alone:
        // askamastar's reference has it at 0.3 MB for each, against 0.7 MB with
        // brotli and 1 MB with zstd, which a browser that takes all three would
        // be given. A body served by byte range is left alone, since a range of
        // a compressed body is not the range asked for.
        .layer(CompressionLayer::new().no_br().no_zstd().compress_when(
            SizeAbove::default().and(NotForContentType::IMAGES).and(
                |_: StatusCode, _: Version, headers: &HeaderMap, _: &Extensions| {
                    !headers.contains_key(header::ACCEPT_RANGES)
                },
            ),
        ))
        .with_state(state)
}

/// What is behind a session is kept by no cache, which would show it again
/// after signing out, and by no search engine.
async fn unstored(mut res: Response) -> Response {
    let headers = res.headers_mut();
    headers
        .entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-store"));
    headers.insert(
        "x-robots-tag",
        HeaderValue::from_static("noindex, nofollow"),
    );
    res
}

fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|c| c.trim().strip_prefix(name)?.strip_prefix('='))
}

/// A page the browser navigates to, rather than a request the page makes.
/// Only a navigation can follow a redirect to a sign-in page usefully; the
/// page's own requests are refused outright, and its script renews the
/// session or reloads.
fn is_navigation(req: &Request) -> bool {
    req.method() == Method::GET
        && !askama_datastar::is_datastar(req.headers())
        && !req.uri().path().starts_with("/ui/")
}

/// Let a signed-in user through; send a page load to resume its session, and
/// refuse anything else. Behind an authenticating proxy a session is good only
/// for the account the proxy names, so a browser whose proxy sign-in changed
/// hands over to the new account, and a header from the proxy that names no
/// one account lets no session through.
async fn gate(State(s): State<UiState>, mut req: Request, next: Next) -> Response {
    let user = if s.auth_enabled {
        let vouched = proxy::vouched(&s, req.headers(), req.extensions());
        if vouched == proxy::Vouch::Unusable {
            return proxy::unusable_header(&s);
        }
        let claims = cookie(req.headers(), "koan_access")
            .and_then(|t| auth::validate_access_token(&s.auth.public_pem, t).ok());
        match (claims, vouched) {
            (Some(claims), proxy::Vouch::Absent) => {
                crate::auth::current_user(&s.pool, claims).await
            }
            (Some(claims), proxy::Vouch::Named(name)) if name == claims.username => {
                crate::auth::current_user(&s.pool, claims).await
            }
            _ => None,
        }
    } else {
        Some(AuthUser::anonymous_admin())
    };
    match user {
        Some(user) => {
            req.extensions_mut().insert(user);
            next.run(req).await
        }
        None if is_navigation(&req) => {
            let here = req
                .uri()
                .path_and_query()
                .map_or("/", |p| p.as_str())
                .to_owned();
            let resume = if s.proxy_auth.is_some() {
                ProxyResume::at().next(here).redirect()
            } else {
                Resume::at().next(here).redirect()
            };
            ([(header::CACHE_CONTROL, "no-store")], resume).into_response()
        }
        None => (
            StatusCode::UNAUTHORIZED,
            [(header::CACHE_CONTROL, "no-store")],
            "signed out",
        )
            .into_response(),
    }
}

fn open(pool: &Pool) -> Option<Handle<'_>> {
    pool.get()
        .inspect_err(|e| log::error!("web UI: cannot open the database: {e}"))
        .ok()
}

/// A failed read as the page's empty or not-found state, logged where it
/// happened so that a broken database is not mistaken for a missing row.
pub(crate) trait Logged<T> {
    fn logged(self) -> Option<T>;
}

impl<T, E: std::fmt::Display> Logged<T> for Result<T, E> {
    #[track_caller]
    fn logged(self) -> Option<T> {
        let at = std::panic::Location::caller();
        self.inspect_err(|e| {
            log::error!("web UI: a read failed at {}:{}: {e}", at.file(), at.line())
        })
        .ok()
    }
}

/// An error from a library that writes its messages as clauses, as a
/// sentence: its first letter in capitals and a full stop after it.
fn capitalised(message: &str) -> String {
    let mut chars = message.chars();
    chars.next().map_or_else(String::new, |c| {
        format!("{}{}.", c.to_uppercase(), chars.as_str())
    })
}

/// Who may change the server rather than only listen to it.
fn is_admin(user: &AuthUser) -> bool {
    user.role == Role::Admin
}

/// Who may favourite, share and keep playlists.
fn may_edit(user: &AuthUser) -> bool {
    user.role.has_permission(Role::User)
}
