//! Share links: a record, cued to a track or not, or an artist, made into a
//! link anyone can open, shown in the page's share region with a button that
//! copies it.

use askamastar::view;
use axum::http::StatusCode;
use koan_core::helpers::ShareTarget;
use koan_kit_web as kit;

use crate::auth::AuthUser;
use crate::share::blocking;
use crate::ui::{UiState, may_edit, open};

/// The id of the region a page that shares shows the link in.
pub(in crate::ui) const ID: &str = "share";

/// The share region: empty, or with the link made.
#[view("parts/share.html")]
pub(in crate::ui) struct Shared {
    url: Option<String>,
}

impl Shared {
    /// The region as a page draws it, before anything is shared, for an
    /// account that may.
    pub(in crate::ui) fn region(user: &AuthUser) -> Option<Self> {
        may_edit(user).then_some(Self { url: None })
    }

    fn id(&self) -> &'static str {
        ID
    }
}

/// Makes a share link, and shows it in the page's share region.
pub(in crate::ui) async fn make(
    s: UiState,
    user: AuthUser,
    target: ShareTarget,
) -> Result<Shared, (StatusCode, String)> {
    if !may_edit(&user) {
        let refused = "This account cannot make share links.";
        return Err((StatusCode::FORBIDDEN, refused.into()));
    }
    let made = blocking(move || {
        let db = open(&s.pool)?;
        let cfg = koan_core::config::Config::cached();
        let made = koan_core::helpers::create_native_share(&db, user.user_id, &cfg, &target, None);
        Some(made.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string())))
    });
    let unavailable = || "The library is unavailable.".to_owned();
    let made = made
        .await
        .ok_or_else(|| (StatusCode::SERVICE_UNAVAILABLE, unavailable()))??;
    Ok(Shared {
        url: Some(made.url),
    })
}
