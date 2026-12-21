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

/// How long metamuse holds a request while its own sources answer.
const HOLD_MS: u32 = 8_000;
/// How long an artist it has never met is waited for in all.
const PATIENCE: Duration = Duration::from_secs(25);

const ARTIST: &str = "query($mbid: ID!, $wait: Int!) {
  artists(refs: [{ mbid: $mbid }], waitMs: $wait) {
    status
    artist {
      biographies { text source url }
      images { url thumbnailUrl kind credit licence }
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
    #[error("it is still looking")]
    Looking,
}

#[derive(Debug, Default, PartialEq)]
pub struct Artist {
    pub bio: Option<String>,
    pub bio_url: Option<String>,
    pub image_url: Option<String>,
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
struct Lookup {
    status: Status,
    artist: Option<Found>,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum Status {
    Pending,
    Partial,
    #[serde(other)]
    Settled,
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
    credit: Option<String>,
    licence: Option<String>,
}

/// What metamuse holds about the artist: empty when it knows of nothing.
/// `Looking` when it had neither a biography nor all its answers in time.
pub fn artist(service: &MetamuseConfig, mbid: &str) -> Result<Artist, MetamuseError> {
    let started = Instant::now();
    loop {
        let answer: Artists = ask(
            service,
            &json!({ "query": ARTIST, "variables": { "mbid": mbid, "wait": HOLD_MS } }),
        )?;
        let Some(lookup) = answer.artists.into_iter().next() else {
            return Ok(Artist::default());
        };
        let settled = lookup.status == Status::Settled;
        let artist = lookup.artist.map(read).unwrap_or_default();
        if settled || (artist.bio.is_some() && artist.image_url.is_some()) {
            return Ok(artist);
        }
        if started.elapsed() > PATIENCE {
            return Err(MetamuseError::Looking);
        }
        std::thread::sleep(Duration::from_secs(1));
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

/// The Wikipedia opening, which the pages credit as such, and the first
/// photograph: metamuse lists the one Wikidata names for the artist first.
fn read(found: Found) -> Artist {
    let bio = found
        .biographies
        .into_iter()
        .find(|t| t.source == "Wikipedia" && !t.text.trim().is_empty());
    let photo = found.images.into_iter().find(|i| i.kind == "PHOTO");
    let (bio, bio_url) = bio.map(|t| (t.text, t.url)).unzip();
    let (image_url, image_credit) = photo
        .map(|i| {
            let credit = match (i.credit, i.licence) {
                (Some(author), Some(licence)) => Some(format!("{author} · {licence}")),
                (author, licence) => author.or(licence),
            };
            (i.thumbnail_url.unwrap_or(i.url), credit)
        })
        .unzip();
    Artist {
        bio,
        bio_url: bio_url.filter(|u| !u.is_empty()),
        image_url,
        image_credit: image_credit.flatten(),
    }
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

    fn lookup(status: &str, biographies: &str, images: &str) -> String {
        format!(
            r#"{{"data":{{"artists":[{{"status":"{status}","artist":{{"biographies":[{biographies}],"images":[{images}]}}}}]}}}}"#
        )
    }

    const BIO: &str =
        r#"{"text":"A band.","source":"Wikipedia","url":"https://en.wikipedia.org/wiki/X"}"#;
    const PHOTO: &str = r#"{"url":"https://i/x.jpg","thumbnailUrl":"https://i/960px-x.jpg","kind":"PHOTO","credit":"Ann","licence":"CC BY 3.0"}"#;
    const LOGO: &str = r#"{"url":"https://i/logo.svg","thumbnailUrl":null,"kind":"LOGO","credit":null,"licence":null}"#;

    #[test]
    fn an_artist_still_being_looked_up_is_asked_for_again_with_the_key() {
        let (url, served) = serve(vec![
            (
                200,
                r#"{"data":{"artists":[{"status":"PENDING","artist":null}]}}"#.into(),
            ),
            (200, lookup("PARTIAL", BIO, &format!("{LOGO},{PHOTO}"))),
        ]);
        let service = MetamuseConfig {
            url: format!("{url}/"),
            key: "a-key".into(),
        };
        assert_eq!(
            artist(&service, "some-mbid").unwrap(),
            Artist {
                bio: Some("A band.".into()),
                bio_url: Some("https://en.wikipedia.org/wiki/X".into()),
                image_url: Some("https://i/960px-x.jpg".into()),
                image_credit: Some("Ann · CC BY 3.0".into()),
            }
        );
        let sent = served.join().unwrap();
        assert!(sent[1].starts_with("post /graphql "));
        assert!(sent[1].contains("authorization: bearer a-key"));
        assert!(sent[1].contains("some-mbid"));
    }

    #[test]
    fn one_it_knows_nothing_of_is_empty_rather_than_a_failure() {
        let (url, _served) = serve(vec![(
            200,
            r#"{"data":{"artists":[{"status":"NOT_FOUND","artist":null}]}}"#.into(),
        )]);
        let service = MetamuseConfig {
            url,
            key: String::new(),
        };
        assert_eq!(artist(&service, "x").unwrap(), Artist::default());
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
