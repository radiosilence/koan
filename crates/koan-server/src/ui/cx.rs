//! What a page, a part of one or an action is asked with, and how it reads
//! the library.

use askamastar::instead;
use axum::Extension;
use axum::extract::{FromRequestParts, State};
use axum::http::StatusCode;
use axum::response::{ErrorResponse, Result};
use koan_core::db::connection::DbError;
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
