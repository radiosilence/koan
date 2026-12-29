//! The library watch beside another process that changes the folders, in a
//! process of its own: the config is the process's, and other tests write it.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};
use std::{fs, io};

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

static ANSWERS: AtomicBool = AtomicBool::new(true);

/// A folder on a share, which now and then does not answer.
fn share(path: &Path) -> io::Result<WatchedRoot> {
    if !ANSWERS.load(Ordering::SeqCst) {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(WatchedRoot {
        local: false,
        ..WatchedRoot::resolve(path)?
    })
}

fn indexed(db: &Database) -> Vec<String> {
    let mut paths = db.conn.prepare("SELECT path FROM local_files").unwrap();
    let paths = paths.query_map([], |row| row.get(0)).unwrap();
    paths.collect::<Result<_, _>>().unwrap()
}

/// The list of folders is read again before a share is scanned, so one that was
/// removed elsewhere is not indexed again, and one that was added is.
#[test]
fn a_share_removed_by_another_process_stays_forgotten() {
    let dir = tempfile::tempdir().unwrap();
    let (first, second) = (dir.path().join("first"), dir.path().join("second"));
    for (share, seconds) in [(&first, 1), (&second, 2)] {
        fs::create_dir(share).unwrap();
        wav(&share.join("track.wav"), seconds);
    }
    let list = |folders: &[&Path]| {
        write_config(dir.path(), &format!("[library]\nfolders = {folders:?}\n"));
    };
    list(&[&first]);
    set_config_dir(dir.path());
    let db = dir.path().join("koan.db");
    let (tx, scans) = mpsc::channel();
    let hold = Arc::new(Mutex::new(()));
    let (held, reason) = (hold.clone(), Mutex::new(""));
    spawn_library_watch_with(
        db.clone(),
        move |scan| match scan {
            WatchScan::Started(why) => {
                *reason.lock().unwrap() = why;
                let _ = tx.send((why, "begins"));
                if why == "new folder" {
                    drop(held.lock().unwrap());
                }
            }
            WatchScan::Read { .. } => {}
            WatchScan::Finished(_) => {
                let _ = tx.send((*reason.lock().unwrap(), "ends"));
            }
        },
        Duration::from_secs(2),
        share,
    )
    .unwrap();
    // A share is scanned again and again, so the limit is for all of them.
    let wait_for = |scan| {
        let until = Instant::now() + Duration::from_secs(30);
        while scans
            .recv_timeout(until.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|_| panic!("waited thirty seconds for {scan:?}"))
            != scan
        {}
    };
    wait_for(("start-up", "ends"));
    let db = Database::open(&db).unwrap();

    // It does not answer as its time comes, and is scanned the next time.
    ANSWERS.store(false, Ordering::SeqCst);
    wait_for(("periodic", "ends"));
    wait_for(("periodic", "ends"));
    ANSWERS.store(true, Ordering::SeqCst);

    // Between two scans.
    list(&[&second]);
    assert_eq!(forget_folder(&db, &first).unwrap(), 1);
    wait_for(("new folder", "ends"));
    wait_for(("periodic", "ends"));
    let paths = indexed(&db);
    assert!(
        paths.len() == 1 && paths[0].ends_with("second/track.wav"),
        "{paths:?}"
    );

    // While a share that was added is scanned.
    let holding = hold.lock().unwrap();
    list(&[&first, &second]);
    wait_for(("new folder", "begins"));
    list(&[&first]);
    assert_eq!(forget_folder(&db, &second).unwrap(), 1);
    drop(holding);
    wait_for(("periodic", "ends"));
    let paths = indexed(&db);
    assert!(
        paths.len() == 1 && paths[0].ends_with("first/track.wav"),
        "{paths:?}"
    );
}
