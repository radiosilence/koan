//! Assistants: how to connect Claude or another assistant to this server's
//! `/mcp`. A browser opening `/mcp` is sent here.

use askamastar::{Address as _, Page, get, view};
use axum::response::{Redirect, Result};
use koan_kit_web as kit;

use super::Section;
use crate::ui::cx::Cx;
use crate::ui::frame::Frame;
use crate::ui::{is_admin, oauth};

#[get("/assistants")]
pub(in crate::ui) struct Assistants;

/// `url` is the address to give an assistant, absent while the server does
/// not know its own.
#[view("assistants/page.html")]
pub(in crate::ui) struct AssistantsPage {
    frame: Frame,
    url: Option<String>,
    admin: bool,
    username: String,
    abilities: &'static str,
    days: u64,
}

impl Page for Assistants {
    type Cx = Cx;
    type View = AssistantsPage;

    async fn load(&self, cx: &Cx) -> Result<AssistantsPage> {
        Ok(AssistantsPage {
            frame: Frame::of(cx, Section::Account, "Assistants"),
            url: oauth::mcp_url(&cx.ui),
            admin: is_admin(&cx.user),
            username: cx.user.username.clone(),
            abilities: oauth::abilities(&cx.user),
            days: cx.ui.auth.refresh_ttl_secs / 86_400,
        })
    }
}

/// Where Assistants was, and where an older `/mcp` sent a browser.
#[get("/connect")]
pub(in crate::ui) struct Before;

pub(in crate::ui) async fn moved(_: Before) -> Redirect {
    Assistants::at().redirect()
}
