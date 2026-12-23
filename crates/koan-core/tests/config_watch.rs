//! The library watch and koan's own config, in a process of its own: the
//! config is the process's, and other tests write it.

use std::fs;
use std::time::{Duration, Instant};

use koan_core::config::{Config, set_config_dir};
use koan_core::helpers::spawn_library_watch;
use koan_core::signal::config_changed;

/// How often the config is said to have changed until a second goes by
/// without, or in ten seconds if none does.
fn changes_until_quiet() -> u64 {
    let start = config_changed().generation();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut seen = start;
    while Instant::now() < deadline {
        let now = config_changed().wait_until(seen, Duration::from_secs(1));
        if now == seen {
            break;
        }
        seen = now;
    }
    seen - start
}

/// Whatever acts on a setting reads the config when it is told that it
/// changed. inotify can tell of that read as of a write, and then each would
/// bring the next.
#[test]
fn a_config_that_is_read_has_not_changed() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("config.toml");
    fs::write(&file, "").unwrap();
    set_config_dir(dir.path());
    std::thread::spawn(|| {
        let mut seen = config_changed().generation();
        loop {
            seen = config_changed().wait(seen);
            Config::cached();
        }
    });
    spawn_library_watch(dir.path().join("koan.db"), |_| {}).unwrap();

    // The watch begins some seconds after its thread, and has once a write is
    // heard of.
    let before = config_changed().generation();
    let deadline = Instant::now() + Duration::from_secs(60);
    for n in 0.. {
        fs::write(&file, format!("# {n}\n")).unwrap();
        if config_changed().wait_until(before, Duration::from_secs(1)) != before {
            break;
        }
        assert!(Instant::now() < deadline, "no write was heard of");
    }

    let written = changes_until_quiet();
    fs::read(&file).unwrap();
    let read = changes_until_quiet();
    assert!(
        written < 100 && read == 0,
        "{written} changes after a write, {read} after a read"
    );
}
