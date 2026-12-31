//! Asking for a window that is already in front leaves the one there is, on
//! the real engine over a throwaway configuration. Alone in its own binary:
//! it says where the configuration is for the whole process.

use koan_gui::platform::actions::{self, SetUp, ShowEq};
use koan_gui::{app, settings, theme};
use koan_kit::app::test::TestAppContext;
use koan_kit::raw::TestBackgroundExecutorExt as _;
use koan_runtime::KoanEngine;

#[test]
fn a_window_in_front_is_not_opened_again() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "[library]\nfolders = []\n[devices]\nnearby = false\ndiscoverable = false\n\
         [playback]\nmuted = true\nrenderers = false\n",
    )
    .unwrap();
    // SAFETY: the binary's only test, before it starts any thread.
    unsafe {
        std::env::set_var("KOAN_CONFIG_DIR", dir.path());
        std::env::set_var("KOAN_PLACES_DIR", dir.path().join("places"));
    }

    let engine = futures::executor::block_on(KoanEngine::open(None)).unwrap();
    let mut cx = TestAppContext::builder()
        .with_text_system(koan_kit::raw::platform::current_platform(true).text_system())
        .with_assets(std::sync::Arc::new(theme::icons::Assets))
        .build();
    cx.executor().allow_parking();
    cx.update(|cx| {
        theme::init(cx);
        app::install(&engine, cx);
        actions::register(&engine, cx);
        settings::open(cx);
    });
    cx.run_until_parked();
    let settings = cx.windows();
    assert_eq!(settings.len(), 1, "Settings opens");

    // The key, twice, as each press opened one more; then the menu's EQ….
    cx.simulate_keystrokes(settings[0], "secondary-, secondary-,");
    assert_eq!(cx.windows().len(), 1, "Settings, asked for from Settings");
    cx.dispatch_action(settings[0], ShowEq);
    assert_eq!(cx.windows().len(), 1, "EQ, asked for from Settings");

    cx.dispatch_action(settings[0], SetUp);
    let guide = cx.windows().into_iter().find(|w| *w != settings[0]);
    let guide = guide.expect("the setup guide opens");
    cx.dispatch_action(guide, SetUp);
    assert_eq!(cx.windows().len(), 2, "the guide, asked for from the guide");
}
