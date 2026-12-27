//! koan-kit's updater without its interface: an app's releases on GitHub,
//! how a copy of it was installed, staging a release and putting it in place
//! once the app has quit. Apart from koan-kit so that the helper a sandboxed
//! app updates through (`helper`) links none of GPUI.

mod finish;
#[cfg(target_os = "macos")]
pub mod helper;
mod install;
mod release;
#[cfg(target_os = "macos")]
mod replaced;

pub use finish::{Data, Entered, Leave, enter, keep_failure, leave, take_failure};
pub use install::{Install, Staged, attached, detect, stage};
pub use release::{Asset, Choice, Release, UpdateError, is_main, is_newer, look};
#[cfg(target_os = "macos")]
pub use replaced::replaced;

/// What the app is and the files its releases carry, shared by the app and
/// its helper.
#[derive(Clone, Copy, Debug)]
pub struct Product {
    /// The app's name as people read it: "kōan".
    pub name: &'static str,
    /// The GitHub repository releasing it: `owner/name`.
    pub repo: &'static str,
    /// This build's version, a prerelease for a build from main
    /// (`0.78.1-main.412`).
    pub version: &'static str,
    /// The Mac app's disk image among a release's files: `Koan.dmg`, or
    /// with `{version}` for a name that carries it (`sbr-{version}.dmg`).
    pub dmg: &'static str,
    /// The AppImage's name before its architecture: `koan-gui` for
    /// `koan-gui-x86_64.AppImage`.
    pub appimage: &'static str,
    /// The Homebrew cask that installs the Mac app.
    pub cask: Option<Cask>,
}

#[derive(Clone, Copy, Debug)]
pub struct Cask {
    /// Its token in the Caskroom: `koan-app`.
    pub token: &'static str,
    /// The command that upgrades it: `brew upgrade --cask radiosilence/tap/koan-app`.
    pub upgrade: &'static str,
}

impl Product {
    /// What the app calls itself to GitHub: its name and version.
    fn agent(&self) -> String {
        format!(
            "{}/{}",
            self.repo.rsplit('/').next().unwrap_or(self.repo),
            self.version
        )
    }
}

/// The releases an install follows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Channel {
    #[default]
    Stable,
    Main,
}
