//! What the menu bar item and the Dock's menu offer, described once: what is
//! playing, its heart and its links, the transport, the outputs of the device
//! in view with their volume and EQ, and the devices to control instead. The
//! everyday part of the app, without its window.
//!
//! `lines` describes it from the mirror's slices, and `follow` describes it
//! again when one of them moves. The Dock is handed each new description,
//! since macOS asks for its menu with nothing to say it is about to; the menu
//! bar item (`status_item`) builds its own as it opens and follows while it is
//! open. The Dock draws in another process, from titles, ticks and submenus
//! alone: details and symbols are the menu bar's, and the volume is a slider
//! there and a submenu of steps in the Dock.

use std::sync::Arc;

use koan_kit::app::platform::{Menu, MenuItem};
use koan_kit::app::{Action, App, Global};
use koan_runtime::{
    KoanEngine, NowPlaying, OutputChoice, OutputsInfo, RepeatMode, SleepTimer, TrackSet,
};

use crate::devices::ControlView;
use crate::engine::{command, reported};
use crate::mirror::Mirror;
use crate::notice::Notice;

/// What choosing a line does.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = koan_quick, no_json)]
pub enum Act {
    PlayPause,
    Next,
    Previous,
    Favourite(i64),
    /// Copies a public link to a track or a record, named for the notice.
    CopyTrackLink(i64, String),
    CopyAlbumLink(i64, String),
    Repeat(RepeatMode),
    Shuffle(bool),
    Sleep(Option<SleepTimer>),
    Output(OutputChoice),
    Volume(u8),
    /// Plays an output through an EQ preset, or untouched.
    Preset(String, Option<String>),
    EditEq(String),
    /// Controls another device, or with none this one again.
    Control(Option<String>),
    MoveMusic(Option<String>),
    Open,
    Settings,
    Quit,
}

/// One line of the menu.
#[derive(Clone, PartialEq, Debug)]
pub enum Line {
    /// What is playing: its title, then its credit and record.
    Playing {
        title: String,
        from: String,
        album: Option<i64>,
    },
    /// Says something and does nothing.
    Note(String),
    Heading(String),
    Separator,
    Item(Item),
    Submenu {
        name: &'static str,
        symbol: &'static str,
        lines: Vec<Line>,
    },
    /// The volume of the renderer in use, 0–100.
    Volume(u8),
}

#[derive(Clone, PartialEq, Debug)]
pub struct Item {
    pub name: String,
    /// Under the name, where there is something to say.
    pub detail: Option<String>,
    /// Why it cannot be chosen, under the pointer: a sentence, where a detail
    /// as long would widen the whole menu.
    pub why: Option<String>,
    /// An SF Symbol's name.
    pub symbol: Option<&'static str>,
    pub checked: bool,
    pub enabled: bool,
    pub act: Act,
}

impl Item {
    fn new(name: impl Into<String>, act: Act) -> Self {
        Self {
            name: name.into(),
            detail: None,
            why: None,
            symbol: None,
            checked: false,
            enabled: true,
            act,
        }
    }

    fn symbol(mut self, symbol: &'static str) -> Self {
        self.symbol = Some(symbol);
        self
    }

    fn detail(mut self, detail: impl Into<Option<String>>) -> Self {
        self.detail = detail.into().filter(|d| !d.is_empty());
        self
    }

    fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

impl From<Item> for Line {
    fn from(item: Item) -> Self {
        Line::Item(item)
    }
}

/// What the menu is described from.
struct View<'a> {
    now: &'a NowPlaying,
    favourite: bool,
    /// `None` until the device in view has said what it plays through.
    outputs: Option<&'a OutputsInfo>,
    /// Why the renderer in use skipped its last track.
    problem: Option<&'a str>,
    control: &'a ControlView,
    /// Why no share link can be made.
    unshareable: Option<&'a str>,
    /// What the app last said, while it stands and no window shows it.
    notice: Option<&'a str>,
}

fn lines(v: &View) -> Vec<Line> {
    let mut lines = Vec::new();
    if let Some(notice) = v.notice {
        lines.extend([Line::Note(notice.to_owned()), Line::Separator]);
    }
    let entry = v.now.entry.as_ref();
    match entry {
        Some(e) => {
            let from: Vec<&str> = [e.artist.as_str(), e.album.as_str()]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect();
            lines.push(Line::Playing {
                title: e.title.clone(),
                from: from.join(" — "),
                album: e.album_id,
            });
            let link = |name, act| Item {
                why: v.unshareable.map(str::to_owned),
                ..Item::new(name, act)
                    .symbol("link")
                    .enabled(v.unshareable.is_none())
            };
            if let Some(track) = e.track_id {
                lines.push(
                    Item::new("Favourite", Act::Favourite(track))
                        .symbol(if v.favourite { "heart.fill" } else { "heart" })
                        .checked(v.favourite)
                        .into(),
                );
                lines.push(
                    link(
                        "Copy Track Link",
                        Act::CopyTrackLink(track, e.title.clone()),
                    )
                    .into(),
                );
            }
            if let Some(album) = e.album_id {
                lines.push(
                    link(
                        "Copy Album Link",
                        Act::CopyAlbumLink(album, e.album.clone()),
                    )
                    .into(),
                );
            }
        }
        None => lines.push(Line::Note("Nothing Playing".into())),
    }

    lines.push(Line::Separator);
    let playing = crate::mirror::playing(v.now);
    let (name, symbol) = if playing {
        ("Pause", "pause.fill")
    } else {
        ("Play", "play.fill")
    };
    for (name, symbol, act) in [
        (name, symbol, Act::PlayPause),
        ("Next", "forward.end.fill", Act::Next),
        ("Previous", "backward.end.fill", Act::Previous),
    ] {
        lines.push(
            Item::new(name, act)
                .symbol(symbol)
                .enabled(entry.is_some())
                .into(),
        );
    }
    lines.push(
        Item::new("Shuffle", Act::Shuffle(!v.now.shuffle))
            .symbol("shuffle")
            .checked(v.now.shuffle)
            .into(),
    );
    lines.push(Line::Submenu {
        name: "Repeat",
        symbol: "repeat",
        lines: [
            ("Off", RepeatMode::Off),
            ("Queue", RepeatMode::Queue),
            ("One", RepeatMode::One),
        ]
        .map(|(name, mode)| {
            Item::new(name, Act::Repeat(mode))
                .checked(v.now.repeat_mode == mode)
                .into()
        })
        .into(),
    });
    lines.push(Line::Submenu {
        name: "Sleep",
        symbol: "moon.zzz",
        lines: sleep(v.now.sleep.is_some()),
    });

    outputs(v, &mut lines);
    remotes(v.control, &mut lines);
    lines
}

fn sleep(set: bool) -> Vec<Line> {
    let mut lines: Vec<Line> = [
        ("In 15 Minutes", SleepTimer::After { minutes: 15 }),
        ("In 30 Minutes", SleepTimer::After { minutes: 30 }),
        ("In 60 Minutes", SleepTimer::After { minutes: 60 }),
        ("At the End of the Track", SleepTimer::EndOfTrack),
        ("At the End of the Record", SleepTimer::EndOfRecord),
    ]
    .map(|(name, timer)| Item::new(name, Act::Sleep(Some(timer))).into())
    .into();
    if set {
        lines.extend([
            Line::Separator,
            Item::new("Cancel", Act::Sleep(None)).into(),
        ]);
    }
    lines
}

/// The output menu of the window (`transport::output_menu`), flat: the
/// device in view's outputs, the one in use ticked, its volume under it where
/// kōan sets one, and its EQ.
fn outputs(v: &View, lines: &mut Vec<Line>) {
    let Some(outputs) = v.outputs else {
        return;
    };
    lines.push(Line::Separator);
    lines.push(Line::Heading(match &outputs.owner {
        Some(owner) => format!("Output on {owner}"),
        None => "Output".into(),
    }));
    lines.push(
        Item::new("System Default", Act::Output(OutputChoice::Default))
            .symbol("speaker.wave.2")
            .checked(outputs.current == OutputChoice::Default)
            .into(),
    );
    let mut in_use = None;
    let devices = outputs.devices.iter().map(|o| {
        let choice = OutputChoice::Device { name: o.id.clone() };
        (o, choice, output_symbol(&o.kind))
    });
    let renderers = outputs.renderers.iter().map(|o| {
        let choice = OutputChoice::Renderer { udn: o.id.clone() };
        (o, choice, "hifispeaker")
    });
    for (output, choice, symbol) in devices.chain(renderers) {
        let chosen = outputs.current == choice;
        let renderer = matches!(choice, OutputChoice::Renderer { .. });
        let detail = if chosen && renderer && outputs.owner.is_none() && v.problem.is_some() {
            v.problem.map(str::to_owned)
        } else if output.busy && !chosen {
            Some("In use by something else".into())
        } else if output.preset.is_some() || output.unsaved {
            Some(crate::transport::preset_name(output))
        } else {
            None
        };
        lines.push(
            Item::new(output.name.clone(), Act::Output(choice))
                .symbol(symbol)
                .detail(detail)
                .checked(chosen)
                .into(),
        );
        if chosen {
            in_use = Some(output);
            if let Some(volume) = outputs.volume.filter(|_| renderer) {
                lines.push(Line::Volume(volume));
            }
        }
    }
    // Its presets, once there are any to choose from.
    let Some(output) = in_use.filter(|_| !outputs.profiles.is_empty()) else {
        return;
    };
    let preset = |name: String, chosen: bool, preset: Option<String>| {
        Item::new(name, Act::Preset(output.id.clone(), preset)).checked(chosen)
    };
    let flat = output.preset.is_none() && !output.unsaved;
    let mut presets = vec![preset("No EQ".into(), flat, None).into(), Line::Separator];
    presets.extend(outputs.profiles.iter().map(|name| {
        let chosen = output.preset.as_ref() == Some(name) && !output.unsaved;
        preset(name.clone(), chosen, Some(name.clone())).into()
    }));
    // Settings edits this Mac's EQs; only the choice crosses to another device.
    if outputs.owner.is_none() {
        presets.extend([
            Line::Separator,
            Item::new("Edit…", Act::EditEq(output.id.clone())).into(),
        ]);
    }
    lines.push(Line::Submenu {
        name: "EQ",
        symbol: "slider.vertical.3",
        lines: presets,
    });
}

/// The control menu of the window (`devices::control_menu`), flat. Left out
/// while there is no other device.
fn remotes(control: &ControlView, lines: &mut Vec<Line>) {
    if control.devices.is_empty() && control.target.is_none() {
        return;
    }
    lines.push(Line::Separator);
    lines.push(Line::Heading("Remotes".into()));
    lines.push(
        Item::new("This Mac", Act::Control(None))
            .symbol("laptopcomputer")
            .checked(control.target.is_none())
            .into(),
    );
    for device in &control.devices {
        let chosen = control.target.as_deref() == Some(device.id.as_str());
        let reachable = device.problem.is_none() && (device.awake || device.wakeable);
        lines.push(
            Item::new(device.name.clone(), Act::Control(Some(device.id.clone())))
                .symbol(device_symbol(&device.platform))
                // Setting an Apple TV up to be woken takes a sheet of the
                // window's, so here it is only out of reach.
                .detail(if !reachable && device.tv_pairable && !device.tv_paired {
                    "asleep".to_owned()
                } else {
                    crate::devices::detail(device, control.now)
                })
                .checked(chosen)
                .enabled(reachable || chosen)
                .into(),
        );
    }
    let mut to = Vec::new();
    if control.can_move(None) {
        to.push(Item::new("This Mac", Act::MoveMusic(None)).into());
    }
    to.extend(
        control
            .devices
            .iter()
            .filter(|d| control.can_move(Some(d)))
            .map(|d| Item::new(d.name.clone(), Act::MoveMusic(Some(d.id.clone()))).into()),
    );
    if !to.is_empty() {
        lines.push(Line::Submenu {
            name: "Move Music To",
            symbol: "arrow.turn.up.forward.iphone",
            lines: to,
        });
    }
}

/// The app's own lines, which the Dock has of its own.
pub fn app_lines() -> [Line; 4] {
    [
        Line::Separator,
        Item::new("Open kōan", Act::Open).symbol("macwindow").into(),
        Item::new("Settings…", Act::Settings).symbol("gear").into(),
        Item::new("Quit kōan", Act::Quit).symbol("power").into(),
    ]
}

/// An output's symbol by how it is connected, as `transport::output_icon`.
fn output_symbol(kind: &str) -> &'static str {
    match kind {
        "builtin" => "laptopcomputer",
        "usb" => "cable.connector",
        "bluetooth" => "headphones",
        "airplay" => "airplay.audio",
        "display" => "display",
        _ => "hifispeaker",
    }
}

/// A device's symbol by its platform, as `devices::platform_icon`.
fn device_symbol(platform: &str) -> &'static str {
    match platform {
        "ios" => "iphone",
        "tvos" => "appletv",
        "macos" => "laptopcomputer",
        _ => "desktopcomputer",
    }
}

/// `lines` as the Dock can show them.
fn dock(lines: &[Line]) -> Vec<MenuItem> {
    let item = |name: String, checked: bool, enabled: bool, act: &Act| MenuItem::Action {
        name: name.into(),
        action: Box::new(act.clone()),
        os_action: None,
        checked,
        disabled: !enabled,
    };
    let said = |text: &str| item(text.to_owned(), false, false, &Act::Open);
    lines
        .iter()
        .flat_map(|line| match line {
            Line::Playing { title, from, .. } => {
                let mut said = vec![said(title), said(from)];
                said.truncate(if from.is_empty() { 1 } else { 2 });
                said
            }
            Line::Note(text) | Line::Heading(text) => vec![said(text)],
            Line::Separator => vec![MenuItem::separator()],
            Line::Item(i) => vec![item(i.name.clone(), i.checked, i.enabled, &i.act)],
            Line::Submenu { name, lines, .. } => {
                vec![MenuItem::submenu(Menu::new(*name).items(dock(lines)))]
            }
            Line::Volume(volume) => {
                let steps = (0..=100u8)
                    .rev()
                    .step_by(10)
                    .map(|to| item(format!("{to}%"), to == *volume, true, &Act::Volume(to)));
                vec![MenuItem::submenu(
                    Menu::new(format!("Volume {volume}%")).items(steps),
                )]
            }
        })
        .collect()
}

struct QuickMenu {
    lines: Vec<Line>,
    /// The favourite tracks' ids as last read, read again when the library
    /// changes or a favourite is toggled.
    favourites: std::collections::HashSet<i64>,
    /// Bumped by each read, so an answer to an older one is dropped.
    reads: u64,
}

impl Global for QuickMenu {}

/// The menu as last described.
pub fn current(cx: &App) -> Vec<Line> {
    cx.try_global::<QuickMenu>()
        .map(|menu| menu.lines.clone())
        .unwrap_or_default()
}

/// Follows the mirror and answers the Dock. Once the mirror is installed.
pub fn follow(cx: &mut App) {
    cx.set_global(QuickMenu {
        lines: Vec::new(),
        favourites: Default::default(),
        reads: 0,
    });
    let mirror = cx.global::<Mirror>().clone();
    cx.observe(&mirror.playback, |_, cx| describe(cx)).detach();
    cx.observe(&mirror.outputs, |_, cx| describe(cx)).detach();
    cx.observe(&mirror.renderers, |_, cx| describe(cx)).detach();
    cx.observe(&mirror.devices, |_, cx| describe(cx)).detach();
    cx.observe(&mirror.connection, |_, cx| describe(cx))
        .detach();
    // The queue moves with every download; the menu asks only whether there
    // is one.
    let mut queued = false;
    cx.observe(&mirror.queue, move |queue, cx| {
        let now = !queue.read(cx).items.is_empty();
        if std::mem::replace(&mut queued, now) != now {
            describe(cx);
        }
    })
    .detach();
    cx.observe(&mirror.library, |_, cx| read_favourites(cx))
        .detach();
    cx.observe_global::<crate::library::feed::FavouritesMoved>(read_favourites)
        .detach();
    cx.observe_global::<Notice>(describe).detach();
    // Global handlers run while GPUI holds the window, so what reaches into
    // it waits until it is handed back.
    cx.on_action(|act: &Act, cx| {
        let act = act.clone();
        cx.defer(move |cx| run(act, cx));
    });
    read_favourites(cx);
    describe(cx);
}

/// Reads the favourite tracks again, then the menu.
fn read_favourites(cx: &mut App) {
    let menu = cx.global_mut::<QuickMenu>();
    menu.reads += 1;
    let read = menu.reads;
    let ids = crate::engine::engine(cx).favourite_track_ids();
    cx.spawn(async move |cx| {
        let Ok(ids) = ids.await else {
            return;
        };
        cx.update(|cx| {
            let menu = cx.global_mut::<QuickMenu>();
            if menu.reads != read {
                return;
            }
            menu.favourites = ids.into_iter().collect();
            describe(cx);
        });
    })
    .detach();
}

/// Describes the menu again, and hands it on where it differs.
pub fn describe(cx: &mut App) {
    let next = {
        let mirror = cx.global::<Mirror>();
        let now = &mirror.playback.read(cx).0;
        let track = now.entry.as_ref().and_then(|e| e.track_id);
        lines(&View {
            now,
            favourite: track.is_some_and(|t| cx.global::<QuickMenu>().favourites.contains(&t)),
            outputs: mirror.outputs.read(cx).0.as_ref(),
            problem: mirror
                .renderers
                .read(cx)
                .0
                .output
                .as_ref()
                .and_then(|o| o.problem.as_deref()),
            control: &ControlView::read(cx),
            unshareable: crate::library::actions::share_links_unavailable(cx).as_deref(),
            notice: unseen_notice(cx).map(|(text, _)| text.as_ref()),
        })
    };
    let menu = cx.global_mut::<QuickMenu>();
    if menu.lines == next {
        return;
    }
    menu.lines = next.clone();
    cx.set_dock_menu(dock(&next));
    super::status_item::show(next, cx);
}

/// What the app last said, while it stands and no window of kōan's is in
/// front to show it.
pub fn unseen_notice(cx: &App) -> Option<&(koan_kit::app::SharedString, crate::theme::Tone)> {
    cx.active_window()
        .is_none()
        .then(|| cx.try_global::<Notice>()?.text.as_ref())
        .flatten()
}

/// Does what a line asks, from either menu.
pub fn run(act: Act, cx: &mut App) {
    match act {
        Act::PlayPause => command(cx, "play or pause", |e| e.toggle_play_pause()),
        Act::Next => command(cx, "next", |e| e.next()),
        Act::Previous => command(cx, "previous", |e| e.previous()),
        Act::Favourite(id) => {
            let toggled = crate::engine::engine(cx).toggle_favourite(id);
            cx.spawn(async move |cx| match toggled.await {
                // The pages read again, and so does this menu.
                Ok(_) => cx.update(crate::library::feed::favourites_moved),
                Err(e) => log::warn!("favourite: {e}"),
            })
            .detach();
        }
        Act::CopyTrackLink(id, name) => copy_link(TrackSet::Tracks { ids: vec![id] }, name, cx),
        Act::CopyAlbumLink(id, name) => copy_link(TrackSet::Album { id }, name, cx),
        Act::Repeat(mode) => command(cx, "repeat", move |e| e.set_repeat(mode)),
        Act::Shuffle(on) => command(cx, "shuffle", move |e| e.set_shuffle(on)),
        Act::Sleep(Some(timer)) => command(cx, "sleep timer", move |e| e.set_sleep_timer(timer)),
        Act::Sleep(None) => command(cx, "cancel sleep timer", |e| e.cancel_sleep_timer()),
        Act::Output(choice) => reported(cx, "select output", move |e| e.select_output(choice)),
        Act::Volume(to) => command(cx, "volume", move |e| e.set_output_volume(to)),
        Act::Preset(device, preset) => reported(cx, "EQ preset", move |e| {
            e.set_output_preset(device, preset)
        }),
        Act::EditEq(device) => {
            cx.activate(true);
            crate::settings::open_eq(Some(device), cx);
        }
        Act::Control(id) => crate::devices::control(id, cx),
        Act::MoveMusic(to) => crate::devices::move_music(to, cx),
        Act::Open => super::to_front(cx),
        Act::Settings => {
            cx.activate(true);
            crate::settings::open(cx);
        }
        Act::Quit => cx.quit(),
    }
}

fn copy_link(set: TrackSet, name: String, cx: &mut App) {
    let engine: Arc<KoanEngine> = crate::engine::engine(cx);
    let name = Some(name).filter(|n| !n.is_empty());
    crate::library::actions::copy_share_link(engine, vec![set], name, cx);
}

#[cfg(test)]
mod tests {
    use koan_runtime::{DeviceInfo, EntryStatus, OutputInfo, PlayState, QueueItem, RunRole};

    use super::*;

    fn output(id: &str, name: &str, kind: &str) -> OutputInfo {
        OutputInfo {
            id: id.into(),
            name: name.into(),
            kind: kind.into(),
            detail: String::new(),
            busy: false,
            preset: None,
            unsaved: false,
        }
    }

    fn outputs_info() -> OutputsInfo {
        OutputsInfo {
            owner: None,
            devices: vec![output("Built-in", "Built-in", "builtin")],
            renderers: vec![output("uuid:1", "Kitchen", "upnp")],
            current: OutputChoice::Renderer {
                udn: "uuid:1".into(),
            },
            volume: Some(40),
            profiles: Vec::new(),
            dsp_enabled: true,
        }
    }

    fn device(id: &str, awake: bool) -> DeviceInfo {
        DeviceInfo {
            id: id.into(),
            name: id.into(),
            platform: "ios".into(),
            account: true,
            owner: None,
            nearby: false,
            awake,
            asleep: !awake,
            wakeable: false,
            tv_paired: false,
            tv_pairable: false,
            last_seen: None,
            waking: None,
            wake_failed: None,
            same_library: true,
            state: PlayState::Stopped,
            title: None,
            artist: None,
            artist_credit: Vec::new(),
            album: None,
            track_id: None,
            album_id: None,
            position_ms: 0,
            duration_ms: 0,
            problem: None,
        }
    }

    fn control(devices: Vec<DeviceInfo>, target: Option<&str>) -> ControlView {
        ControlView {
            devices,
            target: target.map(str::to_owned),
            reach: None,
            has_queue: true,
            through_server: true,
            network_blocked: false,
            now: 0,
        }
    }

    fn playing() -> NowPlaying {
        NowPlaying {
            state: PlayState::Playing,
            entry: Some(QueueItem {
                queue_item_id: "q".into(),
                track_id: Some(7),
                album_id: Some(3),
                artist_id: None,
                album_artist_id: None,
                title: "Windowlicker".into(),
                artist: "Aphex Twin".into(),
                album_artist: String::new(),
                artist_credit: Vec::new(),
                album_artist_credit: Vec::new(),
                credit_differs: false,
                run: RunRole::Alone,
                album: String::new(),
                year: None,
                codec: None,
                track_number: None,
                disc: None,
                duration_ms: None,
                status: EntryStatus::Playing,
                playlist_entry_id: None,
                failure_reason: None,
                on_server: true,
                on_disk: true,
            }),
            ..crate::mirror::idle()
        }
    }

    fn described(
        now: &NowPlaying,
        outputs: Option<&OutputsInfo>,
        control: &ControlView,
    ) -> Vec<Line> {
        lines(&View {
            now,
            favourite: false,
            outputs,
            problem: None,
            control,
            unshareable: None,
            notice: None,
        })
    }

    fn item<'a>(lines: &'a [Line], act: &Act) -> &'a Item {
        lines
            .iter()
            .find_map(|l| match l {
                Line::Item(i) if i.act == *act => Some(i),
                _ => None,
            })
            .expect("a line that does it")
    }

    #[test]
    fn the_output_in_use_is_ticked_with_its_volume_under_it() {
        let outputs = outputs_info();
        let lines = described(&playing(), Some(&outputs), &control(Vec::new(), None));
        let kitchen = Act::Output(outputs.current.clone());
        assert!(item(&lines, &kitchen).checked);
        assert!(!item(&lines, &Act::Output(OutputChoice::Default)).checked);
        let at = lines
            .iter()
            .position(|l| matches!(l, Line::Item(i) if i.act == kitchen))
            .unwrap();
        assert_eq!(lines[at + 1], Line::Volume(40));
    }

    #[test]
    fn a_device_out_of_reach_cannot_be_chosen_unless_it_is_the_one_controlled() {
        let devices = vec![device("phone", true), device("tablet", false)];
        let tablet = Act::Control(Some("tablet".into()));
        let lines = described(&playing(), None, &control(devices.clone(), None));
        assert!(item(&lines, &Act::Control(Some("phone".into()))).enabled);
        assert!(!item(&lines, &tablet).enabled);
        let lines = described(&playing(), None, &control(devices, Some("tablet")));
        let tablet = item(&lines, &tablet);
        assert!(tablet.enabled && tablet.checked);
    }

    #[test]
    fn no_other_devices_leaves_the_section_out() {
        let lines = described(&playing(), None, &control(Vec::new(), None));
        assert!(!lines.contains(&Line::Heading("Remotes".into())));
    }

    #[test]
    fn nothing_playing_leaves_nothing_to_play_or_share() {
        let idle = crate::mirror::idle();
        let lines = described(&idle, None, &control(Vec::new(), None));
        assert!(!item(&lines, &Act::PlayPause).enabled);
        assert!(!lines.iter().any(|l| matches!(
            l,
            Line::Item(Item {
                act: Act::Favourite(_) | Act::CopyTrackLink(..),
                ..
            })
        )));
    }

    #[test]
    fn a_track_on_its_way_is_playing() {
        let now = NowPlaying {
            state: PlayState::Stopped,
            waiting: true,
            ..playing()
        };
        let lines = described(&now, None, &control(Vec::new(), None));
        assert_eq!(item(&lines, &Act::PlayPause).name, "Pause");
    }

    #[test]
    fn another_devices_eq_is_chosen_here_and_not_edited() {
        let edits = |outputs: &OutputsInfo| {
            let lines = described(&playing(), Some(outputs), &control(Vec::new(), None));
            let eq = lines.into_iter().find_map(|l| match l {
                Line::Submenu {
                    name: "EQ", lines, ..
                } => Some(lines),
                _ => None,
            });
            eq.expect("the presets are offered")
                .iter()
                .any(|l| matches!(l, Line::Item(i) if matches!(i.act, Act::EditEq(_))))
        };
        let mut outputs = outputs_info();
        outputs.profiles = vec!["Harman".into()];
        assert!(edits(&outputs));
        outputs.owner = Some("Phone".into());
        assert!(!edits(&outputs));
    }

    #[test]
    fn the_dock_says_what_it_cannot_draw() {
        let lines = [
            Line::Playing {
                title: "Windowlicker".into(),
                from: String::new(),
                album: None,
            },
            Line::Volume(40),
        ];
        let dock = dock(&lines);
        assert_eq!(dock.len(), 2, "no empty line for a credit it lacks");
        let MenuItem::Submenu(volume) = &dock[1] else {
            panic!("the volume is a submenu there");
        };
        assert_eq!(volume.name.as_ref(), "Volume 40%");
        let ticked: Vec<bool> = volume
            .items
            .iter()
            .map(|i| matches!(i, MenuItem::Action { checked: true, .. }))
            .collect();
        assert_eq!(ticked.iter().filter(|t| **t).count(), 1);
    }
}
