//! The pages, and what they post to: kept by no cache, and with the policy that
//! lets a page load the interface's own files and nothing else.

use askama_datastar::SecurityHeaders;
use axum::Router;
use axum::middleware::map_response;

use crate::ui::{UiState, unstored};

pub fn layer(router: Router<UiState>, state: &UiState) -> Router<UiState> {
    router
        .layer(map_response(unstored))
        .layer(SecurityHeaders::new(&state.assets.csp()))
}
