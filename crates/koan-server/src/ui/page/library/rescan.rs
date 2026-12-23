//! Rescanning the library folders, for admins: the Library page's Rescan
//! section. The scan is the same job `triggerScan` starts, so one started over
//! GraphQL shows here and the other way round, and the folder watcher's own
//! scans show beside them, each as it starts, moves and ends.

use askamastar::{Back, Changes, Part, post, view};
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Result;
use koan_kit_web as kit;

use crate::graphql::jobs::{Job, JobState, REREAD, SCAN, WATCH, start_scan};
use crate::ui::UiState;
use crate::ui::cx::Cx;
use crate::ui::live::Topic;

const KINDS: [&str; 3] = [SCAN, REREAD, WATCH];

/// What the current scan is doing, or the last did; nothing before any.
#[view("library/scan.html")]
pub(in crate::ui) struct Scan {
    job: Option<Job>,
}

impl Part for Scan {
    type Key = ();
    type Cx = Cx;

    fn key(&self) {}

    async fn load((): (), cx: &Cx) -> Result<Self> {
        cx.admin()?;
        Ok(Self {
            job: cx.ui.jobs.current(&KINDS),
        })
    }

    fn changes((): (), cx: &Cx) -> Changes {
        cx.ui.topics.follow([Topic::Scan])
    }
}

impl Scan {
    /// The line, in its tone.
    fn line(&self, job: &Job) -> Option<kit::Status<'static>> {
        let reread = job.kind == REREAD;
        let reason = reason(job);
        match job.state {
            JobState::Running => {
                let mut doing = if reread {
                    "Reading every file again…".to_owned()
                } else {
                    format!("Scanning{reason}…")
                };
                if job.done.is_some() {
                    doing = format!("{doing} {}", job.message);
                }
                Some(kit::Status::wait(doing).busy(true))
            }
            JobState::Succeeded => {
                let what = if reread {
                    "Last re-read".to_owned()
                } else {
                    format!("Last scan{reason}")
                };
                Some(kit::Status::ok(format!("{what}: {}", job.message)))
            }
            JobState::Failed => None,
        }
    }

    /// Why it failed.
    fn failed(&self, job: &Job) -> Option<String> {
        (job.state == JobState::Failed)
            .then(|| format!("The scan failed{}: {}", reason(job), job.message))
    }

    /// Only while it runs, and not where its count came to nothing: it is then
    /// about to end.
    fn bar(&self, job: &Job) -> Option<kit::Meter<'static>> {
        if job.state != JobState::Running {
            return None;
        }
        let bar = match job.done.zip(job.total) {
            None => kit::Meter::waiting(),
            Some((_, 0)) => return None,
            Some((done, total)) => kit::Meter::new(done as f64, total as f64),
        };
        Some(bar.label("Scan progress"))
    }
}

/// What started it, where that was not somebody.
fn reason(job: &Job) -> String {
    job.reason.map(|r| format!(" ({r})")).unwrap_or_default()
}

/// Starts a scan, or joins the one of the same kind that runs.
#[post("/library/scan")]
pub(in crate::ui) struct Rescan {
    #[default(false)]
    reread: bool,
}

pub(in crate::ui) async fn start(
    State(s): State<UiState>,
    back: Back,
    Rescan { reread }: Rescan,
) -> Result<Back, (StatusCode, String)> {
    start_scan(&s.jobs, s.pool.clone(), reread)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(back)
}

#[cfg(test)]
mod tests {
    use crate::ui::fixture::*;

    #[tokio::test]
    async fn only_admins_see_and_start_a_rescan_which_reports_when_it_ends() {
        // The scan reads the library folders from config: the process's own,
        // which has none.
        koan_core::config::isolate_config_for_tests();
        let f = setup(true);
        let db = Database::open(f.state.pool.path()).unwrap();
        let boss = queries::auth::create_user(&db.conn, "boss", "sesame", Role::Admin).unwrap();
        let admin =
            auth::mint_access_token(&f.state.private_pem, boss, "boss", Role::Admin, 900).unwrap();
        let scan = |access: &str, form: &'static str| {
            Request::post("/library/scan")
                .header(header::HOST, HOST)
                .header(header::COOKIE, format!("koan_access={access}"))
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .header("datastar-request", "true")
                .body(Body::from(form))
                .unwrap()
        };
        // The scan runs on a thread of its own; the page follows it.
        let settled = || async {
            for _ in 0..200 {
                let running = f
                    .jobs
                    .current(&[crate::graphql::jobs::SCAN, crate::graphql::jobs::REREAD])
                    .is_some_and(|j| j.state == crate::graphql::jobs::JobState::Running);
                if !running {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            panic!("the scan did not end");
        };
        let library = |access: &str| {
            get("/library")
                .header(header::COOKIE, format!("koan_access={access}"))
                .body(Body::empty())
                .unwrap()
        };

        // A wide screen's sidebar links the Library page for an admin only.
        let wide_link = "max-wide:hidden\" href=\"/library\"";
        let r = send(&f.app, library(&access_token(&f.state))).await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(!r.body.contains("/library/scan"), "{}", r.body);
        assert!(!r.body.contains(wide_link), "{}", r.body);
        let hidden_lists = "<ul class=\"waits wide:hidden\">";
        assert!(
            !r.body.contains(hidden_lists),
            "the lists are all a listener's page has: {}",
            r.body
        );
        let r = send(&f.app, scan(&access_token(&f.state), "")).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN);

        let r = send(&f.app, library(&admin)).await;
        assert!(r.body.contains("action=\"/library/scan\""), "{}", r.body);
        assert!(r.body.contains(wide_link), "{}", r.body);
        assert!(r.body.contains(hidden_lists), "{}", r.body);
        assert!(
            !r.body.contains("aria-label=\"Scan progress\""),
            "no bar while idle: {}",
            r.body
        );
        let r = send(&f.app, scan(&admin, "")).await;
        assert_eq!(r.status, StatusCode::NO_CONTENT);
        settled().await;
        let r = send(&f.app, library(&admin)).await;
        assert!(
            r.body
                .contains("Last scan: 0 added, 0 updated, 0 removed, 0 unchanged"),
            "{}",
            r.body
        );
        // The browser says how long ago, and goes on saying it.
        assert!(r.body.contains("Last scan finished <time "), "{}", r.body);
        assert!(r.body.contains(" data-kit-now=\""), "{}", r.body);
        send(&f.app, scan(&admin, "reread=true")).await;
        settled().await;
        let r = send(&f.app, library(&admin)).await;
        assert!(
            r.body.contains("Last re-read:"),
            "the page remembers it: {}",
            r.body
        );

        // A scan the folder watcher runs shows with what started it.
        let record = crate::graphql::jobs::record_watch(&f.jobs);
        record(&koan_core::helpers::WatchScan::Started("start-up"));
        let r = send(&f.app, library(&admin)).await;
        assert!(
            r.body.contains("aria-label=\"Scan progress\"></progress>")
                && !r.body.contains("max=\"1200\""),
            "indeterminate until the files are counted: {}",
            r.body
        );
        // Counted before any file is read, so the bar has its end from the start.
        record(&koan_core::helpers::WatchScan::Read {
            done: 0,
            total: 1200,
        });
        let r = send(&f.app, library(&admin)).await;
        assert!(r.body.contains("value=\"0\" max=\"1200\""), "{}", r.body);
        record(&koan_core::helpers::WatchScan::Read {
            done: 50,
            total: 1200,
        });
        let r = send(&f.app, library(&admin)).await;
        assert!(
            r.body
                .contains("Scanning (start-up)… 50 of 1200 files read"),
            "{}",
            r.body
        );
        assert!(
            r.body.contains("value=\"50\" max=\"1200\""),
            "the bar follows the count: {}",
            r.body
        );
    }
}
