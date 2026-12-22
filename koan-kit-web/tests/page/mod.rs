//! Runs the kit's own expressions in a browser, on a page a test writes.
//!
//! The browser is the one `CHROME_BIN` names, which must run, or else the first Chrome or Chromium found on `PATH` or
//! in `/Applications`; with neither, these tests pass without running, as the ffmpeg ones do without ffmpeg. CI names
//! one, so there they always run.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use koan_kit_web::server_clock;
use serde_json::Value;

/// The browser to run the page in, or `None` to skip.
fn browser() -> Option<PathBuf> {
    if let Some(named) = env::var_os("CHROME_BIN") {
        return Some(named.into());
    }
    let names = [
        "google-chrome",
        "google-chrome-stable",
        "chromium",
        "chromium-browser",
        "chrome",
    ];
    let on_path = env::var_os("PATH")
        .map_or_default(|path| env::split_paths(&path).collect::<Vec<_>>())
        .into_iter()
        .flat_map(|dir| names.map(|name| dir.join(name)));
    let apps = [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
    ]
    .map(PathBuf::from);
    let found = on_path.chain(apps).find(|path| path.is_file());
    if found.is_none() {
        eprintln!(
            "no Chrome or Chromium on PATH and no CHROME_BIN: the kit's browser tests are skipped"
        );
    }
    found
}

/// Opens a page holding `markup` under the kit's clock, runs `scenario` (an async function of the harness's `kit`)
/// and returns what it returned, or `None` when there is no browser to run it in.
pub fn run(markup: &str, scenario: &str) -> Option<Value> {
    static PAGES: AtomicUsize = AtomicUsize::new(0);
    let browser = browser()?;
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "kit-page-{}-{}",
        std::process::id(),
        PAGES.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir).unwrap();
    let _gone = Scratch(dir.clone());
    let page = format!(
        "<!doctype html><html><body{clock}>{markup}<output id=\"kit-result\"></output>\
         <script>window.kitScenario = {scenario};</script>\
         <script>{harness}</script></body></html>",
        clock = server_clock(),
        harness = include_str!("page.js"),
    );
    let file = dir.join("page.html");
    fs::write(&file, page).unwrap();

    let mut child = Command::new(&browser)
        .args([
            "--headless",
            "--no-sandbox",
            "--disable-gpu",
            "--dump-dom",
            // Timers run as soon as nothing else is waiting rather than on the wall clock; the page's own clock is
            // the harness's.
            "--virtual-time-budget=60000",
        ])
        .arg(format!("--user-data-dir={}", dir.join("profile").display()))
        .arg(format!(
            "file://{}",
            file.display().to_string().replace(' ', "%20")
        ))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|error| panic!("{}: {error}", browser.display()));
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let dom = thread::spawn(move || {
        let mut out = String::new();
        stdout.read_to_string(&mut out).map(|_| out)
    });
    let log = thread::spawn(move || {
        let mut out = String::new();
        stderr.read_to_string(&mut out).map(|_| out)
    });
    let started = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if started.elapsed() > Duration::from_secs(60) {
            child.kill().unwrap();
            panic!("{} ran for a minute without answering", browser.display());
        }
        thread::sleep(Duration::from_millis(20));
    }
    let dom = dom.join().unwrap().unwrap();
    let log = log.join().unwrap().unwrap_or_default();

    let result = dom
        .split_once("<output id=\"kit-result\">")
        .and_then(|(_, rest)| rest.split_once("</output>"))
        .map(|(text, _)| {
            text.replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&amp;", "&")
        })
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| panic!("the page wrote no result\n--- dom\n{dom}\n--- log\n{log}"));
    let seen: Value = serde_json::from_str(&result).unwrap();
    if let Some(error) = seen.get("error") {
        panic!("the scenario threw: {}", error.as_str().unwrap_or_default());
    }
    Some(seen)
}

/// A page's directory, the browser's profile in it, removed however the test ends: a profile is megabytes, and each
/// page has its own.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
