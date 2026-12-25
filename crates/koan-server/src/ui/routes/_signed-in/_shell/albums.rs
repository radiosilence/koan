//! Albums: every record the filters let through, in their order, as tiles.

use askamastar::{Address as _, Page, get, view};
use axum::response::Result;
use koan_core::db::queries::{self, AlbumQuery};
use koan_core::shelves;
use koan_kit_web as kit;

use crate::ui::cx::Cx;
use crate::ui::frame::Frame;
use crate::ui::frame::Section;
use crate::ui::parts::browse::{self, Browse, Kind, Sort, Toolbar, browser};
use crate::ui::parts::count;
use crate::ui::parts::covers::Versions;
use crate::ui::parts::credit::Credits;
use crate::ui::parts::heart::{self, Hearts};
use crate::ui::parts::pieces::{self, Pieces};
use crate::ui::parts::tile::Tiles;

/// The records, as a [`Browse`] narrows and orders them, and whether all
/// of them are drawn at once.
#[get("/albums")]
pub struct Albums {
    pub sort: Option<Sort>,
    pub seed: Option<i64>,
    pub q: String,
    #[serde(deserialize_with = "crate::ui::parts::browse::flag")]
    pub fav: bool,
    #[serde(deserialize_with = "crate::ui::parts::browse::flag")]
    pub recent: bool,
    #[serde(deserialize_with = "crate::ui::parts::browse::flag")]
    pub lossless: bool,
    pub codec: String,
    pub from: Option<i32>,
    pub to: Option<i32>,
    pub genre: String,
    pub whole: bool,
}

browser!(Albums, whole);

#[view("_signed-in/_shell/albums/page.html")]
pub struct AlbumsPage {
    frame: Frame,
    /// How many there are, and whether a filter chose them.
    total: u64,
    filtered: bool,
    toolbar: Toolbar,
    albums: Pieces<Tiles>,
}

impl AlbumsPage {
    fn counted(&self) -> String {
        count(self.total, "album", "albums")
    }

    pub async fn of(cx: &Cx, browse: Browse, whole: bool) -> Result<Self> {
        let by = browse.clone();
        let read = cx.read(Section::Albums, move |db, cx| {
            let hearts = Hearts::read(db, &cx.user, heart::Kind::Album);
            let library = queries::library_stamp(db)?;
            let by = AlbumQuery {
                limit: pieces::limit(whole),
                ..by.albums(cx.user.user_id, shelves::now())
            };
            let played = by.played.map(|played| played.stamp(db)).transpose()?;
            let version = pieces::version(library, hearts.as_ref(), played);
            let (albums, total) = queries::list_albums_counted(db, &by)?;
            let ids: Vec<i64> = albums.iter().map(|a| a.id).collect();
            let (covers, credits) = (Versions::of(db, &ids), Credits::load(db, &[], &ids));
            let options = browse::options(&cx.ui, db, library);
            Ok((albums, total, version, covers, credits, hearts, options))
        });
        let (albums, total, version, covers, credits, hearts, options) = read.await?;
        let all: Albums = browse.clone().into();
        let albums = Pieces::of(albums, total, &all.whole(true), version, |albums| {
            Tiles::of(albums, &covers, &credits, hearts.as_ref()).in_piece()
        });
        Ok(Self {
            frame: Frame::of(cx, Section::Albums, "Albums"),
            total,
            filtered: browse.filtered(),
            toolbar: Toolbar::of::<Albums>(browse, Kind::Albums, options),
            albums,
        })
    }
}

impl Page for Albums {
    type Cx = Cx;
    type View = AlbumsPage;

    async fn load(&self, cx: &Cx) -> Result<AlbumsPage> {
        let browse = Browse::from(self.clone());
        if let Some(seed) = browse.new_seed() {
            return Err(self.clone().seed(Some(seed)).redirect().into());
        }
        AlbumsPage::of(cx, browse, self.whole).await
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use crate::ui::fixture::*;

    #[tokio::test]
    async fn a_page_has_the_first_of_a_library_and_says_where_the_rest_is() {
        let f = setup(true);
        {
            let db = Database::open(f.state.pool.path()).unwrap();
            db.conn.execute_batch("BEGIN").unwrap();
            for n in 0..199 {
                let file = f.dir.path().join(format!("{n}.flac"));
                let mut m = meta(&file, "Track", 1);
                m.album = format!("Album {n}");
                m.artist = format!("Artist {n}");
                m.album_artist = Some(m.artist.clone());
                queries::upsert_track(&db.conn, &m).unwrap();
            }
            db.conn.execute_batch("COMMIT").unwrap();
        }
        let ids = |html: &str| -> Vec<String> {
            html.split("<a class=\"group flex min-w-0 flex-col")
                .skip(1)
                .map(|tile| tile.split('"').nth(2).unwrap().to_owned())
                .collect()
        };
        let get = async |at: &str| {
            let r = send(&f.app, authed(&f.state, at).body(Body::empty()).unwrap()).await;
            assert_eq!(r.status, StatusCode::OK, "{at}");
            r.body
        };
        // A random order has its seed in the address, for the way back to it.
        let random = {
            let at = authed(&f.state, "/albums?sort=random");
            let r = send(&f.app, at.body(Body::empty()).unwrap()).await;
            assert_eq!(r.status, StatusCode::SEE_OTHER);
            r.headers[header::LOCATION].to_str().unwrap().to_owned()
        };
        assert!(random.contains("seed="), "{random}");
        let rest_of = |html: &str| {
            let (before, _) = html.split_once("\" data-visit=\"rest\"")?;
            let (_, at) = before.rsplit_once("href=\"")?;
            Some(at.replace("&#38;", "&"))
        };
        for at in ["/", "/albums", "/albums?sort=title", &random] {
            let page = get(at).await;
            let first = ids(&page);
            assert_eq!(first.len(), 72, "{at}");
            assert!(page.contains(">All 200 albums</a>"), "{at}");
            let whole = get(&rest_of(&page).unwrap()).await;
            assert_eq!(whole.matches("<div class=\"tile-piece\">").count(), 9);
            assert_eq!(rest_of(&whole), None, "{at}");
            // Each album once, a random order's of the same shuffle.
            let all = ids(&whole);
            assert_eq!(all[..72], first, "{at}");
            assert_eq!(all.iter().collect::<HashSet<_>>().len(), 200, "{at}");
        }
        let few = get("/albums?q=Album+19").await;
        assert!((1..72).contains(&ids(&few).len()));
        assert_eq!(rest_of(&few), None);

        for (at, rows) in [("/artists", 72), ("/artists?whole=true", 200)] {
            let page = get(at).await;
            let found = page.matches("<a class=\"flex min-w-0 items-baseline");
            assert_eq!(found.count(), rows, "{at}");
            assert_eq!(rest_of(&page).is_some(), rows == 72, "{at}");
        }

        // What a filter finds is counted whole.
        let at = "/albums?q=Artist";
        let r = send(&f.app, authed(&f.state, at).body(Body::empty()).unwrap()).await;
        assert!(
            r.body.contains("text-muted\">200 albums</p>")
                || r.body.contains("text-muted\">199 albums</p>")
        );
    }

    /// A play moves nothing in the library, and yet what is listed by plays.
    #[tokio::test]
    async fn the_rest_of_what_was_played_is_another_once_something_plays() {
        let f = setup(true);
        let db = Database::open(f.state.pool.path()).unwrap();
        db.conn.execute_batch("BEGIN").unwrap();
        let mut played = Vec::new();
        for n in 0..80 {
            let mut m = meta(&f.dir.path().join(format!("{n}.flac")), "Track", 1);
            m.album = format!("Album {n}");
            m.artist = format!("Artist {n}");
            m.album_artist = Some(m.artist.clone());
            played.push(queries::upsert_track(&db.conn, &m).unwrap());
        }
        for track in &played {
            queries::record_play(&db.conn, 1, *track, None).unwrap();
        }
        db.conn.execute_batch("COMMIT").unwrap();
        let version = async |at: &str| {
            let r = send(&f.app, authed(&f.state, at).body(Body::empty()).unwrap()).await;
            let (_, version) = r.body.split_once("data-version=\"").expect(at);
            version.split('"').next().unwrap().to_owned()
        };
        for (at, moves) in [
            ("/albums?recent=true", true),
            ("/artists?recent=true", true),
            ("/albums", false),
        ] {
            let was = version(at).await;
            assert_eq!(version(at).await, was, "{at}");
            queries::record_play(&db.conn, 1, played[3], None).unwrap();
            assert_eq!(version(at).await != was, moves, "{at}");
        }
    }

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
