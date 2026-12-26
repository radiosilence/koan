//! What koan may do that nobody asked it to.
//!
//! A phone app in the background runs nothing on its own account: no link to
//! the server, no nearby browse or dial, no sync, no rescans. Each waits here
//! and catches up when the app comes forward. Controlling another device lifts
//! that, since the Live Activity follows it. A push lifts the link alone
//! (`may_link`): it holds the app awake while the link takes what the server
//! kept for it, and nothing else that was waiting starts up for those seconds
//! only to be cut off again — no browse, no dials, no covers or artists
//! fetched ahead, no downloads restarted.
//!
//! Being found is passive — the system answers for the advert, and a listener
//! waiting in `accept` costs nothing until someone connects — so a phone
//! playing in the background stays listed and controllable. Paused in the
//! background, it is not there at all.
//!
//! Only an app that says it went to the background is ever quiet; the Mac and
//! the CLI never do.

use parking_lot::{Condvar, Mutex};

struct State {
    background: bool,
    playing: bool,
    holds: u32,
    /// What was last acted on, so each edge acts once.
    applied: Applied,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Applied {
    awake: bool,
    link: bool,
    findable: bool,
}

static STATE: Mutex<State> = Mutex::new(State {
    background: false,
    playing: false,
    holds: 0,
    applied: Applied {
        awake: true,
        link: true,
        findable: true,
    },
});
static CHANGED: Condvar = Condvar::new();
/// Held while an edge is acted on, so two changes in quick succession act in
/// the order they were made.
static APPLYING: Mutex<()> = Mutex::new(());

fn is_awake(s: &State) -> bool {
    !s.background || crate::remote::devices::target().is_some()
}

fn is_linkable(s: &State) -> bool {
    is_awake(s) || s.holds > 0
}

fn is_findable(s: &State) -> bool {
    is_awake(s) || s.playing
}

/// Whether work nobody asked for may run now.
pub fn awake() -> bool {
    is_awake(&STATE.lock())
}

/// Whether the link to the server may be up: whenever the app is awake, and
/// while a push holds it awake to take what the server kept.
pub fn may_link() -> bool {
    is_linkable(&STATE.lock())
}

/// Whether this device should listen and advertise itself on the network.
pub fn findable() -> bool {
    is_findable(&STATE.lock())
}

/// Block until work nobody asked for may run.
pub fn wait_until_awake() {
    let mut s = STATE.lock();
    while !is_awake(&s) {
        CHANGED.wait(&mut s);
    }
}

/// Block until the link may be up.
pub fn wait_until_linkable() {
    let mut s = STATE.lock();
    while !is_linkable(&s) {
        CHANGED.wait(&mut s);
    }
}

/// The app went to the background, or came back.
pub fn set_background(background: bool) {
    update(|s| s.background = background);
}

/// Playback started or stopped, as the app sees it.
pub fn set_playing(playing: bool) {
    update(|s| s.playing = playing);
}

/// Stay awake until `release`: a push, for as long as iOS lets it run.
pub fn hold() {
    update(|s| s.holds += 1);
}

pub fn release() {
    update(|s| s.holds = s.holds.saturating_sub(1));
}

/// Something read outside this module changed: the device controlled.
pub fn reapply() {
    update(|_| ());
}

fn update(f: impl FnOnce(&mut State)) {
    let _applying = APPLYING.lock();
    let (before, now) = {
        let mut s = STATE.lock();
        f(&mut s);
        let now = Applied {
            awake: is_awake(&s),
            link: is_linkable(&s),
            findable: is_findable(&s),
        };
        CHANGED.notify_all();
        (std::mem::replace(&mut s.applied, now), now)
    };
    if before.findable != now.findable {
        crate::remote::nearby::reconfigure();
    }
    if before.awake != now.awake {
        // Background cover work waiting for a slot stops as the app goes
        // quiet.
        crate::remote::client::wake_cover_waiters();
        if now.awake {
            log::info!("quiet: awake");
            crate::remote::offline::woke();
            // The system may have cleared the cache while the app slept.
            crate::helpers::check_downloads_on_disk();
            // Suspension cut every transfer short: what failed for it, and
            // what was asked for and never arrived, is fetched now.
            crate::remote::queue::reconnected();
            crate::remote::nearby::wake();
            crate::remote::devices::resume();
            // Announcements went unheard while the app was suspended, and it
            // may be on another network.
            crate::upnp::discovery::search_again();
            crate::upnp::session::check_open();
        } else {
            log::info!("quiet: nothing runs until asked");
            crate::remote::nearby::suspend();
        }
    }
    if before.link != now.link && !now.link {
        crate::remote::link::hang_up();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(background: bool, playing: bool, holds: u32) -> State {
        State {
            background,
            playing,
            holds,
            applied: Applied {
                awake: true,
                link: true,
                findable: true,
            },
        }
    }

    #[test]
    fn in_front_everything_runs() {
        let s = state(false, false, 0);
        assert!(is_awake(&s) && is_findable(&s));
    }

    #[test]
    fn playing_in_the_background_is_found_but_runs_nothing() {
        let s = state(true, true, 0);
        assert!(!is_awake(&s));
        assert!(is_findable(&s));
    }

    #[test]
    fn paused_in_the_background_is_not_there() {
        let s = state(true, false, 0);
        assert!(!is_awake(&s) && !is_findable(&s));
    }

    #[test]
    fn a_push_lets_the_link_up_and_nothing_else() {
        let s = state(true, false, 1);
        assert!(is_linkable(&s));
        assert!(!is_awake(&s), "work nobody asked for waits for the app");
        assert!(!is_findable(&s), "paused, it is still not there");
    }

    #[test]
    fn the_link_follows_the_app_without_a_push() {
        assert!(is_linkable(&state(false, false, 0)));
        assert!(!is_linkable(&state(true, true, 0)));
    }
}
