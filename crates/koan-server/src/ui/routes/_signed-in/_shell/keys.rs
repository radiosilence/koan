//! Where the keys were before they were a part of Account.
#[get("/keys")]
pub struct Before;

pub async fn moved(_: Before) -> Redirect {
    Account::at().redirect()
}

use askamastar::{Address as _, get};
use axum::response::Redirect;

use crate::ui::routes::_signed_in::_shell::account::Account;
