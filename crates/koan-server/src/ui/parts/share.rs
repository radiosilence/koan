//! Share links: a record, cued to a track or not, or an artist, made into a
//! link anyone can open, shown in the page's share region with a button that
//! copies it.

use askamastar::view;
use axum::http::StatusCode;
use koan_core::helpers::ShareTarget;
use koan_kit_web as kit;

use crate::auth::AuthUser;
use crate::ui::cx::{Cx, Failed};
use crate::ui::may_edit;

/// The id of the region a page that shares shows the link in.
pub(in crate::ui) const ID: &str = "share";

/// The share region: empty, or with the link made.
#[view("parts/share.html")]
pub(in crate::ui) struct Shared {
    url: Option<String>,
}

impl Shared {
    /// The region as a page draws it, before anything is shared, for an
    /// account that may.
    pub(in crate::ui) fn region(user: &AuthUser) -> Option<Self> {
        may_edit(user).then_some(Self { url: None })
    }

    fn id(&self) -> &'static str {
        ID
    }
}

/// Makes a share link, and shows it in the page's share region.
pub(in crate::ui) async fn make(cx: Cx, target: ShareTarget) -> Result<Shared, Failed> {
    if !may_edit(&cx.user) {
        return Err(Failed::forbidden("This account cannot make share links."));
    }
    let made = cx.act(move |db, cx| {
        let cfg = koan_core::config::Config::cached();
        koan_core::helpers::create_native_share(db, cx.user.user_id, &cfg, &target, None)
            .map_err(|e| Failed(StatusCode::INTERNAL_SERVER_ERROR, e.to_string().into()))
    });
    let url = Some(made.await?.url);
    Ok(Shared { url })
}

#[cfg(test)]
mod tests {
    use crate::ui::fixture::*;

    /// A page that is sent whole again knows of no link made on it.
    #[tokio::test]
    async fn a_page_keeps_what_its_share_link_is_shown_in() {
        let f = setup(true);
        let kept = format!("<div{}><div id=\"share\"", askamastar::keep("shared"));
        let artist = {
            let db = Database::open(f.state.pool.path()).unwrap();
            queries::tracks_by_ids(&db.conn, &[f.track_id]).unwrap()[0].artist_id
        };
        for at in [
            format!("/album/{}", f.album_id),
            format!("/artist/{}", artist.unwrap()),
        ] {
            let page = authed(&f.state, &at).body(Body::empty()).unwrap();
            let page = send(&f.app, page).await.body;
            assert!(page.contains(&kept), "{at}: {page}");
        }
    }
}
