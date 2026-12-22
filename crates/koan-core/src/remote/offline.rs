//! Whether this device is offline: told to be, or cut off from its server.
//!
//! Offline narrows what the library offers to what can play here, so a phone
//! underground shows the music it has rather than a library that fails on
//! every tap. It is on while the person has turned it on, and, on iOS, while
//! the link to the server has been down for `GRACE` with the app awake. The
//! link is dropped every time iOS suspends the app, so a link that is down
//! only counts while the app is in front. It lifts by itself when the link
//! comes back.
//!
//! A server that offers no link (Navidrome) gives no such signal, so only the
//! manual switch applies to it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How long the link may be down, with the app awake, before the device is
/// offline: long enough for a reconnect after a hand-off between networks.
pub const GRACE: Duration = Duration::from_secs(8);

static MANUAL: AtomicBool = AtomicBool::new(false);

/// Since when the link has been down with the app awake: from launch, from
/// the link dropping, or from the app waking with it down. `None` while it is
/// up.
fn down_since() -> &'static Mutex<Option<Instant>> {
    static DOWN: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();
    DOWN.get_or_init(|| {
        arm();
        Mutex::new(Some(Instant::now()))
    })
}

/// Look at the device again once `GRACE` has passed, which is when it may
/// become offline: a timer for that one moment, not a poll.
fn arm() {
    let _ = std::thread::Builder::new()
        .name("koan-offline".into())
        .spawn(|| {
            std::thread::sleep(GRACE);
            crate::remote::devices::touch();
        });
}

/// Turn offline mode on or off by hand.
pub fn set_manual(on: bool) {
    if MANUAL.swap(on, Ordering::AcqRel) != on {
        crate::remote::devices::touch();
    }
}

pub fn manual() -> bool {
    MANUAL.load(Ordering::Acquire)
}

/// The link to the server came up or went down.
pub fn link_changed(up: bool) {
    let came_back = {
        let mut down = down_since().lock().unwrap_or_else(|e| e.into_inner());
        let came_back = up && down.is_some();
        match (up, down.is_some()) {
            (true, true) => *down = None,
            (false, false) => {
                *down = Some(Instant::now());
                arm();
            }
            _ => {}
        }
        came_back
    };
    // A link up is the server answering: in reach again, and downloads
    // waiting out an outage try at once.
    if up {
        crate::helpers::server_answered();
    }
    // Back after being down: what failed meanwhile, and what is owed, is
    // fetched now.
    if came_back {
        crate::remote::queue::reconnected();
    }
}

/// The app came forward. Time spent suspended does not count towards the
/// grace: the link was hung up on purpose, and gets its chance to come back.
pub fn woke() {
    let mut down = down_since().lock().unwrap_or_else(|e| e.into_inner());
    if down.is_some() {
        *down = Some(Instant::now());
        arm();
    }
}

/// Whether the library is narrowed to what can play here.
pub fn active() -> bool {
    manual() || cut_off()
}

/// Whether a track not on this device cannot be fetched now: offline mode
/// is on, or the last try at the server met no route, no address or no
/// connection (`Outage::is_cut_off`). A server answering with an error is
/// not out of reach, and nor is a link merely hung up by iOS suspending the
/// app. Cleared by the server answering again: a download that gets through
/// (every track the player still wants is one, retried on the outage's
/// backoff), or the link coming back up (`link_changed`).
pub fn out_of_reach() -> bool {
    manual() || crate::helpers::server_cut_off()
}

/// Whether this device has lost its server: iOS and tvOS only, for now, with the app
/// awake and a server that keeps a link.
pub fn cut_off() -> bool {
    cfg!(any(target_os = "ios", target_os = "tvos")) && link_lost()
}

/// Whether the link to a server that keeps one has been down for `GRACE`
/// with the app awake, on any platform.
pub fn link_lost() -> bool {
    if !crate::quiet::awake() {
        return false;
    }
    let remote = &crate::config::Config::cached().remote;
    if !remote.enabled || remote.url.is_empty() {
        return false;
    }
    // A server known not to keep a link never reports one up.
    if crate::remote::profile::current().is_some_and(|p| !p.links()) {
        return false;
    }
    down_since()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some_and(|at| at.elapsed() >= GRACE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    /// A server that is not koan keeps no link, so having none is no sign of
    /// losing it, whether or not it could say what it offers.
    #[test]
    fn a_server_that_keeps_no_link_has_not_lost_it() {
        let _guard = crate::config::tests::PERSIST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        crate::config::set_config_dir(dir.path());
        let (url, _) = crate::remote::profile::tests::unread_list("navidrome", 503);
        Config::persist(|c| {
            c.remote.enabled = true;
            c.remote.url = url;
            c.remote.username = "mate".into();
            c.remote.api_key = "key".into();
        })
        .unwrap();
        let auth = crate::helpers::subsonic_auth(&Config::cached()).unwrap();
        *down_since().lock().unwrap() = Instant::now().checked_sub(GRACE);
        // Another test may put its own server's profile in the one slot.
        let lost = (0..5).all(|_| {
            crate::remote::profile::for_auth(&auth);
            link_lost()
        });
        assert!(!lost);
    }
}
