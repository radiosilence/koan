//! The web UI: sign in, browse the library and play it in the browser.
//!
//! Server-rendered HTML patched over server-sent events by Datastar. Each
//! page is a module under [`page`], named as the nav names it and drawn by
//! its own templates under `templates/<page>/` inside the shell
//! ([`layout`]). A link or form that stays in the UI loads its page in
//! place: the server answers with the page's body morphed into `main`, so
//! the shell, and the player in it, stays. Playback happens in the browser,
//! streaming from `/ui/stream`: a headless server has no speakers.
//!
//! What changes on its own is a part of its page, read, drawn and sent again
//! alone ([`live`]). Markup comes from templates and the kit's components alone, so
//! every value is escaped exactly once, where a template writes it; every
//! address comes from [`paths`].
//!
//! Sign-in is koan's own session: the same `HttpOnly` access and refresh
//! cookies the JSON login sets, so tokens never reach page script. The gate
//! accepts a valid access cookie; a page load without one goes through
//! `/auth/resume`, which spends the refresh cookie (scoped to `/auth`, so only
//! that route sees it) for fresh cookies, or on to the sign-in form. The
//! routes behind the gate are declared in [`routes`]; the admin's behind one
//! more layer that refuses everyone else.

mod assets;
#[cfg(test)]
mod cost;
mod cx;
#[cfg(test)]
mod escaping;
#[cfg(test)]
mod fixture;
mod frame;
mod live;
mod media;
mod oauth;
mod page;
mod parts;
pub(crate) mod paths;
mod sign_in;

pub(crate) use assets::icons;
pub use oauth::RESOURCE_METADATA;
pub use sign_in::proxy::ProxyAuth;
pub use sign_in::setup::SetupGate;

use std::sync::Arc;

use askamastar::{RouterExt as _, Topics};
use axum::extract::{Request, State};
use axum::http::{Extensions, HeaderMap, HeaderValue, Method, StatusCode, Version, header};
use axum::middleware::{Next, from_fn, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use koan_core::auth::{self, Role};
use koan_core::db::pool::{Handle, Pool};
use tower_http::compression::CompressionLayer;
use tower_http::compression::predicate::{NotForContentType, Predicate, SizeAbove};

use crate::auth::AuthUser;
use crate::auth::routes::AuthRouteState;
use crate::covers::Covers;
use crate::html::Html;
use crate::share::not_found;

/// Where a browser that opens `/mcp` is sent.
pub(crate) const ASSISTANTS: &str = <page::assistants::Assistants as askamastar::Route>::PATH;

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
    assets: Arc<assets::Assets>,
}

impl UiState {
    /// This server as WebAuthn knows it, from `server.url`: none without one,
    /// or for an address browsers allow no security keys on.
    fn relying_party(&self) -> Option<koan_auth::webauthn::RelyingParty> {
        koan_auth::webauthn::RelyingParty::from_url(self.server_url.as_deref()?, "kōan")
    }

    /// What pages name as `<base href>`; see `crate::base`.
    fn base(&self) -> String {
        crate::base::href(self.server_url.as_deref())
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
        assets: Arc::new(assets::Assets::under(&path)),
    };
    tokio::spawn(live::tell(&ui));
    routes(ui)
}

/// Every route the UI answers, in one place: the pages, each in the module
/// named after it, and the actions they post to, which are handlers in the
/// same module. The admin's routes sit behind [`admin_only`] as well as the
/// gate, so a route added to them is refused to everyone else by
/// construction.
fn routes(state: UiState) -> axum::Router {
    use page::{
        account, album, albums, artist, artists, assistants, favourites, history, library,
        playlist, playlists, properties, queue, recently_played, scrobbling, search, tracks, users,
    };
    use paths as p;

    let pages = axum::Router::new()
        .page::<albums::Home>()
        .page::<albums::Albums>()
        .page::<album::Album>()
        .page::<artists::Artists>()
        .page::<artist::Artist>()
        .page::<tracks::Tracks>()
        .page::<properties::Properties>()
        .page::<playlists::Playlists>()
        .page::<playlist::Playlist>()
        .page::<search::Search>()
        .page::<library::Library>()
        .page::<recently_played::RecentlyPlayed>()
        .page::<favourites::Favourites>()
        .page::<queue::Queue>()
        .page::<history::History>()
        .page::<assistants::Assistants>()
        .handle(assistants::moved)
        .page::<account::Account>()
        .handle(account::moved)
        .page::<scrobbling::Scrobbling>()
        .page::<scrobbling::ConnectLastfm>()
        .page::<scrobbling::LastfmReturn>();
    let actions = axum::Router::new()
        // Library pages
        .handle(album::share)
        .handle(album::share_track)
        .handle(artist::share)
        .handle(parts::heart::toggle)
        .handle(queue::draw)
        .handle(history::forget)
        // Account
        .handle(account::keys::create)
        .handle(account::keys::revoke)
        .handle(account::app_passwords::create)
        .handle(account::app_passwords::revoke)
        .handle(account::two_step::begin_totp)
        .handle(account::two_step::confirm_totp)
        .handle(account::two_step::remove_totp)
        .handle(account::two_step::keys::begin)
        .handle(account::two_step::keys::add)
        .handle(account::two_step::remove_key)
        .handle(account::two_step::new_codes)
        // Scrobbling
        .handle(scrobbling::connect)
        .handle(scrobbling::disconnect)
        .handle(scrobbling::disconnect_lastfm);
    let admin = axum::Router::new()
        .page::<users::Users>()
        .handle(users::create)
        .handle(users::set_role)
        .handle(users::delete)
        .handle(users::turn_off_two_step)
        .handle(users::invites::reissue)
        .handle(users::invites::reset)
        .handle(users::password::ask)
        .handle(users::password::set)
        .handle(library::rescan::start)
        .handle(library::caches::clear)
        .handle(library::caches::warm)
        .layer(from_fn(admin_only));
    let gated = pages
        .merge(actions)
        .merge(admin)
        .layer(axum::middleware::map_response(unstored))
        .layer(askama_datastar::SecurityHeaders::new(&state.assets.csp()))
        // The player's audio and covers
        .handle(media::audio)
        .handle(media::cover)
        .handle(media::picture)
        .layer(from_fn_with_state(state.clone(), gate));
    let base = crate::base::path_of(state.server_url.as_deref());
    axum::Router::new()
        .merge(gated)
        .merge(sign_in::routes(&state))
        .merge(oauth::routes(&base))
        .handle(assets::serve)
        .datastar()
        // Where anything that wants an icon for this host looks first, before
        // reading a page: without it, a favicon service settles for the parent
        // domain's.
        .route(
            p::FAVICON,
            get(|| async { crate::share::binary_asset("icon-192.png").ok_or_else(not_found) }),
        )
        .route(
            p::TOUCH_ICON,
            get(|| async {
                crate::share::binary_asset("apple-touch-icon.png").ok_or_else(not_found)
            }),
        )
        // The events of an open page too: an encoder passes on what it has as
        // soon as there is nothing more for the moment. A body served by byte
        // range is left alone, since a range of a compressed body is not the
        // range asked for.
        .layer(CompressionLayer::new().compress_when(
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

/// The admin's routes: refused to every other account, with nothing drawn.
async fn admin_only(req: Request, next: Next) -> Response {
    match req.extensions().get::<AuthUser>() {
        Some(user) if user.role == Role::Admin => next.run(req).await,
        _ => (StatusCode::FORBIDDEN, "admins only").into_response(),
    }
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
        let vouched = sign_in::proxy::vouched(&s, req.headers(), req.extensions());
        if vouched == sign_in::proxy::Vouch::Unusable {
            return sign_in::proxy::unusable_header(&s);
        }
        let claims = cookie(req.headers(), "koan_access")
            .and_then(|t| auth::validate_access_token(&s.auth.public_pem, t).ok());
        match (claims, vouched) {
            (Some(claims), sign_in::proxy::Vouch::Absent) => {
                crate::auth::current_user(&s.pool, claims).await
            }
            (Some(claims), sign_in::proxy::Vouch::Named(name)) if name == claims.username => {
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
                paths::PROXY_RESUME
            } else {
                paths::RESUME
            };
            see_other(&format!("{resume}?next={}", encode(&here)))
        }
        None => (
            StatusCode::UNAUTHORIZED,
            [(header::CACHE_CONTROL, "no-store")],
            "signed out",
        )
            .into_response(),
    }
}

fn encode(s: &str) -> String {
    form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

fn see_other(location: &str) -> Response {
    (
        StatusCode::SEE_OTHER,
        [
            (header::LOCATION, location),
            (header::CACHE_CONTROL, "no-store"),
        ],
    )
        .into_response()
}

/// A whole HTML document with the UI's security headers and `policy`.
fn document_with(status: StatusCode, body: &Html, policy: HeaderValue) -> Response {
    let mut resp = (status, body.as_str().to_owned()).into_response();
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::VARY, HeaderValue::from_static("datastar-request"));
    h.insert(header::CONTENT_SECURITY_POLICY, policy);
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(
        "x-robots-tag",
        HeaderValue::from_static("noindex, nofollow"),
    );
    resp
}

/// A whole HTML document under every page's policy.
fn document(s: &UiState, status: StatusCode, body: &Html) -> Response {
    document_with(status, body, page_csp(s).header_value())
}

/// Every page's policy, and the page's own origin for the `<base href>` it
/// links from.
fn page_csp(s: &UiState) -> askama_datastar::Csp {
    s.assets.csp().allow("base-uri", "'self'")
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
