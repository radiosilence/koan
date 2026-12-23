//! What a page, a part of one or an action is asked with, and how it reads
//! the library.

use std::borrow::Cow;

use askamastar::instead;
use axum::Extension;
use axum::extract::{FromRequestParts, State};
use axum::http::StatusCode;
use axum::response::{ErrorResponse, IntoResponse, Response, Result};
use koan_core::db::connection::{Database, DbError};
use rusqlite::Connection;

use super::frame::{Frame, Refusal, Refused, Section};
use super::{UiState, is_admin};
use crate::auth::AuthUser;
use crate::share::blocking;

/// The server, and who is asking: the account the gate let in.
#[derive(Clone, FromRequestParts)]
#[from_request(state(UiState))]
pub(super) struct Cx {
    #[from_request(via(State))]
    pub(super) ui: UiState,
    #[from_request(via(Extension))]
    pub(super) user: AuthUser,
}

impl Cx {
    /// What `read` finds, off the threads that answer requests; where it
    /// fails, the page of `section` saying so.
    pub(super) async fn read<T: Send + 'static>(
        &self,
        section: Section,
        read: impl FnOnce(&Connection, &Self) -> Result<T, DbError> + Send + 'static,
    ) -> Result<T> {
        let cx = self.clone();
        let found = blocking(move || {
            let db = cx.ui.pool.get();
            db.and_then(|db| read(&db.conn, &cx))
                .inspect_err(|e| log::error!("web UI: {section:?} could not be read: {e}"))
                .ok()
        });
        let found = found.await;
        found.ok_or_else(|| self.refuse(section, Refusal::Unavailable))
    }

    /// What `act` does to the library, off the threads that answer requests.
    pub(super) async fn act<T: Send + 'static>(
        &self,
        act: impl FnOnce(&Database, &Self) -> Result<T, Failed> + Send + 'static,
    ) -> Result<T, Failed> {
        let cx = self.clone();
        let done = blocking(move || {
            let db = cx.ui.pool.get().map_err(Failed::from);
            Some(db.and_then(|db| act(&db, &cx)))
        });
        done.await.unwrap_or_else(|| Err(Failed::unavailable()))
    }

    /// Refuses all but an admin. A part is read again without the page around
    /// it, so one that only an admin may see asks this itself.
    pub(super) fn admin(&self) -> Result<(), StatusCode> {
        is_admin(&self.user)
            .then_some(())
            .ok_or(StatusCode::FORBIDDEN)
    }

    /// The page of `section` with nothing of its own to show.
    pub(super) fn refuse(&self, section: Section, why: Refusal) -> ErrorResponse {
        let (status, title, detail) = why.said();
        let frame = Frame::of(self, section, title);
        instead(status, Refused::new(frame, title, detail)).into()
    }
}

/// Why an action did not do what it was asked: a status, and the words that
/// the page shows.
pub(super) struct Failed(pub(super) StatusCode, pub(super) Cow<'static, str>);

impl Failed {
    /// What was asked cannot be done as it was asked.
    pub(super) fn refused(words: impl Into<Cow<'static, str>>) -> Self {
        Self(StatusCode::UNPROCESSABLE_ENTITY, words.into())
    }

    pub(super) fn forbidden(words: &'static str) -> Self {
        Self(StatusCode::FORBIDDEN, words.into())
    }

    /// Something that nobody who asked can do anything about, which only the
    /// log says.
    pub(super) fn broken(why: &dyn std::fmt::Display) -> Self {
        log::error!("web UI: an action failed: {why}");
        let words = "That did not work.";
        Self(StatusCode::INTERNAL_SERVER_ERROR, words.into())
    }

    fn unavailable() -> Self {
        let words = "The library is unavailable.";
        Self(StatusCode::SERVICE_UNAVAILABLE, words.into())
    }
}

impl From<DbError> for Failed {
    fn from(e: DbError) -> Self {
        log::error!("web UI: an action failed: {e}");
        Self::unavailable()
    }
}

impl From<rusqlite::Error> for Failed {
    fn from(e: rusqlite::Error) -> Self {
        DbError::from(e).into()
    }
}

impl IntoResponse for Failed {
    fn into_response(self) -> Response {
        (self.0, self.1).into_response()
    }
}
