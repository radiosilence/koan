//! The library watch and koan's own config, in a process of its own: the
//! config is the process's, and other tests write it.

use std::fs;
use std::sync::mpsc;
use std::time::Duration;

use koan_core::config::{Config, set_config_dir};
use koan_core::helpers::{WatchScan, spawn_library_watch};
use koan_core::signal::config_changed;

/// Whatever acts on a setting reads the config when it is told that it
/// changed. Were the read told of as a change, as inotify can, each would bring
/// the next, without end.
#[test]
fn nobody_is_told_that_the_config_changed_when_it_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let (file, music) = (dir.path().join("config.toml"), dir.path().join("music"));
    fs::create_dir(&music).unwrap();
    fs::write(&file, format!("[library]\nfolders = [{music:?}]\n")).unwrap();
    set_config_dir(dir.path());
    std::thread::spawn(|| {
        let mut seen = config_changed().generation();
        loop {
            seen = config_changed().wait(seen);
            Config::cached();
        }
    });
    let (tx, scanned) = mpsc::channel();
    spawn_library_watch(dir.path().join("koan.db"), move |scan| {
        if let WatchScan::Finished(_) = scan {
            let _ = tx.send(());
        }
    })
    .unwrap();
    scanned
        .recv_timeout(Duration::from_secs(60))
        .expect("the watch begins with a scan");

    Config::persist(|c| c.server.url = Some("http://koan".into())).unwrap();
    let written = config_changed().generation();
    fs::read(&file).unwrap();
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(config_changed().generation(), written);
}
