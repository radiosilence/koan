//! Albums: every record the filters let through, in their order, as tiles. A
//! page has the first of them, and its script asks for the rest by itself and
//! puts it after them a part at a time: a phone that is given thousands at once
//! hears no tap until it has laid them out.

use askamastar::{Page, get, view};
use axum::response::Result;
use koan_core::db::connection::DbError;
use koan_core::db::queries::{self, AlbumQuery};
use koan_core::shelves;
use koan_kit_web as kit;

use super::Section;
use crate::ui::cx::Cx;
use crate::ui::frame::Frame;
use crate::ui::parts::browse::{self, Browse, Kind, Toolbar, browser};
use crate::ui::parts::count;
use crate::ui::parts::covers::Versions;
use crate::ui::parts::credit::Credits;
use crate::ui::parts::heart::{self, Hearts};
use crate::ui::parts::tile::Tiles;

/// Tiles in a part of the list. On a phone each is a grid of its own, so this
/// divides by two, three and four.
const PART: usize = 24;
/// Those that the page has as it opens: more than a large window shows.
const FIRST: u32 = 72;

browser! {
    /// The records, as a [`Browse`] narrows and orders them.
    Albums at "/albums"
}

browser! {
    /// Those after the first `after` of them, in parts.
    Rest at "/ui/albums/rest", after: u32
}

#[view("albums/rest.html")]
pub(in crate::ui) struct RestTiles {
    parts: Vec<Tiles>,
}

/// The server's own address, which opens on the records.
#[get("/")]
pub(in crate::ui) struct Home;

#[view("albums/page.html")]
pub(in crate::ui) struct AlbumsPage {
    frame: Frame,
    /// How many the filters let through, where any is on.
    found: Option<u64>,
    toolbar: Toolbar,
    parts: Vec<Tiles>,
    /// Where those after them are, if there are any.
    rest: Option<Rest>,
}

/// The records `browse` lets through after the first `after`, `limit` at most,
/// and how many it lets through in all.
fn read(
    db: &rusqlite::Connection,
    cx: &Cx,
    browse: &Browse,
    after: u32,
    limit: u32,
) -> std::result::Result<(Vec<Tiles>, u64), DbError> {
    let by = AlbumQuery {
        limit: Some(limit),
        offset: after,
        ..browse.albums(cx.user.user_id, shelves::now())
    };
    let (albums, total) = queries::list_albums_counted(db, &by)?;
    let ids: Vec<i64> = albums.iter().map(|a| a.id).collect();
    let (versions, credits) = (Versions::of(db, &ids), Credits::load(db, &[], &ids));
    let hearts = Hearts::read(db, &cx.user, heart::Kind::Album);
    let mut albums = albums.into_iter().peekable();
    let mut parts = Vec::new();
    while albums.peek().is_some() {
        let part = albums.by_ref().take(PART).collect();
        parts.push(Tiles::of(part, &versions, &credits, hearts.as_ref()));
    }
    Ok((parts, total))
}

impl AlbumsPage {
    fn counted(&self, found: &u64) -> String {
        count(*found, "album", "albums")
    }

    async fn of(cx: &Cx, browse: Browse) -> Result<Self> {
        let by = browse.clone();
        let (parts, total, options) = cx
            .read(Section::Albums, move |db, cx| {
                let (parts, total) = read(db, cx, &by, 0, FIRST)?;
                Ok((parts, total, browse::options(&cx.ui, db)))
            })
            .await?;
        let rest = (total > u64::from(FIRST)).then(|| Rest {
            after: FIRST,
            ..browse.clone().into()
        });
        Ok(Self {
            frame: Frame::of(cx, Section::Albums, "Albums"),
            found: browse.filtered().then_some(total),
            toolbar: Toolbar::of::<Albums>(browse, Kind::Albums, options),
            parts,
            rest,
        })
    }
}

impl Page for Albums {
    type Cx = Cx;
    type View = AlbumsPage;

    async fn load(&self, cx: &Cx) -> Result<AlbumsPage> {
        // The rest of a random order is of the same shuffle.
        AlbumsPage::of(cx, Browse::from(self.clone()).seeded()).await
    }
}

impl Page for Home {
    type Cx = Cx;
    type View = AlbumsPage;

    async fn load(&self, cx: &Cx) -> Result<AlbumsPage> {
        AlbumsPage::of(cx, Browse::default()).await
    }
}

pub(in crate::ui) async fn rest(cx: Cx, at: Rest) -> Result<RestTiles> {
    let (after, browse) = (at.after, Browse::from(at));
    let read = cx.read(Section::Albums, move |db, cx| {
        read(db, cx, &browse, after, u32::MAX)
    });
    let (parts, _) = read.await?;
    Ok(RestTiles { parts })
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
        let get = async |at: String| {
            let r = send(&f.app, authed(&f.state, &at).body(Body::empty()).unwrap()).await;
            assert_eq!(r.status, StatusCode::OK, "{at}");
            r.body
        };
        let rest_of = |html: &str| {
            let (_, at) = html.split_once("data-rest=\"")?;
            Some(at.split('"').next().unwrap().replace("&#38;", "&"))
        };
        for at in ["/", "/albums", "/albums?sort=title", "/albums?sort=random"] {
            let page = get(at.to_owned()).await;
            let first = ids(&page);
            assert_eq!(first.len(), 72, "{at}");
            assert!(page.contains("data-after=\"72\""), "{at}");
            let rest = get(rest_of(&page).unwrap()).await;
            assert_eq!(rest.matches("<div class=\"part\">").count(), 6, "{at}");
            assert_eq!(rest.matches("<!--part-->").count(), 6, "{at}");
            // Each album once, a random order's of the same shuffle.
            let all: HashSet<_> = first.into_iter().chain(ids(&rest)).collect();
            assert_eq!(all.len(), 200, "{at}");
        }
        let few = get("/albums?q=Album+19".to_owned()).await;
        assert!((1..72).contains(&ids(&few).len()));
        assert_eq!(rest_of(&few), None);

        let artists = get("/artists".to_owned()).await;
        let rows = artists.matches("<li><a class=\"flex min-w-0 items-baseline");
        assert_eq!(rows.count(), 150);
        assert!(artists.contains("href=\"/artists?shown=300\" data-visit=\"more\""));

        // What a filter finds is counted whole.
        let at = "/albums?q=Artist";
        let r = send(&f.app, authed(&f.state, at).body(Body::empty()).unwrap()).await;
        assert!(
            r.body.contains("text-muted\">200 albums</p>")
                || r.body.contains("text-muted\">199 albums</p>")
        );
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
