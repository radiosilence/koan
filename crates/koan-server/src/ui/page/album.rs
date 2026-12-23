//! A record: its cover, credit and tracks, disc by disc, to play, queue,
//! favourite and share.

use std::collections::BTreeSet;

use askamastar::{Live, Page, Part as _, get, post, view};
use axum::Extension;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Result;
use koan_core::db::queries::{self, AlbumRow, TrackRow};
use koan_core::helpers::ShareTarget;
use koan_kit_web as kit;

use super::{Refusal, Section};
use crate::auth::AuthUser;
use crate::covers::LARGE;
use crate::share::duration;
use crate::ui::UiState;
use crate::ui::cx::Cx;
use crate::ui::frame::Frame;
use crate::ui::media::Cover;
use crate::ui::parts::about::{About, Subject};
use crate::ui::parts::credit::Credit;
use crate::ui::parts::heart::{self, Heart, Hearts};
use crate::ui::parts::share::{self, Shared};
use crate::ui::parts::track::{Lead, Row, Rows};
use crate::ui::parts::{count, year};

#[get("/album/{id}")]
pub(in crate::ui) struct Album {
    id: i64,
}

#[view("album/page.html")]
pub(in crate::ui) struct AlbumPage {
    frame: Frame,
    album: AlbumRow,
    cover: Cover,
    credit: Credit,
    /// Where the link to it is shown, for an account that may share.
    share: Option<Shared>,
    heart: Option<Heart>,
    rows: Vec<Placed>,
    length: i64,
    about: Live<About>,
}

/// A row, and the disc it is the first of where the record has several.
struct Placed {
    disc: Option<i32>,
    row: Row,
}

impl AlbumPage {
    /// What follows the credit under the title.
    fn detail(&self) -> String {
        let year = Some(year(self.album.date.as_deref())).filter(|y| !y.is_empty());
        let tracks = count(self.rows.len() as u64, "track", "tracks");
        let length = duration(Some(self.length));
        let mut said: Vec<&str> = year.into_iter().collect();
        said.extend([tracks.as_str(), length.as_str()]);
        said.extend(self.album.codec.as_deref());
        said.join(" · ")
    }

    /// Its own, so that the next album's page does not open with this one's.
    fn viewer_id(&self) -> String {
        format!("cover-viewer-{}", self.album.id)
    }

    /// The cover as large as it is served, over the page.
    fn viewer(&self) -> kit::Viewer<'_> {
        let cover = kit::Slide::new(self.cover.to_string())
            .alt("Cover")
            .caption(self.album.title.as_str());
        kit::Viewer::new(self.viewer_id(), self.album.title.as_str()).slides([cover])
    }
}

/// Each track by its number on the record, or its place where it has none.
fn placed(tracks: Vec<TrackRow>, rows: &Rows, share: bool) -> Vec<Placed> {
    let disc = |t: &TrackRow| t.disc.unwrap_or(1);
    let several = tracks.iter().map(disc).collect::<BTreeSet<_>>().len() > 1;
    let mut last = None;
    let tracks = tracks.into_iter().enumerate();
    let place = |(i, t): (usize, TrackRow)| {
        let at = disc(&t);
        let first = last.replace(at) != Some(at);
        let number = t.track_number.map_or(i + 1, |n| n as usize);
        let credited = rows.credits.row(&t).differ();
        let row = rows.row(t, Lead::Number(number));
        Placed {
            disc: (several && first).then_some(at),
            row: row.on_its_record(credited).shared(share),
        }
    };
    tracks.map(place).collect()
}

impl Page for Album {
    type Cx = Cx;
    type View = AlbumPage;

    async fn load(&self, cx: &Cx) -> Result<AlbumPage> {
        let id = self.id;
        let read = cx.read(Section::Albums, move |db, cx| {
            let Some(album) = queries::get_album(db, id)? else {
                return Ok(None);
            };
            let tracks = queries::tracks_for_album(db, id)?;
            let rows = Rows::read(db, &cx.user, &tracks);
            let (filed, share) = (Some(album.artist_id), Shared::region(&cx.user));
            let hearts = Hearts::read(db, &cx.user, heart::Kind::Album);
            let about = About::opened(db, &cx.ui.pool, Subject::Album(id));
            Ok(Some(AlbumPage {
                frame: Frame::of(cx, Section::Albums, album.title.as_str()),
                cover: rows.versions.cover(id, LARGE),
                credit: Credit::links(rows.credits.album(Some(id), &album.artist_name, filed)),
                heart: hearts.map(|h| h.of(id)),
                length: tracks.iter().filter_map(|t| t.duration_ms).sum(),
                rows: placed(tracks, &rows, share.is_some()),
                share,
                about: about.into_live(&cx.ui),
                album,
            }))
        });
        let found = read.await?;
        Ok(found.ok_or_else(|| cx.refuse(Section::Albums, Refusal::NotFound))?)
    }
}

#[post("/album/{id}/share")]
pub(in crate::ui) struct ShareAlbum {
    id: i64,
}

/// The album, cued to one of its tracks.
#[post("/album/{id}/share/{track}")]
pub(in crate::ui) struct ShareTrack {
    id: i64,
    track: i64,
}

pub(in crate::ui) async fn share(
    State(s): State<UiState>,
    Extension(user): Extension<AuthUser>,
    ShareAlbum { id }: ShareAlbum,
) -> Result<Shared, (StatusCode, String)> {
    let target = ShareTarget::Album {
        album_id: id,
        start_track_id: None,
    };
    share::make(s, user, target).await
}

pub(in crate::ui) async fn share_track(
    State(s): State<UiState>,
    Extension(user): Extension<AuthUser>,
    ShareTrack { id, track }: ShareTrack,
) -> Result<Shared, (StatusCode, String)> {
    let target = ShareTarget::Album {
        album_id: id,
        start_track_id: Some(track),
    };
    share::make(s, user, target).await
}
