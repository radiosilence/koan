//! Albums: every record the filters let through, in their order, as tiles. A
//! page has the first of them and grows as it is scrolled: a phone that is
//! given thousands at once hears no tap until it has laid them out.

use askamastar::{Address, Page, get, view};
use axum::response::Result;
use koan_core::db::queries::{self, AlbumQuery};
use koan_core::shelves;
use koan_kit_web as kit;

use super::Section;
use crate::html::Html;
use crate::ui::cx::Cx;
use crate::ui::frame::Frame;
use crate::ui::parts::browse::{self, Browse, Kind, Toolbar, browser};
use crate::ui::parts::count;
use crate::ui::parts::covers::Versions;
use crate::ui::parts::credit::Credits;
use crate::ui::parts::heart::{self, Hearts};
use crate::ui::parts::tile::Tiles;

/// Tiles on a page as it opens, and how many more each time its end is near.
const PAGE: u32 = 60;

browser! {
    /// The records, as a [`Browse`] narrows and orders them, and how many of
    /// them are shown.
    Albums at "/albums", #[default(PAGE)] shown: u32
}

/// The server's own address, which opens on the records.
#[get("/")]
pub(in crate::ui) struct Home {
    #[default(PAGE)]
    shown: u32,
}

#[view("albums/page.html")]
pub(in crate::ui) struct AlbumsPage {
    frame: Frame,
    /// How many the filters let through, where any is on.
    found: Option<u64>,
    toolbar: Toolbar,
    tiles: Tiles,
    /// The link to the page with more of them.
    more: Option<Html>,
}

impl AlbumsPage {
    fn counted(&self, found: &u64) -> String {
        count(*found, "album", "albums")
    }

    /// The first `shown` that `browse` lets through. `with` is the link to
    /// the same page with that many.
    async fn of(
        cx: &Cx,
        browse: Browse,
        shown: u32,
        with: impl Fn(u32) -> Html + Send,
    ) -> Result<Self> {
        let by = browse.clone();
        let read = cx.read(Section::Albums, move |db, cx| {
            let by = AlbumQuery {
                limit: Some(shown),
                ..by.albums(cx.user.user_id, shelves::now())
            };
            let (albums, total) = queries::list_albums_counted(db, &by)?;
            let ids: Vec<i64> = albums.iter().map(|a| a.id).collect();
            let tiles = Tiles::of(
                albums,
                &Versions::of(db, &ids),
                &Credits::load(db, &[], &ids),
                Hearts::read(db, &cx.user, heart::Kind::Album).as_ref(),
            );
            Ok((tiles, total, browse::options(&cx.ui, db)))
        });
        let (tiles, total, options) = read.await?;
        Ok(Self {
            frame: Frame::of(cx, Section::Albums, "Albums"),
            found: browse.filtered().then_some(total),
            toolbar: Toolbar::of::<Albums>(browse, Kind::Albums, options),
            tiles,
            more: (u64::from(shown) < total).then(|| with(shown.saturating_add(PAGE))),
        })
    }
}

impl Page for Albums {
    type Cx = Cx;
    type View = AlbumsPage;

    async fn load(&self, cx: &Cx) -> Result<AlbumsPage> {
        // The rest of a random order is of the same shuffle.
        let browse = Browse::from(self.clone()).seeded();
        let at: Self = browse.clone().into();
        AlbumsPage::of(cx, browse, self.shown, |n| at.clone().shown(n).more()).await
    }
}

impl Page for Home {
    type Cx = Cx;
    type View = AlbumsPage;

    async fn load(&self, cx: &Cx) -> Result<AlbumsPage> {
        let all = Browse::default();
        AlbumsPage::of(cx, all, self.shown, |n| Self::at().shown(n).more()).await
    }
}

#[cfg(test)]
mod tests {
    use crate::ui::fixture::*;

    #[tokio::test]
    async fn a_page_has_the_first_of_a_library_and_leads_to_more() {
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
        let drawn = async |at: &str| {
            let r = send(&f.app, authed(&f.state, at).body(Body::empty()).unwrap()).await;
            assert_eq!(r.status, StatusCode::OK, "{at}");
            let more = r.body.split_once("\" data-visit=\"more\"").map(|(to, _)| {
                let (_, href) = to.rsplit_once("href=\"").unwrap();
                href.replace("&#38;", "&")
            });
            let tiles = r
                .body
                .split("<a class=\"group flex min-w-0 flex-col")
                .skip(1);
            let tiles = tiles.map(|tile| tile.split('"').nth(2).unwrap().to_owned());
            let rows = r.body.matches("<li><a class=\"flex min-w-0 items-baseline");
            (tiles.collect::<Vec<_>>(), rows.count(), more)
        };
        for at in ["/", "/albums"] {
            let (first, _, more) = drawn(at).await;
            assert_eq!(first.len(), 60, "{at}");
            assert_eq!(more, Some(format!("{at}?shown=120")));
            let (all, _, more) = drawn(&format!("{at}?shown=240")).await;
            assert_eq!((all.len(), more), (200, None), "{at}");
            assert_eq!(all[..60], first, "{at}");
        }
        let (_, artists, more) = drawn("/artists").await;
        assert_eq!(
            (artists, more.as_deref()),
            (150, Some("/artists?shown=300"))
        );

        // More of a random order is more of the same one.
        let (first, _, more) = drawn("/albums?sort=random").await;
        let (longer, _, _) = drawn(&more.unwrap()).await;
        assert_eq!((longer.len(), &longer[..60]), (120, &first[..]));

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
