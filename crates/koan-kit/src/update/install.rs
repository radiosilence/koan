//! How this copy of the app was installed, and putting a fetched release in
//! its place.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::app::App;

use super::release::{self, Release};
use super::{Updater, Updates};

/// How this copy can be updated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Install {
    /// Not worked out yet.
    Unknown,
    /// Run from source, or signed by no one: no checks.
    Source,
    /// The app bundle at this path, with this signing identifier and team,
    /// which the app can write over.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Bundle {
        app: PathBuf,
        id: String,
        team: String,
    },
    /// The AppImage at this path.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    AppImage(PathBuf),
    /// Kept by something else, which installs the new version: the reason.
    Told(String),
}

/// Hands a staged bundle, or a relaunch, to a script that waits for this
/// process to exit: a bundle is not replaced under a running app, and a
/// second copy started while this one runs would only hand it its files.
pub(super) fn apply_on_quit(cx: &mut App) {
    #[cfg(unix)]
    swap_on_quit(cx);
    #[cfg(not(unix))]
    let _ = cx;
}

#[cfg(unix)]
fn swap_on_quit(cx: &mut App) {
    let Some(updates) = cx.try_global::<Updates>() else {
        return;
    };
    let relaunch = if updates.relaunch { "1" } else { "0" };
    let pid = std::process::id().to_string();
    let args: Vec<String> = match (&updates.install, &updates.staged) {
        (Install::Bundle { app, .. }, Some(staged)) => vec![
            SWAP.into(),
            pid,
            app.display().to_string(),
            staged.display().to_string(),
            relaunch.into(),
        ],
        (Install::AppImage(path), _) if updates.relaunch => {
            vec![RELAUNCH.into(), pid, path.display().to_string()]
        }
        _ => return,
    };
    use std::os::unix::process::CommandExt as _;
    let spawned = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(&args[0])
        .arg("update")
        .args(&args[1..])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        // Out of the terminal's process group, so the Ctrl-C that quit the
        // app does not stop the swap.
        .process_group(0)
        .spawn();
    if let Err(e) = spawned {
        log::warn!("updates: could not start the swap: {e}");
    }
}

/// Moves the running bundle aside, copies the staged one into its place and
/// removes the old, or puts the old back if the copy failed.
const SWAP: &str = r#"
pid=$1 app=$2 new=$3 relaunch=$4
while kill -0 "$pid" 2>/dev/null; do sleep 0.2; done
old="$app.old-$$"
if mv "$app" "$old"; then
    if ditto "$new" "$app"; then
        rm -rf "$old" "$new"
    else
        rm -rf "$app"
        mv "$old" "$app"
    fi
fi
[ "$relaunch" = 1 ] && open "$app"
"#;

const RELAUNCH: &str = r#"
pid=$1 path=$2
while kill -0 "$pid" 2>/dev/null; do sleep 0.2; done
exec "$path"
"#;

/// Whether `release` carries the file `install` updates from. A release is
/// published before the files its macOS runners build are attached, so one
/// without them is not offered until they are.
pub(super) fn attached(app: &Updater, install: &Install, release: &Release) -> bool {
    let name = match install {
        Install::AppImage(_) => format!("{}-{}.AppImage", app.appimage, std::env::consts::ARCH),
        _ if cfg!(target_os = "macos") => app.dmg.replace("{version}", &release.version),
        _ => return true,
    };
    release.asset(&name).is_ok()
}

/// Fetches and checks the release's file for `install`. The AppImage is put
/// in place at once, unless `wanted` was cleared meanwhile; a bundle is
/// staged and its path returned.
pub(super) fn stage(
    app: &Updater,
    install: &Install,
    release: &Release,
    wanted: &AtomicBool,
    progress: impl FnMut(u64, Option<u64>),
) -> Result<Option<PathBuf>, String> {
    match install {
        Install::Bundle { id, team, .. } => {
            stage_bundle(app, id, team, release, progress).map(Some)
        }
        Install::AppImage(path) => {
            let asset = release
                .asset(&format!(
                    "{}-{}.AppImage",
                    app.appimage,
                    std::env::consts::ARCH
                ))
                .map_err(|e| e.to_string())?;
            let new = path.with_extension("AppImage.new");
            release::fetch(&super::agent(app), asset, &new, progress).map_err(|e| e.to_string())?;
            if !wanted.load(Ordering::Relaxed) {
                let _ = std::fs::remove_file(&new);
                return Ok(None);
            }
            #[cfg(unix)]
            let executable = {
                use std::os::unix::fs::PermissionsExt as _;
                std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755))
            };
            #[cfg(not(unix))]
            let executable = Ok(());
            executable
                .and_then(|()| std::fs::rename(&new, path))
                .map_err(|e| {
                    let _ = std::fs::remove_file(&new);
                    e.to_string()
                })?;
            Ok(None)
        }
        _ => Ok(None),
    }
}

/// The DMG fetched, its app copied out and checked: signed by `team`, with
/// this app's identifier `id`.
fn stage_bundle(
    app: &Updater,
    id: &str,
    team: &str,
    release: &Release,
    progress: impl FnMut(u64, Option<u64>),
) -> Result<PathBuf, String> {
    let dir = app.cache.join("update");
    let mount = dir.join("mount");
    // An image left attached by a run that was killed while staging.
    if mount.exists() {
        let _ = run(
            "hdiutil",
            &["detach".as_ref(), "-force".as_ref(), mount.as_os_str()],
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let name = app.dmg.replace("{version}", &release.version);
    let dmg = dir.join(&name);
    let asset = release.asset(&name).map_err(|e| e.to_string())?;
    release::fetch(&super::agent(app), asset, &dmg, progress).map_err(|e| e.to_string())?;
    run(
        "hdiutil",
        &[
            "attach".as_ref(),
            "-nobrowse".as_ref(),
            "-readonly".as_ref(),
            "-noautoopen".as_ref(),
            "-mountpoint".as_ref(),
            mount.as_os_str(),
            dmg.as_os_str(),
        ],
    )?;
    let copied = (|| {
        let bundle = std::fs::read_dir(&mount)
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|e| e == "app"))
            .ok_or("the disk image holds no app")?;
        let staged = dir.join(bundle.file_name().ok_or("the app has no name")?);
        run("ditto", &[bundle.as_os_str(), staged.as_os_str()])?;
        Ok::<_, String>(staged)
    })();
    let _ = run(
        "hdiutil",
        &["detach".as_ref(), "-force".as_ref(), mount.as_os_str()],
    );
    let _ = std::fs::remove_file(&dmg);
    let staged = copied?;
    let requirement = format!(
        "=anchor apple generic and identifier \"{id}\" and certificate leaf[subject.OU] = \"{team}\""
    );
    run(
        "codesign",
        &[
            "--verify".as_ref(),
            "--deep".as_ref(),
            "--strict".as_ref(),
            "-R".as_ref(),
            requirement.as_ref(),
            staged.as_os_str(),
        ],
    )
    .map_err(|e| {
        let _ = std::fs::remove_dir_all(&staged);
        format!("the new version's signature does not match this one's: {e}")
    })?;
    Ok(staged)
}

fn run(program: &str, args: &[&std::ffi::OsStr]) -> Result<String, String> {
    let out = std::process::Command::new(program)
        .args(args)
        .output()
        .map_err(|e| format!("{program}: {e}"))?;
    let text = |b: &[u8]| String::from_utf8_lossy(b).trim().to_owned();
    if out.status.success() {
        Ok(text(&out.stdout))
    } else {
        Err(format!("{program}: {}", text(&out.stderr)))
    }
}

/// The `.app` an executable inside `Contents/MacOS` belongs to.
#[cfg(any(target_os = "macos", test))]
fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let app = exe.parent()?.parent()?.parent()?;
    app.extension()
        .is_some_and(|e| e == "app")
        .then(|| app.to_path_buf())
}

/// A bundle's signing identifier and team, when it has a team: a build signed
/// ad hoc or with the self-signed development certificate has none.
#[cfg(target_os = "macos")]
fn signature(app: &Path) -> Option<(String, String)> {
    let out = std::process::Command::new("codesign")
        .args(["-dv", "--verbose=2"])
        .arg(app)
        .output()
        .ok()?;
    // codesign describes a signature on stderr.
    let text = String::from_utf8_lossy(&out.stderr);
    let field = |name: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix('='))
            .map(str::to_owned)
    };
    let team = field("TeamIdentifier").filter(|t| t != "not set")?;
    Some((field("Identifier")?, team))
}

/// Whether a file can be made in `dir`: an app that can replace itself.
fn writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".update-{}", std::process::id()));
    let made = std::fs::File::create(&probe).is_ok();
    let _ = std::fs::remove_file(&probe);
    made
}

/// Whether Gatekeeper translocated this bundle: a quarantined app opened
/// where it was unpacked runs from a read-only copy at a random path until
/// the person moves it in Finder. Asked of Security alone, so nothing outside
/// the bundle is touched: the folder it came from is usually Downloads or the
/// Desktop, which the system would ask the person to let the app into.
#[cfg(target_os = "macos")]
fn translocated(app: &Path) -> bool {
    use objc2_foundation::{NSString, NSURL};
    use std::ffi::c_void;
    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        fn SecTranslocateIsTranslocatedURL(
            path: &NSURL,
            translocated: *mut u8,
            error: *mut *mut c_void,
        ) -> u8;
    }
    let Some(path) = app.to_str() else {
        return false;
    };
    objc2::rc::autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(path));
        let mut translocated = 0u8;
        // SAFETY: a valid URL, an out-pointer to a Boolean, no error wanted.
        let asked = unsafe {
            SecTranslocateIsTranslocatedURL(&url, &mut translocated, std::ptr::null_mut())
        };
        if asked == 0 {
            log::warn!("updates: could not ask whether {path} is translocated");
        }
        translocated != 0
    })
}

#[cfg(target_os = "macos")]
pub(super) fn detect(updater: &Updater) -> Install {
    let name = updater.name;
    let Some(app) = std::env::current_exe().ok().and_then(|e| bundle_of(&e)) else {
        return Install::Source;
    };
    // A sandboxed app may neither write over its bundle nor run the tools
    // that check and swap one, so it is only told: the sandbox names its
    // container in the environment of every process it holds.
    if std::env::var_os("APP_SANDBOX_CONTAINER_ID").is_some() {
        return Install::Told(match updater.casks.first() {
            Some(cask) => format!(
                "{name} runs sandboxed, so it cannot replace itself: {} updates it, or the release's disk image.",
                cask.upgrade
            ),
            None => format!(
                "{name} runs sandboxed, so it cannot replace itself: the release's disk image updates it."
            ),
        });
    }
    let Some((id, team)) = signature(&app) else {
        return Install::Source;
    };
    let moved = || {
        Install::Told(format!(
            "Move {name} to Applications to keep it up to date: where it runs now, macOS keeps it read-only."
        ))
    };
    if translocated(&app) {
        return moved();
    }
    if !app.parent().is_some_and(writable) {
        // A disk image, mounted read-only, rather than a folder of an
        // administrator's.
        if app.starts_with("/Volumes") {
            return moved();
        }
        // The cask's copy, in a /Applications this user cannot write to. The
        // cask declares `auto_updates`, so a plain `brew upgrade` skips it.
        let cask = updater.casks.iter().find(|cask| {
            ["/opt/homebrew", "/usr/local"]
                .iter()
                .any(|prefix| Path::new(prefix).join("Caskroom").join(cask.token).exists())
        });
        if let Some(cask) = cask
            && app.starts_with("/Applications")
        {
            return Install::Told(format!(
                "{name} cannot write to Applications, so it cannot replace itself: {} updates it.",
                cask.upgrade
            ));
        }
        return Install::Told(format!(
            "{name} cannot write to the folder it is in, so it cannot replace itself."
        ));
    }
    Install::Bundle { app, id, team }
}

/// Elsewhere (Windows, so far) nothing replaces itself yet.
#[cfg(not(unix))]
pub(super) fn detect(_: &Updater) -> Install {
    Install::Source
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(super) fn detect(updater: &Updater) -> Install {
    let name = updater.name;
    // An AppImage's runtime sets both for everything started under it, so a
    // copy started from another AppImage's terminal inherits them: only one
    // running from inside the image is the AppImage.
    let exe = std::env::current_exe().ok();
    let inside = std::env::var_os("APPDIR")
        .filter(|dir| !dir.is_empty())
        .is_some_and(|dir| exe.as_ref().is_some_and(|exe| exe.starts_with(&dir)));
    if let Some(path) = std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .filter(|_| inside)
    {
        if path.parent().is_some_and(writable) {
            return Install::AppImage(path);
        }
        return Install::Told(format!(
            "{name} cannot write to the folder its AppImage is in, so it cannot replace itself."
        ));
    }
    let packaged = exe.is_some_and(|exe| exe.starts_with("/usr"));
    if packaged {
        return Install::Told(
            "The package manager installs new versions: download the release's .deb.".into(),
        );
    }
    Install::Source
}

#[cfg(test)]
mod tests {
    use super::bundle_of;
    use std::path::Path;

    #[test]
    fn finds_the_bundle_an_executable_is_in() {
        assert_eq!(
            bundle_of(Path::new("/Applications/App.app/Contents/MacOS/app")).as_deref(),
            Some(Path::new("/Applications/App.app"))
        );
        assert_eq!(
            bundle_of(Path::new("/Users/me/app/target/release/app")),
            None
        );
    }
}
