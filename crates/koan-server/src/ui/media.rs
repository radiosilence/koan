//! What the player and the pages load beside markup: a track's audio, a
//! record's cover, and the pictures of an artist.

use std::path::PathBuf;

use askamastar::get;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{IntoResponse, Response};
use koan_core::db::queries;
use koan_core::gathered;
use koan_kit_web as kit;

use super::{Logged, UiState, open};
use crate::share::{blocking, not_found};

const NO_COVER_SVG: &str = include_str!("../../assets/no-cover.svg");

/// A track's audio.
#[get("/ui/stream/{id}")]
pub(super) struct Audio {
    id: i64,
}

/// Its audio from a local file; Range requests are honoured, so the browser
/// can seek a stream.
pub(super) async fn audio(
    State(s): State<UiState>,
    headers: HeaderMap,
    Audio { id }: Audio,
) -> Response {
    let path = blocking(move || {
        let db = open(&s.pool)?;
        let t = queries::tracks_by_ids(&db.conn, &[id]).logged()?.pop()?;
        crate::subsonic::track_file_path(&t).map(PathBuf::from)
    })
    .await;
    let Some(path) = path else {
        return not_found();
    };
    match crate::subsonic::serve_local_file(&path, &headers).await {
        Ok(mut resp) => {
            resp.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, max-age=3600"),
            );
            resp
        }
        Err(_) => not_found(),
    }
}

/// A record's cover, at one of `covers::SIZES`.
#[get("/ui/cover/{id}")]
pub(super) struct Cover {
    id: i64,
    size: Option<u32>,
    /// The cover's version, from `parts::covers`. With it the address names
    /// these exact bytes, so the browser may keep them for good.
    v: Option<i64>,
    /// The cover's wash rather than the cover.
    wash: bool,
}

/// It is from the art embedded in the first of the record's tracks that has
/// any.
pub(super) async fn cover(
    State(s): State<UiState>,
    Cover { id, size, v, wash }: Cover,
) -> Response {
    let kept = v.is_some();
    if wash {
        let wash = blocking(move || {
            let tracks = queries::tracks_for_album(&open(&s.pool)?.conn, id).logged()?;
            let wash = s.covers.wash(&tracks)?;
            Some(wash.png(kit::wash::Level::Record).into())
        })
        .await;
        return crate::share::picture(wash, "image/png", kept);
    }
    let size = crate::covers::snap(size);
    let found = blocking(move || {
        let tracks = queries::tracks_for_album(&open(&s.pool)?.conn, id).logged()?;
        (!tracks.is_empty()).then(|| s.covers.cover(&tracks, size))
    })
    .await;
    match found {
        Some(Some(art)) => crate::share::jpeg(Some(art), kept),
        // A record with no artwork draws what the apps draw: over the page's
        // own ensō, and on a lock screen, which has none. Not kept for good:
        // art added beside the files changes no track's mtime, so the URL stays
        // the same when it arrives.
        Some(None) => (
            [
                (header::CONTENT_TYPE, "image/svg+xml"),
                (header::CACHE_CONTROL, "private, max-age=3600"),
            ],
            NO_COVER_SVG,
        )
            .into_response(),
        None => not_found(),
    }
}

/// A picture an artist's page was drawn with.
#[get("/ui/picture/{id}")]
pub(super) struct Picture {
    id: i64,
    /// As large as it is kept, rather than for a row of them.
    whole: bool,
}

/// It is as this server keeps it, so a browser asks nobody else.
pub(super) async fn picture(State(s): State<UiState>, Picture { id, whole }: Picture) -> Response {
    let found = blocking(move || {
        let bytes = gathered::picture(&s.pool, id, whole)
            .inspect_err(|e| log::info!("web UI: picture {id}: {e}"))
            .ok()??;
        let kind = koan_core::index::folder_art::image_mime(&bytes)?;
        Some((bytes.into(), kind))
    })
    .await;
    let (bytes, kind) = found.unzip();
    // The id is of the address, so the same one is the same picture.
    crate::share::picture(bytes, kind.unwrap_or_default(), true)
}
