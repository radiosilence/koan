//! The library watch beside another process that changes the folders, in a
//! process of its own: the config is the process's, and other tests write it.

use std::fs;
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use koan_core::config::set_config_dir;
use koan_core::db::connection::Database;
use koan_core::helpers::{WatchScan, forget_folder, spawn_library_watch_with};
use koan_core::index::watch::WatchedRoot;

/// A readable audio file, told from others by its length.
fn wav(path: &Path, seconds: u32) {
    let bytes = seconds * 16_000;
    let mut file = Vec::from(*b"RIFF");
    file.extend((36 + bytes).to_le_bytes());
    file.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    file.extend(8_000u32.to_le_bytes());
    file.extend(16_000u32.to_le_bytes());
    file.extend(b"\x02\0\x10\0data");
    file.extend(bytes.to_le_bytes());
    file.resize(44 + bytes as usize, 7);
    fs::write(path, file).unwrap();
}

/// Writes the config as another process does, which this one is not told of.
fn write_config(dir: &Path, text: &str) {
    fs::write(dir.join("edit"), text).unwrap();
    fs::rename(dir.join("edit"), dir.join("config.toml")).unwrap();
}

/// The folders are read again before a share is scanned, so one that was
/// removed elsewhere is not indexed again, and one that was added is.
#[test]
fn a_share_removed_by_another_process_stays_forgotten() {
    let dir = tempfile::tempdir().unwrap();
    let (removed, added) = (dir.path().join("removed"), dir.path().join("added"));
    for (share, seconds) in [(&removed, 1), (&added, 2)] {
        fs::create_dir(share).unwrap();
        wav(&share.join("track.wav"), seconds);
    }
    write_config(dir.path(), &format!("[library]\nfolders = [{removed:?}]\n"));
    set_config_dir(dir.path());
    let db = dir.path().join("koan.db");
    let (tx, scans) = mpsc::channel();
    let started = std::sync::Mutex::new("");
    spawn_library_watch_with(
        db.clone(),
        move |scan| match scan {
            WatchScan::Started(why) => *started.lock().unwrap() = why,
            WatchScan::Read { .. } => {}
            WatchScan::Finished(_) => {
                let _ = tx.send(*started.lock().unwrap());
            }
        },
        Duration::from_secs(2),
        |path| {
            WatchedRoot::resolve(path).map(|root| WatchedRoot {
                local: false,
                ..root
            })
        },
    )
    .unwrap();
    // A share is scanned again and again, so the limit is for all of them.
    let wait_for = |reason| {
        let until = Instant::now() + Duration::from_secs(30);
        while scans
            .recv_timeout(until.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|_| panic!("no {reason} scan in thirty seconds"))
            != reason
        {}
    };
    wait_for("start-up");

    write_config(dir.path(), &format!("[library]\nfolders = [{added:?}]\n"));
    let db = Database::open(&db).unwrap();
    assert_eq!(forget_folder(&db, &removed).unwrap(), 1);
    wait_for("new folder");
    wait_for("periodic");
    let indexed: Vec<String> = db
        .conn
        .prepare("SELECT path FROM local_files")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(indexed.len(), 1, "{indexed:?}");
    assert!(indexed[0].ends_with("added/track.wav"), "{indexed:?}");
}
