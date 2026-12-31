//! Live Activities: a device showing another's playback on its lock screen,
//! kept up to date by push as that device's state changes.
//!
//! What each phone shows is kept in the database: a phone iOS has suspended
//! cannot link to give its handle again, so a server that forgot it on
//! restarting would leave the lock screen as it was until the app is opened.

use std::time::Duration;

use koan_relay_client::ActivityState;

use super::outbox::ShownActivity;
use super::*;
use crate::push::{Outcome, Push};

/// A Live Activity on a phone showing another device, and where to push its
/// updates.
pub(super) struct Activity {
    pub(super) username: String,
    /// The phone showing it.
    pub(super) watcher: String,
    /// The device it shows.
    pub(super) target: String,
    /// The relay's handle for the activity.
    pub(super) handle: String,
    /// What it was last sent, so only a change goes out: Apple budgets these.
    pub(super) sent: Option<ActivityState>,
    /// It is in the database, and goes when its row does. One a device signed
    /// in by password shows lasts only as long as the server runs.
    pub(super) kept: bool,
}

/// An update on its way to an activity.
struct Due {
    handle: String,
    watcher: String,
    username: String,
}

/// How long after an update fails it is tried again, each time. The device
/// shown reports only what changes, so nothing else would send it.
const RETRY_AFTER: [Duration; 3] = [
    Duration::from_secs(5),
    Duration::from_secs(20),
    Duration::from_secs(60),
];

impl Activity {
    /// `shown`, with nothing sent to it by this run of the server.
    pub(super) fn unsent(shown: ShownActivity, kept: bool) -> Self {
        Self {
            username: shown.username,
            watcher: shown.device,
            target: shown.target,
            handle: shown.handle,
            sent: None,
            kept,
        }
    }
}

impl Registry {
    /// Where to push updates of the Live Activity on the phone at the end of
    /// `link`: its handle, and the device it shows. `None` ends it.
    pub fn set_activity(&self, link: &str, activity: Option<(String, String)>) {
        let saving = self.saving_activities.lock();
        // A link closed since it sent this may be of a phone signed out, whose
        // activities have been ended.
        let phone = |e: &Entry| (e.info.username.clone(), e.device.clone());
        let phone = {
            let entries = self.entries.lock();
            entries.iter().find(|e| e.info.id == link).map(phone)
        };
        let Some((username, device)) = phone else {
            return;
        };
        let shown = activity.map(|(handle, target)| ShownActivity {
            username: username.clone(),
            device: device.clone(),
            target,
            handle,
        });
        let kept = match &shown {
            Some(shown) => outbox::save_activity(shown),
            None => {
                outbox::forget_activity(&username, &device, None);
                false
            }
        };
        {
            let mut activities = self.activities.lock();
            activities.retain(|a| !(a.username == username && a.watcher == device));
            activities.extend(shown.clone().map(|shown| Activity::unsent(shown, kept)));
        }
        drop(saving);
        if let Some(shown) = shown {
            self.update_activities(&username, &shown.target);
        }
    }

    /// The activity reached by `handle` has ended. One the phone has shown
    /// since, or the same one under the token iOS replaced it with, stays.
    fn activity_ended(&self, username: &str, watcher: &str, handle: &str) {
        let _saving = self.saving_activities.lock();
        self.activities
            .lock()
            .retain(|a| !(a.username == username && a.watcher == watcher && a.handle == handle));
        outbox::forget_activity(username, watcher, Some(handle));
    }

    /// Send nothing more to the activity on `username`'s `device`, or on any of
    /// its devices. One still signed in gives its handle again when it links.
    pub(super) fn end_activities(&self, username: &str, device: Option<&str>) {
        let _saving = self.saving_activities.lock();
        self.activities
            .lock()
            .retain(|a| a.username != username || device.is_some_and(|d| a.watcher != d));
        match device {
            Some(device) => outbox::forget_activity(username, device, None),
            None => outbox::forget_activities(username),
        }
    }

    /// Drop each activity whose row has gone from the database, with its
    /// device or with the key that signed the device in.
    pub fn drop_unkept_activities(&self) {
        let _saving = self.saving_activities.lock();
        if let Some(rows) = outbox::activities() {
            self.keep_activities(&rows);
        }
    }

    fn keep_activities(&self, rows: &[ShownActivity]) {
        self.activities.lock().retain(|a| {
            !a.kept
                || rows.iter().any(|r| {
                    r.handle == a.handle && r.device == a.watcher && r.username == a.username
                })
        });
    }

    /// Send `state` to each of `due` with `send`, trying one that fails again
    /// after each of `waits` unless it has been sent something newer. One that
    /// never got it is sent what the device's next report says, changed or not.
    fn update_each(
        &self,
        mut due: Vec<Due>,
        state: &ActivityState,
        waits: &[Duration],
        send: impl Fn(&str) -> Outcome,
    ) {
        let mut waits = waits.iter();
        loop {
            due.retain(|d| match send(&d.handle) {
                Outcome::Sent => false,
                Outcome::Gone => {
                    log::info!("push: a Live Activity on {} has ended", d.watcher);
                    self.activity_ended(&d.username, &d.watcher, &d.handle);
                    false
                }
                Outcome::Failed(e) => {
                    log::warn!("push: Live Activity on {}: {e}", d.watcher);
                    true
                }
            });
            if due.is_empty() {
                return;
            }
            let Some(wait) = waits.next() else { break };
            std::thread::sleep(*wait);
            let activities = self.activities.lock();
            due.retain(|d| {
                activities
                    .iter()
                    .any(|a| a.handle == d.handle && a.sent.as_ref() == Some(state))
            });
        }
        for a in self.activities.lock().iter_mut() {
            if a.sent.as_ref() == Some(state) && due.iter().any(|d| d.handle == a.handle) {
                a.sent = None;
            }
        }
    }

    /// Push `target`'s state to every Live Activity showing it, where it has
    /// changed in a way the activity shows.
    pub(super) fn update_activities(&self, username: &str, target: &str) {
        let Some(pusher) = crate::push::pusher() else {
            return;
        };
        let Some((due, state)) = self.due(username, target) else {
            return;
        };
        std::thread::spawn(move || {
            registry().update_each(due, &state, &RETRY_AFTER, |handle| {
                pusher.send(handle, &Push::Activity(state.clone()))
            });
        });
    }

    /// The activities to be sent `target`'s state, marked as sent it, and the
    /// state.
    fn due(&self, username: &str, target: &str) -> Option<(Vec<Due>, ActivityState)> {
        // A device shared with `username` is its owner's to look up, and the
        // owner's reports reach those it is shared with too.
        let owner = self
            .shared_owner(username, target)
            .unwrap_or_else(|| username.to_string());
        let mut watchers = self.grantees_of(&owner, target);
        watchers.push(owner.clone());
        // Every report lands here, and most devices are shown by no activity:
        // the state, and the art in it, is worked out only for one that is.
        if !self
            .activities
            .lock()
            .iter()
            .any(|a| a.target == target && watchers.contains(&a.username))
        {
            return None;
        }
        // One whose own device has this id is shown that one.
        watchers.retain(|w| *w == owner || !self.owns(w, target));
        let info = self
            .list(Some(&owner))
            .into_iter()
            .find(|c| c.device == target)?;
        let state = crate::push::activity_state(&info);
        let mut due = Vec::new();
        for a in self.activities.lock().iter_mut() {
            if watchers.contains(&a.username)
                && a.target == target
                && a.sent
                    .as_ref()
                    .is_none_or(|s| crate::push::differs(&state, s))
            {
                a.sent = Some(state.clone());
                due.push(Due {
                    handle: a.handle.clone(),
                    watcher: a.watcher.clone(),
                    username: a.username.clone(),
                });
            }
        }
        (!due.is_empty()).then_some((due, state))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// A registry with `user`'s phone linked, and the link's id.
    fn linked(registry: &Registry, user: &str) -> String {
        let (tx, _rx) = LinkTx::channel();
        let phone = format!("{user}-phone");
        let (id, _) = registry.register(user, "phone", "ios", &phone, tx, false, false);
        id
    }

    fn handles(registry: &Registry) -> Vec<String> {
        let activities = registry.activities.lock();
        activities.iter().map(|a| a.handle.clone()).collect()
    }

    fn state(title: &str) -> ActivityState {
        ActivityState {
            device: "Desk".into(),
            linked: true,
            title: Some(title.into()),
            artist: None,
            album: None,
            playing: true,
            position_ms: 0,
            duration_ms: 1,
            at: 0.0,
            art: None,
        }
    }

    /// iOS replaces an activity's token as it runs, and Apple's answer about
    /// the old one can come after the phone has given the new.
    #[test]
    fn an_old_handle_ending_leaves_the_new_one() {
        let registry = Registry::default();
        let link = linked(&registry, "j");
        for handle in ["old", "new"] {
            registry.set_activity(&link, Some((handle.into(), "mac".into())));
        }
        registry.activity_ended("j", "j-phone", "old");
        assert_eq!(handles(&registry), ["new"]);
        registry.activity_ended("j", "j-phone", "new");
        assert!(handles(&registry).is_empty());
    }

    #[test]
    fn an_account_disconnected_is_told_nothing_more() {
        let registry = Registry::default();
        let links = ["j", "k"].map(|user| {
            let link = linked(&registry, user);
            registry.set_activity(&link, Some((user.into(), "mac".into())));
            link
        });
        registry.disconnect("j");
        assert_eq!(handles(&registry), ["k"]);
        registry.set_activity(&links[0], Some(("j".into(), "mac".into())));
        assert_eq!(handles(&registry), ["k"], "sent before the link closed");
    }

    #[test]
    fn a_forgotten_phone_is_told_nothing_more() {
        let registry = Registry::default();
        let link = linked(&registry, "j");
        registry.set_activity(&link, Some(("h".into(), "mac".into())));
        registry.unregister(&link);
        assert_eq!(handles(&registry), ["h"], "suspended, and still updated");
        registry.forget("j", "j-phone").unwrap();
        assert!(handles(&registry).is_empty());
    }

    #[test]
    fn an_activity_goes_with_its_row() {
        let registry = Registry::default();
        let shown = |device: &str| ShownActivity {
            username: "j".into(),
            device: device.into(),
            target: "mac".into(),
            handle: device.into(),
        };
        registry.activities.lock().extend([
            Activity::unsent(shown("signed-out"), true),
            Activity::unsent(shown("signed-in"), true),
            Activity::unsent(shown("by-password"), false),
        ]);
        registry.keep_activities(&[shown("signed-in")]);
        assert_eq!(handles(&registry), ["signed-in", "by-password"]);
    }

    /// `k` has linked a client under the id of `j`'s Mac, shared with `j`. The
    /// phone's lock screen shows the Mac, linked or away.
    #[test]
    fn an_activity_never_shows_another_accounts_device_under_the_id_of_an_own_one() {
        let dir = tempfile::tempdir().unwrap();
        outbox::use_test_db(dir.path());
        let registry = Registry::default();
        let link = |user: &str| {
            let (tx, _rx) = LinkTx::channel();
            let name = format!("{user}'s mac");
            registry.register(user, &name, "macos", "mac", tx, false, false)
        };
        link("k");
        registry.share("k", "mac", "j", true).unwrap();
        let phone = linked(&registry, "j");
        registry.set_activity(&phone, Some(("h".into(), "mac".into())));
        let shown = |username: &str| {
            registry.activities.lock()[0].sent = None;
            registry.due(username, "mac").map(|(_, state)| state.device)
        };
        assert_eq!(shown("k").as_deref(), Some("k's mac"));

        let (mac, _) = link("j");
        assert_eq!(shown("k"), None);
        assert_eq!(shown("j").as_deref(), Some("j's mac"));
        registry.unregister(&mac);
        assert_eq!(shown("k"), None, "away");
        assert_eq!(shown("j"), None);
    }

    /// The device shown says nothing more until something changes, so the
    /// update itself is tried again; but not over a newer one.
    #[test]
    fn an_update_that_failed_is_sent_again() {
        let registry = Registry::default();
        let link = linked(&registry, "j");
        registry.set_activity(&link, Some(("h".into(), "mac".into())));
        let show = |title: &str| registry.activities.lock()[0].sent = Some(state(title));
        let tries = |answers: Vec<Outcome>, meanwhile: Option<&str>| {
            show("first");
            let (answers, tried) = (RefCell::new(answers.into_iter()), RefCell::new(0));
            let due = vec![Due {
                handle: "h".into(),
                watcher: "j-phone".into(),
                username: "j".into(),
            }];
            registry.update_each(due, &state("first"), &[Duration::ZERO; 2], |_| {
                *tried.borrow_mut() += 1;
                if let Some(title) = meanwhile {
                    show(title);
                }
                answers.borrow_mut().next().unwrap()
            });
            (
                tried.into_inner(),
                registry.activities.lock()[0].sent.clone(),
            )
        };
        let failed = || Outcome::Failed("timed out".into());
        assert_eq!(
            tries(vec![failed(), Outcome::Sent], None),
            (2, Some(state("first")))
        );
        assert_eq!(
            tries(vec![failed()], Some("second")),
            (1, Some(state("second"))),
            "a newer one was sent"
        );
        assert_eq!(
            tries(vec![failed(), failed(), failed()], None),
            (3, None),
            "given up: the next report sends it"
        );
    }
}
