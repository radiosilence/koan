//! kōan on koan-kit's updater: who kōan is, the files its releases carry,
//! what it does about the library as it moves between releases and builds
//! from main, and its two settings (`updates.auto`, `updates.channel`),
//! which live in `config.toml` with the rest and reach the updater through
//! `follow`.

use std::sync::Arc;

use koan_core::db::release_copy::ReleaseCopy;
use koan_kit::app::*;
use koan_kit::update::{self, Cask, Channel, Data, Entered, Prefs, Product, Updater};
use koan_runtime::{KoanEngine, Settings};

use super::about::{BUILD, VERSION};
use crate::theme::Tone;

fn library() -> ReleaseCopy {
    ReleaseCopy::new(&koan_core::config::db_path(), &koan_core::places::state())
}

/// Called first in `main`: a process started to finish an update does that
/// and exits here.
pub fn enter() -> Entered {
    update::enter(Some(Data {
        keep: || {
            library()
                .keep()
                .map_err(|e| format!("the library could not be copied first: {e}"))
        },
        can_put_back: || library().check().map_err(|e| e.to_string()),
        reads: || library().readable().map_err(|e| e.to_string()),
        put_back: || library().put_back().map(drop).map_err(|e| e.to_string()),
    }))
}

pub fn init(engine: &Arc<KoanEngine>, entered: Entered, cx: &mut App) {
    // A release that has opened the library is past needing the copy.
    if !update::is_main(VERSION) {
        cx.background_executor()
            .spawn(async { library().forget() })
            .detach();
    }
    update::init(
        Updater {
            product: Product {
                name: "kōan",
                repo: "radiosilence/koan",
                version: VERSION,
                dmg: "Koan.dmg",
                appimage: "koan-gui",
                cask: Some(Cask {
                    token: "koan-app",
                    upgrade: "brew upgrade --cask radiosilence/tap/koan-app",
                }),
            },
            build: BUILD,
            entered,
            helper: None,
            cache: koan_core::places::cache(),
            state: koan_core::places::state(),
            window: crate::app::main_window,
            notice: |text, cx| crate::notice::show(text, Tone::Muted, cx),
        },
        cx,
    );
    let engine = engine.clone();
    cx.spawn(async move |cx| {
        let settings = engine.settings().await;
        cx.update(|cx| follow(&settings, cx));
    })
    .detach();
}

/// Says so when macOS begins keeping kōan from the renderer it plays to:
/// with a restart offered again where the bundle was replaced, which is what
/// puts that right, and otherwise in passing, with the rest in the output
/// menu.
#[cfg(target_os = "macos")]
pub fn follow_network(cx: &mut App) {
    let mut was = false;
    let renderers = cx.global::<crate::mirror::Mirror>().renderers.clone();
    cx.observe(&renderers, move |renderers, cx| {
        let now = &renderers.read(cx).0;
        let cut = now.blocked && now.output.is_some();
        if std::mem::replace(&mut was, cut) || !cut {
            return;
        }
        if update::replaced(cx) {
            update::offer_reopen(cx);
        } else {
            let text = "macOS isn't letting kōan control the speaker it plays to";
            crate::notice::show(text.to_owned(), Tone::Bad, cx);
        }
    })
    .detach();
}

/// The settings as the file says now, edited in Settings, by the terminal UI
/// or by hand.
pub fn follow(settings: &Settings, cx: &mut App) {
    update::follow(prefs(settings), cx);
}

pub fn prefs(settings: &Settings) -> Prefs {
    Prefs {
        auto: settings.updates_auto,
        channel: settings.updates_main.map(
            |main| {
                if main { Channel::Main } else { Channel::Stable }
            },
        ),
    }
}
