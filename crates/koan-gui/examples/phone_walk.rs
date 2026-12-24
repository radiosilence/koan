//! Walks the phone shell headlessly at an iPhone's size, under touch, and
//! saves a PNG of each page, dark and light: the tabs' first pages, the
//! library's pages, a record, an artist, a playlist, each Settings section and
//! Now Playing, Now Playing swiped away frame by frame, and each page again scrolled part way, its rows under the
//! bar, and to its end, its last row clear of the foot. Nothing is shown and nothing on the screen is read: GPUI's
//! headless renderer draws it, as `walk` does for the desktop shell.
//!
//! It opens a real engine, so it refuses to run without a throwaway
//! `KOAN_CONFIG_DIR`, whose library folders it scans first.
//!
//! KOAN_CONFIG_DIR=… cargo run -p koan-gui --example phone_walk -- target/phone-walk
//! `KOAN_WALK_PAGES=library,now-playing` walks only those, and
//! `KOAN_WALK_WIDTH=375` walks a narrower phone, an iPhone mini, and
//! `KOAN_WALK_WIDTH=1366 KOAN_WALK_HEIGHT=1024` a tablet.
//! `KOAN_WALK_PAGES=pull` pulls pages past their tops and times each step.

use std::error::Error;
use std::path::PathBuf;
use std::time::Duration;

use koan_gui::mobile::TouchShell;
use koan_gui::navigator::Route;
use koan_gui::{app, root::WindowRoot, theme};
use koan_kit::app::{AppContext, Entity, Modifiers, ScrollEvent};
use koan_runtime::KoanEngine;
// GPUI's start-up, headless rendering and synthetic input, which only the
// app's entry and tools reach.
use koan_kit::raw::TestBackgroundExecutorExt as _;
use koan_kit::raw::{
    AnyWindowHandle, PlatformInput, ScrollDelta, ScrollSource, TestAppContext, TouchPhase, point,
    px, size,
};

/// An iPhone 17 Pro, in points.
const WIDTH: f32 = 402.0;

/// The width walked: an iPhone 17 Pro's, or `KOAN_WALK_WIDTH`'s.
fn width() -> f32 {
    std::env::var("KOAN_WALK_WIDTH")
        .ok()
        .and_then(|w| w.parse().ok())
        .unwrap_or(WIDTH)
}
const HEIGHT: f32 = 874.0;

/// The height walked: an iPhone 17 Pro's, or `KOAN_WALK_HEIGHT`'s.
fn height() -> f32 {
    std::env::var("KOAN_WALK_HEIGHT")
        .ok()
        .and_then(|h| h.parse().ok())
        .unwrap_or(HEIGHT)
}

enum Step {
    Page(Route),
    NowPlaying,
    /// The downloads page with a transfer in each state, which a library
    /// on this machine never has.
    Downloads(Vec<koan_runtime::Transfer>),
    /// A track's details over Now Playing, as its menu opens them.
    NowPlayingInfo(i64),
    /// Now Playing swiped down and away, every frame pictured: failing if
    /// the page under it is not uncovered as it goes, or if letting it go
    /// at the foot changes what is on screen.
    SwipeClose,
    /// The queue while picking: ticks and the selection bar.
    QueuePick,
    /// The "add to playlist" sheet.
    PlaylistSheet(Vec<i64>),
    /// A page swiped back to the page under it: pictured part way, and
    /// the settle after the release counted for the frames it asks for.
    SwipeBack(Route),
    /// A window wide enough for a tablet's layout narrowed to a phone's and
    /// widened again, as Split View does: pictured at each, and failing if
    /// the page changed.
    Across(Route),
    /// A page pulled past its top and let go, a finger's step a frame: what
    /// each step costs the main thread, and its picture, printed.
    Pull(Route),
    /// Queue rows swiped by touches as iOS delivers them, failing if one let
    /// go stays or one the system took away goes.
    SwipeRows,
    /// A song lifted, held still over the shell's foot and let go there:
    /// pictured on the way, and failing if the list does not scroll under it
    /// or it does not land that far down. With the selection bar below the
    /// list when `picking`.
    CarryRow {
        route: Route,
        picking: bool,
    },
}

fn main() -> Result<(), Box<dyn Error>> {
    koan_core::places::keep_with_config();
    if std::env::var_os("KOAN_CONFIG_DIR").is_none() {
        return Err("set KOAN_CONFIG_DIR to a throwaway configuration".into());
    }
    let out = PathBuf::from(
        std::env::args()
            .nth(1)
            .unwrap_or_else(|| "target/phone-walk".into()),
    );
    std::fs::create_dir_all(&out)?;
    let only: Option<Vec<String>> = std::env::var("KOAN_WALK_PAGES")
        .ok()
        .map(|pages| pages.split(',').map(str::to_owned).collect());
    // SAFETY: set before any other thread starts.
    unsafe {
        std::env::set_var("KOAN_DEVICES__NEARBY", "false");
        std::env::set_var("KOAN_DEVICES__DISCOVERABLE", "false");
        std::env::set_var("KOAN_GUI_PHONE", "1");
    }
    let engine = futures::executor::block_on(KoanEngine::open(None))?;
    let steps = prepare(&engine)?;

    let mut cx = TestAppContext::builder()
        .with_text_system(koan_kit::raw::platform::current_platform(true).text_system())
        .with_assets(std::sync::Arc::new(theme::icons::Assets))
        .with_renderer_factory(koan_kit::raw::platform::current_headless_renderer)
        .build();
    cx.update(|cx| {
        theme::init(cx);
        theme::KoanTheme::set_touch(true, cx);
        // Every page as it stands, none caught part way through arriving.
        cx.set_reduce_motion(true);
        app::install(&engine, cx);
        koan_gui::library::bind_keys(cx);
    });

    let mut shell = None;
    let window = cx.open_headless_window(size(px(width()), px(height())), |window, cx| {
        let made = cx.new(|cx| TouchShell::new(window, cx));
        shell = Some(made.clone());
        let root = cx.new(|cx| WindowRoot::new(made, window, cx));
        koan_kit::components::host(root, window, cx)
    })?;
    let window: AnyWindowHandle = window.into();
    let shell: Entity<TouchShell> = shell.ok_or("the shell was not made")?;
    cx.executor().allow_parking();
    settle(&mut cx, window)?;

    for (name, step) in steps {
        if only
            .as_ref()
            .is_some_and(|only| !only.iter().any(|o| name.starts_with(o.as_str())))
        {
            continue;
        }
        let page = matches!(step, Step::Page(_));
        if let Step::SwipeClose = step {
            swipe_close(&mut cx, window, &shell, &out)?;
            continue;
        }
        if let Step::SwipeBack(route) = step {
            swipe_back(&mut cx, window, &shell, route, &out)?;
            continue;
        }
        if let Step::Across(route) = step {
            across(&mut cx, window, &shell, route, &out)?;
            continue;
        }
        if let Step::Pull(route) = step {
            pull(&mut cx, window, &shell, route, &name)?;
            continue;
        }
        if let Step::SwipeRows = step {
            swipe_rows(&mut cx, window, &shell)?;
            continue;
        }
        if let Step::CarryRow { route, picking } = step {
            if picking {
                cx.update(|cx| shell.update(cx, |s, cx| s.walk_queue_pick(cx)));
                // The rows' slide clear of the ticks, on the walk's own clock.
                settle(&mut cx, window)?;
                cx.advance_clock(Duration::from_secs(1));
                settle(&mut cx, window)?;
            }
            carry_row(&mut cx, window, &shell, &engine, route, &name, &out)?;
            continue;
        }
        match step {
            Step::Page(route) => cx.update(|cx| shell.update(cx, |s, cx| s.show(route, cx))),
            Step::Downloads(transfers) => cx.update(|cx| {
                let mirror = cx.global::<koan_gui::mirror::Mirror>().clone();
                let figures = transfers
                    .iter()
                    .map(|t| koan_runtime::TransferFigure {
                        track_id: t.track_id,
                        progress: Some(0.4),
                        bytes_written: 12_400_000,
                        total_bytes: 31_000_000,
                        bytes_per_second: 2_100_000,
                    })
                    .collect();
                mirror.transfers.update(cx, |held, cx| {
                    held.0 = transfers;
                    cx.notify();
                });
                mirror.figures.update(cx, |held, cx| {
                    held.0 = figures;
                    cx.notify();
                });
                shell.update(cx, |s, cx| s.show(Route::Downloads, cx));
            }),
            Step::NowPlaying => cx.update_window(window, |_, window, cx| {
                shell.update(cx, |s, cx| s.open_now_playing(window, cx))
            })?,
            Step::NowPlayingInfo(track) => cx.update_window(window, |_, window, cx| {
                shell.update(cx, |s, cx| {
                    s.open_now_playing(window, cx);
                    s.walk_track_info(track, cx);
                })
            })?,
            Step::QueuePick => {
                cx.update(|cx| shell.update(cx, |s, cx| s.show(Route::Queue, cx)));
                settle(&mut cx, window)?;
                cx.update(|cx| shell.update(cx, |s, cx| s.walk_queue_pick(cx)));
            }
            Step::PlaylistSheet(tracks) => cx.update_window(window, |_, window, cx| {
                shell.update(cx, |s, cx| s.walk_playlist_sheet(tracks, window, cx))
            })?,
            Step::SwipeBack(_)
            | Step::Across(_)
            | Step::SwipeClose
            | Step::Pull(_)
            | Step::SwipeRows
            | Step::CarryRow { .. } => {
                unreachable!()
            }
        }
        for dark in [true, false] {
            cx.update_window(window, |_, window, cx| {
                theme::pin_appearance(Some(dark), window, cx)
            })?;
            settle(&mut cx, window)?;
            let file = out.join(format!(
                "phone-{name}-{}.png",
                if dark { "dark" } else { "light" }
            ));
            koan_kit::rgba(cx.capture_screenshot(window)?).save(&file)?;
        }
        if page {
            scroll(&mut cx, window, SCROLLED)?;
            settle(&mut cx, window)?;
            let file = out.join(format!("phone-{name}-scrolled.png"));
            koan_kit::rgba(cx.capture_screenshot(window)?).save(&file)?;
            scroll(&mut cx, window, -SCROLLED)?;
            // The far end, its last row clear of the foot.
            scroll(&mut cx, window, TO_END)?;
            settle(&mut cx, window)?;
            let file = out.join(format!("phone-{name}-end.png"));
            koan_kit::rgba(cx.capture_screenshot(window)?).save(&file)?;
            scroll(&mut cx, window, -TO_END)?;
        }
    }
    println!("PNGs in {}", out.display());
    Ok(())
}

/// One transfer in each state, from the library's tracks.
fn sample_transfers(tracks: &[koan_runtime::Track]) -> Vec<koan_runtime::Transfer> {
    use koan_runtime::{Transfer, TransferState};
    let states = [
        (TransferState::Running, None),
        (TransferState::Queued, None),
        (
            TransferState::Failed,
            Some("the server answered 503".to_owned()),
        ),
        (TransferState::Done, None),
        (TransferState::Done, None),
    ];
    tracks
        .iter()
        .zip(states)
        .map(|(t, (state, failure_reason))| Transfer {
            track_id: t.id,
            album_id: t.album_id,
            artist_id: t.artist_id,
            title: t.title.clone(),
            artist: t.artist_name.clone(),
            artist_credit: Vec::new(),
            album: t.album_title.clone(),
            state,
            failure_reason,
        })
        .collect()
}

/// Scans the configured folders and fills a queue and a playlist, so the
/// pages have something to show. Returns the steps, by name.
fn prepare(engine: &std::sync::Arc<KoanEngine>) -> Result<Vec<(String, Step)>, Box<dyn Error>> {
    use futures::executor::block_on;
    block_on(engine.clone().scan_reporting(false, None))?;
    let tracks = block_on(engine.clone().random_tracks(200, None))?;
    let ids: Vec<i64> = tracks.iter().map(|t| t.id).collect();
    let page = |name: &str, route| (name.to_owned(), Step::Page(route));
    let mut steps = vec![
        page("queue", Route::Queue),
        page("library", Route::Library),
        page("albums", Route::Albums),
        page("artists", Route::Artists),
        page("favourites", Route::Favourites),
        page("recent", Route::RecentlyPlayed),
        page("history", Route::History),
        (
            "downloads".into(),
            Step::Downloads(sample_transfers(&tracks)),
        ),
        page("playlists", Route::Playlists),
        page("search", Route::SearchTab),
        page("settings", Route::Settings),
    ];
    // Each Settings section a phone offers; those that need a signed-in
    // server go back to Settings without one.
    {
        use koan_gui::settings::Tab;
        for (name, tab) in [
            ("server", Tab::Server),
            ("account", Tab::Account),
            ("people", Tab::People),
            ("playback", Tab::Playback),
            ("devices", Tab::Devices),
            ("integrations", Tab::Integrations),
            ("appearance", Tab::Appearance),
        ] {
            steps.push(page(
                &format!("settings-{name}"),
                Route::SettingsSection(tab),
            ));
        }
    }
    if !ids.is_empty() {
        block_on(engine.clone().replace_queue(ids.clone(), None, false))?;
        block_on(engine.clone().pause())?;
        let playlist = block_on(engine.clone().create_playlist("Walk".into(), ids.clone()))?;
        steps.push(page("playlist", Route::Playlist(playlist.id)));
        steps.push((
            "carry-queue".into(),
            Step::CarryRow {
                route: Route::Queue,
                picking: false,
            },
        ));
        steps.push((
            "carry-playlist".into(),
            Step::CarryRow {
                route: Route::Playlist(playlist.id),
                picking: false,
            },
        ));
    }
    if let Some(album) = tracks.iter().find_map(|t| t.album_id) {
        steps.push(page("album", Route::Album(album)));
        if width() >= f32::from(koan_kit::theme::COMPACT_WIDTH) {
            steps.push(("across".into(), Step::Across(Route::Album(album))));
        }
    }
    steps.push(("swipe-back".into(), Step::SwipeBack(Route::Albums)));
    steps.push(("pull-library".into(), Step::Pull(Route::Library)));
    steps.push(("pull-settings".into(), Step::Pull(Route::Settings)));
    if let Some(album) = tracks.iter().find_map(|t| t.album_id) {
        steps.push(("pull-album".into(), Step::Pull(Route::Album(album))));
    }
    if let Some(artist) = tracks.iter().find_map(|t| t.artist_id) {
        steps.push(page("artist", Route::Artist(artist)));
    }
    // A tablet has the transport bar and no Now Playing screen.
    if width() < f32::from(koan_kit::theme::COMPACT_WIDTH) {
        steps.push(("now-playing".into(), Step::NowPlaying));
        if let Some(&track) = ids.first() {
            steps.push(("now-playing-info".into(), Step::NowPlayingInfo(track)));
        }
        steps.push(("now-playing-swipe".into(), Step::SwipeClose));
    }
    if !ids.is_empty() {
        steps.push(("swipe-rows".into(), Step::SwipeRows));
        steps.push(("queue-pick".into(), Step::QueuePick));
        steps.push((
            "carry-queue-pick".into(),
            Step::CarryRow {
                route: Route::Queue,
                picking: true,
            },
        ));
        steps.push(("playlist-sheet".into(), Step::PlaylistSheet(ids)));
    }
    Ok(steps)
}

/// Stands on `route` in a tablet's window, then narrows the window past the
/// point where the layout becomes a phone's and widens it again.
fn across(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    shell: &Entity<TouchShell>,
    route: Route,
    out: &std::path::Path,
) -> Result<(), Box<dyn Error>> {
    cx.update(|cx| shell.update(cx, |s, cx| s.show(route, cx)));
    for (name, wide) in [("compact", 500.0), ("regular", width())] {
        cx.update_window(window, |_, window, cx| {
            window.resize(size(px(wide), px(height())));
            window.bounds_changed(cx);
        })?;
        settle(cx, window)?;
        koan_kit::rgba(cx.capture_screenshot(window)?)
            .save(out.join(format!("phone-across-{name}.png")))?;
        let at = cx.update(|cx| shell.read(cx).route(cx));
        if at != route {
            return Err(format!("resized to {wide} and landed on {at:?}").into());
        }
    }
    Ok(())
}

/// Goes from the library to `route`, swipes it part way back for a picture
/// of the page under it uncovered, lets go, and counts the frames the
/// window is asked for while the release settles: none, since the GPU
/// moves the pages, until the move lands and the page under is laid out.
fn swipe_back(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    shell: &Entity<TouchShell>,
    route: Route,
    out: &std::path::Path,
) -> Result<(), Box<dyn Error>> {
    use koan_kit::raw::{BackGestureEvent, BackGesturePhase};
    cx.update(|cx| shell.update(cx, |s, cx| s.show(Route::Library, cx)));
    settle(cx, window)?;
    cx.update(|cx| shell.update(cx, |s, cx| s.show(route, cx)));
    settle(cx, window)?;
    let gesture = |cx: &mut TestAppContext, phase, progress| {
        cx.update_window(window, |_, window, cx| {
            window.dispatch_event(
                PlatformInput::BackGesture(BackGestureEvent {
                    phase,
                    start_position: point(px(0.), px(HEIGHT / 2.)),
                    progress,
                }),
                cx,
            );
        })
    };
    gesture(cx, BackGesturePhase::Started, 0.0)?;
    gesture(cx, BackGesturePhase::Progressed, 0.45)?;
    for dark in [true, false] {
        cx.update_window(window, |_, window, cx| {
            theme::pin_appearance(Some(dark), window, cx)
        })?;
        cx.run_until_parked_with_frame();
        let file = out.join(format!(
            "phone-swipe-back-{}.png",
            if dark { "dark" } else { "light" }
        ));
        koan_kit::rgba(cx.capture_screenshot(window)?).save(&file)?;
    }
    gesture(cx, BackGesturePhase::Committed, 0.45)?;
    cx.run_until_parked_with_frame();
    cx.capture_screenshot(window)?;
    // The settle runs a quarter of a second; ask for frames a little past
    // its end, at a display's rate, as a frame loop would.
    // The harness runs a simulated clock: it is stepped as a display would
    // step it, and the settle's landing timer fires on it.
    // The release hands the GPU its curve in a frame or two; after that,
    // through the middle of the settle, nothing may be drawn.
    let mut asked = 0;
    let mut start = 0;
    for step in 0..25 {
        cx.advance_clock(Duration::from_millis(8));
        let frames =
            cx.update_window(window, |_, window, cx| window.run_next_frame_callbacks(cx))?;
        if step < 4 {
            start += frames;
        } else {
            asked += frames;
        }
        cx.run_until_parked_with_frame();
    }
    println!("swipe back: {start} frames to hand the GPU its curve");
    cx.advance_clock(Duration::from_millis(150));
    cx.run_until_parked_with_frame();
    let landed = cx.update(|cx| shell.read(cx).route(cx));
    println!("swipe back: {asked} frames asked for mid-settle; landed on {landed:?}");
    if asked > 0 {
        return Err(format!("the swipe back's settle asked for {asked} frames").into());
    }
    if landed != Route::Library {
        return Err(format!("the swipe back landed on {landed:?}").into());
    }
    Ok(())
}

/// Swipes the row in the middle of the queue toward the leading edge, each
/// way a finger's movement can be split over its steps, and counts the queue.
fn swipe_rows(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    shell: &Entity<TouchShell>,
) -> Result<(), Box<dyn Error>> {
    use TouchPhase::{Cancelled, Ended, Moved, Started};
    let held = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let queue = cx.global::<koan_gui::mirror::Mirror>().queue.clone();
            queue.read(cx).items.len()
        })
    };
    cx.update(|cx| shell.update(cx, |s, cx| s.show(Route::Queue, cx)));
    settle(cx, window)?;
    let far = -width() / 2.0;
    for (name, steps, goes) in [
        (
            "dragged",
            &[(Started, 0.), (Moved, far), (Ended, 0.)][..],
            true,
        ),
        (
            "far by its lift alone",
            &[(Started, 0.), (Ended, far)],
            true,
        ),
        (
            "flicked by its lift alone",
            &[(Started, 0.), (Ended, -30.)],
            true,
        ),
        (
            "taken away",
            &[(Started, 0.), (Moved, far), (Cancelled, 0.)],
            false,
        ),
    ] {
        let before = held(cx);
        for (touch_phase, dx) in steps {
            std::thread::sleep(Duration::from_millis(16));
            cx.update_window(window, |_, window, cx| {
                window.dispatch_event(
                    PlatformInput::Scroll(ScrollEvent {
                        position: point(px(width() / 2.), px(height() / 2.)),
                        delta: ScrollDelta::Pixels(point(px(*dx), px(0.))),
                        modifiers: Modifiers::default(),
                        touch_phase: *touch_phase,
                        source: ScrollSource::Touch,
                    }),
                    cx,
                );
            })?;
            cx.run_until_parked_with_frame();
        }
        cx.advance_clock(Duration::from_secs(1));
        settle(cx, window)?;
        let went = before - held(cx);
        println!("a row {name}: {went} removed");
        // A heading takes its record's tracks with it.
        if (went > 0) != goes {
            return Err(format!("a row {name} removed {went}").into());
        }
    }
    Ok(())
}

/// Lifts a row of `route` with a finger, carries it to the foot of the
/// screen and holds it there, then brings it back up and lets go.
fn carry_row(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    shell: &Entity<TouchShell>,
    engine: &std::sync::Arc<KoanEngine>,
    route: Route,
    name: &str,
    out: &std::path::Path,
) -> Result<(), Box<dyn Error>> {
    use koan_kit::raw::{TouchEvent, TouchId};
    const FRAME: Duration = Duration::from_millis(16);
    let playlist = match route {
        Route::Playlist(id) => Some(id),
        _ => None,
    };
    let order = |cx: &mut TestAppContext| -> Result<Vec<i64>, Box<dyn Error>> {
        Ok(match playlist {
            Some(id) => futures::executor::block_on(engine.clone().playlist_tracks(id))?
                .iter()
                .map(|entry| entry.entry_id)
                .collect(),
            None => cx.update(|cx| {
                let queue = cx.global::<koan_gui::mirror::Mirror>().queue.clone();
                queue
                    .read(cx)
                    .items
                    .iter()
                    .filter_map(|item| item.track_id)
                    .collect()
            }),
        })
    };
    cx.update(|cx| shell.update(cx, |s, cx| s.show(route, cx)));
    settle(cx, window)?;
    let before = order(cx)?;
    let touch = |cx: &mut TestAppContext, phase, y: f32| {
        cx.update_window(window, |_, window, cx| {
            window.dispatch_event(
                PlatformInput::Touch(TouchEvent {
                    id: TouchId(1),
                    phase,
                    position: point(px(width() / 2.), px(y)),
                    ..Default::default()
                }),
                cx,
            );
        })?;
        cx.run_until_parked_with_frame();
        Ok::<_, Box<dyn Error>>(())
    };
    // On a row, below a playlist's header and clear of the foot.
    let row = height() * 0.65;
    touch(cx, TouchPhase::Started, row)?;
    cx.advance_clock(Duration::from_millis(600));
    cx.run_until_parked_with_frame();
    touch(cx, TouchPhase::Moved, row + 20.0)?;
    if !cx.update(|cx| cx.has_active_drag()) {
        return Err(format!("{name}: no song was lifted").into());
    }
    touch(cx, TouchPhase::Moved, height() - 40.0)?;
    let mut asked = 0;
    for _ in 0..90 {
        cx.advance_clock(FRAME);
        cx.update_window(window, |_, window, cx| {
            asked += usize::from(window.run_next_frame_callbacks(cx) > 0);
        })?;
        cx.run_until_parked_with_frame();
    }
    koan_kit::rgba(cx.capture_screenshot(window)?).save(out.join(format!("phone-{name}.png")))?;
    // Let go where it is held, over the shell's foot.
    touch(cx, TouchPhase::Ended, height() - 40.0)?;
    settle(cx, window)?;
    let after = order(cx)?;
    // How far the first song out of place went: it is the one carried, and
    // those it passed each stand a place earlier.
    let from = before.iter().zip(&after).position(|(b, a)| b != a);
    let went = from.and_then(|from| {
        let to = after.iter().position(|id| *id == before[from])?;
        Some((from, to))
    });
    println!("{name}: scrolled for {asked} frames, carried {went:?}");
    match went {
        // Further than a screen shows: six songs, each a record of its own.
        Some((from, to)) if to > from + 8 && before.len() == after.len() => Ok(()),
        _ => Err(format!("{name}: a song held at the foot was carried {went:?}").into()),
    }
}

/// Pulls `route` down past its top with motion on and lets go, printing what
/// each step costs the main thread and what composing each present costs.
fn pull(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    shell: &Entity<TouchShell>,
    route: Route,
    name: &str,
) -> Result<(), Box<dyn Error>> {
    use koan_kit::raw::{TouchEvent, TouchId};
    use std::time::Instant;
    const FRAME: Duration = Duration::from_millis(16);
    cx.update(|cx| {
        cx.set_reduce_motion(false);
        shell.update(cx, |s, cx| s.show(route, cx));
    });
    settle(cx, window)?;
    let step = |cx: &mut TestAppContext, touch: Option<(TouchPhase, f32)>, at| {
        std::thread::sleep(FRAME);
        cx.advance_clock(FRAME);
        let began = Instant::now();
        cx.update_window(window, |_, window, cx| {
            if let Some((phase, y)) = touch {
                window.dispatch_event(
                    PlatformInput::Touch(TouchEvent {
                        id: TouchId(1),
                        phase,
                        position: point(px(width() / 2.), px(y)),
                        timestamp: Some(at),
                        ..Default::default()
                    }),
                    cx,
                );
            }
            window.run_next_frame_callbacks(cx);
        })?;
        cx.run_until_parked_with_frame();
        let main = began.elapsed();
        let began = Instant::now();
        cx.capture_screenshot(window)?;
        Ok::<_, Box<dyn Error>>((main, began.elapsed()))
    };
    let mut y = 300.0;
    let mut at = Instant::now();
    let mut steps = vec![("down", step(cx, Some((TouchPhase::Started, y)), at)?)];
    for _ in 0..20 {
        y += 12.0;
        at += FRAME;
        steps.push(("move", step(cx, Some((TouchPhase::Moved, y)), at)?));
    }
    steps.push(("lift", step(cx, Some((TouchPhase::Ended, y)), at)?));
    for _ in 0..40 {
        steps.push(("back", step(cx, None, at)?));
    }
    cx.update(|cx| cx.set_reduce_motion(true));
    println!("{name}:");
    for (what, (main, present)) in steps {
        println!(
            "  {what} main {:.2} ms, picture {:.2} ms",
            main.as_secs_f64() * 1e3,
            present.as_secs_f64() * 1e3
        );
    }
    Ok(())
}

/// Opens Now Playing over the queue with motion on, pulls it down a finger
/// at a time and lets go, picturing every frame until it has gone. The
/// screen above the pulled page is the page under it, and the frame after
/// Now Playing is let go is the frame before.
fn swipe_close(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    shell: &Entity<TouchShell>,
    out: &std::path::Path,
) -> Result<(), Box<dyn Error>> {
    use koan_kit::raw::{TouchEvent, TouchId};
    use std::time::Instant;
    const FRAME: Duration = Duration::from_millis(8);
    cx.update_window(window, |_, window, cx| {
        theme::pin_appearance(Some(false), window, cx)
    })?;
    cx.update(|cx| {
        cx.set_reduce_motion(false);
        shell.update(cx, |s, cx| s.show(Route::Queue, cx));
    });
    settle(cx, window)?;
    cx.update_window(window, |_, window, cx| {
        shell.update(cx, |s, cx| s.open_now_playing(window, cx))
    })?;
    // Up, and its rise over.
    settle(cx, window)?;
    let touch = |cx: &mut TestAppContext, phase, y: f32, at: Instant| {
        cx.update_window(window, |_, window, cx| {
            window.dispatch_event(
                PlatformInput::Touch(TouchEvent {
                    id: TouchId(1),
                    phase,
                    position: point(px(width() / 2.), px(y)),
                    timestamp: Some(at),
                    ..Default::default()
                }),
                cx,
            );
        })
    };
    // A frame of the display: its time passing, then the picture.
    let frame = |cx: &mut TestAppContext| -> Result<_, Box<dyn Error>> {
        std::thread::sleep(FRAME);
        cx.advance_clock(FRAME);
        cx.update_window(window, |_, window, cx| window.run_next_frame_callbacks(cx))?;
        cx.run_until_parked_with_frame();
        let open = cx.update(|cx| shell.read(cx).now_playing_open());
        Ok((open, koan_kit::rgba(cx.capture_screenshot(window)?)))
    };
    let mut frames = Vec::new();
    let mut y = 300.0;
    let mut at = Instant::now();
    touch(cx, TouchPhase::Started, y, at)?;
    frames.push(frame(cx)?);
    for _ in 0..12 {
        y += 18.0;
        at += FRAME;
        touch(cx, TouchPhase::Moved, y, at)?;
        frames.push(frame(cx)?);
    }
    let pulled = frames.len() - 1;
    touch(cx, TouchPhase::Ended, y, at + FRAME / 2)?;
    for _ in 0..200 {
        let shot = frame(cx)?;
        let gone = !shot.0;
        frames.push(shot);
        if gone {
            break;
        }
    }
    cx.update(|cx| cx.set_reduce_motion(true));
    for (ix, (_, shot)) in frames.iter().enumerate() {
        shot.save(out.join(format!("phone-now-playing-swipe-{ix:03}.png")))?;
    }
    let (closed, under) = frames.last().ok_or("no frames")?;
    if *closed {
        return Err("Now Playing was never let go".into());
    }
    // Mean difference per channel, over every other row and third column.
    let differ = |a: &image::RgbaImage, b: &image::RgbaImage, rows: u32| {
        let (mut sum, mut n) = (0.0_f64, 0);
        for y in (0..rows.min(a.height())).step_by(2) {
            for x in (0..a.width()).step_by(3) {
                let (p, q) = (a.get_pixel(x, y), b.get_pixel(x, y));
                sum += (0..3).map(|c| f64::from(p[c].abs_diff(q[c]))).sum::<f64>();
                n += 1;
            }
        }
        sum / f64::from(n.max(1))
    };
    // Pulled 216 points down: the top hundred points are the page under it.
    let band = differ(&frames[pulled].1, under, 200);
    let last_open = &frames[frames.len() - 2].1;
    let jump = differ(last_open, under, u32::MAX);
    println!("now playing swipe: page under shows to {band:.2}; letting go changes {jump:.2}");
    if band > 0.5 {
        return Err(format!("the page under a pulled Now Playing is covered ({band:.2})").into());
    }
    if jump > 0.5 {
        return Err(
            format!("letting Now Playing go at the foot changed the screen ({jump:.2})").into(),
        );
    }
    Ok(())
}

/// How far a page is scrolled for its second picture: its first rows under
/// the bar.
const SCROLLED: f32 = 160.0;

/// Further than any page runs, for its picture at the end.
const TO_END: f32 = 1_000_000.0;

/// Scrolls what is at the screen's middle down by `by` points, as a drag
/// would.
fn scroll(cx: &mut TestAppContext, window: AnyWindowHandle, by: f32) -> Result<(), Box<dyn Error>> {
    cx.update_window(window, |_, window, cx| {
        window.dispatch_event(
            PlatformInput::Scroll(ScrollEvent {
                position: point(px(width() / 2.), px(HEIGHT / 2.)),
                delta: ScrollDelta::Pixels(point(px(0.), px(-by))),
                modifiers: Modifiers::default(),
                touch_phase: TouchPhase::Moved,
                source: ScrollSource::Pointer,
            }),
            cx,
        );
    })?;
    Ok(())
}

/// Lets what arrives from the background land: rows, covers, the accent.
fn settle(cx: &mut TestAppContext, window: AnyWindowHandle) -> Result<(), Box<dyn Error>> {
    for _ in 0..3 {
        cx.run_until_parked_with_frame();
        std::thread::sleep(Duration::from_millis(400));
        cx.update_window(window, |_, window, _| window.refresh())?;
    }
    cx.run_until_parked_with_frame();
    Ok(())
}
