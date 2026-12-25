//! A track's properties: which file on the server it is, what each of its
//! sources says, and the ids that name it. Read-only, for finding out why a
//! record turns up twice or the wrong file plays.
//!
//! Paths describe the server's filesystem, so only an admin is shown them.
//!
//! A page like any other, reached from a track row's menu.

use askamastar::{Page, get, view};
use axum::response::Result;
use koan_core::db::connection::DbError;
use koan_core::db::queries::{self, AlbumRow, TrackMeta, TrackRow, UidKind};
use koan_kit_web as kit;
use rusqlite::Connection;

use crate::share::duration;
use crate::ui::cx::Cx;
use crate::ui::frame::Frame;
use crate::ui::frame::Refusal;
use crate::ui::frame::Section;
use crate::ui::is_admin;
use crate::ui::parts::credit::{Credit, Credits, Link};

#[get("/track/{id}/properties")]
pub struct Properties {
    id: i64,
}

#[view("_signed-in/_shell/track/$id/properties/page.html")]
pub struct PropertiesPage {
    frame: Frame,
    track: Track,
    /// The file on the server, for an admin.
    path: Option<String>,
}

/// What the library holds of one track.
struct Track {
    row: TrackRow,
    album: Option<AlbumRow>,
    credit: Credit,
    album_credit: Credit,
    uid: Option<String>,
    album_uid: Option<String>,
    sources: Vec<TrackMeta>,
}

impl Track {
    fn read(conn: &Connection, id: i64) -> Result<Option<Self>, DbError> {
        let Some(row) = queries::tracks_by_ids(conn, &[id])?.pop() else {
            return Ok(None);
        };
        let album = match row.album_id {
            Some(album) => queries::get_album(conn, album)?,
            None => None,
        };
        let uid = |kind, id| Ok::<_, DbError>(queries::uids_for(conn, kind, [id])?.remove(&id));
        let credits = Credits::load(conn, std::slice::from_ref(&row), &[]);
        let filed = album.as_ref().map(|a| a.artist_id);
        Ok(Some(Self {
            credit: Credit::links(credits.track(&row)),
            album_credit: Credit::links(credits.album(row.album_id, &row.album_artist_name, filed)),
            uid: uid(UidKind::Track, id)?,
            album_uid: match row.album_id {
                Some(album) => uid(UidKind::Album, album)?,
                None => None,
            },
            sources: queries::sources_of_track(conn, id)?,
            row,
            album,
        }))
    }

    /// The first of its sources to say `what`.
    fn first(&self, what: fn(&TrackMeta) -> Option<String>) -> Option<String> {
        self.sources.iter().find_map(what)
    }

    /// Its tags as the library holds them.
    fn tags(&self) -> askama::Result<kit::Pairs<'_>> {
        let (t, album) = (&self.row, self.album.as_ref());
        let number = |n: Option<i32>| n.map(|n| n.to_string());
        let record = Link::album(t.album_id, t.album_title.clone());
        Ok(kit::Pairs::new()
            .optional("Title", t.title.as_str())
            .optional("Artist", kit::Markup::render(&self.credit)?)
            .optional("Album artist", kit::Markup::render(&self.album_credit)?)
            .optional("Album", kit::Markup::render(&record)?)
            .optional("Disc", number(t.disc))
            .optional("Track", number(t.track_number))
            .optional("Discs", number(album.and_then(|a| a.total_discs)))
            .optional(
                "Date",
                album
                    .and_then(|a| a.date.clone())
                    .or_else(|| self.first(|m| m.date.clone())),
            )
            .optional("Genre", t.genre.as_deref())
            .optional("Codec", t.codec.as_deref())
            .optional("Sample rate", t.sample_rate.map(|r| format!("{r} Hz")))
            .optional("Bit depth", t.bit_depth.map(|b| format!("{b} bit")))
            .optional("Length", duration(t.duration_ms))
            .optional(
                "Size",
                self.first(|m| m.size_bytes.map(|b| format!("{b} bytes"))),
            )
            .optional("Track uid", self.uid.as_deref())
            .optional("Album uid", self.album_uid.as_deref())
            .optional("MusicBrainz recording", self.first(|m| m.mbid.clone()))
            .optional("MusicBrainz release", self.first(|m| m.album_mbid.clone())))
    }
}

impl PropertiesPage {
    fn heading(&self, source: &TrackMeta) -> &'static str {
        if source.source == "remote" {
            "From the remote server"
        } else {
            "From the file"
        }
    }

    fn fields(&self, source: &TrackMeta) -> kit::Pairs<'static> {
        source.clone().info_fields().into_iter().collect()
    }
}

impl Page for Properties {
    type Cx = Cx;
    type View = PropertiesPage;

    async fn load(&self, cx: &Cx) -> Result<PropertiesPage> {
        let id = self.id;
        let read = cx.read(Section::Tracks, move |db, _| Track::read(db, id));
        let found = read.await?;
        let mut track = found.ok_or_else(|| cx.refuse(Section::Tracks, Refusal::NotFound))?;
        let mut path = crate::subsonic::track_file_path(&track.row).map(str::to_owned);
        if !is_admin(&cx.user) {
            path = None;
            for source in &mut track.sources {
                source.path = None;
                source.server_path = None;
            }
        }
        Ok(PropertiesPage {
            frame: Frame::of(
                cx,
                Section::Tracks,
                format!("{} · Properties", track.row.title),
            ),
            track,
            path,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::ui::fixture::*;

    #[tokio::test]
    async fn track_properties_show_the_file_path_to_admins_only() {
        let f = setup(true);
        let db = Database::open(f.state.pool.path()).unwrap();
        let boss = queries::auth::create_user(&db.conn, "boss", "sesame", Role::Admin).unwrap();
        let admin =
            auth::mint_access_token(&f.state.private_pem, boss, "boss", Role::Admin, 900).unwrap();
        let uri = format!("/track/{}/properties", f.track_id);
        let path = f.dir.path().join("a.flac").to_string_lossy().into_owned();

        let r = send(
            &f.app,
            get(&uri)
                .header(header::COOKIE, format!("koan_access={admin}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(r.body.contains(&path), "{}", r.body);
        assert!(r.body.contains("Wet &#60;Moss&#62; &#38; Stone"));

        let r = send(&f.app, authed(&f.state, &uri).body(Body::empty()).unwrap()).await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(!r.body.contains(&path), "{}", r.body);
        assert!(!r.body.contains("a.flac"));
        assert!(r.body.contains("Wet &#60;Moss&#62; &#38; Stone"));
        assert!(r.body.contains("FLAC"));

        let r = send(
            &f.app,
            authed(&f.state, "/track/999999/properties")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(r.status, StatusCode::NOT_FOUND);
    }
}
