//! How this copy of the app was installed, and staging a release for it.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

use crate::release::{self, Release, UpdateError};
use crate::{Channel, Product};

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
    /// A sandboxed app's bundle, replaced by the XPC service in it of this
    /// name (`helper`).
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Helper(&'static str),
    /// Kept by something else, which installs the new version: the reason.
    Told(String),
}

/// A release fetched, checked and waiting for the app to quit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Staged {
    pub version: String,
    /// Where it is, or `None` where the helper holds it.
    pub(crate) at: Option<PathBuf>,
}

/// Whether `release` carries the file `install` updates from. A release is
/// published before the files its macOS runners build are attached, so one
/// without them is not offered until they are.
pub fn attached(product: &Product, install: &Install, release: &Release) -> bool {
    let name = match install {
        Install::AppImage(_) => appimage(product),
        _ if cfg!(target_os = "macos") => product.dmg.replace("{version}", &release.version),
        _ => return true,
    };
    release.asset(&name).is_ok()
}

fn appimage(product: &Product) -> String {
    format!("{}-{}.AppImage", product.appimage, std::env::consts::ARCH)
}

/// One staging at a time: one dropped for another channel's may still be
/// writing the files the next would, and an older version left in their
/// place is signed as validly as the one asked for.
static STAGING: Mutex<()> = Mutex::new(());

/// The turn to stage, or why not: dropped while waiting for it.
fn turn(wanted: &AtomicBool) -> Result<MutexGuard<'static, ()>, String> {
    let turn = STAGING.lock().unwrap_or_else(|e| e.into_inner());
    if wanted.load(Ordering::Relaxed) {
        Ok(turn)
    } else {
        Err(UpdateError::Dropped.to_string())
    }
}

/// Fetches and checks the release's file for `install`, and leaves it to be
/// put in place once the app quits. `cache` is the app's cache directory;
/// clearing `wanted` stops it. The helper looks for itself at what `channel`
/// has, and takes an older release only where `back` is asked for.
#[allow(clippy::too_many_arguments)]
pub fn stage(
    product: &Product,
    install: &Install,
    release: &Release,
    channel: Channel,
    back: bool,
    cache: &Path,
    wanted: &AtomicBool,
    progress: impl FnMut(u64, Option<u64>) + Send + 'static,
) -> Result<Staged, String> {
    let at = match install {
        Install::Bundle { id, team, .. } => {
            stage_bundle(product, id, team, release, cache, wanted, progress)?
        }
        Install::AppImage(path) => stage_appimage(product, path, release, wanted, progress)?,
        #[cfg(target_os = "macos")]
        Install::Helper(service) => {
            // The service reports to one staging at a time, and its drop names
            // none.
            let _turn = turn(wanted)?;
            let version = crate::helper::client::stage(service, channel, back, wanted, progress)?;
            return Ok(Staged { version, at: None });
        }
        _ => return Err("this copy does not replace itself".into()),
    };
    #[cfg(not(target_os = "macos"))]
    let _ = (channel, back);
    Ok(Staged {
        version: release.version.clone(),
        at: Some(at),
    })
}

/// The new image beside the one it replaces, so that it is renamed over it.
fn stage_appimage(
    product: &Product,
    path: &Path,
    release: &Release,
    wanted: &AtomicBool,
    progress: impl FnMut(u64, Option<u64>),
) -> Result<PathBuf, String> {
    let _turn = turn(wanted)?;
    let asset = release
        .asset(&appimage(product))
        .map_err(|e| e.to_string())?;
    let new = path.with_extension("AppImage.new");
    release::fetch(&product.agent(), asset, &new, wanted, progress).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755)).map_err(|e| {
            let _ = std::fs::remove_file(&new);
            e.to_string()
        })?;
    }
    Ok(new)
}

/// The code requirement met by an app `team` signed as `id`.
pub(crate) fn requirement(id: &str, team: &str) -> String {
    format!(
        "anchor apple generic and identifier \"{id}\" and certificate leaf[subject.OU] = \"{team}\""
    )
}

/// The DMG fetched, its app copied out and checked: signed by `team`, with
/// this app's identifier `id`.
pub(crate) fn stage_bundle(
    product: &Product,
    id: &str,
    team: &str,
    release: &Release,
    cache: &Path,
    wanted: &AtomicBool,
    progress: impl FnMut(u64, Option<u64>),
) -> Result<PathBuf, String> {
    let _turn = turn(wanted)?;
    let dir = cache.join("update");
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
    let name = product.dmg.replace("{version}", &release.version);
    let dmg = dir.join(&name);
    let asset = release.asset(&name).map_err(|e| e.to_string())?;
    release::fetch(&product.agent(), asset, &dmg, wanted, progress).map_err(|e| e.to_string())?;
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
    let requirement = format!("={}", requirement(id, team));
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

pub(crate) fn run(program: &str, args: &[&std::ffi::OsStr]) -> Result<String, String> {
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
pub(crate) fn bundle_of(exe: &Path) -> Option<PathBuf> {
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

/// What an update replaces, if this process is an app one could: its bundle.
#[cfg(target_os = "macos")]
pub(crate) fn own() -> Option<PathBuf> {
    bundle_of(&std::env::current_exe().ok()?)
}

/// What an update replaces, if this process is an app one could: the AppImage
/// it runs from. An AppImage's runtime sets both variables for everything
/// started under it, so a copy started from another AppImage's terminal
/// inherits them: only one running from inside the image is the AppImage.
#[cfg(all(unix, not(target_os = "macos")))]
pub(crate) fn own() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    std::env::var_os("APPDIR")
        .filter(|dir| !dir.is_empty() && exe.starts_with(dir))
        .and_then(|_| std::env::var_os("APPIMAGE"))
        .map(PathBuf::from)
}

#[cfg(not(unix))]
pub(crate) fn own() -> Option<PathBuf> {
    None
}

/// How this copy of the app was installed. `helper` names the XPC service a
/// sandboxed app updates through, if it carries one.
#[cfg(target_os = "macos")]
pub fn detect(product: &Product, helper: Option<&'static str>) -> Install {
    let Some(app) = own() else {
        return Install::Source;
    };
    // A sandboxed app may neither write over its bundle nor run the tools
    // that check and swap one: the sandbox names its container in the
    // environment of every process it holds. Its helper can, or it is only
    // told.
    if std::env::var_os("APP_SANDBOX_CONTAINER_ID").is_some() {
        return match helper {
            Some(service) => crate::helper::client::detect(service),
            None => {
                let name = product.name;
                Install::Told(match product.cask {
                    Some(cask) => format!(
                        "{name} runs sandboxed, so it cannot replace itself: {} updates it, or the release's disk image.",
                        cask.upgrade
                    ),
                    None => format!(
                        "{name} runs sandboxed, so it cannot replace itself: the release's disk image updates it."
                    ),
                })
            }
        };
    }
    detect_bundle(product, app)
}

/// How the bundle at `app` was installed, asked from outside a sandbox.
#[cfg(target_os = "macos")]
pub(crate) fn detect_bundle(product: &Product, app: PathBuf) -> Install {
    let name = product.name;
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
        let cask = product.cask.filter(|cask| {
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
pub fn detect(_: &Product, _: Option<&'static str>) -> Install {
    Install::Source
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn detect(product: &Product, _: Option<&'static str>) -> Install {
    let name = product.name;
    if let Some(path) = own() {
        if path.parent().is_some_and(writable) {
            return Install::AppImage(path);
        }
        return Install::Told(format!(
            "{name} cannot write to the folder its AppImage is in, so it cannot replace itself."
        ));
    }
    let packaged = std::env::current_exe().is_ok_and(|exe| exe.starts_with("/usr"));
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
