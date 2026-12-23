//! The library watch while the config has a mistake in it, in a process of its
//! own: the config is the process's, and other tests write it.

use std::fs;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use koan_core::config::{Config, set_config_dir};
use koan_core::db::connection::Database;
use koan_core::helpers::{WatchScan, spawn_library_watch};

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

/// The defaults stand in for a config that cannot be read. They have no
/// folder, and make the playlists of files private.
#[test]
fn a_config_that_cannot_be_read_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let music = dir.path().join("music");
    fs::create_dir(&music).unwrap();
    wav(&music.join("first.wav"), 1);
    fs::write(music.join("list.m3u"), "first.wav\n").unwrap();
    write_config(
        dir.path(),
        &format!("[library]\nfolders = [{music:?}]\npublic_playlists = true\n"),
    );
    set_config_dir(dir.path());
    let db = dir.path().join("koan.db");
    let (tx, added) = mpsc::channel();
    spawn_library_watch(db.clone(), move |scan| {
        if let WatchScan::Finished(result) = scan {
            let _ = tx.send(result.added);
        }
    })
    .unwrap();
    let minute = Duration::from_secs(60);
    assert_eq!(added.recv_timeout(minute), Ok(1), "the scan at the start");

    write_config(dir.path(), "[library]\nfolders = [\"oops\n");
    // What a mounted volume or a setting does: the folders are looked at again.
    Config::invalidate_cache();
    wav(&music.join("second.wav"), 2);
    assert_eq!(added.recv_timeout(minute), Ok(1), "the file is heard of");
    let public: bool = Database::open(&db)
        .unwrap()
        .conn
        .query_row("SELECT public FROM playlists", [], |row| row.get(0))
        .unwrap();
    assert!(public);
}
