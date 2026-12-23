//! The shell of the pages that `frame.html` does not yet draw: the document
//! around `main`, the page's own region, which a link or form loading in
//! place replaces.

use askama::Template;
use koan_kit_web as kit;

use super::frame::{Nav, Player};
use super::paths;
use crate::html::Html;

/// The document every page is drawn in, around the page's own body.
#[derive(Template)]
#[template(path = "layout.html")]
pub(super) struct Layout<'a> {
    /// What `<base href>` names.
    pub(super) base: String,
    pub(super) assets: &'a super::assets::Assets,
    pub(super) title: Html,
    pub(super) nav: Nav,
    pub(super) main: Html,
    /// The page's starting signals, as JSON.
    pub(super) signals: String,
    /// The live stream's address, under the base path.
    pub(super) live: String,
    pub(super) player: Player,
}

impl Layout<'_> {
    fn head(&self) -> kit::Head<'_> {
        self.assets.head().wash(&self.assets.wash)
    }

    /// The live stream, opened again whenever it ends or goes quiet, and
    /// afresh when the page moves.
    fn live(&self) -> Html {
        askama_datastar::reopen_on(&self.live, &["url"])
    }

    /// The stylesheet's address without its version, for the script to swap
    /// in the one a response names after an upgrade.
    fn stylesheet(&self) -> String {
        paths::asset("ui.css")
    }
}

/// The document's title: what the page shows, then the app.
#[derive(Template)]
#[template(path = "layout/title.html")]
pub(super) struct Title<'a> {
    pub(super) name: &'a str,
}

/// The page's own region, which a link or form loading in place replaces.
#[derive(Template)]
#[template(path = "layout/main.html")]
pub(super) struct Main {
    pub(super) body: Html,
}
