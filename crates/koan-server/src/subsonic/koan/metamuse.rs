//! The metamuse service this server asks about artists and albums, kept for every device
//! signed in to it: `koanMetamuse`. The key never leaves the server.

use koan_core::album_info::AlbumInfo;
use koan_core::artist_info::ArtistInfo;
use koan_core::config::Config;
use koan_core::remote::metamuse::{self, Who};

use super::*;

/// An app waits on the answer, and looks the artist up itself without one.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(6);

fn may_change(caller: &Caller) -> bool {
    caller.role == Role::Admin && caller.may_manage_credentials().is_ok()
}

fn metamuse_node(caller: &Caller) -> XmlNode {
    let held = &Config::cached().metamuse;
    let mine = may_change(caller);
    XmlNode::new(Tag::KoanMetamuse)
        .attr_bool("connected", held.is_set())
        .attr_bool("mayChange", mine)
        .attr_bool("only", held.only)
        .attr_opt(
            "url",
            Some(held.url.trim()).filter(|u| mine && !u.is_empty()),
        )
}

/// Whether the server has a metamuse, and to an admin where.
pub(in crate::subsonic) async fn koan_metamuse(
    State(state): State<Arc<AppState>>,
    RawQuery(raw): RawQuery,
) -> Response {
    offload_response(move || {
        let auth = RawParams::parse(raw.as_deref()).auth();
        respond(
            &state,
            &auth,
            |caller, b| Ok(b.child(metamuse_node(caller))),
        )
    })
    .await
}

/// Keeps `url` and `key` once metamuse has answered there. Admins only: the
/// server is made to ask an address of the caller's choosing. Both are read
/// from a form POST's body only, never the query string, which proxies log.
pub(in crate::subsonic) async fn koan_metamuse_connect(
    State(state): State<Arc<AppState>>,
    form: Option<axum::Extension<FormBody>>,
    RawQuery(raw): RawQuery,
) -> Response {
    offload_response(move || {
        let auth = RawParams::parse(raw.as_deref()).auth();
        respond(&state, &auth, |caller, b| {
            let form = RawParams::parse(form.as_ref().map(|f| &*f.0.0));
            let url = form
                .get("url")
                .filter(|url| !url.trim().is_empty())
                .ok_or_else(|| SubsonicError::missing_param("url"))?;
            set(&state, caller, url, form.get("key").unwrap_or_default())?;
            Ok(b.child(metamuse_node(caller)))
        })
    })
    .await
}

pub(in crate::subsonic) async fn koan_metamuse_disconnect(
    State(state): State<Arc<AppState>>,
    RawQuery(raw): RawQuery,
) -> Response {
    offload_response(move || {
        let auth = RawParams::parse(raw.as_deref()).auth();
        respond(&state, &auth, |caller, b| {
            set(&state, caller, "", "")?;
            Ok(b.child(metamuse_node(caller)))
        })
    })
    .await
}

/// Whether the server and its devices ask nothing but metamuse. Admins only.
pub(in crate::subsonic) async fn koan_metamuse_only(
    State(state): State<Arc<AppState>>,
    RawQuery(raw): RawQuery,
) -> Response {
    offload_response(move || {
        let params = RawParams::parse(raw.as_deref());
        respond(&state, &params.auth(), |caller, b| {
            if !may_change(caller) {
                return Err(SubsonicError::not_authorized());
            }
            let on = match params.get("on") {
                Some("true") => true,
                Some("false") => false,
                _ => return Err(SubsonicError::missing_param("on")),
            };
            metamuse::set_only_here(on).map_err(|e| SubsonicError::generic(e.to_string()))?;
            if !on {
                ask_again(&state);
            }
            Ok(b.child(metamuse_node(caller)))
        })
    })
    .await
}

/// There is somewhere new to look for what was not found.
fn ask_again(state: &AppState) {
    if let Err(e) = koan_core::artist_info::ask_misses_again(&state.pool) {
        log::warn!("asking again for the artists not found: {e}");
    }
}

fn set(state: &AppState, caller: &Caller, url: &str, key: &str) -> Result<(), SubsonicError> {
    if !may_change(caller) {
        return Err(SubsonicError::not_authorized());
    }
    // Written for the person who typed the address.
    metamuse::set_here(url, key).map_err(|e| SubsonicError::generic(e.to_string()))?;
    if !url.is_empty() {
        ask_again(state);
    }
    Ok(())
}

fn named_albums(params: &RawParams) -> Vec<String> {
    params
        .all("album")
        .take(metamuse::MAX_ALBUMS)
        .map(str::to_owned)
        .collect()
}

fn who<'a>(params: &'a RawParams, albums: &'a [String]) -> Result<Who<'a>, SubsonicError> {
    match (params.get("mbid"), params.get("name")) {
        (Some(mbid), _) => Ok(Who::Id(mbid)),
        (None, Some(name)) => Ok(Who::Named { name, albums }),
        (None, None) => Err(SubsonicError::missing_param("mbid")),
    }
}

fn which(params: &RawParams) -> Result<metamuse::Album, SubsonicError> {
    let held = |name: &str| params.get(name).filter(|v| !v.trim().is_empty());
    let album = metamuse::Album {
        release_group: held("releaseGroup").map(str::to_owned),
        release: held("mbid").map(str::to_owned),
        artist: held("artist").unwrap_or_default().to_owned(),
        title: held("title").unwrap_or_default().to_owned(),
    };
    if album.release_group.is_none() && album.release.is_none() {
        for name in ["artist", "title"] {
            held(name).ok_or_else(|| SubsonicError::missing_param(name))?;
        }
    }
    Ok(album)
}

/// What metamuse says of any artist, by `mbid` or by `name` with `album`s of
/// theirs, for music that is on the caller's device and not here. Answers as
/// `getArtistInfo2`, with the photograph's own address since the server keeps
/// none, and empty where there is no metamuse. Where others may be asked, empty
/// too unless it has both. Where metamuse is alone, what it has, or an error
/// while it is still looking.
pub(in crate::subsonic) async fn koan_metamuse_artist(
    State(state): State<Arc<AppState>>,
    RawQuery(raw): RawQuery,
) -> Response {
    offload_response(move || {
        let params = RawParams::parse(raw.as_deref());
        respond(&state, &params.auth(), |_, b| {
            let albums = named_albums(&params);
            let who = who(&params, &albums)?;
            let service = &Config::cached().metamuse;
            let refresh = params.get("refresh") == Some("true");
            if service.is_only() {
                let known = metamuse::known(service, who, PATIENCE, refresh)
                    .map_err(|e| SubsonicError::generic(format!("metamuse: {e}")))?;
                if known.unfinished && known.bio.is_none() && known.image_url.is_none() {
                    return Err(SubsonicError::still_looking());
                }
                let info = ArtistInfo {
                    bio: known.bio,
                    bio_url: known.bio_url,
                    image_url: known.image_url,
                    image_credit: known.image_credit,
                    fetched_at: 0,
                };
                return Ok(b.child(artist_info_node(&info, known.mbid.as_deref(), false)));
            }
            let answer = if service.is_set() {
                metamuse::artist(service, who, PATIENCE, refresh)
                    .map_err(|e| SubsonicError::generic(format!("metamuse: {e}")))?
            } else {
                metamuse::Answer::default()
            };
            let info = answer
                .artist
                .map_or_else(ArtistInfo::default, |a| ArtistInfo {
                    bio: Some(a.bio),
                    bio_url: Some(a.bio_url).filter(|url| !url.is_empty()),
                    image_url: Some(a.image_url),
                    image_credit: a.image_credit,
                    fetched_at: 0,
                });
            Ok(b.child(artist_info_node(&info, answer.mbid.as_deref(), false)))
        })
    })
    .await
}

/// What metamuse says of any album, by `releaseGroup`, `mbid` (a release's) or
/// `artist` and `title`, for music that is on the caller's device and not here.
/// Answers as `getAlbumInfo2`. An error where there is no metamuse or it is
/// still looking, so that neither is remembered as nothing written.
pub(in crate::subsonic) async fn koan_metamuse_album(
    State(state): State<Arc<AppState>>,
    RawQuery(raw): RawQuery,
) -> Response {
    offload_response(move || {
        let params = RawParams::parse(raw.as_deref());
        respond(&state, &params.auth(), |_, b| {
            let album = which(&params)?;
            let service = &Config::cached().metamuse;
            if !service.is_set() {
                return Err(SubsonicError::not_found("metamuse"));
            }
            let refresh = params.get("refresh") == Some("true");
            let written = metamuse::album(service, album, PATIENCE, refresh)
                .map_err(|e| SubsonicError::generic(format!("metamuse: {e}")))?;
            let info =
                AlbumInfo::from_metamuse(written, 0).ok_or_else(SubsonicError::still_looking)?;
            Ok(b.child(album_info_node(info, None)))
        })
    })
    .await
}

/// Reviews, pictures and controversies metamuse has gathered about any artist,
/// or with `of=album` any album, named as for `koanMetamuseArtist` and
/// `koanMetamuseAlbum`. Empty and `complete` where there is no metamuse.
pub(in crate::subsonic) async fn koan_gathered(
    State(state): State<Arc<AppState>>,
    RawQuery(raw): RawQuery,
) -> Response {
    offload_response(move || {
        let params = RawParams::parse(raw.as_deref());
        respond(&state, &params.auth(), |_, b| {
            let (albums, album);
            let about = if params.get("of") == Some("album") {
                album = which(&params)?;
                metamuse::About::Album(&album)
            } else {
                albums = named_albums(&params);
                metamuse::About::Artist(who(&params, &albums)?)
            };
            let service = &Config::cached().metamuse;
            let gathered = if service.is_set() {
                metamuse::gathered(service, &about, PATIENCE)
                    .map_err(|e| SubsonicError::generic(format!("metamuse: {e}")))?
            } else {
                metamuse::Gathered::finished()
            };
            Ok(b.child(gathered_node(&gathered)))
        })
    })
    .await
}

fn gathered_node(gathered: &metamuse::Gathered) -> XmlNode {
    let reviews = gathered.reviews.iter().map(|r| {
        XmlNode::new(Tag::Review)
            .attr("publication", &r.publication)
            .attr("url", &r.url)
            .attr_opt("rating", r.rating.as_deref())
            .attr_opt("author", r.author.as_deref())
            .attr_opt("publishedAt", r.published_at.as_deref())
            .attr_opt("excerpt", r.excerpt.as_deref())
    });
    let pictures = gathered.pictures.iter().map(|p| {
        let node = XmlNode::new(Tag::Picture)
            .attr("url", &p.url)
            .attr_opt("thumbnailUrl", p.thumbnail_url.as_deref());
        let size = [("width", p.width), ("height", p.height)];
        size.into_iter()
            .filter_map(|(side, pixels)| Some((side, pixels?)))
            .fold(node, |node, (side, pixels)| node.attr_int(side, pixels))
            .attr("source", &p.source)
            .attr_opt("credit", p.credit.as_deref())
            .attr_opt("licence", p.licence.as_deref())
    });
    let controversies = gathered.controversies.iter().map(|c| {
        XmlNode::new(Tag::Controversy)
            .attr("heading", &c.heading)
            .attr("text", &c.text)
            .attr("source", &c.source)
            .attr("url", &c.url)
    });
    XmlNode::new(Tag::KoanGathered)
        .attr_bool("complete", gathered.complete)
        .list(Tag::Review, reviews)
        .list(Tag::Picture, pictures)
        .list(Tag::Controversy, controversies)
}

#[cfg(test)]
mod tests {
    use koan_core::remote::metamuse::{Controversy, Gathered, GatheredPicture, Review};

    use crate::subsonic::testing::*;

    #[tokio::test]
    async fn only_an_admin_changes_metamuse_and_only_they_see_where_it_is() {
        let (state, _dir) = test_state();
        let app = build_test_router(state);
        let (_, body) = get_response(app.clone(), &format!("/rest/koanMetamuse?{MATE}")).await;
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        let held = &v["subsonic-response"]["koanMetamuse"];
        assert_eq!(held["connected"], false, "{body}");
        assert_eq!(held["mayChange"], false, "{body}");
        assert_eq!(held["only"], true, "{body}");
        for (path, form) in [
            ("koanMetamuseConnect", "url=http%3A%2F%2F127.0.0.1%3A1"),
            ("koanMetamuseDisconnect", ""),
            ("koanMetamuseOnly", "on=false"),
        ] {
            let body = post_form(app.clone(), &format!("/rest/{path}?{MATE}"), form).await;
            assert!(body.contains("\"code\":50"), "{path}: {body}");
        }
    }

    #[tokio::test]
    async fn without_metamuse_an_artist_is_answered_with_nothing() {
        let (state, _dir) = test_state();
        let app = build_test_router(state);
        let ask = format!("/rest/koanMetamuseArtist?{MATE}&name=Low&album=Trust");
        let (_, body) = get_response(app.clone(), &ask).await;
        assert!(body.contains("\"status\":\"ok\""), "{body}");
        assert!(!body.contains("biography"), "{body}");
        let (_, body) = get_response(app, &format!("/rest/koanMetamuseArtist?{MATE}")).await;
        assert!(body.contains("\"status\":\"failed\""), "{body}");
    }

    /// An app reads from its server what the server read from metamuse.
    #[test]
    fn what_was_gathered_survives_being_passed_on() {
        let gathered = Gathered {
            reviews: vec![Review {
                publication: "Q".into(),
                url: "https://q".into(),
                rating: Some("5/5".into()),
                author: None,
                published_at: Some("1997-07".into()),
                excerpt: Some("Good.".into()),
            }],
            pictures: vec![GatheredPicture {
                url: "https://i".into(),
                thumbnail_url: Some("https://i/small".into()),
                width: Some(1200),
                height: None,
                source: "Deezer".into(),
                credit: None,
                licence: None,
            }],
            controversies: vec![Controversy {
                heading: "H".into(),
                text: "One.\nTwo.".into(),
                source: "Wikipedia".into(),
                url: "https://w".into(),
            }],
            complete: false,
        };
        let sent = super::gathered_node(&gathered).to_json_value();
        let read: Gathered = serde_json::from_value(sent).unwrap();
        assert_eq!(read, gathered);
    }

    #[tokio::test]
    async fn without_metamuse_nothing_was_gathered() {
        let (state, _dir) = test_state();
        let app = build_test_router(state);
        for ask in ["name=Low", "of=album&artist=Low&title=Trust"] {
            let path = format!("/rest/koanGathered?{MATE}&{ask}");
            let (_, body) = get_response(app.clone(), &path).await;
            let v: serde_json::Value = serde_json::from_str(&body).unwrap();
            let gathered = &v["subsonic-response"]["koanGathered"];
            assert_eq!(gathered["complete"], true, "{ask}: {body}");
            assert_eq!(gathered["review"], serde_json::json!([]), "{ask}: {body}");
        }
        let path = format!("/rest/koanGathered?{MATE}&of=album&artist=Low");
        let (_, body) = get_response(app, &path).await;
        assert!(body.contains("\"status\":\"failed\""), "{body}");
    }

    #[tokio::test]
    async fn without_metamuse_an_album_is_not_said_to_have_nothing_written() {
        let (state, _dir) = test_state();
        let app = build_test_router(state);
        for ask in ["artist=Low&title=Trust", "artist=Low"] {
            let path = format!("/rest/koanMetamuseAlbum?{MATE}&{ask}");
            let (_, body) = get_response(app.clone(), &path).await;
            assert!(body.contains("\"status\":\"failed\""), "{ask}: {body}");
        }
    }
}
