//! metamuse, a metadata service that has already gathered what is written about
//! an artist: <https://github.com/radiosilence/metamuse>.
//!
//! Asked only by MusicBrainz id, so its answer cannot be about another artist
//! of the same name. `[metamuse]` says where it is; without an address nothing
//! here is used.

use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::json;
use thiserror::Error;

use crate::config::MetamuseConfig;

/// The longest metamuse is asked to hold a request while its sources answer.
const HOLD: Duration = Duration::from_secs(8);

const ARTIST: &str = "query($mbid: ID!, $wait: Int!) {
  artists(refs: [{ mbid: $mbid }], waitMs: $wait) {
    retryAfterMs
    artist {
      biographies { text source url }
      images { url thumbnailUrl kind source credit licence }
    }
  }
}";

#[derive(Debug, Error)]
pub enum MetamuseError {
    #[error("{0}")]
    Http(#[from] reqwest::Error),
    #[error("it needs a key, or the key is wrong")]
    Key,
    #[error("it refused the question: {0}")]
    Refused(String),
}

#[derive(Debug, PartialEq)]
pub struct Artist {
    pub bio: String,
    pub bio_url: String,
    pub image_url: String,
    pub image_credit: Option<String>,
}

#[derive(Deserialize)]
struct Response<T> {
    data: Option<T>,
    #[serde(default)]
    errors: Vec<Refusal>,
}

#[derive(Deserialize)]
struct Refusal {
    message: String,
}

#[derive(Deserialize)]
struct Artists {
    artists: Vec<Lookup>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Lookup {
    /// Absent once metamuse has nothing further to find.
    retry_after_ms: Option<u64>,
    artist: Option<Found>,
}

#[derive(Deserialize)]
struct Found {
    biographies: Vec<Text>,
    images: Vec<Image>,
}

#[derive(Deserialize)]
struct Text {
    text: String,
    source: String,
    url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Image {
    url: String,
    thumbnail_url: Option<String>,
    kind: String,
    source: String,
    credit: Option<String>,
    licence: Option<String>,
}

/// The artist's biography and photograph, waited for up to `patience` while
/// metamuse is still finding them.
///
/// `None` unless it has both: a gap may be a source of its own that failed,
/// which its answer does not say, and only looking elsewhere tells that from an
/// artist nobody has written about.
pub fn artist(
    service: &MetamuseConfig,
    mbid: &str,
    patience: Duration,
) -> Result<Option<Artist>, MetamuseError> {
    let until = Instant::now() + patience;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        let answer: Artists = ask(
            service,
            &json!({ "query": ARTIST, "variables": {
                "mbid": mbid,
                "wait": u64::try_from(left.min(HOLD).as_millis()).unwrap_or(0),
            } }),
        )?;
        let Some(lookup) = answer.artists.into_iter().next() else {
            return Ok(None);
        };
        if let Some(artist) = lookup.artist.and_then(read) {
            return Ok(Some(artist));
        }
        let Some(pause) = lookup.retry_after_ms.map(Duration::from_millis) else {
            return Ok(None);
        };
        let pause = pause.max(Duration::from_secs(1));
        if Instant::now() + pause >= until {
            return Ok(None);
        }
        std::thread::sleep(pause);
    }
}

/// Whether metamuse is at this address and takes this key.
pub fn check(service: &MetamuseConfig) -> Result<(), MetamuseError> {
    #[derive(Deserialize)]
    struct Schema {
        #[serde(rename = "__type")]
        lookup: Option<serde_json::Value>,
    }
    let schema: Schema = ask(
        service,
        &json!({ "query": "{ __type(name: \"ArtistLookup\") { name } }" }),
    )?;
    schema
        .lookup
        .map(|_| ())
        .ok_or_else(|| MetamuseError::Refused("this address is another GraphQL service".into()))
}

fn ask<T: serde::de::DeserializeOwned>(
    service: &MetamuseConfig,
    body: &serde_json::Value,
) -> Result<T, MetamuseError> {
    let address = format!("{}/graphql", service.url.trim().trim_end_matches('/'));
    let mut request = client().post(address).json(body);
    let key = service.key.trim();
    if !key.is_empty() {
        request = request.bearer_auth(key);
    }
    let response = request.send()?;
    if matches!(
        response.status(),
        reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN
    ) {
        return Err(MetamuseError::Key);
    }
    let response: Response<T> = response.error_for_status()?.json()?;
    match response.data {
        Some(data) => Ok(data),
        None => Err(MetamuseError::Refused(
            response
                .errors
                .into_iter()
                .next()
                .map_or_else(|| "it gave no answer".into(), |e| e.message),
        )),
    }
}

fn client() -> reqwest::blocking::Client {
    static CLIENT: std::sync::LazyLock<reqwest::blocking::Client> =
        std::sync::LazyLock::new(|| {
            reqwest::blocking::Client::builder()
                .user_agent(concat!("koan/", env!("CARGO_PKG_VERSION")))
                .connect_timeout(Duration::from_secs(5))
                .timeout(Duration::from_secs(15))
                .build()
                .unwrap_or_else(|_| reqwest::blocking::Client::new())
        });
    CLIENT.clone()
}

/// The opening of the Wikipedia article and the first photograph from Commons,
/// which is the one Wikidata names for the artist: what the pages say they
/// show, each with the credit its licence asks for.
fn read(found: Found) -> Option<Artist> {
    let bio = found
        .biographies
        .into_iter()
        .find(|t| t.source == "Wikipedia" && !t.text.trim().is_empty())?;
    let photo = found
        .images
        .into_iter()
        .find(|i| i.kind == "PHOTO" && i.source == "Wikimedia Commons")?;
    Some(Artist {
        bio: bio.text,
        bio_url: bio.url,
        image_url: photo.thumbnail_url.unwrap_or(photo.url),
        image_credit: match (photo.credit, photo.licence) {
            (Some(author), Some(licence)) => Some(format!("{author} · {licence}")),
            (author, licence) => author.or(licence),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    /// Answers one request for each of `replies`, and hands back what was sent.
    fn serve(replies: Vec<(u16, String)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let served = std::thread::spawn(move || {
            replies
                .into_iter()
                .map(|(status, body)| {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut head = String::new();
                    let mut length = 0;
                    loop {
                        let mut line = String::new();
                        reader.read_line(&mut line).unwrap();
                        if line.trim().is_empty() {
                            break;
                        }
                        let lower = line.to_lowercase();
                        if let Some(n) = lower.strip_prefix("content-length:") {
                            length = n.trim().parse().unwrap();
                        }
                        head.push_str(&lower);
                    }
                    let mut sent = vec![0; length];
                    reader.read_exact(&mut sent).unwrap();
                    write!(
                        stream,
                        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .unwrap();
                    head + &String::from_utf8(sent).unwrap()
                })
                .collect()
        });
        (address, served)
    }

    fn lookup(retry: &str, biographies: &str, images: &str) -> String {
        format!(
            r#"{{"data":{{"artists":[{{"retryAfterMs":{retry},"artist":{{"biographies":[{biographies}],"images":[{images}]}}}}]}}}}"#
        )
    }

    fn image(url: &str, kind: &str, source: &str) -> String {
        format!(
            r#"{{"url":"{url}","thumbnailUrl":"{url}?small","kind":"{kind}","source":"{source}","credit":"Ann","licence":"CC BY 3.0"}}"#
        )
    }

    const BIO: &str =
        r#"{"text":"A band.","source":"Wikipedia","url":"https://en.wikipedia.org/wiki/X"}"#;
    const PENDING: &str = r#"{"data":{"artists":[{"retryAfterMs":10,"artist":null}]}}"#;

    #[test]
    fn an_artist_still_being_looked_up_is_asked_for_again_with_the_key() {
        let images = [
            image("https://i/logo", "LOGO", "Wikimedia Commons"),
            image("https://i/uncredited", "PHOTO", "Deezer"),
            image("https://i/photo", "PHOTO", "Wikimedia Commons"),
        ]
        .join(",");
        let (url, served) = serve(vec![
            (200, PENDING.into()),
            (200, lookup("2000", BIO, &images)),
        ]);
        let service = MetamuseConfig {
            url: format!("{url}/"),
            key: "a-key".into(),
        };
        assert_eq!(
            artist(&service, "some-mbid", Duration::from_secs(20)).unwrap(),
            Some(Artist {
                bio: "A band.".into(),
                bio_url: "https://en.wikipedia.org/wiki/X".into(),
                image_url: "https://i/photo?small".into(),
                image_credit: Some("Ann · CC BY 3.0".into()),
            })
        );
        let sent = served.join().unwrap();
        assert!(sent[1].starts_with("post /graphql "));
        assert!(sent[1].contains("authorization: bearer a-key"));
        assert!(sent[1].contains("some-mbid"));
    }

    #[test]
    fn an_answer_with_a_gap_is_no_answer() {
        let deezer = image("https://i/x", "PHOTO", "Deezer");
        for reply in [
            r#"{"data":{"artists":[{"retryAfterMs":null,"artist":null}]}}"#.into(),
            lookup("null", BIO, ""),
            lookup("null", BIO, &deezer),
            lookup(
                "null",
                "",
                &image("https://i/x", "PHOTO", "Wikimedia Commons"),
            ),
            // Longer than there is to wait.
            lookup("60000", BIO, ""),
        ] {
            let (url, served) = serve(vec![(200, reply)]);
            let service = MetamuseConfig {
                url,
                key: String::new(),
            };
            let found = artist(&service, "x", Duration::from_secs(5)).unwrap();
            assert_eq!(found, None);
            served.join().unwrap();
        }
    }

    #[test]
    fn a_check_tells_a_wrong_key_from_another_service() {
        let (url, _served) = serve(vec![
            (401, "{}".into()),
            (200, r#"{"data":{"__type":null}}"#.into()),
            (200, r#"{"data":{"__type":{"name":"ArtistLookup"}}}"#.into()),
        ]);
        let service = MetamuseConfig {
            url,
            key: "nope".into(),
        };
        assert!(matches!(check(&service), Err(MetamuseError::Key)));
        assert!(matches!(check(&service), Err(MetamuseError::Refused(_))));
        assert!(check(&service).is_ok());
    }
}
