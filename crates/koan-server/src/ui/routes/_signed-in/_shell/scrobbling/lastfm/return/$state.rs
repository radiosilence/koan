//! Last.fm connected, or not.

use askamastar::{Address as _, Page, get};
use axum::response::Result;
use koan_core::scrobbling::lastfm::{self, LastfmError};

use crate::share::blocking;
use crate::ui::cx::Cx;
use crate::ui::routes::_signed_in::_shell::scrobbling::{Scrobbling, ScrobblingPage, page};

/// Where Last.fm sends the person back, with the token to exchange. It leads
/// to Scrobbling once it has, since its address works once.
#[get("/scrobbling/lastfm/return/{state}")]
pub struct LastfmReturn {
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
