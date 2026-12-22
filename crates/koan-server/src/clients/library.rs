//! Telling devices where the library is: the live half of its change log
//! (`koan_core::db::queries::changes`), whose other half is `koanChanges`.
//!
//! What is sent is a position and nothing of what changed. A device that is
//! not there asks for what follows its own, so a linked device and one that
//! has been away take the same path, and news that is lost, repeated or late
//! does no harm.
//!
//! No change falls between a device linking and its being told of changes: it
//! is marked as following before the position it is sent is read
//! ([`Registry::follow_library`]), so a change is either in that position or
//! sent after it.

use std::sync::Arc;
use std::time::Duration;

use koan_core::db::pool::Pool;
use tokio_util::sync::CancellationToken;

use super::*;

/// How long writes have to stop for before devices are told of them. A scan
/// or an import commits many times over, and a device asks once for them all.
const SETTLED: Duration = Duration::from_secs(1);

/// However long the writes go on, devices are told this often.
const LONGEST: Duration = Duration::from_secs(60);

/// Where the library moved to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Moved {
    /// As `koanChanges` names it.
    version: String,
    /// A page would show it: see `queries::shown_since`.
    shown: bool,
}

/// Tell this server's devices as its library moves, until `stop`.
pub async fn follow_library(pool: Arc<Pool>, stop: CancellationToken) {
    follow(pool, stop, SETTLED, |moved| {
        registry().library_moved(&moved);
    })
    .await
}

/// Call `tell` with where the library is each time it has moved and then been
/// still for `settled`.
async fn follow(
    pool: Arc<Pool>,
    stop: CancellationToken,
    settled: Duration,
    tell: impl Fn(Moved) + Clone + Send + 'static,
) {
    // Before the position is read, so that a write after it rings.
    let mut written = koan_core::signal::library_written().subscribe();
    let mut last = position(&pool).await;
    loop {
        tokio::select! {
            _ = stop.cancelled() => return,
            rung = written.changed() => if rung.is_err() { return },
        }
        let first = tokio::time::Instant::now();
        while first.elapsed() < LONGEST
            && matches!(
                tokio::time::timeout(settled, written.changed()).await,
                Ok(Ok(()))
            )
        {
            if stop.is_cancelled() {
                return;
            }
        }
        let (pool, tell, before) = (pool.clone(), tell.clone(), last.clone());
        let now = tokio::task::spawn_blocking(move || {
            let db = pool.get().ok()?;
            let now = queries::latest_change(&db.conn).ok()?;
            if before.as_ref() == Some(&now) {
                return Some(now);
            }
            let shown = match &before {
                Some(before) => queries::shown_since(&db.conn, before).unwrap_or(true),
                None => true,
            };
            tell(Moved {
                version: crate::subsonic::koan::library_version(&now),
                shown,
            });
            Some(now)
        })
        .await;
        if let Ok(Some(now)) = now {
            last = Some(now);
        }
    }
}

async fn position(pool: &Arc<Pool>) -> Option<queries::ChangePoint> {
    let pool = pool.clone();
    tokio::task::spawn_blocking(move || {
        let db = pool.get().ok()?;
        queries::latest_change(&db.conn).ok()
    })
    .await
    .ok()
    .flatten()
}

impl Registry {
    /// Tell the link `id` where the library is from now on, and first where
    /// `position` finds it now.
    pub fn follow_library(&self, id: &str, position: impl FnOnce() -> Option<String>) {
        let tx = {
            let mut entries = self.entries.lock();
            let Some(e) = entries.iter_mut().find(|e| e.info.id == id) else {
                return;
            };
            e.follows_library = true;
            e.tx.clone()
        };
        if let Some(version) = position() {
            let _ = tx.send(LinkCommand::LibraryVersion { version });
        }
    }

    /// Tell every device the library moved: where to, for a link that follows
    /// it. One that does not is told to sync, and one that is away finds that
    /// waiting and is woken for it, but only where a page would show the
    /// difference: the rest reaches them with the next change that does.
    pub(super) fn library_moved(&self, moved: &Moved) {
        let sync = LinkCommand::Sync { full: false };
        for e in self.entries.lock().iter() {
            if e.follows_library {
                let _ = e.tx.send(LinkCommand::LibraryVersion {
                    version: moved.version.clone(),
                });
            } else if moved.shown {
                let _ = e.tx.send(sync.clone());
            }
        }
        if moved.shown {
            wake_when_quiet(self.queue_for_absent(None, &sync));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::drain;
    use super::*;

    fn version(v: &str) -> LinkCommand {
        LinkCommand::LibraryVersion { version: v.into() }
    }

    #[test]
    fn a_link_that_follows_is_told_where_the_library_is_and_others_to_sync() {
        let reg = Registry::default();
        let (new_tx, mut new) = LinkTx::channel();
        let (old_tx, mut old) = LinkTx::channel();
        let (id, _) = reg.register("j", "phone", "ios", "dev-new", new_tx, false, false);
        reg.register("j", "mac", "macos", "dev-old", old_tx, false, false);
        drain(&mut new);
        drain(&mut old);

        reg.follow_library(&id, || Some("at-1".into()));
        assert_eq!(drain(&mut new), [version("at-1")], "as it links");
        assert_eq!(drain(&mut old), []);

        let moved = |v: &str, shown| Moved {
            version: v.into(),
            shown,
        };
        reg.library_moved(&moved("at-2", true));
        assert_eq!(drain(&mut new), [version("at-2")]);
        assert_eq!(drain(&mut old), [LinkCommand::Sync { full: false }]);

        reg.library_moved(&moved("at-3", false));
        assert_eq!(drain(&mut new), [version("at-3")]);
        assert_eq!(drain(&mut old), [], "nothing a page there would show");
    }

    /// A change made while a link is being told where the library is reaches
    /// it: the link is following by the time the position is read.
    #[test]
    fn a_change_as_a_device_links_is_not_lost() {
        let reg = Registry::default();
        let (tx, mut rx) = LinkTx::channel();
        let (id, _) = reg.register("j", "phone", "ios", "dev", tx, false, false);
        drain(&mut rx);
        reg.follow_library(&id, || {
            let read = Some("at-1".into());
            reg.library_moved(&Moved {
                version: "at-2".into(),
                shown: true,
            });
            read
        });
        assert!(drain(&mut rx).contains(&version("at-2")));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn devices_are_told_once_writes_settle_and_only_if_the_library_moved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("koan.db");
        let db = koan_core::db::connection::Database::open(&path).unwrap();
        koan_core::db::schema::create_tables(&db.conn).unwrap();
        let add = |name: &str| {
            db.conn
                .execute("INSERT INTO artists (name, uid) VALUES (?1, ?1)", [name])
                .unwrap();
        };
        let (tx, mut told) = tokio::sync::mpsc::unbounded_channel();
        let stop = CancellationToken::new();
        let following = tokio::spawn(follow(
            Arc::new(Pool::new(path)),
            stop.clone(),
            Duration::from_millis(200),
            move |moved| {
                let _ = tx.send(moved);
            },
        ));
        tokio::time::sleep(Duration::from_millis(200)).await;

        // Other tests ring it too, and none of them writes here.
        queries::library_written();
        let nothing = tokio::time::timeout(Duration::from_millis(600), told.recv()).await;
        assert!(nothing.is_err(), "nothing here moved: {nothing:?}");

        for name in ["One", "Two", "Three"] {
            add(name);
            queries::library_written();
        }
        let moved = tokio::time::timeout(Duration::from_secs(10), told.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(moved.shown);
        let now = queries::latest_change(&db.conn).unwrap();
        assert_eq!(moved.version, crate::subsonic::koan::library_version(&now));

        db.conn
            .execute("UPDATE artists SET mbid = 'm'", [])
            .unwrap();
        queries::library_written();
        let moved = tokio::time::timeout(Duration::from_secs(10), told.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(!moved.shown, "only an artist's own row says it");

        stop.cancel();
        tokio::time::timeout(Duration::from_secs(10), following)
            .await
            .unwrap()
            .unwrap();
    }
}
