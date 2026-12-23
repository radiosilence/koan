//! Favourites: the account's favourite artists, records and tracks, as a
//! shelf.

use askamastar::{Page, get, view};
use axum::response::Result;
use koan_core::shelves::Shelf;
use koan_kit_web as kit;

use super::Section;
use crate::ui::cx::Cx;
use crate::ui::frame::Frame;
use crate::ui::parts::shelf::Previews;

#[get("/favourites")]
pub(in crate::ui) struct Favourites;

/// A shelf's page: its title, then its previews, or what it says when empty.
#[view("shelf/page.html")]
pub(in crate::ui) struct ShelfPage {
    pub(super) frame: Frame,
    pub(super) title: &'static str,
    pub(super) previews: Previews,
    pub(super) empty: &'static str,
    pub(super) detail: &'static str,
}

impl Page for Favourites {
    type Cx = Cx;
    type View = ShelfPage;

    async fn load(&self, cx: &Cx) -> Result<ShelfPage> {
        let read = cx.read(Section::Favourites, |db, cx| {
            Previews::read(db, &cx.user, Shelf::Favourites)
        });
        let title = "Favourites";
        Ok(ShelfPage {
            previews: read.await?,
            frame: Frame::of(cx, Section::Favourites, title),
            title,
            empty: "Nothing favourited yet.",
            detail: "Artists, records and tracks favourited in the kōan apps, or in any Subsonic app signed in as you, are listed here.",
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::ui::fixture::*;

    #[tokio::test]
    async fn favourites_are_the_callers_own_as_a_shelf() {
        let f = setup(true);
        let artist = {
            let db = Database::open(&f.dir.path().join("koan.db")).unwrap();
            let bob = queries::auth::create_user(&db.conn, "bob", "hunter3", Role::User).unwrap();
            queries::add_favourite(&db.conn, bob, f.track_id).unwrap();
            queries::set_favourite_album(&db.conn, bob, f.album_id, true).unwrap();
            queries::tracks_by_ids(&db.conn, &[f.track_id]).unwrap()[0]
                .artist_id
                .unwrap()
        };
        let page = || authed(&f.state, "/favourites").body(Body::empty()).unwrap();

        let r = send(&f.app, page()).await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(
            r.body.contains("Nothing favourited yet") && !r.body.contains("data-id="),
            "another account's favourites are not alice's"
        );

        {
            let db = Database::open(&f.dir.path().join("koan.db")).unwrap();
            queries::add_favourite(&db.conn, 1, f.track_id).unwrap();
            queries::set_favourite_album(&db.conn, 1, f.album_id, true).unwrap();
            queries::set_favourite_artist(&db.conn, 1, artist, true).unwrap();
        }
        let r = send(&f.app, page()).await;
        assert!(
            r.body.contains(&format!("href=\"/artist/{artist}\"")),
            "the artist, as a pill"
        );
        assert!(
            r.body.contains(&format!("href=\"/album/{}\"", f.album_id)),
            "the record, as a tile"
        );
        assert!(
            r.body.contains(&format!("data-id=\"{}\"", f.track_id))
                && r.body.contains("data-context=\"album\"")
                && r.body.contains("Wet &#60;Moss&#62; &#38; Stone"),
            "the track, in a list that plays on"
        );

        let r = send(
            &f.app,
            authed(&f.state, "/library").body(Body::empty()).unwrap(),
        )
        .await;
        assert!(r.body.contains("href=\"/favourites\"") && r.body.contains("href=\"/playlists\""));
    }
}
