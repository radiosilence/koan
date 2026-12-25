//! Covers as a page asks for them: each record's cover version is when its
//! files last changed, and a cover's address carries it, so the address
//! changes whenever the art might have and the browser can keep each one for
//! good. One query for a page of records.

use std::collections::HashMap;

use koan_core::db::queries::{self, TrackRow};
use koan_kit_web as kit;

use crate::covers::{GRID, SIZES};
use crate::ui::routes::_signed_in::ui::Cover;

/// A tile is some 170 points wide, on a phone and on a desk. A phone has three
/// pixels to a point, and would be sent the larger file for every one, three
/// times the bytes on the slowest line of all: it is told of less, and takes
/// the smaller.
const TILE: &str = "(max-width: 720px) 100px, 200px";
/// The same where, under 370 points, there is room for one column alone and a
/// tile is as wide as the page: `.tiles`, and not the pieces of a long list.
const TILE_OR_PAGE: &str = "(max-width: 369px) 100vw, (max-width: 720px) 100px, 200px";
/// `hero-cover` is 132 points.
const HERO: &str = "100px";

/// Each record's cover version.
#[derive(Default)]
pub struct Versions(HashMap<i64, i64>);

impl Versions {
    /// The versions of `albums`' covers.
    pub(in crate::ui) fn of(conn: &rusqlite::Connection, album_ids: &[i64]) -> Self {
        Self(queries::album_file_versions(conn, album_ids).unwrap_or_default())
    }

    pub(in crate::ui) fn of_tracks(conn: &rusqlite::Connection, tracks: &[TrackRow]) -> Self {
        let mut ids: Vec<i64> = tracks.iter().filter_map(|t| t.album_id).collect();
        ids.sort_unstable();
        ids.dedup();
        Self::of(conn, &ids)
    }

    /// `album`'s cover at `size`.
    pub(in crate::ui) fn cover(&self, album: i64, size: u32) -> Cover {
        Cover::at(album)
            .size(Some(size))
            .v(Some(self.0.get(&album).copied().unwrap_or(0)))
    }
}

/// A picture of `cover`, in the smaller of two files where that is enough.
fn picture(cover: &Cover, sizes: &'static str) -> kit::Artwork<'static> {
    let (small, large) = (SIZES[1], GRID);
    let at = |size| cover.clone().size(Some(size)).to_string();
    kit::Artwork::new(at(large))
        .size(large)
        .smaller(small, at(small))
        .sizes(sizes)
}

/// `cover` on a tile of a grid, which is in a piece of a long list or not.
pub(in crate::ui) fn tile(cover: &Cover, in_piece: bool) -> kit::Artwork<'static> {
    let sizes = if in_piece { TILE } else { TILE_OR_PAGE };
    picture(cover, sizes).lazy(true).watched(false)
}

/// `cover` at the head of a page.
pub(in crate::ui) fn hero(cover: &Cover) -> kit::Artwork<'static> {
    picture(cover, HERO)
}
