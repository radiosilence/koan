//! Transfers' progress as the app draws it.
//!
//! The availability marks and the seek bar take each running transfer as a
//! `Glide`: its share at the engine's last report and the rate its bytes
//! arrive at, fed from the mirror's transfer figures, so a ring or a seek bar
//! drawn from it fills smoothly between reports on the GPU with no frame
//! drawn and nothing read on a timer. A transfer that ends drops its glide,
//! which stops it.
//!
//! The downloads page's bars take the same glides (`bar`), and a record's
//! tile its own (`album_bar`): what of the record is here, with each of its
//! running transfers' shares added, so the tile's bar fills with the bytes
//! rather than a track at a time when the library next says so.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use koan_kit::app::*;
use koan_runtime::{EntryStatus, Transfer, TransferFigure, TransferState};

use crate::components::{Availability, Glide, ProgressGlides, ProgressReport, RingGlide};
use crate::mirror::Mirror;
use crate::theme::Hsla;

/// Each transfer's glides, by track.
pub struct Transfers {
    glides: HashMap<i64, ProgressGlides>,
    /// The tracks whose transfer is running, from the Transfers slice: a
    /// figure is kept for queued, finished and failed transfers too.
    running: HashSet<i64>,
    /// Each record's bar while its tracks arrive, by album.
    albums: HashMap<i64, AlbumBar>,
    /// The record each listed transfer's track is on, and the tracks whose
    /// transfer has finished.
    album_of: HashMap<i64, i64>,
    done: HashSet<i64>,
    /// The last figures, for a record's bar made between reports.
    figures: Vec<TransferFigure>,
    _figures: Subscription,
    _transfers: Subscription,
}

/// How far past its last report a transfer is reckoned: about the gap
/// between a healthy download's reports, which come some ten a second as
/// bytes land. One that stalls says nothing; past this its glides rest
/// where they reckoned, a fraction of a second's bytes ahead at most, and
/// stop presenting until the next report, which never draws them back.
const RECKONS: Duration = Duration::from_millis(400);

#[derive(Clone)]
struct TransfersHandle(Entity<Transfers>);

impl Global for TransfersHandle {}

/// After the mirror.
pub fn install(cx: &mut App) {
    let mirror = cx.global::<Mirror>().clone();
    let transfers = cx.new(|cx| {
        let mut transfers = Transfers {
            glides: HashMap::new(),
            running: HashSet::new(),
            albums: HashMap::new(),
            album_of: HashMap::new(),
            done: HashSet::new(),
            figures: Vec::new(),
            _figures: cx.observe(&mirror.figures, |this: &mut Transfers, figures, cx| {
                let figures = figures.read(cx).0.clone();
                this.take(&figures, cx)
            }),
            _transfers: cx.observe(&mirror.transfers, |this: &mut Transfers, list, cx| {
                let list = list.read(cx).0.clone();
                this.states(&list, cx)
            }),
        };
        let list = mirror.transfers.read(cx).0.clone();
        transfers.states(&list, cx);
        let figures = mirror.figures.read(cx).0.clone();
        transfers.take(&figures, cx);
        transfers
    });
    cx.set_global(TransfersHandle(transfers));
}

/// A ring's glide for `track`'s transfer in `color`, made now if
/// the engine has not reported it yet, so the row that shows it is fed from
/// its first report.
fn ring(track: i64, color: Hsla, cx: &mut App) -> Glide {
    let Some(handle) = cx.try_global::<TransfersHandle>().cloned() else {
        let unknown = Glide::new();
        unknown.set_unknown();
        return unknown;
    };
    handle.0.update(cx, |transfers, _| {
        transfers
            .glides
            .entry(track)
            .or_insert_with(|| ProgressGlides::new(RECKONS))
            .ring(color)
    })
}

/// A row's ring for `track`'s transfer, in whatever colour the mark draws.
fn ring_for(track: i64) -> RingGlide {
    Rc::new(move |color, cx| ring(track, color, cx))
}

/// The seek bar's glide for `track`'s transfer: only while it runs with a
/// size known and not all here.
pub fn reach(track: i64, cx: &App) -> Option<Glide> {
    let handle = cx.try_global::<TransfersHandle>()?;
    let transfers = handle.0.read(cx);
    let entry = transfers.glides.get(&track)?;
    let partial = entry.last().is_some_and(ProgressReport::partial);
    (transfers.running.contains(&track) && partial).then(|| entry.reach().clone())
}

/// The downloads page bar's glide for `track`'s transfer, fed from its
/// reports; a transfer not reported yet has an empty one until the page
/// draws again for its first report.
pub fn bar(track: i64, cx: &App) -> Glide {
    cx.try_global::<TransfersHandle>()
        .and_then(|handle| {
            handle
                .0
                .read(cx)
                .glides
                .get(&track)
                .map(|e| e.bar().clone())
        })
        .unwrap_or_default()
}

/// A record's tile bar while its tracks arrive: `have` of `total` tracks on
/// this device as the listing says, with every running transfer's share of
/// a track added. Made now if the record has none, fed from then on with
/// each report.
pub fn album_bar(album: i64, have: u32, total: u32, cx: &mut App) -> Option<Glide> {
    let handle = cx.try_global::<TransfersHandle>()?.clone();
    handle.0.update(cx, |transfers, _| {
        let done = &transfers.done;
        let album_of = &transfers.album_of;
        // A bar left from an earlier download whose tracks the listing now
        // counts starts afresh; one only between two tracks carries on.
        if transfers
            .albums
            .get(&album)
            .is_some_and(|bar| bar.idle && bar.caught_up(album, have, done, album_of))
        {
            transfers.albums.remove(&album);
        }
        let bar = transfers.albums.entry(album).or_insert_with(|| AlbumBar {
            glides: ProgressGlides::new(RECKONS),
            have,
            total,
            base: have,
            // Finished before the bar was made: the listing's `have` says
            // these, or soon will.
            counted: done
                .iter()
                .filter(|t| album_of.get(t) == Some(&album))
                .copied()
                .collect(),
            floor: 0.0,
            idle: false,
        });
        bar.idle = false;
        bar.have = have;
        bar.total = total;
        let report = bar.report(
            album,
            &transfers.figures,
            &transfers.running,
            &transfers.done,
            &transfers.album_of,
            Instant::now(),
        );
        bar.glides.take(report);
        Some(bar.glides.bar().clone())
    })
}

/// One record's bar.
struct AlbumBar {
    glides: ProgressGlides,
    /// The listing's count of its tracks here, and of all of them.
    have: u32,
    total: u32,
    /// `have` when the bar was made, and the tracks already finished then:
    /// those finishing since are counted here until the listing catches up.
    base: u32,
    counted: HashSet<i64>,
    /// The bar never goes back while it lives: a track finishing leaves the
    /// running shares a moment before the listing counts it.
    floor: f32,
    /// Nothing of the record is arriving now: between one track finishing
    /// and the next starting, or done.
    idle: bool,
}

impl AlbumBar {
    /// Tracks finished since the bar was made that the listing does not
    /// count yet.
    fn finished(&self, album: i64, done: &HashSet<i64>, album_of: &HashMap<i64, i64>) -> u32 {
        done.iter()
            .filter(|t| album_of.get(t) == Some(&album) && !self.counted.contains(t))
            .count() as u32
    }

    /// The listing counts every track finished since the bar was made.
    fn caught_up(
        &self,
        album: i64,
        have: u32,
        done: &HashSet<i64>,
        album_of: &HashMap<i64, i64>,
    ) -> bool {
        have >= self.base + self.finished(album, done, album_of)
    }

    fn report(
        &mut self,
        album: i64,
        figures: &[TransferFigure],
        running: &HashSet<i64>,
        done: &HashSet<i64>,
        album_of: &HashMap<i64, i64>,
        at: Instant,
    ) -> ProgressReport {
        let total = self.total.max(1) as f32;
        let finished = self.finished(album, done, album_of);
        let mut here = self.have.max(self.base + finished) as f32;
        let mut rate = 0.0;
        for f in figures {
            if running.contains(&f.track_id) && album_of.get(&f.track_id) == Some(&album) {
                here += f.progress.unwrap_or(0.0) as f32;
                if f.total_bytes > 0 {
                    rate += f.bytes_per_second as f32 / f.total_bytes as f32;
                }
            }
        }
        let share = (here / total).clamp(0.0, 1.0).max(self.floor);
        self.floor = share;
        ProgressReport {
            share: Some(share),
            rate: rate / total,
            at,
        }
    }
}

/// The entity to observe for transfers starting and ending.
pub fn entity(cx: &App) -> Option<Entity<Transfers>> {
    cx.try_global::<TransfersHandle>().map(|h| h.0.clone())
}

impl Transfers {
    /// A report of every transfer: each one's glides set from it, those that
    /// ended dropped. Notifies only when what the seek bar shows can change:
    /// a moving share reaches the screen through its glides, not a render.
    fn take(&mut self, figures: &[TransferFigure], cx: &mut Context<Self>) {
        let now = Instant::now();
        let mut changed = false;
        for figure in figures {
            changed |= self
                .glides
                .entry(figure.track_id)
                .or_insert_with(|| ProgressGlides::new(RECKONS))
                .take(report_of(figure, now));
        }
        self.figures = figures.to_vec();
        self.feed_albums(now);
        let running = &self.running;
        self.glides.retain(|track, entry| {
            // Reported and no longer, or made for a ring before any report
            // and not running now: either way nothing will feed it again.
            let ended = if entry.last().is_some() {
                !figures.iter().any(|f| f.track_id == *track)
            } else {
                !running.contains(track)
            };
            if ended {
                entry.end();
                changed = true;
            }
            !ended
        });
        if changed {
            cx.notify();
        }
    }

    /// Every record's bar, from the latest figures.
    fn feed_albums(&mut self, now: Instant) {
        let (figures, running, done, album_of) =
            (&self.figures, &self.running, &self.done, &self.album_of);
        for (album, bar) in self.albums.iter_mut().filter(|(_, bar)| !bar.idle) {
            let report = bar.report(*album, figures, running, done, album_of, now);
            bar.glides.take(report);
        }
    }

    /// Which transfers run, from the structural slice.
    fn states(&mut self, transfers: &[Transfer], cx: &mut Context<Self>) {
        self.album_of = transfers
            .iter()
            .filter_map(|t| Some((t.track_id, t.album_id?)))
            .collect();
        self.done = transfers
            .iter()
            .filter(|t| t.state == TransferState::Done)
            .map(|t| t.track_id)
            .collect();
        // A record with nothing arriving now: its bar stops where it stands
        // and is kept, since the next track may only not have started yet.
        let arriving: HashSet<i64> = transfers
            .iter()
            .filter(|t| matches!(t.state, TransferState::Queued | TransferState::Running))
            .filter_map(|t| t.album_id)
            .collect();
        for (album, bar) in &mut self.albums {
            if !arriving.contains(album) && !bar.idle {
                bar.idle = true;
                bar.glides.end();
            }
        }
        let running: HashSet<i64> = transfers
            .iter()
            .filter(|t| t.state == TransferState::Running)
            .map(|t| t.track_id)
            .collect();
        if running != self.running {
            // A ring made before its transfer's first report, for a transfer
            // that is not running now, is never fed: it stops turning and
            // goes.
            self.glides.retain(|track, entry| {
                let orphan = entry.last().is_none() && !running.contains(track);
                if orphan {
                    entry.end();
                }
                !orphan
            });
            self.running = running;
            cx.notify();
        }
    }
}

/// One report of a transfer: its share while its size is known, and the
/// rate it grows at.
fn report_of(figure: &TransferFigure, at: Instant) -> ProgressReport {
    let rate = if figure.total_bytes > 0 {
        figure.bytes_per_second as f32 / figure.total_bytes as f32
    } else {
        0.0
    };
    ProgressReport {
        share: figure.progress.map(|p| p as f32),
        rate,
        at,
    }
}

/// A row's mark, the one rule every list draws by: the track's transfer
/// while the store lists one, else where its file is. A transfer that has
/// finished means the file is here, from the moment it settles: the library
/// says so too a little later, and the store forgets a finished transfer
/// whose file is cleared or evicted.
///
/// With the server out of reach, a track whose file is not here is not on
/// this device, whether a download of it waits or not: nothing will arrive
/// until the server is back, and a mark saying it is on its way would be
/// read as the track being kept.
pub fn of_track(
    track: i64,
    on_server: bool,
    on_disk: bool,
    transfer: Option<TransferState>,
    out_of_reach: bool,
) -> Option<Availability> {
    match transfer {
        Some(TransferState::Running) => Some(Availability::Transferring(ring_for(track))),
        Some(TransferState::Done) => stored(on_server, true),
        _ if out_of_reach && !on_disk && on_server => Some(Availability::NotHere),
        Some(TransferState::Queued) => Some(Availability::Queued),
        Some(TransferState::Failed) => Some(Availability::Failed),
        None => stored(on_server, on_disk),
    }
}

/// A queue or playlist row's mark: `of_track`, except that a row the person
/// asked to play that is still waiting for its transfer to start shows it is
/// wanted, and one whose load failed with no transfer listed shows the
/// failure.
pub fn of_queue_row(
    status: EntryStatus,
    track: Option<i64>,
    on_server: bool,
    on_disk: bool,
    transfer: Option<TransferState>,
    out_of_reach: bool,
) -> Option<Availability> {
    let waiting = matches!(transfer, None | Some(TransferState::Queued));
    match (status, track) {
        (EntryStatus::PriorityPending, _) if waiting && !on_disk && !out_of_reach => {
            Some(Availability::Pending)
        }
        _ if out_of_reach
            && !on_disk
            && on_server
            && transfer != Some(TransferState::Running)
            && transfer != Some(TransferState::Done) =>
        {
            Some(Availability::NotHere)
        }
        (EntryStatus::Failed, _) if transfer.is_none() => Some(Availability::Failed),
        (_, Some(track)) => of_track(track, on_server, on_disk, transfer, out_of_reach),
        _ => stored(on_server, on_disk),
    }
}

/// `mark` for a saved track: the disks in place of the clouds. A solid disk
/// once its file is here, an empty one while it is owed (waiting its turn
/// included: only a transfer running or next draws a ring), a dotted one
/// while it is owed and the server is out of reach. Arriving, next and failed
/// are drawn as they were, and a track that is not saved keeps its mark.
pub fn saved(mark: Option<Availability>, saved: bool) -> Option<Availability> {
    if !saved {
        return mark;
    }
    match mark {
        Some(Availability::Stored {
            on_server: true,
            on_disk,
        }) => Some(Availability::Saved {
            on_disk,
            reachable: true,
        }),
        Some(Availability::Queued) => Some(Availability::Saved {
            on_disk: false,
            reachable: true,
        }),
        Some(Availability::NotHere) => Some(Availability::Saved {
            on_disk: false,
            reachable: false,
        }),
        mark => mark,
    }
}

fn stored(on_server: bool, on_disk: bool) -> Option<Availability> {
    (on_server || on_disk).then_some(Availability::Stored { on_server, on_disk })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored_here(mark: Option<Availability>) -> bool {
        matches!(
            mark,
            Some(
                Availability::Stored { on_disk: true, .. }
                    | Availability::Saved { on_disk: true, .. }
            )
        )
    }

    /// A record's bar is what is here plus each running track's share, a
    /// track finishing before the listing counts it is still counted, and
    /// the bar never goes back.
    #[test]
    fn a_records_bar_fills_with_its_running_tracks() {
        let mut bar = AlbumBar {
            glides: ProgressGlides::new(RECKONS),
            have: 2,
            total: 10,
            base: 2,
            counted: HashSet::new(),
            floor: 0.0,
            idle: false,
        };
        let album_of: HashMap<i64, i64> = [(1, 7), (2, 7), (3, 8)].into_iter().collect();
        let figure = |track_id, progress: f64| TransferFigure {
            track_id,
            progress: Some(progress),
            bytes_written: 0,
            total_bytes: 100,
            bytes_per_second: 10,
        };
        let running: HashSet<i64> = [1, 2, 3].into_iter().collect();
        let figures = [figure(1, 0.5), figure(2, 0.5), figure(3, 0.9)];
        let report = bar.report(
            7,
            &figures,
            &running,
            &HashSet::new(),
            &album_of,
            Instant::now(),
        );
        // Two here, two halves arriving; the other record's track is not ours.
        assert!((report.share.unwrap() - 0.3).abs() < 1e-6);
        assert!((report.rate - 0.02).abs() < 1e-6);
        // Track 1 finishes: no longer running, not yet in the listing.
        let running: HashSet<i64> = [2].into_iter().collect();
        let done: HashSet<i64> = [1].into_iter().collect();
        let report = bar.report(
            7,
            &[figure(2, 0.6)],
            &running,
            &done,
            &album_of,
            Instant::now(),
        );
        assert!((report.share.unwrap() - 0.36).abs() < 1e-6);
        // The listing catches up: counted once, not twice.
        bar.have = 3;
        let report = bar.report(
            7,
            &[figure(2, 0.6)],
            &running,
            &done,
            &album_of,
            Instant::now(),
        );
        assert!((report.share.unwrap() - 0.36).abs() < 1e-6);
        // A share reported lower holds where the bar stood.
        let report = bar.report(
            7,
            &[figure(2, 0.1)],
            &running,
            &done,
            &album_of,
            Instant::now(),
        );
        assert!((report.share.unwrap() - 0.36).abs() < 1e-6);
    }

    /// A finished transfer is the file here at once: no empty cloud while
    /// the library catches up.
    #[test]
    fn a_finished_transfer_is_on_this_device() {
        assert!(stored_here(of_track(
            1,
            true,
            false,
            Some(TransferState::Done),
            false,
        )));
        assert!(stored_here(of_queue_row(
            EntryStatus::Queued,
            Some(1),
            true,
            false,
            Some(TransferState::Done),
            false,
        )));
    }

    /// A running transfer is a ring whatever the row's load state: a track
    /// streaming while it downloads is ready to play and still arriving.
    #[test]
    fn a_running_transfer_is_a_ring_whatever_the_status() {
        for status in [
            EntryStatus::Playing,
            EntryStatus::Queued,
            EntryStatus::Downloading,
        ] {
            let mark = of_queue_row(
                status,
                Some(1),
                true,
                false,
                Some(TransferState::Running),
                false,
            );
            assert!(matches!(mark, Some(Availability::Transferring(_))));
        }
    }

    /// Waiting for its transfer to start, the track asked for shows it is
    /// wanted; on disk already, it does not.
    #[test]
    fn a_wanted_track_waits_only_while_it_is_not_here() {
        let waiting = of_queue_row(
            EntryStatus::PriorityPending,
            Some(1),
            true,
            false,
            None,
            false,
        );
        assert!(matches!(waiting, Some(Availability::Pending)));
        let here = of_queue_row(
            EntryStatus::PriorityPending,
            Some(1),
            true,
            true,
            None,
            false,
        );
        assert!(stored_here(here));
    }

    /// Out of reach, a track not here reads as not on this device, queued
    /// for download or not, so a queue of waiting downloads is never taken
    /// for a kept album; what is here, or arriving, reads as before.
    #[test]
    fn out_of_reach_a_track_not_here_is_not_on_this_device() {
        let not_here = |mark: Option<Availability>| matches!(mark, Some(Availability::NotHere));
        assert!(not_here(of_track(
            1,
            true,
            false,
            Some(TransferState::Queued),
            true
        )));
        assert!(not_here(of_track(1, true, false, None, true)));
        assert!(not_here(of_track(
            1,
            true,
            false,
            Some(TransferState::Failed),
            true
        )));
        for status in [EntryStatus::PriorityPending, EntryStatus::Failed] {
            assert!(not_here(of_queue_row(
                status,
                Some(1),
                true,
                false,
                None,
                true
            )));
        }
        assert!(stored_here(of_track(1, true, true, None, true)));
        assert!(stored_here(of_track(
            1,
            true,
            false,
            Some(TransferState::Done),
            true
        )));
        assert!(matches!(
            of_track(1, true, false, Some(TransferState::Running), true),
            Some(Availability::Transferring(_))
        ));
        assert!(matches!(
            of_track(1, true, false, Some(TransferState::Queued), false),
            Some(Availability::Queued)
        ));
    }

    /// The seek bar's reach while the playing track downloads again after
    /// its file was cleared: there while the transfer runs with a size,
    /// rising with each report of its bytes from where the new transfer
    /// stands, not where the last one finished, and gone once they are all
    /// here.
    #[koan_kit::app::test::test]
    fn the_reach_rises_while_bytes_arrive(cx: &mut koan_kit::app::test::TestAppContext) {
        let mirror = cx.update(|cx| {
            let mirror = Mirror::empty(cx);
            cx.set_global(mirror.clone());
            install(cx);
            mirror
        });
        let track = 7;
        let total = 40_000_000;
        let report = |written: u64, cx: &mut koan_kit::app::test::TestAppContext| {
            cx.update(|cx| {
                mirror.figures.update(cx, |slice, cx| {
                    slice.0 = vec![TransferFigure {
                        track_id: track,
                        progress: Some(written as f64 / total as f64),
                        bytes_written: written,
                        total_bytes: total,
                        bytes_per_second: 4_000_000,
                    }];
                    cx.notify();
                })
            });
            cx.run_until_parked_with_frame();
            cx.update(|cx| reach(track, cx).map(|glide| glide.drawn()))
        };
        cx.update(|cx| {
            mirror.transfers.update(cx, |slice, cx| {
                slice.0 = vec![Transfer {
                    track_id: track,
                    album_id: None,
                    artist_id: None,
                    title: "A track".into(),
                    artist: "An artist".into(),
                    artist_credit: Vec::new(),
                    album: String::new(),
                    state: TransferState::Running,
                    failure_reason: None,
                }];
                cx.notify();
            })
        });
        cx.run_until_parked_with_frame();
        // The track downloaded once already, and its file was cleared: the
        // finished transfer is still reported as the new one starts.
        assert_eq!(report(total, cx), None, "all here: no reach");
        let mut last = 0.0;
        for written in [4_000_000, 8_000_000, 12_000_000, 20_000_000] {
            let reached = report(written, cx).expect("a reach while the bytes arrive");
            let share = written as f32 / total as f32;
            assert!(
                reached > last && reached < share + 0.05,
                "the reach drawn at {reached} after {last}, its bytes at {share}"
            );
            last = reached;
        }
        assert_eq!(report(total, cx), None, "all here: no reach");
    }

    #[test]
    fn a_saved_track_draws_a_disk_for_each_state() {
        let disk = |mark, saved_: bool| match saved(mark, saved_) {
            Some(Availability::Saved { on_disk, reachable }) => Some((on_disk, reachable)),
            _ => None,
        };
        let here = of_track(1, true, true, None, false);
        assert_eq!(disk(here.clone(), true), Some((true, true)));
        assert!(stored_here(saved(here.clone(), true)));
        assert!(matches!(
            saved(here, false),
            Some(Availability::Stored {
                on_server: true,
                on_disk: true
            })
        ));
        // Owed, owed behind others, and owed with the server away.
        assert_eq!(
            disk(of_track(1, true, false, None, false), true),
            Some((false, true))
        );
        assert_eq!(
            disk(
                of_track(1, true, false, Some(TransferState::Queued), false),
                true
            ),
            Some((false, true))
        );
        assert_eq!(
            disk(of_track(1, true, false, None, true), true),
            Some((false, false))
        );
        // Arriving and failed are drawn as they were.
        assert!(matches!(
            saved(
                of_track(1, true, false, Some(TransferState::Failed), false),
                true
            ),
            Some(Availability::Failed)
        ));
        // A library file is no download, saved or not.
        assert!(matches!(
            saved(of_track(1, false, true, None, false), true),
            Some(Availability::Stored {
                on_server: false,
                ..
            })
        ));
    }
}
