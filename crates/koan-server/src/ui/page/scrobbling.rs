//! Scrobbling: the account's plays sent on to ListenBrainz, connected with a
//! user token, or to Last.fm, connected through Last.fm's own sign-in; what
//! is still waiting to be sent; disconnecting.

use askamastar::{Address as _, Page, Said, get, post, said, view};
use axum::response::{Redirect, Result};
use koan_core::db::queries::scrobbling::{self, LASTFM, LISTENBRAINZ, ScrobbleService};
use koan_core::scrobbling::lastfm::{self, LastfmError};
use koan_core::scrobbling::{ConnectError, check_listenbrainz_token, connect_listenbrainz};
use koan_kit_web as kit;

use super::Section;
use crate::share::blocking;
use crate::ui::cx::{Cx, Failed};
use crate::ui::frame::Frame;
use crate::ui::parts::{count, day};

const NO_ACCOUNTS: &str = "Scrobbling belongs to accounts, and this server runs without sign-in.";

#[get("/scrobbling")]
pub(in crate::ui) struct Scrobbling;

#[view("scrobbling/page.html")]
pub(in crate::ui) struct ScrobblingPage {
    frame: Frame,
    /// Absent on a server without sign-in, which has no accounts.
    services: Option<Services>,
}

/// The account's connections.
struct Services {
    listenbrainz: Option<ScrobbleService>,
    lastfm: Option<ScrobbleService>,
    /// Whether Last.fm can be offered: it needs the address it sends a person
    /// back to.
    has_lastfm: bool,
    /// Why Last.fm was not connected.
    problem: Option<LastfmError>,
}

impl Page for Scrobbling {
    type Cx = Cx;
    type View = ScrobblingPage;

    async fn load(&self, cx: &Cx) -> Result<ScrobblingPage> {
        let is_nowhere = lastfm::configured() && cx.ui.server_url.is_none();
        page(cx, is_nowhere.then_some(LastfmError::NoServerUrl)).await
    }
}

async fn page(cx: &Cx, problem: Option<LastfmError>) -> Result<ScrobblingPage> {
    let services = if cx.ui.auth_enabled {
        let read = cx.read(Section::Account, move |conn, cx| {
            Ok(Services {
                listenbrainz: scrobbling::service(conn, cx.user.user_id, LISTENBRAINZ)?,
                lastfm: scrobbling::service(conn, cx.user.user_id, LASTFM)?,
                has_lastfm: lastfm::configured() && cx.ui.server_url.is_some(),
                problem,
            })
        });
        Some(read.await?)
    } else {
        None
    };
    Ok(ScrobblingPage {
        frame: Frame::of(cx, Section::Account, "Scrobbling"),
        services,
    })
}

impl ScrobblingPage {
    fn token(&self) -> kit::Input<'static> {
        kit::Input::password(Connect::LBTOKEN)
            .placeholder("User token")
            .label("ListenBrainz user token")
            .autocomplete("off")
            .required()
            .class("flex-1")
    }

    fn since(&self, s: &ScrobbleService) -> String {
        day(s.connected_at)
    }

    /// A connection's state, in its tone: its last error, or how many plays
    /// are still to send. Nothing while every play has been sent.
    fn state(&self, s: &ScrobbleService) -> Option<kit::Status<'static>> {
        match &s.error {
            Some(e) => Some(kit::Status::bad(e.clone())),
            None if s.pending > 0 => Some(kit::Status::wait(format!(
                "{} waiting to be sent",
                count(s.pending.unsigned_abs(), "play", "plays")
            ))),
            None => None,
        }
    }
}

/// Sends the person to Last.fm to approve kōan. Where that cannot be done, it
/// is the page saying why.
#[get("/scrobbling/lastfm/connect")]
pub(in crate::ui) struct ConnectLastfm;

impl Page for ConnectLastfm {
    type Cx = Cx;
    type View = ScrobblingPage;

    async fn load(&self, cx: &Cx) -> Result<ScrobblingPage> {
        let begun = begin(cx).and_then(|back| lastfm::auth_url(&back));
        match begun {
            Ok(url) => Err(Redirect::to(&url).into()),
            Err(e) => page(cx, Some(e)).await,
        }
    }
}

/// Begins connecting Last.fm: where it sends the person back to, on this
/// server's own address.
fn begin(cx: &Cx) -> Result<String, LastfmError> {
    let public = cx.ui.server_url.as_deref().filter(|_| cx.ui.auth_enabled);
    let public = public.ok_or(LastfmError::NoServerUrl)?;
    let public = reqwest::Url::parse(public).map_err(|_| LastfmError::NoServerUrl)?;
    let back = LastfmReturn::at(lastfm::begin(cx.user.user_id)?).to_string();
    let back = public.join(&back).map_err(|_| LastfmError::NoServerUrl)?;
    Ok(back.into())
}

/// Where Last.fm sends the person back, with the token to exchange. It leads
/// to Scrobbling once it has, since its address works once.
#[get("/scrobbling/lastfm/return/{state}")]
pub(in crate::ui) struct LastfmReturn {
    state: String,
    token: String,
}

impl Page for LastfmReturn {
    type Cx = Cx;
    type View = ScrobblingPage;

    async fn load(&self, cx: &Cx) -> Result<ScrobblingPage> {
        let connected = if cx.ui.auth_enabled {
            self.connect(cx).await
        } else {
            Ok(())
        };
        match connected {
            Ok(()) => Err(Scrobbling::at().redirect().into()),
            Err(e) => page(cx, Some(e)).await,
        }
    }
}

impl LastfmReturn {
    async fn connect(&self, cx: &Cx) -> Result<(), LastfmError> {
        let (user, at) = (cx.user.user_id, self.clone());
        let session = blocking(move || Some(lastfm::session(user, &at.state, &at.token)));
        let (key, name) = session.await.unwrap_or(Err(LastfmError::Unreachable))?;
        let connected = cx.act(move |db, _| Ok(lastfm::connect(&db.conn, user, &key, &name)));
        let connected = connected.await.unwrap_or(Err(LastfmError::Saving));
        connected.map(|_| ())
    }
}

/// Connects ListenBrainz with the user token posted.
#[post("/scrobbling/listenbrainz")]
pub(in crate::ui) struct Connect {
    lbtoken: String,
}

pub(in crate::ui) async fn connect(
    cx: Cx,
    Connect { lbtoken }: Connect,
) -> Result<(Said, Redirect), Failed> {
    if !cx.ui.auth_enabled {
        return Err(Failed::refused(NO_ACCOUNTS));
    }
    let checked = blocking(move || Some(check_listenbrainz_token(&lbtoken))).await;
    let (token, name) =
        checked.ok_or_else(|| Failed::refused("The token could not be checked."))??;
    let connected = cx.act(move |db, cx| {
        let user = cx.user.user_id;
        Ok(connect_listenbrainz(&db.conn, user, &token, &name)?)
    });
    let (queued, _) = connected.await?;
    let words = match queued {
        0 => "Connected.".to_owned(),
        n => format!(
            "Connected. {} from your history are on their way.",
            count(n as u64, "play", "plays")
        ),
    };
    Ok((said(words), Scrobbling::at().redirect()))
}

impl From<ConnectError> for Failed {
    fn from(e: ConnectError) -> Self {
        Self::refused(e.to_string())
    }
}

#[post("/scrobbling/listenbrainz/disconnect")]
pub(in crate::ui) struct Disconnect;

pub(in crate::ui) async fn disconnect(cx: Cx, _: Disconnect) -> Result<(Said, Redirect), Failed> {
    disconnected(cx, LISTENBRAINZ).await
}

#[post("/scrobbling/lastfm/disconnect")]
pub(in crate::ui) struct DisconnectLastfm;

pub(in crate::ui) async fn disconnect_lastfm(
    cx: Cx,
    _: DisconnectLastfm,
) -> Result<(Said, Redirect), Failed> {
    disconnected(cx, LASTFM).await
}

async fn disconnected(cx: Cx, service: &'static str) -> Result<(Said, Redirect), Failed> {
    let done = cx.act(move |db, cx| {
        scrobbling::disconnect(&db.conn, cx.user.user_id, service)?;
        Ok(())
    });
    done.await?;
    Ok((said("Disconnected."), Scrobbling::at().redirect()))
}

#[cfg(test)]
mod tests {
    use crate::ui::fixture::*;

    #[tokio::test]
    async fn lastfm_connects_through_last_fm_and_disconnects_without_showing_the_key() {
        fake_lastfm();
        let f = setup_at(true, Some("https://koan.example.com/"));
        let db = Database::open(f.state.pool.path()).unwrap();
        let alice: i64 = db
            .conn
            .query_row("SELECT id FROM users WHERE username = 'alice'", [], |r| {
                r.get(0)
            })
            .unwrap();
        let access =
            auth::mint_access_token(&f.state.private_pem, alice, "alice", Role::User, 900).unwrap();
        let page = |uri: &str| {
            get(uri)
                .header(header::COOKIE, format!("koan_access={access}"))
                .body(Body::empty())
                .unwrap()
        };

        let r = send(&f.app, page("/scrobbling")).await;
        assert!(r.body.contains("Connect Last.fm"), "{}", r.body);

        // Sent to Last.fm, to come back to this server's own address.
        let r = send(&f.app, page("/scrobbling/lastfm/connect")).await;
        assert_eq!(r.status, StatusCode::SEE_OTHER);
        let to = r.headers[header::LOCATION].to_str().unwrap().to_owned();
        let (host, query_text) = to.split_once('?').unwrap();
        assert_eq!(host, "https://www.last.fm/api/auth/");
        let query: std::collections::HashMap<_, _> = form_urlencoded::parse(query_text.as_bytes())
            .into_owned()
            .collect();
        assert_eq!(query["api_key"], "test-key");
        assert!(!to.contains("test-secret"));
        let back = query["cb"]
            .strip_prefix("https://koan.example.com")
            .unwrap();
        assert!(back.starts_with("/scrobbling/lastfm/return/"), "{back}");

        // A token Last.fm does not know connects nothing.
        let r = send(&f.app, page(&format!("{back}?token=bad"))).await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(
            r.body.contains("did not accept") || r.body.contains("expired"),
            "{}",
            r.body
        );
        assert!(
            queries::scrobbling::service(&db.conn, alice, queries::scrobbling::LASTFM)
                .unwrap()
                .is_none()
        );

        // The state is spent: start again, and come back with the right token.
        let r = send(&f.app, page("/scrobbling/lastfm/connect")).await;
        let to = r.headers[header::LOCATION].to_str().unwrap().to_owned();
        let cb = form_urlencoded::parse(to.split_once('?').unwrap().1.as_bytes())
            .find(|(k, _)| k == "cb")
            .unwrap()
            .1
            .into_owned();
        let back = cb
            .strip_prefix("https://koan.example.com")
            .unwrap()
            .to_owned();
        let r = send(&f.app, page(&format!("{back}?token=good-token"))).await;
        assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
        let r = send(&f.app, page("/scrobbling")).await;
        assert!(r.body.contains("fmuser"), "{}", r.body);
        assert!(!r.body.contains("session-key-9"));
        let kept = queries::scrobbling::service(&db.conn, alice, queries::scrobbling::LASTFM)
            .unwrap()
            .unwrap();
        assert_eq!(kept.account_name, "fmuser");

        // The page cannot be made to connect it twice with the same return.
        let r = send(&f.app, page(&format!("{back}?token=good-token"))).await;
        assert!(r.body.contains("expired"), "{}", r.body);

        let post = Request::post("/scrobbling/lastfm/disconnect")
            .header(header::HOST, HOST)
            .header(header::COOKIE, format!("koan_access={access}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header("datastar-request", "true")
            .body(Body::from("{}"))
            .unwrap();
        let r = send(&f.app, post).await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(
            queries::scrobbling::service(&db.conn, alice, queries::scrobbling::LASTFM)
                .unwrap()
                .is_none()
        );
    }
}
