//! Finding and running the command line of a private network client
//! (Tailscale's, NetBird's), for `tailscale` and `netbird`.

use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long a command may take. A Funnel change the tailnet has not allowed
/// asks for approval in a browser and waits; this stops waiting.
const TIMEOUT: Duration = Duration::from_secs(20);

/// The CLI called `name`: `bundled`, inside its Mac app, else where package
/// managers put it. `PATH` last: an app opened from the Dock or a desktop
/// entry is given a short one, which can leave out where Homebrew, a snap or
/// NixOS put it.
pub(crate) fn find(name: &str, bundled: &str) -> Option<PathBuf> {
    let bundled = PathBuf::from(bundled);
    if cfg!(target_os = "macos") && bundled.is_file() {
        return Some(bundled);
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    [
        "/usr/local/bin",
        "/opt/homebrew/bin",
        "/usr/bin",
        "/snap/bin",
        "/run/current-system/sw/bin",
    ]
    .into_iter()
    .map(PathBuf::from)
    .chain(std::env::split_paths(&path).filter(|dir| dir.is_absolute()))
    .map(|dir| dir.join(name))
    .find(|p| p.is_file())
}

/// Run `command`, giving up after `TIMEOUT`. What it wrote to stdout, or why
/// it failed: what it wrote to either.
pub(crate) fn run(command: &mut Command) -> Result<String, String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    // Read as it is written: output past what a pipe holds would otherwise
    // block the CLI until the timeout.
    let read = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut out = String::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_string(&mut out);
            }
            out
        })
    };
    let stdout = read(child.stdout.take().map(|p| Box::new(p) as _));
    let stderr = read(child.stderr.take().map(|p| Box::new(p) as _));
    let deadline = Instant::now() + TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("it did not answer in time".into());
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    let out = stdout.join().unwrap_or_default();
    let err = stderr.join().unwrap_or_default();
    match status.success() {
        true => Ok(out),
        false => Err(format!("{out}{err}").trim().to_owned()),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A stand-in CLI: a shell script, run as the real ones are.
    fn cli(script: &str) -> (tempfile::TempDir, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cli");
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        (dir, path)
    }

    #[test]
    fn a_warning_stays_out_of_what_was_asked_for() {
        let (_dir, cli) = cli("echo 'Warning: versions differ' >&2; echo '{}'");
        assert_eq!(run(&mut Command::new(cli)).unwrap(), "{}\n");
    }

    #[test]
    fn a_failure_says_why() {
        let (_dir, cli) = cli("echo 'not logged in' >&2; exit 1");
        assert_eq!(run(&mut Command::new(cli)).unwrap_err(), "not logged in");
    }
}
