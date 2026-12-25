//! Approving an app or a device, which is behind the gate: it is answered
//! only to an account that is signed in, and a page load without one is sent to sign in.

use axum::Router;
use axum::middleware::from_fn_with_state;

use crate::ui::{UiState, gate};

pub fn layer(router: Router<UiState>, state: &UiState) -> Router<UiState> {
    router.layer(from_fn_with_state(state.clone(), gate))
}
