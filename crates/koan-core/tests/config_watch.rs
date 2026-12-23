//! The library watch and koan's own config, in a process of its own: the
//! config is the process's, and other tests write it.

use std::fs;
use std::sync::mpsc;
use std::time::Duration;

use koan_core::config::{Config, set_config_dir};
use koan_core::helpers::spawn_library_watch;
use koan_core::signal::config_changed;

/// Whatever acts on a setting reads the config when it is told that it
/// changed. inotify can tell of that read as of a write, and then each would
/// bring the next. The files are watched anew after every change, and nothing
/// hears of one that is made just then.
#[test]
fn the_config_is_told_of_whenever_it_is_written_and_not_when_it_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let (file, new) = (dir.path().join("config.toml"), dir.path().join("new"));
    set_config_dir(dir.path());
    let (tx, read) = mpsc::channel();
    std::thread::spawn(move || {
        let mut seen = config_changed().generation();
        while tx.send(Config::cached().server_url()).is_ok() {
            seen = config_changed().wait(seen);
        }
    });
    spawn_library_watch(dir.path().join("koan.db"), |_| {}).unwrap();

    // Each as soon as the one before was read, and the first ones before the
    // watch begins.
    for n in 0..50 {
        let url = format!("http://{n}");
        let config = format!("[server]\nurl = \"{url}\"\n");
        if n % 2 == 0 {
            fs::write(&file, config).unwrap();
        } else {
            fs::write(&new, config).unwrap();
            fs::rename(&new, &file).unwrap();
        }
        while read
            .recv_timeout(Duration::from_secs(20))
            .unwrap_or_else(|_| panic!("change {n} was never told of"))
            .as_deref()
            != Some(&url)
        {}
    }

    fs::read(&file).unwrap();
    let before = config_changed().generation();
    std::thread::sleep(Duration::from_secs(2));
    let told = config_changed().generation() - before;
    assert!(told < 100, "told {told} times with nothing written");
}
