use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

use lofty::config::ParseOptions;
use lofty::file::AudioFile;
use lofty::mp4::{Mp4Codec, Mp4File};
use lofty::prelude::*;
use symphonia::core::meta::{MetadataRevision, StandardTag};
use thiserror::Error;

use crate::db::queries::{Credits, TrackMeta};

#[derive(Debug, Error)]
pub enum MetadataError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("tag error: {0}")]
    Tag(#[from] lofty::error::FileParseError),
}

/// Audio file extensions we care about.
///
/// Only what koan can actually decode. WavPack and Monkey's Audio are absent
/// on purpose: symphonia has no reader for either — there is no `wavpack`
/// feature to turn on, and its `ape` feature is APE *tags*, not the codec — so
/// indexing them would produce library rows that scan, list, and refuse to
/// play.
const AUDIO_EXTENSIONS: &[&str] = &[
    "flac", "mp3", "m4a", "aac", "ogg", "opus", "wav", "aiff", "aif", "alac",
];

/// Check if a path has a supported audio extension.
pub fn is_audio_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| AUDIO_EXTENSIONS.contains(&ext.to_lowercase().as_str()))
}

/// Read metadata from an audio file, returning a TrackMeta ready for DB insertion.
///
/// If lofty fails to parse tags (e.g. corrupted UTF-16 ID3 frames), falls back
/// to Symphonia for duration/properties and infers what we can from the path.
pub fn read_metadata(path: &Path) -> Result<TrackMeta, MetadataError> {
    // Skip empty/tiny files — avoid confusing error messages from lofty/symphonia.
    match std::fs::metadata(path) {
        Ok(m) if m.len() == 0 => {
            return Err(MetadataError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "empty file (0 bytes) — may be a stale mount or incomplete transfer, will retry on next scan: {}",
                    path.display()
                ),
            )));
        }
        Err(e) => return Err(MetadataError::Io(e)),
        _ => {}
    }

    // Embedded art is skipped: a scan wants tags and audio properties, and
    // decoding a few hundred KB of JPEG out of every ID3v2 and FLAC block only
    // to drop it dominated the run. `extract_cover_art` reads it separately,
    // for the one track that needs it at the time it needs it.
    match read_tagged_file(path) {
        Ok(tagged_file) => read_metadata_lofty(path, &tagged_file),
        Err(e) => {
            log::warn!(
                "lofty failed for {}: {}; falling back to probe",
                path.display(),
                e
            );
            read_metadata_fallback(path)
        }
    }
}

/// lofty refuses any tag that would allocate past a global cap, and its default
/// is 16 MB — small enough that one record with 4000x4000 cover art in its
/// Vorbis comments fails to parse at all, dropping every track on it to the
/// Symphonia fallback with worse metadata and three file parses instead of one.
/// The cap exists to stop a hostile file exhausting memory, which 256 MB still
/// does on any machine that can run a music player. lofty keeps the cap for each
/// thread, and a scan reads on many, so this is said before every read.
pub(crate) fn raise_allocation_limit() {
    lofty::config::apply_global_options(
        lofty::config::GlobalOptions::new().allocation_limit(256 * 1024 * 1024),
    );
}

/// lofty's own reader, minus the pictures.
///
/// `extract_cover_art` still reads them, with the defaults, for whichever
/// single track actually needs artwork.
fn read_tagged_file(path: &Path) -> Result<lofty::file::TaggedFile, Box<dyn std::error::Error>> {
    raise_allocation_limit();
    let options = ParseOptions::new().read_cover_art(false);

    // An MP3's embedded art is read and discarded even under
    // `read_cover_art(false)`, so it gets a reader that holds the pictures back
    // rather than a plain file. See `id3v2_pictures`.
    let file_type = lofty::file::FileType::from_path(path);
    if file_type == Some(lofty::file::FileType::Mpeg)
        && let Some(reader) = super::id3v2_pictures::open(path)
    {
        return Ok(
            lofty::probe::Probe::with_file_type(reader, lofty::file::FileType::Mpeg)
                .options(options)
                .read()?,
        );
    }

    Ok(lofty::probe::Probe::open(path)?.options(options).read()?)
}

/// The MusicBrainz release group in a file's tags. Read when an album is looked
/// up rather than kept by the scan, which would have to read every file again
/// to learn it. A damaged file can panic inside lofty, as the scan allows for.
pub fn release_group(path: &Path) -> Option<String> {
    let read = || read_tagged_file(path).map_err(|e| e.to_string());
    let file = std::panic::catch_unwind(std::panic::AssertUnwindSafe(read))
        .unwrap_or_else(|_| Err("panicked while reading tags".into()))
        .inspect_err(|e| log::debug!("release group in {}: {e}", path.display()))
        .ok()?;
    file.primary_tag()
        .or_else(|| file.first_tag())?
        .get_string(ItemKey::MusicBrainzReleaseGroupId)
        .map(|id| id.trim().to_ascii_lowercase())
        .filter(|id| !id.is_empty())
}

/// Full metadata read via lofty (happy path).
fn read_metadata_lofty(
    path: &Path,
    tagged_file: &lofty::file::TaggedFile,
) -> Result<TrackMeta, MetadataError> {
    let properties = tagged_file.properties();
    let duration_ms = properties.duration().as_millis() as i64;
    let sample_rate = properties.sample_rate().map(|r| r as i32);
    let bit_depth = properties.bit_depth().map(|b| b as i32);
    let channels = properties.channels().map(|c| c as i32);
    let bitrate = properties.audio_bitrate().map(|b| b as i32);

    let tag = tagged_file
        .primary_tag()
        .or_else(|| tagged_file.first_tag());

    let musicbrainz = |key| {
        tag.and_then(|tag| tag.get_string(key))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let mbid = musicbrainz(ItemKey::MusicBrainzRecordingId);
    let album_mbid = musicbrainz(ItemKey::MusicBrainzReleaseId);
    let credits = tag.map(credits_of).unwrap_or_default();
    let disc_total = tag.and_then(|t| t.disk_total()).map(|d| d as i32);
    let original_date = musicbrainz(ItemKey::OriginalReleaseDate);
    let release_types = tag.and_then(|t| {
        crate::helpers::release_types(t.get_strings(ItemKey::MusicBrainzReleaseType))
    });

    let (title, artist, album_artist, album, date, disc, track_number, genre, label) =
        if let Some(tag) = tag {
            (
                tag.title().map(|s| s.to_string()),
                tag.artist().map(|s| s.to_string()),
                tag.get_string(ItemKey::AlbumArtist).map(|s| s.to_string()),
                tag.album().map(|s| s.to_string()),
                // Prefer the track date, falling back to the recording date.
                tag.get_string(ItemKey::Year)
                    .or_else(|| tag.get_string(ItemKey::RecordingDate))
                    .map(|s| s.to_string()),
                tag.disk().map(|d| d as i32),
                tag.track().map(|t| t as i32),
                tag.genre().map(|s| s.to_string()),
                tag.get_string(ItemKey::Label).map(|s| s.to_string()),
            )
        } else {
            (None, None, None, None, None, None, None, None, None)
        };

    let title = title.unwrap_or_else(|| {
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Unknown")
            .to_string()
    });
    let artist = artist.unwrap_or_else(|| "Unknown Artist".to_string());
    let album = album.unwrap_or_else(|| "Unknown Album".to_string());

    let file_meta = fs::metadata(path)?;
    let size_bytes = file_meta.len() as i64;
    let mtime = file_meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64);

    let codec = if tagged_file.file_type() == lofty::file::FileType::Mp4 {
        mp4_codec(path)
    } else {
        codec_string(tagged_file.file_type()).to_string()
    };

    Ok(TrackMeta {
        title,
        artist,
        album_artist,
        album,
        date,
        disc,
        disc_total,
        track_number,
        genre,
        label,
        release_types,
        original_date,
        duration_ms: Some(duration_ms),
        codec: Some(codec),
        sample_rate,
        bit_depth,
        channels,
        bitrate,
        size_bytes: Some(size_bytes),
        mtime,
        path: Some(path.to_string_lossy().to_string()),
        server_path: None,
        source: "local".to_string(),
        remote_id: None,
        album_remote_id: None,
        artist_remote_id: None,
        mbid,
        album_mbid,
        remote_url: None,
        album_added_at: mtime.and_then(iso8601_utc),
        credits,
    })
}

/// Each artist the tag names one by one, with their MusicBrainz ids: the
/// `ARTISTS` and `ALBUMARTISTS` Picard and sift write, or for a Vorbis comment
/// without them, a repeated `ARTIST` or `ALBUMARTIST`. ID3v2.4 joins a multi-valued frame with
/// NULs, which is split here whichever way lofty hands it over.
fn credits_of(tag: &lofty::tag::Tag) -> Credits {
    let all = |key: ItemKey| -> Vec<String> {
        tag.get_strings(key)
            .flat_map(|v| v.split('\0'))
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
            .collect()
    };
    let list = |plural: ItemKey, single: ItemKey| {
        let named = all(plural);
        let repeated = all(single);
        if named.is_empty() && repeated.len() > 1 {
            repeated
        } else {
            named
        }
    };
    Credits {
        artists: slashed(
            list(ItemKey::TrackArtists, ItemKey::TrackArtist),
            all(ItemKey::MusicBrainzArtistId),
        ),
        album_artists: slashed(
            list(ItemKey::AlbumArtists, ItemKey::AlbumArtist),
            all(ItemKey::MusicBrainzReleaseArtistId),
        ),
    }
}

/// Picard writes ID3v2.3's multi-valued frames joined with "/". A name may
/// hold a slash of its own ("AC/DC"), so names are split only where the ids,
/// which never do, say how many artists there are.
fn slashed(mut names: Vec<String>, mut ids: Vec<String>) -> Vec<crate::db::queries::Credit> {
    if let [joined] = ids.as_slice()
        && joined.contains('/')
    {
        ids = joined.split('/').map(|s| s.trim().to_string()).collect();
        if let [name] = names.as_slice() {
            let parts: Vec<String> = name.split('/').map(|s| s.trim().to_string()).collect();
            if parts.len() == ids.len() {
                names = parts;
            }
        }
    }
    Credits::pair(names, ids)
}

/// Fallback metadata read when lofty fails. Uses Symphonia to probe
/// duration/codec/properties, and infers artist/album/title from the path.
fn read_metadata_fallback(path: &Path) -> Result<TrackMeta, MetadataError> {
    let file_meta = fs::metadata(path)?;
    let size_bytes = file_meta.len() as i64;
    let mtime = file_meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64);

    // Probe via Symphonia for duration, codec, and audio properties.
    let props = probe_symphonia(path);

    // Try to extract tags from Symphonia's metadata (it's more lenient than lofty
    // for corrupted frames — it skips bad frames instead of erroring).
    //
    // Everything it offers is taken, not just the three obvious fields: a row
    // missing its track number cannot content-match the same track synced from
    // a remote server, so a file that lands here would stay a duplicate even
    // once its tags read correctly.
    let tags = probe_symphonia_tags(path);

    let title = tags.title.unwrap_or_else(|| {
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Unknown")
            .to_string()
    });
    let artist = tags.artist.unwrap_or_else(|| "Unknown Artist".to_string());
    let album = tags.album.unwrap_or_else(|| "Unknown Album".to_string());

    Ok(TrackMeta {
        title,
        artist,
        album_artist: tags.album_artist,
        album,
        date: tags.date,
        disc: tags.disc,
        disc_total: tags.disc_total,
        track_number: tags.track_number,
        genre: tags.genre,
        label: None,
        release_types: None,
        original_date: None,
        duration_ms: props.duration_ms,
        codec: props.codec,
        sample_rate: props.sample_rate,
        bit_depth: props.bit_depth,
        channels: props.channels,
        bitrate: props.bitrate,
        size_bytes: Some(size_bytes),
        mtime,
        path: Some(path.to_string_lossy().to_string()),
        server_path: None,
        source: "local".to_string(),
        remote_id: None,
        album_remote_id: None,
        artist_remote_id: None,
        mbid: None,
        album_mbid: None,
        remote_url: None,
        album_added_at: mtime.and_then(iso8601_utc),
        credits: Default::default(),
    })
}

/// A unix timestamp as the same ISO 8601 UTC string a Subsonic server uses for
/// `created`, so a library mixing local files and remote entries can be ordered
/// by one column without comparing two date formats.
fn iso8601_utc(unix_secs: i64) -> Option<String> {
    chrono::DateTime::from_timestamp(unix_secs, 0)
        .map(|t| t.format("%Y-%m-%dT%H:%M:%SZ").to_string())
}

/// Probed audio properties from Symphonia.
struct SymphoniaProps {
    duration_ms: Option<i64>,
    sample_rate: Option<i32>,
    bit_depth: Option<i32>,
    channels: Option<i32>,
    bitrate: Option<i32>,
    codec: Option<String>,
}

/// Probe audio properties via Symphonia (duration, sample rate, codec, etc.).
fn probe_symphonia(path: &Path) -> SymphoniaProps {
    use symphonia::core::codecs::audio::CODEC_ID_NULL_AUDIO;
    use symphonia::core::formats::probe::Hint;
    use symphonia::core::formats::{FormatOptions, TrackType};
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;

    let empty = SymphoniaProps {
        duration_ms: None,
        sample_rate: None,
        bit_depth: None,
        channels: None,
        bitrate: None,
        codec: None,
    };

    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(_) => return empty,
    };
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let reader = match symphonia::default::get_probe().probe(
        &hint,
        mss,
        FormatOptions::default(),
        MetadataOptions::default(),
    ) {
        Ok(r) => r,
        Err(_) => return empty,
    };

    let track = match reader.default_track(TrackType::Audio) {
        Some(t) => t,
        None => return empty,
    };

    let params = match track.codec_params.as_ref().and_then(|p| p.audio()) {
        Some(p) => p,
        None => return empty,
    };
    let sample_rate = params.sample_rate.map(|r| r as i32);
    let bit_depth = crate::audio::buffer::source_bit_depth(params).map(i32::from);
    let channels = params.channels.as_ref().map(|c| c.count() as i32);

    let duration_ms = params.sample_rate.and_then(|sr| {
        let ms = crate::audio::buffer::track_duration_ms(&*reader, track, sr);
        (ms > 0).then_some(ms as i64)
    });

    let bitrate = params.sample_rate.and_then(|sr| {
        params.bits_per_sample.and_then(|bps| {
            params
                .channels
                .as_ref()
                .map(|ch| (sr as i32 * bps as i32 * ch.count() as i32) / 1000)
        })
    });

    let codec = if params.codec != CODEC_ID_NULL_AUDIO {
        Some(symphonia_codec_name(params.codec))
    } else {
        None
    };

    SymphoniaProps {
        duration_ms,
        sample_rate,
        bit_depth,
        channels,
        bitrate,
        codec,
    }
}

/// Map Symphonia codec type to a human-readable string.
fn symphonia_codec_name(codec: symphonia::core::codecs::audio::AudioCodecId) -> String {
    use symphonia::core::codecs::audio::well_known as ids;
    match codec {
        ids::CODEC_ID_FLAC => "FLAC".to_string(),
        ids::CODEC_ID_MP3 => "MP3".to_string(),
        ids::CODEC_ID_AAC => "AAC".to_string(),
        ids::CODEC_ID_ALAC => "ALAC".to_string(),
        ids::CODEC_ID_VORBIS => "Vorbis".to_string(),
        ids::CODEC_ID_OPUS => "Opus".to_string(),
        ids::CODEC_ID_PCM_S16LE
        | ids::CODEC_ID_PCM_S24LE
        | ids::CODEC_ID_PCM_S32LE
        | ids::CODEC_ID_PCM_F32LE
        | ids::CODEC_ID_PCM_F64LE
        | ids::CODEC_ID_PCM_S16BE
        | ids::CODEC_ID_PCM_S24BE
        | ids::CODEC_ID_PCM_S32BE
        | ids::CODEC_ID_PCM_F32BE
        | ids::CODEC_ID_PCM_F64BE
        | ids::CODEC_ID_PCM_U8 => "PCM".to_string(),
        _ => "Unknown".to_string(),
    }
}

/// Tags Symphonia can give us when lofty cannot parse the file at all.
#[derive(Default)]
struct SymphoniaTags {
    title: Option<String>,
    artist: Option<String>,
    album_artist: Option<String>,
    album: Option<String>,
    date: Option<String>,
    track_number: Option<i32>,
    disc: Option<i32>,
    disc_total: Option<i32>,
    genre: Option<String>,
}

/// Read what tags Symphonia can find. It is more lenient with corrupted ID3
/// frames than lofty.
fn probe_symphonia_tags(path: &Path) -> SymphoniaTags {
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::formats::probe::Hint;
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::{MetadataOptions, StandardTag};

    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(_) => return SymphoniaTags::default(),
    };
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let mut reader = match symphonia::default::get_probe().probe(
        &hint,
        mss,
        FormatOptions::default(),
        MetadataOptions::default(),
    ) {
        Ok(r) => r,
        Err(_) => return SymphoniaTags::default(),
    };

    let mut tags = SymphoniaTags::default();

    // Later revisions win. Symphonia's log is time-ordered and `current()` is
    // the *oldest* revision, not the best one — an MP3 carrying both tags
    // surfaces ID3v1 first and ID3v2 second. ID3v1 is never the one you want:
    // its fields are a fixed 30 bytes, so anything longer arrives silently
    // truncated, and a truncated title then matches nothing on a remote server.
    //
    // This walk accumulates rather than calling `skip_to_latest()`, so a field
    // present only in an older revision still fills a gap the newest one leaves.
    let mut log = reader.metadata();
    loop {
        if let Some(rev) = log.current() {
            for tag in &rev.media.tags {
                match &tag.std {
                    Some(StandardTag::TrackTitle(v)) => tags.title = Some(v.to_string()),
                    Some(StandardTag::Artist(v)) => tags.artist = Some(v.to_string()),
                    Some(StandardTag::AlbumArtist(v)) => tags.album_artist = Some(v.to_string()),
                    Some(StandardTag::Album(v)) => tags.album = Some(v.to_string()),
                    Some(StandardTag::Genre(v)) => tags.genre = Some(v.to_string()),
                    Some(StandardTag::RecordingDate(v)) => tags.date = Some(v.to_string()),
                    Some(StandardTag::RecordingYear(v)) => tags.date = Some(v.to_string()),
                    Some(StandardTag::TrackNumber(v)) => tags.track_number = Some(*v as i32),
                    Some(StandardTag::DiscNumber(v)) => tags.disc = Some(*v as i32),
                    Some(StandardTag::DiscTotal(v)) => tags.disc_total = Some(*v as i32),
                    _ => {}
                }
            }
        }
        if log.pop().is_none() {
            break;
        }
    }

    tags
}

/// Determine codec for an MP4 container file (AAC, ALAC, etc.).
/// Falls back to "AAC" if the file cannot be parsed as Mp4File.
fn mp4_codec(path: &Path) -> String {
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(_) => return "AAC".to_string(),
    };
    let mut reader = std::io::BufReader::new(file);
    match Mp4File::read_from(&mut reader, ParseOptions::new()) {
        Ok(mp4) => match mp4.properties().codec() {
            Some(Mp4Codec::ALAC) => "ALAC".to_string(),
            Some(Mp4Codec::MP3) => "MP3".to_string(),
            Some(Mp4Codec::FLAC) => "FLAC".to_string(),
            _ => "AAC".to_string(),
        },
        Err(_) => "AAC".to_string(),
    }
}

/// Map lofty file type to a human-readable codec string.
pub fn codec_string(ft: lofty::file::FileType) -> &'static str {
    match ft {
        lofty::file::FileType::Flac => "FLAC",
        lofty::file::FileType::Mpeg => "MP3",
        lofty::file::FileType::Mp4 => "AAC",
        lofty::file::FileType::Opus => "Opus",
        lofty::file::FileType::Vorbis => "Vorbis",
        lofty::file::FileType::Wav => "WAV",
        lofty::file::FileType::Aiff => "AIFF",
        _ => "Unknown",
    }
}

/// A codec in the indexer's spelling, whoever named it: a Subsonic server
/// reports its suffix ("flac"), and a record is one format however its
/// sources spelt it. A codec the indexer does not name is put in upper case.
pub fn codec_spelling(codec: &str) -> String {
    [
        "FLAC", "MP3", "AAC", "ALAC", "Vorbis", "Opus", "WAV", "AIFF", "PCM", "Unknown",
    ]
    .into_iter()
    .find(|known| known.eq_ignore_ascii_case(codec))
    .map_or_else(|| codec.to_ascii_uppercase(), str::to_owned)
}

/// Extract embedded front cover art bytes from an audio file.
/// Returns raw image bytes (JPEG/PNG) or None. TIFF images are
/// skipped — the `image` crate only has jpeg+png features and macOS
/// CGImageDestination rejects TIFF for Now Playing artwork.
pub fn extract_cover_art(path: &Path) -> Option<Vec<u8>> {
    raise_allocation_limit();
    let tagged_file = lofty::read_from_path(path).ok()?;
    let tag = tagged_file
        .primary_tag()
        .or_else(|| tagged_file.first_tag())?;

    // Prefer CoverFront, fall back to first picture.
    let pictures = tag.pictures();
    let pic = pictures
        .iter()
        .find(|p| p.pic_type() == lofty::picture::PictureType::CoverFront && !is_tiff(p.data()))
        .or_else(|| pictures.iter().find(|p| !is_tiff(p.data())))?;

    Some(pic.data().to_vec())
}

/// TIFF magic bytes: `II*\0` (little-endian) or `MM\0*` (big-endian).
fn is_tiff(data: &[u8]) -> bool {
    data.len() >= 4
        && ((data[0] == 0x49 && data[1] == 0x49 && data[2] == 0x2A && data[3] == 0x00)
            || (data[0] == 0x4D && data[1] == 0x4D && data[2] == 0x00 && data[3] == 0x2A))
}

/// Extract partial track metadata from a Symphonia probe `MetadataRevision`.
///
/// Used during streaming playback to populate track info before the full file
/// is downloaded (and before lofty can read complete tags).
///
/// Fields not present in the probe metadata are left as `None` or defaults.
/// Callers should merge this with a full `read_metadata()` result once the
/// download completes.
pub fn metadata_from_probe_result(meta: &MetadataRevision, fallback_title: &str) -> TrackMeta {
    let mut title: Option<String> = None;
    let mut artist: Option<String> = None;
    let mut album_artist: Option<String> = None;
    let mut album: Option<String> = None;
    let mut date: Option<String> = None;
    let mut disc: Option<i32> = None;
    let mut disc_total: Option<i32> = None;
    let mut track_number: Option<i32> = None;
    let mut genre: Option<String> = None;
    let mut label: Option<String> = None;
    let mut original_date: Option<String> = None;

    // A non-empty text tag replaces the field; empty values are ignored so a
    // blank tag never shadows a later populated one or the fallback.
    let set_text = |slot: &mut Option<String>, value: &str| {
        if !value.is_empty() {
            *slot = Some(value.to_string());
        }
    };

    for tag in &meta.media.tags {
        let Some(std) = &tag.std else { continue };
        match std {
            StandardTag::TrackTitle(v) => set_text(&mut title, v),
            StandardTag::Artist(v) => set_text(&mut artist, v),
            StandardTag::AlbumArtist(v) => set_text(&mut album_artist, v),
            StandardTag::Album(v) => set_text(&mut album, v),
            StandardTag::ReleaseDate(v) | StandardTag::RecordingDate(v) => set_text(&mut date, v),
            StandardTag::ReleaseYear(y) | StandardTag::RecordingYear(y) if date.is_none() => {
                date = Some(y.to_string())
            }
            StandardTag::OriginalReleaseDate(v) => set_text(&mut original_date, v),
            StandardTag::OriginalReleaseYear(y) if original_date.is_none() => {
                original_date = Some(y.to_string())
            }
            StandardTag::OriginalRecordingDate(v) if date.is_none() => set_text(&mut date, v),
            StandardTag::OriginalRecordingYear(y) if date.is_none() => date = Some(y.to_string()),
            StandardTag::TrackNumber(n) => track_number = Some(*n as i32),
            StandardTag::DiscNumber(n) => disc = Some(*n as i32),
            StandardTag::DiscTotal(n) => disc_total = Some(*n as i32),
            StandardTag::Genre(v) => set_text(&mut genre, v),
            StandardTag::Label(v) => set_text(&mut label, v),
            _ => {}
        }
    }

    TrackMeta {
        title: title.unwrap_or_else(|| fallback_title.to_string()),
        artist: artist.unwrap_or_else(|| "Unknown Artist".to_string()),
        album_artist,
        album: album.unwrap_or_else(|| "Unknown Album".to_string()),
        date,
        disc,
        disc_total,
        track_number,
        genre,
        label,
        release_types: None,
        original_date,
        duration_ms: None,
        codec: None,
        sample_rate: None,
        bit_depth: None,
        channels: None,
        bitrate: None,
        size_bytes: None,
        mtime: None,
        path: None,
        server_path: None,
        source: "streaming".to_string(),
        remote_id: None,
        album_remote_id: None,
        artist_remote_id: None,
        mbid: None,
        album_mbid: None,
        remote_url: None,
        album_added_at: None,
        credits: Default::default(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn slash_joined_credits_split_only_where_the_ids_do() {
        let ids = |s: &str| vec![s.to_string()];
        let both = slashed(ids("A/B"), ids("id-a/id-b"));
        assert_eq!(
            both.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            ["A", "B"]
        );
        assert_eq!(both[1].mbid.as_deref(), Some("id-b"));
        let acdc = slashed(ids("AC/DC"), ids("66c662b6-6e2f-4930-8610-912e24c63ed1"));
        assert_eq!(acdc.len(), 1);
        assert_eq!(acdc[0].name, "AC/DC");
    }

    use super::*;

    /// A file carrying both tags must be read from ID3v2. ID3v1's fields are a
    /// fixed 30 bytes, so preferring it silently truncates every longer title —
    /// which then matches nothing on a remote server, splitting one record into
    /// two albums. Symphonia surfaces the v1 tag as the *first* metadata
    /// revision, so "take the first" is exactly the wrong rule.
    #[test]
    fn id3v2_beats_id3v1() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("both.mp3");
        crate::test_utils::generate_mp3_with_both_tags(
            &path,
            "Golden Skans (David E Sugar Remix)",
            "Golden Skans (David E Sugar R",
        );

        let tags = probe_symphonia_tags(&path);
        assert_eq!(
            tags.title.as_deref(),
            Some("Golden Skans (David E Sugar Remix)")
        );
        // ID3v1 has no track number at all, so this also proves the v2 frame
        // was reached rather than the walk stopping at the first revision.
        assert_eq!(tags.track_number, Some(7));
    }

    #[test]
    fn test_is_audio_file() {
        assert!(is_audio_file(Path::new("track.flac")));
        assert!(is_audio_file(Path::new("track.FLAC")));
        assert!(is_audio_file(Path::new("track.mp3")));
        assert!(is_audio_file(Path::new("track.m4a")));
        assert!(is_audio_file(Path::new("track.ogg")));
        assert!(is_audio_file(Path::new("track.opus")));
        assert!(is_audio_file(Path::new("track.wav")));
        assert!(is_audio_file(Path::new("track.aiff")));

        // Nothing koan cannot decode. Both of these were indexed and neither
        // could be opened, so a library held rows that refused to play.
        assert!(!is_audio_file(Path::new("track.wv")));
        assert!(!is_audio_file(Path::new("track.ape")));

        assert!(!is_audio_file(Path::new("cover.jpg")));
        assert!(!is_audio_file(Path::new("notes.txt")));
        assert!(!is_audio_file(Path::new("playlist.m3u")));
        assert!(!is_audio_file(Path::new("track.pdf")));
        assert!(!is_audio_file(Path::new("noext")));
    }

    #[test]
    fn test_is_audio_file_paths() {
        assert!(is_audio_file(Path::new("/music/artist/album/01.flac")));
        assert!(!is_audio_file(Path::new("/music/artist/album/cover.png")));
    }

    #[test]
    fn test_read_metadata_nonexistent() {
        let result = read_metadata(Path::new("/nonexistent/track.flac"));
        assert!(result.is_err());
    }

    #[test]
    fn test_codec_string() {
        assert_eq!(codec_string(lofty::file::FileType::Flac), "FLAC");
        assert_eq!(codec_string(lofty::file::FileType::Mpeg), "MP3");
        assert_eq!(codec_string(lofty::file::FileType::Opus), "Opus");
        assert_eq!(codec_string(lofty::file::FileType::Wav), "WAV");
    }

    // --- metadata_from_probe_result tests ---

    use symphonia::core::meta::well_known::METADATA_ID_ID3V2;
    use symphonia::core::meta::{MetadataBuilder, MetadataInfo, StandardTag, Tag};

    const TEST_META_INFO: MetadataInfo = MetadataInfo {
        metadata: METADATA_ID_ID3V2,
        short_name: "id3v2",
        long_name: "ID3v2",
    };

    fn make_revision(tags: &[StandardTag]) -> symphonia::core::meta::MetadataRevision {
        let mut builder = MetadataBuilder::new(TEST_META_INFO);
        for std in tags {
            builder.add_tag(Tag::new_from_parts("", "", Some(std.clone())));
        }
        builder.build()
    }

    #[test]
    fn test_probe_track_and_disc_numbers() {
        let rev = make_revision(&[
            StandardTag::TrackTitle("My Song".to_string().into()),
            StandardTag::Artist("Artist".to_string().into()),
            StandardTag::Album("Album".to_string().into()),
            StandardTag::TrackNumber(3),
            StandardTag::TrackTotal(12),
            StandardTag::DiscNumber(2),
            StandardTag::DiscTotal(3),
        ]);
        let meta = metadata_from_probe_result(&rev, "fallback");
        assert_eq!(
            meta.track_number,
            Some(3),
            "track number should come from the track number tag, not the total"
        );
        assert_eq!(meta.disc, Some(2));
        assert_eq!(meta.disc_total, Some(3));
    }

    #[test]
    fn test_probe_original_date_fallback() {
        // The original release date is kept as its own field, not as the date.
        let rev = make_revision(&[
            StandardTag::TrackTitle("My Song".to_string().into()),
            StandardTag::OriginalReleaseDate("1991".to_string().into()),
        ]);
        let meta = metadata_from_probe_result(&rev, "fallback");
        assert_eq!(meta.original_date.as_deref(), Some("1991"));
        assert_eq!(meta.date, None);
    }

    #[test]
    fn test_probe_original_date_not_used_when_date_present() {
        // The release date stays the date; the original is kept beside it.
        let rev = make_revision(&[
            StandardTag::ReleaseDate("2005".to_string().into()),
            StandardTag::OriginalReleaseDate("1991".to_string().into()),
        ]);
        let meta = metadata_from_probe_result(&rev, "fallback");
        assert_eq!(meta.date.as_deref(), Some("2005"));
        assert_eq!(meta.original_date.as_deref(), Some("1991"));
    }

    #[test]
    fn test_probe_empty_values_skipped() {
        // Tags with empty string values should be silently skipped,
        // leaving the corresponding fields as None (or falling back to defaults).
        let rev = make_revision(&[
            StandardTag::Artist(String::new().into()),
            StandardTag::Album(String::new().into()),
            StandardTag::Genre(String::new().into()),
        ]);
        let meta = metadata_from_probe_result(&rev, "Title");
        // Empty artist/album fall back to defaults, not empty string.
        assert_eq!(
            meta.artist, "Unknown Artist",
            "empty artist tag should fall back to 'Unknown Artist'"
        );
        assert_eq!(
            meta.album, "Unknown Album",
            "empty album tag should fall back to 'Unknown Album'"
        );
        assert_eq!(meta.genre, None, "empty genre tag should produce None");
    }

    #[test]
    fn test_probe_defaults() {
        // When no tags are present, artist and album should use the hardcoded defaults.
        // Title should fall back to the fallback_title argument.
        let rev = make_revision(&[]);
        let meta = metadata_from_probe_result(&rev, "Fallback Title");
        assert_eq!(
            meta.title, "Fallback Title",
            "missing title should use fallback_title argument"
        );
        assert_eq!(
            meta.artist, "Unknown Artist",
            "missing artist should default to 'Unknown Artist'"
        );
        assert_eq!(
            meta.album, "Unknown Album",
            "missing album should default to 'Unknown Album'"
        );
        assert_eq!(meta.track_number, None);
        assert_eq!(meta.date, None);
        assert_eq!(meta.genre, None);
        assert_eq!(meta.source, "streaming");
    }

    #[test]
    fn test_mp4_codec_nonexistent_file_falls_back_to_aac() {
        assert_eq!(mp4_codec(Path::new("/nonexistent/track.m4a")), "AAC");
    }

    #[test]
    fn test_mp4_codec_non_mp4_file_falls_back_to_aac() {
        // A non-MP4 file should fail to parse and fall back to "AAC".
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        assert_eq!(mp4_codec(&manifest), "AAC");
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn test_mp4_codec_real_alac_file() {
        // Integration test: verify that a real ALAC .m4a file is correctly
        // identified as "ALAC" rather than "AAC". Skipped silently when the
        // Turtlehead volume is not mounted.
        let alac_path = Path::new(
            "/Volumes/Turtlehead/music/Valet Girls/(2017) PERENNIAL VICE [ALAC]/0101. Valet Girls - Tis the Season.m4a",
        );
        if !alac_path.exists() {
            eprintln!("SKIP: ALAC test file not found (volume not mounted)");
            return;
        }
        assert_eq!(
            mp4_codec(alac_path),
            "ALAC",
            "real ALAC .m4a should be identified as ALAC, not AAC"
        );
    }

    #[test]
    fn a_tag_past_the_cap_of_lofty_is_read_on_every_thread() {
        let chunk = |name: &[u8; 4], content: &[u8]| {
            let size = (content.len() as u32).to_le_bytes();
            [name.as_slice(), &size, content].concat()
        };
        let mut title = b"The title".to_vec();
        title.resize(18 * 1024 * 1024, 0);
        let info = [b"INFO".as_slice(), &chunk(b"INAM", &title)].concat();
        let format: Vec<u8> = [1u16, 1, 8000, 0, 16000, 0, 2, 16]
            .iter()
            .flat_map(|field| field.to_le_bytes())
            .collect();
        let chunks = [
            b"WAVE".to_vec(),
            chunk(b"fmt ", &format),
            chunk(b"LIST", &info),
            chunk(b"data", &[0; 16000]),
        ];
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("long.wav");
        std::fs::write(&path, chunk(b"RIFF", &chunks.concat())).unwrap();
        std::thread::scope(|scope| {
            for _ in 0..2 {
                let read = scope.spawn(|| {
                    let file = read_tagged_file(&path).map_err(|e| e.to_string())?;
                    let tag = file.primary_tag().or_else(|| file.first_tag());
                    Ok::<_, String>(tag.and_then(|t| t.title().map(|t| t.to_string())))
                });
                assert_eq!(read.join().unwrap(), Ok(Some("The title".into())));
            }
            let gain = scope.spawn(|| crate::audio::replaygain::read_tags(&path).is_ok());
            assert!(gain.join().unwrap());
        });
    }

    /// The scan reads MP3 tags through a reader that blanks out the embedded
    /// art (see `id3v2_pictures`). That is only sound if what comes back is
    /// byte-for-byte what lofty would have parsed off the plain file.
    #[test]
    fn holding_the_pictures_back_changes_nothing_lofty_parses() {
        let dir = tempfile::tempdir().unwrap();
        let art: Vec<u8> = (0..40_000u32).map(|i| (i % 251) as u8 + 1).collect();

        for version in [2, 3, 4] {
            let path = dir.path().join(format!("v2{version}.mp3"));
            crate::test_utils::generate_mp3_with_picture(
                &path,
                version,
                "Golden Skans",
                "Klaxons",
                &art,
            );

            let held_back = read_tagged_file(&path).unwrap();
            let plain = lofty::probe::Probe::open(&path)
                .unwrap()
                .options(ParseOptions::new().read_cover_art(false))
                .read()
                .unwrap();

            let tags = |f: &lofty::file::TaggedFile| {
                let tag = f.primary_tag().or_else(|| f.first_tag()).unwrap();
                (
                    tag.title().map(|s| s.to_string()),
                    tag.artist().map(|s| s.to_string()),
                )
            };
            assert_eq!(tags(&held_back), tags(&plain), "v2.{version}");
            assert_eq!(
                tags(&held_back),
                (Some("Golden Skans".into()), Some("Klaxons".into())),
                "v2.{version}: the frame after the picture must survive intact"
            );
            assert_eq!(
                held_back.properties().duration(),
                plain.properties().duration(),
                "v2.{version}"
            );

            // And the art is still there for whoever actually wants it.
            assert_eq!(extract_cover_art(&path), Some(art.clone()), "v2.{version}");
        }
    }
}
