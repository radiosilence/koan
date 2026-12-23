//! A playlist, laid out like a record so its rows play and queue the same
//! way: the account's own, or anyone's public one.

use askamastar::{Page, get, view};
use axum::response::Result;
use koan_core::db::queries::{self, PlaylistRow};
use koan_kit_web as kit;

use super::{Refusal, Section};
use crate::covers::LARGE;
use crate::share::duration;
use crate::ui::cx::Cx;
use crate::ui::frame::Frame;
use crate::ui::media::Cover;
use crate::ui::parts::track::{Row, Rows};
use crate::ui::parts::{count, covers};

#[get("/playlist/{id}")]
pub(in crate::ui) struct Playlist {
    id: i64,
}

#[view("playlist/page.html")]
pub(in crate::ui) struct PlaylistPage {
    frame: Frame,
    list: PlaylistRow,
    /// Its first record's.
    cover: Option<Cover>,
    rows: Vec<Row>,
}

impl PlaylistPage {
    /// Whose it is, how many tracks it has and how long they last.
    fn detail(&self) -> String {
        let owner = self.list.owner.clone().filter(|o| !o.is_empty());
        let tracks = count(self.rows.len() as u64, "track", "tracks");
        let length = duration(Some(self.list.duration_ms));
        let said: Vec<String> = owner.into_iter().chain([tracks, length]).collect();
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
        let id = self.id;
        let read = cx.read(Section::Playlists, move |db, cx| {
            let me = queries::auth::resolve_user(db, cx.user.user_id)?;
            let Some(list) = queries::get_playlist(db, id)?.filter(|p| p.readable_by(me)) else {
                return Ok(None);
            };
            let tracks = queries::playlist_tracks(db, id)?;
            let rows = Rows::read(db, &cx.user, &tracks);
            let first = tracks.iter().find_map(|t| t.album_id);
            let cover = first.map(|a| rows.versions.cover(a, LARGE));
            Ok(Some((list, cover, rows.numbered(tracks, 1))))
        });
        let found = read.await?;
        let (list, cover, rows) =
            found.ok_or_else(|| cx.refuse(Section::Playlists, Refusal::NotFound))?;
        Ok(PlaylistPage {
            frame: Frame::of(cx, Section::Playlists, list.name.as_str()),
            list,
            cover,
            rows,
        })
    }
}
