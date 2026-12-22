//! What else metamuse has gathered about an artist or album beside the text
//! their pages open with (`artist_info`, `album_info`): reviews, further
//! pictures, controversies.
//!
//! Asked for as a page opens and kept nowhere here. metamuse holds it already
//! and answers at once with what it has, and a second copy would only go stale.
//! The question goes to the signed-in server where that keeps metamuse
//! (`koanGathered`), else to this device's own.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::config::Config;
use crate::db::connection::DbError;
use crate::db::pool::Pool;
use crate::remote::client::SubsonicError;
use crate::remote::metamuse::{self, About, Controversy, Gathered, MetamuseError, Review};
use crate::remote::wikimedia;
use crate::{album_info, artist_info};

/// How long one question waits for sources that have not answered.
pub const PATIENCE: Duration = Duration::from_secs(6);
const MAX_PICTURES: usize = 24;
/// The most a picture may be. Smaller renditions are asked for where a source
/// has them.
const MAX_BYTES: u64 = 16 << 20;

#[derive(Debug, Error)]
pub enum GatheredError {
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("database error: {0}")]
    Pool(#[from] DbError),
    #[error("metamuse: {0}")]
    Metamuse(#[from] MetamuseError),
    #[error("server: {0}")]
    Server(#[from] SubsonicError),
    #[error("picture: {0}")]
    Http(#[from] reqwest::Error),
    #[error("picture: {0}")]
    Io(#[from] std::io::Error),
    #[error("a picture of more than {MAX_BYTES} bytes")]
    TooLarge,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Found {
    pub reviews: Vec<Review>,
    pub pictures: Vec<Picture>,
    pub controversies: Vec<Controversy>,
    /// False while sources have yet to answer: asking again brings the rest.
    pub complete: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    /// What `picture` takes, the same from one run to the next.
    pub id: i64,
    /// The original, at its source.
    pub url: String,
    /// The original's width in pixels, where the source says.
    pub width: Option<u32>,
    /// Its width over its height, where the source says.
    pub aspect: Option<f32>,
    /// The one that heads the artist's page.
    pub heading: bool,
    /// Who made it and under what licence, or whose site it is from.
    pub credit: String,
}

/// Pictures of the artist, the one that heads their page first, and what
/// controversies are written up.
pub fn artist(pool: &Pool, artist_id: i64) -> Result<Found, GatheredError> {
    let (subject, held) = {
        let db = pool.get()?;
        (
            artist_info::subject(&db.conn, artist_id)?,
            artist_info::cached(&db.conn, artist_id)?,
        )
    };
    let Some(subject) = subject else {
        return Ok(nothing());
    };
    let gathered = ask(&About::Artist(subject.who()))?;
    let heading = held.and_then(|held| held.image_url);
    Ok(found(gathered, heading.as_deref()))
}

/// Reviews of the album. Its cover is the library's own, so no pictures.
pub fn album(pool: &Pool, album_id: i64) -> Result<Found, GatheredError> {
    let subject = album_info::subject(&pool.get()?.conn, album_id)?;
    let Some(subject) = subject else {
        return Ok(nothing());
    };
    let mut found = found(ask(&About::Album(&subject.identified()))?, None);
    found.pictures.clear();
    Ok(found)
}

fn nothing() -> Found {
    Found {
        complete: true,
        ..Default::default()
    }
}

/// Nothing where there is no metamuse, or the server that keeps it does not
/// pass this on.
fn ask(about: &About) -> Result<Gathered, GatheredError> {
    if let Some(server) = metamuse::keeper() {
        return if crate::remote::profile::probed(server.auth())
            .is_some_and(|p| p.offers(crate::remote::profile::GATHERED))
        {
            Ok(server.koan_gathered(about)?)
        } else {
            Ok(Gathered::finished())
        };
    }
    let own = &Config::cached().metamuse;
    if !own.is_set() {
        return Ok(Gathered::finished());
    }
    Ok(metamuse::gathered(own, about, PATIENCE)?)
}

/// `gathered` as a page shows it, `heading` being where its own picture is.
fn found(gathered: Gathered, heading: Option<&str>) -> Found {
    let mut seen = HashSet::new();
    let mut known = PICTURES.lock().unwrap_or_else(|e| e.into_inner());
    let mut pictures: Vec<Picture> = gathered
        .pictures
        .into_iter()
        .filter(|p| p.small().starts_with("https://") && p.url.starts_with("https://"))
        .filter(|p| seen.insert(p.url.clone()))
        .take(MAX_PICTURES)
        .map(|p| {
            let id = picture_id(p.small());
            known.insert(id, (p.small().to_owned(), p.large()));
            Picture {
                id,
                // A background's are its proportions alone.
                width: p.width.filter(|w| *w > 16).and_then(|w| w.try_into().ok()),
                aspect: match (p.width, p.height) {
                    (Some(w), Some(h)) if w > 0 && h > 0 => Some(w as f32 / h as f32),
                    _ => None,
                },
                heading: heading == Some(p.small()) || heading == Some(p.url.as_str()),
                credit: p.credited(),
                url: p.url,
            }
        })
        .collect();
    pictures.sort_by_key(|p| !p.heading);
    let linked = |url: &str| url.starts_with("https://") || url.starts_with("http://");
    Found {
        reviews: gathered
            .reviews
            .into_iter()
            .filter(|r| linked(&r.url))
            .collect(),
        pictures,
        controversies: gathered
            .controversies
            .into_iter()
            .filter(|c| linked(&c.url) && !c.text.trim().is_empty())
            .collect(),
        complete: gathered.complete,
    }
}

/// Where each picture given out is, small and large, by its id: an app asks
/// by number and never for an address of its own.
static PICTURES: LazyLock<Mutex<HashMap<i64, (String, String)>>> = LazyLock::new(Mutex::default);

fn picture_id(url: &str) -> i64 {
    let digest = Sha256::digest(url.as_bytes());
    digest
        .iter()
        .take(8)
        .fold(0, |id, byte| (id << 8) | i64::from(*byte))
}

/// The picture's bytes from its source, `whole` or as the small rendition.
/// `None` for one not given out since
/// the process started. Hits the network; the caller caches it.
pub fn picture(id: i64, whole: bool) -> Result<Option<Vec<u8>>, GatheredError> {
    let url = PICTURES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&id)
        .cloned();
    let Some((small, large)) = url else {
        return Ok(None);
    };
    let url = if whole { large } else { small };
    let answer = wikimedia::client().get(url).send()?.error_for_status()?;
    let mut bytes = Vec::new();
    answer.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(GatheredError::TooLarge);
    }
    Ok(Some(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::metamuse::GatheredPicture;

    fn at(url: &str, small: Option<&str>) -> GatheredPicture {
        GatheredPicture {
            url: url.into(),
            thumbnail_url: small.map(String::from),
            width: Some(6000),
            height: Some(4000),
            source: "Wikimedia Commons".into(),
            credit: Some("A. Person".into()),
            licence: Some("CC BY 2.0".into()),
        }
    }

    #[test]
    fn the_heading_picture_leads_and_repeats_and_unsafe_addresses_are_left_out() {
        let gathered = Gathered {
            pictures: vec![
                at("https://i/a.jpg", Some("https://i/960px-a.jpg")),
                at("https://i/head.jpg", Some("https://i/head-small.jpg")),
                at("https://i/a.jpg", None),
                at("http://i/b.jpg", None),
                at("file:///etc/passwd", None),
            ],
            ..Gathered::finished()
        };
        let found = found(gathered, Some("https://i/head-small.jpg"));
        let [head, picture] = &found.pictures[..] else {
            panic!("{:?}", found.pictures);
        };
        assert!(head.heading && !picture.heading);
        assert_eq!(picture.url, "https://i/a.jpg");
        assert_eq!((picture.width, picture.aspect), (Some(6000), Some(1.5)));
        assert_eq!(picture.credit, "A. Person · CC BY 2.0");
        assert_eq!(picture.id, picture_id("https://i/960px-a.jpg"));
        let known = PICTURES.lock().unwrap();
        assert_eq!(known[&picture.id].1, "https://i/3840px-a.jpg");
    }

    #[test]
    fn a_picture_nobody_was_given_is_not_fetched() {
        assert!(picture(1, true).unwrap().is_none());
    }
}
