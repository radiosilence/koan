//! The metamuse service this server asks about artists and albums, kept for every device
//! signed in to it: `koanMetamuse`. The key never leaves the server.

use koan_core::album_info::AlbumInfo;
use koan_core::artist_info::ArtistInfo;
use koan_core::config::Config;
use koan_core::db::queries::gathered as store;
use koan_core::remote::metamuse::{self, Who};

use super::*;

/// An app waits on the answer, and asks again where there is none yet.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(6);

fn may_change(caller: &Caller) -> bool {
    caller.role == Role::Admin && caller.may_manage_credentials().is_ok()
}

fn metamuse_node(state: &AppState, caller: &Caller) -> XmlNode {
    let held = &Config::cached().metamuse;
    let mine = may_change(caller);
    let pictures = mine
        .then(|| koan_core::gathered::pictures::total(&state.pool).ok())
        .flatten();
    let number = |n: u64| i64::try_from(n).unwrap_or(i64::MAX);
    XmlNode::new(Tag::KoanMetamuse)
        .attr_bool("connected", held.is_set())
        .attr_bool("mayChange", mine)
        .attr_opt(
            "url",
            Some(held.url.trim()).filter(|u| mine && !u.is_empty()),
        )
        .attr_opt_int("pictures", pictures.map(|(count, _)| number(count)))
        .attr_opt_int("pictureBytes", pictures.map(|(_, bytes)| number(bytes)))
}

/// Whether the server has a metamuse, and to an admin where.
pub(in crate::subsonic) async fn koan_metamuse(
    State(state): State<Arc<AppState>>,
    RawQuery(raw): RawQuery,
) -> Response {
    offload_response(move || {
        let auth = RawParams::parse(raw.as_deref()).auth();
        respond(&state, &auth, |caller, b| {
            Ok(b.child(metamuse_node(&state, caller)))
        })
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
            Ok(b.child(metamuse_node(&state, caller)))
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
            Ok(b.child(metamuse_node(&state, caller)))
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
/// none, and empty where there is no metamuse. An error while it is still
/// looking and has nothing yet.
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
            if !service.is_set() {
                return Ok(b.child(artist_info_node(&ArtistInfo::default(), None, false)));
            }
            let known = metamuse::artist(service, who, PATIENCE, refresh)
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
            Ok(b.child(artist_info_node(&info, known.mbid.as_deref(), false)))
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

/// The most artists and albums in one answer.
const GATHERED_PAGE: usize = 200;

/// What was gathered about the server's artists and albums after `since`, or
/// all of it from the beginning, a page at a time.
pub(in crate::subsonic) async fn koan_gathered_changes(
    State(state): State<Arc<AppState>>,
    RawQuery(raw): RawQuery,
) -> Response {
    offload_response(move || {
        let params = RawParams::parse(raw.as_deref());
        respond_db_caller(&state, &params.auth(), Role::Readonly, |db, _, b| {
            let _snapshot = db
                .conn
                .unchecked_transaction()
                .map_err(|e| SubsonicError::internal(e.to_string()))?;
            let since = params.get("since").and_then(|since| since.parse().ok());
            let page = store::gathered_after(&db.conn, since.as_ref(), GATHERED_PAGE)
                .map_err(|e| SubsonicError::internal(e.to_string()))?;
            let version = page.position.map(|at| at.to_string());
            Ok(b.child(
                XmlNode::new(Tag::KoanGatheredChanges)
                    .attr_opt("version", version.as_deref())
                    .attr_bool("more", page.more)
                    .list(
                        Tag::Entry,
                        page.rows.iter().map(|row| {
                            gathered_onto(XmlNode::new(Tag::Entry), &row.gathered)
                                .attr("id", &row.uid)
                                .attr("kind", row.kind.as_str())
                        }),
                    ),
            ))
        })
    })
    .await
}

/// What is held about one of the server's artists or albums, at once. Where
/// that is not whole, the rest is asked for ahead of others and reaches the
/// caller as any change does.
pub(in crate::subsonic) async fn koan_gathered_of(
    State(state): State<Arc<AppState>>,
    RawQuery(raw): RawQuery,
) -> Response {
    offload_response(move || {
        let params = RawParams::parse(raw.as_deref());
        respond_db_caller(&state, &params.auth(), Role::Readonly, |db, _, b| {
            let uid = params
                .get("id")
                .ok_or_else(|| SubsonicError::missing_param("id"))?;
            let kind = match resolve_entity(db, uid)? {
                (Some(EntityKind::Artist), _) => store::GatheredKind::Artist,
                (Some(EntityKind::Album), _) => store::GatheredKind::Album,
                _ => return Err(SubsonicError::bad_param("id")),
            };
            let held = store::gathered_of(&db.conn, kind, uid)
                .map_err(|e| SubsonicError::internal(e.to_string()))?;
            let held = match held {
                Some(held) if held.complete => held,
                // Nobody to ask: what is held is all there will be.
                held if !koan_core::gathered::fill::asks() => metamuse::Gathered {
                    complete: true,
                    ..held.unwrap_or_default()
                },
                held => {
                    koan_core::gathered::fill::want(kind, uid);
                    held.unwrap_or_default()
                }
            };
            Ok(b.child(gathered_node(&held)))
        })
    })
    .await
}

/// `koanPicture`: one of the pictures listed for an artist, as this server
/// keeps it, fetched and kept first where nobody has looked at it yet. Only one
/// that is listed: an address is never the caller's to give.
pub(in crate::subsonic) async fn koan_picture(
    State(state): State<Arc<AppState>>,
    RawQuery(raw): RawQuery,
) -> Response {
    offload_response(move || {
        let params = RawParams::parse(raw.as_deref());
        let auth = params.auth();
        let json = auth.wants_json();
        let answer = (|| {
            let artist = {
                let db = authed_db(&state, &auth)?;
                require_id(&db, params.get("id"), EntityKind::Artist)?
            };
            let picture: i64 = params
                .get("picture")
                .ok_or_else(|| SubsonicError::missing_param("picture"))?
                .parse()
                .map_err(|_| SubsonicError::bad_param("picture"))?;
            let whole = params.get("whole").is_some_and(|whole| whole == "true");
            let failed =
                |e: koan_core::gathered::GatheredError| SubsonicError::internal(e.to_string());
            let listed =
                koan_core::gathered::held(&state.pool, store::GatheredKind::Artist, artist)
                    .map_err(failed)?;
            if !listed.pictures.iter().any(|p| p.id == picture) {
                return Err(SubsonicError::not_found("Picture"));
            }
            koan_core::gathered::picture(&state.pool, picture, whole)
                .map_err(failed)?
                .and_then(|bytes| {
                    let kind = koan_core::index::folder_art::image_mime(&bytes)?;
                    Some(crate::share::picture(Some(bytes.into()), kind, true))
                })
                .ok_or_else(|| SubsonicError::not_found("Picture"))
        })();
        answer.unwrap_or_else(|e| SubsonicResponse::error(json, &e))
    })
    .await
}

/// `koanPicture`: one of the pictures listed for an artist, as this server
/// keeps it, fetched and kept first where nobody has looked at it yet. Only one
/// that is listed: an address is never the caller's to give.
pub(in crate::subsonic) async fn koan_picture(
    State(state): State<Arc<AppState>>,
    RawQuery(raw): RawQuery,
) -> Response {
    offload_response(move || {
        let params = RawParams::parse(raw.as_deref());
        let auth = params.auth();
        let json = auth.wants_json();
        let answer = (|| {
            let artist = {
                let db = authed_db(&state, &auth)?;
                require_id(&db, params.get("id"), EntityKind::Artist)?
            };
            let picture: i64 = params
                .get("picture")
                .ok_or_else(|| SubsonicError::missing_param("picture"))?
                .parse()
                .map_err(|_| SubsonicError::bad_param("picture"))?;
            let whole = params.get("whole").is_some_and(|whole| whole == "true");
            let failed =
                |e: koan_core::gathered::GatheredError| SubsonicError::internal(e.to_string());
            let listed =
                koan_core::gathered::held(&state.pool, store::GatheredKind::Artist, artist)
                    .map_err(failed)?;
            if !listed.pictures.iter().any(|p| p.id == picture) {
                return Err(SubsonicError::not_found("Picture"));
            }
            koan_core::gathered::picture(&state.pool, picture, whole)
                .map_err(failed)?
                .and_then(|bytes| {
                    let kind = koan_core::index::folder_art::image_mime(&bytes)?;
                    Some(crate::share::picture(Some(bytes.into()), kind, true))
                })
                .ok_or_else(|| SubsonicError::not_found("Picture"))
        })();
        answer.unwrap_or_else(|e| SubsonicResponse::error(json, &e))
    })
    .await
}

fn gathered_node(gathered: &metamuse::Gathered) -> XmlNode {
    gathered_onto(XmlNode::new(Tag::KoanGathered), gathered)
}

fn gathered_onto(node: XmlNode, gathered: &metamuse::Gathered) -> XmlNode {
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
    let text = gathered.text.iter().map(|t| {
        XmlNode::new(Tag::Text)
            .attr("text", &t.text)
            .attr("source", &t.source)
            .attr("url", &t.url)
    });
    let portrait = gathered.portrait.iter().map(|p| {
        XmlNode::new(Tag::Portrait)
            .attr("url", &p.url)
            .attr("credit", &p.credit)
    });
    let node = text.chain(portrait).fold(node, XmlNode::child);
    node.attr_bool("complete", gathered.complete)
        .attr_bool("certain", gathered.certain)
        .list(Tag::Review, reviews)
        .list(Tag::Picture, pictures)
        .list(Tag::Controversy, controversies)
}

#[cfg(test)]
mod tests {
    use koan_core::remote::metamuse::{
        Controversy, Gathered, GatheredPicture, Portrait, Review, Text,
    };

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
        assert!(body.contains("\"koanAsked\":false"), "{body}");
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
            text: Some(Text {
                text: "Low were a band.".into(),
                source: "Discogs".into(),
                url: "https://d".into(),
            }),
            portrait: Some(Portrait {
                url: "https://p".into(),
                credit: "A. Person".into(),
            }),
            certain: true,
            standing: Default::default(),
            mbid: None,
            complete: false,
        };
        let sent = super::gathered_node(&gathered).to_json_value();
        let read: Gathered = serde_json::from_value(sent).unwrap();
        assert_eq!(read, gathered);
    }

    /// A device's copy follows its server's: from the beginning, in pages, and
    /// then what changed alone.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_device_keeps_a_copy_of_what_its_server_gathered() {
        use koan_core::db::connection::Database;
        use koan_core::db::pool::Pool;
        use koan_core::db::queries::gathered::{self as store, GatheredKind};
        use koan_core::remote::client::SubsonicClient;

        let (state, dir) = test_state();
        let server = Database::open(state.pool.path()).unwrap();
        let say = |server: &Database, uid: &str, text: &str, complete: bool| {
            let gathered = Gathered {
                controversies: vec![Controversy {
                    heading: "H".into(),
                    text: text.into(),
                    source: "S".into(),
                    url: "https://s".into(),
                }],
                complete,
                ..Default::default()
            };
            store::store_gathered(&server.conn, GatheredKind::Artist, uid, &gathered, 1).unwrap();
        };
        let many = super::GATHERED_PAGE as i64 + 5;
        for n in 0..many {
            say(&server, &format!("artist-{n}"), "first", false);
        }
        store::store_gathered(
            &server.conn,
            GatheredKind::Album,
            "nothing-known",
            &Gathered::finished(),
            1,
        )
        .unwrap();
        let url = serve(state).await;
        let path = dir.path().join("device.db");
        let device = Database::open(&path).unwrap();
        koan_core::db::schema::create_tables(&device.conn).unwrap();
        tokio::task::spawn_blocking(move || {
            let client = SubsonicClient::new(&url, "testuser", "testpass");
            let pool = Pool::new(path);
            let at = || {
                store::gathered_position(&server.conn)
                    .unwrap()
                    .unwrap()
                    .to_string()
            };
            let follow = |version: &str| {
                koan_core::gathered::follow(&pool, &client, &url, "testuser", version).unwrap()
            };
            let held = |kind, uid: &str| store::gathered_of(&device.conn, kind, uid).unwrap();
            let count = || -> i64 {
                device
                    .conn
                    .query_row("SELECT COUNT(*) FROM gathered", [], |r| r.get(0))
                    .unwrap()
            };

            assert!(follow(&at()));
            assert_eq!(count(), many + 1);
            assert_eq!(
                held(GatheredKind::Album, "nothing-known"),
                Some(Gathered::finished())
            );
            assert!(!follow(&at()), "there already");
            let before = at();

            say(&server, "artist-3", "better", true);
            assert!(follow(&at()));
            let better = held(GatheredKind::Artist, "artist-3").unwrap();
            assert_eq!(better.controversies[0].text, "better");
            assert!(better.complete);
            assert!(!follow(&before), "late news takes nothing back");

            // The server's database is replaced by a backup's.
            server
                .conn
                .execute_batch("UPDATE gathered_eras SET mark = 'restored'")
                .unwrap();
            device.conn.execute("DELETE FROM gathered", []).unwrap();
            follow(&at());
            assert_eq!(count(), many + 1, "read again from the beginning");
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn what_is_held_is_answered_at_once_and_by_the_servers_own_id() {
        let (state, _dir) = test_state();
        seed_data(&state);
        let uid: String = {
            let db = koan_core::db::connection::Database::open(state.pool.path()).unwrap();
            db.conn
                .query_row("SELECT uid FROM albums LIMIT 1", [], |r| r.get(0))
                .unwrap()
        };
        let app = build_test_router(state);
        let ask = |id: String| {
            let app = app.clone();
            async move {
                let path = format!("/rest/koanGatheredOf?{MATE}&id={id}");
                let (_, body) = get_response(app, &path).await;
                let v: serde_json::Value = serde_json::from_str(&body).unwrap();
                v["subsonic-response"].clone()
            }
        };
        let v = ask(uid).await;
        assert_eq!(v["koanGathered"]["complete"], true, "nobody to ask: {v}");
        let v = ask(uuid::Uuid::now_v7().to_string()).await;
        assert_eq!(v["error"]["code"], 70, "{v}");
    }

    /// By its number among those listed, and only to somebody signed in.
    #[tokio::test]
    async fn a_picture_is_served_only_where_it_is_listed() {
        let (state, _dir) = test_state();
        let uid: String = {
            let db = koan_core::db::connection::Database::open(state.pool.path()).unwrap();
            db.conn
                .query_row(
                    "INSERT INTO artists (name, uid) VALUES ('Low', ?1) RETURNING uid",
                    [uuid::Uuid::now_v7().to_string()],
                    |r| r.get(0),
                )
                .unwrap()
        };
        let app = build_test_router(state);
        for (ask, code) in [
            (format!("{MATE}&id={uid}&picture=1"), 70),
            (format!("{MATE}&id={uid}"), 10),
            (format!("f=json&id={uid}&picture=1"), 10),
        ] {
            let (_, body) = get_response(app.clone(), &format!("/rest/koanPicture?{ask}")).await;
            let v: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(
                v["subsonic-response"]["error"]["code"], code,
                "{ask}: {body}"
            );
        }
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
