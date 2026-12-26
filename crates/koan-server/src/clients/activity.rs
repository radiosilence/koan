//! Live Activities: a device showing another's playback on its lock screen,
//! kept up to date by push as that device's state changes.
//!
//! What each phone shows is kept in the database: a phone iOS has suspended
//! cannot link to give its handle again, so a server that forgot it on
//! restarting would leave the lock screen as it was until the app is opened.

use super::outbox::ShownActivity;
use super::*;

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
    pub(super) sent: Option<koan_relay_client::ActivityState>,
}

impl Activity {
    /// `shown`, with nothing sent to it by this run of the server.
    pub(super) fn unsent(shown: ShownActivity) -> Self {
        Self {
            username: shown.username,
            watcher: shown.device,
            target: shown.target,
            handle: shown.handle,
            sent: None,
        }
    }
}

impl Registry {
    /// Where to push a Live Activity's updates: `watcher` shows `target`.
    /// `None` ends it.
    pub fn set_activity(&self, username: &str, watcher: &str, activity: Option<(String, String)>) {
        let shown = activity.map(|(handle, target)| ShownActivity {
            username: username.to_string(),
            device: watcher.to_string(),
            target,
            handle,
        });
        let saving = self.saving_activities.lock();
        {
            let mut activities = self.activities.lock();
            activities.retain(|a| !(a.username == username && a.watcher == watcher));
            activities.extend(shown.clone().map(Activity::unsent));
        }
        match &shown {
            Some(shown) => outbox::save_activity(shown),
            None => outbox::forget_activity(username, watcher, None),
        }
        drop(saving);
        if let Some(shown) = shown {
            self.update_activities(username, &shown.target);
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

    /// Send nothing more to the activities of `username`'s phones. One still
    /// signed in gives its handle again when it links.
    pub(super) fn end_activities(&self, username: &str) {
        let _saving = self.saving_activities.lock();
        self.activities.lock().retain(|a| a.username != username);
        outbox::forget_activities(username);
    }

    /// `state` did not reach the activity: the device's next report sends
    /// what it shows then, changed or not.
    fn activity_missed(&self, handle: &str, state: &koan_relay_client::ActivityState) {
        for a in self.activities.lock().iter_mut() {
            if a.handle == handle && a.sent.as_ref() == Some(state) {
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
        // A device shared with `username` is its owner's to look up, and the
        // owner's reports reach those it is shared with too.
        let owner = self
            .shared_owner(username, target)
            .unwrap_or_else(|| username.to_string());
        let watchers: Vec<String> = self
            .grants
            .lock()
            .iter()
            .filter(|g| g.owner == owner && g.device == target)
            .map(|g| g.grantee.clone())
            .chain(std::iter::once(owner.clone()))
            .collect();
        // Every report lands here, and most devices are shown by no activity:
        // the state, and the art in it, is worked out only for one that is.
        if !self
            .activities
            .lock()
            .iter()
            .any(|a| a.target == target && watchers.contains(&a.username))
        {
            return;
        }
        let Some(info) = self
            .list(Some(&owner))
            .into_iter()
            .find(|c| c.device == target)
        else {
            return;
        };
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
                due.push((a.handle.clone(), a.watcher.clone(), a.username.clone()));
            }
        }
        if due.is_empty() {
            return;
        }
        std::thread::spawn(move || {
            for (handle, watcher, username) in due {
                let push = crate::push::Push::Activity(state.clone());
                match pusher.send(&handle, &push) {
                    crate::push::Outcome::Sent => {}
                    crate::push::Outcome::Gone => {
                        log::info!("push: a Live Activity on {watcher} has ended");
                        registry().activity_ended(&username, &watcher, &handle);
                    }
                    crate::push::Outcome::Failed(e) => {
                        log::warn!("push: Live Activity on {watcher}: {e}");
                        registry().activity_missed(&handle, &state);
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn handles(registry: &Registry) -> Vec<String> {
        let activities = registry.activities.lock();
        activities.iter().map(|a| a.handle.clone()).collect()
    }

    /// iOS replaces an activity's token as it runs, and Apple's answer about
    /// the old one can come after the phone has given the new.
    #[test]
    fn an_old_handle_ending_leaves_the_new_one() {
        let registry = Registry::default();
        let show = |handle: &str| {
            registry.set_activity("j", "phone", Some((handle.into(), "mac".into())));
        };
        show("old");
        show("new");
        registry.activity_ended("j", "phone", "old");
        assert_eq!(handles(&registry), ["new"]);
        registry.activity_ended("j", "phone", "new");
        assert!(handles(&registry).is_empty());
    }

    #[test]
    fn an_account_disconnected_is_told_nothing_more() {
        let registry = Registry::default();
        for user in ["j", "k"] {
            registry.set_activity(user, "phone", Some((user.into(), "mac".into())));
        }
        registry.disconnect("j");
        assert_eq!(handles(&registry), ["k"]);
    }

    #[test]
    fn an_update_that_failed_is_sent_again() {
        let state = |title: &str| koan_relay_client::ActivityState {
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
        };
        let registry = Registry::default();
        registry.set_activity("j", "phone", Some(("h".into(), "mac".into())));
        let sent = |registry: &Registry| registry.activities.lock()[0].sent.clone();
        registry.activities.lock()[0].sent = Some(state("second"));
        registry.activity_missed("h", &state("first"));
        assert_eq!(sent(&registry), Some(state("second")), "one sent since");
        registry.activity_missed("h", &state("second"));
        assert_eq!(sent(&registry), None);
    }
}
