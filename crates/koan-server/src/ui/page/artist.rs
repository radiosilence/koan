//! An artist: their own records, then the ones they feature on, to favourite
//! and share.

use askamastar::{Live, Page, Part as _, get, post, view};
use axum::Extension;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Result;
use koan_core::db::queries::{self, AlbumOrder, AlbumQuery, ArtistRow};
use koan_core::helpers::ShareTarget;
use koan_kit_web as kit;

use super::{Refusal, Section};
use crate::auth::AuthUser;
use crate::ui::UiState;
use crate::ui::cx::Cx;
use crate::ui::frame::Frame;
use crate::ui::parts::about::{About, Subject};
use crate::ui::parts::count;
use crate::ui::parts::covers::Versions;
use crate::ui::parts::credit::Credits;
use crate::ui::parts::heart::{self, Heart, Hearts};
use crate::ui::parts::share::{self, Shared};
use crate::ui::parts::tile::Tiles;

#[get("/artist/{id}")]
pub(in crate::ui) struct Artist {
    id: i64,
}

#[view("artist/page.html")]
pub(in crate::ui) struct ArtistPage {
    frame: Frame,
    artist: ArtistRow,
    heart: Option<Heart>,
    /// Where the link to them is shown, for an account that may share, which
    /// one that may favourite may.
    share: Option<Shared>,
    albums: Tiles,
    features: Tiles,
    about: Live<About>,
}

impl ArtistPage {
    fn detail(&self) -> String {
        let albums = count(self.artist.album_count as u64, "album", "albums");
        let tracks = count(self.artist.track_count as u64, "track", "tracks");
        format!("{albums} · {tracks}")
    }
}

impl Page for Artist {
    type Cx = Cx;
    type View = ArtistPage;

    async fn load(&self, cx: &Cx) -> Result<ArtistPage> {
        let id = self.id;
        let read = cx.read(Section::Artists, move |db, cx| {
            let Some(artist) = queries::get_artist(db, id)? else {
                return Ok(None);
            };
            let albums = queries::albums_for_artist(db, id)?;
            let featured = AlbumQuery {
                features_of: Some(id),
                order: AlbumOrder::Date,
                ..AlbumQuery::default()
            };
            let features = queries::list_albums(db, &featured)?;
            let ids: Vec<i64> = albums.iter().chain(&features).map(|a| a.id).collect();
            let versions = Versions::of(db, &ids);
            let credits = Credits::load(db, &[], &ids);
            let hearts = Hearts::read(db, &cx.user, heart::Kind::Album);
            let tiles = |of| Tiles::of(of, &versions, &credits, hearts.as_ref());
            let about = About::opened(db, &cx.ui.pool, Subject::Artist(id));
            Ok(Some(ArtistPage {
                frame: Frame::of(cx, Section::Artists, artist.name.as_str()),
                heart: Hearts::read(db, &cx.user, heart::Kind::Artist).map(|h| h.of(id)),
                share: Shared::region(&cx.user),
                albums: tiles(albums),
                features: tiles(features),
                about: about.into_live(&cx.ui),
                artist,
            }))
        });
        let found = read.await?;
        Ok(found.ok_or_else(|| cx.refuse(Section::Artists, Refusal::NotFound))?)
    }
}

#[post("/artist/{id}/share")]
pub(in crate::ui) struct ShareArtist {
    id: i64,
}

pub(in crate::ui) async fn share(
    State(s): State<UiState>,
    Extension(user): Extension<AuthUser>,
    ShareArtist { id }: ShareArtist,
) -> Result<Shared, (StatusCode, String)> {
    share::make(s, user, ShareTarget::Artist(id)).await
}

#[cfg(test)]
mod tests {
    use crate::ui::fixture::*;

    #[tokio::test]
    async fn an_artist_page_lists_the_records_they_feature_on() {
        let f = setup(true);
        let artist = {
            let db = Database::open(&f.dir.path().join("koan.db")).unwrap();
            let file = f.dir.path().join("guest.flac");
            std::fs::write(&file, b"0123456789").unwrap();
            let mut m = meta(&file, "Guest Spot", 1);
            m.album = "Other People".into();
            m.album_artist = Some("Bob Ostertag".into());
            queries::upsert_track(&db.conn, &m).unwrap();
            queries::tracks_by_ids(&db.conn, &[f.track_id]).unwrap()[0]
                .artist_id
                .unwrap()
        };
        let req = authed(&f.state, &format!("/artist/{artist}"))
            .body(Body::empty())
            .unwrap();
        let html = send(&f.app, req).await.body;
        let (own, features) = html
            .split_once(">Features on</h2>")
            .unwrap_or_else(|| panic!("a Features on section: {html}"));
        assert!(own.contains("Hymn &#60;to&#62; Moisture"), "{html}");
        assert!(!own.contains("Other People"), "{html}");
        assert!(features.contains("Other People"), "{html}");
    }
}
