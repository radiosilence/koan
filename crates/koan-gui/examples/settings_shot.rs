//! Draws each Settings pane offscreen, dark, into a PNG apiece: the evidence
//! a change to Settings is checked against, beside the Mac app's
//! `SettingsEvidence`. No window is shown and nothing on the screen is read.
//!
//! It opens a real engine, so it refuses to run without a throwaway
//! `KOAN_CONFIG_DIR`. Panes that need a server (Account, People) are drawn
//! when that configuration is signed in to one, as are the parts of
//! Integrations the server does.
//!
//! KOAN_CONFIG_DIR=… cargo run -p koan-gui --example settings_shot -- target/settings

use std::error::Error;
use std::path::PathBuf;
use std::time::Duration;

use futures::executor::block_on;
use koan_gui::settings::{self, SettingsWindow, Tab};
use koan_gui::{app, theme};
use koan_kit::app::AppContext;
use koan_runtime::KoanEngine;
// GPUI's start-up and headless rendering, which only the app's entry and tools reach.
use koan_kit::raw::TestBackgroundExecutorExt as _;
use koan_kit::raw::{TestAppContext, px, size};

const WIDTH: f32 = 900.0;
const HEIGHT: f32 = 820.0;

fn main() -> Result<(), Box<dyn Error>> {
    koan_core::places::keep_with_config();
    if std::env::var_os("KOAN_CONFIG_DIR").is_none() {
        return Err("set KOAN_CONFIG_DIR to a throwaway configuration".into());
    }
    let out = PathBuf::from(
        std::env::args()
            .nth(1)
            .unwrap_or_else(|| "target/settings".into()),
    );
    std::fs::create_dir_all(&out)?;
    // SAFETY: set before any other thread starts.
    unsafe {
        std::env::set_var("KOAN_DEVICES__NEARBY", "false");
        std::env::set_var("KOAN_DEVICES__DISCOVERABLE", "false");
    }
    let engine = block_on(KoanEngine::open(None))?;

    // geometry and colours computed at runtime, not chosen from the theme.
    let mut cx = TestAppContext::builder()
        .with_text_system(koan_kit::raw::platform::current_platform(true).text_system())
        .with_assets(std::sync::Arc::new(theme::icons::Assets))
        .with_renderer_factory(koan_kit::raw::platform::current_headless_renderer)
        .build();
    cx.update(|cx| {
        // GPUI's start-up and headless rendering, which only the app's entry and tools reach.
        theme::init(cx);
        app::install(&engine, cx);
    });
    cx.executor().allow_parking();
    let settle = |cx: &mut TestAppContext| {
        for _ in 0..3 {
            cx.run_until_parked_with_frame();
            std::thread::sleep(Duration::from_millis(400));
        }
        cx.run_until_parked_with_frame();
    };
    settle(&mut cx);

    let shoot = |cx: &mut TestAppContext, tab: Tab, name: &str| -> Result<(), Box<dyn Error>> {
        let window = cx.open_headless_window(size(px(WIDTH), px(HEIGHT)), |window, cx| {
            let view = cx.new(|cx| SettingsWindow::new(tab, window, cx));
            koan_kit::components::host(view, window, cx)
        })?;
        cx.update_window(window.into(), |_, window, cx| {
            theme::pin_appearance(Some(true), window, cx)
        })?;
        settle(cx);
        cx.update_window(window.into(), |_, window, _| window.refresh())?;
        cx.run_until_parked_with_frame();
        let path = out.join(format!("settings-{name}.png"));
        koan_kit::rgba(cx.capture_screenshot(window.into())?).save(&path)?;
        println!("{}", path.display());
        cx.update_window(window.into(), |_, window, _| window.remove_window())?;
        Ok(())
    };
    for (tab, name) in [
        (Tab::General, "general"),
        (Tab::Library, "library"),
        (Tab::Server, "server"),
        (Tab::Storage, "storage"),
        (Tab::Account, "account"),
        (Tab::People, "people"),
        (Tab::Playback, "playback"),
        (Tab::Devices, "devices"),
        (Tab::Integrations, "integrations"),
        (Tab::Appearance, "appearance"),
    ] {
        // A tab the window does not offer opens as Server instead.
        let signed_in = cx.update(|cx| {
            let model = cx.global::<settings::Settings>().model.clone();
            model
                .read(cx)
                .settings()
                .is_some_and(|s| s.remote_signed_in)
        });
        if matches!(tab, Tab::Account | Tab::People) && !signed_in {
            continue;
        }
        shoot(&mut cx, tab, name)?;
    }
    // The other side of the Server pane: the setting chooses which opens.
    let share = |cx: &mut TestAppContext, on: bool| {
        cx.update(|cx| {
            let model = cx.global::<settings::Settings>().model.clone();
            model.update(cx, |m, cx| m.edit(cx, move |s| s.share_enabled = on));
        });
        settle(cx);
    };
    share(&mut cx, true);
    shoot(&mut cx, Tab::Server, "server-share")?;
    share(&mut cx, false);
    // With an account, it says where invites go. The app reads the account as
    // it opens; here it is read with sharing off, so that no server starts.
    if block_on(engine.clone().server_admin())?.is_none() {
        block_on(
            engine
                .clone()
                .create_first_server_account("sam".into(), "invented password".into()),
        )?;
    }
    cx.update(settings::resume);
    settle(&mut cx);
    share(&mut cx, true);
    shoot(&mut cx, Tab::Server, "server-shared")?;
    share(&mut cx, false);
    Ok(())
}
