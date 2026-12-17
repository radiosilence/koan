//! An app's releases on GitHub: the newest on the channel followed, whether
//! it is newer than this build, and fetching one of its files with its
//! digest checked.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::{Channel, Product};

/// The rolling prerelease of builds from main, its tag moved and its files
/// replaced by each one. Its title is the build's version.
pub const MAIN_TAG: &str = "main-build";

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("could not reach GitHub: {0}")]
    Http(#[from] reqwest::Error),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("the release has no {0}")]
    MissingAsset(String),
    #[error("the download does not match its published digest")]
    Digest,
    #[error("the download was dropped")]
    Dropped,
}

/// A published release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// `0.71.0`, without the tag's `v`.
    pub version: String,
    /// The release's page, for installs that cannot update themselves.
    pub page: String,
    pub assets: Vec<Asset>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Asset {
    pub name: String,
    #[serde(rename = "browser_download_url")]
    pub url: String,
    /// `sha256:<hex>`, as GitHub computes it on upload.
    #[serde(default)]
    pub digest: Option<String>,
}

#[derive(Deserialize)]
struct Published {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    html_url: String,
    assets: Vec<Asset>,
}

impl Release {
    pub fn asset(&self, name: &str) -> Result<&Asset, UpdateError> {
        self.assets
            .iter()
            .find(|a| a.name == name)
            .ok_or_else(|| UpdateError::MissingAsset(name.into()))
    }
}

/// What the channel followed has for a build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    /// Nothing newer.
    Current,
    /// A newer version, to install.
    Newer(Release),
    /// The build is from main and ahead of this, the latest release, whose
    /// channel is followed: going back to it is for the person to ask.
    Back(Release),
}

/// Whether `version` is a build from main rather than a release.
pub fn is_main(version: &str) -> bool {
    version.contains("-main.")
}

/// What `channel` has for this build of `product`, asked of GitHub.
pub fn look(product: &Product, channel: Channel) -> Result<Choice, UpdateError> {
    let api = format!("https://api.github.com/repos/{}/releases", product.repo);
    let agent = product.agent();
    let stable = published(&format!("{api}/latest"), &agent)?;
    let main = match channel {
        Channel::Stable => None,
        Channel::Main => published(&format!("{api}/tags/{MAIN_TAG}"), &agent)?,
    };
    Ok(choose(product.version, channel, stable, main))
}

/// The newest of the releases on `channel`, when it is newer than `current`.
/// Main follows the stable releases too, so a release made since the last
/// build from main is taken. Nothing older is ever an update: a build from
/// main that has left main is offered the latest release apart, as `Back`.
fn choose(
    current: &str,
    channel: Channel,
    stable: Option<Release>,
    main: Option<Release>,
) -> Choice {
    let newest = match channel {
        Channel::Stable => stable.clone(),
        Channel::Main => match (stable.clone(), main) {
            (Some(stable), Some(main)) if is_newer(&stable.version, &main.version) => Some(stable),
            (stable, main) => main.or(stable),
        },
    };
    match (newest, stable) {
        (Some(newest), _) if is_newer(&newest.version, current) => Choice::Newer(newest),
        (_, Some(stable))
            if channel == Channel::Stable
                && is_main(current)
                && is_newer(current, &stable.version) =>
        {
            Choice::Back(stable)
        }
        _ => Choice::Current,
    }
}

/// The release at `url`, or nothing where there is none.
fn published(url: &str, agent: &str) -> Result<Option<Release>, UpdateError> {
    let response = client(agent)?
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .send()?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let release: Published = response.error_for_status()?.json()?;
    // A stable release is named by its tag; the rolling one, by its title.
    let version = if release.tag_name.starts_with('v') {
        release.tag_name.trim_start_matches('v').to_owned()
    } else {
        release.name.unwrap_or_default()
    };
    Ok(Some(Release {
        version,
        page: release.html_url,
        assets: release.assets,
    }))
}

/// Whether `candidate` is a later version than `current`, by semver's
/// precedence: `0.78.0 < 0.78.1-main.411 < 0.78.1-main.412 < 0.78.1`. A
/// version that does not parse is never newer.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse(candidate), parse(current)) {
        (Some(c), Some(now)) => c > now,
        _ => false,
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Version {
    core: (u64, u64, u64),
    /// A release sorts after any prerelease of it.
    release: bool,
    pre: Vec<Ident>,
}

/// A prerelease identifier: numbers sort before words, and by value.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Ident {
    Number(u64),
    Word(String),
}

fn parse(version: &str) -> Option<Version> {
    let version = version.split('+').next()?;
    let (core, pre) = match version.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (version, None),
    };
    let mut parts = core.split('.').map(|p| p.parse().ok());
    let core = (parts.next()??, parts.next()??, parts.next()??);
    if parts.next().is_some() {
        return None;
    }
    let release = pre.is_none();
    let pre = pre
        .map(|pre| {
            pre.split('.')
                .map(|id| {
                    id.parse()
                        .map_or_else(|_| Ident::Word(id.to_owned()), Ident::Number)
                })
                .collect()
        })
        .unwrap_or_default();
    Some(Version { core, release, pre })
}

/// Downloads `asset` to `dest`, through `dest` with `.part` appended, and
/// renames it into place only once its digest matches the one GitHub
/// published. An asset published without one is refused. `progress` hears
/// the bytes written after each read, and the whole where the server says.
/// Stops once `wanted` is cleared.
pub fn fetch(
    agent: &str,
    asset: &Asset,
    dest: &Path,
    wanted: &AtomicBool,
    progress: impl FnMut(u64, Option<u64>),
) -> Result<(), UpdateError> {
    let expected = asset
        .digest
        .as_deref()
        .and_then(|d| d.strip_prefix("sha256:"))
        .ok_or(UpdateError::Digest)?
        .to_ascii_lowercase();
    let part = dest.with_extension(
        dest.extension()
            .map_or("part".into(), |e| format!("{}.part", e.to_string_lossy())),
    );
    let written = download(agent, &asset.url, &part, wanted, progress).and_then(|got| {
        if got != expected {
            return Err(UpdateError::Digest);
        }
        Ok(std::fs::rename(&part, dest)?)
    });
    if written.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    written
}

/// Streams `url` into `to`, telling `progress` the bytes written and the
/// whole where the server says it, and returns its SHA-256 in hex.
fn download(
    agent: &str,
    url: &str,
    to: &Path,
    wanted: &AtomicBool,
    mut progress: impl FnMut(u64, Option<u64>),
) -> Result<String, UpdateError> {
    let mut response = client(agent)?.get(url).send()?.error_for_status()?;
    let total = response.content_length().filter(|&n| n > 0);
    let mut written = 0;
    progress(written, total);
    let mut file = std::fs::File::create(to)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0; 1 << 16];
    loop {
        let n = response.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if !wanted.load(Ordering::Relaxed) {
            return Err(UpdateError::Dropped);
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n])?;
        written += n as u64;
        progress(written, total);
    }
    file.sync_all()?;
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn client(agent: &str) -> Result<reqwest::blocking::Client, reqwest::Error> {
    reqwest::blocking::Client::builder()
        .user_agent(agent)
        // A release's files run to a hundred megabytes; the timeout is for a
        // stalled connection, not a slow one.
        .connect_timeout(std::time::Duration::from_secs(15))
        .timeout(std::time::Duration::from_secs(30 * 60))
        .build()
}

#[cfg(test)]
mod tests {
    use super::{Choice, Release, choose, is_newer};
    use crate::Channel::{Main, Stable};

    fn release(version: &str) -> Option<Release> {
        Some(Release {
            version: version.into(),
            page: String::new(),
            assets: Vec::new(),
        })
    }

    fn newer(version: &str) -> Choice {
        Choice::Newer(release(version).unwrap())
    }

    fn back(version: &str) -> Choice {
        Choice::Back(release(version).unwrap())
    }

    #[test]
    fn main_takes_the_newest_of_either() {
        let on = |now, stable, main| choose(now, Main, release(stable), release(main));
        assert_eq!(
            on("0.78.0", "0.78.0", "0.78.1-main.5"),
            newer("0.78.1-main.5")
        );
        assert_eq!(
            on("0.78.1-main.5", "0.78.1", "0.78.1-main.5"),
            newer("0.78.1")
        );
        assert_eq!(
            on("0.78.1-main.5", "0.78.0", "0.78.1-main.5"),
            Choice::Current
        );
        assert_eq!(
            choose("0.78.0", Main, None, release("0.78.1-main.5")),
            newer("0.78.1-main.5")
        );
        assert_eq!(
            choose("0.78.0", Main, release("0.78.1"), None),
            newer("0.78.1")
        );
    }

    #[test]
    fn a_build_from_main_ahead_of_the_releases_can_go_back() {
        let on = |now, stable| choose(now, Stable, release(stable), None);
        assert_eq!(on("0.78.1-main.5", "0.78.0"), back("0.78.0"));
        assert_eq!(on("0.78.1-main.5", "0.78.1"), newer("0.78.1"));
        assert_eq!(choose("0.78.1-main.5", Stable, None, None), Choice::Current);
    }

    #[test]
    fn a_release_never_goes_back() {
        let on = |now, stable| choose(now, Stable, release(stable), None);
        assert_eq!(on("0.78.1", "0.78.0"), Choice::Current);
        assert_eq!(on("0.78.0", "0.78.0"), Choice::Current);
        assert_eq!(on("0.78.1-dev", "0.78.0"), Choice::Current);
        assert_eq!(on("0.78.0", "nonsense"), Choice::Current);
        assert_eq!(on("0.78.1-main.5", "nonsense"), Choice::Current);
    }

    #[test]
    fn compares_versions_as_numbers() {
        assert!(is_newer("0.71.0", "0.70.3"));
        assert!(is_newer("0.70.10", "0.70.9"));
        assert!(is_newer("1.0.0", "0.99.99"));
        assert!(!is_newer("0.70.3", "0.70.3"));
        assert!(!is_newer("0.70.2", "0.70.3"));
        assert!(!is_newer("nonsense", "0.70.3"));
        assert!(!is_newer("0.71", "0.70.3"));
        assert!(is_newer("0.71.0", "0.70.3-dev"));
    }

    #[test]
    fn orders_builds_from_main_between_releases() {
        assert!(is_newer("0.78.1-main.411", "0.78.0"));
        assert!(is_newer("0.78.1-main.412", "0.78.1-main.411"));
        assert!(is_newer("0.78.1-main.1000", "0.78.1-main.999"));
        assert!(is_newer("0.78.1", "0.78.1-main.412"));
        assert!(is_newer("0.79.0-main.5", "0.78.1-main.412"));
        assert!(!is_newer("0.78.1-main.411", "0.78.1-main.411"));
        assert!(!is_newer("0.78.1-main.411", "0.78.1"));
        assert!(!is_newer("0.78.0", "0.78.1-main.411"));
    }
}
