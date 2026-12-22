//! What changed in the library since a client last synced: `koanChanges`.

use super::*;

/// Tells this build's answers from those of one that publishes something else
/// of the same songs, which no change to the library says: the release, and
/// the code that writes them out, since builds of main share a release.
const PUBLISHING: u64 = {
    let code = include_bytes!("../convert.rs");
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let mut i = 0;
    while i < code.len() {
        hash = (hash ^ code[i] as u64).wrapping_mul(0x0100_0000_01b3);
        i += 1;
    }
    hash
};

fn build() -> String {
    format!("{SERVER_VERSION}-{PUBLISHING:x}")
}

/// A version as clients hold it: this build, then the change it was at.
pub(crate) fn library_version(at: &queries::ChangePoint) -> String {
    format!("{}:{}:{}", build(), at.seq, at.mark)
}

/// The change a version names; `None` for one this build did not give.
fn change_point(version: &str) -> Option<queries::ChangePoint> {
    let at = version.strip_prefix(&build())?.strip_prefix(':')?;
    let (seq, mark) = at.split_once(':')?;
    Some(queries::ChangePoint {
        seq: seq.parse().ok()?,
        mark: mark.to_owned(),
    })
}

/// The library's version now and what changed after `since`: koan's
/// `koanChanges`. Everything is read in one transaction, so the songs
/// counted, the albums sent and the version are of one library.
pub(in crate::subsonic) async fn koan_changes(
    State(state): State<Arc<AppState>>,
    RawQuery(raw): RawQuery,
) -> Response {
    offload_response(move || {
        let params = RawParams::parse(raw.as_deref());
        let auth = params.auth();
        respond_db_caller(&state, &auth, Role::Readonly, |db, caller, b| {
            let failed =
                |e: koan_core::db::connection::DbError| SubsonicError::internal(e.to_string());
            // Read first, so it is never newer than what is answered.
            let last_modified = state.last_modified(db)?;
            let _snapshot = db
                .conn
                .unchecked_transaction()
                .map_err(|e| SubsonicError::internal(e.to_string()))?;
            let now = queries::latest_change(&db.conn).map_err(failed)?;
            let changes = match params.get("since").and_then(change_point) {
                Some(since) => queries::library_changes(&db.conn, &since).map_err(failed)?,
                None => None,
            };
            let node = XmlNode::new(Tag::KoanChanges)
                .attr("version", &library_version(&now))
                .attr_int("lastModified", last_modified)
                .attr_bool("full", changes.is_none())
                .attr_int("songs", queries::published_songs(&db.conn).map_err(failed)?);
            let Some(changes) = changes else {
                return Ok(b.child(node));
            };

            let mut tracks =
                queries::tracks_for_albums(&db.conn, &changes.albums).map_err(failed)?;
            // A song sent alone comes on its album, none of whose others are
            // there: a client places a song by the album it is on.
            for song in queries::tracks_by_ids(&db.conn, &changes.songs).map_err(failed)? {
                if let Some(album) = song.album_id {
                    tracks.entry(album).or_default().push(song);
                }
            }
            let mut named = changes.albums;
            named.extend(tracks.keys());
            named.sort_unstable();
            named.dedup();
            let albums = if named.is_empty() {
                Vec::new()
            } else {
                queries::list_albums(
                    &db.conn,
                    &queries::AlbumQuery {
                        ids: Some(&named),
                        order: queries::AlbumOrder::Id,
                        ..Default::default()
                    },
                )
                .map_err(failed)?
            };
            let songs = song_extras(db, caller, tracks.values().flatten())?;
            let extras = album_extras(db, caller.user_id, &albums, None)?;
            // With the artist of each album sent, who may be new to the
            // client though nothing about them changed.
            let mut artists = changes.artists;
            artists.extend(albums.iter().map(|a| a.artist_id));
            artists.sort_unstable();
            artists.dedup();
            let artists: Vec<(i64, String)> = artists
                .into_iter()
                .filter_map(|id| queries::get_artist(&db.conn, id).transpose())
                .map(|a| a.map(|a| (a.id, a.name)))
                .collect::<Result<_, _>>()
                .map_err(failed)?;
            let artist_extras = artist_extras(db, caller.user_id, artists.iter().map(|a| a.0))?;

            Ok(b.child(
                node.list(
                    Tag::Album,
                    albums.iter().map(|album| {
                        album_to_xml_node(album, &extras).list(
                            Tag::Song,
                            tracks
                                .remove(&album.id)
                                .unwrap_or_default()
                                .iter()
                                .map(|t| track_to_xml_node(t, &songs)),
                        )
                    }),
                )
                .list(
                    Tag::Artist,
                    artists
                        .iter()
                        .map(|(id, name)| artist_id3_node(*id, name, &artist_extras)),
                )
                .list(
                    Tag::Removed,
                    changes
                        .removed
                        .iter()
                        .map(|uid| XmlNode::new(Tag::Removed).attr("id", uid)),
                ),
            ))
        })
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::super::super::testing::*;
    use super::*;
    use koan_core::helpers::{Walk, sync_remote};
    use koan_core::remote::client::SubsonicClient;

    async fn changes(state: &Arc<AppState>, since: &str) -> serde_json::Value {
        let auth = auth_query("f=json");
        let v = json_of(
            build_test_router(state.clone()),
            &format!("/rest/koanChanges?{auth}&since={since}"),
        )
        .await;
        v["koanChanges"].clone()
    }

    #[tokio::test]
    async fn a_version_is_told_what_changed_since_and_no_other_is() {
        let (state, _dir) = test_state();
        seed_shelves(&state);
        let now = changes(&state, "").await;
        assert_eq!(now["full"], true);
        assert_eq!(now["songs"], 3);
        assert!(now.get("album").is_none());
        let version = now["version"].as_str().unwrap();

        let same = changes(&state, version).await;
        assert_eq!(same["full"], false);
        assert_eq!(same["version"], version);
        for list in ["album", "artist", "removed"] {
            assert_eq!(same[list], serde_json::json!([]), "{list}");
        }

        seed_data(&state);
        let added = changes(&state, version).await;
        let albums = added["album"].as_array().unwrap();
        assert!(
            albums
                .iter()
                .any(|a| a["name"] == "Test Album" && a["song"][0]["title"] == "Test Song")
        );
        assert_eq!(added["songs"], 4);

        let (_, change) = version.split_once(':').unwrap();
        for unknown in [
            format!("0.0.1:{change}"),
            format!("{SERVER_VERSION}:{change}"),
            format!("{version}0"),
            "x".into(),
        ] {
            let told = changes(&state, &unknown).await;
            assert_eq!(told["full"], true, "{unknown}");
        }
    }

    /// What is published of the library, as a client holds it.
    fn library(db: &Database) -> Vec<String> {
        let rows = |sql: &str| -> Vec<String> {
            db.conn
                .prepare(sql)
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        let mut all = rows(
            "SELECT 'track ' || concat_ws('|', t.remote_id, t.uid, t.title, a.name, al.title, al.uid,
                    aa.name, t.disc, t.track_number, t.genre, t.codec, t.duration_ms)
               FROM tracks t LEFT JOIN artists a ON a.id = t.artist_id
               LEFT JOIN albums al ON al.id = t.album_id
               LEFT JOIN artists aa ON aa.id = al.artist_id ORDER BY 1",
        );
        all.extend(rows(
            "SELECT 'album ' || concat_ws('|', uid, title, date, label, mbid, sort_name)
               FROM albums ORDER BY 1",
        ));
        all.extend(rows(
            "SELECT 'artist ' || concat_ws('|', uid, name, mbid, sort_name) FROM artists ORDER BY 1",
        ));
        all
    }

    /// After each kind of change a client that synced only what changed holds
    /// what one that walked the library does.
    #[tokio::test(flavor = "multi_thread")]
    async fn syncing_what_changed_comes_to_what_a_walk_does() {
        let (state, dir) = test_state();
        seed_shelves(&state);
        seed_data(&state);
        let url = serve(state.clone()).await;
        let server_db = Database::open(state.pool.path()).unwrap();
        let client_path = dir.path().join("client.db");
        let fresh_dir = dir.path().to_owned();
        // Folders that are there, so a file missing from one is a file gone.
        let folder = |name: &str| {
            let folder = dir.path().join(name);
            std::fs::create_dir(&folder).unwrap();
            folder
        };
        let (two, solo) = (folder("two"), folder("solo"));

        tokio::task::spawn_blocking(move || {
            let open = |path: &std::path::Path| {
                let db = Database::open(path).unwrap();
                koan_core::db::schema::create_tables(&db.conn).unwrap();
                db
            };
            let client = SubsonicClient::new(&url, "testuser", "testpass");
            let sync = |db: &Database, walk| {
                sync_remote(db, &client, walk, &url, "testuser", &|_| {}).unwrap()
            };
            let ours = open(&client_path);
            let two_path = two.join("n2.flac").to_str().unwrap().to_owned();
            let solo_path = solo.join("s.flac").to_str().unwrap().to_owned();
            sync(&ours, Walk::Always);
            let cursor = || koan_core::remote::sync::library_cursor(&ours, &url);
            assert!(cursor().is_some(), "a walk leaves a version");

            let sql = |sql: &str| {
                server_db.conn.execute_batch(sql).unwrap();
            };
            let add = |path: &str, title: &str, album: &str, artist: &str, n: i32| {
                let mut meta = track_meta(path, title, album, n);
                meta.artist = artist.into();
                meta.album_artist = Some(artist.into());
                queries::upsert_track(&server_db.conn, &meta).unwrap();
            };
            // With how many songs each sends.
            let steps: [(&str, usize, &dyn Fn()); 10] = [
                ("an album by a new artist", 2, &|| {
                    add("/music/n1.flac", "One", "New", "New Artist", 1);
                    add(&two_path, "Two", "New", "New Artist", 2);
                }),
                ("a song retitled", 1, &|| {
                    add("/music/n1.flac", "One Again", "New", "New Artist", 1)
                }),
                ("a song moved to another album", 3, &|| {
                    add(&two_path, "Two", "Alpha", "Test Artist", 2)
                }),
                ("an album left empty by a move", 2, &|| {
                    add("/music/n1.flac", "One Again", "Beta", "Test Artist", 2)
                }),
                ("an artist's metadata", 0, &|| {
                    sql("UPDATE artists SET sort_name = 'artist, test', mbid = 'm1' WHERE name = 'Test Artist'")
                }),
                ("an album's metadata", 2, &|| {
                    sql("UPDATE albums SET label = 'Hyperdub', mbid = 'm2' WHERE title = 'Alpha'")
                }),
                ("a song renumbered", 1, &|| {
                    sql("UPDATE tracks SET track_number = 9 WHERE title = 'One Again'")
                }),
                ("a song removed", 1, &|| {
                    queries::remove_stale_tracks(&server_db.conn, &two, true).unwrap();
                }),
                ("an album of one song", 1, &|| {
                    add(&solo_path, "Only", "Solo", "Solo Artist", 1)
                }),
                ("an album and its artist gone with it", 0, &|| {
                    queries::remove_stale_tracks(&server_db.conn, &solo, true).unwrap();
                }),
            ];
            for (i, (what, songs, change)) in steps.into_iter().enumerate() {
                let before = cursor();
                change();
                let applied = koan_core::remote::sync::sync_changes(
                    &ours,
                    &client,
                    &url,
                    "testuser",
                    &|_| {},
                    &std::sync::atomic::AtomicBool::new(false),
                )
                .unwrap();
                let applied = applied.unwrap_or_else(|| panic!("{what}: not without a walk"));
                assert_eq!(applied.tracks_synced, songs, "{what}: songs sent");
                assert_ne!(cursor(), before, "{what}: moved on");
                let fresh = open(&fresh_dir.join(format!("fresh{i}.db")));
                sync(&fresh, Walk::Always);
                assert_eq!(library(&ours), library(&fresh), "{what}");
            }

            // Told where the library is, a device there already does nothing,
            // and one behind catches up.
            let follow = |version: &str| {
                koan_core::helpers::follow_library(&ours, &client, version, &url, "testuser")
                    .unwrap()
            };
            let now = || library_version(&queries::latest_change(&server_db.conn).unwrap());
            assert!(!follow(&now()), "there already");
            let missed = now();
            for change in [
                "UPDATE artists SET sort_name = 'test' WHERE name = 'Test Artist'",
                "UPDATE tracks SET title = 'Two Again' WHERE title = 'One Again'",
                "UPDATE albums SET label = 'Planet Mu', sort_name = 'a' WHERE title = 'Alpha'",
            ] {
                sql(change);
                assert!(follow(&now()), "{change}");
                assert_eq!(cursor(), Some(now()), "{change}");
            }
            follow(&missed);
            assert_eq!(cursor(), Some(now()), "late news takes nothing back");
            let fresh = open(&fresh_dir.join("followed.db"));
            sync(&fresh, Walk::Always);
            assert_eq!(library(&ours), library(&fresh), "followed");
        })
        .await
        .unwrap();
    }
}
