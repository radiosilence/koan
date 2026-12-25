//! The admin's routes, and what may only be done by one.

use axum::Router;
use axum::extract::Request;
use axum::http::StatusCode;
use axum::middleware::{Next, from_fn};
use axum::response::{IntoResponse, Response};
use koan_core::auth::Role;

use crate::auth::AuthUser;
use crate::ui::UiState;

pub fn layer(router: Router<UiState>) -> Router<UiState> {
    router.layer(from_fn(admin_only))
}

/// Refused to every other account, with nothing drawn.
async fn admin_only(req: Request, next: Next) -> Response {
    match req.extensions().get::<AuthUser>() {
        Some(user) if user.role == Role::Admin => next.run(req).await,
        _ => (StatusCode::FORBIDDEN, "admins only").into_response(),
    }
}
