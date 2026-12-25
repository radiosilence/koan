//! Playlists: the account's own and anyone's public ones.

use askamastar::{Page, get, view};
use axum::response::Result;
use koan_core::db::queries::{self, PlaylistRow};
use koan_kit_web as kit;

use crate::share::duration;
use crate::ui::cx::Cx;
use crate::ui::frame::Frame;
use crate::ui::frame::Section;
use crate::ui::parts::count;
use crate::ui::routes::_signed_in::_shell::playlist::id::Playlist;

#[get("/playlists")]
pub struct Playlists;

#[view("_signed-in/_shell/playlists/page.html")]
pub struct PlaylistsPage {
    frame: Frame,
    lists: Vec<PlaylistRow>,
}

impl PlaylistsPage {
    fn detail(&self, p: &PlaylistRow) -> String {
        format!(
            "{} · {}",
            count(p.track_count as u64, "track", "tracks"),
            duration(Some(p.duration_ms))
        )
    }
}

impl Page for Playlists {
    type Cx = Cx;
    type View = PlaylistsPage;

    async fn load(&self, cx: &Cx) -> Result<PlaylistsPage> {
        let read = cx.read(Section::Playlists, |db, cx| {
            queries::list_playlists(db, cx.user.user_id)
        });
        Ok(PlaylistsPage {
            lists: read.await?,
            frame: Frame::of(cx, Section::Playlists, "Playlists"),
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::ui::fixture::*;

    #[tokio::test]
    async fn playlists_list_the_callers_own_and_play_like_albums() {
        let f = setup(true);
        let (mine, theirs) = {
            let db = Database::open(&f.dir.path().join("koan.db")).unwrap();
            let bob = queries::auth::create_user(&db.conn, "bob", "hunter3", Role::User).unwrap();
            let mine = queries::create_playlist(&db.conn, 1, "Damp <Mix>", None).unwrap();
            queries::add_tracks(&db.conn, mine, &[f.track_id]).unwrap();
            let theirs = queries::create_playlist(&db.conn, bob, "Bob's Secret", None).unwrap();
            (mine, theirs)
        };
        let r = send(
            &f.app,
            authed(&f.state, "/playlists").body(Body::empty()).unwrap(),
        )
        .await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(r.body.contains("Damp &#60;Mix&#62;") && r.body.contains("1 track"));
        assert!(
            !r.body.contains("Bob"),
            "another account's private playlist is not listed"
        );

        let uri = format!("/playlist/{mine}");
        let r = send(&f.app, authed(&f.state, &uri).body(Body::empty()).unwrap()).await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(r.body.contains("data-act=\"queue\"") && r.body.contains("data-context=\"album\""));
        assert!(r.body.contains(&format!("data-id=\"{}\"", f.track_id)));

        let uri = format!("/playlist/{theirs}");
        let r = send(&f.app, authed(&f.state, &uri).body(Body::empty()).unwrap()).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND);
    }
}
