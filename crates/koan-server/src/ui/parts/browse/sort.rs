//! The browsers, and the orders each lists in.

use serde::{Deserialize, Serialize};

/// The order a browser lists in.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(in crate::ui) enum Sort {
    /// Recently added.
    Recent,
    Title,
    Artist,
    /// Year, newest first.
    Year,
    YearAsc,
    Random,
    Name,
    /// Most albums first.
    Albums,
    Album,
    Duration,
    /// Last played, while the recently played filter is on.
    Played,
    /// Best match, while a search narrows the listing.
    Best,
}

impl Sort {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Sort::Recent => "recent",
            Sort::Title => "title",
            Sort::Artist => "artist",
            Sort::Year => "year",
            Sort::YearAsc => "year-asc",
            Sort::Random => "random",
            Sort::Name => "name",
            Sort::Albums => "albums",
            Sort::Album => "album",
            Sort::Duration => "duration",
            Sort::Played => "played",
            Sort::Best => "best",
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Sort::Recent => "Recently added",
            Sort::Title => "Title",
            Sort::Artist => "Artist",
            Sort::Year => "Year, newest",
            Sort::YearAsc => "Year, oldest",
            Sort::Random => "Random",
            Sort::Name => "Name",
            Sort::Albums => "Most albums",
            Sort::Album => "Album",
            Sort::Duration => "Length",
            Sort::Played => "Last played",
            Sort::Best => "Best match",
        }
    }
}

/// Which browser.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::ui) enum Kind {
    Albums,
    Artists,
    Tracks,
}

impl Kind {
    /// The sorts it offers, as the macOS app offers them, the first the one
    /// it opens on.
    pub(super) fn sorts(self) -> &'static [Sort] {
        match self {
            Kind::Albums => &[
                Sort::Recent,
                Sort::Title,
                Sort::Artist,
                Sort::Year,
                Sort::YearAsc,
                Sort::Random,
            ],
            Kind::Artists => &[Sort::Name, Sort::Albums, Sort::Recent],
            Kind::Tracks => &[Sort::Artist, Sort::Title, Sort::Album, Sort::Duration],
        }
    }
}
