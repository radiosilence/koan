//! What the server keeps beside the library, for admins: the Library page's
//! Caches section, in two parts. The covers are the cache's size against its
//! budget, by size, the warm's progress and the last sweep, read again as the
//! warm or a sweep moves. The counts are the download cache, where the server
//! syncs from another, and the library's own with its last scan, read again as
//! a scan moves.
//!
//! Transcodes are not listed: they are encoded as they stream and never kept.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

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

#[view("library/covers.html")]
pub(in crate::ui) struct Covers {
    kept: Usage,
    report: Report,
}

#[view("library/counts.html")]
pub(in crate::ui) struct Counts {
    /// None where the library could not be counted.
    library: Option<LibraryStats>,
    downloads: Option<Downloads>,
    scan: Option<Scanned>,
}

/// How the last scan ended.
struct Scanned {
    outcome: &'static str,
    finished: kit::Time<'static>,
    took: String,
}

/// The download cache, where the server plays tracks from another server.
struct Downloads {
    used: String,
    limit: Option<String>,
    tracks: i64,
}

impl Part for Covers {
    type Key = ();
    type Cx = Cx;

    fn key(&self) {}

    async fn load((): (), cx: &Cx) -> Result<Self> {
        cx.admin()?;
        let ui = cx.ui.clone();
        // Lists the cover directory.
        let read = blocking(move || {
            Some(Self {
                kept: ui.covers.usage(&open(&ui.pool)?.conn),
                report: ui.covers.report(),
            })
        });
        Ok(read.await.ok_or(StatusCode::SERVICE_UNAVAILABLE)?)
    }

    fn changes((): (), cx: &Cx) -> Changes {
        cx.ui.topics.follow([Topic::Covers])
    }
}

impl Part for Counts {
    type Key = ();
    type Cx = Cx;

    fn key(&self) {}

    async fn load((): (), cx: &Cx) -> Result<Self> {
        cx.admin()?;
        let ui = cx.ui.clone();
        let read = blocking(move || {
            let library = queries::library_stats(&open(&ui.pool)?.conn).ok();
            Some(Self {
                downloads: library.as_ref().and_then(downloads),
                library,
                scan: last_scan(&ui.jobs),
            })
        });
        Ok(read.await.ok_or(StatusCode::SERVICE_UNAVAILABLE)?)
    }

    fn changes((): (), cx: &Cx) -> Changes {
        cx.ui.topics.follow([Topic::Counts])
    }
}

/// How long ago it was or how soon it is, which the page keeps right.
fn when(at: SystemTime) -> kit::Time<'static> {
    let since = at.duration_since(UNIX_EPOCH).unwrap_or_default();
    kit::Time::seconds(since.as_secs() as i64).relative()
}

impl Covers {
    fn bytes(&self, n: &u64) -> String {
        bytes(*n)
    }

    fn when(&self, at: &SystemTime) -> kit::Time<'static> {
        when(*at)
    }

    /// How far the warm that runs has got.
    fn progress(&self) -> Option<(usize, usize)> {
        let warm = &self.report.warm;
        (warm.state == WarmState::Running).then_some((warm.done, warm.total))
    }

    /// The covers by size, and what the warm is doing.
    fn pairs(&self) -> kit::Pairs<'static> {
        let mut pairs = kit::Pairs::new();
        for size in &self.kept.sizes {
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
        pairs.pair("Warm", self.warm_state())
    }

    /// When the warm's last pass ended and what it made, unless one runs.
    fn last_pass(&self) -> Option<(SystemTime, String)> {
        let warm = &self.report.warm;
        let finished = warm.finished.filter(|_| warm.state != WarmState::Running)?;
        let made = match warm.made {
            0 => "nothing to make".to_owned(),
            1 => "1 record's covers made".to_owned(),
            n => format!("{n} records' covers made"),
        };
        Some((finished, made))
    }

    fn warm_state(&self) -> String {
        let unwarmed = self.kept.unwarmed;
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
        let unwarmed = self.kept.unwarmed;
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
        let covers = self.kept.covers();
        (covers > 0).then(|| {
            let kept = bytes(self.kept.bytes);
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

fn last_scan(jobs: &JobRegistry) -> Option<Scanned> {
    let job = jobs.last_finished(&[SCAN, REREAD, WATCH])?;
    let finished = job.finished?;
    Some(Scanned {
        outcome: if job.state == JobState::Failed {
            "failed"
        } else {
            "finished"
        },
        finished: when(finished),
        took: duration(finished.duration_since(job.started).unwrap_or_default()),
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_times_read_plainly() {
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(1536), "1.5 KB");
        assert_eq!(bytes(4 * 1024 * 1024 * 1024), "4.0 GB");
        assert_eq!(bytes(200 * 1024 * 1024), "200 MB");
        assert_eq!(duration(Duration::from_secs(75)), "1 min 15 s");
    }
}

#[cfg(test)]
mod page_tests {
    use std::time::Duration;

    use futures_util::StreamExt as _;

    use crate::graphql::jobs::SCAN;
    use crate::ui::fixture::*;

    /// The covers' directory is listed to draw them, so a scan leaves them.
    #[tokio::test]
    async fn a_scan_has_the_counts_read_again_and_a_clear_the_covers() {
        let f = setup(true);
        let db = Database::open(f.state.pool.path()).unwrap();
        let boss = queries::auth::create_user(&db.conn, "boss", "sesame", Role::Admin).unwrap();
        let admin =
            auth::mint_access_token(&f.state.private_pem, boss, "boss", Role::Admin, 900).unwrap();
        let by_admin = |mut request: Request<Body>| {
            let cookie = format!("koan_access={admin}").parse().unwrap();
            request.headers_mut().insert(header::COOKIE, cookie);
            request
        };
        let keep = |album: i64| {
            let dir = f.dir.path().join("covers");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(format!("album-{album}-300.jpg")), b"0").unwrap();
        };
        keep(1);
        let page = get("/library").body(Body::empty()).unwrap();
        let page = send(&f.app, by_admin(page)).await;
        assert!(page.body.contains("in 1 covers"), "{}", page.body);
        let followed = by_admin(following(&f.state, "/library", &page));
        let followed = f.app.clone().oneshot(followed).await.unwrap();
        let mut events = followed.into_body().into_data_stream();
        let mut said = async |what: &str| {
            let mut said = String::new();
            while !said.contains(what) {
                let next = tokio::time::timeout(Duration::from_secs(10), events.next());
                let bytes = next.await.expect("news").expect("a stream").unwrap();
                said.push_str(&String::from_utf8_lossy(&bytes));
            }
            said
        };

        // One more is kept, which is seen once they are read again.
        keep(2);
        let at = f.state.pool.path().to_owned();
        let open = move || Database::open(&at).map_err(|e| e.to_string());
        f.jobs.spawn(SCAN, open, |_, _| Ok("Done".into())).unwrap();
        let scanned = said("Last scan finished").await;
        assert!(scanned.contains("id=\"counts\""), "{scanned}");
        assert!(!scanned.contains("id=\"covers\""), "{scanned}");

        let clear = by_admin(post_form(&f.state, "/library/caches/clear", ""));
        send(&f.app, clear).await;
        let cleared = said("in 0 covers").await;
        assert!(!cleared.contains("id=\"counts\""), "{cleared}");
    }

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
        let follows = "id=\"covers\"";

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
