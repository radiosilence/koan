//! iOS: the audio session the engine plays through, and the engine told when
//! the app leaves the screen and comes back, as the SwiftUI app's
//! `AudioSession` and scene phases do. The session's category is playback,
//! so music plays on with the screen locked and the silent switch on; the
//! app's Info.plist asks for the audio background mode. A call, Siri or
//! another app taking the audio pauses the music and, when iOS says to,
//! resumes it; headphones unplugged pause it.
//!
//! While a renderer plays, the engine runs an output of silence, since iOS
//! suspends an app that has none and the renderer is fed by this one (see
//! `AudioBackend::stay_awake`). Its session is the ordinary one, which has the
//! lock screen's controls, unless another app has the audio. Then it mixes: it
//! has no lock screen controls, and neither app stops the other.

use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use block2::RcBlock;
use futures_channel::mpsc;
use futures_util::StreamExt as _;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2_avf_audio::AVAudioSessionPortDescription;
use objc2_foundation::{
    NSFileManager, NSMutableCopying as _, NSNotification, NSNotificationCenter, NSNumber,
    NSOperationQueue, NSSearchPathDirectory, NSSearchPathDomainMask, NSString,
};
use objc2_media_player::{
    MPChangeRepeatModeCommandEvent, MPNowPlayingInfoCenter, MPNowPlayingInfoPropertyPlaybackRate,
    MPRemoteCommandCenter, MPRemoteCommandEvent, MPRemoteCommandHandlerStatus, MPRepeatType,
};
use objc2_ui_kit::{UIApplication, UIApplicationDelegate, UIApplicationState, UIDevice};

use koan_kit::app::App;
use koan_kit::app::platform::AppLifecyclePhase;
use koan_runtime::{AudioSessionHost, KoanEngine, RepeatMode};
use objc2_avf_audio::{
    AVAudioSession, AVAudioSessionCategoryOptions, AVAudioSessionCategoryPlayback,
    AVAudioSessionInterruptionNotification, AVAudioSessionInterruptionOptionKey,
    AVAudioSessionInterruptionReasonKey, AVAudioSessionInterruptionTypeKey,
    AVAudioSessionMediaServicesWereResetNotification, AVAudioSessionRouteChangeNotification,
    AVAudioSessionRouteChangeReasonKey, AVAudioSessionSetActiveOptions,
};

use super::inbox::{sweep_opened, sweep_taken, take_shares};
use super::interruption::{Interruption, SETTLE};
use crate::mirror::Mirror;

/// The shared `AVAudioSession`, activated at the rate a track wants the
/// moment before it plays and released once output has stopped a while.
struct Session;

impl AudioSessionHost for Session {
    fn activate(&self, sample_rate: f64) -> Option<f64> {
        // SAFETY: the shared session is safe to use from any thread.
        unsafe {
            let session = AVAudioSession::sharedInstance();
            mix(&session, false);
            hold_off_alerts(&session, false);
            prefer(&session, sample_rate);
            match session.setActive_error(true) {
                Ok(()) => Some(session.sampleRate()),
                Err(e) => {
                    log::warn!("audio session refused activation: {e:?}");
                    if e.code() == CANNOT_INTERRUPT_OTHERS
                        && let Some(told) = TOLD.get()
                    {
                        (told.refused)();
                    }
                    None
                }
            }
        }
    }

    fn activate_silent(&self) -> bool {
        // SAFETY: as above.
        let refused = unsafe {
            let session = AVAudioSession::sharedInstance();
            hold_off_alerts(&session, true);
            REFUSED.store(false, Ordering::Release);
            let others =
                INTERRUPTED.load(Ordering::Acquire) || session.secondaryAudioShouldBeSilencedHint();
            if !others {
                mix(&session, false);
                if session.setActive_error(true).is_ok() {
                    return true;
                }
            }
            mix(&session, true);
            match session.setActive_error(true) {
                Ok(()) => return true,
                Err(e) => e,
            }
        };
        log::warn!("audio session refused to mix with others: {refused:?}");
        REFUSED.store(true, Ordering::Release);
        if let Some(heard) = HEARD.get() {
            heard.unbounded_send(Heard::Refused).ok();
        }
        false
    }

    fn follow(&self, sample_rate: f64) -> f64 {
        // SAFETY: as above.
        unsafe {
            let session = AVAudioSession::sharedInstance();
            prefer(&session, sample_rate);
            session.sampleRate()
        }
    }

    fn release(&self) {
        // SAFETY: as above.
        let released = unsafe {
            AVAudioSession::sharedInstance().setActive_withOptions_error(
                false,
                AVAudioSessionSetActiveOptions::NotifyOthersOnDeactivation,
            )
        };
        if let Err(e) = released {
            log::warn!("audio session refused deactivation: {e:?}");
        }
    }
}

/// `AVAudioSessionErrorCodeCannotInterruptOthers`: iOS will not give the
/// session to an app in the background while another app plays.
const CANNOT_INTERRUPT_OTHERS: isize = 0x2169_6E74;

/// Asks for `sample_rate`, unless it is asked for already: asking again on a
/// route change could itself move the route.
///
/// # Safety
/// `session` is the shared session.
unsafe fn prefer(session: &AVAudioSession, sample_rate: f64) {
    // SAFETY: per the function's contract.
    unsafe {
        if session.preferredSampleRate() == sample_rate {
            return;
        }
        if let Err(e) = session.setPreferredSampleRate_error(sample_rate) {
            log::warn!("audio session refused {sample_rate} Hz: {e:?}");
        }
    }
}

/// Whether the session plays beside other apps' sound.
///
/// # Safety
/// `session` is the shared session.
unsafe fn mixes(session: &AVAudioSession) -> bool {
    // SAFETY: per the function's contract.
    unsafe { session.categoryOptions() }.contains(AVAudioSessionCategoryOptions::MixWithOthers)
}

/// Has the session play beside other apps' sound, or be the one that plays.
///
/// # Safety
/// `session` is the shared session.
unsafe fn mix(session: &AVAudioSession, others: bool) {
    // SAFETY: per the function's contract.
    unsafe {
        if mixes(session) == others {
            return;
        }
        let options = if others {
            AVAudioSessionCategoryOptions::MixWithOthers
        } else {
            AVAudioSessionCategoryOptions::empty()
        };
        if let Some(playback) = AVAudioSessionCategoryPlayback
            && let Err(e) = session.setCategory_withOptions_error(playback, options)
        {
            log::warn!("audio session refused {options:?}: {e:?}");
        }
    }
}

/// Asks that a call ringing as a banner not interrupt the session, only one
/// that is answered: the ringing is not heard where a renderer plays.
///
/// # Safety
/// `session` is the shared session.
unsafe fn hold_off_alerts(session: &AVAudioSession, on: bool) {
    // SAFETY: per the function's contract.
    if let Err(e) = unsafe { session.setPrefersNoInterruptionsFromSystemAlerts_error(on) } {
        log::warn!("audio session refused to hold off alerts: {e:?}");
    }
}

/// Something else has the audio, as far as iOS has said: a session activated
/// now takes nothing from it.
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// iOS would not have the silent output, and has not been asked again.
static REFUSED: AtomicBool = AtomicBool::new(false);

/// Where `follow` hears of a refusal, once it runs.
static HEARD: OnceLock<mpsc::UnboundedSender<Heard>> = OnceLock::new();

/// Sets the session's category and buffer, as at launch and after iOS
/// resets its media services.
fn configure() {
    // SAFETY: the shared session is safe to use from any thread.
    unsafe {
        let session = AVAudioSession::sharedInstance();
        if let Some(playback) = AVAudioSessionCategoryPlayback
            && let Err(e) = session.setCategory_error(playback)
        {
            log::warn!("audio session refused the playback category: {e:?}");
        }
        if let Err(e) = session.setPreferredIOBufferDuration_error(0.093) {
            log::warn!("audio session refused its buffer duration: {e:?}");
        }
    }
}

/// What the session told the app, read out of its notifications.
enum Heard {
    /// Something took the audio. `route_gone` when it was a route going away
    /// (a voice assistant handing the speaker back), which iOS ends with no
    /// "ended".
    Began { route_gone: bool },
    /// The interruption is over; `resume` when iOS says to resume.
    Ended { resume: bool },
    /// The route in use went away: headphones unplugged.
    RouteGone,
    /// iOS reset its media services, and every audio object with them.
    Reset,
    /// The port audio goes to may have changed.
    Route,
    /// The wait after a route-disconnect interruption is over.
    Settled,
    /// The app is active again.
    Returned,
    /// The app has left the screen.
    Left,
    /// iOS would not have the silent output that keeps the app running while
    /// a renderer plays.
    Refused,
}

/// `AVAudioSessionInterruptionType.began`.
const BEGAN: usize = 1;
/// `AVAudioSessionInterruptionOptions.shouldResume`.
const SHOULD_RESUME: usize = 1;
/// `AVAudioSessionInterruptionReason.routeDisconnected`.
const ROUTE_DISCONNECTED: usize = 4;
/// `AVAudioSessionRouteChangeReason.oldDeviceUnavailable`.
const OLD_DEVICE_UNAVAILABLE: usize = 2;

/// A number from a notification's user info.
fn number(note: &NSNotification, key: Option<&'static NSString>) -> Option<usize> {
    let info = note.userInfo()?;
    let value = info.objectForKey(key?)?;
    let value = value.downcast::<NSNumber>().ok()?;
    Some(value.unsignedIntegerValue())
}

/// Hears the session's notifications on the main queue, for `follow`.
fn listen(heard: &mpsc::UnboundedSender<Heard>) {
    // SAFETY: the notifications are posted to the main queue, and the
    // centre keeps the observers for the app's life.
    unsafe {
        let centre = NSNotificationCenter::defaultCenter();
        let queue = NSOperationQueue::mainQueue();
        let observe = |name: Option<&'static NSString>,
                       read: fn(&NSNotification) -> Option<Heard>| {
            let heard = heard.clone();
            let block = RcBlock::new(move |note: NonNull<NSNotification>| {
                if let Some(event) = read(note.as_ref()) {
                    heard.unbounded_send(event).ok();
                }
            });
            let observer =
                centre.addObserverForName_object_queue_usingBlock(name, None, Some(&queue), &block);
            std::mem::forget(observer);
        };
        observe(AVAudioSessionInterruptionNotification, |note| {
            let kind = number(note, AVAudioSessionInterruptionTypeKey)?;
            Some(if kind == BEGAN {
                Heard::Began {
                    route_gone: number(note, AVAudioSessionInterruptionReasonKey)
                        == Some(ROUTE_DISCONNECTED),
                }
            } else {
                Heard::Ended {
                    resume: number(note, AVAudioSessionInterruptionOptionKey)
                        .is_some_and(|options| options & SHOULD_RESUME != 0),
                }
            })
        });
        observe(AVAudioSessionRouteChangeNotification, |note| {
            Some(
                if number(note, AVAudioSessionRouteChangeReasonKey) == Some(OLD_DEVICE_UNAVAILABLE)
                {
                    Heard::RouteGone
                } else {
                    Heard::Route
                },
            )
        });
        observe(AVAudioSessionMediaServicesWereResetNotification, |_| {
            Some(Heard::Reset)
        });
    }
}

/// Acts on what the session says, as the SwiftUI app does, and answers what
/// is sent on the channel returned. The phone's own audio events are about
/// the phone: while another device is controlled, or a renderer plays, they
/// do not pause the music, which is not coming out of it. The output is made
/// again all the same, as a renderer needs the silent one.
fn follow(engine: Arc<KoanEngine>, cx: &mut App) -> mpsc::UnboundedSender<Heard> {
    let (told, mut hearing) = mpsc::unbounded();
    listen(&told);
    HEARD.set(told.clone()).ok();
    let settle = told.clone();
    cx.spawn(async move |cx: &mut koan_kit::app::AsyncApp| {
        let mut interruption = Interruption::default();
        while let Some(heard) = hearing.next().await {
            let (controlled, renderer) = cx.update(|cx| {
                let mirror = cx.global::<Mirror>();
                (
                    mirror.devices.read(cx).0.target.is_some(),
                    mirror.renderers.read(cx).0.output.is_some(),
                )
            });
            let here = !controlled && !renderer;
            // The unit iOS stopped does not start again: it is made afresh.
            let rebuild = |resume: bool| {
                let resume = resume && !controlled;
                let engine = engine.clone();
                std::thread::spawn(move || {
                    futures::executor::block_on(async {
                        engine.clone().restart_output().await.ok();
                        if resume {
                            engine.resume().await.ok();
                        }
                    })
                });
            };
            let pause = || {
                let engine = engine.clone();
                std::thread::spawn(move || futures::executor::block_on(engine.pause()));
            };
            match heard {
                Heard::Began { route_gone } => {
                    INTERRUPTED.store(true, Ordering::Release);
                    interruption.began(here && engine.is_playing());
                    if here {
                        pause();
                    } else if renderer {
                        // At once, beside whatever took the audio: iOS
                        // suspends the app within seconds of its output
                        // stopping.
                        rebuild(false);
                    }
                    // iOS sends no "ended" for it. Heard on the same channel
                    // as everything else, so what arrives meanwhile, the
                    // route change that comes with it above all, cannot
                    // cancel the wait.
                    if route_gone {
                        let settle = settle.clone();
                        let timer = cx.background_executor().timer(SETTLE);
                        cx.background_executor()
                            .spawn(async move {
                                timer.await;
                                settle.unbounded_send(Heard::Settled).ok();
                            })
                            .detach();
                    }
                }
                Heard::Settled => {
                    if let Some(resume) = interruption.settled(Instant::now()) {
                        INTERRUPTED.store(false, Ordering::Release);
                        rebuild(resume);
                    }
                }
                Heard::Ended { resume } => {
                    INTERRUPTED.store(false, Ordering::Release);
                    rebuild(interruption.ended(resume));
                }
                Heard::Returned => {
                    INTERRUPTED.store(false, Ordering::Release);
                    // Nothing says that the app it mixed with has stopped, so
                    // this is where the lock screen's controls are had back.
                    // SAFETY: the shared session is safe to use from any
                    // thread.
                    let alone = renderer
                        && unsafe {
                            let session = AVAudioSession::sharedInstance();
                            mixes(&session) && !session.secondaryAudioShouldBeSilencedHint()
                        };
                    if interruption.returned() || alone {
                        rebuild(false);
                    }
                }
                // The two together, in either order, have the app about to
                // be suspended, and the renderer with nothing to
                // read: paused where it is rather than cut off somewhere
                // later, and resumed when the interruption ends.
                Heard::Refused | Heard::Left => {
                    if renderer
                        && !controlled
                        && REFUSED.load(Ordering::Acquire)
                        && application_state() == UIApplicationState::Background
                    {
                        // A track still downloading counts: it was to play.
                        interruption.began(engine.wants_to_play());
                        pause();
                    }
                }
                Heard::RouteGone => {
                    report_route(&engine);
                    interruption.route_lost(Instant::now());
                    if here {
                        pause();
                    }
                }
                Heard::Reset => {
                    configure();
                    interruption.reset();
                    rebuild(false);
                }
                Heard::Route => report_route(&engine),
            }
        }
    })
    .detach();
    told
}

/// Tells the engine the name of the port audio now goes to ("AirPods Pro",
/// "Speaker"), which DSP profiles are chosen by.
fn report_route(engine: &Arc<KoanEngine>) {
    // SAFETY: the shared session is safe to use from any thread.
    let name = unsafe {
        let outputs = AVAudioSession::sharedInstance().currentRoute().outputs();
        outputs
            .firstObject()
            .map(|port: Retained<AVAudioSessionPortDescription>| port.portName().to_string())
    };
    if let Some(name) = name {
        let engine = engine.clone();
        std::thread::spawn(move || {
            futures::executor::block_on(engine.set_audio_route(name)).ok();
        });
    }
}

/// What the system calls this phone, for the account's other devices.
pub fn device_name() -> Option<String> {
    let main = MainThreadMarker::new()?;
    Some(UIDevice::currentDevice(main).name().to_string())
}

/// What the share extension opens after leaving something in the app group.
pub const SHARE_INBOX_LINK: &str = "koan://dsp-inbox";

/// The app group the share extension leaves its files in.
const SHARE_GROUP: &str = "group.cc.blit.koan";

/// Imports EQ and filter files iOS opened in kōan.
pub fn import_opened(paths: Vec<PathBuf>, cx: &mut App) {
    let dsp = crate::dsp::model(cx);
    dsp.update(cx, |dsp, cx| dsp.import_files(paths, None, None, None, cx));
}

/// What the share extension left in the app group, one folder per share:
/// each moved to a temporary directory first, so it is taken exactly once,
/// and an import that stops to ask about it still has its files.
pub fn collect_shared(cx: &mut App) {
    let dsp = crate::dsp::model(cx);
    cx.spawn(async move |cx: &mut koan_kit::app::AsyncApp| {
        let shares = cx
            .background_executor()
            .spawn(async { take_shares(&group_inbox()?, &std::env::temp_dir()) })
            .await
            .unwrap_or_default();
        for files in shares {
            dsp.update(cx, |dsp, cx| dsp.import_files(files, None, None, None, cx));
        }
    })
    .detach();
}

fn group_inbox() -> Option<PathBuf> {
    let group = NSString::from_str(SHARE_GROUP);
    let container = NSFileManager::defaultManager()
        .containerURLForSecurityApplicationGroupIdentifier(&group)?;
    Some(PathBuf::from(container.path()?.to_string()).join("Inbox"))
}

/// Clears what earlier runs left: shares taken and never deleted, and the
/// copies iOS made in `Documents/Inbox` for imports that never finished.
fn sweep_inboxes(cx: &mut App) {
    cx.background_executor()
        .spawn(async {
            sweep_taken(&std::env::temp_dir());
            if let Some(documents) = documents() {
                let before = SystemTime::now() - Duration::from_secs(10 * 60);
                sweep_opened(&documents.join("Inbox"), before);
            }
        })
        .detach();
}

fn documents() -> Option<PathBuf> {
    let urls = NSFileManager::defaultManager().URLsForDirectory_inDomains(
        NSSearchPathDirectory::DocumentDirectory,
        NSSearchPathDomainMask::UserDomainMask,
    );
    Some(PathBuf::from(urls.firstObject()?.path()?.to_string()))
}

/// What the app's Swift asked to be told. Set before the app runs.
#[derive(Clone, Copy)]
struct Told {
    /// The engine is open: `opened_engine` answers.
    engine: extern "C" fn(),
    /// The server signed in to can send notifications.
    alerts: extern "C" fn(),
    /// iOS would not let the app take the audio from the background.
    refused: extern "C" fn(),
}

static TOLD: OnceLock<Told> = OnceLock::new();

/// The app's entry point, from its Swift `main`. Does not return.
#[unsafe(no_mangle)]
pub extern "C" fn koan_gui_main() {
    crate::launch::run();
}

/// Sends `delegate` the application delegate messages GPUI does not handle
/// itself: push registration, and the background pushes that wake the app.
///
/// # Safety
/// `delegate` is an object implementing `UIApplicationDelegate`, passed on
/// the main thread before `koan_gui_main`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn koan_gui_forward_delegate(delegate: *mut AnyObject) {
    // SAFETY: per the function's contract.
    let delegate = unsafe { Retained::retain(delegate) }.expect("a delegate");
    // SAFETY: per the function's contract, it implements the protocol.
    let delegate: Retained<ProtocolObject<dyn UIApplicationDelegate>> =
        unsafe { Retained::cast_unchecked(delegate) };
    gpui_ios::ios::forward_application_delegate(&delegate);
}

/// The callbacks the app's Swift is told through, set before `koan_gui_main`.
#[unsafe(no_mangle)]
pub extern "C" fn koan_gui_on_events(
    engine: extern "C" fn(),
    alerts: extern "C" fn(),
    refused: extern "C" fn(),
) {
    let _ = TOLD.set(Told {
        engine,
        alerts,
        refused,
    });
}

/// The name the server lists when it can send notifications.
const PUSH_EXTENSION: &str = "koanPush";

/// Asks the Swift side to request permission for notifications whenever the
/// app is in front and the signed-in server can send them.
fn ask_for_alerts(front: bool, cx: &mut App) {
    if !front {
        return;
    }
    let connection = cx.global::<Mirror>().connection.read(cx);
    let offered = connection
        .0
        .as_ref()
        .is_some_and(|c| c.extensions.iter().any(|e| e.name == PUSH_EXTENSION));
    if offered && let Some(told) = TOLD.get() {
        (told.alerts)();
    }
}

/// The engine is open, on the thread that opened it: the app's Swift can
/// drive it from here on, with or without a scene, and it can play: a push
/// waking a killed phone can bring a play with no scene to show for it.
pub fn engine_opened(engine: &Arc<KoanEngine>) {
    configure();
    engine.set_audio_session(Arc::new(Session));
    koan_ffi::adopt_engine(engine.clone());
    if let Some(told) = TOLD.get() {
        (told.engine)();
    }
}

/// Which of its states the app is in now, on the main thread.
fn application_state() -> UIApplicationState {
    let main = MainThreadMarker::new().expect("the main thread");
    UIApplication::sharedApplication(main).applicationState()
}

/// Shows on Now Playing how fast the playhead moves, from which the system
/// reckons the elapsed time: left out, it is taken to be 1, and a paused or
/// stalled scrubber runs on. Merged into what souvlaki last published.
pub fn publish_rate(rate: f64) {
    // SAFETY: on the main thread, and the key and value are the types the
    // dictionary is documented to hold.
    unsafe {
        let centre = MPNowPlayingInfoCenter::defaultCenter();
        let Some(info) = centre.nowPlayingInfo() else {
            return;
        };
        let info = info.mutableCopy();
        info.insert(
            MPNowPlayingInfoPropertyPlaybackRate,
            &NSNumber::new_f64(rate),
        );
        centre.setNowPlayingInfo(Some(&info));
    }
}

/// Shows the repeat mode on the system's control.
pub fn publish_repeat(mode: RepeatMode) {
    let shown = match mode {
        RepeatMode::Off => MPRepeatType::Off,
        RepeatMode::Queue => MPRepeatType::All,
        RepeatMode::One => MPRepeatType::One,
    };
    // SAFETY: the shared command centre, on the main thread.
    unsafe {
        MPRemoteCommandCenter::sharedCommandCenter()
            .changeRepeatModeCommand()
            .setCurrentRepeatType(shown);
    }
}

/// Does what the system's repeat control asks. souvlaki handles the others.
fn answer_repeat(engine: Arc<KoanEngine>) {
    // SAFETY: the centre retains the handler for the app's life, and hands
    // it the command's own event type.
    unsafe {
        let command = MPRemoteCommandCenter::sharedCommandCenter().changeRepeatModeCommand();
        command.setEnabled(true);
        let handler = RcBlock::new(move |event: NonNull<MPRemoteCommandEvent>| {
            let Some(event) = event
                .as_ref()
                .downcast_ref::<MPChangeRepeatModeCommandEvent>()
            else {
                return MPRemoteCommandHandlerStatus::CommandFailed;
            };
            let mode = match event.repeatType() {
                MPRepeatType::One => RepeatMode::One,
                MPRepeatType::All => RepeatMode::Queue,
                _ => RepeatMode::Off,
            };
            let engine = engine.clone();
            std::thread::spawn(move || {
                futures::executor::block_on(engine.set_repeat(mode)).ok();
            });
            MPRemoteCommandHandlerStatus::Success
        });
        command.addTargetWithHandler(&handler);
    }
}

pub fn init(engine: &Arc<KoanEngine>, cx: &mut App) {
    report_route(engine);
    let session = follow(engine.clone(), cx);
    answer_repeat(engine.clone());
    let lifecycle_engine = engine.clone();
    cx.on_app_lifecycle(move |phase, cx| match phase {
        AppLifecyclePhase::Background => {
            lifecycle_engine.set_background(true);
            session.unbounded_send(Heard::Left).ok();
        }
        AppLifecyclePhase::Foreground | AppLifecyclePhase::Active => {
            lifecycle_engine.set_background(false);
            // Suspended in the background, the link to the server went with
            // the rest of the app.
            lifecycle_engine.link_nudge();
            if cx.has_global::<Mirror>() {
                collect_shared(cx);
            }
            if matches!(phase, AppLifecyclePhase::Active) {
                session.unbounded_send(Heard::Returned).ok();
                if cx.has_global::<Mirror>() {
                    ask_for_alerts(true, cx);
                }
            }
        }
        _ => {}
    })
    .detach();
    // A lifecycle callback reports changes only, and none made before this
    // one was registered.
    engine.set_background(application_state() == UIApplicationState::Background);
}

/// Tells the engine whether it is playing, which decides what runs in the
/// background, and asks for notifications once a server offers them.
///
/// Called once the app's globals are installed.
pub fn started(engine: Arc<KoanEngine>, cx: &mut App) {
    sweep_inboxes(cx);
    collect_shared(cx);
    let mirror = cx.global::<Mirror>();
    let (playback, connection) = (mirror.playback.clone(), mirror.connection.clone());
    let mut was_playing = None;
    cx.observe(&playback, move |playback, cx| {
        let playing = matches!(playback.read(cx).0.state, koan_runtime::PlayState::Playing);
        if was_playing != Some(playing) {
            was_playing = Some(playing);
            engine.set_playing(playing);
        }
    })
    .detach();
    cx.observe(&connection, |_, cx| {
        ask_for_alerts(application_state() == UIApplicationState::Active, cx)
    })
    .detach();
}
