//! The download cache: its size, eviction, clearing, and where a track's download lives.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::config::Config;
use crate::db::connection::{Database, DbError};
use crate::db::queries;
use crate::player::state::SharedPlayerState;

use super::*;

/// Remove downloads until the cache is under the configured limit, a file at
/// a time, least recently used first. Never a saved file (one the person
/// asked for), nor a track in
/// `keep` — the playback window, whose files the player may be reading and
/// which are what it wants next (`playback_window`). Pins alone over the
/// limit leave the cache over it: they stay until the person unpins or
/// removes them. A limit of nothing means no cache rather than no downloads:
/// everything fetched to play goes. Returns what it freed.
pub fn evict_cache(
    db: &Database,
    cfg: &Config,
    keep: &std::collections::HashSet<i64>,
    verbose: bool,
) -> Freed {
    let Some(limit) = cfg.cache_limit_bytes().map(|l| l as i64) else {
        return Freed::default();
    };
    // Kept covers count with the downloads and go first: one is a small
    // request to fetch again, a download is the music itself.
    let downloads = match queries::total_cache_size(&db.conn) {
        Ok(s) => s,
        Err(e) => {
            log::warn!("cache eviction: failed to query cache size: {e}");
            return Freed::default();
        }
    };
    let artwork = crate::remote::covers::bytes(cfg) as i64;
    // What eviction never takes (saved downloads) over the limit
    // alone: it cannot be met, so the covers stay. Trimming them would free
    // nothing that brings the cache under, and take those records' sleeves,
    // which pages would fetch again only for the next trim to delete. What
    // was fetched to play still goes, as the limit asks.
    let unevictable = queries::cache_split(&db.conn)
        .map(|s| s.pinned as i64)
        .unwrap_or(0);
    let pins_over = limit > 0 && unevictable >= limit;
    let mut covers_freed: i64 = 0;
    if downloads + artwork > limit && !pins_over {
        covers_freed =
            crate::remote::covers::trim(cfg, (downloads + artwork - limit) as u64) as i64;
        if covers_freed > 0 {
            cache_shrank(covers_freed as u64);
        }
    }
    let mut current = downloads + artwork - covers_freed;
    if current <= limit {
        if verbose {
            log::info!("cache within limit: {current} / {limit} bytes");
        }
        return Freed {
            downloads: 0,
            covers: covers_freed as u64,
        };
    }
    let files = match queries::cached_files_lru(&db.conn) {
        Ok(f) => f,
        Err(e) => {
            log::warn!("cache eviction: failed to query cached files: {e}");
            return Freed {
                downloads: 0,
                covers: covers_freed as u64,
            };
        }
    };
    // A file two tracks record is kept if either is, and removed once.
    let kept: std::collections::HashSet<&str> = files
        .iter()
        .filter(|f| keep.contains(&f.track_id))
        .map(|f| f.path.as_str())
        .collect();
    let mut removed = std::collections::HashSet::new();
    let mut gone = Vec::new();
    let mut freed: i64 = 0;
    for file in files.iter().filter(|f| !kept.contains(f.path.as_str())) {
        if current <= limit {
            break;
        }
        if !removed.insert(file.path.as_str()) {
            continue;
        }
        match std::fs::remove_file(&file.path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                log::warn!("cache eviction: failed to delete {}: {e}", file.path);
                continue;
            }
        }
        log::info!("evicted: {} ({} bytes)", file.path, file.size);
        gone.push(file.path.clone());
        current -= file.size;
        freed += file.size;
    }
    // By path rather than by track: a pin or an unpin moving a file while
    // this ran has already pointed its rows at the new one, which stays.
    if let Err(e) = queries::forget_lost_downloads(&db.conn, &gone) {
        log::warn!("cache eviction: failed to clear DB: {e}");
    }
    remove_empty_dirs(&cfg.cache_dir());
    if freed > 0 {
        cache_shrank(freed as u64);
        log::info!("cache eviction freed {freed} bytes");
    }
    Freed {
        downloads: freed as u64,
        covers: covers_freed as u64,
    }
}

/// What an eviction freed: downloads, which the queue's entries pointed at,
/// and kept covers, which nothing does.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Freed {
    pub downloads: u64,
    pub covers: u64,
}

impl Freed {
    pub fn total(&self) -> u64 {
        self.downloads + self.covers
    }
}

/// How many of `upcoming` — the playing track, then the rest of the queue in
/// the order the player reaches it — the cache has room for. The playing
/// track and the next always: the decoder reads ahead into the next for
/// gapless. After them each track while the cache stays under `limit`,
/// counting saved downloads first, since the queue does not
/// displace them. What is already downloaded costs its file, and what is not
/// its estimated size.
pub fn playback_window(
    db: &Database,
    limit: u64,
    upcoming: &[i64],
) -> Result<usize, crate::db::connection::DbError> {
    let total = queries::total_cache_size(&db.conn)?;
    let files = queries::cached_files(&db.conn)?;
    // By file, not by track: two tracks recording one file cost it once.
    let evictable: std::collections::HashMap<&str, i64> =
        files.iter().map(|f| (f.path.as_str(), f.size)).collect();
    let file_of: std::collections::HashMap<i64, &str> = files
        .iter()
        .map(|f| (f.track_id, f.path.as_str()))
        .collect();

    let mut used = (total - evictable.values().sum::<i64>()).max(0) as u64;
    let mut counted = std::collections::HashSet::new();
    let mut counted_files = std::collections::HashSet::new();
    // Estimated a chunk at a time: a long queue usually crosses the limit
    // within its first few tracks, and the rest need not be read at all.
    for (c, chunk) in upcoming.chunks(ESTIMATE_CHUNK).enumerate() {
        let estimates = queries::download_estimates(&db.conn, chunk)?;
        for (k, id) in chunk.iter().enumerate() {
            let n = c * ESTIMATE_CHUNK + k;
            if counted.insert(*id) {
                let cost = match file_of.get(id) {
                    Some(path) if !counted_files.insert(*path) => None,
                    Some(path) => evictable.get(path),
                    None => estimates.get(id),
                };
                used += cost.copied().unwrap_or(0).max(0) as u64;
            }
            if n >= 2 && used > limit {
                return Ok(n);
            }
        }
    }
    Ok(upcoming.len())
}

/// How many upcoming tracks `playback_window` estimates per query.
const ESTIMATE_CHUNK: usize = 256;

/// Remove empty directories under `dir`, leaving `dir` itself.
fn remove_empty_dirs(dir: &Path) {
    if !dir.is_dir() {
        return;
    }
    for entry in walkdir::WalkDir::new(dir)
        .contents_first(true)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_dir() && e.path() != dir)
    {
        let _ = std::fs::remove_dir(entry.path());
    }
}

/// Bytes in the download cache, as front ends show it: measured whole by
/// `measure_cache` at startup and on a clear, and kept between them by what
/// lands and leaves, so a reading never walks the disk.
static CACHE_BYTES: AtomicU64 = AtomicU64::new(0);

pub fn cache_bytes() -> u64 {
    CACHE_BYTES.load(Ordering::Relaxed)
}

/// Walk the cache and take what it holds as the count.
pub fn measure_cache(cfg: &Config) -> u64 {
    let bytes = cache_size_bytes(cfg);
    CACHE_BYTES.store(bytes, Ordering::Relaxed);
    crate::signal::engine_changed().bump();
    bytes
}

/// A file of `grew` bytes replaced one of `shrank`: counted both ways, with
/// one change signal when `signal` asks for it.
pub(crate) fn cache_resized(grew: u64, shrank: u64, signal: bool) {
    CACHE_BYTES.fetch_add(grew, Ordering::Relaxed);
    let mut now = CACHE_BYTES.load(Ordering::Relaxed);
    while let Err(moved) = CACHE_BYTES.compare_exchange_weak(
        now,
        now.saturating_sub(shrank),
        Ordering::Relaxed,
        Ordering::Relaxed,
    ) {
        now = moved;
    }
    if signal {
        crate::signal::engine_changed().bump();
    }
}

pub(crate) fn cache_grew(bytes: u64) {
    CACHE_BYTES.fetch_add(bytes, Ordering::Relaxed);
    crate::signal::engine_changed().bump();
}

pub(crate) fn cache_shrank(bytes: u64) {
    let mut now = CACHE_BYTES.load(Ordering::Relaxed);
    while let Err(moved) = CACHE_BYTES.compare_exchange_weak(
        now,
        now.saturating_sub(bytes),
        Ordering::Relaxed,
        Ordering::Relaxed,
    ) {
        now = moved;
    }
    crate::signal::engine_changed().bump();
}

/// Bytes on disk in the download cache and the pinned directory, walked. A `.part` is left out: it is
/// counted once it lands, and a walk racing the download would count it
/// twice.
pub fn cache_size_bytes(cfg: &Config) -> u64 {
    cfg.download_dirs()
        .into_iter()
        .flat_map(walkdir::WalkDir::new)
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .filter(|e| e.path().extension().is_none_or(|ext| ext != "part"))
        .filter_map(|e| e.metadata().ok())
        .map(|m| m.len())
        .sum()
}

/// What clearing the download cache removed.
#[derive(Debug, Clone, Copy, Default)]
pub struct CacheCleared {
    pub files: u64,
    pub bytes: u64,
}

/// Delete every downloaded remote track and forget where they were.
///
/// The rows stay — a remote track is still in the library, it just has to be
/// fetched again to play.
pub fn clear_download_cache(db: &Database, cfg: &Config) -> CacheCleared {
    let mut cleared = CacheCleared::default();
    for dir in cfg.download_dirs() {
        for entry in walkdir::WalkDir::new(&dir)
            .into_iter()
            .filter_map(Result::ok)
            .filter(|e| e.file_type().is_file())
        {
            if let Ok(meta) = entry.metadata() {
                cleared.bytes += meta.len();
                cleared.files += 1;
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
    }
    // The pins' folder made again is a new folder, without the mark that
    // keeps it out of the device's backup.
    if cfg.download_dirs().len() > 1 {
        crate::places::keep_out_of_backup(&cfg.pinned_dir());
    }
    let _ = queries::clear_cached_paths(&db.conn);
    crate::remote::keep::cleared(&db.conn);
    measure_cache(cfg);
    cleared
}

/// Delete every download that was cached to play, keeping what was saved:
/// the files eviction may take anyway, taken now. Kept covers stay.
pub fn clear_unsaved_downloads(db: &Database) -> CacheCleared {
    match queries::cached_files(&db.conn) {
        Ok(files) => {
            let ids: Vec<i64> = files.iter().map(|f| f.track_id).collect();
            clear_downloads_for(db, &ids)
        }
        Err(e) => {
            log::warn!("could not read the cached downloads: {e}");
            CacheCleared::default()
        }
    }
}

/// Delete the downloaded copies of just these tracks.
///
/// The per-track counterpart of `clear_download_cache`, for throwing away one
/// record rather than the lot. A track playing from a copy being removed keeps
/// playing — the decoder holds the file open, and unlinking it only takes the
/// name away — but the next play fetches it again.
pub fn clear_downloads_for(db: &Database, track_ids: &[i64]) -> CacheCleared {
    let mut cleared = CacheCleared::default();
    let paths = match queries::cached_paths_for(&db.conn, track_ids) {
        Ok(paths) => paths,
        Err(e) => {
            log::warn!("could not read cached paths: {e}");
            return cleared;
        }
    };
    for path in &paths {
        let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        match std::fs::remove_file(path) {
            Ok(()) => {
                cleared.files += 1;
                cleared.bytes += size;
            }
            // Already gone is the outcome asked for, so it is not a failure.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => log::warn!("could not remove {path}: {e}"),
        }
    }
    if let Err(e) = queries::clear_cached_paths_for(&db.conn, track_ids) {
        log::warn!("removed downloads but failed to forget them ({e})");
    }
    crate::remote::keep::cleared(&db.conn);
    cache_shrank(cleared.bytes);
    cleared
}

/// Throw away half-finished downloads left behind by a previous run.
///
/// A `.part` file only means something to the transfer writing it. koan does
/// not resume — the file is written straight through and renamed at the end —
/// so one still on disk at startup is from a run that did not finish, and it
/// will be truncated and rewritten the next time that track is wanted anyway.
/// Until then it is bytes nothing knows about: cache eviction only tracks what
/// finished, so an interrupted download of a nine-hour recording is half a
/// gigabyte that never gets reclaimed.
///
/// At startup rather than at exit, because a run that ends without getting to
/// its own cleanup is exactly the run that leaves these behind.
pub fn sweep_partial_downloads(cfg: &Config) -> CacheCleared {
    let mut swept = CacheCleared::default();
    for entry in walkdir::WalkDir::new(cfg.cache_dir())
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .filter(|e| e.path().extension().is_some_and(|ext| ext == "part"))
    {
        let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
        match std::fs::remove_file(entry.path()) {
            Ok(()) => {
                swept.files += 1;
                swept.bytes += size;
            }
            Err(e) => log::warn!("could not remove {}: {e}", entry.path().display()),
        }
    }
    if swept.files > 0 {
        log::info!(
            "swept {} unfinished download(s), {} bytes",
            swept.files,
            swept.bytes
        );
    }
    swept
}

/// Re-root cached paths that name a cache directory other than `cache_dir`.
///
/// iOS gives an app a new container path when it is updated. The cache moves
/// with it, but the absolute paths stored for its files do not, so every
/// download looks missing: tracks are fetched again beside the copies already
/// there, and eviction cannot find the old ones to delete. The cache lays
/// files out as `<cache>/<artist>/<album>/<file>` (`cache_path_for_track`), so
/// a stale path is re-rooted on its last three components when that file
/// exists under `cache_dir`. Paths whose file is not there are left alone; the
/// next play resolves them as it would any missing download.
///
/// Returns the number of paths rewritten.
pub fn relocate_cached_paths(db: &Database, cache_dir: &Path) -> rusqlite::Result<usize> {
    let prefix = format!("{}/", cache_dir.to_string_lossy().trim_end_matches('/'));
    let stale: Vec<(i64, String)> = db
        .conn
        .prepare(
            "SELECT id, cached_path FROM tracks
             WHERE cached_path IS NOT NULL AND substr(cached_path, 1, ?2) != ?1",
        )?
        .query_map(
            rusqlite::params![prefix, prefix.chars().count() as i64],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?
        .collect::<rusqlite::Result<_>>()?;
    if stale.is_empty() {
        return Ok(0);
    }

    let tx = crate::db::queries::write_transaction(&db.conn)?;
    let mut moved = 0;
    for (id, old) in &stale {
        let tail: Vec<_> = Path::new(old).components().rev().take(3).collect();
        if tail.len() < 3 {
            continue;
        }
        let new = tail
            .iter()
            .rev()
            .fold(cache_dir.to_path_buf(), |p, c| p.join(c));
        if new.is_file() {
            tx.execute(
                "UPDATE tracks SET cached_path = ?1 WHERE id = ?2",
                rusqlite::params![new.to_string_lossy(), id],
            )?;
            moved += 1;
        }
    }
    tx.commit()?;
    if moved > 0 {
        log::info!(
            "re-rooted {moved} cached path(s) under {}",
            cache_dir.display()
        );
    }
    Ok(moved)
}

/// Record the downloads the cache holds that no track names.
///
/// A file can outlive its record: a track re-derived or merged without it, an
/// older build, a crash between the rename and the write. Unrecorded, it reads
/// as not on this machine and eviction cannot see it. Each is matched to the
/// remote track whose download would land at that path
/// (`cache_path_for_track`), the same match a play makes. A file no track
/// lays out to is left alone: nothing would ever play it, and nothing here
/// knows enough to say it is safe to delete.
///
/// Returns the number of tracks recorded.
pub fn adopt_cached_files(db: &Database, cache_dir: &Path) -> Result<usize, DbError> {
    adopt_files(db, cache_dir, false)
}

/// `adopt_cached_files` over the pins' folder (`Config::pinned_dir`): what
/// is found there was pinned, so it is recorded pinned, rather than as a
/// download the next placement would move back into the cache.
pub fn adopt_pinned_files(db: &Database, pinned_dir: &Path) -> Result<usize, DbError> {
    adopt_files(db, pinned_dir, true)
}

fn adopt_files(db: &Database, cache_dir: &Path, pinned: bool) -> Result<usize, DbError> {
    let recorded: std::collections::HashSet<String> = db
        .conn
        .prepare("SELECT DISTINCT cached_path FROM tracks WHERE cached_path IS NOT NULL")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let orphans: std::collections::HashSet<PathBuf> = walkdir::WalkDir::new(cache_dir)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .filter(|e| e.path().extension().is_some_and(|ext| ext != "part"))
        .map(walkdir::DirEntry::into_path)
        .filter(|p| !recorded.contains(&*p.to_string_lossy()))
        .collect();
    if orphans.is_empty() {
        return Ok(0);
    }

    let ids: Vec<i64> = db
        .conn
        .prepare("SELECT id FROM tracks WHERE cached_path IS NULL AND remote_id IS NOT NULL")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let extras = queries::queue_item_extras(&db.conn, &ids)?;
    let tracks = queries::tracks_by_ids(&db.conn, &ids)?;
    let tx = queries::write_transaction(&db.conn)?;
    let mut adopted = 0;
    for track in &tracks {
        let date = extras.get(&track.id).and_then(|e| e.album_date.as_deref());
        let found = cache_paths_for_track(cache_dir, track, date)
            .find(|dest| orphans.contains(dest) && is_cached_audio(dest));
        if let Some(dest) = found {
            queries::set_cached_path(&tx, track.id, &dest.to_string_lossy())?;
            if pinned {
                tx.execute(
                    "UPDATE tracks SET cache_pinned = 1 WHERE id = ?1",
                    [track.id],
                )?;
            }
            adopted += 1;
        }
    }
    tx.commit()?;
    if adopted > 0 {
        log::info!("recorded {adopted} download(s) the cache held unrecorded");
    }
    Ok(adopted)
}

/// Forget the downloads the library records whose files are not there.
///
/// The library says where each download is, and every mark a list draws
/// believes it, so a file gone behind the library's back (iOS clearing its
/// cache when the device is short of space, a file deleted by hand, a
/// restore from a backup that left them out) reads as on this device when it
/// is not: offline, it shows as kept and plays nothing. Pins stay: a pinned
/// track whose file went is owed again, and fetched when the server can be
/// reached. Of `track_ids` alone when given, else every download.
///
/// Returns how many tracks were corrected.
pub fn forget_missing_downloads(
    db: &Database,
    track_ids: Option<&[i64]>,
) -> Result<usize, DbError> {
    let mut lost: Vec<String> = queries::recorded_downloads(&db.conn, track_ids)?
        .into_iter()
        .map(|(_, path, _)| path)
        .filter(|path| !Path::new(path).is_file())
        .collect();
    lost.sort_unstable();
    lost.dedup();
    if lost.is_empty() {
        return Ok(0);
    }
    let forgotten = queries::forget_lost_downloads(&db.conn, &lost)?;
    log::info!(
        "{} download(s) the library recorded are gone from disk ({} track(s)); forgotten",
        lost.len(),
        forgotten
    );
    queries::library_written();
    crate::signal::engine_changed().bump();
    // Pins among them are owed again: one path with the other ways back.
    crate::remote::queue::reconnected();
    Ok(forgotten)
}

/// `forget_missing_downloads` for every download, on a thread of its own:
/// a stat per file, which is not for the caller's.
pub fn check_downloads_on_disk() {
    let spawned = std::thread::Builder::new()
        .name("koan-downloads-check".into())
        .spawn(|| {
            let checked = crate::db::pool::shared()
                .get()
                .map_err(|e| e.to_string())
                .and_then(|db| forget_missing_downloads(&db, None).map_err(|e| e.to_string()));
            if let Err(e) = checked {
                log::warn!("could not check the downloads against the disk: {e}");
            }
        });
    if let Err(e) = spawned {
        log::warn!("could not start the downloads check: {e}");
    }
}

/// A download moved between the cache and the pinned directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovedDownload {
    pub from: PathBuf,
    pub to: PathBuf,
}

/// Put each recorded download where its pin says it belongs: a pinned file
/// in the pinned directory, which the system leaves alone, and any other in
/// the cache, which eviction and the system may take from. A no-op where the
/// two are one directory (`Config::pinned_dir`). Of `track_ids` alone when
/// given, else every download.
///
/// Each file is linked at its new place before the library and the queue
/// are told, and only then removed from the old, so neither ever names a
/// path with nothing at it; a track playing goes on from the file it holds
/// open. A file several tracks share is pinned if any of them is.
pub fn place_downloads(
    db: &Database,
    cfg: &Config,
    track_ids: Option<&[i64]>,
) -> Vec<MovedDownload> {
    place_downloads_between(db, &cfg.cache_dir(), &cfg.pinned_dir(), track_ids)
}

/// `place_downloads` between `cache` and `pinned`.
pub(crate) fn place_downloads_between(
    db: &Database,
    cache: &Path,
    pinned: &Path,
    track_ids: Option<&[i64]>,
) -> Vec<MovedDownload> {
    if cache == pinned {
        return Vec::new();
    }
    let recorded = match queries::recorded_downloads(&db.conn, track_ids) {
        Ok(recorded) => recorded,
        Err(e) => {
            log::warn!("could not read which downloads to place: {e}");
            return Vec::new();
        }
    };
    let mut wants_pin: std::collections::BTreeMap<String, bool> = Default::default();
    for (_, path, pin) in recorded {
        *wants_pin.entry(path).or_default() |= pin;
    }

    let mut linked = Vec::new();
    for (path, pin) in wants_pin {
        let (from_root, to_root) = if pin {
            (cache, pinned)
        } else {
            (pinned, cache)
        };
        let from = PathBuf::from(&path);
        let Ok(rest) = from.strip_prefix(from_root) else {
            continue;
        };
        let to = to_root.join(rest);
        match link_beside(&from, &to) {
            Ok(()) => linked.push(MovedDownload { from, to }),
            // Gone already: the next look at what is on disk forgets it.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => log::warn!("could not move {} to {}: {e}", from.display(), to.display()),
        }
    }
    if linked.is_empty() {
        return linked;
    }

    let recorded = (|| -> Result<(), DbError> {
        let tx = queries::write_transaction(&db.conn)?;
        for moved in &linked {
            queries::move_cached_path(
                &tx,
                &moved.from.to_string_lossy(),
                &moved.to.to_string_lossy(),
            )?;
        }
        tx.commit()?;
        Ok(())
    })();
    if let Err(e) = recorded {
        // The library still names the old places, which still hold the files.
        log::warn!("could not record moved downloads: {e}");
        for moved in &linked {
            let _ = std::fs::remove_file(&moved.to);
        }
        return Vec::new();
    }
    crate::remote::queue::files_moved(&linked);
    for moved in &linked {
        if let Err(e) = std::fs::remove_file(&moved.from) {
            log::warn!(
                "moved {} but could not remove it: {e}",
                moved.from.display()
            );
        }
    }
    for moved in &linked {
        let root = if moved.from.starts_with(pinned) {
            pinned
        } else {
            cache
        };
        remove_empty_parents(&moved.from, root);
    }
    log::info!(
        "moved {} download(s) between the cache and the pins",
        linked.len()
    );
    queries::library_written();
    crate::signal::engine_changed().bump();
    linked
}

/// Remove the directories above `file` that are left empty, up to `root`,
/// which stays.
fn remove_empty_parents(file: &Path, root: &Path) {
    let mut dir = file.parent();
    while let Some(d) = dir
        && d != root
        && d.starts_with(root)
        && std::fs::remove_dir(d).is_ok()
    {
        dir = d.parent();
    }
}

/// Make `to` name the file at `from` as well: a hard link, or a copy
/// renamed into place where one cannot be made. Whatever was at `to` is
/// replaced.
fn link_beside(from: &Path, to: &Path) -> std::io::Result<()> {
    if !from.is_file() {
        return Err(std::io::ErrorKind::NotFound.into());
    }
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)?;
    }
    match std::fs::remove_file(to) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    if std::fs::hard_link(from, to).is_ok() {
        return Ok(());
    }
    let part = to.with_extension("moving.part");
    std::fs::copy(from, &part)?;
    std::fs::rename(&part, to)
}

/// Fetch again anything in the queue whose downloaded copy has just been
/// removed.
///
/// Clearing downloads deletes files the queue is still pointing at, and an item
/// that goes on claiming to be ready plays nothing at all. Call this after
/// either clearing function, from anywhere with a player attached. Putting the
/// items back to `Pending` is all it takes: the download queue follows the
/// playlist and fetches them. The finished transfers whose files went are
/// forgotten too, so no client goes on showing them as on this device.
pub fn requeue_cleared_downloads(state: &SharedPlayerState) {
    state.downloads().forget_removed();
    let stale = state.reset_items_with_missing_files();
    if !stale.is_empty() {
        log::info!(
            "{} queued tracks lost their copy — fetching again",
            stale.len()
        );
    }
}

/// Build a structured cache path for a track:
///   cache_dir/Album Artist/(Year) Album [Codec]/01. Track Artist - Title.ext
pub fn cache_path_for_track(
    cache_dir: &Path,
    track: &queries::TrackRow,
    album_date: Option<&str>,
) -> PathBuf {
    let artist = if track.album_artist_name.trim().is_empty() {
        &track.artist_name
    } else {
        &track.album_artist_name
    };
    cache_path_under(cache_dir, artist, track, album_date)
}

/// Every place a download of `track` may be: where one goes now first, then
/// under the track artist, where downloads made before the album artist
/// filed them still lie. A copy at either is the same download.
pub fn cache_paths_for_track<'a>(
    cache_dir: &'a Path,
    track: &'a queries::TrackRow,
    album_date: Option<&'a str>,
) -> impl Iterator<Item = PathBuf> + 'a {
    let current = cache_path_for_track(cache_dir, track, album_date);
    let by_track_artist = cache_path_under(cache_dir, &track.artist_name, track, album_date);
    let older = (by_track_artist != current).then_some(by_track_artist);
    std::iter::once(current).chain(older)
}

fn cache_path_under(
    cache_dir: &Path,
    artist: &str,
    track: &queries::TrackRow,
    album_date: Option<&str>,
) -> PathBuf {
    let artist_dir = sanitise_filename(artist);

    let year = album_date
        .and_then(year_of)
        .map(|y| format!("({}) ", y))
        .unwrap_or_default();
    let codec = track
        .codec
        .as_deref()
        .map(|c| format!(" [{}]", c))
        .unwrap_or_default();
    let album_dir = sanitise_filename(&format!("{}{}{}", year, track.album_title, codec));

    let disc_prefix = match track.disc {
        Some(d) if d > 1 => format!("{}-", d),
        _ => String::new(),
    };
    let track_num = track
        .track_number
        .map(|n| format!("{:02}. ", n))
        .unwrap_or_default();

    let ext = track
        .codec
        .as_deref()
        .and_then(sanitise_extension)
        .unwrap_or_else(|| "flac".into());

    let filename = sanitise_filename(&format!(
        "{}{}{} - {}",
        disc_prefix, track_num, track.artist_name, track.title
    ));

    cache_dir
        .join(artist_dir)
        .join(album_dir)
        .join(format!("{}.{}", filename, ext))
}

#[cfg(test)]
mod cache_path_tests {
    use super::*;

    fn track(artist: &str, album: &str, codec: &str) -> queries::TrackRow {
        queries::TrackRow {
            id: 1,
            album_id: None,
            artist_id: None,
            album_artist_id: None,
            artist_name: artist.into(),
            album_artist_name: artist.into(),
            album_title: album.into(),
            disc: None,
            track_number: Some(1),
            title: "Song".into(),
            duration_ms: None,
            path: None,
            codec: Some(codec.into()),
            sample_rate: None,
            bit_depth: None,
            channels: None,
            bitrate: None,
            genre: None,
            source: "remote".into(),
            remote_id: Some("r1".into()),
            cached_path: None,
        }
    }

    #[test]
    fn a_compilation_is_filed_under_its_album_artist() {
        let mut t = track("Track Artist", "Album", "flac");
        t.album_artist_name = "Various Artists".into();
        let path = cache_path_for_track(Path::new("/c"), &t, Some("2001"));
        assert_eq!(
            path,
            Path::new("/c/Various Artists/(2001) Album [flac]/01. Track Artist - Song.flac")
        );
    }

    #[test]
    fn a_server_suffix_cannot_leave_the_cache() {
        let cache = Path::new("/cache");
        for codec in [
            "flac/../../../../x",
            "..",
            "../..",
            "/etc/passwd",
            "\\..\\..",
        ] {
            let path = cache_path_for_track(cache, &track("A", "B", codec), None);
            assert!(path_within(cache, &path), "{codec}: {}", path.display());
        }
        let path = cache_path_for_track(cache, &track("A", "B", "flac/../../../../x"), None);
        assert_eq!(path.extension().unwrap(), "flacx");
    }

    #[test]
    fn dot_names_cannot_climb_out() {
        let cache = Path::new("/cache");
        let path = cache_path_for_track(cache, &track("..", ".", ".."), None);
        assert!(path_within(cache, &path), "{}", path.display());
        assert_eq!(sanitise_filename(".."), "_");
        assert_eq!(sanitise_filename(" . "), "_");
        assert_eq!(sanitise_filename("..."), "...");
    }

    #[test]
    fn an_empty_suffix_falls_back_to_flac() {
        assert_eq!(sanitise_extension("../"), None);
        assert_eq!(sanitise_extension("FLAC"), Some("flac".into()));
        let path = cache_path_for_track(Path::new("/c"), &track("A", "B", "./"), None);
        assert_eq!(path.extension().unwrap(), "flac");
    }

    #[test]
    fn path_within_rejects_parent_components() {
        let dir = Path::new("/cache");
        assert!(path_within(dir, Path::new("/cache/a/b.flac")));
        assert!(!path_within(dir, Path::new("/cache/a/../../x")));
        assert!(!path_within(dir, Path::new("/elsewhere/x")));
    }
}
