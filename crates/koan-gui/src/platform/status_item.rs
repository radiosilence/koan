//! The menu bar item kōan keeps while it is kept running: the ensō, drawn as
//! far round as the track has played with what the player is doing in its
//! middle, and the everyday menu (`quick_menu`). GPUI has no status item, so
//! this is AppKit's `NSStatusItem`.
//!
//! The menu is built as it opens and changed line by line while it is open:
//! renderers arrive over the seconds after it opens, and lines that stay keep
//! their place under the pointer. The icon is drawn again only when it would
//! look different, on a timer set for the moment the playhead reaches the next
//! step of the ring; at rest nothing runs.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use futures_channel::mpsc::{UnboundedSender, unbounded};
use koan_kit::app::*;
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel,
};
use objc2_app_kit::{
    NSAccessibility as _, NSAutoresizingMaskOptions, NSCellImagePosition, NSControlStateValueOn,
    NSFont, NSImage, NSImageView, NSMenu, NSMenuDelegate, NSMenuItem, NSSlider, NSStatusBar,
    NSStatusItem, NSTextAlignment, NSTextField, NSVariableStatusItemLength, NSView,
};
use objc2_foundation::{NSData, NSPoint, NSRect, NSSize, NSString};

use super::quick_menu::{self, Act, Item, Line};
use super::residency::Residency;
use crate::components::{EnsoCentre, enso_dial_svg};
use crate::mirror::Mirror;
use crate::theme::Tone;

/// The icon's side, as the system's own menu bar icons fill it.
const ICON: f64 = 18.0;
/// The ring's steps: each about a point and a half of its length.
const STEPS: u64 = 48;
/// The sleeve's side in the menu, beside two lines of text.
const SLEEVE: f64 = 32.0;
/// The longest title beside the icon, in characters: macOS takes an item out
/// of a menu bar it no longer fits in.
const TITLE: usize = 36;
/// How long the volume slider rests before the renderer is told: each telling
/// is a request to it that the player waits out.
const VOLUME_REST: Duration = Duration::from_millis(120);
/// How long after that the slider goes back to what the renderer says, where
/// it has not said what was asked: it may have refused, or been there already.
const VOLUME_ANSWER: Duration = Duration::from_secs(2);

/// What the menu tells the task that answers it.
enum Heard {
    Opened,
    Chosen(Act),
    Volume(u8),
}

/// The volume line's parts, kept while its line is in the menu.
struct Volume {
    slider: Retained<NSSlider>,
    label: Retained<NSTextField>,
    /// What the slider was moved to, until the renderer says as much: what it
    /// said before that is on its way back from an earlier move.
    asked: Option<u8>,
}

struct Held {
    tell: UnboundedSender<Heard>,
    /// The menu as last described.
    lines: Vec<Line>,
    /// The lines in the menu, while it is open.
    built: Vec<Line>,
    open: bool,
    /// What each item does, by its tag. Emptied as the menu is next built.
    acts: Vec<Act>,
    volume: Option<Volume>,
    /// The record playing and its sleeve.
    sleeve: Option<(i64, Retained<NSImage>)>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "KoanStatusTarget"]
    #[ivars = RefCell<Held>]
    struct Target;

    // SAFETY: the protocol asks nothing more of an NSObject.
    unsafe impl NSObjectProtocol for Target {}

    // SAFETY: each method is declared as the protocol declares it.
    unsafe impl NSMenuDelegate for Target {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            self.build(menu);
        }

        #[unsafe(method(menuWillOpen:))]
        fn menu_will_open(&self, _menu: &NSMenu) {
            let mut held = self.ivars().borrow_mut();
            held.open = true;
            held.tell.unbounded_send(Heard::Opened).ok();
        }

        #[unsafe(method(menuDidClose:))]
        fn menu_did_close(&self, _menu: &NSMenu) {
            self.ivars().borrow_mut().open = false;
        }
    }

    impl Target {
        #[unsafe(method(chosen:))]
        fn chosen(&self, item: &NSMenuItem) {
            let held = self.ivars().borrow();
            let act = usize::try_from(item.tag())
                .ok()
                .and_then(|tag| held.acts.get(tag));
            if let Some(act) = act {
                held.tell.unbounded_send(Heard::Chosen(act.clone())).ok();
            }
        }

        #[unsafe(method(volumeMoved:))]
        fn volume_moved(&self, slider: &NSSlider) {
            let to = slider.integerValue().clamp(0, 100) as u8;
            let mut held = self.ivars().borrow_mut();
            let Some(volume) = held.volume.as_mut() else {
                return;
            };
            if volume.asked.replace(to) != Some(to) {
                volume.label.setStringValue(&percent(to));
                held.tell.unbounded_send(Heard::Volume(to)).ok();
            }
        }
    }
);

impl Target {
    fn new(tell: UnboundedSender<Heard>, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(RefCell::new(Held {
            tell,
            lines: Vec::new(),
            built: Vec::new(),
            open: false,
            acts: Vec::new(),
            volume: None,
            sleeve: None,
        }));
        // SAFETY: `init` of NSObject, on an instance whose fields are set.
        unsafe { msg_send![super(this), init] }
    }

    /// Makes `menu` afresh from the lines as they are now.
    fn build(&self, menu: &NSMenu) {
        let lines = {
            let mut held = self.ivars().borrow_mut();
            held.acts.clear();
            held.volume = None;
            held.built = held.lines.clone();
            held.built.clone()
        };
        menu.removeAllItems();
        for line in &lines {
            menu.addItem(&self.item(line));
        }
    }

    /// The menu is to show `lines`: at once if it is open, else as it opens.
    fn show(&self, menu: &NSMenu, lines: Vec<Line>) {
        let built = {
            let mut held = self.ivars().borrow_mut();
            held.lines = lines.clone();
            if !held.open {
                return;
            }
            std::mem::replace(&mut held.built, lines.clone())
        };
        // Only the lines between the first and the last that differ are made
        // again.
        let (head, tail) = unmoved(&built, &lines);
        for _ in head..built.len() - tail {
            menu.removeItemAtIndex(head as isize);
        }
        for (at, line) in lines.iter().enumerate().take(lines.len() - tail).skip(head) {
            menu.insertItem_atIndex(&self.item(line), at as isize);
        }
        if let Some(Line::Volume(now)) = lines.iter().find(|l| matches!(l, Line::Volume(_)))
            && let Some(volume) = &mut self.ivars().borrow_mut().volume
        {
            if volume.asked == Some(*now) {
                volume.asked = None;
            } else if volume.asked.is_none() {
                volume.slider.setIntegerValue(isize::from(*now));
                volume.label.setStringValue(&percent(*now));
            }
        }
    }

    /// The slider shows what the renderer says again.
    fn settle_volume(&self) {
        let held = &mut *self.ivars().borrow_mut();
        let now = held.built.iter().find_map(|l| match l {
            Line::Volume(now) => Some(*now),
            _ => None,
        });
        if let (Some(volume), Some(now)) = (&mut held.volume, now) {
            volume.asked = None;
            volume.slider.setIntegerValue(isize::from(now));
            volume.label.setStringValue(&percent(now));
        }
    }

    /// The sleeve of the record playing, for the menu's first line.
    fn set_sleeve(&self, menu: &NSMenu, album: i64, sleeve: Retained<NSImage>) {
        let at = {
            let mut held = self.ivars().borrow_mut();
            held.sleeve = Some((album, sleeve.clone()));
            held.built
                .iter()
                .position(|l| matches!(l, Line::Playing { album: Some(a), .. } if *a == album))
                .filter(|_| held.open)
        };
        if let Some(item) = at.and_then(|at| menu.itemAtIndex(at as isize)) {
            item.setImage(Some(&sleeve));
        }
    }

    fn item(&self, line: &Line) -> Retained<NSMenuItem> {
        let mtm = self.mtm();
        match line {
            Line::Separator => NSMenuItem::separatorItem(mtm),
            Line::Heading(text) => {
                NSMenuItem::sectionHeaderWithTitle(&NSString::from_str(text), mtm)
            }
            Line::Note(text) => {
                let item = plain(text, mtm);
                item.setEnabled(false);
                item
            }
            // The track opens kōan: the one line here that is about the
            // window rather than instead of it.
            Line::Playing { title, from, album } => {
                let item = self.act(title, Act::Open);
                if !from.is_empty() {
                    item.setSubtitle(Some(&NSString::from_str(from)));
                }
                let sleeve = self
                    .ivars()
                    .borrow()
                    .sleeve
                    .as_ref()
                    .filter(|(of, _)| Some(*of) == *album)
                    .map(|(_, sleeve)| sleeve.clone())
                    .or_else(|| symbol("music.note"));
                item.setImage(sleeve.as_deref());
                item
            }
            Line::Item(Item {
                name,
                detail,
                why,
                symbol: glyph,
                checked,
                enabled,
                act,
            }) => {
                let item = self.act(name, act.clone());
                item.setEnabled(*enabled);
                if let Some(detail) = detail {
                    item.setSubtitle(Some(&NSString::from_str(detail)));
                }
                if let Some(why) = why {
                    item.setToolTip(Some(&NSString::from_str(why)));
                }
                if let Some(glyph) = glyph {
                    item.setImage(symbol(glyph).as_deref());
                }
                if *checked {
                    item.setState(NSControlStateValueOn);
                }
                item
            }
            Line::Submenu {
                name,
                symbol: glyph,
                lines,
            } => {
                let item = plain(name, mtm);
                item.setImage(symbol(glyph).as_deref());
                let menu = NSMenu::new(mtm);
                menu.setAutoenablesItems(false);
                for line in lines {
                    menu.addItem(&self.item(line));
                }
                item.setSubmenu(Some(&menu));
                item
            }
            Line::Volume(volume) => {
                let item = NSMenuItem::new(mtm);
                item.setView(Some(&self.volume(*volume)));
                item
            }
        }
    }

    /// An item that does `act`.
    fn act(&self, name: &str, act: Act) -> Retained<NSMenuItem> {
        let item = plain(name, self.mtm());
        let tag = {
            let acts = &mut self.ivars().borrow_mut().acts;
            acts.push(act);
            acts.len() as isize - 1
        };
        item.setTag(tag);
        // SAFETY: the target answers the action, and outlives the menu that
        // holds the item.
        unsafe {
            item.setTarget(Some(self));
            item.setAction(Some(sel!(chosen:)));
        }
        item
    }

    /// The volume line: a speaker, a slider and the figure, laid out to the
    /// menu's width.
    fn volume(&self, now: u8) -> Retained<NSView> {
        let mtm = self.mtm();
        const WIDTH: f64 = 260.0;
        const HEIGHT: f64 = 28.0;
        // Where the items' images start, and the width their titles leave.
        const LEFT: f64 = 24.0;
        const GLYPH: f64 = 18.0;
        const FIGURE: f64 = 40.0;
        const RIGHT: f64 = 14.0;
        let frame = |x: f64, width: f64, height: f64| {
            NSRect::new(
                NSPoint::new(x, (HEIGHT - height) / 2.0),
                NSSize::new(width, height),
            )
        };
        let row = NSView::initWithFrame(NSView::alloc(mtm), frame(0.0, WIDTH, HEIGHT));
        row.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        if let Some(speaker) = symbol("speaker.wave.2.fill") {
            let speaker = NSImageView::imageViewWithImage(&speaker, mtm);
            speaker.setFrame(frame(LEFT, GLYPH, GLYPH));
            row.addSubview(&speaker);
        }
        // SAFETY: the target answers the action, and outlives the menu that
        // holds the slider.
        let slider = unsafe {
            NSSlider::sliderWithValue_minValue_maxValue_target_action(
                f64::from(now),
                0.0,
                100.0,
                Some(self),
                Some(sel!(volumeMoved:)),
                mtm,
            )
        };
        slider.setContinuous(true);
        let from = LEFT + GLYPH + 8.0;
        slider.setFrame(frame(from, WIDTH - from - FIGURE - RIGHT - 4.0, 20.0));
        slider.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        slider.setAccessibilityLabel(Some(&NSString::from_str("Volume")));
        row.addSubview(&slider);
        let label = NSTextField::labelWithString(&percent(now), mtm);
        label.setFont(Some(&NSFont::monospacedDigitSystemFontOfSize_weight(
            NSFont::smallSystemFontSize(),
            0.0,
        )));
        label.setAlignment(NSTextAlignment::Right);
        label.setFrame(frame(WIDTH - FIGURE - RIGHT, FIGURE, 16.0));
        label.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
        row.addSubview(&label);
        self.ivars().borrow_mut().volume = Some(Volume {
            slider,
            label,
            asked: None,
        });
        row
    }
}

/// How many lines at the head and at the tail of `next` are as they were in
/// `last`. The volume is one line whatever it says: its slider is moved, not
/// made again under the pointer dragging it.
fn unmoved(last: &[Line], next: &[Line]) -> (usize, usize) {
    let same =
        |(a, b): &(&Line, &Line)| a == b || matches!((a, b), (Line::Volume(_), Line::Volume(_)));
    let head = last.iter().zip(next).take_while(same).count();
    let rest = last.len().min(next.len()) - head;
    let tail = last
        .iter()
        .rev()
        .zip(next.iter().rev())
        .take(rest)
        .take_while(same)
        .count();
    (head, tail)
}

fn percent(volume: u8) -> Retained<NSString> {
    NSString::from_str(&format!("{volume}%"))
}

fn plain(title: &str, mtm: MainThreadMarker) -> Retained<NSMenuItem> {
    let item = NSMenuItem::new(mtm);
    item.setTitle(&NSString::from_str(title));
    item
}

fn symbol(name: &str) -> Option<Retained<NSImage>> {
    NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None)
}

/// What the icon shows.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Face {
    /// How far round the ring is drawn, of `STEPS`.
    step: u64,
    centre: EnsoCentre,
}

impl Face {
    const IDLE: Face = Face {
        step: STEPS,
        centre: EnsoCentre::Empty,
    };

    /// The icon `position` into a track `duration` long. Whole where the
    /// length is not known.
    fn playing(position: u64, duration: u64, playing: bool) -> Self {
        Self {
            step: (position * STEPS)
                .checked_div(duration)
                .map_or(STEPS, |step| step.min(STEPS)),
            centre: if playing {
                EnsoCentre::Playing
            } else {
                EnsoCentre::Paused
            },
        }
    }

    /// Until a playhead at `position` reaches the ring's next step.
    fn next(&self, position: u64, duration: u64) -> Option<Duration> {
        (self.step < STEPS).then(|| {
            let at = ((self.step + 1) * duration).div_ceil(STEPS);
            Duration::from_millis(at.saturating_sub(position).max(1))
        })
    }

    /// A template image, which the menu bar tints for its appearance.
    fn image(&self) -> Option<Retained<NSImage>> {
        let svg = enso_dial_svg(self.step as f32 / STEPS as f32, self.centre);
        let image = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(svg.as_bytes()))?;
        image.setSize(NSSize::new(ICON, ICON));
        image.setTemplate(true);
        Some(image)
    }
}

/// The item, while it is in the menu bar; dropped, it leaves it.
pub struct StatusItem {
    item: Retained<NSStatusItem>,
    menu: Retained<NSMenu>,
    target: Retained<Target>,
    face: Option<Face>,
    /// The words beside the icon, and under the pointer.
    title: String,
    tip: String,
    /// Draws the ring's next step.
    _step: Option<Task<()>>,
    /// The record whose sleeve was last asked for.
    sleeve_of: Option<i64>,
    _following: [Subscription; 5],
    _answers: Task<()>,
}

impl Drop for StatusItem {
    fn drop(&mut self) {
        NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
    }
}

impl StatusItem {
    /// Puts the item in the menu bar. `None` off the main thread.
    pub fn install(cx: &mut App) -> Option<StatusItem> {
        let mtm = MainThreadMarker::new()?;
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        if let Some(button) = item.button(mtm) {
            button.setImagePosition(NSCellImagePosition::ImageLeading);
        }
        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        let (tell, mut heard) = unbounded();
        let target = Target::new(tell, mtm);
        menu.setDelegate(Some(ProtocolObject::from_ref(&*target)));
        item.setMenu(Some(&menu));

        let answers = cx.spawn(async move |cx| {
            let mut volume = None;
            while let Some(heard) = heard.next().await {
                match heard {
                    // As the window's own menu does: the ages are told as of
                    // now, and the list follows as outputs answer.
                    Heard::Opened => cx.update(|cx| {
                        quick_menu::describe(cx);
                        crate::transport::ask_outputs(cx);
                    }),
                    Heard::Chosen(act) => cx.update(|cx| quick_menu::run(act, cx)),
                    Heard::Volume(to) => {
                        volume = Some(cx.spawn(async move |cx| {
                            cx.background_executor().timer(VOLUME_REST).await;
                            cx.update(|cx| quick_menu::run(Act::Volume(to), cx));
                            cx.background_executor().timer(VOLUME_ANSWER).await;
                            cx.update(|cx| {
                                if let Some(item) = status(cx) {
                                    item.target.settle_volume();
                                }
                            });
                        }));
                    }
                }
            }
            drop(volume);
        });
        let mirror = cx.global::<Mirror>().clone();
        let following = [
            cx.observe(&mirror.playback, |_, cx| draw(cx)),
            cx.observe(&mirror.playhead, |_, cx| draw(cx)),
            cx.observe(&mirror.outputs, |_, cx| draw(cx)),
            cx.observe(&mirror.devices, |_, cx| draw(cx)),
            cx.observe_global::<crate::notice::Notice>(draw),
        ];
        // Once the item is where they look for it.
        cx.defer(|cx| {
            show(quick_menu::current(cx), cx);
            draw(cx);
        });
        Some(StatusItem {
            item,
            menu,
            target,
            face: None,
            title: String::new(),
            tip: String::new(),
            _step: None,
            sleeve_of: None,
            _following: following,
            _answers: answers,
        })
    }

    /// Puts `face`, `title` and `tip` on the button, those that changed.
    fn set(&mut self, face: Face, title: String, tip: String) {
        let Some(button) = MainThreadMarker::new().and_then(|mtm| self.item.button(mtm)) else {
            return;
        };
        if self.face != Some(face) {
            self.face = Some(face);
            button.setImage(face.image().as_deref());
        }
        if self.title != title {
            button.setTitle(&NSString::from_str(&title));
            self.title = title;
        }
        if self.tip != tip {
            button.setToolTip(Some(&NSString::from_str(&tip)));
            button.setAccessibilityLabel(Some(&NSString::from_str(&tip)));
            self.tip = tip;
        }
    }
}

fn status(cx: &mut App) -> Option<&mut StatusItem> {
    cx.has_global::<Residency>()
        .then(|| cx.global_mut::<Residency>().status_mut())
        .flatten()
}

/// The everyday menu is now `lines`.
pub fn show(mut lines: Vec<Line>, cx: &mut App) {
    let album = lines.iter().find_map(|l| match l {
        Line::Playing { album, .. } => *album,
        _ => None,
    });
    let Some(item) = status(cx) else {
        return;
    };
    lines.extend(quick_menu::app_lines());
    item.target.show(&item.menu, lines);
    fetch_sleeve(album, cx);
}

/// Fetches the sleeve of the record playing, once for each.
fn fetch_sleeve(album: Option<i64>, cx: &mut App) {
    let Some(item) = status(cx) else {
        return;
    };
    if std::mem::replace(&mut item.sleeve_of, album) == album {
        return;
    }
    let Some(album) = album else {
        return;
    };
    let art = crate::engine::engine(cx).album_cover_art(album, Some(SLEEVE as u32 * 2));
    cx.spawn(async move |cx| {
        let art = match art.await {
            Ok(Some(art)) => art,
            Ok(None) => return,
            // Nothing is known of it: asked again when the menu next changes.
            Err(e) => {
                log::debug!("menu bar sleeve: {e}");
                return cx.update(|cx| {
                    if let Some(item) = status(cx).filter(|i| i.sleeve_of == Some(album)) {
                        item.sleeve_of = None;
                    }
                });
            }
        };
        cx.update(|cx| {
            let data = NSData::with_bytes(&art.data);
            let Some(sleeve) = NSImage::initWithData(NSImage::alloc(), &data) else {
                return;
            };
            let NSSize { width, height } = sleeve.size();
            let scale = SLEEVE / width.max(height).max(1.0);
            sleeve.setSize(NSSize::new(width * scale, height * scale));
            if let Some(item) = status(cx).filter(|i| i.sleeve_of == Some(album)) {
                item.target.set_sleeve(&item.menu, album, sleeve);
            }
        });
    })
    .detach();
}

/// Draws the icon as things are now, and again when the playhead reaches the
/// ring's next step.
pub fn draw(cx: &mut App) {
    let mirror = cx.global::<Mirror>();
    let now = &mirror.playback.read(cx).0;
    let playing = crate::mirror::playing(now);
    let mut next = None;
    let (mut face, mut title, mut tip) = (Face::IDLE, String::new(), "kōan".to_owned());
    if let Some(entry) = &now.entry {
        let duration = crate::transport::known_duration(now.duration_ms, entry.duration_ms);
        let playhead = mirror.playhead.read(cx);
        let position = playhead.at(Instant::now(), duration);
        face = Face::playing(position, duration, playing);
        next = playhead
            .playing
            .then(|| face.next(position, duration))
            .flatten();
        let track = if entry.artist.is_empty() {
            entry.title.clone()
        } else {
            format!("{} — {}", entry.title, entry.artist)
        };
        if playing && cx.global::<Residency>().menu_bar_title {
            title = shortened(&track);
        }
        tip = match place(mirror, cx) {
            Some(place) => format!("{track}\non {place}"),
            None => track,
        };
    }
    if let Some((text, tone)) = quick_menu::unseen_notice(cx) {
        face.centre = if *tone == Tone::Bad {
            EnsoCentre::Failed
        } else {
            EnsoCentre::Done
        };
        tip = text.to_string();
    }
    let step = next.map(|wait| {
        cx.spawn(async move |cx| {
            cx.background_executor().timer(wait).await;
            cx.update(draw);
        })
    });
    if let Some(item) = status(cx) {
        item.set(face, title, tip);
        item._step = step;
    }
}

/// Where the music is, when it is not simply this Mac: the device
/// controlled, or the renderer played to.
fn place(mirror: &Mirror, cx: &App) -> Option<String> {
    let devices = &mirror.devices.read(cx).0;
    if let Some(target) = &devices.target {
        return devices
            .devices
            .iter()
            .find(|d| &d.id == target)
            .map(|d| d.name.clone());
    }
    let output = mirror.renderers.read(cx).0.output.as_ref()?;
    Some(output.name.clone())
}

/// `title`, cut to what a menu bar has room for.
fn shortened(title: &str) -> String {
    if title.chars().count() <= TITLE {
        return title.to_owned();
    }
    let cut: String = title.chars().take(TITLE - 1).collect();
    format!("{}…", cut.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(text: &str) -> Line {
        Line::Note(text.into())
    }

    #[test]
    fn a_line_added_or_changed_leaves_the_rest_in_place() {
        let last = [note("a"), Line::Volume(10), note("b"), Line::Separator];
        let next = [
            note("a"),
            Line::Volume(60),
            note("c"),
            note("b"),
            Line::Separator,
        ];
        assert_eq!(unmoved(&last, &next), (2, 2));
        assert_eq!(unmoved(&last, &last), (4, 0));
        // The same line twice is not counted from both ends.
        assert_eq!(
            unmoved(&[note("a")], &[note("a"), note("a")]),
            (1, 0),
            "one line stayed, one was added"
        );
    }

    #[test]
    fn the_ring_steps_on_as_the_track_plays() {
        let duration = 240_000;
        let face = Face::playing(12_000, duration, true);
        assert_eq!(face.step, 2);
        let wait = face.next(12_000, duration).unwrap();
        assert_eq!(wait, Duration::from_millis(3_000));
        let then = 12_000 + wait.as_millis() as u64;
        assert_eq!(Face::playing(then, duration, true).step, 3);
        assert_eq!(
            Face::playing(duration, duration, true).next(duration, duration),
            None
        );
    }

    #[test]
    fn a_length_not_known_draws_the_ring_whole() {
        let face = Face::playing(5_000, 0, true);
        assert_eq!(face.step, STEPS);
        assert_eq!(face.next(5_000, 0), None);
    }

    #[test]
    fn a_long_title_is_cut() {
        assert_eq!(shortened("Windowlicker"), "Windowlicker");
        let long = shortened(&"a b ".repeat(20));
        assert!(long.ends_with('…') && long.chars().count() <= TITLE);
    }
}
