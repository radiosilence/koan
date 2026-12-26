//! Noticing that the running app's bundle has been replaced on disk by
//! something other than this updater, which waits for the app to quit: a
//! package manager, or a new copy dragged over the old. macOS then stops
//! letting the running process onto the local network until it is restarted.

use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

/// Which file is at a path, and when it was written.
type Identity = (u64, u64, i64, i64);

/// Waits for the bundle this process runs from to be replaced, asleep in the
/// kernel until something changes there. An error if it cannot be watched.
pub fn replaced() -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let app = crate::install::bundle_of(&exe)
        .ok_or_else(|| io::Error::other("not run from an app bundle"))?;
    wait(&app, &exe, identity(&exe))
}

fn identity(path: &Path) -> Option<Identity> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.dev(), meta.ino(), meta.mtime(), meta.mtime_nsec()))
}

/// Waits until there is an executable at `exe` other than `was`. One missing
/// is not a replacement yet: the old bundle goes before the new one arrives.
fn wait(app: &Path, exe: &Path, was: Option<Identity>) -> io::Result<()> {
    loop {
        // Opened afresh each time, since what was there may have gone, and
        // before looking, so that nothing changes unseen in between. The
        // folders on the way down catch a bundle copied in piece by piece.
        let watched: Vec<File> = exe
            .ancestors()
            .take_while(|p| p.starts_with(app))
            .chain(app.parent())
            .filter_map(|p| {
                File::options()
                    .read(true)
                    .custom_flags(libc::O_EVTONLY)
                    .open(p)
                    .ok()
            })
            .collect();
        let now = identity(exe);
        if now.is_some() && now != was {
            return Ok(());
        }
        changed(&watched)?;
    }
}

/// Waits for one of `watched` to be written to, renamed or removed.
fn changed(watched: &[File]) -> io::Result<()> {
    if watched.is_empty() {
        return Err(io::Error::other("nothing there to watch"));
    }
    // SAFETY: kqueue takes no arguments.
    let kq = unsafe { libc::kqueue() };
    if kq < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a descriptor just opened, owned by nothing else.
    let kq = unsafe { OwnedFd::from_raw_fd(kq) };
    let adds: Vec<libc::kevent> = watched
        .iter()
        .map(|file| libc::kevent {
            ident: file.as_raw_fd() as libc::uintptr_t,
            filter: libc::EVFILT_VNODE,
            flags: libc::EV_ADD | libc::EV_CLEAR,
            fflags: libc::NOTE_WRITE | libc::NOTE_DELETE | libc::NOTE_RENAME,
            data: 0,
            udata: std::ptr::null_mut(),
        })
        .collect();
    loop {
        // SAFETY: a zeroed kevent is a valid value of the C struct.
        let mut out: libc::kevent = unsafe { std::mem::zeroed() };
        // SAFETY: `adds` outlives the call, one live event slot, no timeout.
        // Adding what an interrupted call already added changes nothing.
        let n = unsafe {
            libc::kevent(
                kq.as_raw_fd(),
                adds.as_ptr(),
                adds.len() as libc::c_int,
                &mut out,
                1,
                std::ptr::null(),
            )
        };
        if n > 0 && out.flags & libc::EV_ERROR != 0 {
            return Err(io::Error::from_raw_os_error(out.data as i32));
        }
        if n > 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        if n < 0 && e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    fn bundle(app: &Path) {
        let macos = app.join("Contents/MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        std::fs::write(macos.join("app"), "app").unwrap();
    }

    fn watching(app: &Path) -> mpsc::Receiver<()> {
        let app = app.to_owned();
        let exe = app.join("Contents/MacOS/app");
        let was = identity(&exe);
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            wait(&app, &exe, was).unwrap();
            let _ = tx.send(());
        });
        rx
    }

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
        rx.recv_timeout(SOON).unwrap();
    }
}
