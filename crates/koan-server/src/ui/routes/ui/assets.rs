//! The interface's stylesheet, scripts, font and icons, each at an address
//! with a hash of what is there, and the policy that lets a page load them.

use askama::Template;
use askama_datastar::Csp;
use askamastar::get;
use axum::extract::RawQuery;
use axum::response::Response;
use koan_kit_web as kit;

use crate::html::{Html, Render};
use crate::share::{ENGINE_JS, asset, content_hash, not_found};

pub const UI_CSS: &str = include_str!("../../../../assets/ui.css");
const UI_JS: &str = include_str!(concat!(env!("OUT_DIR"), "/ui.js"));
const PASSKEY_JS: &str = include_str!(concat!(env!("OUT_DIR"), "/passkey.js"));
/// Zod, which the scripts parse JSON with, bundled into one module by
/// `mise run web:zod` (vendor/zod.ts) and committed, so `cargo build` needs no Node.
const ZOD_JS: &str = include_str!("../../../../assets/zod.js");
/// What a Home Screen icon opens. Its scope is the whole interface, so that no page of it is given the browser's own
/// bars there. Its addresses are relative to its own, which holds on a server at a path.
const MANIFEST: &str = include_str!("../../../../assets/koan.webmanifest");

#[get("/ui/assets/{name}")]
pub struct Asset {
    name: String,
    /// A hash of what is there, so that it can be cached for good.
    v: String,
}

pub async fn serve(Asset { name, .. }: Asset, query: RawQuery) -> Response {
    const JS: &str = "text/javascript; charset=utf-8";
    match name.as_str() {
        "ui.css" => asset(UI_CSS, "text/css; charset=utf-8", query),
        "ui.js" => asset(UI_JS, JS, query),
        "passkey.js" => asset(PASSKEY_JS, JS, query),
        "zod.js" => asset(ZOD_JS, JS, query),
        "koan.webmanifest" => asset(MANIFEST, "application/manifest+json", query),
        "player.js" => asset(ENGINE_JS, JS, query),
        "geist-mono.woff2" => kit::font::serve(query).await,
        kit::wash::FILE => kit::wash::serve(query).await,
        other => crate::share::binary_asset(other).unwrap_or_else(not_found),
    }
}

/// Where they are, on a server at a path of its own.
pub struct Assets {
    pub css: String,
    pub ui_js: String,
    pub passkey_js: String,
    pub player_js: String,
    pub manifest: String,
    /// The script a page's wash follows its pictures by.
    pub wash: String,
    icons: String,
    imports: kit::ImportMap,
}

impl Assets {
    pub fn under(path: &str) -> Self {
        let at = |name: &str| format!("{path}{}", Asset::at(name));
        let versioned =
            |name: &str, body: &str| format!("{path}{}", Asset::at(name).v(content_hash(body)));
        let player_js = versioned("player.js", ENGINE_JS);
        Self {
            css: versioned("ui.css", UI_CSS),
            ui_js: versioned("ui.js", UI_JS),
            passkey_js: versioned("passkey.js", PASSKEY_JS),
            manifest: versioned("koan.webmanifest", MANIFEST),
            wash: at(kit::wash::FILE),
            icons: format!("{path}/ui/assets"),
            imports: kit::ImportMap::new([
                ("koan/player", player_js.as_str()),
                ("zod/mini", versioned("zod.js", ZOD_JS).as_str()),
            ]),
            player_js,
        }
    }

    /// The kit's part of every page's head.
    pub fn head(&self) -> kit::Head<'_> {
        kit::Head::new(self.css.as_str())
            .import_map(&self.imports)
            .noindex()
    }

    /// Every page's policy. `'unsafe-eval'` because Datastar compiles its
    /// attribute expressions; nothing is inline but the import map naming the
    /// player and Zod, allowed by its hash. `media-src` is for the player, and
    /// `blob:` for the media source it may build.
    pub fn csp(&self) -> Csp {
        Csp::new()
            .datastar()
            .import_map(self.imports.json())
            .allow("media-src", "'self'")
            .allow("media-src", "blob:")
    }

    pub fn icons(&self) -> Html {
        icons(&self.icons)
    }
}

/// The icons every document links, under `/ui/assets` or `/share/assets`.
#[derive(Template)]
#[template(path = "frame/icons.html")]
struct Icons<'a> {
    under: &'a str,
}

/// The `<link>`s naming the icons served under `under`.
pub(crate) fn icons(under: &str) -> Html {
    Icons { under }.html()
}
