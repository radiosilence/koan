//! kōan on koan-kit's updater: who kōan is, the files its releases carry,
//! and its two settings (`updates.auto`, `updates.channel`), which live in
//! `config.toml` with the rest and reach the updater through `follow`.

use std::sync::Arc;

use koan_kit::app::*;
use koan_kit::update::{self, Cask, Channel, Prefs, Updater};
use koan_runtime::{KoanEngine, Settings};

use super::about::{BUILD, VERSION};
use crate::theme::Tone;

pub fn init(engine: &Arc<KoanEngine>, cx: &mut App) {
    update::init(
        Updater {
            name: super::about::NAME,
            repo: "radiosilence/koan",
            version: VERSION,
            build: BUILD,
            dmg: "Koan.dmg",
            appimage: "koan-gui",
            casks: &[
                Cask {
                    token: "koan-app",
                    upgrade: "brew upgrade --cask radiosilence/tap/koan-app",
                },
                // `version :latest`, which only --greedy upgrades.
                Cask {
                    token: "koan-app@main",
                    upgrade: "brew upgrade --cask --greedy radiosilence/tap/koan-app@main",
                },
            ],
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
