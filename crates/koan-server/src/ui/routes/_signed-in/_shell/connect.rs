//! Where Assistants was, and where an older `/mcp` sent a browser.
#[get("/connect")]
pub struct Before;

pub async fn moved(_: Before) -> Redirect {
    Assistants::at().redirect()
}

use askamastar::{Address as _, get};
use axum::response::Redirect;

use crate::ui::routes::_signed_in::_shell::assistants::Assistants;
