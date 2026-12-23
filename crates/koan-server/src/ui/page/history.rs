//! What the signed-in account has listened to, most recent first.
//!
//! A list of plays, not of tracks: a record played three times is three rows.
//! The only grouping is the day, in the browser's own time zone, which the
//! UI's script leaves in the `koan_tz` cookie as minutes east of UTC.

use askamastar::{Address as _, Back, Changes, Page, get, post, view};
use axum::http::HeaderMap;
use axum::response::Result;
use chrono::{DateTime, Datelike, FixedOffset, TimeZone, Utc};
use koan_core::db::queries::{self, PlayHistoryRow};
use koan_core::smart::Field;
use koan_kit_web as kit;

use super::Section;
use crate::ui::cx::{Cx, Failed};
use crate::ui::frame::Frame;
use crate::ui::live::Topic;
use crate::ui::parts::track::{Lead, Row, Rows};

/// Plays on one page.
const PAGE: u32 = 300;

/// The id of the form that holds the plays, which the player's script knows
/// a play by.
const ID: &str = "history";

#[get("/history")]
pub(in crate::ui) struct History {
    page: u32,
}

#[view("history/page.html")]
pub(in crate::ui) struct HistoryPage {
    frame: Frame,
    at: History,
    /// Each play's row, after its day's heading where the day changes.
    plays: Vec<(Option<String>, Row)>,
    /// Whether there are earlier plays.
    more: bool,
}

impl Page for History {
    type Cx = (Cx, HeaderMap);
    type View = HistoryPage;

    async fn load(&self, (cx, headers): &(Cx, HeaderMap)) -> Result<HistoryPage> {
        let (at, zone) = (self.clone(), zone(headers));
        let frame = Frame::of(cx, Section::History, "History");
        let read = cx.read(Section::History, move |db, cx| {
            let (user, before) = (cx.user.user_id, at.page.saturating_mul(PAGE));
            let mut plays =
                queries::play_history_with_tracks(db, user, None, Some(PAGE + 1), before)?;
            let more = plays.len() > PAGE as usize;
            plays.truncate(PAGE as usize);
            let tracks: Vec<_> = plays.iter().map(|p| p.track.clone()).collect();
            let rows = Rows::read(db, &cx.user, &tracks);
            Ok(HistoryPage {
                frame,
                plays: by_day(plays, &rows, zone),
                more,
                at,
            })
        });
        read.await
    }

    /// A play recorded comes first on the first page. On an earlier one it
    /// would move the rows that are being read.
    fn changes(&self, (cx, _): &Self::Cx) -> Changes {
        let on_top = self.page == 0;
        let topic = on_top.then(|| Topic::History(cx.user.username.clone()));
        cx.ui.topics.follow(topic)
    }
}

impl HistoryPage {
    fn picked(&self) -> kit::Selection<'static> {
        kit::Selection::new(ID, Forget::PLAY)
    }

    fn bar(&self) -> kit::SelectionBar<'static> {
        let count = kit::SelectionCount::new("{} selected", "{} selected");
        let forget = kit::Button::standard("Forget")
            .bad()
            .data("forget", "picked")
            .post(Forget::at())
            .sends(ID);
        kit::SelectionBar::new(count.class("text-muted"))
            .inline()
            .action(kit::Selection::deselect("Deselect"))
            .action(forget)
    }
}

fn zone(headers: &HeaderMap) -> FixedOffset {
    crate::ui::cookie(headers, "koan_tz")
        .and_then(|m| m.parse::<i32>().ok())
        .filter(|m| m.abs() <= 18 * 60)
        .and_then(|m| FixedOffset::east_opt(m * 60))
        .unwrap_or(FixedOffset::east_opt(0).expect("zero is an offset"))
}

fn by_day(
    plays: Vec<PlayHistoryRow>,
    rows: &Rows,
    zone: FixedOffset,
) -> Vec<(Option<String>, Row)> {
    let now = Utc::now().with_timezone(&zone);
    let mut day = None;
    let rows = plays.into_iter().map(|play| {
        let at = zone.timestamp_opt(play.played_at, 0).single();
        let at = at.unwrap_or(now);
        let new = day.replace(at.date_naive()) != Some(at.date_naive());
        let lead = Lead::Played {
            time: at.format("%H:%M").to_string(),
            play: play.id,
        };
        (new.then(|| day_label(at, now)), rows.row(play.track, lead))
    });
    rows.collect()
}

fn day_label(day: DateTime<FixedOffset>, now: DateTime<FixedOffset>) -> String {
    let ago = now
        .date_naive()
        .signed_duration_since(day.date_naive())
        .num_days();
    match ago {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        2..=6 => day.format("%A").to_string(),
        _ if day.year() == now.year() => day.format("%A %-d %B").to_string(),
        _ => day.format("%-d %B %Y").to_string(),
    }
}

/// Forgets the plays picked.
#[post("/history/forget")]
pub(in crate::ui) struct Forget {
    play: Vec<i64>,
}

pub(in crate::ui) async fn forget(
    cx: Cx,
    back: Back,
    Forget { play }: Forget,
) -> Result<Back, Failed> {
    let forgot = cx.act(move |db, cx| {
        let user = &cx.user;
        queries::forget_shared_entries(&db.conn, user.user_id, &play)?;
        let counted = [Field::PlayCount, Field::LastPlayed];
        crate::clients::smart_activity(db, user.user_id, &counted);
        crate::clients::history_changed(&user.username);
        Ok(())
    });
    forgot.await?;
    Ok(back)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_are_named_as_near_as_they_are() {
        let zone = FixedOffset::east_opt(3600).unwrap();
        let now = zone.with_ymd_and_hms(2026, 10, 5, 0, 30, 0).unwrap();
        let at = |d, h| zone.with_ymd_and_hms(2026, 10, d, h, 0, 0).unwrap();
        assert_eq!(day_label(at(5, 0), now), "Today");
        assert_eq!(day_label(at(4, 23), now), "Yesterday");
        assert_eq!(day_label(at(1, 12), now), "Thursday");
        let earlier = zone.with_ymd_and_hms(2026, 9, 28, 12, 0, 0).unwrap();
        assert_eq!(day_label(earlier, now), "Monday 28 September");
        let last_year = zone.with_ymd_and_hms(2025, 12, 31, 9, 0, 0).unwrap();
        assert_eq!(day_label(last_year, now), "31 December 2025");
    }

    #[test]
    fn the_zone_is_the_browsers_and_utc_without_one() {
        let mut headers = HeaderMap::new();
        assert_eq!(zone(&headers).local_minus_utc(), 0);
        headers.insert(
            axum::http::header::COOKIE,
            "a=b; koan_tz=-300".parse().unwrap(),
        );
        assert_eq!(zone(&headers).local_minus_utc(), -300 * 60);
        headers.insert(axum::http::header::COOKIE, "koan_tz=99999".parse().unwrap());
        assert_eq!(zone(&headers).local_minus_utc(), 0, "nonsense is ignored");
    }
}

#[cfg(test)]
mod page_tests {
    use crate::ui::fixture::*;

    #[tokio::test]
    async fn history_lists_the_callers_own_plays_by_day_and_forgets_only_those() {
        let f = setup(true);
        let now = chrono::Utc::now().timestamp();
        let (mine, theirs) = {
            let db = Database::open(&f.dir.path().join("koan.db")).unwrap();
            let bob = queries::auth::create_user(&db.conn, "bob", "hunter3", Role::User).unwrap();
            let mine =
                queries::record_play_at(&db.conn, 1, f.track_id, now, None, "local").unwrap();
            queries::record_play_at(&db.conn, 1, f.track_id, now - 3 * 86_400, None, "local")
                .unwrap();
            let theirs =
                queries::record_play_at(&db.conn, bob, f.track_id, now, None, "local").unwrap();
            (mine, theirs)
        };
        let page = || {
            authed(&f.state, "/history")
                .header(header::COOKIE, "koan_tz=0")
                .body(Body::empty())
                .unwrap()
        };
        let r = send(&f.app, page()).await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(r.body.contains(">Today</li>"), "grouped by day");
        assert_eq!(
            r.body.matches("type=\"checkbox\"").count(),
            2,
            "alice's two plays, not bob's"
        );
        assert!(
            r.body.contains(&format!("value=\"{mine}\""))
                && !r.body.contains(&format!("value=\"{theirs}\""))
        );

        // Another account's play, named by id, is left alone.
        let picked = format!("play={theirs}&play={mine}");
        let r = send(&f.app, post_form(&f.state, "/history/forget", &picked)).await;
        assert_eq!(r.status, StatusCode::NO_CONTENT);
        let r = send(&f.app, page()).await;
        assert_eq!(r.body.matches("type=\"checkbox\"").count(), 1);
        let db = Database::open(&f.dir.path().join("koan.db")).unwrap();
        let left: Vec<i64> = db
            .conn
            .prepare("SELECT id FROM play_history ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .flatten()
            .collect();
        assert!(!left.contains(&mine), "alice's play is forgotten");
        assert!(left.contains(&theirs), "bob's is not");
        assert_eq!(left.len(), 2);
        // Recorded, so the account's devices forget it too; bob's is not.
        let forgotten: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM play_history_forgotten", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(forgotten, 1);
    }

    #[tokio::test]
    async fn a_play_shows_as_it_is_recorded_to_the_account_that_played_it() {
        use futures_util::StreamExt as _;

        let f = setup(true);
        let db = Database::open(&f.dir.path().join("koan.db")).unwrap();
        let bob = queries::auth::create_user(&db.conn, "bob", "hunter3", Role::User).unwrap();
        let page = |uri| authed(&f.state, uri).body(Body::empty()).unwrap();
        let earlier = send(&f.app, page("/history?page=1")).await;
        assert_eq!(earlier.attribute("data-live"), None, "it stays as it is");

        let opened = send(&f.app, page("/history")).await;
        let followed = following(&f.state, "/history", &opened);
        let followed = f.app.clone().oneshot(followed).await.unwrap();
        let mut events = followed.into_body().into_data_stream();
        let mut said = async |within| {
            let next =
                tokio::time::timeout(std::time::Duration::from_millis(within), events.next());
            let bytes = next.await.ok()??.unwrap();
            Some(String::from_utf8_lossy(&bytes).into_owned())
        };
        let play = |user, name| {
            let now = chrono::Utc::now().timestamp();
            queries::record_play_at(&db.conn, user, f.track_id, now, None, "local").unwrap();
            crate::clients::history_changed(name);
        };

        play(bob, "bob");
        assert_eq!(said(500).await, None);
        play(1, "alice");
        let sent = said(10_000).await.expect("the play");
        assert!(sent.contains("Wet &#60;Moss&#62;"), "{sent}");
    }
}
