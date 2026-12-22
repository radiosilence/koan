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

fn set(state: &AppState, caller: &Caller, url: &str, key: &str) -> Result<(), SubsonicError> {
    if !may_change(caller) {
        return Err(SubsonicError::not_authorized());
    }
    // Written for the person who typed the address.
    metamuse::set_here(url, key).map_err(|e| SubsonicError::generic(e.to_string()))?;
    if !url.is_empty()
        && let Err(e) = koan_core::artist_info::ask_misses_again(&state.pool)
    {
        log::warn!("asking metamuse for the artists not found: {e}");
    }
    Ok(())
}

/// What metamuse says of any artist, by `mbid` or by `name` with `album`s of
/// theirs, for music that is on the caller's device and not here. Answers as
/// `getArtistInfo2`, with the photograph's own address since the server keeps
/// none, and empty where there is no metamuse or it has not both.
pub(in crate::subsonic) async fn koan_metamuse_artist(
    State(state): State<Arc<AppState>>,
    RawQuery(raw): RawQuery,
) -> Response {
    offload_response(move || {
        let params = RawParams::parse(raw.as_deref());
        respond(&state, &params.auth(), |_, b| {
            let albums: Vec<String> = params
                .all("album")
                .take(metamuse::MAX_ALBUMS)
                .map(str::to_owned)
                .collect();
            let who = match (params.get("mbid"), params.get("name")) {
                (Some(mbid), _) => Who::Id(mbid),
                (None, Some(name)) => Who::Named {
                    name,
                    albums: &albums,
                },
                (None, None) => return Err(SubsonicError::missing_param("mbid")),
            };
            let service = &Config::cached().metamuse;
            let refresh = params.get("refresh") == Some("true");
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
            let service = &Config::cached().metamuse;
            if !service.is_set() {
                return Err(SubsonicError::not_found("metamuse"));
            }
            let refresh = params.get("refresh") == Some("true");
            let written = metamuse::album(service, album, PATIENCE, refresh)
                .map_err(|e| SubsonicError::generic(format!("metamuse: {e}")))?;
            let info = AlbumInfo::from_metamuse(written, 0)
                .ok_or_else(|| SubsonicError::generic("metamuse is still looking"))?;
            Ok(b.child(album_info_node(info, None)))
        })
    })
    .await
}

#[cfg(test)]
mod tests {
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
        for (path, form) in [
            ("koanMetamuseConnect", "url=http%3A%2F%2F127.0.0.1%3A1"),
            ("koanMetamuseDisconnect", ""),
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
