//! Making a picture small before it is kept: WebP, and no longer than 3840
//! pixels a side.
//!
//! WebP because everything that shows one can decode it. AVIF is a fifth smaller
//! for the same look, but takes ten times as long to make, and Android 10 and 11
//! and the desktop app do not read it.

use std::io::Cursor;
use std::sync::{Mutex, PoisonError};

use image::codecs::{jpeg::JpegDecoder, png::PngDecoder, webp::WebPDecoder};
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder};
use libwebp_sys as webp;

use crate::index::folder_art::image_mime;

const LONGEST: u32 = 3840;
/// Past it a picture is drawn smaller than it is, and hides more.
const LARGE: u32 = 2048;
const QUALITY: f32 = 85.0;
const QUALITY_LARGE: f32 = 80.0;
/// The most pixels that are decoded, at up to a dozen bytes each. A larger
/// picture is kept as it came.
const MOST_PIXELS: u64 = 25_000_000;

/// Whether `shrink` could make this one smaller, by its kind alone.
pub(super) fn may(bytes: &[u8]) -> bool {
    match image_mime(bytes) {
        Some("image/jpeg" | "image/png") => true,
        // As one from a server that has made it small is. Doing so again would
        // cost it more than it saves.
        Some("image/webp") => {
            WebPDecoder::new(Cursor::new(bytes)).is_ok_and(|decoder| too_long(&decoder))
        }
        _ => false,
    }
}

/// The picture made small, or `None` where it is to be kept as it is: it moves,
/// it cannot be read, its colours cannot be carried over, or there is little to
/// gain. One at a time, behind whatever else this machine is doing.
pub(super) fn shrink(bytes: &[u8]) -> Option<Vec<u8>> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    if !may(bytes) {
        return None;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    // On a thread of its own, whose priority ends with it, and where a decoder
    // that panics takes nothing else along.
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("koan-shrink".into())
            .spawn_scoped(scope, || {
                stand_back();
                shrunk(bytes)
            })
            .inspect_err(|e| log::warn!("could not start making a picture small: {e}"))
            .ok()?
            .join()
            .ok()?
    })
}

fn stand_back() {
    crate::qos::set_current(crate::qos::Qos::Background);
    #[cfg(target_os = "linux")]
    // SAFETY: nothing is pointed to. On Linux 0 is the calling thread alone.
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 19);
    }
}

fn too_long(decoder: &impl ImageDecoder) -> bool {
    let (width, height) = decoder.dimensions();
    width.max(height) > LONGEST
}

fn shrunk(bytes: &[u8]) -> Option<Vec<u8>> {
    let from = Cursor::new(bytes);
    match image_mime(bytes)? {
        "image/jpeg" => encoded(JpegDecoder::new(from).ok()?, bytes.len()),
        "image/png" => {
            let decoder = PngDecoder::new(from).ok()?;
            if decoder.is_apng().ok()? {
                return None;
            }
            encoded(decoder, bytes.len())
        }
        "image/webp" => {
            let decoder = WebPDecoder::new(from).ok()?;
            if decoder.has_animation() {
                return None;
            }
            encoded(decoder, bytes.len())
        }
        _ => None,
    }
}

fn encoded(mut decoder: impl ImageDecoder, came: usize) -> Option<Vec<u8>> {
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MOST_PIXELS {
        return None;
    }
    let reduced = too_long(&decoder);
    let profile = decoder.icc_profile().ok()?;
    // What is encoded is RGB, which a profile of greys or inks says nothing of.
    if profile
        .as_ref()
        .is_some_and(|p| p.get(16..20) != Some(b"RGB "))
    {
        return None;
    }
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder).ok()?;
    image.apply_orientation(orientation);
    let small = Picture::of(image)?.fitted()?.encode()?;
    let small = match profile {
        Some(profile) => with_profile(&small, &profile)?,
        None => small,
    };
    // Encoding it again loses a little, which has to be worth it.
    let most = if reduced { came } else { came / 10 * 9 };
    (small.len() < most).then_some(small)
}

/// One of libwebp's, with memory of its own.
struct Picture(webp::WebPPicture);

impl Drop for Picture {
    fn drop(&mut self) {
        // SAFETY: made by `WebPPicture::new`, and freed only here.
        unsafe { webp::WebPPictureFree(&mut self.0) }
    }
}

impl Picture {
    fn of(image: DynamicImage) -> Option<Self> {
        type Import = unsafe extern "C" fn(*mut webp::WebPPicture, *const u8, i32) -> i32;
        let (width, height) = (
            i32::try_from(image.width()).ok()?,
            i32::try_from(image.height()).ok()?,
        );
        let (pixels, across, import): (Vec<u8>, i32, Import) = if image.color().has_alpha() {
            let pixels = image.into_rgba8().into_raw();
            (pixels, width.checked_mul(4)?, webp::WebPPictureImportRGBA)
        } else {
            let pixels = image.into_rgb8().into_raw();
            (pixels, width.checked_mul(3)?, webp::WebPPictureImportRGB)
        };
        let mut picture = Self(webp::WebPPicture::new().ok()?);
        picture.0.width = width;
        picture.0.height = height;
        // SAFETY: `pixels` is `height` rows of `across` bytes, and is copied.
        let imported = unsafe { import(&mut picture.0, pixels.as_ptr(), across) };
        (imported != 0).then_some(picture)
    }

    /// Within `LONGEST` a side. Never enlarged.
    fn fitted(mut self) -> Option<Self> {
        let longest = i32::try_from(LONGEST).ok()?;
        let (width, height) = (self.0.width, self.0.height);
        if width.max(height) <= longest {
            return Some(self);
        }
        // The other side is worked out where it is 0, which is no good to one
        // so thin that it comes to none.
        let side = |this: i32, other: i32| {
            let scaled = i64::from(this) * i64::from(longest) / i64::from(this.max(other));
            i32::try_from(scaled.max(1)).ok()
        };
        let (width, height) = (side(width, height)?, side(height, width)?);
        // SAFETY: the picture holds the pixels `of` gave it.
        let rescaled = unsafe { webp::WebPPictureRescale(&mut self.0, width, height) };
        (rescaled != 0).then_some(self)
    }

    fn encode(mut self) -> Option<Vec<u8>> {
        let mut config = webp::WebPConfig::new().ok()?;
        let large = self.0.width.max(self.0.height) > i32::try_from(LARGE).ok()?;
        config.quality = if large { QUALITY_LARGE } else { QUALITY };
        // SAFETY: the writer outlives the call that writes to it, and its memory
        // is copied before it is cleared.
        unsafe {
            let mut writer = std::mem::zeroed::<webp::WebPMemoryWriter>();
            webp::WebPMemoryWriterInit(&mut writer);
            self.0.writer = Some(webp::WebPMemoryWrite);
            self.0.custom_ptr = (&raw mut writer).cast();
            let encoded = webp::WebPEncode(&config, &mut self.0) != 0 && !writer.mem.is_null();
            let bytes =
                encoded.then(|| std::slice::from_raw_parts(writer.mem, writer.size).to_vec());
            webp::WebPMemoryWriterClear(&mut writer);
            bytes
        }
    }
}

/// `file`, a still WebP, saying which colours its numbers are. What says so
/// comes after a header that a file with no transparency has yet to be given.
fn with_profile(file: &[u8], profile: &[u8]) -> Option<Vec<u8>> {
    const PROFILE: u8 = 0x20;
    const HEADER: usize = 18;
    let chunks = file.get(12..)?;
    let (header, rest) = if chunks.starts_with(b"VP8X") {
        let mut header: [u8; HEADER] = chunks.get(..HEADER)?.try_into().ok()?;
        header[8] |= PROFILE;
        (header, &chunks[HEADER..])
    } else {
        let (width, height) = WebPDecoder::new(Cursor::new(file)).ok()?.dimensions();
        let mut header = [0; HEADER];
        header[..4].copy_from_slice(b"VP8X");
        header[4] = 10;
        header[8] = PROFILE;
        header[12..15].copy_from_slice(&(width - 1).to_le_bytes()[..3]);
        header[15..18].copy_from_slice(&(height - 1).to_le_bytes()[..3]);
        (header, chunks)
    };
    let odd = profile.len() % 2;
    let size = 4 + HEADER + 8 + profile.len() + odd + rest.len();
    let mut out = Vec::with_capacity(8 + size);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&u32::try_from(size).ok()?.to_le_bytes());
    out.extend_from_slice(b"WEBP");
    out.extend_from_slice(&header);
    out.extend_from_slice(b"ICCP");
    out.extend_from_slice(&u32::try_from(profile.len()).ok()?.to_le_bytes());
    out.extend_from_slice(profile);
    out.extend_from_slice(&[0][..odd]);
    out.extend_from_slice(rest);
    Some(out)
}

#[cfg(test)]
pub(super) mod tests {
    use image::codecs::jpeg::JpegEncoder;
    use image::codecs::png::PngEncoder;
    use image::{ExtendedColorType, ImageEncoder, RgbImage, RgbaImage};

    use super::*;

    /// Something of a photograph: no two parts of it alike, and none of it noise.
    fn scene(width: u32, height: u32) -> RgbImage {
        RgbImage::from_fn(width, height, |x, y| {
            let wave =
                |by: f32| ((x as f32 / by).sin() * (y as f32 / (by + 5.0)).cos() + 1.0) / 2.0;
            image::Rgb([31.0, 11.0, 5.0].map(|by| (wave(by) * 255.0) as u8))
        })
    }

    fn jpeg_of(image: &RgbImage, with: impl FnOnce(&mut JpegEncoder<&mut Vec<u8>>)) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut bytes, 98);
        with(&mut encoder);
        let (width, height) = image.dimensions();
        encoder
            .write_image(image, width, height, ExtendedColorType::Rgb8)
            .unwrap();
        bytes
    }

    pub(in super::super) fn photograph() -> Vec<u8> {
        jpeg_of(&scene(320, 200), |_| {})
    }

    fn png_of(image: &RgbaImage) -> Vec<u8> {
        let mut bytes = Vec::new();
        let (width, height) = image.dimensions();
        PngEncoder::new(&mut bytes)
            .write_image(image, width, height, ExtendedColorType::Rgba8)
            .unwrap();
        bytes
    }

    fn profile(space: &[u8; 4]) -> Vec<u8> {
        let mut profile = vec![7; 131];
        profile[16..20].copy_from_slice(space);
        profile
    }

    #[test]
    fn a_photograph_is_made_smaller_and_looks_the_same() {
        let scene = scene(320, 200);
        let came = jpeg_of(&scene, |_| {});
        let small = shrink(&came).unwrap();
        assert!(small.len() < came.len() / 10 * 9);
        assert_eq!(image_mime(&small), Some("image/webp"));
        let shown = image::load_from_memory(&small).unwrap().into_rgb8();
        assert_eq!(shown.dimensions(), (320, 200));
        let apart: u64 = shown
            .iter()
            .zip(scene.iter())
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum();
        assert!(apart / (shown.len() as u64) < 6);
        // It is not made small twice.
        assert!(!may(&small));
        assert_eq!(shrink(&small), None);
    }

    #[test]
    fn one_too_long_is_reduced_and_stands_upright() {
        // As a camera held on its side writes it: turned a quarter to be shown.
        let turned = vec![
            b'I', b'I', 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
        ];
        let came = jpeg_of(&scene(4800, 60), |encoder| {
            encoder.set_exif_metadata(turned).unwrap();
        });
        let small = shrink(&came).unwrap();
        let decoder = WebPDecoder::new(Cursor::new(&small)).unwrap();
        assert_eq!(decoder.dimensions(), (48, 3840));
    }

    #[test]
    fn its_colours_go_with_it() {
        let scene = scene(320, 200);
        let came = jpeg_of(&scene, |encoder| {
            encoder.set_icc_profile(profile(b"RGB ")).unwrap();
        });
        let small = shrink(&came).unwrap();
        let mut decoder = WebPDecoder::new(Cursor::new(&small)).unwrap();
        assert_eq!(decoder.icc_profile().unwrap(), Some(profile(b"RGB ")));
        let shown = DynamicImage::from_decoder(decoder).unwrap();
        assert_eq!((shown.width(), shown.height()), (320, 200));
        // Inks are not RGB.
        let came = jpeg_of(&scene, |encoder| {
            encoder.set_icc_profile(profile(b"CMYK")).unwrap();
        });
        assert_eq!(shrink(&came), None);
    }

    #[test]
    fn what_shows_through_still_does() {
        let mut picture = DynamicImage::ImageRgb8(scene(320, 200)).into_rgba8();
        for (x, _, pixel) in picture.enumerate_pixels_mut() {
            pixel.0[3] = if x < 100 { 0 } else { 255 };
        }
        for profiled in [false, true] {
            let small = shrink(&png_of(&picture)).unwrap();
            let small = if profiled {
                with_profile(&small, &profile(b"RGB ")).unwrap()
            } else {
                small
            };
            let shown = image::load_from_memory(&small).unwrap().into_rgba8();
            assert_eq!(shown.get_pixel(50, 100).0[3], 0);
            assert_eq!(shown.get_pixel(200, 100).0[3], 255);
        }
    }

    #[test]
    fn some_are_left_as_they_came() {
        assert_eq!(shrink(b"GIF89a"), None);
        assert_eq!(shrink(b"\xff\xd8 and no more"), None);
        // Nothing to gain.
        let flat = png_of(&RgbaImage::from_pixel(64, 64, image::Rgba([9, 9, 9, 255])));
        let once = shrink(&flat).unwrap_or(flat);
        assert_eq!(shrink(&once), None);
        // It moves.
        let mut moving = png_of(&DynamicImage::ImageRgb8(scene(320, 200)).into_rgba8());
        assert!(shrink(&moving).is_some());
        let mut frames = b"acTL\0\0\0\x02\0\0\0\0".to_vec();
        let crc = !frames.iter().fold(!0_u32, |crc, byte| {
            (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
                (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg())
            })
        });
        frames.extend(crc.to_be_bytes());
        moving.splice(33..33, [vec![0, 0, 0, 8], frames].concat());
        assert_eq!(shrink(&moving), None);
        // Its header asks for more memory than there is to give.
        let mut huge = photograph();
        let size = huge.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap() + 5;
        huge[size..size + 4].copy_from_slice(&[0xFF, 0xDC, 0xFF, 0xDC]);
        assert_eq!(shrink(&huge), None);
    }
}
