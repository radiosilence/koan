//! Hearts: favouriting a track, record or artist from the web UI.
//!
//! A heart is the same favourite the apps make: the toggle goes through the
//! Subsonic API's `star`, so the account's row changes, a track the local
//! account favourites is starred upstream, and the account's apps are told to
//! sync. Every copy of a heart on the page carries `data-fav`, and the answer
//! replaces them all, so a track listed twice lights up twice.

use std::collections::HashSet;
use std::hash::{BuildHasher as _, BuildHasherDefault, DefaultHasher};

use askamastar::{post, view};
use axum::http::StatusCode;
use axum::response::Response;
use koan_core::db::queries;
use koan_kit_web as kit;

use crate::auth::AuthUser;
use crate::subsonic::EntityKind;
use crate::ui::cx::{Cx, Failed};
use crate::ui::{Logged, may_edit};

/// What the signed-in account has favourited of one kind, for drawing hearts.
pub(in crate::ui) struct Hearts {
    kind: Kind,
    on: HashSet<i64>,
}

impl Hearts {
    /// `None` for an account that may not favourite, which is drawn none.
    pub(in crate::ui) fn read(
        conn: &rusqlite::Connection,
        user: &AuthUser,
        kind: Kind,
    ) -> Option<Self> {
        if !may_edit(user) {
            return None;
        }
        let on = match kind {
            Kind::Song => queries::load_favourites(conn, user.user_id),
            Kind::Album => queries::favourite_album_id_set(conn, user.user_id),
            Kind::Artist => queries::favourite_artist_id_set(conn, user.user_id),
        };
        Some(Self {
            kind,
            on: on.logged()?,
        })
    }

    /// Another number once anything is favourited or no longer is.
    pub(in crate::ui) fn version(&self) -> u64 {
        let one = |id: &i64| BuildHasherDefault::<DefaultHasher>::default().hash_one(id);
        // In no order, as they are.
        self.on.iter().map(one).fold(0, u64::wrapping_add)
    }

    pub(in crate::ui) fn of(&self, id: i64) -> Heart {
        Heart {
            kind: self.kind,
            id,
            on: self.on.contains(&id),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(in crate::ui) enum Kind {
    Song,
    Album,
    Artist,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::Song => "song",
            Kind::Album => "album",
            Kind::Artist => "artist",
        }
    }

    fn entity(self) -> EntityKind {
        match self {
            Kind::Song => EntityKind::Song,
            Kind::Album => EntityKind::Album,
            Kind::Artist => EntityKind::Artist,
        }
    }

    fn noun(self) -> &'static str {
        match self {
            Kind::Song => "track",
            Kind::Album => "record",
            Kind::Artist => "artist",
        }
    }
}

/// A heart for one thing, filled while it is a favourite.
#[derive(Clone, Copy)]
pub(in crate::ui) struct Heart {
    kind: Kind,
    id: i64,
    pub(in crate::ui) on: bool,
}

impl Heart {
    /// Pressing it asks for the opposite, which [`PRESSED`] sees to: a list may
    /// have thousands, and a button that posts by itself is five expressions
    /// and a signal for the browser to set up.
    pub(in crate::ui) fn button(self) -> kit::Button<'static> {
        let verb = if self.on { "Unfavourite" } else { "Favourite" };
        kit::Button::quiet(format!("{verb} this {}", self.kind.noun()))
            .icon_only(crate::icon::HEART)
            .toggles(crate::icon::HEART_FILLED, self.on)
            .class("text-muted aria-pressed:text-brand")
            .data("fav", key(self.kind, self.id))
            .data(
                "post",
                Favourite::at(self.kind, self.id, !self.on).to_string(),
            )
    }
}

/// Posts for the heart that was pressed, once, and has it busy until it is
/// answered: for `data-on:click__document`. An iPhone highlights the nearest
/// element that hears a click, which has to be the row that was tapped and not
/// all of the page.
pub(in crate::ui) const PRESSED: &str = "(heart => heart && !heart.disabled \
    && (heart.disabled = true, heart.classList.add('busy'), \
    @post(heart.dataset.post, {retryMaxCount: 0, requestCancellation: 'disabled'}).catch(() => {}) \
    .then(() => (heart.disabled = false, heart.classList.remove('busy')))))\
    (evt.target.closest('[data-fav]'))";

/// What every copy of one thing's heart carries, for the answer to find them
/// all.
fn key(kind: Kind, id: i64) -> String {
    format!("{}-{id}", kind.as_str())
}

/// A favourite's heart beside a track row's ⋯ on a narrow screen, where the
/// row's own heart is in its menu: a mark, not a button. The stylesheet shows
/// it while the row's hidden heart is pressed, so it follows a toggle made
/// from the menu.
#[view("parts/mark.html")]
pub(in crate::ui) struct Mark;

/// Makes one thing a favourite, or with `on` false no longer one.
#[post("/favourite/{kind}/{id}/{on}")]
pub(in crate::ui) struct Favourite {
    kind: Kind,
    id: i64,
    on: bool,
}

/// Redraws every heart for it on the page.
pub(in crate::ui) async fn toggle(
    cx: Cx,
    Favourite { kind, id, on }: Favourite,
) -> Result<Response, Failed> {
    if !may_edit(&cx.user) {
        return Err(Failed::forbidden("This account cannot favourite."));
    }
    let favourited = cx.act(move |db, cx| {
        let AuthUser {
            user_id, username, ..
        } = &cx.user;
        crate::subsonic::favourite(db, *user_id, username, kind.entity(), id, on)
            .map_err(|words| Failed(StatusCode::INTERNAL_SERVER_ERROR, words.into()))
    });
    favourited.await?;
    let heart = Heart { kind, id, on }.button().html().patch();
    let every = format!("[data-fav=\"{}\"]", key(kind, id));
    Ok(askama_datastar::events([heart.selector(every).into()]))
}

#[cfg(test)]
mod tests {
    use crate::ui::fixture::*;

    #[tokio::test]
    async fn hearts_favourite_for_the_caller_and_redraw_every_copy() {
        let f = setup(true);
        let (bob, viewer) = {
            let db = Database::open(&f.dir.path().join("koan.db")).unwrap();
            let bob = queries::auth::create_user(&db.conn, "bob", "hunter3", Role::User).unwrap();
            let viewer =
                queries::auth::create_user(&db.conn, "viewer", "hunter4", Role::Readonly).unwrap();
            (bob, viewer)
        };
        let as_user = |id: i64, name: &str, role: Role| {
            format!(
                "koan_access={}",
                auth::mint_access_token(&f.state.private_pem, id, name, role, 900).unwrap()
            )
        };
        let toggle = |cookie: String, uri: String| {
            Request::post(uri)
                .header(header::HOST, HOST)
                .header(header::COOKIE, cookie)
                .header("datastar-request", "true")
                .body(Body::empty())
                .unwrap()
        };
        let song = format!("data-fav=\"song-{}\"", f.track_id);
        let album_page = format!("/album/{}", f.album_id);

        let r = send(
            &f.app,
            authed(&f.state, &album_page).body(Body::empty()).unwrap(),
        )
        .await;
        assert!(pressed(&r.body, &song) == Some(false));

        let r = send(
            &f.app,
            toggle(
                as_user(1, "alice", Role::User),
                format!("/favourite/song/{}/true", f.track_id),
            ),
        )
        .await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(r.body.contains("datastar-patch-elements"));
        assert!(pressed(&r.body, &song) == Some(true));
        let r = send(
            &f.app,
            toggle(
                as_user(1, "alice", Role::User),
                format!("/favourite/album/{}/true", f.album_id),
            ),
        )
        .await;
        assert!(pressed(&r.body, &format!("data-fav=\"album-{}\"", f.album_id)) == Some(true));

        let db = Database::open(&f.dir.path().join("koan.db")).unwrap();
        assert!(
            queries::load_favourites(&db.conn, 1)
                .unwrap()
                .contains(&f.track_id)
        );
        assert!(
            queries::favourite_album_id_set(&db.conn, 1)
                .unwrap()
                .contains(&f.album_id)
        );
        assert!(
            queries::load_favourites(&db.conn, bob).unwrap().is_empty(),
            "alice's only"
        );

        let r = send(
            &f.app,
            authed(&f.state, &album_page).body(Body::empty()).unwrap(),
        )
        .await;
        assert!(pressed(&r.body, &song) == Some(true), "drawn on reload");
        let r = send(
            &f.app,
            get(&album_page)
                .header(header::COOKIE, as_user(bob, "bob", Role::User))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert!(pressed(&r.body, &song) == Some(false), "bob's are his own");

        // A read-only account is drawn no hearts, and its toggles change nothing.
        let r = send(
            &f.app,
            get(&album_page)
                .header(header::COOKIE, as_user(viewer, "viewer", Role::Readonly))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert!(!r.body.contains("data-fav="));
        send(
            &f.app,
            toggle(
                as_user(viewer, "viewer", Role::Readonly),
                format!("/favourite/song/{}/true", f.track_id),
            ),
        )
        .await;
        assert!(
            queries::load_favourites(&db.conn, viewer)
                .unwrap()
                .is_empty()
        );

        let r = send(
            &f.app,
            toggle(
                as_user(1, "alice", Role::User),
                format!("/favourite/song/{}/false", f.track_id),
            ),
        )
        .await;
        assert!(pressed(&r.body, &song) == Some(false));
        assert!(queries::load_favourites(&db.conn, 1).unwrap().is_empty());
    }
}
