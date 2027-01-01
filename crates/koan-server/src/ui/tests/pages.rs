use crate::ui::fixture::*;

#[tokio::test]
async fn what_an_open_page_is_sent_is_compressed_as_scripts_are() {
    let f = setup(true);
    let album = format!("/album/{}", f.album_id);
    let page = authed(&f.state, &album).body(Body::empty()).unwrap();
    let page = send(&f.app, page).await;
    let script = get("/ui/assets/ui.js").body(Body::empty()).unwrap();
    for mut request in [script, following(&album, &page)] {
        let accepted = "gzip, deflate, br, zstd".parse().unwrap();
        request
            .headers_mut()
            .insert(header::ACCEPT_ENCODING, accepted);
        let r = f.app.clone().oneshot(request).await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(r.headers()[header::CONTENT_ENCODING], "gzip");
    }
}

#[tokio::test]
async fn streams_serve_ranges_to_a_signed_in_user() {
    let f = setup(true);
    let uri = format!("/ui/stream/{}", f.track_id);
    let r = send(
        &f.app,
        authed(&f.state, &uri)
            .header(header::RANGE, "bytes=2-4")
            .header(header::ACCEPT_ENCODING, "gzip")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(
        (r.status, r.body.as_str()),
        (StatusCode::PARTIAL_CONTENT, "234")
    );
    assert!(!r.headers.contains_key(header::CONTENT_ENCODING));
    let r = send(&f.app, get(&uri).body(Body::empty()).unwrap()).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    let r = send(
        &f.app,
        authed(&f.state, "/ui/stream/999")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn every_class_on_every_page_has_a_rule() {
    let f = setup(true);
    let db = Database::open(f.state.pool.path()).unwrap();
    let boss = queries::auth::create_user(&db.conn, "boss", "sesame", Role::Admin).unwrap();
    let artist = queries::tracks_by_ids(&db.conn, &[f.track_id]).unwrap()[0]
        .artist_id
        .unwrap();
    let access = auth::mint_access_token(&f.state.keys, boss, "boss", Role::Admin, 900).unwrap();
    let page = |uri: &str| {
        get(uri)
            .header(header::COOKIE, format!("koan_access={access}"))
            .body(Body::empty())
            .unwrap()
    };
    let post = |uri: &str, body: &str| {
        Request::post(uri)
            .header(header::HOST, HOST)
            .header(header::COOKIE, format!("koan_access={access}"))
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header("datastar-request", "true")
            .body(Body::from(body.to_owned()))
            .unwrap()
    };
    let mut rendered = Vec::new();
    for uri in [
        "/albums".to_owned(),
        "/albums?lossless=1&codec=MP3".to_owned(),
        format!("/album/{}", f.album_id),
        "/artists".to_owned(),
        format!("/artist/{artist}"),
        "/playlists".to_owned(),
        "/search?q=Wet".to_owned(),
        "/search?q=nothing-here".to_owned(),
        "/queue".to_owned(),
        "/library".to_owned(),
        "/favourites".to_owned(),
        "/history".to_owned(),
        "/recent".to_owned(),
        "/tracks".to_owned(),
        "/tracks?fav=1&recent=1&sort=played".to_owned(),
        "/albums?recent=1".to_owned(),
        "/account".to_owned(),
        "/scrobbling".to_owned(),
        "/users".to_owned(),
        "/assistants".to_owned(),
        format!("/track/{}/properties", f.track_id),
    ] {
        let r = send(&f.app, page(&uri)).await;
        assert_eq!(r.status, StatusCode::OK, "{uri}");
        rendered.push((uri, r.body));
    }
    for (uri, body) in [
        ("/account/keys", "name=phone"),
        ("/account/app-passwords", "name=Arpeggi"),
        ("/users/1/password/form", ""),
    ] {
        let r = send(&f.app, post(uri, body)).await;
        assert_eq!(r.status, StatusCode::OK, "{uri}");
        rendered.push((uri.to_owned(), r.body));
    }
    let r = send(&f.app, get("/login").body(Body::empty()).unwrap()).await;
    rendered.push(("/login".into(), r.body));
    for (uri, html) in rendered {
        let missing = crate::share::unstyled_classes(
            &html,
            crate::ui::routes::ui::assets::UI_CSS,
            &["page", "browse", "toolbar", "search", "group"],
        );
        assert!(
            missing.is_empty(),
            "{uri}: no rule in ui.css for {missing:?}"
        );
    }
}

#[tokio::test]
async fn pages_are_escaped_and_without_inline_script() {
    let f = setup(true);
    let uri = format!("/album/{}", f.album_id);
    let full = send(&f.app, authed(&f.state, &uri).body(Body::empty()).unwrap()).await;
    assert_eq!(full.status, StatusCode::OK);
    assert!(full.body.starts_with("<!doctype html>"));
    assert!(
        full.body.contains("rel=\"icon\""),
        "pages carry the favicon"
    );
    assert!(full.body.contains("aria-label=\"Library\">"));
    assert!(full.body.contains("Wet &#60;Moss&#62; &#38; Stone"));
    assert!(full.body.contains("Hymn &#60;to&#62; Moisture"));
    assert!(!full.body.contains("<Moss>") && !full.body.contains("<to>"));
    // kit: raw, the assertion that no page carries a style attribute names one.
    assert!(!full.body.contains("<script>") && !full.body.contains(" style="));
    let csp = full.headers[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap();
    assert!(
        csp.contains("script-src 'self' 'unsafe-eval' 'sha256-") && !csp.contains("unsafe-inline")
    );
    assert!(crate::share::import_map_allowed(&full.body, csp), "{csp}");
    for script in [
        "koan/player\":\"/ui/assets/player.js?v=",
        "zod/mini\":\"/ui/assets/zod.js?v=",
    ] {
        assert!(full.body.contains(script), "{}", full.body);
    }
    // The stylesheet's URL changes with its contents, so an upgrade never pairs
    // new markup with a cached stylesheet.
    let assets = crate::ui::routes::ui::assets::Assets::under("");
    assert!(full.body.contains(&format!("href=\"{}\"", assets.css)));
    let served = send(&f.app, get(&assets.css).body(Body::empty()).unwrap()).await;
    assert_eq!(served.status, StatusCode::OK);
    assert!(
        served.headers[header::CACHE_CONTROL]
            .to_str()
            .unwrap()
            .contains("immutable")
    );

    for page in [
        "/",
        "/albums",
        "/artists",
        "/search?q=moss",
        "/queue",
        "/artist/1",
    ] {
        let r = send(&f.app, authed(&f.state, page).body(Body::empty()).unwrap()).await;
        assert_eq!(r.status, StatusCode::OK, "{page}");
    }
    let r = send(
        &f.app,
        authed(&f.state, "/search?q=moss")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert!(r.body.contains("Wet &#60;Moss&#62; &#38; Stone"));
}

#[tokio::test]
async fn a_form_is_answered_without_scripts_and_only_from_this_site() {
    let f = setup(true);
    let forget = |origin: &str| {
        Request::post("/history/forget")
            .header(header::HOST, HOST)
            .header(header::ORIGIN, origin)
            .header(header::REFERER, format!("{ORIGIN}/history?page=1"))
            .header(
                header::COOKIE,
                format!("koan_access={}", access_token(&f.state)),
            )
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from("play=1"))
            .unwrap()
    };
    let r = send(&f.app, forget(ORIGIN)).await;
    assert_eq!(
        (r.status, r.location()),
        (StatusCode::SEE_OTHER, "/history?page=1")
    );
    let r = send(&f.app, forget("https://elsewhere.test")).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn pages_link_versioned_covers_and_a_missing_cover_is_remembered_and_drawn() {
    let f = setup(true);
    let page = send(
        &f.app,
        authed(&f.state, "/albums").body(Body::empty()).unwrap(),
    )
    .await;
    let src = format!("src=\"/ui/cover/{}?size=600&#38;v=", f.album_id);
    let src_raw = format!("src=\"/ui/cover/{}?size=600&v=", f.album_id);
    assert!(
        page.body.contains(&src) || page.body.contains(&src_raw),
        "{}",
        page.body
    );
    assert!(
        page.body
            .contains("width=\"600\" height=\"600\" loading=\"lazy\" decoding=\"async\"")
    );

    let uri = format!("/ui/cover/{}?size=300&v=1", f.album_id);
    for _ in 0..2 {
        let r = send(&f.app, authed(&f.state, &uri).body(Body::empty()).unwrap()).await;
        assert_eq!(r.status, StatusCode::OK, "the fake file has no art");
        assert_eq!(r.headers[header::CONTENT_TYPE], "image/svg+xml");
        assert!(r.body.contains("<path"), "the apps' placeholder, drawn");
        assert!(
            !r.headers[header::CACHE_CONTROL]
                .to_str()
                .unwrap()
                .contains("immutable"),
            "art added later must replace it"
        );
    }
    let r = send(
        &f.app,
        authed(&f.state, "/ui/cover/999999?size=300")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "no such album");
    let kept: Vec<_> = std::fs::read_dir(f.dir.path().join("covers"))
        .unwrap()
        .map(|e| e.unwrap())
        .collect();
    assert_eq!(kept.len(), 1, "one remembered miss");
    assert_eq!(kept[0].metadata().unwrap().len(), 0);
    assert!(kept[0].file_name().to_string_lossy().ends_with("-300.jpg"));
}

#[tokio::test]
async fn with_auth_off_everything_is_open() {
    let f = setup(false);
    let r = send(&f.app, get("/albums").body(Body::empty()).unwrap()).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(!r.body.contains("Sign out"));
    assert!(
        r.body.contains(concat!(
            "aria-label=\"kōan ",
            env!("CARGO_PKG_VERSION"),
            "\""
        )),
        "the version shows without an account too"
    );
    let r = send(
        &f.app,
        get("/login?next=%2Fqueue").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(r.location(), "/queue");
}

/// Through a proxy that leaves the server's path on a request, and through one that takes it off.
#[tokio::test]
async fn under_a_path_every_address_on_a_page_has_it() {
    let f = setup_at(true, Some("https://koan.test/koan/"));
    let (album, track) = (f.album_id, f.track_id);
    let (artist, list, boss) = {
        let db = Database::open(f.state.pool.path()).unwrap();
        let of = queries::tracks_by_ids(&db.conn, &[track]).unwrap()[0].artist_id;
        let boss = queries::auth::create_user(&db.conn, "boss", "sesame", Role::Admin).unwrap();
        queries::add_favourite(&db.conn, boss, track).unwrap();
        queries::record_play(&db.conn, boss, track, None).unwrap();
        let list = queries::create_playlist(&db.conn, boss, "Evening", None).unwrap();
        (of.unwrap(), list, boss)
    };
    let boss = auth::mint_access_token(&f.state.keys, boss, "boss", Role::Admin, 900);
    let boss = format!("koan_access={}", boss.unwrap());
    let pages = [
        "/".to_owned(),
        "/albums".into(),
        "/artists".into(),
        "/tracks".into(),
        "/playlists".into(),
        "/favourites".into(),
        "/recent".into(),
        "/search?q=moss".into(),
        "/history".into(),
        "/queue".into(),
        "/library".into(),
        "/account".into(),
        "/scrobbling".into(),
        "/assistants".into(),
        "/users".into(),
        format!("/album/{album}"),
        format!("/album/{}", album + 100),
        format!("/artist/{artist}"),
        format!("/playlist/{list}"),
        format!("/track/{track}/properties"),
    ];
    // A track's properties say where its file is, which is no address.
    let files = f.dir.path().to_str().unwrap();
    for page in pages {
        for at in [format!("/koan{page}"), page.clone()] {
            let req = get(&at).header(header::COOKIE, &boss).body(Body::empty());
            let r = send(&f.app, req.unwrap()).await;
            assert!(
                r.body.contains("href=\"/koan/albums\""),
                "{at}: {}",
                r.status
            );
            // Whatever attribute it is in: the player's script reads several of its own.
            for value in r.body.replace(files, "file:").split("=\"/").skip(1) {
                let value = value.split('"').next().unwrap();
                assert!(
                    value == "koan" || value.starts_with("koan/"),
                    "{at}: /{value}"
                );
            }
        }
    }
    let r = send(&f.app, get("/login").body(Body::empty()).unwrap()).await;
    assert!(r.body.contains("action=\"/koan/login\""), "{}", r.body);
    let r = send(&setup(true).app, get("/login").body(Body::empty()).unwrap()).await;
    assert!(r.body.contains("action=\"/login\""));
}

#[tokio::test]
async fn the_icon_is_where_favicon_fetchers_look() {
    let f = setup(true);
    for uri in ["/favicon.ico", "/apple-touch-icon.png"] {
        let r = send(&f.app, get(uri).body(Body::empty()).unwrap()).await;
        assert_eq!(r.status, StatusCode::OK, "{uri}");
        assert_eq!(r.headers[header::CONTENT_TYPE], "image/png");
    }
}

/// Without a scope, iOS puts Safari's bars around every page but the one the Home Screen icon was made from.
#[tokio::test]
async fn a_home_screen_icon_opens_the_whole_interface() {
    let f = setup(true);
    let assets = crate::ui::routes::ui::assets::Assets::under("");
    let link = format!("rel=\"manifest\" href=\"{}\"", assets.manifest);
    for req in [authed(&f.state, "/library"), get("/login")] {
        let r = send(&f.app, req.body(Body::empty()).unwrap()).await;
        assert!(r.body.contains(&link), "{}", r.body);
    }
    let r = send(&f.app, get(&assets.manifest).body(Body::empty()).unwrap()).await;
    assert_eq!(r.headers[header::CONTENT_TYPE], "application/manifest+json");
    let manifest: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(manifest["display"], "standalone");
    // Two folders up from `/ui/assets/`, on a server at a path as well.
    assert_eq!(manifest["scope"], "../../");
    assert_eq!(manifest["start_url"], "../../");
}
