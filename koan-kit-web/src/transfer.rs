//! Bytes on their way, moving between the server's readings: [`Transfer`].
//!
//! A server reads a transfer now and then: bytes done, the total and the rate. The page draws each reading as a
//! [`Meter`] and a line of bytes, rate and time left, and the page's one mover ([`MOVE`]) advances both from the rate
//! until the next reading replaces it: the meter every frame, so it glides, and the line four times a second, which is
//! as often as figures can be read. It stops at the total, at a rate of nought, and two report
//! intervals after the reading arrived, so a transfer that has stalled without saying so stops moving rather than
//! running on.
//!
//! A reading is timed from when the page received it, not from when the server measured it, so a reader whose clock
//! is wrong still sees it move at its rate. The measurement's instant tells one reading from the next. The same reading
//! renders the same markup every time, so a stream that sends a region only when it differs sends one holding a
//! transfer only when the reading changes.
//!
//! A page's script can read a transfer itself, such as an upload the browser is sending: drawn once by the server,
//! with nothing done, it is fed by setting its `data-bytes`, `data-total`, `data-rate` and `data-at`, and the mover
//! redraws all of it, meter and line, from each reading and moves it on from there. `data-at` is any number that differs
//! from one reading to the next, such as `Date.now()`.

use std::time::Duration;

use askama::Template;

use crate::arg::Text;
use crate::attrs::{Attrs, component};
use crate::status::{Meter, Tone};
use crate::time::Epoch;

/// How often a transfer is read, unless [`Transfer::every`] says otherwise.
const REPORT: Duration = Duration::from_secs(1);

/// The page's one mover, installed once by [`server_clock`](crate::server_clock) on the `<body>`, so a region of many
/// transfers carries each one's reading and not the script. It draws every transfer already on the page as it installs,
/// and each one arriving later starts itself ([`START`]).
///
/// The mover reads a transfer's reading from its `data-bytes`, `data-total`, `data-rate` and `data-at`, and the report
/// interval from `data-every`, and the line's words from `data-word-of`, `data-word-rate` and `data-word-left`, English
/// where they are absent, and `data-word-still`, and writes every part of its line from them, so a reading set by the page's script
/// draws as one from the server does. It keeps when each reading arrived on the element itself, which a morph keeps, and
/// takes a reading as new when its bytes or instant change. One animation frame loop redraws every moving transfer's
/// meter each frame and its line every 250ms, a reading's line at once and a transfer's line as it stops, and stops once
/// none is moving or the page is
/// hidden; it starts again when the page shows or a reading arrives. It writes only a
/// value or text that differs from what it would write.
///
/// A moving transfer never draws less than it last drew: a reading that lands behind where the mover had carried it,
/// as one does when the rate fell, holds the meter there until the rate catches it up, so readings as often as frames
/// move it only forward. A reading whose bytes went back, whose total changed or that stands still is drawn as it is,
/// and so is one once its window has lapsed or the meter has reached the total ahead of it, so a transfer never reads
/// as more done than it is for longer than one reading's window.
/// Sizes step in the `data-base` the transfer carries, 1024 without one.
pub(crate) const MOVE: &str = concat!(
    "window.kitTransfer ??= (k => (",
    "k.size = (b, m) => (m = +m || 1024, (u => u ? (Math.round(b / m ** u * 10) / 10).toFixed(1) + ' ' + ['B', 'KB', 'MB', 'GB', 'TB'][u]",
    " : Math.floor(b) + ' B')([1, 2, 3, 4].filter(u => b >= m ** u - m ** (u - 1) / 20).length)),",
    " k.eta = s => s < 60 ? s + ' s' : s <= 3540 ? Math.ceil(s / 60) + ' min'",
    " : (s => Math.floor(s / 3600) + ' h' + (m => m ? ' ' + m + ' min' : '')(Math.floor(s % 3600 / 60)))(Math.max(s, 3600)),",
    " k.put = (e, v) => e && e.textContent != v && (e.textContent = v),",
    " k.f = (t, say) => (d => (b => (n => (r => (h => (seen => (s => (x => (",
    "(p => p && (n ? (p.max != n && (p.max = n), p.value != x && (p.value = x)) : p.hasAttribute('value') && p.removeAttribute('value')))(t.querySelector('progress')),",
    " (say || !(r > 0 && s < h && !(n && x >= n))) && (k.put(t.querySelector('[data-kit-done]'), n ? k.size(x, d.base) : ''),",
    " k.put(t.querySelector('[data-kit-of]'), n ? ('wordOf' in d ? d.wordOf : 'of {}').replace('{}', k.size(n, d.base)) : ''),",
    " k.put(t.querySelector('[data-kit-rate]'), r > 0 ? ('wordRate' in d ? d.wordRate : '{}/s').replace('{}', k.size(r, d.base)) : n && x >= n ? '' : d.wordStill ?? ''),",
    " k.put(t.querySelector('[data-kit-left]'), r > 0 && n && x < n ? ('wordLeft' in d ? d.wordLeft : '{} left').replace('{}', k.eta(Math.ceil((n - x) / r))) : '')),",
    " r > 0 && s < h && !(n && x >= n)))",
    "((v => (f => (t._kitfloor = {n: n, b: b, x: r > 0 && s < h && f && f.n == n && b >= f.b && f.x > v && !(n && f.x >= n) ? f.x : v}).x)(t._kitfloor))",
    "((v => n ? Math.min(n, v) : v)(r > 0 ? b + r * Math.min(s, h) / 1000 : b))))",
    "(performance.now() - seen.t))",
    "(t._kitseen?.key == d.bytes + ' ' + d.at ? t._kitseen : (t._kitseen = {key: d.bytes + ' ' + d.at, t: performance.now()})))",
    "(2 * (+d.every || 1000)))(+d.rate))(+d.total))(+d.bytes))(t.dataset),",
    " k.tick = now => k.ticking = !document.hidden && (say => (say && (k.said = now),",
    " [...document.querySelectorAll('[data-kit-transfer]')].map(t => k.f(t, say)).some(Boolean)))(!(now - k.said < 250))",
    " && requestAnimationFrame(k.tick),",
    " k.go = t => k.f(t, true) && !k.ticking && !document.hidden && (k.ticking = requestAnimationFrame(k.tick)),",
    " new MutationObserver(ms => ms.forEach(x => (t => t && k.go(t))",
    "((x.target.nodeType == 1 ? x.target : x.target.parentElement)?.closest('[data-kit-transfer]'))))",
    ".observe(document.documentElement, {subtree: true, characterData: true,",
    " attributeFilter: ['data-bytes', 'data-total', 'data-rate', 'data-at', 'data-base', 'data-word-of', 'data-word-rate', 'data-word-left', 'data-word-still']}),",
    " document.addEventListener('visibilitychange', () => !k.ticking && k.tick()),",
    " k.ticking = setTimeout(k.tick), k.go))({})",
);

/// What every [`Transfer`] starts with: move it, once the page's mover is installed. Without the mover it shows the
/// server's reading, still.
pub(crate) const START: &str = "window.kitTransfer?.(el)";

/// A count of bytes, taken by value or by reference, so a template hands over a field or a loop's `&&u64` as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bytes(u64);

impl From<u64> for Bytes {
    fn from(number: u64) -> Self {
        Self(number)
    }
}

impl From<&u64> for Bytes {
    fn from(number: &u64) -> Self {
        Self(*number)
    }
}

impl From<&&u64> for Bytes {
    fn from(number: &&u64) -> Self {
        Self(**number)
    }
}

/// What a size's units step in: 1024, as the kit counts unless told, or 1000, as a disk's maker and most file
/// managers count. A page that writes sizes of its own in one keeps its transfers in the same.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Units {
    /// Steps of 1024.
    #[default]
    Binary,
    /// Steps of 1000.
    Decimal,
}

impl Units {
    fn step(self) -> u64 {
        match self {
            Self::Binary => 1024,
            Self::Decimal => 1000,
        }
    }

    /// A size in these units to one decimal place: `512 B`, `12.3 MB`.
    #[must_use]
    pub fn size(self, bytes: impl Into<Bytes>) -> String {
        const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
        let bytes = bytes.into().0;
        let base = self.step();
        let (mut unit, mut step) = (0, base);
        // A unit is taken once its size rounds to one of it, so 999 950 bytes are 1.0 MB, not 1000.0 KB.
        #[allow(clippy::cast_precision_loss)]
        while unit < UNITS.len() - 1 && bytes as f64 >= step as f64 - (step / base) as f64 / 20.0 {
            unit += 1;
            step = step.saturating_mul(base);
        }
        if unit == 0 {
            return format!("{bytes} B");
        }
        #[allow(clippy::cast_precision_loss)]
        let scaled = bytes as f64 / (step / base) as f64;
        format!("{:.1} {}", (scaled * 10.0).round() / 10.0, UNITS[unit])
    }

    /// A rate in these units: [`Units::size`] a second, `1.3 MB/s`.
    #[must_use]
    pub fn rate(self, bytes_per_second: impl Into<Bytes>) -> String {
        format!("{}/s", self.size(bytes_per_second))
    }
}

/// A size as the kit writes it, in steps of 1024 to one decimal place: `512 B`, `12.3 MB`. The same words a
/// [`Transfer`] writes, for the sizes around one.
#[must_use]
pub fn size(bytes: impl Into<Bytes>) -> String {
    Units::Binary.size(bytes)
}

/// A rate as the kit writes it: [`size`] a second, `1.3 MB/s`.
#[must_use]
pub fn rate(bytes_per_second: impl Into<Bytes>) -> String {
    Units::Binary.rate(bytes_per_second)
}

/// Bytes on their way, drawn as a meter and a line of bytes done, rate and time left that move between readings:
/// `kit::Transfer::new(done, total).rate(bytes_per_second, measured_at)`.
#[must_use = "a transfer draws nothing until it is rendered"]
#[derive(Clone, Debug, Template)]
#[template(path = "transfer.html")]
pub struct Transfer<'a> {
    bytes: u64,
    total: u64,
    rate: u64,
    at: i64,
    every: Option<u128>,
    tone: Option<Tone>,
    label: Text<'a>,
    words: Option<[Text<'a>; 3]>,
    still: Text<'a>,
    units: Units,
    attrs: Attrs<'a>,
}

impl<'a> Transfer<'a> {
    /// `bytes` of `total` done, still. A total of nought is one not yet known: the meter waits and nothing is left to
    /// count down.
    pub fn new(bytes: impl Into<Bytes>, total: impl Into<Bytes>) -> Self {
        Self {
            bytes: bytes.into().0,
            total: total.into().0,
            rate: 0,
            at: 0,
            every: None,
            tone: None,
            label: Text::default(),
            words: None,
            still: Text::default(),
            units: Units::Binary,
            attrs: Attrs::default(),
        }
    }

    /// Moving at `bytes_per_second`, as measured at `measured_at` (milliseconds since the Unix epoch). The instant
    /// marks the reading as a new one; it must be when the reading was taken, never the render time, or every render
    /// would differ. A rate of nought stands still.
    pub fn rate(
        mut self,
        bytes_per_second: impl Into<Bytes>,
        measured_at: impl Into<Epoch>,
    ) -> Self {
        self.rate = bytes_per_second.into().0;
        self.at = if self.rate > 0 {
            measured_at.into().get()
        } else {
            0
        };
        self
    }

    /// How often the server reads it, when not once a second: a transfer moves for two of these past its reading.
    pub fn every(mut self, interval: Duration) -> Self {
        self.every = (interval != REPORT).then_some(interval.as_millis());
        self
    }

    /// The meter's done part in a status's tone rather than the accent.
    pub fn tone(mut self, tone: impl Into<Option<Tone>>) -> Self {
        self.tone = tone.into();
        self
    }

    /// What it carries, for a screen reader: `"download"`.
    pub fn label(mut self, label: impl Into<Text<'a>>) -> Self {
        self.label = label.into();
        self
    }

    /// The line's words, for a page in another language than English: the total, read on from the bytes done
    /// (`"of {}"`), the rate (`"{}/s"`) and the time left (`"{} left"`), `{}` standing for the figure. The mover writes
    /// them too, as it advances the line. The figures stay the kit's: sizes in its [`Units`] and the
    /// time left in `s`, `min` and `h`.
    pub fn words(
        mut self,
        of: impl Into<Text<'a>>,
        rate: impl Into<Text<'a>>,
        left: impl Into<Text<'a>>,
    ) -> Self {
        self.words = Some([of.into(), rate.into(), left.into()]);
        self
    }

    /// What is said where the rate is while it stands still and is not done, such as `"next file"` between two files of
    /// one download: `kit::Transfer::new(bytes, total).still("next file")`. Nothing without it.
    pub fn still(mut self, words: impl Into<Text<'a>>) -> Self {
        self.still = words.into();
        self
    }

    /// Its sizes in steps of 1000 rather than 1024, or back: for a page whose other sizes count in 1000s, so the two
    /// agree. The mover writes them so too.
    pub fn units(mut self, units: Units) -> Self {
        self.units = units;
        self
    }

    /// The step the mover counts in, written only when it is not the kit's own.
    fn base(&self) -> Option<u64> {
        (self.units != Units::Binary).then(|| self.units.step())
    }

    /// One of the line's words with `figure` in its place, or the English when the page gave none.
    fn word(&self, which: usize, english: &str, figure: &str) -> String {
        let pattern = self.words.as_ref().map_or(english, |w| w[which].as_str());
        pattern.replacen("{}", figure, 1)
    }

    fn meter(&self) -> Meter<'a> {
        let meter = if self.total > 0 {
            Meter::new(self.bytes.min(self.total), self.total)
        } else {
            Meter::waiting()
        };
        let meter = meter.label(self.label.clone());
        match self.tone {
            Some(tone) => meter.tone(tone),
            None => meter,
        }
    }

    /// The bytes done, drawn only against a known total: before it, nought would read as a finished download of
    /// nothing, and the bytes of a magnet's metadata as progress.
    fn done(&self) -> String {
        if self.total > 0 {
            self.units.size(self.bytes)
        } else {
            String::new()
        }
    }

    /// The total, read on from the bytes done; nothing while it is not known.
    fn of(&self) -> String {
        if self.total > 0 {
            self.word(0, "of {}", &self.units.size(self.total))
        } else {
            String::new()
        }
    }

    /// Whether every byte of a known total is done.
    fn is_done(&self) -> bool {
        self.total > 0 && self.bytes >= self.total
    }

    /// The rate, or while it stands still what the page says then; nothing once it is done.
    fn speed(&self) -> String {
        if self.rate > 0 {
            self.word(1, "{}/s", &self.units.size(self.rate))
        } else if self.is_done() {
            String::new()
        } else {
            self.still.as_str().to_owned()
        }
    }

    /// The time left at the rate, against a known total; nothing while either is not known, or once it is done.
    fn left(&self) -> String {
        if self.rate == 0 || self.total == 0 || self.is_done() {
            return String::new();
        }
        self.word(
            2,
            "{} left",
            &eta((self.total - self.bytes).div_ceil(self.rate)),
        )
    }
}

/// How long a transfer has left, said roughly: `40 s`, `12 min`, `1 h 20 min`. What rounds up to 60 minutes is an hour.
/// [`MOVE`]'s `k.eta` is the same rule.
fn eta(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{seconds} s"),
        60..=3540 => format!("{} min", seconds.div_ceil(60)),
        _ => {
            let seconds = seconds.max(3600);
            match (seconds / 3600, seconds % 3600 / 60) {
                (hours, 0) => format!("{hours} h"),
                (hours, minutes) => format!("{hours} h {minutes} min"),
            }
        }
    }
}

component!(Transfer);

#[cfg(test)]
mod tests {
    use super::*;

    const AT: i64 = 1_790_000_000_000;

    #[test]
    fn a_size_steps_in_1024s_to_one_place() {
        assert_eq!(size(0_u64), "0 B");
        assert_eq!(size(1023_u64), "1023 B");
        assert_eq!(size(1024_u64), "1.0 KB");
        assert_eq!(size(12_900_000_u64), "12.3 MB");
        assert_eq!(size(3 * 1024_u64.pow(3)), "3.0 GB");
        assert_eq!(size(2000 * 1024_u64.pow(4)), "2000.0 TB");
    }

    #[test]
    fn the_time_left_never_reads_sixty_minutes() {
        for (seconds, said) in [
            (59, "59 s"),
            (60, "1 min"),
            (3540, "59 min"),
            (3541, "1 h"),
            (3599, "1 h"),
            (3650, "1 h"),
            (3660, "1 h 1 min"),
        ] {
            assert_eq!(eta(seconds), said);
        }
    }

    #[test]
    fn a_moving_transfer_carries_its_reading_and_says_what_is_left() {
        let html = Transfer::new(10 * 1024 * 1024_u64, 40 * 1024 * 1024_u64)
            .rate(1024 * 1024_u64, AT)
            .label("download")
            .to_string();
        assert!(
            html.starts_with("<div class=\"transfer\" data-kit-transfer"),
            "{html}"
        );
        for attr in [
            "data-bytes=\"10485760\"",
            "data-total=\"41943040\"",
            "data-rate=\"1048576\"",
            &format!("data-at=\"{AT}\""),
        ] {
            assert!(html.contains(attr), "{attr}: {html}");
        }
        assert!(
            html.contains("value=\"10485760\" max=\"41943040\" aria-label=\"download\""),
            "{html}"
        );
        assert!(
            html.contains("<span data-kit-done>10.0 MB</span> <span data-kit-of>of 40.0 MB</span>"),
            "{html}"
        );
        assert!(
            html.contains("<span data-kit-rate>1.0 MB/s</span>"),
            "{html}"
        );
        assert!(
            html.contains("<span data-kit-left>30 s left</span>"),
            "{html}"
        );
        assert!(
            html.contains("data-init=\"window.kitTransfer?.(el)\""),
            "{html}"
        );
        assert!(!html.contains("data-every"), "{html}");
    }

    #[test]
    fn the_time_left_is_said_roughly() {
        for (seconds, said) in [
            (40, "40 s"),
            (60, "1 min"),
            (700, "12 min"),
            (3600, "1 h"),
            (4800, "1 h 20 min"),
        ] {
            assert_eq!(eta(seconds), said);
        }
    }

    #[test]
    fn the_same_reading_renders_the_same() {
        let draw = || Transfer::new(5_u64, 10_u64).rate(1_u64, AT).to_string();
        assert_eq!(draw(), draw());
    }

    #[test]
    fn a_still_transfer_has_no_rate_or_instant() {
        let html = Transfer::new(5_u64, 10_u64).rate(0_u64, AT).to_string();
        assert!(html.contains("data-rate=\"0\" data-at=\"0\""), "{html}");
        assert!(
            html.contains("<span data-kit-rate></span> <span data-kit-left></span>"),
            "{html}"
        );
        assert!(
            html.contains("<span data-kit-done>5 B</span> <span data-kit-of>of 10 B</span>"),
            "{html}"
        );
    }

    #[test]
    fn a_still_transfer_says_what_the_page_gave_until_it_is_done() {
        let at = |bytes: u64, rate: u64| {
            Transfer::new(bytes, 10_u64)
                .rate(rate, AT)
                .still("next file")
                .to_string()
        };
        let said = "<span data-kit-rate>next file</span> <span data-kit-left></span>";
        assert!(at(5, 0).contains(said), "{}", at(5, 0));
        assert!(at(5, 0).contains(" data-word-still=\"next file\""));
        assert!(!at(5, 1).contains(">next file<"), "{}", at(5, 1));
        assert!(!at(10, 0).contains(">next file<"), "{}", at(10, 0));
    }

    #[test]
    fn an_unknown_total_waits_and_counts_nothing_down() {
        let html = Transfer::new(2048_u64, 0_u64)
            .rate(1024_u64, AT)
            .to_string();
        assert!(
            html.contains("<progress class=\"meter\"></progress>"),
            "{html}"
        );
        assert!(!html.contains("value="), "{html}");
        assert!(
            html.contains(
                "<span><span data-kit-done></span> <span data-kit-of></span></span><span><span data-kit-rate>1.0 KB/s</span> <span data-kit-left></span></span>"
            ),
            "{html}"
        );
    }

    #[test]
    fn an_unknown_total_draws_no_bytes() {
        let html = Transfer::new(0_u64, 0_u64).to_string();
        let nothing = "<p><span><span data-kit-done></span> <span data-kit-of></span></span><span><span data-kit-rate></span> <span data-kit-left></span></span></p>";
        assert!(html.contains(nothing), "{html}");
        let metadata = Transfer::new(16_384_u64, 0_u64).to_string();
        assert!(metadata.contains(nothing), "{metadata}");
        let started = Transfer::new(0_u64, 10_u64).to_string();
        assert!(
            started.contains("<span data-kit-done>0 B</span>"),
            "{started}"
        );
        assert!(
            MOVE.contains("n ? k.size(x, d.base) : ''"),
            "the mover draws the same"
        );
    }

    #[test]
    fn a_transfer_carries_its_reading_not_the_mover() {
        let html = Transfer::new(5_u64, 10_u64)
            .rate(1_u64, AT)
            .label("download")
            .to_string();
        assert!(!html.contains("kitTransfer ??="), "{html}");
        assert!(html.len() < 600, "{} bytes: {html}", html.len());
        let clock = crate::server_clock().to_string();
        assert!(clock.contains(", window.kitTransfer ??="), "{clock}");
    }

    #[test]
    fn the_mover_draws_every_part_a_script_can_set() {
        for part in [
            "k.put(t.querySelector('[data-kit-done]'), n ? k.size(x, d.base) : '')",
            "k.put(t.querySelector('[data-kit-of]'), n ? ('wordOf' in d ? d.wordOf : 'of {}').replace('{}', k.size(n, d.base)) : '')",
            "k.put(t.querySelector('[data-kit-rate]'), r > 0 ? ('wordRate' in d ? d.wordRate : '{}/s').replace('{}', k.size(r, d.base)) : n && x >= n ? '' : d.wordStill ?? '')",
            "p.max != n && (p.max = n), p.value != x && (p.value = x)",
            "p.hasAttribute('value') && p.removeAttribute('value')",
        ] {
            assert!(MOVE.contains(part), "{part}");
        }
        assert!(
            MOVE.contains("attributeFilter: ['data-bytes', 'data-total', 'data-rate', 'data-at', 'data-base', 'data-word-of', 'data-word-rate', 'data-word-left', 'data-word-still']"),
            "a reading set by script is heard"
        );
    }

    #[test]
    fn a_page_gives_the_line_its_words() {
        let html = Transfer::new(10 * 1024 * 1024_u64, 40 * 1024 * 1024_u64)
            .rate(1024 * 1024_u64, AT)
            .words("von {}", "{} pro s", "noch {}")
            .to_string();
        for part in [
            "data-word-of=\"von {}\" data-word-rate=\"{} pro s\" data-word-left=\"noch {}\"",
            "<span data-kit-of>von 40.0 MB</span>",
            "<span data-kit-rate>1.0 MB pro s</span>",
            "<span data-kit-left>noch 30 s</span>",
        ] {
            assert!(html.contains(part), "{part}: {html}");
        }
        let empty = Transfer::new(5_u64, 10_u64)
            .words("", "{}/s", "{} left")
            .to_string();
        assert!(empty.contains("<span data-kit-of></span>"), "{empty}");
        assert!(
            MOVE.contains("('wordOf' in d ? d.wordOf : 'of {}')"),
            "an empty word stays empty in the mover too"
        );
        assert!(
            !Transfer::new(5_u64, 10_u64)
                .to_string()
                .contains("data-word"),
            "English needs no words"
        );
        for part in [
            "('wordOf' in d ? d.wordOf : 'of {}')",
            "('wordRate' in d ? d.wordRate : '{}/s')",
            "('wordLeft' in d ? d.wordLeft : '{} left')",
        ] {
            assert!(MOVE.contains(part), "the mover writes the same: {part}");
        }
    }

    #[test]
    fn decimal_units_step_in_1000s() {
        assert_eq!(Units::Decimal.size(999_u64), "999 B");
        assert_eq!(Units::Decimal.size(1000_u64), "1.0 KB");
        assert_eq!(Units::Decimal.size(50_000_000_u64), "50.0 MB");
        assert_eq!(Units::Decimal.rate(1_400_000_u64), "1.4 MB/s");
        assert_eq!(Units::Binary.size(50_000_000_u64), size(50_000_000_u64));
        assert_eq!(Units::Decimal.size(999_949_u64), "999.9 KB");
        assert_eq!(Units::Decimal.size(999_950_u64), "1.0 MB");
        assert_eq!(size(1_048_524_u64), "1023.9 KB");
        assert_eq!(size(1_048_525_u64), "1.0 MB");
        assert!(
            MOVE.contains("b >= m ** u - m ** (u - 1) / 20"),
            "the mover takes a unit as the server does"
        );
    }

    #[test]
    fn a_transfer_in_decimal_units_says_so_to_the_mover() {
        let html = Transfer::new(10_000_000_u64, 40_000_000_u64)
            .rate(1_000_000_u64, AT)
            .units(Units::Decimal)
            .to_string();
        for part in [
            "data-base=\"1000\"",
            "<span data-kit-done>10.0 MB</span> <span data-kit-of>of 40.0 MB</span>",
            "<span data-kit-rate>1.0 MB/s</span>",
        ] {
            assert!(html.contains(part), "{part}: {html}");
        }
        assert!(
            !Transfer::new(5_u64, 10_u64)
                .to_string()
                .contains("data-base"),
            "the kit's own units need no base"
        );
        assert!(
            MOVE.contains("k.size = (b, m) => (m = +m || 1024,"),
            "the mover counts in the base, 1024 without one"
        );
    }

    #[test]
    fn a_moving_transfer_never_draws_less_than_it_drew() {
        assert!(
            MOVE.contains(
                "t._kitfloor = {n: n, b: b, x: r > 0 && s < h && f && f.n == n && b >= f.b && f.x > v && !(n && f.x >= n) ? f.x : v}"
            ),
            "held while moving, on the same total, unless the bytes went back, the window lapsed or it reached the total"
        );
    }

    #[test]
    fn a_rate_is_a_size_a_second() {
        assert_eq!(rate(1_400_000_u64), "1.3 MB/s");
    }

    #[test]
    fn a_slower_report_moves_for_longer() {
        let html = Transfer::new(5_u64, 10_u64)
            .rate(1_u64, AT)
            .every(Duration::from_secs(5))
            .to_string();
        assert!(html.contains("data-every=\"5000\""), "{html}");
    }

    #[test]
    fn a_tone_reaches_the_meter() {
        let html = Transfer::new(5_u64, 10_u64).tone(Tone::Warn).to_string();
        assert!(html.contains("<progress class=\"meter warn\""), "{html}");
    }

    #[test]
    fn the_mover_stops_at_the_total_a_still_rate_and_two_reports_on() {
        assert!(MOVE.starts_with("window.kitTransfer ??="));
        assert!(
            MOVE.ends_with("k.ticking = setTimeout(k.tick), k.go))({})"),
            "draws what is already there"
        );
        assert!(
            MOVE.contains("&& requestAnimationFrame(k.tick)"),
            "the meter glides, a frame at a time"
        );
        assert!(
            MOVE.contains("!(now - k.said < 250)"),
            "the line is redrawn four times a second"
        );
        assert!(
            MOVE.contains("k.go = t => k.f(t, true)"),
            "a reading's line is drawn at once"
        );
        assert!(!MOVE.contains("setTimeout(k.tick, 250)"));
        assert!(
            MOVE.contains("(say || !(r > 0 && s < h && !(n && x >= n))) && (k.put("),
            "a transfer that stops draws its last figures"
        );
        assert!(MOVE.contains("2 * (+d.every || 1000)"));
        assert!(MOVE.contains("Math.min(n, v)"));
        assert!(MOVE.contains("r > 0 && s < h && !(n && x >= n)"));
        assert!(
            MOVE.contains("performance.now()"),
            "timed on the page's own clock"
        );
        assert!(!MOVE.contains("Date.now"), "never the reader's wall clock");
        assert_eq!(MOVE.matches("new MutationObserver").count(), 1);
        assert!(
            !MOVE.contains('"'),
            "the expression sits in a double-quoted attribute"
        );
    }
}
