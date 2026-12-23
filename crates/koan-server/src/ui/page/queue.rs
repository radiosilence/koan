//! Queue: what plays next. The queue lives in the browser, with the player;
//! the player's script asks for its rows whenever it changes and the page is
//! shown, and the server draws them with the same row as every other list.

use std::collections::HashMap;

use askamastar::{Page, get, post, view};
use axum::response::Result;
use koan_core::db::queries::{self, TrackRow};
use koan_kit_web as kit;

use super::Section;
use crate::ui::cx::{Cx, Failed};
use crate::ui::frame::Frame;
use crate::ui::parts::track::{Lead, Row, Rows};
use crate::ui::parts::{Scrub, Transport};

#[get("/queue")]
pub(in crate::ui) struct Queue;

#[view("queue/page.html")]
pub(in crate::ui) struct QueuePage {
    frame: Frame,
    list: List,
}

/// The rows of one queue.
#[view("queue/list.html")]
pub(in crate::ui) struct List {
    /// The queue it was drawn for, as the player's script sent it, which asks
    /// again only when the one it holds differs.
    drawn: String,
    rows: Vec<Row>,
    /// Whether the queue goes on after them.
    part: bool,
}

impl List {
    fn more(&self) -> Option<kit::Button<'static>> {
        // Asked for as it comes into view, as the link at the end of a longer
        // list is.
        let more = kit::Button::link("More").data("act", "longer");
        self.part
            .then(|| more.datastar("on-intersect", "el.click()"))
    }
}

impl Page for Queue {
    type Cx = Cx;
    type View = QueuePage;

    /// The list is named as no queue is, so the player's script asks for its
    /// rows as soon as the page is shown.
    async fn load(&self, cx: &Cx) -> Result<QueuePage> {
        Ok(QueuePage {
            frame: Frame::of(cx, Section::Queue, "Queue"),
            list: List {
                drawn: "-".to_owned(),
                rows: Vec::new(),
                part: false,
            },
        })
    }
}

/// Draws the rows of the queue whose ids it is sent, in its order: `4,8,15`.
/// Of a long one it is sent the first and how many there are, `4,8,15/3000`,
/// and more of them as the end of the list comes into view.
#[post("/queue/rows")]
pub(in crate::ui) struct Draw {
    ids: String,
}

/// A track gone from the library draws no row, and the rest keep their places.
pub(in crate::ui) async fn draw(cx: Cx, Draw { ids: drawn }: Draw) -> Result<List, Failed> {
    let (ids, part) = match drawn.split_once('/') {
        Some((first, _)) => (first, true),
        None => (drawn.as_str(), false),
    };
    let ids = ids.split(',').filter(|id| !id.is_empty());
    let ids: Result<Vec<i64>, _> = ids.map(str::parse).collect();
    let ids = ids.map_err(|_| Failed::refused("That is not a queue."))?;
    let list = cx.act(move |db, cx| {
        let mut unique = ids.clone();
        unique.sort_unstable();
        unique.dedup();
        let tracks = queries::tracks_by_ids(&db.conn, &unique)?;
        let rows = Rows::read(&db.conn, &cx.user, &tracks);
        let tracks: HashMap<i64, TrackRow> = tracks.into_iter().map(|t| (t.id, t)).collect();
        let placed = ids.iter().enumerate();
        let placed = placed.filter_map(|(place, id)| {
            let track = tracks.get(id)?.clone();
            Some(rows.row(track, Lead::Queued(place)))
        });
        Ok(List {
            rows: placed.collect(),
            drawn,
            part,
        })
    });
    list.await
}

#[cfg(test)]
mod tests {
    use crate::ui::fixture::*;

    /// However much of a queue the script sends, the rows drawn are named by
    /// all of that, so the script, comparing it with the queue it holds, does
    /// not ask again. Those of a queue that goes on lead to more.
    #[tokio::test]
    async fn a_queue_is_drawn_as_far_as_it_was_sent_and_named_by_all_of_that() {
        let f = setup(true);
        let ids = vec![f.track_id.to_string(); 6000].join("%2C");
        let first = format!("ids={}%2C{}%2F6000", f.track_id, f.track_id);
        let r = send(&f.app, post_form(&f.state, "/queue/rows", &first)).await;
        let named = format!("data-drawn=\"{},{}/6000\"", f.track_id, f.track_id);
        assert!(r.body.contains(&named) && r.body.contains("data-act=\"longer\""));
        assert_eq!(r.body.matches("data-q=\"").count(), 2);

        let asked = post_form(&f.state, "/queue/rows", &format!("ids={ids}"));
        let r = send(&f.app, asked).await;
        assert_eq!(r.status, StatusCode::OK);
        let drawn = r
            .body
            .split("data-drawn=\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .unwrap();
        assert_eq!(drawn.split(',').count(), 6000);
        assert_eq!(r.body.matches("data-q=\"").count(), 6000);
        assert!(!r.body.contains("data-act=\"longer\""));
    }
}
