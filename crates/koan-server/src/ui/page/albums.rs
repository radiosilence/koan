//! Albums: every record the filters let through, in their order, as tiles.
//! Whole, as the apps list them: the covers load lazily, so the page costs
//! markup and not images.

use askamastar::{Address, Page, get, view};
use axum::response::Result;
use koan_core::db::queries;
use koan_core::shelves;
use koan_kit_web as kit;

use super::Section;
use crate::ui::cx::Cx;
use crate::ui::frame::Frame;
use crate::ui::parts::browse::{self, Browse, Kind, Sort, Toolbar, flag};
use crate::ui::parts::covers::Versions;
use crate::ui::parts::credit::Credits;
use crate::ui::parts::heart::{self, Hearts};
use crate::ui::parts::tile::Tiles;

/// The records, as a [`Browse`] narrows and orders them.
#[get("/albums")]
pub(in crate::ui) struct Albums {
    sort: Option<Sort>,
    seed: Option<i64>,
    q: String,
    #[serde(deserialize_with = "flag")]
    fav: bool,
    #[serde(deserialize_with = "flag")]
    recent: bool,
    #[serde(deserialize_with = "flag")]
    lossless: bool,
    codec: String,
    from: Option<i32>,
    to: Option<i32>,
    genre: String,
}

impl From<Albums> for Browse {
    fn from(at: Albums) -> Self {
        Self {
            sort: at.sort,
            seed: at.seed,
            q: at.q,
            fav: at.fav,
            recent: at.recent,
            lossless: at.lossless,
            codec: at.codec,
            from: at.from,
            to: at.to,
            genre: at.genre,
            page: 0,
        }
    }
}

/// The server's own address, which opens on the records.
#[get("/")]
pub(in crate::ui) struct Home;

#[view("albums/page.html")]
pub(in crate::ui) struct AlbumsPage {
    frame: Frame,
    filtered: bool,
    toolbar: Toolbar,
    tiles: Tiles,
}

impl Page for Albums {
    type Cx = Cx;
    type View = AlbumsPage;

    async fn load(&self, cx: &Cx) -> Result<AlbumsPage> {
        let browse = Browse::from(self.clone()).seeded();
        let by = browse.clone();
        let read = cx.read(Section::Albums, move |db, cx| {
            let albums = queries::list_albums(db, &by.albums(cx.user.user_id, shelves::now()))?;
            let ids: Vec<i64> = albums.iter().map(|a| a.id).collect();
            let tiles = Tiles::of(
                albums,
                &Versions::of(db, &ids),
                &Credits::load(db, &[], &ids),
                Hearts::read(db, &cx.user, heart::Kind::Album).as_ref(),
            );
            Ok((tiles, browse::options(&cx.ui, db)))
        });
        let (tiles, options) = read.await?;
        Ok(AlbumsPage {
            frame: Frame::of(cx, Section::Albums, "Albums"),
            filtered: browse.filtered(),
            toolbar: Toolbar {
                kind: Kind::Albums,
                form: Self::at().live_form(),
                reset: Self::at().to_string(),
                reshuffle: (browse.sort == Some(Sort::Random))
                    .then(|| self.clone().seed(None::<i64>).to_string()),
                browse,
                options,
            },
            tiles,
        })
    }
}

impl Page for Home {
    type Cx = Cx;
    type View = AlbumsPage;

    async fn load(&self, cx: &Cx) -> Result<AlbumsPage> {
        Albums::at().load(cx).await
    }
}

#[cfg(test)]
mod tests {
    use crate::ui::fixture::*;

    #[tokio::test]
    async fn a_filter_is_on_in_every_address_that_has_said_so() {
        let f = setup(true);
        for (query, on) in [
            ("fav=1", true),
            ("fav=true", true),
            ("fav=on", true),
            ("fav=0", false),
            ("fav=", false),
            ("fav=false", false),
            ("", false),
        ] {
            let at = format!("/albums?{query}");
            let r = send(&f.app, authed(&f.state, &at).body(Body::empty()).unwrap()).await;
            assert_eq!(r.status, StatusCode::OK, "{at}");
            assert_eq!(
                r.body.contains("name=\"fav\" value=\"true\" checked"),
                on,
                "{at}"
            );
            assert_eq!(r.body.contains("No albums match."), on, "{at}");
        }
    }

    #[tokio::test]
    async fn the_servers_own_address_shows_the_albums_and_neither_is_kept() {
        let f = setup(true);
        for at in ["/", "/albums"] {
            let r = send(&f.app, authed(&f.state, at).body(Body::empty()).unwrap()).await;
            assert_eq!(r.status, StatusCode::OK, "{at}");
            assert!(r.body.contains("<title>Albums · kōan</title>"), "{at}");
            assert!(r.body.contains("Hymn &#60;to&#62; Moisture"), "{at}");
            assert_eq!(r.headers[header::CACHE_CONTROL], "no-store", "{at}");
            assert_eq!(r.headers["x-robots-tag"], "noindex, nofollow", "{at}");
            assert_eq!(r.headers[header::X_FRAME_OPTIONS], "DENY", "{at}");
            let policy = r.headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
            assert!(
                crate::share::import_map_allowed(&r.body, policy),
                "{policy}"
            );
        }
    }
}
