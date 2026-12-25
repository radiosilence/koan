//! The rest of a playlist, for the player.

use askamastar::{get, view};
use axum::response::Result;
use koan_core::db::queries;

use crate::ui::cx::Cx;
use crate::ui::frame::{Refusal, Section};
use crate::ui::parts::pieces;
use crate::ui::parts::track::{Lead, Row, Rows};
use crate::ui::routes::_signed_in::_shell::playlist::id::readable;

/// The tracks after those that the page opens with, for the player to queue
/// where it is asked to before they are on the page.
#[get("/ui/playlist/{id}/others")]
pub struct Others {
    id: i64,
}

#[view("_signed-in/_shell/ui/playlist/$id/others.html")]
pub struct OtherRows {
    rows: Vec<Row>,
}

pub async fn others(cx: Cx, Others { id }: Others) -> Result<OtherRows> {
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
