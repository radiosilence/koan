//! Connecting Last.fm.

use askamastar::{Page, get};
use axum::response::{Redirect, Result};
use koan_core::scrobbling::lastfm::{self, LastfmError};

use crate::ui::cx::Cx;
use crate::ui::routes::_signed_in::_shell::scrobbling::lastfm::return_::state::LastfmReturn;
use crate::ui::routes::_signed_in::_shell::scrobbling::{ScrobblingPage, page};

/// Sends the person to Last.fm to approve kōan. Where that cannot be done, it
/// is the page saying why.
#[get("/scrobbling/lastfm/connect")]
pub struct ConnectLastfm;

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
