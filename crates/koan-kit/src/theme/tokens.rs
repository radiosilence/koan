//! The kōan theme's tokens: colour, type, spacing and motion, as
//! docs/design/koan-theme.md sets them out.

use std::time::Duration;

use gpui::{FontWeight, Hsla, Pixels, Rgba, px, rgb};

/// A colour token as 0xRRGGBB, for arithmetic that needs the raw value (the
/// accent's contrast, the wash's ground).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hex(pub u32);

impl Hex {
    /// The token as GPUI's colour.
    pub fn hsla(self) -> Hsla {
        rgb(self.0).into()
    }

    /// The token as GPUI's colour, in RGB.
    pub fn rgba(self) -> Rgba {
        rgb(self.0)
    }

    /// Its red, green and blue, 0 to 255.
    pub fn channels(self) -> [u8; 3] {
        [(self.0 >> 16) as u8, (self.0 >> 8) as u8, self.0 as u8]
    }
}

/// A translucent colour token: 0xRRGGBB at an opacity out of 255. Lines and
/// grounds drawn in it take on the wash beneath them rather than covering it
/// in grey.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Veil(pub u32, pub u8);

impl Veil {
    /// The token as GPUI's colour, at its opacity.
    pub fn hsla(self) -> Hsla {
        let mut colour: Hsla = rgb(self.0).into();
        colour.a = self.1 as f32 / 255.0;
        colour
    }

    /// The opaque colour it makes over `ground`.
    pub fn over(self, ground: Hex) -> Hex {
        let a = self.1 as u32;
        let mix = |shift: u32| {
            let top = (self.0 >> shift) & 0xFF;
            let under = (ground.0 >> shift) & 0xFF;
            ((top * a + under * (255 - a) + 127) / 255) << shift
        };
        Hex(mix(16) | mix(8) | mix(0))
    }
}

/// The colour tokens of one appearance. The accent is not here: it follows
/// the record playing (`theme::accent`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub bg: Hex,
    pub surface: Hex,
    pub rule: Veil,
    pub hover: Hex,
    pub ink: Hex,
    pub strong: Hex,
    pub muted: Hex,
    pub bad: Hex,
    /// What works: connected, done, moving.
    pub ok: Hex,
    /// What works but needs attention.
    pub warn: Hex,
    /// A text field's ground, letting the wash through.
    pub field: Veil,
    /// A text field's ground under the pointer.
    pub field_hover: Veil,
    /// A picked list row's ground: the Mac's tables' selection, as the
    /// person's graphite accent draws it, letting the wash through.
    pub selection: Veil,
    /// Text and marks on `selection`.
    pub on_selection: Hex,
}

impl Palette {
    pub const DARK: Palette = Palette {
        bg: Hex(0x1E1E1E),
        surface: Hex(0x2A2A2A),
        rule: Veil(0xFFFFFF, 0x1D),
        hover: Hex(0x4D4D4D),
        ink: Hex(0xCCCCCC),
        strong: Hex(0xFFFFFF),
        muted: Hex(0x919191),
        bad: Hex(0xEF6B73),
        ok: Hex(0x7DD3A7),
        warn: Hex(0xE6B450),
        field: Veil(0xFFFFFF, 0x09),
        field_hover: Veil(0xFFFFFF, 0x0E),
        selection: Veil(0xFFFFFF, 0x2D),
        on_selection: Hex(0xFFFFFF),
    };

    pub const LIGHT: Palette = Palette {
        bg: Hex(0xFFFFFF),
        surface: Hex(0xF2F2F2),
        rule: Veil(0x000000, 0x1F),
        hover: Hex(0xC4C4C4),
        ink: Hex(0x333333),
        strong: Hex(0x111111),
        muted: Hex(0x666666),
        bad: Hex(0xC43F3F),
        ok: Hex(0x1F7A50),
        warn: Hex(0x8A6100),
        field: Veil(0x000000, 0x0D),
        field_hover: Veil(0x000000, 0x14),
        selection: Veil(0x000000, 0xA3),
        on_selection: Hex(0xFFFFFF),
    };

    /// Increase Contrast, or a desktop's high-contrast setting: muted text
    /// drawn towards ink, rules that read as lines rather than shading. Every
    /// text token reaches 7:1 on `bg` and `surface`, and `rule` 3:1.
    pub const DARK_CONTRAST: Palette = Palette {
        bg: Hex(0x1E1E1E),
        surface: Hex(0x2A2A2A),
        rule: Veil(0xFFFFFF, 0x7B),
        hover: Hex(0x5A5A5A),
        ink: Hex(0xF0F0F0),
        strong: Hex(0xFFFFFF),
        muted: Hex(0xC8C8C8),
        bad: Hex(0xFF9EA4),
        ok: Hex(0x9BE5BF),
        warn: Hex(0xF2C766),
        field: Veil(0xFFFFFF, 0x12),
        field_hover: Veil(0xFFFFFF, 0x1C),
        selection: Veil(0x000000, 0xFF),
        on_selection: Hex(0xFFFFFF),
    };

    pub const LIGHT_CONTRAST: Palette = Palette {
        bg: Hex(0xFFFFFF),
        surface: Hex(0xF2F2F2),
        rule: Veil(0x000000, 0x89),
        hover: Hex(0xB8B8B8),
        ink: Hex(0x111111),
        strong: Hex(0x000000),
        muted: Hex(0x3D3D3D),
        bad: Hex(0x9E1F1F),
        ok: Hex(0x0F5535),
        warn: Hex(0x5C4000),
        field: Veil(0x000000, 0x0D),
        field_hover: Veil(0x000000, 0x14),
        selection: Veil(0x000000, 0xD1),
        on_selection: Hex(0xFFFFFF),
    };

    /// The tokens as drawn over a wash at `level`: at `Bright`, `muted` and
    /// `bad` moved away from the ground, so text keeps 4.5:1 over the most
    /// colour the wash takes.
    pub fn over(self, level: super::wash::Level, dark: bool) -> Palette {
        use super::wash::Level;
        match (level, dark) {
            (Level::Record, _) => self,
            (Level::Bright, true) => Palette {
                muted: Hex(0xB4B4B4),
                bad: Hex(0xFF9EA4),
                ..self
            },
            (Level::Bright, false) => Palette {
                muted: Hex(0x5E5E5E),
                bad: Hex(0xA82A2A),
                ..self
            },
        }
    }

    /// The palette for the dark or the light appearance.
    pub fn of(dark: bool) -> Palette {
        Self::for_look(dark, false)
    }

    /// The tokens for an appearance, in their contrast variant when the
    /// system asks for more.
    pub fn for_look(dark: bool, contrast: bool) -> Palette {
        match (dark, contrast) {
            (true, false) => Self::DARK,
            (false, false) => Self::LIGHT,
            (true, true) => Self::DARK_CONTRAST,
            (false, true) => Self::LIGHT_CONTRAST,
        }
    }
}

/// The opacity of `ink` in the faint hairline that may mark where one region
/// of a list runs into the next (`koanRowRule`).
pub const ROW_RULE_OPACITY: f32 = 0.12;

/// The opacity of `hover` behind a list row under the pointer.
pub const ROW_HOVER_OPACITY: f32 = 0.3;

/// The opacity of a disabled control's label and outline.
pub const DISABLED_OPACITY: f32 = 0.4;

/// One rule's width: a point, not a device pixel, which at `rule`'s contrast
/// is too faint on a 2× display. Twice that with more contrast asked for
/// (`Look::hairline`).
pub const HAIRLINE: Pixels = px(1.0);

/// The width of the accent rule on a selected navigation row's leading edge,
/// and of the focus ring.
pub const MARK: Pixels = px(2.0);

/// The smallest a control's hit area is in either direction.
pub const HIT: Pixels = px(44.0);

/// Under touch, the width below which a window is laid out as a phone is
/// (`Look::compact`): a phone in either hand, and a tablet's window in Split
/// View or Stage Manager once a sidebar would leave its page too little.
pub const COMPACT_WIDTH: Pixels = px(660.0);

/// The widest a column of content runs, however wide the window: past it a
/// line is too long to read and a page's parts drift apart. `Look::measure`
/// gives it on the window's scale.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Measure {
    /// Prose: a biography, a long note. 680 points on the spacing scale.
    Prose,
    /// A page of controls and their notes, the EQ page's: 720 points on the
    /// size scale, so it grows with the text it holds.
    Page,
}

/// A glyph-only button's cell under a pointer; under touch it is `HIT`
/// (`Look::icon_target`).
pub const ICON_BUTTON: Pixels = px(40.0);

/// A toolbar button's cell, the size of the platform's own.
pub const TOOLBAR_BUTTON: Pixels = px(36.0);

/// What the type is drawn at against the scale's points, as on the Mac:
/// Geist Mono at 15 points stands as tall as a system 13-point body at 12.9.
/// A phone draws the points as they are, as the iOS app does: its body is
/// 17 points, and 12.9 reads as fine print.
pub const MAC_FIT: f32 = if cfg!(any(target_os = "ios", target_os = "android")) {
    1.0
} else {
    0.86
};

/// The text size steps, in percent.
pub const TEXT_SIZES: std::ops::RangeInclusive<u32> = 80..=130;
/// How far the text size moves at a step, in percent.
pub const TEXT_SIZE_STEP: u32 = 5;

/// The scales the text size gives: type at `MAC_FIT` times the size chosen,
/// spacing at half the type's change, rows at the size alone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale {
    pub text: f32,
    pub space: f32,
    pub size: f32,
}

impl Scale {
    /// The scales for a text size in percent, with the system's at 1.
    pub fn of(text_size: u32) -> Scale {
        Self::at(text_size, 1.0)
    }

    /// The app's text size on top of the system's (GNOME's text scaling
    /// factor; 1 where the system has none): 100 % is the system's size.
    pub fn at(text_size: u32, system: f32) -> Scale {
        let chosen = text_size.clamp(*TEXT_SIZES.start(), *TEXT_SIZES.end()) as f32 / 100.0;
        let size = chosen * system.clamp(0.5, 3.0);
        let text = MAC_FIT * size;
        Scale {
            text,
            space: 1.0 - (1.0 - text) / 2.0,
            size,
        }
    }
}

/// The spacing scale, in points at 100 %. Every gap is one of these, through
/// `KoanTheme::space`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Space {
    /// Two points: between a line and the one under it that belongs to it,
    /// a title and its name, say.
    Xxs,
    /// Four points: between lines of one thing.
    Xs,
    /// Eight: between parts of one control, or controls that belong together.
    S,
    /// Twelve: between controls in a row.
    M,
    /// Sixteen: between things in a column, and a panel's padding.
    L,
    /// Twenty-two: between groups.
    Xl,
    /// Thirty-two: between sections, and round a page.
    Xxl,
}

impl Space {
    /// The step in points at 100 %.
    pub fn points(self) -> f32 {
        match self {
            Space::Xxs => 2.0,
            Space::Xs => 4.0,
            Space::S => 8.0,
            Space::M => 12.0,
            Space::L => 16.0,
            Space::Xl => 22.0,
            Space::Xxl => 32.0,
        }
    }
}

/// The roles of the type scale. One face, Geist Mono.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TypeRole {
    /// 34 points, thin: the one largest thing in a window.
    Display,
    /// 26 points, extra light: a page's title.
    Title,
    /// 22 points, extra light: a sheet's title, or a section's.
    TitleSmall,
    /// 15 points: what is read, such as a track's title or a form's label.
    Body,
    /// 14 points: buttons, and values beside a label.
    Control,
    /// 13 points: the quieter line under another.
    Meta,
    /// 12 points: notes, badges and figures.
    Fine,
}

impl TypeRole {
    pub const ALL: [TypeRole; 7] = [
        TypeRole::Display,
        TypeRole::Title,
        TypeRole::TitleSmall,
        TypeRole::Body,
        TypeRole::Control,
        TypeRole::Meta,
        TypeRole::Fine,
    ];

    /// Points at the scale's own size, before the Mac fit and the text size.
    pub fn points(self) -> f32 {
        match self {
            TypeRole::Display => 34.0,
            TypeRole::Title => 26.0,
            TypeRole::TitleSmall => 22.0,
            TypeRole::Body => 15.0,
            TypeRole::Control => 14.0,
            TypeRole::Meta => 13.0,
            TypeRole::Fine => 12.0,
        }
    }

    /// The role's weight: thin for display, extra light for titles, normal
    /// otherwise.
    pub fn weight(self) -> FontWeight {
        match self {
            TypeRole::Display => FontWeight::THIN,
            TypeRole::Title | TypeRole::TitleSmall => FontWeight::EXTRA_LIGHT,
            _ => FontWeight::NORMAL,
        }
    }

    /// Line height as a multiple of the size.
    pub fn line_height(self) -> f32 {
        match self {
            TypeRole::Display => 1.1,
            TypeRole::Title | TypeRole::TitleSmall => 1.2,
            TypeRole::Body => 1.45,
            TypeRole::Control => 1.3,
            TypeRole::Meta | TypeRole::Fine => 1.35,
        }
    }

    /// The role's name, as the storybook labels it.
    pub fn name(self) -> &'static str {
        match self {
            TypeRole::Display => "display",
            TypeRole::Title => "title",
            TypeRole::TitleSmall => "title-sm",
            TypeRole::Body => "body",
            TypeRole::Control => "control",
            TypeRole::Meta => "meta",
            TypeRole::Fine => "fine",
        }
    }
}

/// The face every role is set in.
pub const FONT_FAMILY: &str = "Geist Mono";

/// Motion: fast and direct. A quick-out curve, a snappy start and a decisive
/// stop, with no tail, delay or overshoot.
pub struct Motion;

impl Motion {
    /// States: pressed, hover, selection, toggles.
    pub const FAST: Duration = Duration::from_millis(80);
    /// A marker moving between places, such as a segment's underline.
    pub const NORMAL: Duration = Duration::from_millis(120);
    /// A state going off: a hover's highlight lingering as the pointer
    /// leaves, a toggle or a selection let go. Barely seen, so leaving is
    /// not a hard cut; a state coming on shows at once. Taken on the
    /// ease-in-out curve: on the quick-out, half the fade is gone by the
    /// first frame and three quarters by the second, which reads as a cut.
    pub const LEAVE: Duration = Duration::from_millis(130);
    /// A record arriving: the wash dissolving into its field and the accent
    /// turning to its colour, together and on the same curve
    /// (`ease_in_out`). Long enough that the room is seen to have changed
    /// without being caught changing.
    pub const DISSOLVE: Duration = Duration::from_secs(2);
    /// A control's answer, a panel sliding.
    pub const SETTLE: Duration = Duration::from_millis(250);
    /// A sleeve arriving where its record's colour stood, as the Mac's grid
    /// fades one in.
    pub const ARRIVE: Duration = Duration::from_millis(200);
    /// A picture as wide as its page coming up over the ground, or over the
    /// one before it, on the ease-in-out curve: at that size `ARRIVE` reads
    /// as a cut.
    pub const EMERGE: Duration = Duration::from_millis(600);

    /// The quick-out curve, `cubic-bezier(0.2, 0.9, 0.3, 1)`, at `t` in 0..=1.
    pub fn quick_out(t: f32) -> f32 {
        bezier(0.2, 0.9, 0.3, 1.0, t)
    }

    /// The ease-in-out the wash's drift and dissolve take, Core Animation's
    /// `easeInEaseOut`: `cubic-bezier(0.42, 0, 0.58, 1)`.
    pub fn ease_in_out(t: f32) -> f32 {
        bezier(0.42, 0.0, 0.58, 1.0, t)
    }
}

/// A CSS cubic Bézier timing function: the curve's y where its x is `t`.
fn bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t == 0.0 || t == 1.0 {
        return t;
    }
    let curve = |a: f32, b: f32, s: f32| {
        let u = 1.0 - s;
        3.0 * u * u * s * a + 3.0 * u * s * s * b + s * s * s
    };
    // x(s) rises monotonically for control points inside 0..=1, so bisection
    // finds s exactly enough in a fixed number of steps.
    let (mut low, mut high) = (0.0f32, 1.0f32);
    for _ in 0..24 {
        let mid = (low + high) / 2.0;
        if curve(x1, x2, mid) < t {
            low = mid;
        } else {
            high = mid;
        }
    }
    curve(y1, y2, (low + high) / 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_follows_the_mac() {
        let at_100 = Scale::of(100);
        assert!((at_100.text - 0.86).abs() < 1e-6);
        assert!((at_100.space - 0.93).abs() < 1e-6);
        assert_eq!(Scale::of(500).size, 1.3);
        assert_eq!(Scale::of(10).size, 0.8);
    }

    fn contrast(a: Hex, b: Hex) -> f64 {
        let y =
            |h: Hex| crate::theme::accent::oklch::luminance(h.channels().map(|v| v as f64 / 255.0));
        let (a, b) = (y(a), y(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// Every text token on every ground text sits on, in each palette: 4.5:1
    /// as drawn, 7:1 with more contrast asked for, where rules reach 3:1 too.
    #[test]
    fn every_text_token_reads_on_every_ground() {
        for dark in [true, false] {
            for more in [false, true] {
                let p = Palette::for_look(dark, more);
                let minimum = if more { 7.0 } else { 4.5 };
                for (name, text) in [
                    ("ink", p.ink),
                    ("strong", p.strong),
                    ("muted", p.muted),
                    ("bad", p.bad),
                    ("ok", p.ok),
                    ("warn", p.warn),
                ] {
                    for (ground, on) in [
                        ("bg", p.bg),
                        ("surface", p.surface),
                        ("field", p.field.over(p.bg)),
                        ("field_hover", p.field_hover.over(p.bg)),
                    ] {
                        // A field holds its text and its placeholder; a
                        // state's tone is said beside it.
                        let state = ["bad", "ok", "warn"].contains(&name);
                        if state && ground.starts_with("field") {
                            continue;
                        }
                        let ratio = contrast(text, on);
                        assert!(
                            ratio >= minimum,
                            "{name} on {ground}, dark {dark}, contrast {more}: {ratio:.2}"
                        );
                    }
                }
                let ratio = contrast(p.on_selection, p.selection.over(p.bg));
                assert!(
                    ratio >= minimum,
                    "on_selection, dark {dark}, contrast {more}: {ratio:.2}"
                );
                if more {
                    assert!(
                        contrast(p.rule.over(p.bg), p.bg) >= 3.0,
                        "rule, dark {dark}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_system_text_size_scales_the_apps() {
        assert!((Scale::at(100, 1.25).size - 1.25).abs() < 1e-6);
        assert!((Scale::at(120, 1.25).size - 1.5).abs() < 1e-6);
        assert_eq!(Scale::at(100, 1.0), Scale::of(100));
    }

    #[test]
    fn quick_out_starts_fast_and_lands() {
        assert_eq!(Motion::quick_out(0.0), 0.0);
        assert_eq!(Motion::quick_out(1.0), 1.0);
        assert!(Motion::quick_out(0.25) > 0.6);
        assert!((Motion::ease_in_out(0.5) - 0.5).abs() < 1e-3);
    }
}
