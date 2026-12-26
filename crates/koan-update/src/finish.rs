//! Putting a staged release in place once the app has quit: a bundle is not
//! replaced under a running app, and an older version's data is not put back
//! under one either. The app's own executable does it, started again as it
//! quits in a mode of its own, which `enter` answers before the app starts
//! anything; a sandboxed app's helper does the same with its executable.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::install::{Install, Staged};

/// The executable's mode that waits for the app to exit and finishes.
const FINISH: &str = "--finish-update";
/// The mode that puts the app's data back, in the version being left.
const PUT_BACK: &str = "--put-back-data";
/// The mode that says whether this version reads the data as it is, asked of
/// the version being gone back to.
const READS: &str = "--reads-data";
const YES: &str = "yes";
const NO: &str = "no";
/// How often the app is asked after while it quits.
const WAIT: Duration = Duration::from_millis(100);

/// What an app does about its data as it moves between releases and builds
/// from main. A build from main may change the data in ways an older release
/// cannot read. Each answers why it could not, in words for the person.
#[derive(Clone, Copy)]
pub struct Data {
    /// Keeps a copy, as the app quits to move from a release to a build from
    /// main. Where it fails, nothing is installed. The app still has its
    /// data open.
    pub keep: fn() -> Result<(), String>,
    /// Whether going back is possible as far as can be told from the running
    /// app, asked before anything is downloaded.
    pub can_put_back: fn() -> Result<(), String>,
    /// Whether this version reads the data as it stands, asked of the release
    /// gone back to when it is later than the one the copy was kept from:
    /// where it does, nothing is put back and nothing is lost. Called as
    /// `put_back` is.
    pub reads: fn() -> Result<bool, String>,
    /// Puts the copy back if the data has moved on since, as the app goes
    /// back to a release. Called in a process of its own with the app gone,
    /// its logger and everything else the app starts not started. Where it
    /// fails, the build from main stays.
    pub put_back: fn() -> Result<(), String>,
}

/// Says `enter` has been called, which `Updater` needs.
#[derive(Clone, Copy)]
pub struct Entered(pub(crate) Option<Data>);

impl Entered {
    pub fn data(&self) -> Option<Data> {
        self.0
    }
}

/// Call it first in `main`: where this process was started to finish an
/// update rather than to be the app, it does that and exits. Opened while its
/// update is still being put in place, it waits and becomes the version that
/// is there afterwards.
pub fn enter(data: Option<Data>) -> Entered {
    let mut args = std::env::args_os().skip(1);
    match args.next() {
        Some(mode) if mode == FINISH => {
            let args: Vec<_> = args.collect();
            let Some(finish) = Finish::from_args(&args) else {
                eprintln!("{FINISH}: not its arguments");
                std::process::exit(2);
            };
            finish.run();
            std::process::exit(0);
        }
        Some(mode) if mode == PUT_BACK => {
            let Err(why) = data.map_or(Ok(()), |data| (data.put_back)()) else {
                std::process::exit(0);
            };
            // Read by the process finishing the update.
            println!("{why}");
            std::process::exit(1);
        }
        Some(mode) if mode == READS => {
            match data.map_or(Ok(true), |data| (data.reads)()) {
                Ok(reads) => println!("{}", if reads { YES } else { NO }),
                Err(why) => println!("{why}"),
            }
            std::process::exit(0);
        }
        _ => {
            if let Some(app) = crate::install::own()
                && finished(&app)
            {
                start_again(&app);
            }
            Entered(data)
        }
    }
}

/// Holds `app` while its update is put in place, until the file is dropped.
fn hold(app: &Path) -> Option<File> {
    let file = File::open(app).ok()?;
    file.lock().ok()?;
    Some(file)
}

/// Waits for an update of `app` being put in place, if one is. The version
/// being left must not open its data meanwhile: it would migrate what has
/// just been put back.
fn finished(app: &Path) -> bool {
    let Ok(file) = File::open(app) else {
        return false;
    };
    matches!(
        file.try_lock_shared(),
        Err(std::fs::TryLockError::WouldBlock)
    ) && file.lock_shared().is_ok()
}

/// Becomes the version now at `app`. Returns only where it cannot, and this
/// version goes on.
fn start_again(app: &Path) {
    // A sandboxed process may not become another sandboxed app.
    if cfg!(target_os = "macos") && std::env::var_os("APP_SANDBOX_CONTAINER_ID").is_some() {
        let opened = Command::new("/usr/bin/open").arg("-n").arg(app).status();
        if opened.is_ok_and(|status| status.success()) {
            std::process::exit(0);
        }
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        let exe = if app.is_dir() {
            std::env::current_exe().unwrap_or_default()
        } else {
            app.into()
        };
        let e = Command::new(exe).args(std::env::args_os().skip(1)).exec();
        eprintln!("could not start the updated version: {e}");
    }
}

/// What is left to do as the app quits.
pub struct Leave<'a> {
    pub install: &'a Install,
    /// The version to put in place, if one is.
    pub staged: Option<&'a Staged>,
    /// The version is older, and the app has data to put back for it.
    pub put_back: bool,
    /// The older version is later than the one the data was kept from, so it
    /// is asked first whether it reads the data as it is.
    pub ask: bool,
    pub relaunch: bool,
    /// The app's state directory, where a failure is left for the next
    /// launch to tell (`take_failure`).
    pub state: &'a Path,
}

/// Starts the process that finishes once this one has exited.
pub fn leave(leave: Leave) -> Result<(), String> {
    if leave.staged.is_none() && !leave.relaunch {
        return Ok(());
    }
    let (target, exe) = match leave.install {
        Install::Bundle { app, .. } => (
            app.clone(),
            std::env::current_exe().map_err(|e| e.to_string())?,
        ),
        // The image rather than the executable in it, whose mount goes when
        // this process does.
        Install::AppImage(path) => (path.clone(), path.clone()),
        #[cfg(target_os = "macos")]
        Install::Helper(service) => {
            return crate::helper::client::leave(
                service,
                leave.staged.map(|s| s.version.as_str()),
                leave.put_back,
                leave.ask,
                leave.relaunch,
            );
        }
        // Replaced by something else, which this copy could not do itself:
        // only opened again.
        #[cfg(target_os = "macos")]
        Install::Told(_) if leave.relaunch => (
            crate::install::own().ok_or("this is not an app bundle")?,
            std::env::current_exe().map_err(|e| e.to_string())?,
        ),
        _ => return Ok(()),
    };
    Finish {
        pid: std::process::id(),
        target,
        staged: leave.staged.and_then(|s| s.at.clone()),
        put_back: leave.put_back.then(|| exe.clone()),
        ask: leave.ask,
        relaunch: leave.relaunch,
        failure: failure_file(leave.state),
    }
    .start(&exe)
}

fn failure_file(state: &Path) -> PathBuf {
    state.join("update-failure")
}

/// Leaves why an update was not installed for the next launch to tell.
/// `state` is the app's state directory.
pub fn keep_failure(state: &Path, why: &str) {
    write_failure(&failure_file(state), why);
}

fn write_failure(file: &Path, why: &str) {
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(file, why) {
        log::warn!("updates: could not keep why an update failed ({why}): {e}");
    }
}

/// Why the update the last run quit for was not installed, told once.
/// `state` is the app's state directory.
pub fn take_failure(state: &Path, install: &Install) -> Option<String> {
    #[cfg(target_os = "macos")]
    if let Install::Helper(service) = install
        && let Some(why) = crate::helper::client::take_failure(service)
    {
        return Some(why);
    }
    let _ = install;
    take(&failure_file(state))
}

pub(crate) fn take(file: &Path) -> Option<String> {
    let why = std::fs::read_to_string(file).ok()?;
    let _ = std::fs::remove_file(file);
    let why = why.trim();
    (!why.is_empty()).then(|| why.to_owned())
}

/// The arguments of `FINISH`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Finish {
    /// The app, waited for.
    pub pid: u32,
    /// What is replaced and opened again: the bundle or the AppImage.
    pub target: PathBuf,
    pub staged: Option<PathBuf>,
    /// The app's executable, when its data is to be put back first.
    pub put_back: Option<PathBuf>,
    /// Only where the new version cannot read the data as it is.
    pub ask: bool,
    pub relaunch: bool,
    /// Where a failure is left.
    pub failure: PathBuf,
}

impl Finish {
    fn args(&self) -> [OsString; 7] {
        let path = |p: &Option<PathBuf>| p.clone().map_or_else(OsString::new, Into::into);
        let flag = |on| if on { "1" } else { "0" }.into();
        [
            self.pid.to_string().into(),
            self.target.clone().into(),
            path(&self.staged),
            path(&self.put_back),
            flag(self.ask),
            flag(self.relaunch),
            self.failure.clone().into(),
        ]
    }

    pub fn from_args(args: &[OsString]) -> Option<Self> {
        let [pid, target, staged, put_back, ask, relaunch, failure] = args else {
            return None;
        };
        let path = |p: &OsString| (!p.is_empty()).then(|| PathBuf::from(p));
        Some(Self {
            pid: pid.to_str()?.parse().ok()?,
            target: path(target)?,
            staged: path(staged),
            put_back: path(put_back),
            ask: ask == "1",
            relaunch: relaunch == "1",
            failure: path(failure)?,
        })
    }

    /// Starts `exe` to run this, in a session of its own so that neither the
    /// Ctrl-C that quit the app nor the end of the helper's job ends it.
    pub fn start(&self, exe: &Path) -> Result<(), String> {
        let mut command = Command::new(exe);
        command
            .arg(FINISH)
            .args(self.args())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;
            // SAFETY: `setsid` is safe between a fork and an exec.
            unsafe {
                command.pre_exec(|| {
                    libc::setsid();
                    Ok(())
                });
            }
        }
        command
            .spawn()
            .map(drop)
            .map_err(|e| format!("could not start the update: {e}"))
    }

    pub fn run(&self) {
        let held = hold(&self.target);
        while running(self.pid) {
            std::thread::sleep(WAIT);
        }
        if let Some(staged) = &self.staged
            && let Err(why) = put_in_place(&self.target, staged, self.put_back.as_deref(), self.ask)
        {
            write_failure(&self.failure, &why);
        }
        drop(held);
        if self.relaunch {
            open(&self.target);
        }
    }
}

/// Whether process `pid` is still there.
#[cfg(unix)]
fn running(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: signal 0 sends nothing.
    pid > 0 && unsafe { libc::kill(pid, 0) } == 0
}

#[cfg(not(unix))]
fn running(_: u32) -> bool {
    false
}

fn open(target: &Path) {
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = Command::new("/usr/bin/open");
        command.arg(target);
        command
    };
    #[cfg(not(target_os = "macos"))]
    let mut command = Command::new(target);
    if let Err(e) = command.spawn() {
        log::warn!("updates: could not open {}: {e}", target.display());
    }
}

/// Puts `staged` where `target` is. The new version is brought beside the
/// old first, and then the data put back, so that all that is left after
/// the data has changed is a rename.
fn put_in_place(
    target: &Path,
    staged: &Path,
    put_back: Option<&Path>,
    ask: bool,
) -> Result<(), String> {
    let name = target.file_name().ok_or("the app has no name")?;
    let mut prefix = OsString::from(".");
    prefix.push(name);
    prefix.push(".update");
    // A name of this run's own: an old version that belongs to another user
    // cannot be removed, and must not stand in the next update's way.
    let mut beside = prefix.clone();
    beside.push(format!("-{}", std::process::id()));
    let beside = target.with_file_name(beside);
    let done = (|| {
        there(target)?;
        clear(target, &prefix);
        // Another volume, or a folder that takes no renames from this one.
        if std::fs::rename(staged, &beside).is_err() {
            copy(staged, &beside)?;
        }
        if let Some(exe) = put_back
            && !(ask && reads_data(&new_exe(exe, target, &beside)?)?)
        {
            put_data_back(exe)?;
        }
        exchange(&beside, target)
    })();
    // The old version once they are exchanged, the new one if they were not.
    remove(&beside);
    remove(staged);
    done.map_err(|e| format!("The update was not installed: {e}"))
}

/// An app uninstalled while it was quitting is not installed again.
fn there(target: &Path) -> Result<(), String> {
    if target.exists() {
        Ok(())
    } else {
        Err(format!("{} is no longer there", target.display()))
    }
}

/// Removes what earlier runs left beside `target`, as far as it can be.
fn clear(target: &Path, prefix: &OsStr) {
    let entries = target.parent().and_then(|dir| std::fs::read_dir(dir).ok());
    for entry in entries.into_iter().flatten().flatten() {
        let name = entry.file_name();
        if name
            .as_encoded_bytes()
            .starts_with(prefix.as_encoded_bytes())
        {
            remove(&entry.path());
        }
    }
}

/// The executable of the version at `new`, where `exe` is that of the one at
/// `target`.
fn new_exe(exe: &Path, target: &Path, new: &Path) -> Result<PathBuf, String> {
    if !new.is_dir() {
        return Ok(new.into());
    }
    let real = |p: &Path| std::fs::canonicalize(p).map_err(|e| e.to_string());
    let (exe, target) = (real(exe)?, real(target)?);
    let inside = exe.strip_prefix(&target).map_err(|e| e.to_string())?;
    Ok(new.join(inside))
}

/// Whether the version `exe` is of reads the data as it is.
fn reads_data(exe: &Path) -> Result<bool, String> {
    let out = Command::new(exe)
        .arg(READS)
        .output()
        .map_err(|e| format!("could not ask whether it reads the data: {e}"))?;
    match String::from_utf8_lossy(&out.stdout).trim() {
        YES => Ok(true),
        NO => Ok(false),
        "" => Err(format!(
            "it did not say whether it reads the data ({})",
            out.status
        )),
        why => Err(why.into()),
    }
}

fn put_data_back(exe: &Path) -> Result<(), String> {
    let out = Command::new(exe)
        .arg(PUT_BACK)
        .output()
        .map_err(|e| format!("could not put the data back: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let why = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    Err(if why.is_empty() {
        format!("could not put the data back ({})", out.status)
    } else {
        why
    })
}

fn copy(from: &Path, to: &Path) -> Result<(), String> {
    if from.is_dir() {
        crate::install::run("/usr/bin/ditto", &[from.as_os_str(), to.as_os_str()]).map(drop)
    } else {
        std::fs::copy(from, to).map(drop).map_err(|e| e.to_string())
    }
}

fn remove(path: &Path) {
    let removed = if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else if path.exists() {
        std::fs::remove_file(path)
    } else {
        return;
    };
    if let Err(e) = removed {
        log::warn!("updates: could not remove {}: {e}", path.display());
    }
}

/// `new` in `target`'s place in one step where the volume can exchange two
/// names, so that the app is never missing: macOS takes a missing app as
/// uninstalled, and removes a system extension it brought.
fn exchange(new: &Path, target: &Path) -> Result<(), String> {
    there(target)?;
    #[cfg(target_os = "macos")]
    if swap_names(new, target) {
        return Ok(());
    }
    // A file is renamed over the old one; a directory needs it out of the way.
    if !target.is_dir() {
        return std::fs::rename(new, target).map_err(|e| e.to_string());
    }
    let mut old = new.as_os_str().to_owned();
    old.push("-old");
    let old = PathBuf::from(old);
    remove(&old);
    std::fs::rename(target, &old).map_err(|e| e.to_string())?;
    if let Err(e) = std::fs::rename(new, target) {
        if let Err(back) = std::fs::rename(&old, target) {
            return Err(format!(
                "{e}, and the old version is left at {}: {back}",
                old.display()
            ));
        }
        return Err(e.to_string());
    }
    remove(&old);
    Ok(())
}

#[cfg(target_os = "macos")]
fn swap_names(a: &Path, b: &Path) -> bool {
    let c = |p: &OsStr| std::ffi::CString::new(p.as_encoded_bytes()).ok();
    let (Some(a), Some(b)) = (c(a.as_os_str()), c(b.as_os_str())) else {
        return false;
    };
    // SAFETY: two C strings that outlive the call.
    unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) == 0 }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn script(path: &Path, body: &str) {
        // Written by a shell: a file open for writing here is inherited by
        // whatever another test forks meanwhile, and Linux will not run it
        // until that has gone (ETXTBSY).
        let wrote = Command::new("sh")
            .args([
                "-c",
                r#"printf '#!/bin/sh\n%s\n' "$1" > "$2" && chmod 755 "$2""#,
            ])
            .args(["sh", body])
            .arg(path)
            .status()
            .unwrap();
        assert!(wrote.success());
    }

    /// An old and a new version, as bundles (directories) or AppImages.
    fn versions(dir: &Path, bundle: bool) -> (PathBuf, PathBuf) {
        let (old, new) = (dir.join("App.app"), dir.join("staged"));
        for (path, text) in [(&old, "old"), (&new, "new")] {
            if bundle {
                std::fs::create_dir(path).unwrap();
                std::fs::write(path.join("version"), text).unwrap();
            } else {
                std::fs::write(path, text).unwrap();
            }
        }
        (old, new)
    }

    fn read(path: &Path, bundle: bool) -> String {
        let file = if bundle {
            path.join("version")
        } else {
            path.into()
        };
        std::fs::read_to_string(file).unwrap()
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn replaces_the_old_version_and_leaves_nothing_beside_it() {
        for bundle in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let (old, new) = versions(dir.path(), bundle);
            put_in_place(&old, &new, None, false).unwrap();
            assert_eq!(read(&old, bundle), "new");
            assert_eq!(names(dir.path()), ["App.app"]);
        }
    }

    #[test]
    fn data_that_cannot_be_put_back_leaves_the_old_version() {
        for bundle in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let (old, new) = versions(dir.path(), bundle);
            let exe = dir.path().join("exe");
            script(&exe, "echo 'the library is open'; exit 1");
            let why = put_in_place(&old, &new, Some(&exe), false).unwrap_err();
            assert_eq!(why, "The update was not installed: the library is open");
            assert_eq!(read(&old, bundle), "old");
            assert_eq!(names(dir.path()), ["App.app", "exe"]);
        }
    }

    #[test]
    fn data_is_put_back_before_the_old_version_goes() {
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = versions(dir.path(), true);
        let exe = dir.path().join("exe");
        let seen = dir.path().join("seen");
        script(
            &exe,
            &format!(
                "echo \"$1 $(cat '{}/version')\" > '{}'",
                old.display(),
                seen.display()
            ),
        );
        put_in_place(&old, &new, Some(&exe), false).unwrap();
        assert_eq!(
            std::fs::read_to_string(seen).unwrap().trim(),
            "--put-back-data old"
        );
        assert_eq!(read(&old, true), "new");
    }

    /// A later release than the copy was kept from says for itself whether it
    /// reads the data; only where it does not is the copy put back.
    #[test]
    fn data_the_new_version_reads_is_left() {
        for (answer, put_back, installed) in [
            ("echo yes", false, true),
            ("echo no", true, true),
            ("exit 101", false, false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (old, new) = versions(dir.path(), true);
            let seen = dir.path().join("seen");
            script(
                &old.join("exe"),
                &format!("echo \"$1\" >> '{}'", seen.display()),
            );
            script(&new.join("exe"), answer);
            let done = put_in_place(&old, &new, Some(&old.join("exe")), true);
            assert_eq!(done.is_ok(), installed, "{answer}: {done:?}");
            assert_eq!(seen.exists(), put_back, "{answer}");
            assert_eq!(read(&old, true), if installed { "new" } else { "old" });
        }
    }

    #[test]
    fn an_app_uninstalled_meanwhile_stays_so() {
        for bundle in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let (old, new) = versions(dir.path(), bundle);
            let seen = dir.path().join("seen");
            let exe = dir.path().join("exe");
            script(&exe, &format!("touch '{}'", seen.display()));
            remove(&old);
            put_in_place(&old, &new, Some(&exe), false).unwrap_err();
            assert_eq!(names(dir.path()), ["exe"], "nothing put back or left");
        }
    }

    /// One that cannot be removed, as another user's old version is, does not
    /// stop the next update.
    #[test]
    fn a_leftover_does_not_block_the_next() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = versions(dir.path(), true);
        let stuck = dir.path().join(".App.app.update-1");
        std::fs::create_dir(&stuck).unwrap();
        std::fs::write(stuck.join("version"), "older").unwrap();
        let mode = |m| std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(m));
        mode(0o555).unwrap();
        put_in_place(&old, &new, None, false).unwrap();
        assert_eq!(read(&old, true), "new");
        mode(0o755).unwrap();
        clear(&old, OsStr::new(".App.app.update"));
        assert_eq!(names(dir.path()), ["App.app"]);
    }

    #[test]
    fn an_app_opened_meanwhile_waits() {
        for bundle in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let (old, _) = versions(dir.path(), bundle);
            assert!(!finished(&old), "nothing to wait for");
            let held = hold(&old).unwrap();
            let opened = old.clone();
            let waiting = std::thread::spawn(move || finished(&opened));
            std::thread::sleep(Duration::from_millis(100));
            assert!(!waiting.is_finished());
            drop(held);
            assert!(waiting.join().unwrap());
        }
    }

    #[test]
    fn a_failure_is_told_once() {
        let dir = tempfile::tempdir().unwrap();
        let (old, _) = versions(dir.path(), true);
        let failure = failure_file(&dir.path().join("state"));
        Finish {
            pid: 0,
            target: old,
            staged: Some(dir.path().join("gone")),
            put_back: None,
            ask: false,
            relaunch: false,
            failure,
        }
        .run();
        let told = || take_failure(&dir.path().join("state"), &Install::Source);
        assert!(told().unwrap().starts_with("The update was not installed"));
        assert_eq!(told(), None);
    }

    #[test]
    fn the_arguments_carry_everything() {
        let finish = Finish {
            pid: 12,
            target: "/Applications/kōan.app".into(),
            staged: None,
            put_back: Some("/x y".into()),
            ask: true,
            relaunch: true,
            failure: "/state/update-failure".into(),
        };
        assert_eq!(Finish::from_args(&finish.args()), Some(finish));
        assert_eq!(Finish::from_args(&["1".into()]), None);
    }
}
