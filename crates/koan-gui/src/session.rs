//! Keeping the session saved, so an unclean exit costs a few seconds rather
//! than the queue.
//!
//! What moves the session is written as it moves: the moment playback stops,
//! a seek, a track boundary, a stall (each a fresh playhead anchor), a queue
//! edit. Between those the playhead only counts on, so while the music plays
//! it is written again once every `HEARTBEAT`, which is all an unclean exit
//! can lose. A stopped koan sets no timer, and a playing one wakes for this
//! once in a while rather than every second: on a phone playing for hours
//! with its screen locked, that is a write and a wake of the main thread
//! saved every second.

use std::time::Duration;

use koan_kit::app::*;

use crate::engine::engine;
use crate::mirror::{Mirror, Playhead, Queue};

/// How often the position is written while the music plays and nothing else
/// moved the session.
const HEARTBEAT: Duration = Duration::from_secs(30);

/// How long a queue edited while the music plays waits to be written, so a
/// run of edits (a drag here, an album there) is one write of the queue.
const EDIT_SETTLE: Duration = Duration::from_secs(1);

pub struct Session {
    playhead: Entity<Playhead>,
    queue: Entity<Queue>,
    /// The queue version last written whole: at first the one in the mirror
    /// when saving starts, which is the queue just restored.
    saved_version: u64,
    /// The version a whole write is under way for, so the notifications that
    /// arrive meanwhile do not start the same write again.
    writing: Option<u64>,
    /// Where the playhead was, to the second, when last written.
    saved_second: Option<u64>,
    playing: bool,
    autosave: Option<Task<()>>,
    /// A queue edited while playing, waiting out `EDIT_SETTLE`.
    edited: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

/// Holds the session's entity for the life of the app.
struct Kept(Entity<Session>);

impl Global for Kept {}

impl Session {
    /// The window lost focus: written now if anything moved since the last
    /// write (a seek while paused, say), so a koan that is force quit next
    /// loses nothing.
    pub fn save_if_changed(cx: &mut App) {
        let Some(Kept(session)) = cx.try_global::<Kept>() else {
            return;
        };
        session.clone().update(cx, |session, cx| {
            let version = session.queue.read(cx).version;
            if session.saved_version != version || session.saved_second != Some(session.second(cx))
            {
                session.save(cx);
            }
        });
    }

    fn second(&self, cx: &App) -> u64 {
        self.playhead
            .read(cx)
            .at(std::time::Instant::now(), u64::MAX)
            / 1000
    }

    pub fn follow(cx: &mut App) {
        let mirror = cx.global::<Mirror>().clone();
        // The queue already in the mirror is the one restored from the last
        // save; it is adopted as written.
        let saved_version = mirror.queue.read(cx).version;
        let session = cx.new(|cx| Self {
            _subscriptions: [
                cx.observe(&mirror.playhead, |this: &mut Session, _, cx| {
                    this.playhead_moved(cx)
                }),
                cx.observe(&mirror.queue, |this: &mut Session, _, cx| {
                    this.queue_moved(cx)
                }),
            ],
            playhead: mirror.playhead,
            queue: mirror.queue,
            saved_version,
            writing: None,
            saved_second: None,
            playing: false,
            autosave: None,
            edited: None,
        });
        // Playing already when the window opens: start keeping it saved.
        session.update(cx, |session, cx| session.playhead_moved(cx));
        cx.set_global(Kept(session));
    }

    /// A playhead anchor arrived: playback started or stopped, or, while it
    /// plays, the playhead went somewhere counting on would not have taken
    /// it (a seek, the next track, a stall). Each is written now.
    fn playhead_moved(&mut self, cx: &mut Context<Self>) {
        let playing = self.playhead.read(cx).playing;
        if playing == self.playing {
            if playing && self.saved_second != Some(self.second(cx)) {
                self.save(cx);
            }
            return;
        }
        self.playing = playing;
        if playing {
            self.autosave = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(HEARTBEAT).await;
                    if this.update(cx, |this, cx| this.save(cx)).is_err() {
                        return;
                    }
                }
            }));
        } else {
            self.autosave = None;
        }
        self.save(cx);
    }

    /// The queue was sent whole, which an edit does: written now when
    /// nothing plays, and a moment after the last of a run of edits while it
    /// plays, rather than waiting for the heartbeat.
    fn queue_moved(&mut self, cx: &mut Context<Self>) {
        let version = self.queue.read(cx).version;
        if self.saved_version == version || self.writing == Some(version) {
            return;
        }
        if !self.playing {
            self.save(cx);
            return;
        }
        // Timed from the first edit of a run, not the last notification: a
        // patch of a row's status arriving meanwhile must not keep putting
        // the write off.
        if self.edited.is_some() {
            return;
        }
        self.edited = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(EDIT_SETTLE).await;
            this.update(cx, |this, cx| {
                this.edited = None;
                this.save(cx);
            })
            .ok();
        }));
    }

    /// The version is marked written only once the write succeeds, so a
    /// failed one is tried again by the next save.
    fn save(&mut self, cx: &mut Context<Self>) {
        let version = self.queue.read(cx).version;
        let whole = self.saved_version != version && self.writing != Some(version);
        if whole {
            self.writing = Some(version);
        }
        self.saved_second = Some(self.second(cx));
        let engine = engine(cx);
        cx.spawn(async move |this, cx| {
            let written = if whole {
                engine.save_session().await
            } else {
                engine.save_position().await
            };
            if whole {
                // Only this save's own marks: a newer whole save started
                // meanwhile keeps its own, and versions only move forward.
                this.update(cx, |this, _| {
                    if this.writing == Some(version) {
                        this.writing = None;
                    }
                    if written.is_ok() && version > this.saved_version {
                        this.saved_version = version;
                    }
                })
                .ok();
            }
            if let Err(e) = written {
                log::warn!("session: not saved: {e}");
            }
        })
        .detach();
    }
}
