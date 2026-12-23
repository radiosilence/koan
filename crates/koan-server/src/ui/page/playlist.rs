//! A playlist, laid out like a record so its rows play and queue the same
//! way: the account's own, or anyone's public one.

use askamastar::{Page, get, view};
use axum::response::Result;
use koan_core::db::connection::DbError;
use koan_core::db::queries::{self, PlaylistRow};
use koan_kit_web as kit;
use rusqlite::Connection;

use super::{Refusal, Section};
use crate::covers::LARGE;
use crate::share::duration;
use crate::ui::cx::Cx;
use crate::ui::frame::Frame;
use crate::ui::media::Cover;
use crate::ui::parts::pieces::{self, Pieces};
use crate::ui::parts::track::{Lead, Row, Rows};
use crate::ui::parts::{count, covers};

#[get("/playlist/{id}")]
pub(in crate::ui) struct Playlist {
    id: i64,
    /// Whether all of its tracks are drawn at once.
    whole: bool,
}

/// The tracks after those that the page opens with, for the player to queue
/// where it is asked to before they are on the page.
#[get("/ui/playlist/{id}/others")]
pub(in crate::ui) struct Others {
    id: i64,
}

#[view("playlist/others.html")]
pub(in crate::ui) struct OtherRows {
    rows: Vec<Row>,
}

#[view("playlist/page.html")]
pub(in crate::ui) struct PlaylistPage {
    frame: Frame,
    list: PlaylistRow,
    /// Its first record's.
    cover: Option<Cover>,
    tracks: Pieces<Vec<Row>>,
}

impl PlaylistPage {
    fn counted(&self) -> String {
        count(self.list.track_count.unsigned_abs(), "track", "tracks")
    }

    /// Whose it is, how many tracks it has and how long they last.
    fn detail(&self) -> String {
        let owner = self.list.owner.clone().filter(|o| !o.is_empty());
        let length = duration(Some(self.list.duration_ms));
        let said = owner.into_iter().chain([self.counted(), length]);
        let said: Vec<String> = said.collect();
        said.join(" · ")
    }

    fn comment(&self) -> Option<&str> {
        self.list.comment.as_deref().filter(|c| !c.is_empty())
    }
}

impl Page for Playlist {
    type Cx = Cx;
    type View = PlaylistPage;

    async fn load(&self, cx: &Cx) -> Result<PlaylistPage> {
        let (id, whole) = (self.id, self.whole);
        let read = cx.read(Section::Playlists, move |db, cx| {
            let Some(list) = readable(db, cx, id)? else {
                return Ok(None);
            };
            let tracks = queries::playlist_tracks_part(db, id, 0, pieces::limit(whole))?;
            let rows = Rows::read(db, &cx.user, &tracks);
            let library = queries::library_stamp(db)?;
            let version = pieces::version(library, rows.hearts(), list.revision);
            let first = tracks.iter().find_map(|t| t.album_id);
            let cover = first.map(|a| rows.versions.cover(a, LARGE));
            Ok(Some((list, version, cover, rows.numbered(tracks, 1))))
        });
        let found = read.await?;
        let (list, version, cover, rows) =
            found.ok_or_else(|| cx.refuse(Section::Playlists, Refusal::NotFound))?;
        let (total, all) = (list.track_count.unsigned_abs(), Self::at(id).whole(true));
        Ok(PlaylistPage {
            frame: Frame::of(cx, Section::Playlists, list.name.as_str()),
            list,
            cover,
            tracks: Pieces::of(rows, total, &all, version, |rows| rows),
        })
    }
}

/// The playlist, where the account may read it.
fn readable(db: &Connection, cx: &Cx, id: i64) -> Result<Option<PlaylistRow>, DbError> {
    let me = queries::auth::resolve_user(db, cx.user.user_id)?;
    Ok(queries::get_playlist(db, id)?.filter(|p| p.readable_by(me)))
}

pub(in crate::ui) async fn others(cx: Cx, Others { id }: Others) -> Result<OtherRows> {
    let read = cx.read(Section::Playlists, move |db, cx| {
        if readable(db, cx, id)?.is_none() {
            return Ok(None);
        }
        let tracks = queries::playlist_tracks_part(db, id, pieces::SHOWN, None)?;
        let rows = Rows::read(db, &cx.user, &tracks);
        let bare = tracks.into_iter().map(|t| rows.row(t, Lead::Bare));
        Ok(Some(bare.collect()))
    });
    let found = read.await?;
    let rows = found.ok_or_else(|| cx.refuse(Section::Playlists, Refusal::NotFound))?;
    Ok(OtherRows { rows })
}

#[cfg(test)]
mod tests {
    use crate::ui::fixture::*;

    /// A long playlist opens on its first tracks and leads to all of them, and
    /// the player is given the others.
    #[tokio::test]
    async fn a_long_playlist_has_its_first_tracks_and_says_where_the_rest_are() {
        let f = setup(true);
        let (long, theirs) = {
            let db = Database::open(f.state.pool.path()).unwrap();
            let bob = queries::auth::create_user(&db.conn, "bob", "hunter3", Role::User).unwrap();
            let tracks = vec![f.track_id; 200];
            let long = queries::create_playlist(&db.conn, 1, "Long", None).unwrap();
            queries::add_tracks(&db.conn, long, &tracks).unwrap();
            let theirs = queries::create_playlist(&db.conn, bob, "Theirs", None).unwrap();
            queries::add_tracks(&db.conn, theirs, &tracks).unwrap();
            (long, theirs)
        };
        let get = async |at: String| {
            send(&f.app, authed(&f.state, &at).body(Body::empty()).unwrap()).await
        };
        let r = get(format!("/playlist/{long}")).await;
        assert_eq!(r.body.matches("data-id=\"").count(), 72);
        assert!(r.body.contains("200 tracks"));
        let whole = format!("/playlist/{long}?whole=true");
        assert!(
            r.body
                .contains(&format!("href=\"{whole}\" data-visit=\"rest\""))
        );
        let others = format!("/ui/playlist/{long}/others");
        assert!(r.body.contains(&format!("data-others=\"{others}\"")));

        let r = get(others).await;
        assert_eq!(r.status, StatusCode::OK);
        assert_eq!(r.body.matches("data-id=\"").count(), 128);
        assert!(r.body.contains("data-src=\"") && !r.body.contains("<button"));

        let r = get(whole).await;
        assert_eq!(r.body.matches("data-id=\"").count(), 200);
        assert!(!r.body.contains("data-visit=\"rest\""));

        let r = get(format!("/ui/playlist/{theirs}/others")).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND);
        assert!(!r.body.contains("data-src=\""));
    }
}
