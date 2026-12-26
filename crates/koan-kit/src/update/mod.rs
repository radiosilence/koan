//! Keeping a desktop app up to date from its GitHub releases, for any app
//! built on the kit: it names itself and its files (`Updater`), keeps the
//! person's two choices where it keeps its settings (`Prefs`), and draws the
//! kit's `section` wherever its settings are shown.
//!
//! One app follows either of two channels, and is the same app on both: the
//! numbered releases, and main, a rolling prerelease of each change to main
//! once its checks pass, which follows the releases too. Main is the app's
//! beta: those on it run every change, so a numbered release is a build that
//! has already been in use. Leaving main installs nothing by itself: a build
//! ahead of the latest release stays until a release passes it, or the
//! person asks to go back.
//!
//! A build from main may change the app's data in ways an older release
//! cannot read, so an app with data to protect says how to keep a copy and
//! put it back (`Data`): kept as the app quits to move from a release to a
//! build from main, put back as it goes back to a release.
//!
//! What an update can do depends on how this copy was installed. The DMG's
//! app on macOS and the AppImage on Linux replace themselves: the release's
//! file is fetched and checked against the digest GitHub published, and on
//! macOS the app inside it against the Developer ID this one is signed with.
//! It is put in place once the app has quit, by the app's own executable
//! started again for that alone (`enter`). A sandboxed app can do none of
//! this and leaves it to an XPC service in its bundle (`helper`), which
//! trusts it with nothing but the channel. A Homebrew cask's copy is the
//! DMG's app and replaces itself as it does; the cask declares
//! `auto_updates`, so `brew upgrade` leaves it alone. A `.deb` belongs to its
//! package manager, an app bundle the app cannot write to belongs to an
//! administrator, and a Mac app run from the disk image or from where it was
//! downloaded is asked to be moved to Applications first: those are only
//! told a version is out. A build from source never checks.
//!
//! A Mac app's bundle can also be replaced under it, by a package manager or
//! a copy dragged in. macOS then keeps the running process off the local
//! network until it is restarted, so the bundle is watched and a restart
//! offered (`State::Replaced`).
//!
//! What does not draw is in koan-update, so that the helper links no GPUI.

mod section;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use futures::StreamExt as _;
use koan_update::{Choice, Leave, Staged};

use crate::app::*;
use crate::components::sheet as ask;
use crate::components::{Glide, ProgressGlides, ProgressReport};

pub use koan_update::{
    Cask, Channel, Data, Entered, Install, Product, Release, enter, is_main, is_newer,
};
pub use section::section;

/// The XPC service that updates a sandboxed Mac app, inside its bundle. Its
/// binary depends on koan-update alone, as `koan_update::helper`, so that it
/// links no GPUI.
#[cfg(target_os = "macos")]
pub mod helper {
    pub use koan_update::helper::{Helper, run};
}

actions!(
    koan_kit,
    [
        /// Looks for a newer version now: the app menu's "Check for Updates…".
        CheckForUpdates
    ]
);

/// The app to keep up to date, and what the updater needs of it.
pub struct Updater {
    /// What it is and the files its releases carry.
    pub product: Product,
    /// The commit it was built from.
    pub build: &'static str,
    /// What `enter` returned, called first in the app's `main`: it carries
    /// what the app does about its data.
    pub entered: Entered,
    /// The XPC service in a sandboxed Mac app that updates it, by its bundle
    /// identifier. Without one a sandboxed app is only told of new versions.
    pub helper: Option<&'static str>,
    /// Where a download is staged: the app's cache directory.
    pub cache: PathBuf,
    /// Where the version last run is kept: the app's state directory.
    pub state: PathBuf,
    /// The window questions are asked in, if one is open.
    pub window: fn(&App) -> Option<AnyWindowHandle>,
    /// A line the app shows in passing, for when no window is open.
    pub notice: fn(String, &mut App),
}

/// The person's choices, kept by the app with its other settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Prefs {
    /// Fetch each new version and install it when the app quits.
    pub auto: bool,
    /// The channel chosen, or `None` for the one this build came from: a
    /// build from main, downloaded from its page, follows main until the
    /// person says otherwise.
    pub channel: Option<Channel>,
}

impl Prefs {
    /// The channel followed by a build of `version`.
    pub fn channel_for(&self, version: &str) -> Channel {
        self.channel.unwrap_or_else(|| {
            if is_main(version) {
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
    /// The version staged, put in place when the app quits.
    Ready(String),
    /// A build from main that has left main, ahead of the latest release:
    /// that release, which the person may go back to, and its page.
    Ahead {
        release: String,
        page: String,
    },
    /// A newer version this install cannot take itself, and its page.
    Available {
        version: String,
        page: String,
    },
    Failed(String),
    /// Something else replaced this copy while it runs: nothing is checked
    /// or installed over what it put there, and a restart opens it.
    Replaced,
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
    /// The version fetched and checked, put in place when the app quits.
    staged: Option<Staged>,
    /// What is fetched or staged is an older release, asked for.
    back: bool,
    /// Open the app again once the update is in.
    relaunch: bool,
    /// `None` until the app first gives them.
    prefs: Option<Prefs>,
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
        back: false,
        relaunch: false,
        prefs: None,
        last: None,
        told: None,
        tell: false,
        wanted: None,
        check: None,
        _schedule: None,
    });
    let schedule = cx.spawn(async move |cx| {
        let found = app.clone();
        let detected = off_thread(move || {
            let install = koan_update::detect(&found.product, found.helper);
            let failure = koan_update::take_failure(&found.state, &install);
            (install, failure)
        });
        let Some((install, failure)) = detected.await else {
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
        #[cfg(target_os = "macos")]
        cx.update(watch_bundle);
        cx.update(announce_updated);
        if let Some(why) = failure {
            log::warn!("updates: {why}");
            cx.update(|cx| not_installed(why, cx));
        }
        loop {
            let due = cx.update(|cx| {
                let u = cx.global::<Updates>();
                u.prefs.is_some_and(|p| p.auto)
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
        quitting(cx);
        async {}
    })
    .detach();
}

/// Waits, on a thread of its own, for the bundle to be replaced under the
/// app. What this copy was fetching or had staged is then dropped, as it may
/// be older than what replaced it, and a restart offered.
#[cfg(target_os = "macos")]
fn watch_bundle(cx: &mut App) {
    let waiting = off_thread(koan_update::replaced);
    cx.spawn(async move |cx| match waiting.await {
        Some(Ok(())) => cx.update(|cx| {
            log::info!("updates: the app was replaced while it runs");
            drop_update(cx);
            set_state(State::Replaced, cx);
            offer_reopen(cx);
        }),
        Some(Err(e)) => log::warn!("updates: not watching the app's bundle: {e}"),
        None => {}
    })
    .detach();
}

/// Whether this copy was replaced on disk while it runs.
pub fn replaced(cx: &App) -> bool {
    cx.try_global::<Updates>()
        .is_some_and(|u| u.state == State::Replaced)
}

/// Asks, in the main window, whether to restart into the copy that replaced
/// this one. Asked rather than done, since it interrupts what the app is
/// doing.
pub fn offer_reopen(cx: &mut App) {
    let Some(updates) = cx.try_global::<Updates>() else {
        return;
    };
    let app = updates.app.clone();
    let name = app.product.name;
    let Some(main) = (app.window)(cx) else {
        (app.notice)(
            format!("Another copy of {name} was installed over this one: restart it to finish"),
            cx,
        );
        return;
    };
    let confirm = ask::Confirm {
        title: format!("Restart {name}?").into(),
        verb: "restart now".into(),
        destructive: false,
        lines: vec![
            "Another copy was installed over this one while it was open.".into(),
            format!("Until {name} restarts, macOS may keep it from devices on the local network.")
                .into(),
        ],
        note: None,
    };
    main.update(cx, |_, window, cx| {
        ask::confirm(confirm, window, cx, restart)
    })
    .ok();
}

/// Stops a check or a fetch running and forgets a version staged. Whether one
/// was.
fn drop_update(cx: &mut App) -> bool {
    let updates = cx.global_mut::<Updates>();
    if let Some(wanted) = updates.wanted.take() {
        wanted.store(false, Ordering::Relaxed);
    }
    updates.check = None;
    updates.told = None;
    updates.back = false;
    updates.staged.take().is_some()
}

/// Starts what is left to do once this process has exited. Moving from a
/// release to a build from main, the app's data is copied first, here rather
/// than when the build was fetched so that the copy holds all there is; where
/// it cannot be, nothing is installed and the next launch says why.
fn quitting(cx: &mut App) {
    let Some(updates) = cx.try_global::<Updates>() else {
        return;
    };
    let app = &updates.app;
    let data = app.entered.data();
    let mut staged = updates.staged.as_ref();
    let mut failed = None;
    if let (Some(data), Some(next)) = (data, staged)
        && !is_main(app.product.version)
        && is_main(&next.version)
    {
        match (data.keep)() {
            Ok(()) => write_version(&kept_from(app), app.product.version),
            Err(why) => {
                failed = Some(format!(
                    "{} {} was not installed: {why}",
                    app.product.name, next.version
                ));
                staged = None;
            }
        }
    }
    // A release made since the copy was kept may read the data as it is, and
    // is new enough to be asked.
    let ask = staged.is_some_and(|next| {
        read_version(&kept_from(app)).is_some_and(|kept| is_newer(&next.version, &kept))
    });
    let left = koan_update::leave(Leave {
        install: &updates.install,
        staged,
        put_back: updates.back && data.is_some(),
        ask,
        relaunch: updates.relaunch,
        state: &app.state,
    });
    if let Err(why) = left {
        failed.get_or_insert(why);
    }
    if let Some(why) = failed {
        log::warn!("updates: {why}");
        koan_update::keep_failure(&app.state, &why);
    }
}

/// The person's choices as the app keeps them now, whoever changed them.
/// Turned on, a check now. Turned off, a fetch running is dropped and a
/// version waiting for quit is not installed, unless it is one the person
/// asked to go back to. Moved to another channel, either is dropped, and the
/// new channel is looked at straight away, updating automatically or not:
/// the person asked just now, and leaving main may leave a release to go
/// back to. The first call only says how things stood, and checks nothing
/// unless updating automatically.
pub fn follow(prefs: Prefs, cx: &mut App) {
    if !cx.has_global::<Updates>() {
        return;
    }
    let updates = cx.global_mut::<Updates>();
    let was = updates.prefs.replace(prefs);
    let Some(was) = was else {
        if prefs.auto {
            check(cx);
        }
        return;
    };
    if updates.state == State::Replaced {
        return;
    }
    let version = updates.app.product.version;
    let moved = was.channel_for(version) != prefs.channel_for(version);
    if moved || (was.auto && !prefs.auto && !updates.back) {
        let dropped = drop_update(cx);
        if dropped || moved || matches!(state(cx), State::Checking | State::Fetching(_)) {
            set_state(State::Idle, cx);
        }
    }
    if moved || (prefs.auto && !was.auto) {
        check(cx);
    }
}

/// The person's choices as last followed.
pub fn prefs(cx: &App) -> Prefs {
    cx.try_global::<Updates>()
        .and_then(|u| u.prefs)
        .unwrap_or_default()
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
    look(false, cx);
}

/// Fetches the latest release for a build from main ahead of it, once the
/// person has agreed to go back.
fn go_back(cx: &mut App) {
    look(true, cx);
}

fn look(back: bool, cx: &mut App) {
    let Some(updates) = cx.try_global::<Updates>() else {
        return;
    };
    let install = updates.install.clone();
    let app = updates.app.clone();
    let channel = prefs(cx).channel_for(app.product.version);
    if matches!(install, Install::Unknown | Install::Source)
        || matches!(
            updates.state,
            State::Checking | State::Fetching(_) | State::Ready(_) | State::Replaced
        )
    {
        return;
    }
    let wanted = Arc::new(AtomicBool::new(true));
    let updates = cx.global_mut::<Updates>();
    updates.wanted = Some(wanted.clone());
    updates.back = false;
    set_state(State::Checking, cx);
    let task = cx.spawn(async move |cx| {
        let asked = app.clone();
        let Some(found) = off_thread(move || koan_update::look(&asked.product, channel)).await
        else {
            return;
        };
        // A check or a fetch that failed is tried again at the next tick,
        // not tomorrow: a fetch can fail only because CD was replacing the
        // rolling release's files as it read them.
        let replaces = !matches!(install, Install::Told(_));
        let (release, back) = match found {
            Ok(Choice::Newer(release)) => (release, false),
            Ok(Choice::Back(release))
                if back && koan_update::attached(&app.product, &install, &release) =>
            {
                (release, true)
            }
            // Nothing to go back to until its files are attached.
            Ok(Choice::Back(release))
                if replaces && !koan_update::attached(&app.product, &install, &release) =>
            {
                cx.update(latest);
                return;
            }
            Ok(Choice::Back(release)) => {
                cx.update(|cx| {
                    checked(cx);
                    if take_tell(cx) {
                        let app = cx.global::<Updates>().app.clone();
                        (app.notice)(
                            format!(
                                "{} {} is ahead of the latest release, {}",
                                app.product.name, app.product.version, release.version
                            ),
                            cx,
                        );
                    }
                    let state = State::Ahead {
                        release: release.version,
                        page: release.page,
                    };
                    set_state(state, cx);
                });
                return;
            }
            Ok(Choice::Current) => {
                cx.update(|cx| {
                    checked(cx);
                    latest(cx);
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
        if !koan_update::attached(&app.product, &install, &release) {
            log::info!(
                "updates: {} has no file for this install yet",
                release.version
            );
            cx.update(latest);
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
            cx.global_mut::<Updates>().back = back;
            set_state(State::Fetching(version.clone()), cx);
            if take_tell(cx) {
                let app = cx.global::<Updates>().app.clone();
                (app.notice)(format!("Downloading {} {version}", app.product.name), cx);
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
        let staged = off_thread(move || {
            koan_update::stage(
                &staging.product,
                &install,
                &release,
                channel,
                back,
                &staging.cache,
                &going,
                progress,
            )
        })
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
                // The helper looks for itself, and may have found a later one.
                let version = staged.version.clone();
                log::info!("updates: {version} is ready");
                checked(cx);
                cx.global_mut::<Updates>().staged = Some(staged);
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

/// This version is the latest there is, said where the menu asked.
fn latest(cx: &mut App) {
    set_state(State::Current, cx);
    if take_tell(cx) {
        let app = cx.global::<Updates>().app.clone();
        (app.notice)(
            format!(
                "{} {} is the latest version",
                app.product.name, app.product.version
            ),
            cx,
        );
    }
}

/// Asks before going back to `release`, once the app's data is known to
/// allow it: what changed since this copy moved to main may go with it.
pub(super) fn offer_back(release: String, cx: &mut App) {
    let Some(updates) = cx.try_global::<Updates>() else {
        return;
    };
    let app = updates.app.clone();
    cx.spawn(async move |cx| {
        let name = app.product.name;
        let data = app.entered.data();
        let Some(possible) =
            off_thread(move || data.map_or(Ok(()), |data| (data.can_put_back)())).await
        else {
            return;
        };
        cx.update(|cx| {
            let Some(main) = (app.window)(cx) else {
                (app.notice)(format!("Open {name}'s window to go back to {release}"), cx);
                return;
            };
            let title = format!("Go back to {name} {release}?");
            main.update(cx, |_, window, cx| {
                // Settings asks from a window of its own.
                window.activate_window();
                if let Err(why) = possible {
                    let title = format!("{name} cannot go back to {release}");
                    ask::tell(title, vec![why.into()], window, cx);
                    return;
                }
                let confirm = ask::Confirm {
                    title: title.into(),
                    verb: "go back".into(),
                    destructive: true,
                    lines: vec![
                        format!("{name} {release} replaces {}, an earlier version.", app.product.version).into(),
                        format!("What changed in {name} since it moved to builds from main may be lost.").into(),
                    ],
                    note: Some(
                        format!("{release} is downloaded and checked first, and installed when {name} quits.").into(),
                    ),
                };
                ask::confirm(confirm, window, cx, go_back)
            })
            .ok();
        });
    })
    .detach();
}

/// The version the last run quit for did not go in: said where the person
/// is, and left as the section's state.
fn not_installed(why: String, cx: &mut App) {
    let app = cx.global::<Updates>().app.clone();
    if cx.global::<Updates>().state == State::Idle {
        set_state(State::Failed(why.clone()), cx);
    }
    (app.notice)(why, cx);
}

/// The menu's Check for Updates…: a check whose outcome is said, or what is
/// already under way.
fn asked(cx: &mut App) {
    let Some(updates) = cx.try_global::<Updates>() else {
        return;
    };
    let app = updates.app.clone();
    let name = app.product.name;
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
        (_, State::Replaced) => offer_reopen(cx),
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
    let name = app.product.name;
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
    let name = app.product.name;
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
        if last.is_some_and(|last| is_newer(app.product.version, &last)) {
            let (name, version) = (app.product.name, app.product.version);
            cx.update(|cx| (app.notice)(format!("Updated to {name} {version}"), cx));
        }
    });
    task.detach();
}

/// The version the last launch ran, if one was kept, replaced by this one.
fn remember_version(app: &Updater) -> Option<String> {
    let path = app.state.join("last-version");
    let last = read_version(&path);
    if last.as_deref() != Some(app.product.version) {
        write_version(&path, app.product.version);
    }
    last
}

/// The release the app's data was last kept from.
fn kept_from(app: &Updater) -> PathBuf {
    app.state.join("data-kept-from")
}

fn read_version(path: &Path) -> Option<String> {
    let version = std::fs::read_to_string(path).ok()?;
    Some(version.trim().to_owned())
}

fn write_version(path: &Path, version: &str) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(path, version) {
        log::warn!("updates: could not write {}: {e}", path.display());
    }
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
