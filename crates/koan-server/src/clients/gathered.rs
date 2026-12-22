//! Telling devices how far the server has got in what it gathers about artists
//! and albums (`koan_core::db::queries::gathered`), as `library` does of the
//! library: a position alone, from which a device asks for what follows its own.

use std::sync::Arc;
use std::time::Duration;

use koan_core::db::pool::Pool;
use koan_core::db::queries::gathered::gathered_position;
use tokio_util::sync::CancellationToken;

use super::*;

/// How often devices are told while nobody waits on what is stored. Reading a
/// library for the first time stores something every second for hours.
const EVERY: Duration = Duration::from_secs(60);

pub(crate) fn gathered_version(pool: &Pool) -> Option<String> {
    let db = pool.get().ok()?;
    Some(gathered_position(&db.conn).ok()??.to_string())
}

/// Tell this server's devices as more is gathered, until `stop`.
pub async fn follow_gathered(pool: Arc<Pool>, stop: CancellationToken) {
    let mut written = koan_core::signal::gathered_written().subscribe();
    let mut awaited = koan_core::signal::gathered_awaited().subscribe();
    let mut last = None;
    loop {
        tokio::select! {
            _ = stop.cancelled() => return,
            rung = written.changed() => if rung.is_err() { return },
        }
        tokio::select! {
            _ = stop.cancelled() => return,
            _ = awaited.changed() => {}
            _ = tokio::time::sleep(EVERY) => {}
        }
        // Read after both are marked seen, so a write from here on rings.
        written.mark_unchanged();
        let pool = pool.clone();
        let now = tokio::task::spawn_blocking(move || gathered_version(&pool)).await;
        if let Ok(Some(now)) = now
            && last.as_ref() != Some(&now)
        {
            registry().gathered_moved(&now);
            last = Some(now);
        }
    }
}

impl Registry {
    /// Tell the link `id` how far this has got from now on, and first where
    /// `position` finds it now: marked as following before that is read, so
    /// nothing falls between.
    pub fn follow_gathered(&self, id: &str, position: impl FnOnce() -> Option<String>) {
        let tx = {
            let mut entries = self.entries.lock();
            let Some(e) = entries.iter_mut().find(|e| e.info.id == id) else {
                return;
            };
            e.follows_gathered = true;
            e.tx.clone()
        };
        if let Some(version) = position() {
            let _ = tx.send(LinkCommand::GatheredVersion { version });
        }
    }

    /// A device that is away is not woken: it is told as it links.
    fn gathered_moved(&self, version: &str) {
        for e in self.entries.lock().iter().filter(|e| e.follows_gathered) {
            let _ = e.tx.send(LinkCommand::GatheredVersion {
                version: version.to_owned(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::drain;
    use super::*;

    #[test]
    fn only_a_link_that_follows_is_told_how_far_it_has_got() {
        let reg = Registry::default();
        let (new_tx, mut new) = LinkTx::channel();
        let (old_tx, mut old) = LinkTx::channel();
        let (id, _) = reg.register("j", "phone", "ios", "dev-new", new_tx, false, false);
        reg.register("j", "mac", "macos", "dev-old", old_tx, false, false);
        drain(&mut new);
        drain(&mut old);
        let version = |v: &str| LinkCommand::GatheredVersion { version: v.into() };
        // One that changes as the device links is told of too.
        reg.follow_gathered(&id, || {
            reg.gathered_moved("2:a");
            Some("1:a".into())
        });
        assert_eq!(drain(&mut new), [version("2:a"), version("1:a")]);
        reg.gathered_moved("3:a");
        assert_eq!(drain(&mut new), [version("3:a")]);
        assert_eq!(drain(&mut old), []);
    }
}
