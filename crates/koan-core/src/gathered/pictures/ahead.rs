//! Keeping pictures before anybody looks at them, so that a gallery is whole
//! the first time it is opened. For a server that gathers (`super::fill`): the
//! small rendition of each, and the one that heads the page full size.
//!
//! Each is written before the next is fetched, at half of what the line can take.
//! They count as never seen, so they are the first to go where room is needed,
//! and they stop well short of the limit. One that no answer names any more is
//! let go here too.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use super::super::{GatheredError, MAX_BYTES, from_source, held_addresses};
use super::{KeepError, Store, keep_ahead, key, keys, let_go, limit, store, total};
use crate::db::pool::Pool;
use crate::index::folder_art::image_mime;

/// Between one request to a site and the next.
const PACE: Duration = Duration::from_secs(1);
/// How long a site that refused is left alone.
const REFUSED: Duration = Duration::from_secs(60 * 60);
/// Between one pass over the library and the next.
const AGAIN: Duration = Duration::from_secs(15 * 60);
/// The library is read and asked about first.
const AFTER_START: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Sites {
    /// Those not to be asked until then.
    resting: BTreeMap<String, Instant>,
    /// Addresses with no picture at them, since this process started.
    empty: HashSet<String>,
}

pub(super) fn start() {
    let spawned = std::thread::Builder::new()
        .name("koan-pictures".into())
        .spawn(|| {
            crate::qos::set_current(crate::qos::Qos::Background);
            run(crate::db::pool::shared())
        });
    if let Err(e) = spawned {
        log::warn!("could not start keeping pictures ahead: {e}");
    }
}

fn run(pool: &Pool) {
    let mut sites = Sites::default();
    std::thread::sleep(AFTER_START);
    loop {
        if may_go_on() {
            // A source could send anything.
            let picture = |bytes: &Vec<u8>| image_mime(bytes).is_some();
            let fetch = |url: &str| Ok(Some(from_source(url, true)?).filter(picture));
            match pass(pool, &*store(), limit(), PACE, &mut sites, fetch) {
                Ok(0) => {}
                Ok(new) => {
                    let (count, bytes) = total(pool).unwrap_or_default();
                    log::info!(
                        "pictures: {new} kept ahead, {count} in all, {} MB",
                        bytes / 1_000_000
                    );
                }
                Err(e) => log::warn!("keeping pictures ahead: {e}"),
            }
        }
        std::thread::sleep(AGAIN);
    }
}

fn may_go_on() -> bool {
    super::super::fill::asks() && crate::artist_info::may_walk()
}

/// Whether one more leaves room for what people open.
fn has_room(pool: &Pool, limit: u64) -> Result<bool, KeepError> {
    let (_, bytes) = total(pool)?;
    Ok(bytes + MAX_BYTES < limit / 5 * 4)
}

/// Keep what is missing until there is no more, no room or no site that
/// answers. Gives how many were kept.
fn pass(
    pool: &Pool,
    store: &dyn Store,
    limit: u64,
    pace: Duration,
    sites: &mut Sites,
    fetch: impl Fn(&str) -> Result<Option<Vec<u8>>, GatheredError>,
) -> Result<usize, KeepError> {
    let held = held_addresses(&pool.get()?.conn)?;
    let named: HashSet<String> = held.every.iter().map(|url| key(url)).collect();
    let mut kept = keys(pool)?;
    if !named.is_empty() {
        let unnamed: Vec<String> = kept.difference(&named).cloned().collect();
        let_go(pool, store, &unnamed)?;
    }
    sites.resting.retain(|_, until| *until > Instant::now());

    // Each site has a queue of its own, so that a slow or refusing one holds
    // up nothing but itself.
    let mut queues: BTreeMap<String, (Instant, VecDeque<String>)> = BTreeMap::new();
    for url in held.ahead {
        let Some(site) = site(&url) else { continue };
        if sites.resting.contains_key(&site)
            || sites.empty.contains(&url)
            || !kept.insert(key(&url))
        {
            continue;
        }
        queues
            .entry(site)
            .or_insert_with(|| (Instant::now(), VecDeque::new()))
            .1
            .push_back(url);
    }

    let mut new = 0;
    loop {
        let next = queues.iter().min_by_key(|(_, (at, _))| *at);
        let Some((site, at)) = next.map(|(site, (at, _))| (site.clone(), *at)) else {
            return Ok(new);
        };
        std::thread::sleep(at.saturating_duration_since(Instant::now()));
        if !has_room(pool, limit)? || (cfg!(not(test)) && !may_go_on()) {
            return Ok(new);
        }
        let Some((at, queue)) = queues.get_mut(&site) else {
            return Ok(new);
        };
        let Some(url) = queue.pop_front() else {
            queues.remove(&site);
            continue;
        };
        let began = Instant::now();
        let kept = keep_ahead(pool, store, limit, &url, || fetch(&url))?;
        // A server may be on a home's line: half of it at most.
        let took = began.elapsed();
        *at = Instant::now() + pace.max(took);
        for (other, _) in queues.values_mut() {
            *other = (*other).max(Instant::now() + took);
        }
        match kept {
            Ok(true) => new += 1,
            Ok(false) => {
                sites.empty.insert(url);
            }
            Err(e) if is_empty(&e) => {
                sites.empty.insert(url);
            }
            Err(e) => {
                log::info!("pictures: {site} is left alone for an hour: {e}");
                queues.remove(&site);
                sites.resting.insert(site, Instant::now() + REFUSED);
            }
        }
    }
}

fn site(url: &str) -> Option<String> {
    reqwest::Url::parse(url).ok()?.host_str().map(str::to_owned)
}

/// Whether it says something of the picture alone, and nothing of its site.
fn is_empty(e: &GatheredError) -> bool {
    match e {
        GatheredError::TooLarge => true,
        GatheredError::Http(e) => e.status().is_some_and(|status| {
            status.is_client_error() && !matches!(status.as_u16(), 401 | 403 | 408 | 429)
        }),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::super::Folder;
    use super::*;
    use crate::db::queries::gathered::{self as rows, GatheredKind};
    use crate::remote::metamuse::{Gathered, GatheredPicture};

    fn picture(site: &str, name: &str) -> GatheredPicture {
        GatheredPicture {
            url: format!("https://{site}/{name}-large"),
            thumbnail_url: Some(format!("https://{site}/{name}")),
            width: None,
            height: None,
            credit: None,
            licence: None,
            source: site.into(),
        }
    }

    fn library(pictures: Vec<GatheredPicture>) -> (tempfile::TempDir, Pool, Folder) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("koan.db");
        let db = crate::db::connection::Database::open(&path).unwrap();
        crate::db::schema::create_tables(&db.conn).unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO artists (id, name, uid) VALUES (1, 'Low', 'low');
                 INSERT INTO artist_info (artist_id, image_url, fetched_at)
                     VALUES (1, 'https://a/head-large', 1);",
            )
            .unwrap();
        gather(&db.conn, pictures);
        let store = Folder(dir.path().join("pictures"));
        (dir, Pool::new(path), store)
    }

    fn gather(conn: &rusqlite::Connection, pictures: Vec<GatheredPicture>) {
        let answer = Gathered {
            pictures,
            complete: true,
            ..Default::default()
        };
        rows::store_gathered(conn, GatheredKind::Artist, "low", &answer, 1).unwrap();
    }

    const ROOM: u64 = 1 << 30;

    #[test]
    fn the_small_ones_are_kept_and_the_head_picture_whole() {
        let (_dir, pool, store) = library(vec![picture("a", "one"), picture("a", "head")]);
        let asked = RefCell::new(Vec::new());
        let fetch = |url: &str| {
            asked.borrow_mut().push(url.to_owned());
            Ok(Some(vec![1]))
        };
        let mut sites = Sites::default();
        let mut go = || pass(&pool, &store, ROOM, Duration::ZERO, &mut sites, fetch).unwrap();
        assert_eq!(go(), 3);
        assert_eq!(go(), 0, "kept already");
        let mut asked = asked.into_inner();
        asked.sort();
        assert_eq!(
            asked,
            ["https://a/head", "https://a/head-large", "https://a/one"]
        );
    }

    #[test]
    fn a_site_that_refuses_is_left_alone_and_the_others_are_not() {
        let (_dir, pool, store) = library(vec![
            picture("a", "one"),
            picture("a", "two"),
            picture("b", "one"),
            picture("b", "two"),
        ]);
        let asked = RefCell::new(0);
        let fetch = |url: &str| {
            if url.starts_with("https://a/") {
                *asked.borrow_mut() += 1;
                return Err(GatheredError::Constrained);
            }
            Ok((!url.ends_with("two")).then(|| vec![1]))
        };
        let mut sites = Sites::default();
        for kept in [1, 0] {
            let new = pass(&pool, &store, ROOM, Duration::ZERO, &mut sites, fetch).unwrap();
            assert_eq!(new, kept);
        }
        assert_eq!(asked.into_inner(), 1);
        assert_eq!(sites.empty.len(), 1, "one that is no picture");
    }

    #[test]
    fn what_no_answer_names_is_let_go() {
        let (_dir, pool, store) = library(vec![picture("a", "one")]);
        let mut sites = Sites::default();
        let fetch = |_: &str| Ok(Some(vec![1]));
        pass(&pool, &store, ROOM, Duration::ZERO, &mut sites, fetch).unwrap();
        gather(&pool.get().unwrap().conn, vec![picture("a", "two")]);
        pass(&pool, &store, ROOM, Duration::ZERO, &mut sites, fetch).unwrap();
        assert_eq!(keys(&pool).unwrap(), HashSet::from([key("https://a/two")]));
        assert_eq!(store.read(&key("https://a/one")).unwrap(), None);
    }

    #[test]
    fn it_stops_short_of_the_limit() {
        let (_dir, pool, store) = library(vec![picture("a", "one"), picture("a", "two")]);
        let mut sites = Sites::default();
        let fetch = |_: &str| Ok(Some(vec![0; 1000]));
        let limit = (MAX_BYTES + 500) / 4 * 5;
        let new = pass(&pool, &store, limit, Duration::ZERO, &mut sites, fetch).unwrap();
        assert_eq!(new, 1);
    }
}
