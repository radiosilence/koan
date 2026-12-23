//! A record: its cover, credit and tracks, disc by disc, to play, queue,
//! favourite and share.

use askama::Template;
use askamastar::{get, post};
use axum::Extension;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use koan_core::db::queries::{self, AlbumRow};
use koan_core::helpers::ShareTarget;
use koan_kit_web as kit;

use super::{Body, Page, Refusal, Section};
use crate::auth::AuthUser;
use crate::html::{Html, Render};
use crate::share::{blocking, duration};
use crate::ui::parts::about::Subject;
use crate::ui::parts::credit::Credit;
use crate::ui::parts::heart::{self, Hearts};
use crate::ui::parts::share::{self, Shared};
use crate::ui::parts::track::{Lead, Rows};
use crate::ui::parts::{count, year};
use crate::ui::{Logged, UiState, may_edit, open};

#[get("/album/{id}")]
pub(in crate::ui) struct Album {
    id: i64,
}

#[derive(Template)]
#[template(path = "album/page.html")]
struct AlbumPage<'a> {
    album: &'a AlbumRow,
    cover: String,
    credit: Html,
    /// What follows the credit under the title.
    sub: Vec<String>,
    /// The share button and its region, where the account may share.
    share: Option<Html>,
    heart: Html,
    /// Each row, after its disc's heading where the album has several discs.
    rows: Vec<(Option<i32>, Html)>,
    about: Html,
}

impl AlbumPage<'_> {
    fn share_button(&self) -> koan_kit_web::Button<'static> {
        koan_kit_web::Button::standard("Share").post(ShareAlbum::at(self.album.id))
    }

    fn size(&self) -> u32 {
        crate::covers::LARGE
    }

    /// Its own, so that the next album's page does not open with this one's.
    fn viewer_id(&self) -> String {
        format!("cover-viewer-{}", self.album.id)
    }

    /// The cover as large as it is served, over the page.
    fn viewer(&self) -> kit::Viewer<'_> {
        let cover = kit::Slide::new(self.cover.as_str())
            .alt("Cover")
            .caption(self.album.title.as_str());
        kit::Viewer::new(self.viewer_id(), self.album.title.as_str()).slides([cover])
    }
}

impl Page for Album {
    const SECTION: Section = Section::Albums;
    type Args = Path<i64>;

    async fn body(s: &UiState, user: &AuthUser, Path(id): Path<i64>) -> Result<Body, Refusal> {
        let (st, who) = (s.clone(), user.clone());
        let ((album, credit, heart, n, total), rows, versions, about) = blocking(move || {
            let db = open(&st.pool)?;
            let Some(album) = queries::get_album(&db.conn, id).logged()? else {
                return Some(Err(Refusal::NotFound));
            };
            let tracks = queries::tracks_for_album(&db.conn, id).logged()?;
            let share = may_edit(&who);
            let rows = Rows::read(&db.conn, &who, &tracks);
            let count = tracks.len();
            let total: i64 = tracks.iter().filter_map(|t| t.duration_ms).sum();
            let discs = tracks
                .iter()
                .map(|t| t.disc.unwrap_or(1))
                .collect::<std::collections::BTreeSet<_>>();
            let mut disc = None;
            let drawn: Vec<(Option<i32>, Html)> = tracks
                .into_iter()
                .enumerate()
                .map(|(i, t)| {
                    let d = t.disc.unwrap_or(1);
                    let heading = (discs.len() > 1 && disc != Some(d)).then_some(d);
                    disc = Some(d);
                    let n = t.track_number.map_or(i + 1, |n| n as usize);
                    let credited = rows.credits.row(&t).differ();
                    let row = rows.row(t, Lead::Number(n)).on_its_record(credited);
                    (heading, row.shared(share).html())
                })
                .collect();
            let credit = Credit::links(rows.credits.album(
                Some(album.id),
                &album.artist_name,
                Some(album.artist_id),
            ))
            .html();
            let heart = Hearts::read(&db.conn, &who, heart::Kind::Album)
                .map(|h| h.of(album.id).button().html())
                .unwrap_or_default();
            Some(Ok((
                (album, credit, heart, count, total),
                drawn,
                rows.versions,
                Subject::Album(id).opened(&st),
            )))
        })
        .await
        .ok_or(Refusal::Unavailable)??;
        let mut sub = Vec::new();
        let y = year(album.date.as_deref());
        if !y.is_empty() {
            sub.push(y.to_owned());
        }
        sub.push(count(n as u64, "track", "tracks"));
        sub.push(duration(Some(total)));
        if let Some(codec) = &album.codec {
            sub.push(codec.clone());
        }
        let view = AlbumPage {
            album: &album,
            cover: versions.cover(album.id, crate::covers::LARGE).to_string(),
            credit,
            sub,
            share: Shared::region(user).map(|region| region.html()),
            heart,
            rows,
            about,
        };
        Ok(Body::of(album.title.clone(), &view))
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
