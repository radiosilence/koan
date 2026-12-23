//! What the server keeps beside the library, for admins: the Library page's
//! Caches section. The cover cache's size against its budget, by size, the
//! warm's progress and the last sweep; the download cache where the server
//! syncs from another; the library's counts and its last scan. Read again as
//! the warm, a sweep or a scan moves.
//!
//! Transcodes are not listed: they are encoded as they stream and never kept.

use std::time::{Duration, SystemTime};

use askamastar::{Back, Changes, Part, post, view};
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Result;
use koan_core::db::queries::{self, LibraryStats};
use koan_kit_web as kit;

use crate::covers::{Report, Usage, WARMED, WarmState};
use crate::graphql::jobs::{JobRegistry, JobState, REREAD, SCAN, WATCH};
use crate::share::blocking;
use crate::ui::cx::Cx;
use crate::ui::live::Topic;
use crate::ui::{UiState, open};

#[view("library/caches.html")]
pub(in crate::ui) struct Caches {
    covers: Usage,
    report: Report,
    /// None where the library could not be counted.
    library: Option<LibraryStats>,
    downloads: Option<Downloads>,
    scan: Option<String>,
    /// When it was read, which the times on it are told from.
    now: SystemTime,
}

/// The download cache, where the server plays tracks from another server.
struct Downloads {
    used: String,
    limit: Option<String>,
    tracks: i64,
}

impl Part for Caches {
    type Key = ();
    type Cx = Cx;

    fn key(&self) {}

    async fn load((): (), cx: &Cx) -> Result<Self> {
        cx.admin()?;
        let ui = cx.ui.clone();
        // Lists the cover directory and counts the library.
        let read = blocking(move || {
            let db = open(&ui.pool)?;
            let library = queries::library_stats(&db.conn).ok();
            let now = SystemTime::now();
            Some(Self {
                covers: ui.covers.usage(&db.conn),
                report: ui.covers.report(),
                downloads: library.as_ref().and_then(downloads),
                library,
                scan: last_scan(&ui.jobs, now),
                now,
            })
        });
        Ok(read.await.ok_or(StatusCode::SERVICE_UNAVAILABLE)?)
    }

    fn changes((): (), cx: &Cx) -> Changes {
        cx.ui.topics.follow([Topic::Caches])
    }
}

impl Caches {
    fn bytes(&self, n: &u64) -> String {
        bytes(*n)
    }

    /// How far the warm that runs has got.
    fn progress(&self) -> Option<(usize, usize)> {
        let warm = &self.report.warm;
        (warm.state == WarmState::Running).then_some((warm.done, warm.total))
    }

    /// The covers by size, then the warm's passes and the last sweep.
    fn pairs(&self) -> kit::Pairs<'static> {
        let (warm, now) = (&self.report.warm, self.now);
        let mut pairs = kit::Pairs::new();
        for size in &self.covers.sizes {
            let without = if size.misses > 0 {
                format!(", {} without art", size.misses)
            } else {
                String::new()
            };
            pairs = pairs.pair(
                format!("{} px", size.size),
                format!("{} covers, {}{without}", size.covers, bytes(size.bytes)),
            );
        }
        pairs = pairs.pair("Warm", self.warm_state());
        if warm.state != WarmState::Running
            && let Some(finished) = warm.finished
        {
            let made = match warm.made {
                0 => "nothing to make".to_owned(),
                1 => "1 record's covers made".to_owned(),
                n => format!("{n} records' covers made"),
            };
            pairs = pairs.pair("Last pass", format!("{}, {made}", ago(finished, now)));
        }
        if let Some(next) = warm.next() {
            let next = until(next, now);
            pairs = pairs.pair("Next pass", format!("{next}, or when the library changes"));
        }
        let sweep = match &self.report.sweep {
            Some(sweep) => format!(
                "{}, {} covers removed ({})",
                ago(sweep.at, now),
                sweep.removed,
                bytes(sweep.bytes)
            ),
            None => "none needed since the server started".to_owned(),
        };
        pairs.pair("Last sweep", sweep)
    }

    fn warm_state(&self) -> String {
        let unwarmed = self.covers.unwarmed;
        let sizes = WARMED.map(|size| size.to_string()).join(" and ");
        let state = match self.report.warm.state {
            WarmState::Off => "Off: covers are made as they are asked for".to_owned(),
            WarmState::Running => format!("Making covers at {sizes}…"),
            WarmState::AtBudget => {
                "Paused: the cache is at its budget, so covers are made as asked".to_owned()
            }
            WarmState::Idle if unwarmed == 0 => format!("Every record has covers at {sizes}"),
            WarmState::Idle => "Idle".to_owned(),
        };
        if unwarmed > 0 {
            format!("{state}; {unwarmed} records without them yet")
        } else {
            state
        }
    }

    /// "Warm now", where it does anything.
    fn warm(&self) -> Option<kit::Button<'static>> {
        let unwarmed = self.covers.unwarmed;
        let warms = !matches!(self.report.warm.state, WarmState::Off | WarmState::Running);
        (warms && unwarmed > 0).then(|| {
            kit::Button::standard("Warm now").post(Warm::at()).confirm(
                format!("Make covers now for the {unwarmed} records without them?"),
                "Warm now",
            )
        })
    }

    /// "Clear covers", where there are any.
    fn clear(&self) -> Option<kit::Button<'static>> {
        let covers = self.covers.covers();
        (covers > 0).then(|| {
            let kept = bytes(self.covers.bytes);
            kit::Button::quiet("Clear covers").bad().post(Clear::at()).confirm(
                format!("Remove all {covers} kept covers ({kept})? Records show their covers again as they are asked for, and the warm makes the grid sizes again."),
                "Clear covers",
            )
        })
    }
}

fn downloads(stats: &LibraryStats) -> Option<Downloads> {
    if stats.cached_tracks == 0 {
        return None;
    }
    // Kept as a running count once measured; nothing on a server measures it
    // otherwise.
    static MEASURED: std::sync::Once = std::sync::Once::new();
    let cfg = koan_core::config::Config::cached();
    MEASURED.call_once(|| {
        koan_core::helpers::measure_cache(&cfg);
    });
    Some(Downloads {
        used: bytes(koan_core::helpers::cache_bytes()),
        limit: cfg.cache_limit_bytes().map(bytes),
        tracks: stats.cached_tracks,
    })
}

fn last_scan(jobs: &JobRegistry, now: SystemTime) -> Option<String> {
    let job = jobs.last_finished(&[SCAN, REREAD, WATCH])?;
    let finished = job.finished?;
    let took = finished.duration_since(job.started).unwrap_or_default();
    let outcome = if job.state == JobState::Failed {
        "failed"
    } else {
        "finished"
    };
    Some(format!(
        "{outcome} {}, taking {}",
        ago(finished, now),
        duration(took)
    ))
}

/// Removes every kept cover. The page asked first, naming how many.
#[post("/library/caches/clear")]
pub(in crate::ui) struct Clear;

pub(in crate::ui) async fn clear(
    State(s): State<UiState>,
    back: Back,
    _: Clear,
) -> Result<Back, StatusCode> {
    let cleared = blocking(move || Some(s.covers.clear()));
    cleared.await.ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(back)
}

/// Starts a warm pass now.
#[post("/library/caches/warm")]
pub(in crate::ui) struct Warm;

pub(in crate::ui) async fn warm(State(s): State<UiState>, back: Back, _: Warm) -> Back {
    s.covers.warm_now();
    back
}

/// Bytes as people read them: binary units, as the budget is set.
pub(super) fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = n as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{n} B")
    } else if value < 10.0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

fn duration(d: Duration) -> String {
    let secs = d.as_secs();
    match secs {
        0 => format!("{} ms", d.as_millis()),
        1..60 => format!("{secs} s"),
        60..3600 => format!("{} min {} s", secs / 60, secs % 60),
        _ => format!("{} h {} min", secs / 3600, secs % 3600 / 60),
    }
}

/// How long ago `t` was, at the page's last patch.
fn ago(t: SystemTime, now: SystemTime) -> String {
    let secs = now.duration_since(t).unwrap_or_default().as_secs();
    match secs {
        0..60 => "just now".to_owned(),
        60..3600 => plural(secs / 60, "minute", "ago"),
        3600..86_400 => plural(secs / 3600, "hour", "ago"),
        _ => plural(secs / 86_400, "day", "ago"),
    }
}

fn until(t: SystemTime, now: SystemTime) -> String {
    let secs = t.duration_since(now).unwrap_or_default().as_secs();
    match secs {
        0..60 => "in under a minute".to_owned(),
        60..3600 => format!("in {}", plural(secs / 60, "minute", "").trim_end()),
        _ => format!("in {}", plural(secs / 3600, "hour", "").trim_end()),
    }
}

fn plural(n: u64, unit: &str, after: &str) -> String {
    let s = if n == 1 { "" } else { "s" };
    format!("{n} {unit}{s} {after}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_times_read_plainly() {
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(1536), "1.5 KB");
        assert_eq!(bytes(4 * 1024 * 1024 * 1024), "4.0 GB");
        assert_eq!(bytes(200 * 1024 * 1024), "200 MB");
        let now = SystemTime::now();
        assert_eq!(ago(now - Duration::from_secs(5), now), "just now");
        assert_eq!(ago(now - Duration::from_secs(60), now), "1 minute ago");
        assert_eq!(ago(now - Duration::from_secs(7200), now), "2 hours ago");
        assert_eq!(until(now + Duration::from_secs(600), now), "in 10 minutes");
        assert_eq!(duration(Duration::from_secs(75)), "1 min 15 s");
    }
}

#[cfg(test)]
mod page_tests {
    use crate::ui::fixture::*;

    #[tokio::test]
    async fn only_admins_see_and_clear_the_caches() {
        let f = setup(true);
        let db = Database::open(f.state.pool.path()).unwrap();
        let boss = queries::auth::create_user(&db.conn, "boss", "sesame", Role::Admin).unwrap();
        let admin =
            auth::mint_access_token(&f.state.private_pem, boss, "boss", Role::Admin, 900).unwrap();
        let library = |access: &str| {
            get("/library")
                .header(header::COOKIE, format!("koan_access={access}"))
                .body(Body::empty())
                .unwrap()
        };
        let post = |path: &'static str, access: &str| {
            Request::post(path)
                .header(header::HOST, HOST)
                .header(header::COOKIE, format!("koan_access={access}"))
                .header("datastar-request", "true")
                .body(Body::empty())
                .unwrap()
        };
        let follows = "id=\"caches\"";

        let listener = access_token(&f.state);
        let r = send(&f.app, library(&listener)).await;
        assert!(!r.body.contains(follows), "{}", r.body);
        for path in ["/library/caches/clear", "/library/caches/warm"] {
            assert_eq!(
                send(&f.app, post(path, &listener)).await.status,
                StatusCode::FORBIDDEN
            );
        }

        let r = send(&f.app, library(&admin)).await;
        assert!(r.body.contains(follows), "{}", r.body);
        let r = send(&f.app, post("/library/caches/clear", &admin)).await;
        assert_eq!(r.status, StatusCode::NO_CONTENT);
        let r = send(&f.app, library(&admin)).await;
        assert!(r.body.contains("of 4.0 GB, in 0 covers"), "{}", r.body);
        assert!(
            !r.body.contains("Clear covers"),
            "nothing left to clear: {}",
            r.body
        );
    }
}
