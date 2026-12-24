//! The picture behind a page: its [`Wash`], the script that has it follow what the page shows ([`url`], [`serve`]), and,
//! behind the `wash` feature, the [`Field`] a server reduces a picture to and draws the wash from.

use std::sync::LazyLock;

use askama::Template;
use axum::extract::RawQuery;
use axum::http::header;
use axum::response::{IntoResponse, Response};

use crate::action::fnv1a;
use crate::arg::{Flag, Text};
use crate::attrs::{Attrs, component};

/// The script's file name, as an app routes it.
pub const FILE: &str = "wash.js";

/// The script: which of the page's pictures its wash is painted from, and the dissolve from one to the next. A module with
/// no dependencies, on any page with a [`Wash`].
pub const SOURCE: &str = include_str!("../wash.js");

static QUERY: LazyLock<String> = LazyLock::new(|| format!("v={:016x}", fnv1a(SOURCE.as_bytes())));

/// `path`, where the app routes [`serve`], with a hash of the script, so it can be kept for good and a new one is fetched
/// again. [`Head::wash`](crate::Head::wash) writes it.
#[must_use]
pub fn url(path: &str) -> String {
    format!("{path}?{}", *QUERY)
}

/// The script, as a handler. Asked for by [`url`] it is cached for a year as immutable; any other way, for an hour.
#[expect(
    clippy::unused_async,
    reason = "axum takes a handler as an async fn, and this one has nothing to wait for"
)]
pub async fn serve(RawQuery(query): RawQuery) -> Response {
    let cache = if query.as_deref() == Some(QUERY.as_str()) {
        "public, max-age=31536000, immutable"
    } else {
        "public, max-age=3600"
    };
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, cache),
        ],
        SOURCE,
    )
        .into_response()
}

/// How much of the picture's colour a page takes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Level {
    /// The picture's colour at 60% over the ground: kōan's, behind pages that are mostly text.
    #[default]
    Record,
    /// The colour whole, and held less tightly, with the quieter text colours moved away from the ground to keep their
    /// contrast: for an app whose pages are pictures.
    Bright,
}

/// The page's picture, blurred to colour and drifting behind everything: `kit::Wash::new()`, once, straight inside
/// `<body>` and outside anything a patch replaces.
///
/// It has nothing to show until it is given a picture, either here ([`picture`](Self::picture)), so the page opens on it,
/// or by the kit's script ([`Head::wash`](crate::Head::wash)) from the page itself: `data-wash` on an element names the
/// wash of the page's picture, or of an open dialog's, and `data-wash-item` that of each picture in a listing, which the
/// wash follows as the page scrolls. One picture dissolves into the next, from wherever the last had come to.
///
/// The compositor draws all of it, so a page is never laid out or painted for it. It stands still where less motion is
/// asked for, and is gone where less transparency is.
#[must_use = "a wash draws nothing until it is rendered"]
#[derive(Clone, Debug, Default, Template)]
#[template(path = "wash.html")]
pub struct Wash<'a> {
    url: Text<'a>,
    data: Text<'a>,
    level: Level,
    still: bool,
    attrs: Attrs<'a>,
}

impl<'a> Wash<'a> {
    /// The wash of a page with no picture yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// The picture the page opens on, at the `url` its `data-wash` gives and as `data`, the same picture in a `data:` URL,
    /// so it is there as the page first shows. The page's `img-src` needs `data:`.
    pub fn picture(mut self, url: impl Into<Text<'a>>, data: impl Into<Text<'a>>) -> Self {
        self.url = url.into();
        self.data = data.into();
        self
    }

    /// How much of the picture's colour it takes. The pictures are drawn for a level, so give each the same.
    pub fn level(mut self, level: Level) -> Self {
        self.level = level;
        self
    }

    /// Whether it stands still rather than drifts: a player's wash while nothing plays. The page's script turns it by the
    /// `still` class.
    pub fn still(mut self, on: impl Into<Flag>) -> Self {
        self.still = on.into().get();
        self
    }

    fn bright(&self) -> bool {
        self.level == Level::Bright
    }
}

component!(Wash);

#[cfg(feature = "wash")]
pub use field::Field;

#[cfg(feature = "wash")]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "colours held between 0 and 255, and places in pictures far smaller than a float counts exactly"
)]
mod field {
    use base64::Engine as _;

    use super::Level;

    /// The side a picture is blurred at, and the blur's radius and saturation: koan-kit's (`theme/wash.rs`).
    const SIDE: usize = 128;
    const RADIUS: usize = 10;
    const SATURATION: f64 = 1.6;
    /// The side a field is kept at: the blur leaves nothing finer.
    const KEPT: usize = 16;
    /// The side each scheme's half of the picture is drawn at.
    const DRAWN: usize = 64;
    /// The opacity `wash.css` lays the picture over the ground at.
    const LAID: f64 = 0.8;

    /// A picture reduced to what a wash needs of it: 16 by 16 colours, in 768 bytes, small enough to keep beside the
    /// picture's other facts and to draw a page's wash from without opening the picture again.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Field([u8; Self::BYTES]);

    impl Field {
        /// The bytes of a field: red, green and blue, row by row.
        pub const BYTES: usize = KEPT * KEPT * 3;

        /// The field of a picture's pixels, as straight RGBA. A thumbnail is picture enough. `None` unless `rgba` holds
        /// `width` by `height` pixels.
        #[must_use]
        pub fn of_rgba(rgba: &[u8], width: u32, height: u32) -> Option<Self> {
            let (across, down) = (width as usize, height as usize);
            if across == 0 || down == 0 || rgba.len() != across.checked_mul(down)?.checked_mul(4)? {
                return None;
            }
            let mut channels = small(rgba, across, down);
            for channel in &mut channels {
                blur(channel);
            }
            let cell = SIDE / KEPT;
            let mut out = [0; Self::BYTES];
            for (at, byte) in out.iter_mut().enumerate() {
                let (x, y, channel) = (at / 3 % KEPT, at / 3 / KEPT, at % 3);
                let mut sum = 0.0;
                for dy in 0..cell {
                    for dx in 0..cell {
                        sum += channels[channel][(y * cell + dy) * SIDE + x * cell + dx];
                    }
                }
                *byte = encoded(sum / (cell * cell) as f64);
            }
            Some(Self(out))
        }

        /// A field kept as [`as_bytes`](Self::as_bytes) gave it.
        #[must_use]
        pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
            bytes.try_into().ok().map(Self)
        }

        /// The field's bytes, to keep.
        #[must_use]
        pub fn as_bytes(&self) -> &[u8] {
            &self.0
        }

        /// The picture a [`Wash`](super::Wash) draws, as a PNG: the colours held where text over them still reads, for the
        /// dark scheme on its left half and the light on its right.
        #[must_use]
        #[expect(
            clippy::missing_panics_doc,
            reason = "the pixels always fill the size given, and a Vec takes every write"
        )]
        pub fn png(&self, level: Level) -> Vec<u8> {
            let lab = self.drawn();
            let mut rgb = Vec::with_capacity(DRAWN * 2 * DRAWN * 3);
            for row in lab.chunks(DRAWN) {
                for dark in [true, false] {
                    rgb.extend(row.iter().flat_map(|texel| pixel(*texel, dark, level)));
                }
            }
            let mut png = Vec::new();
            let mut encoder = png::Encoder::new(&mut png, (DRAWN * 2) as u32, DRAWN as u32);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_compression(png::Compression::High);
            encoder
                .write_header()
                .and_then(|mut writer| writer.write_image_data(&rgb))
                .expect("the pixels fill the size given, and a Vec takes every write");
            png
        }

        /// The same picture as a `data:` URL, for [`Wash::picture`](super::Wash::picture).
        #[must_use]
        pub fn data_url(&self, level: Level) -> String {
            let png = base64::engine::general_purpose::STANDARD.encode(self.png(level));
            format!("data:image/png;base64,{png}")
        }

        /// The field's cubic B-spline, in `OKLab`, at the side it is drawn: smooth however far it is magnified, and
        /// blended in an even space, where sRGB's own encoding would dull the meeting of two colours.
        fn drawn(&self) -> Vec<[f64; 3]> {
            let lab: Vec<[f64; 3]> = self
                .0
                .as_chunks::<3>()
                .0
                .iter()
                .map(|texel| lab(texel.map(linear)))
                .collect();
            let taps: Vec<([usize; 4], [f64; 4])> = (0..DRAWN)
                .map(|at| {
                    let t = (at as f64 + 0.5) / DRAWN as f64 * KEPT as f64 - 0.5;
                    let (i, f) = (t.floor(), t - t.floor());
                    let (f2, f3) = (f * f, f * f * f);
                    let tap = |k: f64| (i + k).clamp(0.0, (KEPT - 1) as f64) as usize;
                    (
                        [tap(-1.0), tap(0.0), tap(1.0), tap(2.0)],
                        [
                            (1.0 - 3.0 * f + 3.0 * f2 - f3) / 6.0,
                            (4.0 - 6.0 * f2 + 3.0 * f3) / 6.0,
                            (1.0 + 3.0 * f + 3.0 * f2 - 3.0 * f3) / 6.0,
                            f3 / 6.0,
                        ],
                    )
                })
                .collect();
            let mut out = Vec::with_capacity(DRAWN * DRAWN);
            for (ys, down) in &taps {
                for (xs, across) in &taps {
                    let mut texel = [0.0; 3];
                    for (y, wy) in ys.iter().zip(down) {
                        for (x, wx) in xs.iter().zip(across) {
                            for (sum, v) in texel.iter_mut().zip(lab[y * KEPT + x]) {
                                *sum += v * wy * wx;
                            }
                        }
                    }
                    out.push(texel);
                }
            }
            out
        }
    }

    /// One pixel of the picture for one scheme: the colour held to the level's luminance, laid over the ground at its
    /// strength, and taken as much further from the ground as [`LAID`] brings it back.
    fn pixel(texel: [f64; 3], dark: bool, level: Level) -> [u8; 3] {
        let (strength, limit) = match (level, dark) {
            (Level::Record, true) => (0.6, (0.2831 + 0.05) / 4.6 - 0.05),
            (Level::Record, false) => (0.6, 0.86),
            (Level::Bright, true) => (1.0, 0.06),
            (Level::Bright, false) => (1.0, 0.75),
        };
        let ground = if dark {
            f64::from(0x1e_u8) / 255.0
        } else {
            1.0
        };
        let mut rgb = linear_from_lab(texel).map(|v| v.clamp(0.0, 1.0));
        let y = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
        if dark && y > limit {
            rgb = rgb.map(|v| v * limit / y);
        } else if !dark && y < limit {
            let t = (limit - y) / (1.0 - y);
            rgb = rgb.map(|v| v + (1.0 - v) * t);
        }
        rgb.map(|v| {
            let laid = ground + (gamma(v) - ground) * strength / LAID;
            (laid.clamp(0.0, 1.0) * 255.0).round() as u8
        })
    }

    /// The picture at [`SIDE`], each pixel the mean of those it covers, over black where it is transparent, saturated, as
    /// linear red, green and blue.
    fn small(rgba: &[u8], w: usize, h: usize) -> [Vec<f64>; 3] {
        let decode: Vec<f64> = (0..=255).map(linear).collect();
        let span = |at: usize, of: usize| {
            let from = at * of / SIDE;
            from..((at + 1) * of).div_ceil(SIDE).max(from + 1).min(of)
        };
        let mut out = [(); 3].map(|()| Vec::with_capacity(SIDE * SIDE));
        for y in 0..SIDE {
            for x in 0..SIDE {
                let (mut sum, mut n) = ([0.0; 3], 0.0);
                for sy in span(y, h) {
                    for sx in span(x, w) {
                        let at = (sy * w + sx) * 4;
                        let alpha = f64::from(rgba[at + 3]) / 255.0;
                        for (c, sum) in sum.iter_mut().enumerate() {
                            *sum += decode[usize::from(rgba[at + c])] * alpha;
                        }
                        n += 1.0;
                    }
                }
                let rgb = sum.map(|v| v / n);
                let luma = 0.2125 * rgb[0] + 0.7154 * rgb[1] + 0.0721 * rgb[2];
                for (channel, v) in out.iter_mut().zip(rgb) {
                    channel.push((luma + (v - luma) * SATURATION).clamp(0.0, 1.0));
                }
            }
        }
        out
    }

    /// Three box passes each way, about a Gaussian of the radius, the edge held rather than read past as black.
    fn blur(channel: &mut [f64]) {
        let mut line = [0.0; SIDE];
        for _ in 0..3 {
            for (stride, step) in [(SIDE, 1), (1, SIDE)] {
                for start in (0..SIDE).map(|n| n * stride) {
                    for (at, v) in line.iter_mut().enumerate() {
                        *v = channel[start + at * step];
                    }
                    let held = |at: usize| line[at.saturating_sub(RADIUS).min(SIDE - 1)];
                    // `held` reads `RADIUS` behind its argument, so the window is 0..=2 * RADIUS ahead of `at`.
                    let mut sum: f64 = (0..=2 * RADIUS).map(held).sum();
                    for at in 0..SIDE {
                        channel[start + at * step] = sum / (2 * RADIUS + 1) as f64;
                        sum += held(at + 2 * RADIUS + 1) - held(at);
                    }
                }
            }
        }
    }

    fn linear(v: u8) -> f64 {
        let v = f64::from(v) / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    }

    fn gamma(v: f64) -> f64 {
        if v <= 0.003_130_8 {
            v * 12.92
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        }
    }

    fn encoded(v: f64) -> u8 {
        (gamma(v.clamp(0.0, 1.0)) * 255.0).round() as u8
    }

    #[expect(
        clippy::many_single_char_names,
        reason = "the colour spaces' own names"
    )]
    fn lab([r, g, b]: [f64; 3]) -> [f64; 3] {
        let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_994_5 * b).cbrt();
        let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
        let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
        [
            0.210_454_255_3 * l + 0.793_617_785_0 * m - 0.004_072_046_8 * s,
            1.977_998_495_1 * l - 2.428_592_205_0 * m + 0.450_593_709_9 * s,
            0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766_0 * s,
        ]
    }

    fn linear_from_lab([l, a, b]: [f64; 3]) -> [f64; 3] {
        let cube = |v: f64| v * v * v;
        let long = cube(l + 0.396_337_777_4 * a + 0.215_803_757_3 * b);
        let medium = cube(l - 0.105_561_345_8 * a - 0.063_854_172_8 * b);
        let short = cube(l - 0.089_484_177_5 * a - 1.291_485_548_0 * b);
        [
            4.076_741_662_1 * long - 3.307_711_591_3 * medium + 0.230_969_929_2 * short,
            -1.268_438_004_6 * long + 2.609_757_401_1 * medium - 0.341_319_396_5 * short,
            -0.004_196_086_3 * long - 0.703_418_614_7 * medium + 1.707_614_701_0 * short,
        ]
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn solid(rgb: [u8; 3]) -> Field {
            let [r, g, b] = rgb;
            Field::of_rgba(&[r, g, b, 255].repeat(40 * 30), 40, 30).expect("the pixels fill it")
        }

        /// The colour a page shows in the middle of the wash, over its ground.
        fn shown(field: &Field, dark: bool, level: Level) -> [f64; 3] {
            let ground = if dark { 30.0 } else { 255.0 };
            pixel(field.drawn()[DRAWN * DRAWN / 2], dark, level)
                .map(|v| ground + (f64::from(v) - ground) * LAID)
        }

        fn luminance(rgb: [f64; 3]) -> f64 {
            let [r, g, b] = rgb.map(|v| linear(v.round() as u8));
            0.2126 * r + 0.7152 * g + 0.0722 * b
        }

        #[test]
        fn a_field_is_kept_and_read_back() {
            let field = solid([20, 90, 200]);
            assert_eq!(Field::from_bytes(field.as_bytes()).as_ref(), Some(&field));
            assert!(Field::from_bytes(&[0; 5]).is_none());
            assert!(Field::of_rgba(&[0; 7], 1, 1).is_none());
            assert!(Field::of_rgba(&[], 0, 0).is_none());
        }

        #[test]
        fn a_single_pixel_is_picture_enough() {
            let field = Field::of_rgba(&[255, 0, 0, 255], 1, 1).expect("one pixel");
            assert_eq!(field.as_bytes()[..3], [255, 0, 0]);
        }

        /// The quieter text each level is drawn under (`tokens.css`, `wash.css`) reads over the most colour it takes.
        #[test]
        fn muted_text_reads_over_the_most_a_wash_takes() {
            let css = [include_str!("../tokens.css"), include_str!("../wash.css")].concat();
            for (level, dark, muted) in [
                (Level::Record, true, [0x91; 3]),
                (Level::Record, false, [0x66; 3]),
                (Level::Bright, true, [0xb4; 3]),
                (Level::Bright, false, [0x5e; 3]),
            ] {
                let hex = format!("--muted: #{0:02x}{0:02x}{0:02x};", muted[0]);
                assert!(css.contains(&hex), "{hex} is no longer the stylesheet's");
                let most = if dark { [255; 3] } else { [0; 3] };
                let wash = luminance(shown(&solid(most), dark, level)) + 0.05;
                let text = luminance(muted.map(f64::from)) + 0.05;
                let ratio = (wash / text).max(text / wash);
                assert!(ratio >= 4.5, "{level:?}, dark {dark}: {ratio:.2}");
            }
        }

        #[test]
        fn the_picture_holds_both_schemes_and_is_small() {
            let mut rgba = Vec::new();
            for at in 0..64 * 64_u32 {
                let (x, y) = (at % 64, at / 64);
                rgba.extend([(x * 4) as u8, (y * 4) as u8, ((x ^ y) * 4) as u8, 255]);
            }
            let png = Field::of_rgba(&rgba, 64, 64)
                .expect("the pixels fill it")
                .png(Level::Bright);
            assert!(png.len() < 16 * 1024, "{} bytes", png.len());
            let mut reader = png::Decoder::new(std::io::Cursor::new(&png))
                .read_info()
                .expect("it is a PNG");
            let mut out = vec![0; reader.output_buffer_size().expect("it has a size")];
            let info = reader.next_frame(&mut out).expect("it decodes");
            assert_eq!((info.width, info.height), (128, 64));
            assert!(out[0] < 128 && out[127 * 3] > 128, "dark, then light");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flat::Flat as _;

    #[test]
    fn a_wash_holds_its_first_picture() {
        assert_eq!(
            Wash::new().flat().replace("> <", "><"),
            "<div class=\"wash\" aria-hidden=\"true\" data-ignore-morph><div class=\"wash-field\"></div></div>"
        );
        assert_eq!(
            Wash::new()
                .level(Level::Bright)
                .picture("/w/a.png", "data:image/png;base64,AA==")
                .flat()
                .replace("> <", "><"),
            "<div class=\"wash bright\" aria-hidden=\"true\" data-ignore-morph><div class=\"wash-field\">\
             <img src=\"data:image/png;base64,AA==\" data-url=\"/w/a.png\" alt=\"\"></div></div>"
        );
    }

    #[test]
    fn the_script_is_named_by_its_hash() {
        assert!(url("/assets/wash.js").starts_with("/assets/wash.js?v="));
    }
}
