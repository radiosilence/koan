//! A track's row, as the library, a playlist, search, history and the queue
//! draw it: the same template everywhere. The player reads the track from
//! the row's data attributes, each address among them written here, so the
//! script formats none.

use askamastar::view;
use koan_core::db::queries::TrackRow;
use koan_core::helpers::credit_text;
use koan_kit_web as kit;
use rusqlite::Connection;

use super::covers::Versions;
use super::credit::{Credit, Credits, Link};
use super::heart::{Heart, Hearts, Kind, Mark};
use crate::auth::AuthUser;
use crate::ui::routes::_signed_in::_shell::album::id::{Album, ShareTrack};
use crate::ui::routes::_signed_in::_shell::history::Forget;
use crate::ui::routes::_signed_in::_shell::track::id::properties::Properties;
use crate::ui::routes::_signed_in::ui::{Audio, Cover};

/// What a page reads once for all its rows: covers, credits and hearts.
pub struct Rows {
    pub(in crate::ui) versions: Versions,
    pub(in crate::ui) credits: Credits,
    hearts: Option<Hearts>,
}

impl Rows {
    pub(in crate::ui) fn read(conn: &Connection, user: &AuthUser, tracks: &[TrackRow]) -> Self {
        Self {
            versions: Versions::of_tracks(conn, tracks),
            credits: Credits::load(conn, tracks, &[]),
            hearts: Hearts::read(conn, user, Kind::Song),
        }
    }

    pub(in crate::ui) fn hearts(&self) -> Option<&Hearts> {
        self.hearts.as_ref()
    }

    /// The row for `t`, with its credit and record under the title.
    pub(in crate::ui) fn row(&self, t: TrackRow, lead: Lead) -> Row {
        Row {
            lead,
            cover: t
                .album_id
                .map(|a| self.versions.cover(a, crate::covers::GRID)),
            credit: Credit::links(self.credits.track(&t)),
            credited: true,
            album: (!t.album_title.is_empty())
                .then(|| Link::album(t.album_id, t.album_title.clone())),
            heart: self.hearts.as_ref().map(|h| h.of(t.id)),
            shared: false,
            t,
        }
    }

    /// `tracks` in their order, numbered from `first`.
    pub(in crate::ui) fn numbered(&self, tracks: Vec<TrackRow>, first: usize) -> Vec<Row> {
        let numbered = tracks.into_iter().zip(first..);
        numbered
            .map(|(t, n)| self.row(t, Lead::Number(n)))
            .collect()
    }
}

/// What leads a row.
pub enum Lead {
    /// Its place in the list or on the record.
    Number(usize),
    /// A play in history: its time, and a box to pick it with.
    Played { time: String, play: i64 },
    /// A place in the queue, which the player plays from.
    Queued(usize),
    /// Nothing, nor anything after it: the track alone, for the player to read.
    Bare,
}

/// One track's row.
#[view("parts/track.html")]
pub struct Row {
    t: TrackRow,
    lead: Lead,
    cover: Option<Cover>,
    credit: Credit,
    /// Whether the credit is under the title, and the record there, if any.
    credited: bool,
    album: Option<Link>,
    heart: Option<Heart>,
    /// Whether it has a button sharing it: its album, cued to it.
    shared: bool,
}

impl Row {
    /// On its record's own page: the credit only where it is not the
    /// record's.
    pub(in crate::ui) fn on_its_record(mut self, credited: bool) -> Self {
        self.credited = credited;
        self.album = None;
        self
    }

    /// With a button sharing it, where the account may share and the page
    /// has the region to show the link in.
    pub(in crate::ui) fn shared(mut self, shared: bool) -> Self {
        self.shared = shared;
        self
    }

    /// The credit as text, for the player's now-playing metadata.
    fn text(&self) -> String {
        credit_text(&self.credit.parts)
    }

    /// The credit for the player's Now Playing, where it is more than one
    /// name.
    fn for_player(&self) -> Option<String> {
        let parts = &self.credit.parts;
        (parts.len() > 1 || parts.iter().any(|p| p.artist_id.is_some()))
            .then(|| super::credit::for_player(parts))
    }

    fn duration(&self) -> String {
        crate::share::duration(self.t.duration_ms)
    }

    fn bare(&self) -> bool {
        matches!(self.lead, Lead::Bare)
    }

    fn queued(&self) -> Option<usize> {
        match self.lead {
            Lead::Queued(i) => Some(i),
            _ => None,
        }
    }

    fn share(&self) -> Option<kit::Button<'static>> {
        let album = self.t.album_id.filter(|_| self.shared)?;
        Some(
            kit::Button::quiet("Share this track")
                .icon_only(crate::icon::EXPORT)
                .data("share", "track")
                .post(ShareTrack::at(album, self.t.id)),
        )
    }

    fn add(&self) -> kit::Button<'static> {
        if self.queued().is_some() {
            kit::Button::quiet("Remove from queue")
                .icon_only(crate::icon::REMOVE)
                .data("act", "remove")
        } else {
            kit::Button::quiet("Add to queue")
                .icon_only(crate::icon::ADD_TO_QUEUE)
                .data("act", "add")
        }
    }

    fn menu(&self) -> kit::Button<'static> {
        kit::Button::quiet("More")
            .icon_only(crate::icon::MORE)
            .class("wide:hidden")
            .data("act", "menu")
            .attr("aria-haspopup", "menu")
    }
}

#[cfg(test)]
mod tests {
    use crate::ui::fixture::*;

    #[tokio::test]
    async fn track_rows_carry_what_the_track_menu_needs() {
        let f = setup(true);
        let r = send(
            &f.app,
            authed(&f.state, &format!("/album/{}", f.album_id))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert!(
            r.body.contains("<div class=\"menu max-wide:"),
            "the shell's one menu"
        );
        let row = r
            .body
            .split("<li tabindex=\"0\" data-id=\"")
            .nth(1)
            .expect("a track row");
        let row = &row[..row.find("</li>").unwrap()];
        assert!(
            row.contains(&format!("data-album-href=\"/album/{}\"", f.album_id)),
            "for Go to Album"
        );
        assert!(row.contains(&format!(
            "data-properties=\"/track/{}/properties\"",
            f.track_id
        )));
        assert!(row.contains(&format!("data-src=\"/ui/stream/{}\"", f.track_id)));
        assert!(row.contains("data-act=\"menu\""), "the phone's way in");
        assert!(row.contains("data-fav="), "the heart the menu presses");
        assert!(row.contains("data-share="), "the share the menu presses");
    }
}
