//! Keeping a desktop app up to date from its GitHub releases, for any app
//! built on the kit: it names itself and its files (`Updater`), keeps the
//! person's two choices where it keeps its settings (`Prefs`), and draws the
//! kit's `section` wherever its settings are shown.
//!
//! Two channels: the numbered releases, and main, a rolling prerelease of
//! each change to main once its checks pass, which follows the releases too
//! (`release::newer_than`). Main is the app's beta: those on it run every
//! change, so a numbered release is a build that has already been in use.
//!
//! What an update can do depends on how this copy was installed. The DMG's
//! app on macOS and the AppImage on Linux replace themselves: the release's
//! file is fetched and checked against the digest GitHub published, and on
//! macOS the app inside it against the Developer ID this one is signed with.
//! The AppImage is renamed into place at once, since a running AppImage
//! keeps its own mounted image; the Mac's bundle is swapped by a script that
//! waits for this process to exit. A Homebrew cask's copy is the DMG's app
//! and replaces itself as it does; the cask declares `auto_updates`, so
//! `brew upgrade` leaves it alone. A `.deb` belongs to its package manager,
//! an app bundle the app cannot write to belongs to an administrator, and a
//! Mac app run from the disk image or from where it was downloaded is asked
//! to be moved to Applications first: those are only told a version is out.
//! A build from source never checks.

mod install;
mod release;
mod section;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use futures::StreamExt as _;

use crate::app::*;
use crate::components::sheet as ask;
use crate::components::{Glide, ProgressGlides, ProgressReport};

pub use install::Install;
pub use release::{Release, is_newer};
pub use section::section;

actions!(
    koan_kit,
    [
        /// Looks for a newer version now: the app menu's "Check for Updates…".
        CheckForUpdates
    ]
);

/// Who the app is, and the files its releases carry.
pub struct Updater {
    /// The app's name as people read it: "kōan".
    pub name: &'static str,
    /// The GitHub repository releasing it: `owner/name`.
    pub repo: &'static str,
    /// This build's version, a prerelease for a build from main.
    pub version: &'static str,
    /// The commit it was built from.
    pub build: &'static str,
    /// The Mac app's disk image among a release's files: `Koan.dmg`, or
    /// with `{version}` for a name that carries it (`sbr-{version}.dmg`).
    pub dmg: &'static str,
    /// The AppImage's name before its architecture: `koan-gui` for
    /// `koan-gui-x86_64.AppImage`.
    pub appimage: &'static str,
    /// The Homebrew casks that install the Mac app: each release's, and
    /// main's.
    pub casks: &'static [Cask],
    /// Where a download is staged: the app's cache directory.
    pub cache: PathBuf,
    /// Where the version last run is kept: the app's state directory.
    pub state: PathBuf,
    /// The window questions are asked in, if one is open.
    pub window: fn(&App) -> Option<AnyWindowHandle>,
    /// A line the app shows in passing, for when no window is open.
    pub notice: fn(String, &mut App),
}

pub struct Cask {
    /// Its token in the Caskroom: `koan-app`.
    pub token: &'static str,
    /// The command that upgrades it: `brew upgrade --cask radiosilence/tap/koan-app`.
    pub upgrade: &'static str,
}

/// The releases an install follows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Channel {
    #[default]
    Stable,
    Main,
}

/// The person's choices, kept by the app with its other settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Prefs {
    /// Fetch each new version and install it when the app quits.
    pub auto: bool,
    /// The channel chosen, or `None` for the one this build came from: a
    /// build from main, installed from its cask or its page, follows main
    /// until the person says otherwise.
    pub channel: Option<Channel>,
}

impl Prefs {
    /// The channel followed by a build of `version`.
    pub fn channel_for(&self, version: &str) -> Channel {
        self.channel.unwrap_or_else(|| {
            if version.contains("-main.") {
                Channel::Main
            } else {
                Channel::Stable
            }
        })
    }
}

/// How often a running app looks again, after the check at launch.
const EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// How often it asks whether `EVERY` has passed: by the wall clock, which
/// moves while the computer sleeps, as a timer's monotonic clock does not.
const TICK: Duration = Duration::from_secs(60 * 60);
/// How often a download in progress is reported to the app.
const REPORT: Duration = Duration::from_millis(250);
/// How far past a report the bar is reckoned, a little over `REPORT`.
const RECKONS: Duration = Duration::from_millis(400);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Idle,
    Checking,
    Current,
    Fetching(String),
    /// The version installed or staged, and what is left to do: on macOS,
    /// quitting.
    Ready(String),
    /// A newer version this install cannot take itself, and its page.
    Available {
        version: String,
        page: String,
    },
    Failed(String),
}

/// The release's file as it arrives, while it does.
#[derive(Default)]
pub struct Fetch(pub Option<Fetched>);

pub struct Fetched {
    pub written: u64,
    /// The whole, where the server said it.
    pub total: Option<u64>,
    /// Bytes a second, smoothed over the reports.
    pub rate: u64,
    glides: ProgressGlides,
    last: Option<(u64, Instant)>,
}

impl Fetched {
    /// The bar's glide, filling between reports on the GPU.
    pub fn bar(&self) -> &Glide {
        self.glides.bar()
    }

    fn take(&mut self, written: u64, total: Option<u64>, at: Instant) {
        if let Some((before, then)) = self.last {
            let secs = at.saturating_duration_since(then).as_secs_f64();
            if secs > 0.0 {
                let now = written.saturating_sub(before) as f64 / secs;
                self.rate = if self.rate == 0 {
                    now as u64
                } else {
                    (self.rate as f64 * 0.7 + now * 0.3) as u64
                };
            }
        }
        self.last = Some((written, at));
        self.written = written;
        self.total = total;
        let share = total.map(|t| (written as f32 / t as f32).min(1.0));
        let rate = total.map_or(0.0, |t| self.rate as f32 / t as f32);
        self.glides.take(ProgressReport { share, rate, at });
    }
}

pub struct Updates {
    app: Arc<Updater>,
    pub install: Install,
    pub state: State,
    /// What `State::Fetching` has fetched so far.
    pub fetch: Entity<Fetch>,
    /// The app bundle fetched and checked, swapped in when the app quits.
    staged: Option<PathBuf>,
    /// Open the app again once the update is in.
    relaunch: bool,
    prefs: Prefs,
    /// When GitHub was last asked.
    last: Option<SystemTime>,
    /// The version last announced to an install that cannot take it.
    told: Option<String>,
    /// The menu's Check for Updates… asked: the outcome is said, whatever
    /// it is.
    tell: bool,
    /// Cleared to drop the fetch running: what it fetched is not installed.
    wanted: Option<Arc<AtomicBool>>,
    check: Option<Task<()>>,
    _schedule: Option<Task<()>>,
}

impl Global for Updates {}

/// Works out how this copy was installed, then checks at launch and daily
/// while updating automatically. Nothing is checked until the app gives the
/// person's choices to `follow`.
pub fn init(app: Updater, cx: &mut App) {
    let fetch = cx.new(|_| Fetch::default());
    let app = Arc::new(app);
    cx.on_action(|_: &CheckForUpdates, cx| asked(cx));
    cx.set_global(Updates {
        app: app.clone(),
        install: Install::Unknown,
        state: State::Idle,
        fetch,
        staged: None,
        relaunch: false,
        prefs: Prefs::default(),
        last: None,
        told: None,
        tell: false,
        wanted: None,
        check: None,
        _schedule: None,
    });
    let schedule = cx.spawn(async move |cx| {
        let found = app.clone();
        let Some(install) = off_thread(move || install::detect(&found)).await else {
            return;
        };
        log::info!("updates: {install:?}");
        let source = install == Install::Source;
        cx.update(|cx| {
            cx.global_mut::<Updates>().install = install;
            cx.refresh_windows();
        });
        if source {
            return;
        }
        cx.update(announce_updated);
        loop {
            let due = cx.update(|cx| {
                let u = cx.global::<Updates>();
                u.prefs.auto
                    && u.last
                        // A clock set back since counts as due.
                        .is_none_or(|last| last.elapsed().map_or(true, |since| since >= EVERY))
            });
            if due {
                cx.update(check);
            }
            cx.background_executor().timer(TICK).await;
        }
    });
    cx.global_mut::<Updates>()._schedule = Some(schedule);
    cx.on_app_quit(|cx| {
        install::apply_on_quit(cx);
        async {}
    })
    .detach();
}

/// The person's choices as the app keeps them now, whoever changed them.
/// Turned on, a check now. Turned off, or moved to another channel, a fetch
/// running is dropped and a version waiting for quit is not installed: on
/// the other channel, a check follows.
pub fn follow(prefs: Prefs, cx: &mut App) {
    if !cx.has_global::<Updates>() {
        return;
    }
    let updates = cx.global_mut::<Updates>();
    let was = std::mem::replace(&mut updates.prefs, prefs);
    if was == prefs {
        return;
    }
    let version = updates.app.version;
    let moved = was.channel_for(version) != prefs.channel_for(version);
    // An AppImage taken is already in place, whatever is chosen now: only
    // the restart into it is left.
    let installed =
        matches!(updates.install, Install::AppImage(_)) && matches!(updates.state, State::Ready(_));
    let moved = moved && !installed;
    if (was.auto && !prefs.auto) || moved {
        if let Some(wanted) = updates.wanted.take() {
            wanted.store(false, Ordering::Relaxed);
        }
        updates.check = None;
        updates.told = None;
        let dropped = updates.staged.take().is_some();
        if dropped || moved || matches!(updates.state, State::Checking | State::Fetching(_)) {
            set_state(State::Idle, cx);
        }
    }
    if prefs.auto && (!was.auto || moved) {
        check(cx);
    }
}

/// The person's choices as last followed.
pub fn prefs(cx: &App) -> Prefs {
    cx.try_global::<Updates>()
        .map_or(Prefs::default(), |u| u.prefs)
}

pub fn install_kind(cx: &App) -> Install {
    cx.try_global::<Updates>()
        .map_or(Install::Unknown, |u| u.install.clone())
}

/// The download's progress, for a view to observe: `None` without the
/// updater (an offscreen render).
pub fn fetch(cx: &App) -> Option<Entity<Fetch>> {
    cx.try_global::<Updates>().map(|u| u.fetch.clone())
}

pub fn state(cx: &App) -> State {
    cx.try_global::<Updates>()
        .map_or(State::Idle, |u| u.state.clone())
}

/// Asks GitHub for a newer release, and fetches it where this install takes
/// it itself. Nothing while a check runs or an update waits.
pub fn check(cx: &mut App) {
    let Some(updates) = cx.try_global::<Updates>() else {
        return;
    };
    let install = updates.install.clone();
    let app = updates.app.clone();
    let channel = updates.prefs.channel_for(app.version);
    if matches!(install, Install::Unknown | Install::Source)
        || matches!(
            updates.state,
            State::Checking | State::Fetching(_) | State::Ready(_)
        )
    {
        return;
    }
    let wanted = Arc::new(AtomicBool::new(true));
    let updates = cx.global_mut::<Updates>();
    updates.wanted = Some(wanted.clone());
    set_state(State::Checking, cx);
    let task = cx.spawn(async move |cx| {
        let asked = app.clone();
        let Some(found) = off_thread(move || {
            release::newer_than(asked.repo, &agent(&asked), asked.version, channel)
        })
        .await
        else {
            return;
        };
        // A check or a fetch that failed is tried again at the next tick,
        // not tomorrow: a fetch can fail only because CD was replacing the
        // rolling release's files as it read them.
        let release = match found {
            Ok(Some(release)) => release,
            Ok(None) => {
                cx.update(|cx| {
                    checked(cx);
                    set_state(State::Current, cx);
                    if take_tell(cx) {
                        let app = cx.global::<Updates>().app.clone();
                        (app.notice)(
                            format!("{} {} is the latest version", app.name, app.version),
                            cx,
                        );
                    }
                });
                return;
            }
            Err(e) => {
                log::warn!("updates: checking: {e}");
                cx.update(|cx| {
                    set_state(State::Failed(e.to_string()), cx);
                    if take_tell(cx) {
                        let notice = cx.global::<Updates>().app.notice;
                        notice(format!("Could not check for updates: {e}"), cx);
                    }
                });
                return;
            }
        };
        // Its files still to come: asked again at the next tick, as a check
        // that failed is, and meanwhile this version is the latest there is.
        if !install::attached(&app, &install, &release) {
            log::info!(
                "updates: {} has no file for this install yet",
                release.version
            );
            cx.update(|cx| {
                set_state(State::Current, cx);
                if take_tell(cx) {
                    let app = cx.global::<Updates>().app.clone();
                    (app.notice)(
                        format!("{} {} is the latest version", app.name, app.version),
                        cx,
                    );
                }
            });
            return;
        }
        let version = release.version.clone();
        if let Install::Told(_) = install {
            cx.update(|cx| {
                checked(cx);
                let tell = take_tell(cx);
                let told = &mut cx.global_mut::<Updates>().told;
                let new = tell || told.as_ref() != Some(&version);
                if new {
                    *told = Some(version.clone());
                }
                set_state(
                    State::Available {
                        version: version.clone(),
                        page: release.page.clone(),
                    },
                    cx,
                );
                if new && let Install::Told(why) = &install {
                    offer_page(&version, why, release.page, cx);
                }
            });
            return;
        }
        cx.update(|cx| {
            set_state(State::Fetching(version.clone()), cx);
            if take_tell(cx) {
                let app = cx.global::<Updates>().app.clone();
                (app.notice)(format!("Downloading {} {version}", app.name), cx);
            }
        });
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        let reports = cx.spawn(async move |cx| {
            while let Some((written, total, at)) = rx.next().await {
                cx.update(|cx| {
                    let fetch = cx.global::<Updates>().fetch.clone();
                    fetch.update(cx, |fetch, cx| {
                        fetch
                            .0
                            .get_or_insert_with(|| Fetched {
                                written: 0,
                                total: None,
                                rate: 0,
                                glides: ProgressGlides::new(RECKONS),
                                last: None,
                            })
                            .take(written, total, at);
                        cx.notify();
                    });
                });
            }
        });
        let going = wanted.clone();
        let mut sent: Option<Instant> = None;
        let progress = move |written: u64, total: Option<u64>| {
            let now = Instant::now();
            let due = sent.is_none_or(|sent| now.duration_since(sent) >= REPORT)
                || total == Some(written);
            if due {
                sent = Some(now);
                let _ = tx.unbounded_send((written, total, now));
            }
        };
        let staging = app.clone();
        let staged =
            off_thread(move || install::stage(&staging, &install, &release, &going, progress))
                .await;
        drop(reports);
        let Some(staged) = staged else {
            return;
        };
        if !wanted.load(Ordering::Relaxed) {
            return;
        }
        cx.update(|cx| match staged {
            Ok(staged) => {
                log::info!("updates: {version} is ready");
                checked(cx);
                cx.global_mut::<Updates>().staged = staged;
                set_state(State::Ready(version.clone()), cx);
                offer_restart(&version, cx);
            }
            Err(e) => {
                log::warn!("updates: fetching {version}: {e}");
                set_state(State::Failed(e), cx);
            }
        });
    });
    cx.global_mut::<Updates>().check = Some(task);
}

/// The menu's Check for Updates…: a check whose outcome is said, or what is
/// already under way.
fn asked(cx: &mut App) {
    let Some(updates) = cx.try_global::<Updates>() else {
        return;
    };
    let app = updates.app.clone();
    let name = app.name;
    match (&updates.install, &updates.state) {
        (Install::Unknown, _) => {
            (app.notice)("Still working out how this copy was installed".into(), cx)
        }
        (Install::Source, _) => {
            (app.notice)(format!("This copy of {name} does not update itself"), cx)
        }
        (_, State::Ready(version)) => {
            let version = version.clone();
            offer_restart(&version, cx);
        }
        (_, State::Checking) => (app.notice)("Already checking for updates".into(), cx),
        (_, State::Fetching(version)) => (app.notice)(format!("Downloading {name} {version}"), cx),
        _ => {
            cx.global_mut::<Updates>().tell = true;
            check(cx);
        }
    }
}

/// Whether the menu asked for the check now ending, cleared.
fn take_tell(cx: &mut App) -> bool {
    std::mem::take(&mut cx.global_mut::<Updates>().tell)
}

/// A check that reached an answer: the next is due a day from now.
fn checked(cx: &mut App) {
    cx.global_mut::<Updates>().last = Some(SystemTime::now());
}

/// A version fetched and waiting: asked once, in the main window, whether to
/// restart into it now. Declined, it is installed whenever the app next
/// quits.
fn offer_restart(version: &str, cx: &mut App) {
    let app = cx.global::<Updates>().app.clone();
    let name = app.name;
    let Some(main) = (app.window)(cx) else {
        (app.notice)(
            format!("{name} {version} is ready: it opens next time {name} starts"),
            cx,
        );
        return;
    };
    let confirm = ask::Confirm {
        title: format!("{name} {version} is ready").into(),
        verb: "restart now".into(),
        destructive: false,
        lines: vec![format!("{name} quits and opens again as {version}.").into()],
        note: Some(format!("Otherwise it is installed when {name} next quits.").into()),
    };
    main.update(cx, |_, window, cx| {
        ask::confirm(confirm, window, cx, restart)
    })
    .ok();
}

/// A version this install cannot take itself, said once: how it is updated,
/// and the release's page.
fn offer_page(version: &str, why: &str, page: String, cx: &mut App) {
    let app = cx.global::<Updates>().app.clone();
    let name = app.name;
    let Some(main) = (app.window)(cx) else {
        (app.notice)(format!("{name} {version} is out"), cx);
        return;
    };
    let confirm = ask::Confirm {
        title: format!("{name} {version} is out").into(),
        verb: "release notes".into(),
        destructive: false,
        lines: vec![why.to_owned().into()],
        note: None,
    };
    main.update(cx, |_, window, cx| {
        ask::confirm(confirm, window, cx, move |cx| cx.open_url(&page))
    })
    .ok();
}

/// Says so once when this launch runs a newer version than the last did,
/// however it was installed, and remembers this version for the next.
fn announce_updated(cx: &mut App) {
    let app = cx.global::<Updates>().app.clone();
    let task = cx.spawn(async move |cx| {
        let kept = app.clone();
        let Some(last) = off_thread(move || remember_version(&kept)).await else {
            return;
        };
        if last.is_some_and(|last| is_newer(app.version, &last)) {
            cx.update(|cx| (app.notice)(format!("Updated to {} {}", app.name, app.version), cx));
        }
    });
    task.detach();
}

/// The version the last launch ran, if one was kept, replaced by this one.
fn remember_version(app: &Updater) -> Option<String> {
    let path = app.state.join("last-version");
    let last = std::fs::read_to_string(&path)
        .ok()
        .map(|v| v.trim().to_owned());
    if last.as_deref() != Some(app.version) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(&path, app.version) {
            log::warn!("updates: could not keep the version run: {e}");
        }
    }
    last
}

pub fn restart(cx: &mut App) {
    if cx.has_global::<Updates>() {
        cx.global_mut::<Updates>().relaunch = true;
    }
    cx.quit();
}

fn set_state(state: State, cx: &mut App) {
    let fetching = matches!(state, State::Fetching(_));
    let updates = cx.global_mut::<Updates>();
    updates.state = state;
    let fetch = updates.fetch.clone();
    if !fetching {
        fetch.update(cx, |fetch, cx| {
            if fetch.0.take().is_some() {
                cx.notify();
            }
        });
    }
    cx.refresh_windows();
}

/// What the app calls itself to GitHub: its name and version.
fn agent(app: &Updater) -> String {
    format!(
        "{}/{}",
        app.repo.rsplit('/').next().unwrap_or(app.repo),
        app.version
    )
}

/// Runs blocking work on a thread of its own: a release's download takes
/// minutes on a slow link, which GPUI's background executor is not for.
/// `None` if the thread could not start or panicked.
fn off_thread<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> impl Future<Output = Option<T>> {
    let (tx, rx) = futures::channel::oneshot::channel();
    let spawned = std::thread::Builder::new()
        .name("update".into())
        .spawn(move || {
            let _ = tx.send(work());
        });
    if let Err(e) = &spawned {
        log::warn!("updates: could not start a thread: {e}");
    }
    async move { rx.await.ok() }
}
