//! The library watch and auto-sync threads, and the lock that lets one process at a time run them.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use notify::{ErrorKind, EventKind, RecursiveMode, Watcher};
use parking_lot::Mutex;

use crate::config::Config;
use crate::index::scanner::ScanResult;
use crate::index::watch::{WatchedRoot, can_change_index, identity, nearest_existing};

use super::*;

/// The right to scan and watch the library at `db_path`, held by one process
/// at a time: an exclusive `flock` on `watch.lock` beside the database. Two
/// servers share a database while one replaces the other, and two scanners
/// would only contend for its write lock. `None` while another process holds
/// it. The kernel drops the lock when the process ends, however it ends, so a
/// killed server cannot keep it.
pub fn try_watch_lock(db_path: &Path) -> std::io::Result<Option<std::fs::File>> {
    try_lock_beside(db_path, "watch.lock")
}

/// Lock `name` beside the database, or `None` while another has it locked.
pub(crate) fn try_lock_beside(
    db_path: &Path,
    name: &str,
) -> std::io::Result<Option<std::fs::File>> {
    let file = lock_file(db_path, name)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

/// [`try_watch_lock`], waiting as long as another process holds it. The
/// kernel wakes the waiter when the holder lets go; nothing polls.
pub fn watch_lock(db_path: &Path) -> std::io::Result<std::fs::File> {
    let file = lock_file(db_path, "watch.lock")?;
    file.lock()?;
    Ok(file)
}

fn lock_file(db_path: &Path, name: &str) -> std::io::Result<std::fs::File> {
    std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(db_path.with_file_name(name))
}

/// What the library watch reports about a scan it runs.
pub enum WatchScan<'a> {
    /// A scan is starting, and why: `start-up`, `folder change`, `periodic`
    /// or `new folder`. It may yet wait for another scan to leave the lane.
    Started(&'static str),
    /// Files read, of those the scan will read: first `done: 0`, once the
    /// count is known, then after each batch stored. See
    /// [`ScanOptions::on_read`](crate::index::scanner::ScanOptions::on_read).
    Read {
        done: u64,
        total: u64,
    },
    Finished(&'a ScanResult),
}

/// What wakes the library watch.
enum Heard {
    /// There is something in [`Unread`], where there was nothing.
    Fs,
    /// The config was written, and the folder list with it may have changed.
    Settings,
    /// A filesystem was mounted or unmounted somewhere on the machine.
    Mounts,
}

/// What the watcher has told of since the watch last looked. Nobody looks while
/// a scan runs or while the app is in the background, so a change is kept once
/// however often it is told: a file being copied is written thousands of times.
#[derive(Default)]
struct Unread {
    changes: HashSet<(EventKind, PathBuf)>,
    /// What had only its permissions or the like changed. The files in it are
    /// as they were, though a folder may have become one that can be read.
    touched: HashSet<PathBuf>,
    /// Some changes were dropped, by the system or here for being too many.
    lost: bool,
    /// The directories there was no room to watch, in one error. It names none
    /// where they may have been anywhere.
    full: Option<notify::Error>,
}

impl Unread {
    /// Past this many, scanning the library finds what changed as well.
    const MOST: usize = 20_000;

    /// Take in what the watcher says. True when there was nothing to look at
    /// before and there is now.
    fn hear(&mut self, told: notify::Result<notify::Event>) -> bool {
        let empty = self.is_empty();
        match told {
            Ok(event) => {
                self.lost |= event.need_rescan();
                let kind = event.kind;
                if can_change_index(&kind) {
                    self.changes
                        .extend(event.paths.into_iter().map(|path| (kind, path)));
                } else if self.touched.len() < Self::MOST {
                    self.touched.extend(event.paths);
                }
                self.lost |= self.changes.len() > Self::MOST;
                if self.lost {
                    self.changes.clear();
                }
            }
            Err(e) if matches!(e.kind, ErrorKind::MaxFilesWatch) => match &mut self.full {
                None => self.full = Some(e),
                Some(full) => {
                    let anywhere = full.paths.is_empty() || e.paths.is_empty();
                    full.paths.extend(e.paths);
                    if anywhere || full.paths.len() > Self::MOST {
                        full.paths.clear();
                    }
                }
            },
            Err(e) => log::warn!("library watch: {e}"),
        }
        empty && !self.is_empty()
    }

    fn is_empty(&self) -> bool {
        self.changes.is_empty() && self.touched.is_empty() && !self.lost && self.full.is_none()
    }
}

/// In place of a watcher that the system would not make. It refuses each
/// folder, which is then scanned on a timer.
struct Unmade;

impl Watcher for Unmade {
    fn new<F: notify::EventHandler>(_: F, _: notify::Config) -> notify::Result<Self> {
        Ok(Self)
    }
    fn watch(&mut self, _: &Path, _: RecursiveMode) -> notify::Result<()> {
        Err(notify::Error::generic("there is no watcher"))
    }
    fn unwatch(&mut self, _: &Path) -> notify::Result<()> {
        Ok(())
    }
    fn kind() -> notify::WatcherKind {
        notify::WatcherKind::NullWatcher
    }
}

/// The library's filesystem watches and target paths.
#[derive(Default)]
struct Watches {
    /// Library roots watched recursively.
    roots: Vec<WatchedRoot>,
    /// Existing folders the system cannot watch, usually because they
    /// contain too many directories. Skip retries while the root stays
    /// in `wanted` to avoid walking the tree on every recheck. One on a share
    /// that has yet to answer is among them, and is another root once it does.
    refused: Vec<WatchedRoot>,
    /// One-level watches on the nearest existing ancestor of each missing
    /// library folder, and which directory that was: a volume may be mounted
    /// over it, and the watch stays on what is underneath.
    followed: Vec<(PathBuf, Option<(u64, u64)>)>,
    /// Missing library folders as the kernel spells them. An event on one or
    /// on any of its ancestors triggers a recheck.
    awaited: Vec<PathBuf>,
    /// One of those may come without anything telling of it: it would be on a
    /// share, or the directory to follow could not be watched.
    unannounced: bool,
}

impl Watches {
    /// Whether there is anything to look at on a timer.
    fn on_a_timer(&self) -> bool {
        self.unannounced || self.unheard().next().is_some()
    }

    /// Folders to rescan periodically for missed changes.
    fn unheard(&self) -> impl Iterator<Item = &WatchedRoot> {
        self.roots.iter().filter(|r| !r.local).chain(&self.refused)
    }

    /// Update the watches for `configured`. The caller scans the returned
    /// paths to catch changes it missed before a folder joined the library
    /// or its volume came back.
    fn rewatch(
        &mut self,
        watcher: &mut dyn Watcher,
        configured: &[PathBuf],
        resolve: fn(&Path) -> io::Result<WatchedRoot>,
    ) -> Vec<PathBuf> {
        use io::ErrorKind::{NotADirectory, NotFound, PermissionDenied};
        let current = |folder: &PathBuf| match resolve(folder) {
            Ok(root) => Some(root),
            Err(e) if matches!(e.kind(), NotFound | NotADirectory | PermissionDenied) => None,
            // A share whose server is restarting, say. Nothing tells when it
            // answers again, so what is known of it stands until then.
            Err(e) => {
                let mut known = self.roots.iter().chain(&self.refused);
                let known = known.find(|root| root.path == *folder).cloned();
                Some(known.unwrap_or_else(|| {
                    log::warn!("{} does not answer: {e}", folder.display());
                    WatchedRoot::unanswered(folder)
                }))
            }
        };
        let wanted: Vec<WatchedRoot> = configured.iter().filter_map(current).collect();
        self.roots.retain(|root| {
            let keep = wanted.contains(root);
            if !keep {
                let_go(watcher, &root.path);
            }
            keep
        });
        self.refused.retain(|root| wanted.contains(root));
        // A directory is watched once, so one followed on the way to a missing
        // folder is let go before it is watched as a folder of its own.
        self.followed.retain(|(path, which)| {
            let folder = wanted
                .iter()
                .any(|root| root.identity.is_some() && root.identity == *which);
            if folder {
                let_go(watcher, path);
            }
            !folder
        });
        let mut fresh = Vec::new();
        for root in wanted {
            if self.roots.contains(&root) || self.refused.contains(&root) {
                continue;
            }
            if root.identity.is_none() {
                self.refused.push(root);
                continue;
            }
            fresh.push(root.path.clone());
            match watcher.watch(&root.path, RecursiveMode::Recursive) {
                Ok(()) => self.roots.push(root),
                Err(e) => self.refuse(watcher, root, &e),
            }
        }

        self.awaited.clear();
        self.unannounced = false;
        let mut follow = Vec::new();
        let missing = configured.iter().filter(|f| {
            !self
                .roots
                .iter()
                .chain(&self.refused)
                .any(|r| r.path == **f)
        });
        for path in missing {
            let Some((existing, spelled)) = nearest_existing(path) else {
                continue;
            };
            self.awaited.push(spelled);
            // A folder watched whole already hears it.
            let inside = self
                .roots
                .iter()
                .any(|r| existing.starts_with(&r.real) || existing.starts_with(&r.path));
            if inside {
                continue;
            }
            self.unannounced |= !resolve(&existing).is_ok_and(|root| root.local);
            let which = identity(&existing).ok();
            let existing = (existing, which);
            if !follow.contains(&existing) {
                follow.push(existing);
            }
        }
        self.followed.retain(|followed| {
            let keep = follow.contains(followed);
            if !keep {
                let_go(watcher, &followed.0);
            }
            keep
        });
        for directory in follow {
            if self.followed.contains(&directory) {
                continue;
            }
            match watcher.watch(&directory.0, RecursiveMode::NonRecursive) {
                Ok(()) => self.followed.push(directory),
                Err(e) => {
                    log::debug!("could not follow {}: {e}", directory.0.display());
                    self.unannounced = true;
                }
            }
        }
        fresh
    }

    /// Switch folders that hit the watch limit to periodic scans. If `e` gives
    /// no path, switch all watched folders. Returns whether the caller must
    /// scan the library for changes missed meanwhile.
    fn give_up(&mut self, watcher: &mut dyn Watcher, e: &notify::Error) -> bool {
        let hit = |root: &WatchedRoot| {
            let inside = |p: &PathBuf| p.starts_with(&root.path) || p.starts_with(&root.real);
            e.paths.iter().any(inside)
        };
        // This error dates from before kōan stopped watching the folder.
        if self.refused.iter().any(hit) && !self.roots.iter().any(hit) {
            return false;
        }
        let mut missed = false;
        for root in std::mem::take(&mut self.roots) {
            if e.paths.is_empty() || hit(&root) {
                self.refuse(watcher, root, e);
                missed = true;
            } else {
                self.roots.push(root);
            }
        }
        // On this error notify also drops the new directories it had yet to
        // watch, in any folder, even if the one that failed has been removed
        // since.
        missed |= self.roots.iter().any(|root| root.local);
        self.renew(watcher);
        missed
    }

    /// The system says that `path` was removed. If it was a folder, its watch
    /// has gone with it, and one made there since may have its inode.
    fn removed(&mut self, watcher: &mut dyn Watcher, path: &Path) {
        self.roots.retain(|root| {
            let gone = *path == root.path || *path == root.real;
            if gone {
                let_go(watcher, &root.path);
            }
            !gone
        });
    }

    /// Watch the local folders again, for the directories in them that notify
    /// never heard were made. It keeps the watches it has. A folder on a share
    /// is scanned on a timer in any case.
    fn renew(&mut self, watcher: &mut dyn Watcher) {
        for root in std::mem::take(&mut self.roots) {
            if !root.local {
                self.roots.push(root);
                continue;
            }
            match watcher.watch(&root.path, RecursiveMode::Recursive) {
                Ok(()) => self.roots.push(root),
                Err(e) => self.refuse(watcher, root, &e),
            }
        }
    }

    /// Scan `root` on a timer instead of watching it.
    fn refuse(&mut self, watcher: &mut dyn Watcher, root: WatchedRoot, e: &notify::Error) {
        log::warn!(
            "could not watch {}: {e}; scanning it every quarter of an hour instead{}",
            root.path.display(),
            if matches!(e.kind, ErrorKind::MaxFilesWatch) {
                ". On Linux, raise fs.inotify.max_user_watches to cover all watches for this user and restart kōan"
            } else {
                ""
            }
        );
        // Partial watches still count towards the limit.
        let_go(watcher, &root.path);
        self.refused.push(root);
    }
}

/// Release watches so they no longer count towards the system's limit.
fn let_go(watcher: &mut dyn Watcher, path: &Path) {
    match watcher.unwatch(path) {
        // The watch never began or the folder is gone.
        Ok(())
        | Err(notify::Error {
            kind: ErrorKind::WatchNotFound,
            ..
        }) => {}
        Err(e) => log::warn!("could not stop watching {}: {e}", path.display()),
    }
}

/// Index files that appear in the library folders while koan is running.
///
/// One incremental scan shortly after startup — the walk is a fraction of a
/// second even across fifty thousand files, and everything unchanged is skipped
/// on its mtime and size — then a scan of whatever the folders say changed.
///
/// Only the directories events name are scanned: walking the whole library for
/// one new album costs a spinning disk minutes. Events that cannot change the
/// index — access, metadata, Syncthing's bookkeeping, partial downloads — are
/// dropped before they count (see `index::watch`). The whole library is scanned
/// only when the watcher reports it lost events, or when so many directories
/// changed at once that walking them one by one would cost more.
///
/// Changes are debounced: copying an album in produces a burst of events, and
/// scanning once per file would be both slow and pointless. A scan that lands
/// halfway through a move is corrected by the scan the rest of the move's
/// events bring, since a directory scan removes what is no longer under it.
///
/// The folder list is read again whenever this process writes the config, so a
/// folder added is watched without a restart. What another process or somebody's
/// editor writes is not heard of: it counts from the next time the list is read,
/// or the next start. While the config cannot be read, the folders stay as they
/// were. A configured folder that is not there yet is awaited through its
/// nearest existing ancestor, and watched once it appears. The list is read, and
/// each folder's identity checked, whenever a filesystem is mounted or
/// unmounted, so a volume unplugged and plugged back in is watched afresh and
/// rescanned. A folder on a network share is rescanned every quarter of an hour
/// as well, since a file another machine writes there raises no event on this
/// one; the list is read before that too, so that a share removed elsewhere is
/// not indexed again. A share that does not answer keeps the watch it has, and
/// a folder missing from one is looked for as often. Only network shares and
/// folders the system cannot watch need periodic scans.
///
/// `on_scan` is told when each scan starts, how far it has got and how it
/// ended, so a UI can show it.
pub fn spawn_library_watch(
    db_path: std::path::PathBuf,
    on_scan: impl Fn(WatchScan) + Send + Sync + 'static,
) -> Option<std::thread::JoinHandle<()>> {
    // How often a folder on a network share is scanned whole. Unchanged files
    // are skipped on mtime and size, so an idle one is a second's work.
    const RESCAN: Duration = Duration::from_secs(15 * 60);
    spawn_library_watch_with(db_path, on_scan, RESCAN, WatchedRoot::resolve)
}

/// [`spawn_library_watch`] for a test, which has neither a network share nor a
/// quarter of an hour: `resolve` says what a folder is, and `rescan` how often
/// a shared one is scanned.
#[doc(hidden)]
pub fn spawn_library_watch_with(
    db_path: PathBuf,
    on_scan: impl Fn(WatchScan) + Send + Sync + 'static,
    rescan: Duration,
    resolve: fn(&Path) -> io::Result<WatchedRoot>,
) -> Option<std::thread::JoinHandle<()>> {
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeSet;
    use std::time::Instant;

    use crate::index::scanner::{self, ScanOptions};
    use crate::index::watch::{on_mount_change, scan_target, watcher};

    // Copying an album in is a burst of events. Wait for it to stop before
    // scanning, rather than scanning per file.
    const SETTLE: Duration = Duration::from_secs(5);
    // Past this many directories one walk of the library is cheaper than many.
    const MAX_DIRS: usize = 200;

    std::thread::Builder::new()
        .name("koan-library-watch".into())
        .spawn(move || {
            // Another process watching this library, as an outgoing server
            // does while its replacement starts, keeps the watch until it
            // exits; this thread sleeps in the kernel until then. Serving
            // does not wait for it. A directory that cannot hold the lock
            // file is one koan is not sharing, so it watches as before.
            let _lock = match try_watch_lock(&db_path) {
                Ok(Some(lock)) => Some(lock),
                Ok(None) => {
                    log::info!(
                        "another koan is watching this library; serving, and waiting to take over"
                    );
                    let lock = watch_lock(&db_path);
                    if lock.is_ok() {
                        log::info!("library watch: taken over");
                    }
                    lock.inspect_err(|e| log::warn!("library watch: lock: {e}"))
                        .ok()
                }
                Err(e) => {
                    log::warn!("library watch: no lock beside the database: {e}");
                    None
                }
            };
            // One connection, opened once and kept between scans.
            let pool = crate::db::pool::Pool::new(db_path.clone());
            // The defaults that stand in for a config that cannot be read have
            // no folder, and would end every watch.
            let known = RefCell::new(Vec::new());
            let unreadable = Cell::new(false);
            let folders = || {
                match Config::load() {
                    Ok(config) => {
                        unreadable.set(false);
                        *known.borrow_mut() = config.library.folders;
                    }
                    Err(e) if !unreadable.replace(true) => {
                        log::warn!("library watch: keeping the folders as they were: {e}");
                    }
                    Err(_) => {}
                }
                known.borrow().clone()
            };
            // Scans `only`, or every folder. One that was removed since, as
            // may happen while the scan before runs, is left alone.
            let scan = |reason, only: Option<&[PathBuf]>, dirs: Option<&[PathBuf]>| {
                let mut folders = folders();
                folders.retain(|f| only.is_none_or(|only| only.contains(f)));
                if folders.is_empty() {
                    return;
                }
                // Refused once a newer koan sharing the database has upgraded
                // it: what this build would write is no longer its shape.
                let Ok(db) = pool.get() else {
                    return;
                };
                on_scan(WatchScan::Started(reason));
                let on_read = |done, total| on_scan(WatchScan::Read { done, total });
                let opts = ScanOptions {
                    on_read: Some(&on_read),
                    ..Default::default()
                };
                // A scan that panics is reported as stopped part way, and the
                // watch carries on: the next change or rescan tries again.
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match dirs {
                        Some(dirs) => scanner::scan_dirs(&db, &folders, dirs, opts, None),
                        None => scanner::full_scan(&db, &folders, opts, None),
                    }))
                    .unwrap_or_else(|_| {
                        log::error!("{reason} scan panicked");
                        let mut stopped = ScanResult::default();
                        stopped.incomplete = true;
                        stopped
                    });
                on_scan(WatchScan::Finished(&result));
                log::info!(
                    "{reason} scan: {} added, {} updated, {} removed, {} unchanged",
                    result.added,
                    result.updated,
                    result.removed,
                    result.skipped
                );
            };

            let (tx, rx) = std::sync::mpsc::channel();
            crate::signal::forward(crate::signal::config_changed(), tx.clone(), || {
                Heard::Settings
            });
            {
                let tx = tx.clone();
                on_mount_change(move || tx.send(Heard::Mounts).is_ok());
            }
            let unread = Arc::new(Mutex::new(Unread::default()));
            let telling = unread.clone();
            let mut watcher: Box<dyn Watcher> = match watcher(move |told| {
                if telling.lock().hear(told) {
                    let _ = tx.send(Heard::Fs);
                }
            }) {
                Ok(watcher) => Box::new(watcher),
                Err(e) => {
                    log::warn!(
                        "could not make a watcher for the library folders: {e}. On Linux, \
                         fs.inotify.max_user_instances limits how many this user may have"
                    );
                    Box::new(Unmade)
                }
            };
            let watcher = &mut *watcher;

            let mut watches = Watches::default();
            // After the first frame and the first track, not competing with them.
            std::thread::sleep(Duration::from_secs(3));
            watches.rewatch(watcher, &folders(), resolve);
            scan("start-up", None, None);

            let mut dirs = BTreeSet::new();
            let mut everything = false;
            let mut lost = false;
            let mut recheck = false;
            let mut settle_at: Option<Instant> = None;
            let mut rescan_at = Instant::now() + rescan;
            loop {
                // Changes heard meanwhile wait in `unread`; a rescan that fell
                // due runs as soon as this returns.
                crate::quiet::wait_until_awake();
                // Leave the rescan timer idle until a folder needs it,
                // then give that folder a full interval.
                let timed = watches.on_a_timer();
                if !timed {
                    rescan_at = Instant::now() + rescan;
                }
                let rescan_due = timed.then_some(rescan_at);
                let heard = match settle_at.into_iter().chain(rescan_due).min() {
                    Some(wake) => rx.recv_timeout(wake.saturating_duration_since(Instant::now())),
                    None => rx
                        .recv()
                        .map_err(|_| std::sync::mpsc::RecvTimeoutError::Disconnected),
                };
                match heard {
                    Ok(Heard::Settings | Heard::Mounts) => recheck = true,
                    Ok(Heard::Fs) => {
                        let read = std::mem::take(&mut *unread.lock());
                        let mut changed = read.lost;
                        lost |= read.lost;
                        // The folder itself coming or going: unmounted, or
                        // renamed away. Its identity says which. Or a path
                        // awaited, or a directory on the way to one, appearing.
                        let concerns_a_folder = |watches: &Watches, path: &PathBuf| {
                            let mut roots = watches.roots.iter();
                            roots.any(|r| *path == r.path || *path == r.real)
                                || watches.awaited.iter().any(|a| a.starts_with(path))
                        };
                        recheck |= read
                            .touched
                            .iter()
                            .any(|path| concerns_a_folder(&watches, path));
                        for (kind, path) in &read.changes {
                            if concerns_a_folder(&watches, path) {
                                recheck = true;
                                if kind.is_remove() {
                                    watches.removed(watcher, path);
                                }
                            } else if let Some(dir) = scan_target(kind, path, &watches.roots) {
                                dirs.insert(dir);
                                changed = true;
                            }
                        }
                        if let Some(e) = &read.full {
                            if watches.give_up(watcher, e) {
                                everything = true;
                                changed = true;
                            }
                            // One that was removed cannot be watched either.
                            recheck = true;
                        }
                        if changed {
                            settle_at = Some(Instant::now() + SETTLE);
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }

                let now = Instant::now();
                let mut periodic = rescan_due.is_some_and(|at| now >= at);
                let settled = settle_at.is_some_and(|at| now >= at);
                // Nothing tells of a list that another process changed, nor of
                // a share that answers again. What was lost may have been a
                // folder's coming or going.
                recheck |= periodic || (settled && lost);
                let mut fresh = Vec::new();
                if std::mem::take(&mut recheck) {
                    fresh = watches.rewatch(watcher, &folders(), resolve);
                    if !fresh.is_empty() {
                        scan("new folder", Some(&fresh), None);
                    }
                }
                // The idle wait may have outlasted the rescan interval.
                if !timed {
                    rescan_at = Instant::now() + rescan;
                }
                // The periodic scan became due while kōan read the new folders.
                // Run it now, because kōan can still skip the folders it has
                // just read.
                periodic |= rescan_due.is_some_and(|at| Instant::now() >= at);
                if settled {
                    // inotify watches each directory by itself, so one whose
                    // making was lost is not watched. The scan after finds what
                    // it held before.
                    if std::mem::take(&mut lost) {
                        everything = true;
                        if cfg!(any(target_os = "linux", target_os = "android")) {
                            watches.renew(watcher);
                        }
                    }
                    let changed =
                        scanner::minimal_dirs(std::mem::take(&mut dirs).into_iter().collect());
                    if everything || changed.len() > MAX_DIRS {
                        scan("folder change", None, None);
                        rescan_at = Instant::now() + rescan;
                        periodic = false;
                    } else {
                        scan("folder change", None, Some(&changed));
                    }
                    everything = false;
                    settle_at = None;
                }
                if periodic {
                    let mut shared: Vec<PathBuf> =
                        watches.unheard().map(|r| r.path.clone()).collect();
                    // Skip the folders that have just been scanned because they
                    // are new.
                    shared.retain(|path| !fresh.contains(path));
                    if !shared.is_empty() {
                        scan("periodic", Some(&shared), None);
                    }
                    rescan_at = Instant::now() + rescan;
                }
            }
        })
        .ok()
}

/// What auto-sync acts on. Anything else written to the config wakes it and is
/// ignored.
#[derive(PartialEq)]
struct AutoSync {
    on: bool,
    interval_mins: u64,
    server: (String, String),
}

impl AutoSync {
    fn of(cfg: &Config) -> Self {
        Self {
            on: cfg.remote.enabled && cfg.remote.auto_sync,
            interval_mins: cfg.remote.auto_sync_interval_mins,
            server: (cfg.remote.url.clone(), cfg.remote.username.clone()),
        }
    }
}

/// What wakes auto-sync between runs.
enum Woke {
    Settings,
    Link,
}

/// Keep the library in step with the server, without being asked.
///
/// One sync shortly after startup, then every `auto_sync_interval_mins` for a
/// server that cannot say when it changes. A koan server can: it tells every
/// app where its library is as it links and as it moves, and sends a sync when
/// a playlist does, or queues one for an app that was away. A timer would only
/// ask a question already answered, and none is set while the link is up. Each
/// run walks the library only if the server says it moved — see
/// `Walk::IfChanged` — which is what makes it cheap enough to run unattended.
///
/// Between runs this sleeps until the interval is up or koan writes a change
/// to the remote settings — auto-sync turned on, another server signed in to —
/// which runs it again at once.
///
/// The startup run is delayed a few seconds so it is not competing with the
/// first frame and the first track for the disk.
///
/// `on_state` reports whether a sync is running, so a UI can say so rather than
/// appearing to do nothing, and `on_progress` how far it has got.
pub fn spawn_auto_sync(
    db_path: std::path::PathBuf,
    on_state: impl Fn(bool) + Send + 'static,
    on_progress: impl Fn(crate::remote::sync::SyncProgress) + Send + Sync + 'static,
) -> Option<std::thread::JoinHandle<()>> {
    use std::time::{Duration, Instant};

    std::thread::Builder::new()
        .name("koan-auto-sync".into())
        .spawn(move || {
            crate::qos::set_current(crate::qos::Qos::Utility);
            // Before the first run, so a change while it runs is heard after.
            let (tx, rx) = std::sync::mpsc::channel();
            crate::signal::forward(crate::signal::config_changed(), tx.clone(), || {
                Woke::Settings
            });
            crate::signal::forward(crate::signal::link_changed(), tx, || Woke::Link);
            let mut sync = true;
            let pool = crate::db::pool::Pool::new(db_path);
            std::thread::sleep(Duration::from_secs(5));
            loop {
                // Due while the app was in the background: runs when it is not.
                crate::quiet::wait_until_awake();
                let cfg = Config::cached();
                let settings = AutoSync::of(&cfg);

                if std::mem::take(&mut sync)
                    && settings.on
                    && let Some(client) = subsonic_client(&cfg)
                    && let Ok(db) = pool.get()
                {
                    on_state(true);
                    match sync_remote(
                        &db,
                        &client,
                        Walk::IfChanged,
                        &cfg.remote.url,
                        &cfg.remote.username,
                        &on_progress,
                    ) {
                        Ok(s) => log::info!(
                            "auto sync: {} artists, {} albums, {} tracks ({} albums failed); \
                             favourites {}↑ {}↓; playlists {}↓ {}↑",
                            s.library.artists_synced,
                            s.library.albums_synced,
                            s.library.tracks_synced,
                            s.library.albums_failed,
                            s.favourites.pushed,
                            s.favourites.imported,
                            s.playlists.pulled,
                            s.playlists.pushed,
                        ),
                        Err(crate::remote::sync::SyncError::Cancelled) => {
                            log::info!("auto sync cancelled")
                        }
                        Err(e) => log::warn!("auto sync failed: {e}"),
                    }
                    on_state(false);
                }

                // The interval, while no link is up to say when the library
                // changed. A link coming up or going down plans it again.
                let linked = crate::remote::devices::linked();
                let due = (settings.on && settings.interval_mins > 0 && !linked)
                    .then(|| Instant::now() + Duration::from_secs(settings.interval_mins * 60));
                sync = loop {
                    let heard = match due {
                        Some(due) => rx.recv_timeout(due.saturating_duration_since(Instant::now())),
                        None => rx
                            .recv()
                            .map_err(|_| std::sync::mpsc::RecvTimeoutError::Disconnected),
                    };
                    match heard {
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => break true,
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                        Ok(Woke::Settings) if AutoSync::of(&Config::cached()) != settings => {
                            break true;
                        }
                        Ok(Woke::Link) if crate::remote::devices::linked() != linked => {
                            break false;
                        }
                        Ok(_) => {}
                    }
                };
            }
        })
        .ok()
}

#[cfg(test)]
mod watch_lock_tests {
    use super::*;

    /// Two processes on one database: whoever holds the lock watches, the
    /// other waits, and takes over once the first lets go. `flock` locks
    /// belong to the open file, so two opens in one process stand in for two
    /// processes.
    #[test]
    fn one_watcher_per_database_and_the_next_takes_over() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("koan.db");
        let first = try_watch_lock(&db).unwrap().expect("the first takes it");
        assert!(try_watch_lock(&db).unwrap().is_none(), "the second waits");
        assert!(dir.path().join("watch.lock").exists());
        drop(first);
        assert!(try_watch_lock(&db).unwrap().is_some(), "and then takes it");
    }

    /// The waiting side blocks in the kernel and wakes when the holder lets
    /// go, with no retry interval to sit out.
    #[test]
    fn a_waiting_watcher_wakes_when_the_lock_is_released() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("koan.db");
        let first = try_watch_lock(&db).unwrap().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let waiting = db.clone();
        std::thread::spawn(move || {
            let lock = watch_lock(&waiting);
            let _ = tx.send(lock.is_ok());
        });
        assert!(
            rx.recv_timeout(std::time::Duration::from_millis(200))
                .is_err(),
            "it waits while the lock is held"
        );
        drop(first);
        assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(5)), Ok(true));
    }

    #[test]
    fn databases_in_different_directories_do_not_share_a_lock() {
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let _a = try_watch_lock(&a.path().join("koan.db")).unwrap().unwrap();
        assert!(try_watch_lock(&b.path().join("koan.db")).unwrap().is_some());
    }
}

#[cfg(test)]
mod unread_tests {
    use super::*;
    use notify::Event;
    use notify::event::{CreateKind, DataChange, Flag, MetadataKind, ModifyKind};

    const WRITTEN: EventKind = EventKind::Modify(ModifyKind::Data(DataChange::Any));

    fn told(kind: EventKind, path: &str) -> notify::Result<Event> {
        Ok(Event::new(kind).add_path(path.into()))
    }

    #[test]
    fn a_file_written_many_times_is_one_change() {
        let mut unread = Unread::default();
        assert!(unread.hear(told(WRITTEN, "/music/01.flac")));
        for _ in 0..1000 {
            assert!(!unread.hear(told(WRITTEN, "/music/01.flac")), "told once");
        }
        unread.hear(told(EventKind::Create(CreateKind::File), "/music/01.flac"));
        assert_eq!(unread.changes.len(), 2);

        std::mem::take(&mut unread);
        assert!(unread.hear(told(WRITTEN, "/music/01.flac")), "news again");
    }

    #[test]
    fn more_changes_than_are_worth_telling_apart_are_a_scan_of_everything() {
        let mut unread = Unread::default();
        for i in 0..Unread::MOST {
            unread.hear(told(WRITTEN, &format!("/music/{i}.flac")));
        }
        assert!(!unread.lost);
        assert!(!unread.hear(told(WRITTEN, "/music/one more.flac")));
        assert!(unread.lost && unread.changes.is_empty());
        unread.hear(told(WRITTEN, "/music/another.flac"));
        assert!(unread.changes.is_empty(), "nothing more is kept");
    }

    /// `chmod -R` over the library changes nothing that a scan would read.
    #[test]
    fn permissions_changed_however_often_are_no_reason_to_scan() {
        let touched = EventKind::Modify(ModifyKind::Metadata(MetadataKind::Permissions));
        let mut unread = Unread::default();
        for i in 0..Unread::MOST + 10 {
            unread.hear(told(touched, &format!("/music/{i}.flac")));
        }
        unread.hear(told(WRITTEN, "/music/written.flac"));
        assert!(!unread.lost);
        assert_eq!(unread.touched.len(), Unread::MOST);
        assert_eq!(unread.changes.len(), 1);
    }

    #[test]
    fn what_the_system_dropped_is_a_scan_of_everything() {
        let mut unread = Unread::default();
        assert!(unread.hear(Ok(Event::new(EventKind::Other).set_flag(Flag::Rescan))));
        assert!(unread.lost);
    }

    #[test]
    fn every_directory_there_was_no_room_for_is_kept() {
        let full =
            |path: &str| Err(notify::Error::new(ErrorKind::MaxFilesWatch).add_path(path.into()));
        let mut unread = Unread::default();
        assert!(unread.hear(full("/music/a")));
        assert!(!unread.hear(full("/other/b")));
        let paths = |unread: &Unread| unread.full.as_ref().unwrap().paths.clone();
        assert_eq!(
            paths(&unread),
            [Path::new("/music/a"), Path::new("/other/b")]
        );
        // One that says no more than that there was no room.
        unread.hear(Err(notify::Error::new(ErrorKind::MaxFilesWatch)));
        unread.hear(full("/music/c"));
        assert!(paths(&unread).is_empty());
        assert!(!Unread::default().hear(Err(notify::Error::generic("no such directory"))));
    }
}

#[cfg(test)]
mod watches_tests {
    use super::*;

    /// A watcher that accepts up to `room` recursive watches.
    struct Limited {
        room: usize,
        watched: Vec<PathBuf>,
        tries: usize,
    }

    impl Watcher for Limited {
        fn new<F: notify::EventHandler>(_: F, _: notify::Config) -> notify::Result<Self> {
            unreachable!()
        }
        fn watch(&mut self, path: &Path, mode: RecursiveMode) -> notify::Result<()> {
            if mode == RecursiveMode::Recursive {
                self.tries += 1;
                // Like inotify, keep partial watches on failure.
                if !self.watched.iter().any(|p| p == path) {
                    self.watched.push(path.to_owned());
                }
                if self.watched.len() > self.room {
                    return Err(notify::Error::new(notify::ErrorKind::MaxFilesWatch));
                }
            }
            Ok(())
        }
        fn unwatch(&mut self, path: &Path) -> notify::Result<()> {
            self.watched.retain(|p| p != path);
            Ok(())
        }
        fn kind() -> notify::WatcherKind {
            notify::WatcherKind::NullWatcher
        }
    }

    #[test]
    fn a_folder_too_large_to_watch_is_tried_once_and_scanned_on_a_timer() {
        let dir = tempfile::tempdir().unwrap();
        let (small, large) = (dir.path().join("small"), dir.path().join("large"));
        std::fs::create_dir(&small).unwrap();
        std::fs::create_dir(&large).unwrap();
        let folders = [small.clone(), large.clone()];
        let mut system = Limited {
            room: 1,
            watched: Vec::new(),
            tries: 0,
        };
        let mut watches = Watches::default();

        let fresh = watches.rewatch(&mut system, &folders, WatchedRoot::resolve);
        assert_eq!(fresh, folders, "both are scanned as new");
        assert_eq!(
            system.watched,
            std::slice::from_ref(&small),
            "nothing left half watched"
        );
        assert!(watches.unheard().any(|r| r.path == large));
        assert!(
            !watches.awaited.iter().any(|a| a.ends_with("large")),
            "it is there: an event on it is no reason to look again"
        );

        // Rechecks must not retry the failed watch.
        for _ in 0..3 {
            assert!(
                watches
                    .rewatch(&mut system, &folders, WatchedRoot::resolve)
                    .is_empty()
            );
        }
        assert_eq!(system.tries, 2);

        // Re-adding the folder triggers a retry.
        watches.rewatch(&mut system, &folders[..1], WatchedRoot::resolve);
        assert!(watches.unheard().all(|r| r.path != large));
        system.room = 2;
        watches.rewatch(&mut system, &folders, WatchedRoot::resolve);
        assert!(watches.roots.iter().any(|r| r.path == large));
    }

    /// A new directory can push a watched folder over the limit.
    #[test]
    fn a_folder_that_outgrows_the_limit_is_scanned_on_a_timer() {
        let dir = tempfile::tempdir().unwrap();
        let (music, other) = (dir.path().join("music"), dir.path().join("other"));
        std::fs::create_dir(&music).unwrap();
        std::fs::create_dir(&other).unwrap();
        let folders = [music.clone(), other.clone()];
        let mut system = Limited {
            room: 2,
            watched: Vec::new(),
            tries: 0,
        };
        let mut watches = Watches::default();
        watches.rewatch(&mut system, &folders, WatchedRoot::resolve);
        assert_eq!(watches.unheard().count(), 0);

        let full = notify::Error::new(ErrorKind::MaxFilesWatch).add_path(music.join("New Album"));
        assert!(watches.give_up(&mut system, &full));
        let unheard: Vec<_> = watches.unheard().map(|r| &r.path).collect();
        assert_eq!(unheard, [&music]);
        assert_eq!(system.watched, std::slice::from_ref(&other));
        assert_eq!(
            system.tries, 3,
            "the other is watched again, for the directories dropped with the error"
        );
        assert!(
            !watches.give_up(&mut system, &full),
            "a second error for the same folder changes nothing"
        );
        assert!(
            watches
                .rewatch(&mut system, &folders, WatchedRoot::resolve)
                .is_empty()
        );
        assert_eq!(system.tries, 3, "not tried again");
    }

    /// Settings can remove a folder before its error is read.
    #[test]
    fn an_error_from_a_removed_folder_still_renews_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let (music, other) = (dir.path().join("music"), dir.path().join("other"));
        std::fs::create_dir(&music).unwrap();
        std::fs::create_dir(&other).unwrap();
        let folders = [music.clone(), other.clone()];
        let mut system = Limited {
            room: 2,
            watched: Vec::new(),
            tries: 0,
        };
        let mut watches = Watches::default();
        watches.rewatch(&mut system, &folders, WatchedRoot::resolve);
        watches.rewatch(&mut system, &folders[1..], WatchedRoot::resolve);

        let full = notify::Error::new(ErrorKind::MaxFilesWatch).add_path(music.join("New Album"));
        assert!(watches.give_up(&mut system, &full));
        assert_eq!(system.tries, 3, "`other` is watched again");
        assert_eq!(watches.unheard().count(), 0);
    }

    /// Watching the other folders again can reach the limit too.
    #[test]
    fn a_folder_that_no_longer_fits_beside_a_refused_one_is_refused_as_well() {
        let dir = tempfile::tempdir().unwrap();
        let (music, other) = (dir.path().join("music"), dir.path().join("other"));
        std::fs::create_dir(&music).unwrap();
        std::fs::create_dir(&other).unwrap();
        let mut system = Limited {
            room: 2,
            watched: Vec::new(),
            tries: 0,
        };
        let mut watches = Watches::default();
        watches.rewatch(
            &mut system,
            &[music.clone(), other.clone()],
            WatchedRoot::resolve,
        );
        system.room = 0;
        let full = notify::Error::new(ErrorKind::MaxFilesWatch).add_path(music.join("New Album"));
        assert!(watches.give_up(&mut system, &full));
        let unheard: Vec<_> = watches.unheard().map(|r| &r.path).collect();
        assert_eq!(unheard, [&music, &other]);
        assert!(system.watched.is_empty(), "nothing left half watched");
    }

    #[test]
    fn every_folder_is_scanned_on_a_timer_without_a_watcher() {
        let dir = tempfile::tempdir().unwrap();
        let folders = [dir.path().to_owned()];
        let mut watches = Watches::default();
        let fresh = watches.rewatch(&mut Unmade, &folders, WatchedRoot::resolve);
        assert_eq!(fresh, folders);
        let unheard: Vec<_> = watches.unheard().map(|r| &r.path).collect();
        assert_eq!(unheard, [dir.path()]);
    }

    /// Nothing tells when a share answers again, so its watch and the timer
    /// that it is scanned on have to outlast the silence.
    #[test]
    fn a_share_that_does_not_answer_keeps_what_it_has() {
        fn silent(_: &Path) -> io::Result<WatchedRoot> {
            Err(io::ErrorKind::TimedOut.into())
        }
        fn answering(path: &Path) -> io::Result<WatchedRoot> {
            Ok(WatchedRoot {
                local: false,
                ..WatchedRoot::resolve(path)?
            })
        }
        let dir = tempfile::tempdir().unwrap();
        let folders = [dir.path().to_owned()];
        let mut system = Limited {
            room: 1,
            watched: Vec::new(),
            tries: 0,
        };

        // Silent from the start: scanned on the timer, and new once it answers.
        let mut watches = Watches::default();
        let fresh = watches.rewatch(&mut system, &folders, silent);
        assert!(fresh.is_empty() && system.watched.is_empty());
        assert_eq!(watches.unheard().count(), 1);
        let fresh = watches.rewatch(&mut system, &folders, answering);
        assert_eq!(fresh, folders);
        assert_eq!(system.watched, folders);
        assert!(watches.refused.is_empty());

        // Silent after that.
        let fresh = watches.rewatch(&mut system, &folders, silent);
        assert!(fresh.is_empty());
        assert_eq!(system.watched, folders);
        assert_eq!(watches.unheard().count(), 1);
        let fresh = watches.rewatch(&mut system, &folders, answering);
        assert!(fresh.is_empty(), "the same folder");

        // Gone, rather than silent.
        std::fs::remove_dir(dir.path()).unwrap();
        watches.rewatch(&mut system, &folders, answering);
        assert!(system.watched.is_empty());
        assert_eq!(watches.unheard().count(), 0);
        assert!(
            watches.on_a_timer(),
            "nothing would tell of it coming back to the share"
        );
        watches.rewatch(&mut system, &folders, WatchedRoot::resolve);
        assert!(!watches.on_a_timer(), "but on this machine it is awaited");
    }

    /// Nor does anything tell where the directory to follow is not watched.
    #[test]
    fn a_missing_folder_is_looked_for_on_a_timer_without_a_watcher() {
        let dir = tempfile::tempdir().unwrap();
        let folders = [dir.path().join("music")];
        let mut watches = Watches::default();
        watches.rewatch(&mut Unmade, &folders, WatchedRoot::resolve);
        assert!(watches.on_a_timer());
        std::fs::create_dir(&folders[0]).unwrap();
        assert_eq!(
            watches.rewatch(&mut Unmade, &folders, WatchedRoot::resolve),
            folders
        );
    }

    /// inotify has one watch for a directory, whatever it was asked for.
    #[test]
    fn a_directory_followed_to_a_missing_folder_can_be_a_folder_itself() {
        let dir = tempfile::tempdir().unwrap();
        let music = dir.path().canonicalize().unwrap();
        let mut system = Limited {
            room: 1,
            watched: Vec::new(),
            tries: 0,
        };
        let mut watches = Watches::default();
        watches.rewatch(&mut system, &[music.join("new")], WatchedRoot::resolve);
        assert_eq!(watches.followed[0].0, music);
        let folders = [music.join("new"), music.clone()];
        watches.rewatch(&mut system, &folders, WatchedRoot::resolve);
        assert!(watches.followed.is_empty());
        assert_eq!(system.watched, [music]);
    }

    /// ext4 gives the inode of a directory just removed to the next one made.
    #[test]
    fn a_folder_removed_and_made_again_is_watched_again() {
        let dir = tempfile::tempdir().unwrap();
        let folders = [dir.path().to_owned()];
        let mut system = Limited {
            room: 1,
            watched: Vec::new(),
            tries: 0,
        };
        let mut watches = Watches::default();
        watches.rewatch(&mut system, &folders, WatchedRoot::resolve);
        watches.removed(&mut system, &dir.path().join("Album"));
        assert_eq!(system.watched, folders);
        watches.removed(&mut system, dir.path());
        assert!(system.watched.is_empty());
        let fresh = watches.rewatch(&mut system, &folders, WatchedRoot::resolve);
        assert_eq!(fresh, folders);
        assert_eq!(system.watched, folders);
    }

    /// As when a volume is mounted over an empty mount point: the path is the
    /// same, and the watch is on what is underneath.
    #[test]
    fn a_directory_that_replaces_the_one_followed_is_followed_afresh() {
        let dir = tempfile::tempdir().unwrap();
        let mount = dir.path().canonicalize().unwrap().join("usb");
        let volume = mount.with_file_name("volume");
        std::fs::create_dir(&mount).unwrap();
        std::fs::create_dir(&volume).unwrap();
        let folders = [mount.join("music")];
        let mut watches = Watches::default();
        let mut system = Limited {
            room: 1,
            watched: Vec::new(),
            tries: 0,
        };
        watches.rewatch(&mut system, &folders, WatchedRoot::resolve);
        let before = watches.followed.clone();
        assert_eq!(before[0].0, mount);
        watches.rewatch(&mut system, &folders, WatchedRoot::resolve);
        assert_eq!(watches.followed, before, "the same directory");

        std::fs::rename(&mount, dir.path().join("underneath")).unwrap();
        std::fs::rename(&volume, &mount).unwrap();
        watches.rewatch(&mut system, &folders, WatchedRoot::resolve);
        assert_eq!(watches.followed[0].0, mount);
        assert_ne!(watches.followed, before);
    }
}
