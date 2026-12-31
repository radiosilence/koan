//! OAuth's consent page: whether to let an assistant reach `/mcp` as the
//! account signed in. The client is named by the host it returns to, since a
//! client may give itself any name.

use askamastar::{get, post, view};
use axum::extract::{Form, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Extension, response};
use koan_auth::oauth::{Authorizing, Server};
use koan_kit_web as kit;

use crate::auth::AuthUser;
use crate::share::{blocking, not_found};
use crate::ui::UiState;
use crate::ui::oauth::{AuthorizeParams, abilities, server};
use crate::ui::routes::_outside::Frame;
use crate::ui::routes::_outside::auth::SignOut;

/// Where an app sends whoever is to approve it. It carries the request in the
/// parameters OAuth gives it, which are read beside it.
#[get("/oauth/authorize")]
pub struct Authorize;

/// Why an authorization request is not answered.
#[view("_outside/_approvals/oauth/authorize/-refused.html")]
struct Refused {
    frame: Frame,
    why: &'static str,
}

#[view("_outside/_approvals/oauth/authorize/page.html")]
struct Consent {
    frame: Frame,
    host: String,
    name: String,
    abilities: &'static str,
    user: String,
    /// The request, which the approval carries on.
    q: AuthorizeParams,
}

impl Consent {
    fn allow(&self) -> kit::Button<'static> {
        kit::Button::primary("Allow")
            .named("decision", "allow")
            .submit()
    }

    fn deny(&self) -> kit::Button<'static> {
        kit::Button::quiet("Deny")
            .named("decision", "deny")
            .submit()
    }

    fn not_me(&self) -> kit::Button<'static> {
        kit::Button::quiet(format!("Not {}? Sign out", self.user)).submit()
    }

    /// Back here, after signing in as someone else.
    fn here(&self) -> String {
        format!("{}?{}", Authorize::at(), self.q.query())
    }
}

/// An authorization request this server will answer, or the answer it gets
/// instead. That is a page saying why, never a redirect, until the client and
/// its redirect URI hold, or this would bounce people to any address.
async fn check(s: &UiState, q: &AuthorizeParams) -> response::Result<(Server, Authorizing)> {
    let server = server(s).ok_or_else(not_found)?;
    let checked = {
        let (keys, server, q) = (s.auth.keys.clone(), server.clone(), q.clone());
        blocking(move || Some(server.check(&keys, &q))).await
    };
    let to = checked.ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;
    let to = to.map_err(|why| {
        let frame = Frame::new(s, "Cannot connect");
        (StatusCode::BAD_REQUEST, Refused { frame, why })
    })?;
    if let Some((error, why)) = server.request_error(q) {
        let said = [("error", error), ("error_description", why)];
        return Err(Redirect::to(&server.answer(&to.to, q, &said)).into());
    }
    Ok((server, to))
}

/// Where the page posts the answer, with the same parameters.
#[post("/oauth/authorize")]
pub struct Settle;

pub async fn ask(
    _: Authorize,
    State(s): State<UiState>,
    Extension(user): Extension<AuthUser>,
    Query(q): Query<AuthorizeParams>,
) -> response::Result<Response> {
    let (_, to) = check(&s, &q).await?;
    // The approval answers with a redirect to the client, which a browser
    // holds the form's `form-action` to as well.
    let policy = s.assets.csp();
    let policy = policy.allow("form-action", to.to.origin().ascii_serialization());
    let page = Consent {
        frame: Frame::new(&s, "Connect an app"),
        host: to.to.host_str().unwrap_or_default().to_owned(),
        name: to.client.client_name,
        abilities: abilities(&user),
        user: user.username,
        q,
    };
    let headers = [
        (header::CONTENT_SECURITY_POLICY, policy.header_value()),
        (header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY")),
    ];
    Ok((headers, page).into_response())
}

pub async fn settle(
    _: Settle,
    State(s): State<UiState>,
    Extension(user): Extension<AuthUser>,
    Form(q): Form<AuthorizeParams>,
) -> response::Result<Redirect> {
    let (server, to) = check(&s, &q).await?;
    let answer = |pair| Redirect::to(&server.answer(&to.to, &q, &[pair]));
    if q.decision != "allow" {
        return Ok(answer(("error", "access_denied")));
    }
    let code = s.codes.issue(&q, &to, user.user_id);
    let code = code.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(answer(("code", &code)))
}
