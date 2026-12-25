//! A shelf's previews, as the apps' shelf lays them out: artists as pills,
//! records as tiles, and tracks as a list that plays on from the row picked.
//! Each section's heading links to the browser with the shelf as its filter
//! and counts what the shelf has in all; the preview may show fewer.
//! Favourites, Recently played and Search each draw one.

use askamastar::{Address as _, view};
use koan_core::db::connection::DbError;
use koan_core::db::queries::ArtistRow;
use koan_core::shelves::{self, Shelf};
use koan_kit_web as kit;
use rusqlite::Connection;

use super::browse::{Browse, Kind};
use super::covers::Versions;
use super::credit::Credits;
use super::heart::{self, Hearts};
use super::tile::Tiles;
use super::track::{Row, Rows};
use crate::auth::AuthUser;
use crate::ui::routes::_signed_in::_shell::albums::Albums;
use crate::ui::routes::_signed_in::_shell::artist::id::Artist;
use crate::ui::routes::_signed_in::_shell::artists::Artists;
use crate::ui::routes::_signed_in::_shell::tracks::Tracks;

/// A section for each kind the shelf has any of.
#[view("parts/shelf.html")]
pub struct Previews {
    artists: Option<Section<Artists, Vec<ArtistRow>>>,
    albums: Option<Section<Albums, Tiles>>,
    tracks: Option<Section<Tracks, Vec<Row>>>,
}

struct Section<A, T> {
    total: u64,
    /// The browser its heading opens, which lists them all.
    all: A,
    preview: T,
}

impl Previews {
    /// `shelf` for `user`, as it stands.
    pub(in crate::ui) fn read(
        conn: &Connection,
        user: &AuthUser,
        shelf: Shelf,
    ) -> Result<Self, DbError> {
        let found = shelves::summary(conn, shelf, user.user_id, shelves::now(), false)?;
        let artists = found.artists.preview;
        let (albums, tracks) = (found.albums.preview, found.tracks.preview);
        Ok(Self {
            artists: (!artists.is_empty()).then(|| Section {
                total: found.artists.total,
                all: Browse::of_shelf(shelf, Kind::Artists).into(),
                preview: artists,
            }),
            albums: (!albums.is_empty()).then(|| {
                let ids: Vec<i64> = albums.iter().map(|a| a.id).collect();
                Section {
                    total: found.albums.total,
                    all: Browse::of_shelf(shelf, Kind::Albums).into(),
                    preview: Tiles::of(
                        albums,
                        &Versions::of(conn, &ids),
                        &Credits::load(conn, &[], &ids),
                        Hearts::read(conn, user, heart::Kind::Album).as_ref(),
                    ),
                }
            }),
            tracks: (!tracks.is_empty()).then(|| Section {
                total: found.tracks.total,
                all: Browse::of_shelf(shelf, Kind::Tracks).into(),
                preview: Rows::read(conn, user, &tracks).numbered(tracks, 1),
            }),
        })
    }

    pub(in crate::ui) fn is_empty(&self) -> bool {
        self.artists.is_none() && self.albums.is_none() && self.tracks.is_none()
    }
}
