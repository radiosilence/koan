//! metamuse, a metadata service that has already gathered what is written about
//! an artist: <https://github.com/radiosilence/metamuse>.
//!
//! Asked by MusicBrainz id where there is one, and otherwise by name with the
//! titles of the artist's records, by which it tells apart artists of one name.
//!
//! A koan server offering `koanMetamuse` holds the address and key for every
//! device signed in to it, and asks on their behalf, so neither leaves it.
//! `[metamuse]` on a device is for one with no such server.

use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::json;
use thiserror::Error;

use crate::config::{Config, ConfigError, MetamuseConfig};
use crate::remote::client::{SubsonicClient, SubsonicError};

/// The longest metamuse is asked to hold a request while its sources answer.
const HOLD: Duration = Duration::from_secs(8);

/// Records named with an artist: as many as metamuse reads.
pub const MAX_ALBUMS: usize = 3;

const ARTIST: &str = "query($who: [ArtistRef!]!, $wait: Int!) {
  artists(refs: $who, waitMs: $wait) {
    retryAfterMs
    artist {
      mbid
      biographies { text source url }
      images { url thumbnailUrl kind source credit licence }
    }
  }
}";

#[derive(Debug, Error)]
pub enum MetamuseError {
    #[error("{0}")]
    Http(reqwest::Error),
    #[error("it needs a key, or the key is wrong")]
    Key,
    #[error("it refused the question: {0}")]
    Refused(String),
}

/// Without the address, which a server's accounts may not all see.
impl From<reqwest::Error> for MetamuseError {
    fn from(e: reqwest::Error) -> Self {
        Self::Http(e.without_url())
    }
}

/// Who is asked about.
#[derive(Debug, Clone, Copy)]
pub enum Who<'a> {
    Id(&'a str),
    Named {
        name: &'a str,
        /// Titles of records by them, the most telling first.
        albums: &'a [String],
    },
}

/// What metamuse made of the question.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Answer {
    /// Who it took the artist to be, known before anything about them is.
    pub mbid: Option<String>,
    /// `None` unless it has both a biography and a photograph: a gap may be a
    /// source of its own that failed, which its answer does not say, and only
    /// looking elsewhere tells that from an artist nobody has written about.
    pub artist: Option<Artist>,
}

#[derive(Debug, Clone, PartialEq)]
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
    mbid: String,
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
pub fn artist(
    service: &MetamuseConfig,
    who: Who,
    patience: Duration,
) -> Result<Answer, MetamuseError> {
    let who = match who {
        Who::Id(mbid) => json!({ "mbid": mbid }),
        Who::Named { name, albums } => {
            json!({ "name": name, "albums": &albums[..albums.len().min(MAX_ALBUMS)] })
        }
    };
    let mut known = Answer::default();
    let until = Instant::now() + patience;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        let answer = ask::<Artists>(
            service,
            &json!({ "query": ARTIST, "variables": {
                "who": [who],
                "wait": u64::try_from(left.min(HOLD).as_millis()).unwrap_or(0),
            } }),
        );
        let answer = match answer {
            Ok(answer) => answer,
            // Who it is was the harder half, and does not change.
            Err(e) if known.mbid.is_some() => {
                log::info!("metamuse, asked again: {e}");
                return Ok(known);
            }
            Err(e) => return Err(e),
        };
        let Some(lookup) = answer.artists.into_iter().next() else {
            return Ok(known);
        };
        if let Some(found) = lookup.artist {
            known.mbid = Some(found.mbid.clone());
            known.artist = read(found);
        }
        let Some(pause) = lookup.retry_after_ms.map(Duration::from_millis) else {
            return Ok(known);
        };
        if known.artist.is_some() {
            return Ok(known);
        }
        let pause = pause.max(Duration::from_secs(1));
        if Instant::now() + pause >= until {
            return Ok(known);
        }
        std::thread::sleep(pause);
    }
}

/// Where metamuse is set up, for this device to show.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Setting {
    /// Empty when there is none, or when it is not this account's to see.
    pub url: String,
    pub connected: bool,
    /// Held by the signed-in server, for every device.
    pub on_server: bool,
    /// Whether it can be changed from here: on a server, by an admin.
    pub may_change: bool,
}

#[derive(Debug, Error)]
pub enum SetError {
    #[error("Could not use metamuse at {url}: {why}.")]
    Unusable { url: String, why: MetamuseError },
    #[error(
        "metamuse's address or key is set in the machine's environment, and can only be changed there."
    )]
    Environment,
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Server(#[from] SubsonicError),
}

/// The signed-in server, where it keeps metamuse for its devices. It is then
/// the only one asked, whatever this device's own configuration says, so what
/// is shown and changed is what is used.
pub fn keeper() -> Option<std::sync::Arc<SubsonicClient>> {
    let cfg = Config::cached();
    if !cfg.remote.enabled {
        return None;
    }
    let client = crate::helpers::subsonic_client(&cfg)?;
    crate::remote::profile::probed(client.auth())
        .is_some_and(|p| p.offers(crate::remote::profile::METAMUSE))
        .then_some(client)
}

pub fn setting() -> Result<Setting, SetError> {
    if let Some(server) = keeper() {
        let held = server.koan_metamuse()?;
        return Ok(Setting {
            url: held.url.unwrap_or_default(),
            connected: held.connected,
            on_server: true,
            may_change: held.may_change,
        });
    }
    let held = &Config::cached().metamuse;
    Ok(Setting {
        url: held.url.trim().to_owned(),
        connected: held.is_set(),
        on_server: false,
        may_change: true,
    })
}

/// Keeps `url` and `key`, on the server where it keeps them and otherwise on
/// this machine. An empty `url` forgets both.
pub fn set(url: &str, key: &str) -> Result<(), SetError> {
    let Some(server) = keeper() else {
        return set_here(url, key);
    };
    if url.trim().is_empty() {
        server.koan_metamuse_disconnect()?;
    } else {
        server.koan_metamuse_connect(url, key)?;
    }
    Ok(())
}

/// Keeps `url` and `key` on this machine, once metamuse has answered there.
pub fn set_here(url: &str, key: &str) -> Result<(), SetError> {
    if std::env::var_os("KOAN_METAMUSE__URL").is_some() {
        return Err(SetError::Environment);
    }
    let held = std::env::var("KOAN_METAMUSE__KEY").ok();
    let mut wanted = wanted(url, key, held.as_deref())?;
    if wanted.is_set() {
        check(&wanted).map_err(|why| SetError::Unusable {
            url: wanted.url.clone(),
            why,
        })?;
    }
    if held.is_some() {
        wanted.key.clear();
    }
    Config::persist(|cfg| cfg.metamuse = wanted)?;
    Ok(())
}

/// What lookups would use, given `url` and `key`. `held` is a key from the
/// environment, which is used over any saved one.
fn wanted(url: &str, key: &str, held: Option<&str>) -> Result<MetamuseConfig, SetError> {
    let (url, key) = (url.trim().trim_end_matches('/'), key.trim());
    if url.is_empty() {
        return Ok(MetamuseConfig::default());
    }
    let key = match held.map(str::trim) {
        Some(held) if !key.is_empty() && key != held => return Err(SetError::Environment),
        Some(held) => held,
        None => key,
    };
    let scheme = if url.contains("://") { "" } else { "https://" };
    Ok(MetamuseConfig {
        url: format!("{scheme}{url}"),
        key: key.to_owned(),
    })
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
            r#"{{"data":{{"artists":[{{"retryAfterMs":{retry},"artist":{{"mbid":"an-id","biographies":[{biographies}],"images":[{images}]}}}}]}}}}"#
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
            artist(&service, Who::Id("some-mbid"), Duration::from_secs(20)).unwrap(),
            Answer {
                mbid: Some("an-id".into()),
                artist: Some(Artist {
                    bio: "A band.".into(),
                    bio_url: "https://en.wikipedia.org/wiki/X".into(),
                    image_url: "https://i/photo?small".into(),
                    image_credit: Some("Ann · CC BY 3.0".into()),
                }),
            }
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
            let answer = artist(&service, Who::Id("x"), Duration::from_secs(5)).unwrap();
            assert_eq!(answer.artist, None);
            served.join().unwrap();
        }
    }

    #[test]
    fn a_name_goes_with_records_and_comes_back_as_an_id() {
        let (url, served) = serve(vec![(200, lookup("null", "", ""))]);
        let service = MetamuseConfig {
            url,
            key: String::new(),
        };
        let albums = ["Trust", "Hey What", "Ones and Sixes", "C'mon"].map(String::from);
        let who = Who::Named {
            name: "Low",
            albums: &albums,
        };
        let answer = artist(&service, who, Duration::from_secs(5)).unwrap();
        assert_eq!(answer.mbid.as_deref(), Some("an-id"));
        let sent = &served.join().unwrap()[0];
        assert!(sent.contains(r#""name":"Low""#), "{sent}");
        assert!(
            sent.contains("Ones and Sixes") && !sent.contains("C'mon"),
            "{sent}"
        );
    }

    #[test]
    fn who_an_artist_is_outlasts_a_failure_to_say_more() {
        let (url, _served) = serve(vec![(200, lookup("10", "", "")), (502, "{}".into())]);
        let service = MetamuseConfig {
            url,
            key: String::new(),
        };
        let answer = artist(&service, Who::Id("x"), Duration::from_secs(20)).unwrap();
        assert_eq!(answer.mbid.as_deref(), Some("an-id"));
        assert_eq!(answer.artist, None);
    }

    #[test]
    fn a_failure_does_not_say_where_metamuse_is() {
        let (url, _served) = serve(vec![(500, "{}".into())]);
        let address = url.trim_start_matches("http://").to_owned();
        for url in [url, "http://127.0.0.1:1".into()] {
            let service = MetamuseConfig {
                url,
                key: String::new(),
            };
            let said = check(&service).unwrap_err().to_string();
            assert!(
                !said.contains(&address) && !said.contains("127.0.0.1"),
                "{said}"
            );
        }
    }

    #[test]
    fn a_key_from_the_environment_is_the_one_tried() {
        let key = |typed, held| wanted("host/", typed, held).map(|w| (w.url, w.key));
        let with = |key: &str| ("https://host".to_owned(), key.to_owned());
        assert_eq!(key("typed", None).unwrap(), with("typed"));
        assert_eq!(key("", Some("held")).unwrap(), with("held"));
        assert_eq!(key("held", Some("held")).unwrap(), with("held"));
        assert!(matches!(
            key("typed", Some("held")),
            Err(SetError::Environment)
        ));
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
