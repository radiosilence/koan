//! Records as tiles: the album grid, an artist's records, a shelf's.

use askamastar::view;
use koan_core::db::queries::AlbumRow;

use super::covers::{self, Versions};
use super::credit::{Credit, Credits};
use super::heart::{Heart, Hearts};
use crate::covers::GRID;
use crate::ui::routes::_signed_in::_shell::album::id::Album;
use crate::ui::routes::_signed_in::ui::Cover;

/// Record tiles, each with its heart over the corner where the account may
/// favourite.
#[view("parts/tiles.html")]
pub struct Tiles {
    tiles: Vec<Tile>,
    in_piece: bool,
}

struct Tile {
    id: i64,
    title: String,
    cover: Cover,
    artist: Credit,
    heart: Option<Heart>,
}

impl Tiles {
    pub(in crate::ui) fn of(
        albums: Vec<AlbumRow>,
        versions: &Versions,
        credits: &Credits,
        hearts: Option<&Hearts>,
    ) -> Self {
        let tile = |a: AlbumRow| Tile {
            id: a.id,
            cover: versions.cover(a.id, GRID),
            artist: Credit::quiet(credits.album(Some(a.id), &a.artist_name, Some(a.artist_id))),
            heart: hearts.map(|h| h.of(a.id)),
            title: a.title,
        };
        Self {
            tiles: albums.into_iter().map(tile).collect(),
            in_piece: false,
        }
    }

    /// As a piece of a long list (`Pieces`).
    pub(in crate::ui) fn in_piece(mut self) -> Self {
        self.in_piece = true;
        self
    }

    pub(in crate::ui) fn len(&self) -> usize {
        self.tiles.len()
    }
}
