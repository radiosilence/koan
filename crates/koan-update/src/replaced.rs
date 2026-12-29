//! Noticing that the running app's bundle has been replaced on disk by
//! something other than this updater, which waits for the app to quit: a
//! package manager, or a new copy dragged over the old. macOS then stops
//! letting the running process onto the local network until it is restarted.

use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long the bundle must go unchanged before it is looked at whole.
const QUIET: Duration = Duration::from_secs(2);
/// How many times in a row a bundle found incomplete is looked at again
/// without anything having been seen to change: what is watched is the way to
/// the executable, not every file being copied.
const LOOKS: u32 = 60;

/// Which file is at a path, and when it was written.
type Identity = (u64, u64, i64, i64);

/// Waits for the bundle this process runs from to be replaced by another,
/// whole, asleep in the kernel until something changes there. An error if it
/// cannot be watched.
pub fn replaced() -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let app = crate::install::bundle_of(&exe)
        .ok_or_else(|| io::Error::other("not run from an app bundle"))?;
    wait(&app, &exe, identity(&exe), QUIET, whole)
}

fn identity(path: &Path) -> Option<Identity> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.dev(), meta.ino(), meta.mtime(), meta.mtime_nsec()))
}

/// Whether every file `app` was signed with is there. Taken to be where that
/// cannot be asked.
fn whole(app: &Path) -> bool {
    std::process::Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(app)
        .output()
        .map_or(true, |out| out.status.success())
}

/// Waits until there is a bundle at `app`, `whole`, with an executable at
/// `exe` other than `was`. One missing is not a replacement yet: the old
/// bundle goes before the new one arrives.
fn wait(
    app: &Path,
    exe: &Path,
    was: Option<Identity>,
    quiet: Duration,
    whole: impl Fn(&Path) -> bool,
) -> io::Result<()> {
    let mut looks = 0;
    loop {
        // Watched afresh each time, since what was there may have gone, and
        // before looking, so that nothing changes unseen in between.
        let paths = there(app, exe);
        let watch = Watch::new(paths.iter().map(|(path, _)| path.as_path()));
        if there(app, exe) != paths {
            continue;
        }
        // An error only now: with what was there gone, none of it opens.
        let watch = watch?;
        let now = identity(exe);
        let other = now.is_some() && now != was;
        if watch.changed((other && looks < LOOKS).then_some(quiet))? {
            looks = 0;
        } else if whole(app) {
            return Ok(());
        } else {
            looks += 1;
        }
    }
}

/// What is on the way from the folder `app` is in down to `exe`, which
/// catches a bundle copied in piece by piece, and which file each is. With
/// that folder gone too, the nearest one above it that is there.
fn there(app: &Path, exe: &Path) -> Vec<(PathBuf, u64)> {
    let inode = |path: &Path| {
        let meta = std::fs::metadata(path).ok()?;
        Some((path.to_owned(), meta.ino()))
    };
    exe.ancestors()
        .take_while(|path| path.starts_with(app))
        .filter_map(inode)
        .chain(app.ancestors().skip(1).find_map(inode))
        .collect()
}

/// Files and folders watched for being written to, renamed or removed, from
/// when it is made.
struct Watch {
    kq: OwnedFd,
    _files: Vec<File>,
}

impl Watch {
    fn new<'a>(paths: impl Iterator<Item = &'a Path>) -> io::Result<Self> {
        let files: Vec<File> = paths
            .filter_map(|path| {
                File::options()
                    .read(true)
                    .custom_flags(libc::O_EVTONLY)
                    .open(path)
                    .ok()
            })
            .collect();
        if files.is_empty() {
            return Err(io::Error::other("nothing there to watch"));
        }
        // SAFETY: kqueue takes no arguments.
        let kq = unsafe { libc::kqueue() };
        if kq < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a descriptor just opened, owned by nothing else.
        let kq = unsafe { OwnedFd::from_raw_fd(kq) };
        for file in &files {
            let add = libc::kevent {
                ident: file.as_raw_fd() as libc::uintptr_t,
                filter: libc::EVFILT_VNODE,
                flags: libc::EV_ADD | libc::EV_CLEAR,
                fflags: libc::NOTE_WRITE | libc::NOTE_DELETE | libc::NOTE_RENAME,
                data: 0,
                udata: std::ptr::null_mut(),
            };
            // SAFETY: one live change and no event buffer.
            let added = unsafe {
                libc::kevent(
                    kq.as_raw_fd(),
                    &add,
                    1,
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null(),
                )
            };
            if added < 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(Self { kq, _files: files })
    }

    /// Waits for a change, for as long as it takes or at most `limit`.
    /// Whether there was one.
    fn changed(&self, limit: Option<Duration>) -> io::Result<bool> {
        let limit = limit.map(|limit| libc::timespec {
            tv_sec: limit.as_secs() as libc::time_t,
            tv_nsec: libc::c_long::from(limit.subsec_nanos() as i32),
        });
        let limit = limit.as_ref().map_or(std::ptr::null(), std::ptr::from_ref);
        loop {
            // SAFETY: a zeroed kevent is a valid value of the C struct.
            let mut out: libc::kevent = unsafe { std::mem::zeroed() };
            // SAFETY: no changes, one live event slot, and a limit that is
            // null or outlives the call.
            let n = unsafe {
                libc::kevent(self.kq.as_raw_fd(), std::ptr::null(), 0, &mut out, 1, limit)
            };
            if n >= 0 {
                return Ok(n > 0);
            }
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn bundle(app: &Path) {
        let macos = app.join("Contents/MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        std::fs::write(macos.join("app"), "app").unwrap();
        std::fs::write(app.join("Contents/last"), "").unwrap();
    }

    fn watching(app: &Path) -> mpsc::Receiver<()> {
        let app = app.to_owned();
        let exe = app.join("Contents/MacOS/app");
        let was = identity(&exe);
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            wait(&app, &exe, was, SETTLED, |app| {
                app.join("Contents/last").exists()
            })
            .unwrap();
            let _ = tx.send(());
        });
        rx
    }

    const SETTLED: Duration = Duration::from_millis(50);
    const SOON: Duration = Duration::from_secs(5);
    const A_WHILE: Duration = Duration::from_millis(300);

    /// As mise does it: the old bundle renamed away, the new one renamed in.
    #[test]
    fn a_bundle_swapped_for_another_is_noticed_once_the_new_one_is_there() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("App.app");
        bundle(&app);
        let new = dir.path().join("staging/App.app");
        bundle(&new);
        let rx = watching(&app);

        std::fs::write(dir.path().join("Other"), "").unwrap();
        std::fs::rename(&app, dir.path().join("App.old")).unwrap();
        assert!(rx.recv_timeout(A_WHILE).is_err(), "nothing in its place");
        std::fs::rename(&new, &app).unwrap();
        rx.recv_timeout(SOON).unwrap();
    }

    /// As a copy between volumes does it.
    #[test]
    fn a_bundle_removed_and_copied_in_piece_by_piece_is_noticed() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("App.app");
        bundle(&app);
        let rx = watching(&app);

        std::fs::remove_dir_all(&app).unwrap();
        for part in ["", "Contents", "Contents/MacOS"] {
            std::fs::create_dir(app.join(part)).unwrap();
            assert!(rx.recv_timeout(A_WHILE).is_err(), "no executable yet");
        }
        std::fs::write(app.join("Contents/MacOS/app"), "new").unwrap();
        assert!(rx.recv_timeout(A_WHILE).is_err(), "more to come");
        std::fs::write(app.join("Contents/last"), "").unwrap();
        rx.recv_timeout(SOON).unwrap();
    }

    #[test]
    fn a_bundle_whose_folder_is_removed_and_made_again_is_noticed() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("tools/app/App.app");
        bundle(&app);
        let rx = watching(&app);

        std::fs::remove_dir_all(dir.path().join("tools")).unwrap();
        assert!(rx.recv_timeout(A_WHILE).is_err(), "nothing in its place");
        bundle(&app);
        rx.recv_timeout(SOON).unwrap();
    }
}
