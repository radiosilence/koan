//! Makes one thing a favourite: what every heart posts to.

use askamastar::post;
use axum::http::StatusCode;
use axum::response::{Response, Result};

use crate::auth::AuthUser;
use crate::ui::cx::{Cx, Failed};
use crate::ui::may_edit;
use crate::ui::parts::heart::{Heart, Kind, key};

/// Makes one thing a favourite, or with `on` false no longer one.
#[post("/favourite/{kind}/{id}/{on}")]
pub struct Favourite {
    kind: Kind,
    id: i64,
    on: bool,
}

/// Redraws every heart for it on the page.
pub async fn toggle(cx: Cx, Favourite { kind, id, on }: Favourite) -> Result<Response, Failed> {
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
