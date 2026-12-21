//! What the library is busy with, as rows at the foot of the sidebar: a scan,
//! a rebuild of the index or a sync, each with its progress and, where
//! stopping does something, a way to stop it. Nothing is drawn while idle.
//!
//! A scan or rebuild started here reports through a `ProgressReporter`; a
//! scan the folder watcher started and every sync, wherever it began, are
//! read from the engine's `Tasks` and `Sync` slices, the covers being
//! fetched ahead from its `Covers` slice, and the artists being looked up
//! ahead from its `Artists` slice.

use std::sync::Arc;

use futures_channel::mpsc;
use futures_util::StreamExt;
use koan_kit::app::*;
use koan_runtime::{ProgressReporter, SyncPhase, SyncProgress};

use crate::components::{NavNote, ProgressRow};
use crate::engine::engine;
use crate::mirror::Mirror;
use crate::platform::actions::{
    ClearArtworkCache, ClearDownloadedFiles, ForceRescan, RebuildIndex, Rescan, Sync,
};
use crate::theme::Tone;

pub struct ActivityHandle(pub Entity<Activity>);

impl Global for ActivityHandle {}

/// A scan this app started, as its reporter last said.
struct Scan {
    force: bool,
    total: u64,
    done: u64,
    detail: SharedString,
}

enum Report {
    Started(u64),
    Advanced(u64, String),
}

struct Reporter(mpsc::UnboundedSender<Report>);

impl ProgressReporter for Reporter {
    fn started(&self, total: u64) {
        self.0.unbounded_send(Report::Started(total)).ok();
    }

    fn advanced(&self, done: u64, detail: String) {
        self.0.unbounded_send(Report::Advanced(done, detail)).ok();
    }
}

pub struct Activity {
    scan: Option<Scan>,
    rebuilding: bool,
    /// Syncs asked for in this app (the Library menu, Settings) and not yet
    /// answered. A count: the core runs them one after another, and the row
    /// stays up until the last has ended.
    syncing: usize,
    /// The running sync's last report, held while it runs: the engine clears
    /// its progress a tick before it says the sync has ended, and the row
    /// keeps its shape through that tick rather than blanking.
    last_sync: Option<SyncProgress>,
    /// The last task's failure, until another starts.
    problem: Option<SharedString>,
    /// The rows last drawn, and whether to go on drawing them with nothing
    /// under way: a phone's card fading out still shows what it said.
    drawn: Vec<Row>,
    pub holding: bool,
    _watch: [Subscription; 4],
}

/// Whether this device has a server to sync with, and whether a sync runs,
/// asked here or anywhere else.
pub fn sync_standing(cx: &App) -> (bool, bool) {
    let mirror = cx.global::<Mirror>();
    let signed_in = mirror
        .connection
        .read(cx)
        .0
        .as_ref()
        .is_some_and(|c| c.signed_in_to.is_some());
    let syncing =
        cx.global::<ActivityHandle>().0.read(cx).syncing > 0 || mirror.tasks.read(cx).0.syncing;
    (signed_in, syncing)
}

/// A pull from the top of `route` syncing with the server, fetching only what
/// changed where the server can say; the Library menu's Sync walks the whole
/// library. Offered on the library's listings while this device has
/// a server. `top` is where the gap the page leaves begins.
pub fn pull_to_sync(
    route: crate::navigator::Route,
    top: Pixels,
    color: crate::theme::Hsla,
    cx: &App,
) -> Option<crate::components::Refresh> {
    let (signed_in, busy) = sync_standing(cx);
    (signed_in && route.syncs_on_pull()).then(|| crate::components::Refresh {
        top,
        busy,
        color,
        start: std::rc::Rc::new(|_, cx| {
            let activity = cx.global::<ActivityHandle>().0.clone();
            activity.update(cx, |a, cx| a.sync(false, cx));
        }),
    })
}

/// The library menu's actions, and the activity rows the sidebar shows.
pub fn init(cx: &mut App) {
    let activity = cx.new(|cx: &mut Context<Activity>| {
        let mirror = cx.global::<Mirror>();
        let (tasks, sync, covers, artists) = (
            mirror.tasks.clone(),
            mirror.sync.clone(),
            mirror.covers.clone(),
            mirror.artists.clone(),
        );
        Activity {
            scan: None,
            rebuilding: false,
            syncing: 0,
            last_sync: None,
            problem: None,
            drawn: Vec::new(),
            holding: false,
            _watch: [
                cx.observe(&tasks, |this: &mut Activity, tasks, cx| {
                    if this.syncing == 0 && !tasks.read(cx).0.syncing {
                        this.last_sync = None;
                    }
                    cx.notify()
                }),
                // Kept only while a sync runs: a report landing in the same
                // batch as the flag that ended it is not held into the next.
                cx.observe(&sync, |this: &mut Activity, sync, cx| {
                    let running =
                        this.syncing > 0 || cx.global::<Mirror>().tasks.read(cx).0.syncing;
                    if let Some(progress) = sync.read(cx).0.filter(|_| running) {
                        this.last_sync = Some(progress);
                    }
                    cx.notify()
                }),
                cx.observe(&covers, |_, _, cx| cx.notify()),
                cx.observe(&artists, |_, _, cx| cx.notify()),
            ],
        }
    });
    cx.set_global(ActivityHandle(activity.clone()));
    let (a, b, c, d) = (
        activity.clone(),
        activity.clone(),
        activity.clone(),
        activity,
    );
    cx.on_action(move |_: &Rescan, cx| a.update(cx, |a, cx| a.scan(false, cx)));
    cx.on_action(move |_: &ForceRescan, cx| b.update(cx, |a, cx| a.scan(true, cx)));
    cx.on_action(move |_: &Sync, cx| c.update(cx, |a, cx| a.sync(true, cx)));
    // App-wide, as the menu's other tasks are, so it works with any window
    // in front; once the window is handed back, since it asks.
    cx.on_action(|_: &ClearDownloadedFiles, cx| cx.defer(clear_downloads));
    // Asked in the main window, which comes forward, whichever is in front.
    cx.on_action(|_: &ClearArtworkCache, cx| {
        cx.defer(|cx| {
            crate::platform::to_front(cx);
            let (Some(window), Some(shell)) =
                (crate::app::main_window(cx), crate::app::main_shell(cx))
            else {
                return;
            };
            window
                .update(cx, |_, window, cx| {
                    shell.update(cx, |shell, cx| shell.clear_artwork(window, cx))
                })
                .ok();
        })
    });
    // Asked first, as Settings asks: what goes with the index is said. A
    // global action runs while GPUI holds the window, so the question waits
    // until it is handed back.
    cx.on_action(move |_: &RebuildIndex, cx| {
        let d = d.clone();
        cx.defer(move |cx| {
            // Questions are drawn in the main window, not Settings' or the
            // EQ's: it comes forward to ask.
            crate::platform::to_front(cx);
            let Some(window) = crate::app::main_window(cx) else {
                return;
            };
            window
                .update(cx, |_, window, cx| {
                    crate::components::sheet::confirm(
                        crate::components::sheet::Confirm {
                            title: "rebuild the library index".into(),
                            verb: "rebuild".into(),
                            destructive: true,
                            lines: vec![
                                "The next scan re-reads every file and the next sync walks the whole server, and each track takes what its tags say now.".into(),
                                "Play history, playlists, favourites and lyrics are kept. A track nothing finds again goes. Your music files are not touched.".into(),
                            ],
                            note: None,
                        },
                        window,
                        cx,
                        move |cx| d.update(cx, |a, cx| a.rebuild(cx)),
                    )
                })
                .ok();
        })
    });
}

impl Activity {
    fn busy(&self, cx: &App) -> bool {
        self.scan.is_some() || self.rebuilding || cx.global::<Mirror>().tasks.read(cx).0.scanning
    }

    fn scan(&mut self, force: bool, cx: &mut Context<Self>) {
        // One library task at a time, as the engine's lane runs them.
        if self.busy(cx) {
            return;
        }
        self.problem = None;
        self.scan = Some(Scan {
            force,
            total: 0,
            done: 0,
            detail: SharedString::default(),
        });
        cx.notify();
        let (sender, mut reports) = mpsc::unbounded();
        let reporter: Arc<dyn ProgressReporter> = Arc::new(Reporter(sender));
        let scanning = engine(cx).scan_reporting(force, Some(reporter));
        // Reports arrive per file; each batch that is ready is one redraw.
        cx.spawn(async move |this, cx| {
            while let Some(first) = reports.next().await {
                let mut batch = vec![first];
                while let Ok(next) = reports.try_recv() {
                    batch.push(next);
                }
                let alive = this.update(cx, |this, cx| {
                    let Some(scan) = this.scan.as_mut() else {
                        return;
                    };
                    for report in batch {
                        match report {
                            Report::Started(total) => scan.total = total,
                            Report::Advanced(done, detail) => {
                                scan.done = done;
                                scan.detail = detail.into();
                            }
                        }
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let result = scanning.await;
            this.update(cx, |this, cx| {
                this.scan = None;
                if let Err(e) = result {
                    log::warn!("scan: {e}");
                    this.problem = Some(format!("scan failed: {e}").into());
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Sync with the server: `whole` walks its library even where the server
    /// can say what changed.
    fn sync(&mut self, whole: bool, cx: &mut Context<Self>) {
        if self.syncing > 0 || cx.global::<Mirror>().tasks.read(cx).0.syncing {
            return;
        }
        self.problem = None;
        self.sync_started(cx);
        let engine = engine(cx);
        cx.spawn(async move |this, cx| {
            let result = if whole {
                engine.sync_remote().await
            } else {
                engine.refresh_remote_library().await
            };
            this.update(cx, |this, cx| {
                this.sync_ended(cx);
                if let Err(e) = result {
                    log::warn!("sync: {e}");
                    this.problem = Some(format!("sync failed: {e}").into());
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        // Nor under a sync, whose pages it would delete as they land.
        if self.busy(cx) || self.syncing > 0 || cx.global::<Mirror>().tasks.read(cx).0.syncing {
            return;
        }
        self.problem = None;
        self.rebuilding = true;
        cx.notify();
        let rebuilding = engine(cx).rebuild_index();
        cx.spawn(async move |this, cx| {
            let result = rebuilding.await;
            this.update(cx, |this, cx| {
                this.rebuilding = false;
                if let Err(e) = result {
                    log::warn!("rebuild: {e}");
                    this.problem = Some(format!("rebuild failed: {e}").into());
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The rows to draw, in the order they started being likely to.
    fn rows(&self, cx: &App) -> Vec<Row> {
        let mirror = cx.global::<Mirror>();
        let tasks = mirror.tasks.read(cx).0;
        let mut rows = Vec::new();
        match &self.scan {
            Some(scan) => rows.push(Row {
                id: "activity-scan",
                label: if scan.force {
                    "rescanning all"
                } else {
                    "rescanning"
                }
                .into(),
                done: (scan.total > 0 || scan.done > 0).then_some(scan.done),
                total: Some(scan.total).filter(|t| *t > 0),
                unit: Some("files"),
                detail: Some(scan.detail.clone()).filter(|d| !d.is_empty()),
                stop: Some(stop_library_task),
            }),
            // The folder watcher's, which this app did not start.
            None if tasks.scanning => rows.push(Row {
                id: "activity-scan",
                label: "scanning folders".into(),
                done: None,
                total: None,
                unit: None,
                detail: None,
                stop: Some(stop_library_task),
            }),
            None => {}
        }
        if self.rebuilding {
            rows.push(Row {
                id: "activity-rebuild",
                label: "rebuilding the index".into(),
                done: None,
                total: None,
                unit: None,
                detail: None,
                stop: None,
            });
        }
        // A sync asked for here shows at once. koan's own shows only once it
        // reports: one that finds the server unchanged walks nothing and ends
        // at once, and a row for it would only blink.
        let progress = (self.syncing > 0 || tasks.syncing)
            .then(|| mirror.sync.read(cx).0.or(self.last_sync))
            .flatten();
        if progress.is_some() || self.syncing > 0 {
            // One title for the whole sync, as the iOS app has it; the phase
            // is the line under the bar, so the row keeps its shape from
            // phase to phase.
            let (detail, unit) = match progress.map(|p| p.phase) {
                Some(SyncPhase::Albums) => ("listing albums", Some("albums")),
                Some(SyncPhase::Tracks) => ("fetching tracks", Some("tracks")),
                Some(SyncPhase::Artists) => ("recording artists", None),
                Some(SyncPhase::Finishing) => ("finishing", None),
                None => ("asking the server", None),
            };
            let progress = progress.filter(|_| unit.is_some());
            rows.push(Row {
                id: "activity-sync",
                label: "syncing with server".into(),
                done: progress.map(|p| p.done),
                total: progress.and_then(|p| p.total).filter(|t| *t > 0),
                unit,
                detail: Some(detail.into()),
                stop: None,
            });
        }
        if let Some(covers) = mirror.covers.read(cx).0 {
            rows.push(Row {
                id: "activity-covers",
                label: "fetching covers".into(),
                done: Some(covers.done),
                total: Some(covers.total).filter(|t| *t > 0),
                unit: Some("records"),
                detail: None,
                stop: Some(stop_cover_preload),
            });
        }
        if let Some(artists) = mirror.artists.read(cx).0 {
            rows.push(Row {
                id: "activity-artists",
                label: "looking up artists".into(),
                done: Some(artists.done),
                total: Some(artists.total).filter(|t| *t > 0),
                unit: Some("artists"),
                detail: None,
                stop: None,
            });
        }
        rows
    }
}

#[derive(Clone)]
struct Row {
    id: &'static str,
    label: SharedString,
    done: Option<u64>,
    total: Option<u64>,
    unit: Option<&'static str>,
    detail: Option<SharedString>,
    /// What its stop button does; no button without one.
    stop: Option<fn(&App)>,
}

fn stop_library_task(cx: &App) {
    engine(cx).cancel_library_task();
}

fn stop_cover_preload(cx: &App) {
    engine(cx).stop_cover_preload();
}

impl Row {
    /// "12,400 of 49,700 files", or the count alone without a total.
    fn counts(&self) -> Option<String> {
        let done = self.done?;
        let unit = self.unit.map(|u| format!(" {u}")).unwrap_or_default();
        Some(match self.total {
            Some(total) => format!("{} of {}{unit}", grouped(done), grouped(total)),
            None => format!("{}{unit}", grouped(done)),
        })
    }

    fn fraction(&self) -> Option<f32> {
        let total = self.total.filter(|t| *t > 0)?;
        Some((self.done.unwrap_or(0) as f32 / total as f32).clamp(0.0, 1.0))
    }
}

fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

impl Activity {
    /// A sync started elsewhere in the app (Settings' button) running or
    /// ended, so the row follows it as it follows one started here.
    pub fn follow_sync(&mut self, running: bool, cx: &mut Context<Self>) {
        if running {
            self.sync_started(cx);
        } else {
            self.sync_ended(cx);
        }
    }

    /// A new sync starts from nothing: no figures left from the last.
    fn sync_started(&mut self, cx: &mut Context<Self>) {
        if self.syncing == 0 && !cx.global::<Mirror>().tasks.read(cx).0.syncing {
            self.last_sync = None;
        }
        self.syncing += 1;
        cx.notify();
    }

    fn sync_ended(&mut self, cx: &mut Context<Self>) {
        self.syncing = self.syncing.saturating_sub(1);
        if self.syncing == 0 && !cx.global::<Mirror>().tasks.read(cx).0.syncing {
            self.last_sync = None;
        }
        cx.notify();
    }

    /// Whether anything is under way or a task's failure stands: a phone
    /// floats the rows as a card only then.
    pub fn shows(&self, cx: &App) -> bool {
        self.problem.is_some() || !self.rows(cx).is_empty()
    }
}

impl Render for Activity {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // On a phone the rows sit in a card that pads them.
        let look = crate::theme::Look::of(window, cx);
        let flush = look.touch;
        let mut rows = self.rows(cx);
        if rows.is_empty() && self.holding {
            rows = self.drawn.clone();
        } else if !rows.is_empty() {
            self.drawn = rows.clone();
        }
        if rows.is_empty() && self.problem.is_none() {
            return div().into_any_element();
        }
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .when(flush, |d| d.gap(look.space(crate::theme::Space::M)))
            .children(rows.iter().map(|row| {
                let mut progress = ProgressRow::new(row.id, row.label.clone())
                    .fraction(row.fraction())
                    .flush(flush);
                if let Some(counts) = row.counts() {
                    progress = progress.counts(counts);
                }
                if let Some(detail) = row.detail.clone() {
                    progress = progress.detail(detail);
                }
                if let Some(stop) = row.stop {
                    progress = progress.on_stop(move |_, _, cx| stop(cx));
                }
                progress
            }))
            .children(
                self.problem
                    .clone()
                    .map(|problem| NavNote::new(problem, Tone::Bad)),
            )
            .into_any_element()
    }
}

/// Clears the downloaded copies after asking how much goes, through
/// Settings' task model, so it waits for nothing that holds the downloads
/// and says how it went on the notice line.
fn clear_downloads(cx: &mut App) {
    use crate::settings::model::Uses;
    let bytes = cx.global::<Mirror>().cache.read(cx).0;
    let model = cx.global::<crate::settings::Settings>().model.clone();
    if bytes == 0 {
        crate::notice::show("Nothing downloaded to clear", Tone::Muted, cx);
        return;
    }
    if model.read(cx).conflicts(Uses::DOWNLOADS) {
        crate::notice::show(
            "Downloads are in use: clear them once that finishes",
            Tone::Muted,
            cx,
        );
        return;
    }
    // Questions are drawn in the main window, not Settings' or the EQ's: it
    // comes forward to ask.
    crate::platform::to_front(cx);
    let Some(window) = crate::app::main_window(cx) else {
        return;
    };
    window
        .update(cx, |_, window, cx| {
            crate::components::sheet::confirm(
                crate::components::sheet::Confirm {
                    title: "clear downloaded files".into(),
                    verb: "clear".into(),
                    destructive: true,
                    lines: vec![
                        format!(
                            "The copies of tracks downloaded from your server are deleted from this device: {}.",
                            crate::time::bytes(bytes)
                        )
                        .into(),
                    ],
                    note: Some(
                        "The tracks stay in the library and download again when played.".into(),
                    ),
                },
                window,
                cx,
                move |cx| {
                    // Something may have taken the downloads while the
                    // question was up.
                    if model.read(cx).conflicts(Uses::DOWNLOADS) {
                        crate::notice::show(
                            "Downloads are in use: clear them once that finishes",
                            Tone::Muted,
                            cx,
                        );
                        return;
                    }
                    model.update(cx, |m, cx| {
                        m.run(
                            "Clearing downloads",
                            Uses::DOWNLOADS,
                            cx,
                            |engine| engine.clear_download_cache(),
                            |_, result, cx| match result {
                                Ok(c) => crate::notice::show(
                                    format!(
                                        "Freed {} across {}",
                                        crate::time::bytes(c.bytes),
                                        crate::library::chrome::count(c.files, "file", "files")
                                    ),
                                    Tone::Muted,
                                    cx,
                                ),
                                Err(e) => crate::notice::show(
                                    format!("Downloads not cleared: {e}"),
                                    Tone::Bad,
                                    cx,
                                ),
                            },
                        )
                    })
                },
            )
        })
        .ok();
}
