//! Records as tiles: the album grid, an artist's records, a shelf's.

use askamastar::view;
use koan_core::db::queries::AlbumRow;
use koan_kit_web as kit;

use super::covers::Versions;
use super::credit::{Credit, Credits};
use super::heart::{Heart, Hearts};
use crate::covers::GRID;
use crate::ui::media::Cover;
use crate::ui::page::album::Album;

/// Record tiles, each with its heart over the corner where the account may
/// favourite.
#[view("parts/tiles.html")]
pub(in crate::ui) struct Tiles {
    tiles: Vec<Tile>,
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
        }
    }

    pub(in crate::ui) fn len(&self) -> usize {
        self.tiles.len()
    }
}
