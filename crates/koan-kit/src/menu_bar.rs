//! The menu bar every Mac app has, and the keys that go with it: the app
//! menu (About, Settings, Services, Hide, Hide Others, Show All, Quit), the
//! Edit menu acting on the text field that has the keyboard, and the Window
//! menu (Minimize, Zoom, Close). An app adds its own menus between Edit and
//! Window, and answers `About` (unless it takes the standard panel) and
//! `Settings` itself; the rest are answered here.
//!
//! The application's keys (⌘Q, ⌘H, ⌥⌘H, ⌘M, ⌘W, ⌘,) are bound with no
//! context, so they work wherever the keyboard is, and through the menu bar
//! with no window open. None collides with a field's own keys. The Edit
//! menu's items are the field's actions, so they show the field's keys and
//! are greyed where no field has the keyboard.
//!
//! The keys and the answers are macOS's alone. Elsewhere `install` sets the
//! menus and nothing more: a desktop with no global menu bar has its own
//! keys for quitting and closing, and GPUI cannot close a window there as
//! its close button does.

use gpui::{App, Menu, MenuItem, OsAction, SharedString, SystemMenuType, actions};

use crate::components::field;

actions!(
    koan_app,
    [
        /// The app menu's About item.
        About,
        /// The app menu's Settings item, ⌘,.
        Settings,
        /// Hides the app, ⌘H.
        Hide,
        /// Hides every other app, ⌥⌘H.
        HideOthers,
        /// Shows every app again.
        ShowAll,
        /// Quits the app, ⌘Q.
        Quit,
        /// Minimises the window in front, ⌘M.
        Minimize,
        /// Zooms the window in front.
        Zoom,
        /// Closes the window in front, ⌘W, as its close button does.
        CloseWindow,
    ]
);

/// The menu bar for an app named `name`, built up and then installed.
pub struct MenuBar {
    name: SharedString,
    settings: bool,
    updates: bool,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    standard_about: bool,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    version: Option<SharedString>,
    menus: Vec<Menu>,
}

impl MenuBar {
    /// The standard menus, with `name` in the app menu's items.
    pub fn new(name: impl Into<SharedString>) -> Self {
        MenuBar {
            name: name.into(),
            settings: false,
            updates: false,
            standard_about: true,
            version: None,
            menus: Vec::new(),
        }
    }

    /// Adds Settings… with ⌘, to the app menu; the app answers `Settings`.
    pub fn settings(mut self) -> Self {
        self.settings = true;
        self
    }

    /// Adds Check for Updates… after About, answered by the kit's updater
    /// (`update::init`).
    pub fn updates(mut self) -> Self {
        self.updates = true;
        self
    }

    /// Leaves `About` to the app, which then shows a window of its own. By
    /// default About shows AppKit's standard panel, which reads the name,
    /// version, build and icon from the bundle.
    pub fn own_about(mut self) -> Self {
        self.standard_about = false;
        self
    }

    /// The version the standard About panel shows, in place of the bundle's
    /// `CFBundleShortVersionString`: an app run outside its bundle has none.
    pub fn version(mut self, version: impl Into<SharedString>) -> Self {
        self.version = Some(version.into());
        self
    }

    /// Adds one of the app's own menus, after Edit and before Window.
    pub fn menu(mut self, menu: Menu) -> Self {
        self.menus.push(menu);
        self
    }

    /// Binds the keys, answers the standard actions and sets the menus,
    /// once, at start-up: each call binds and answers again. The keys are
    /// bound first, as the menu bar takes each item's key from the keymap
    /// as it is set.
    pub fn install(self, cx: &mut App) {
        #[cfg(target_os = "macos")]
        platform::bind_and_answer(self.settings, self.standard_about, self.version, cx);

        let name = self.name;
        let mut app = vec![MenuItem::action(format!("About {name}"), About)];
        if self.updates {
            app.push(MenuItem::action(
                "Check for Updates…",
                crate::update::CheckForUpdates,
            ));
        }
        if self.settings {
            app.extend([
                MenuItem::separator(),
                MenuItem::action("Settings…", Settings),
            ]);
        }
        app.extend([
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action(format!("Hide {name}"), Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action(format!("Quit {name}"), Quit),
        ]);
        let mut menus = vec![Menu::new(name).items(app), edit_menu()];
        menus.extend(self.menus);
        menus.push(Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Zoom", Zoom),
            MenuItem::separator(),
            MenuItem::action("Close", CloseWindow),
        ]));
        cx.set_menus(menus);
    }
}

/// Answers `A`, an app's own close command, by closing the window in front
/// as its close button would, so its `on_window_should_close` is asked first.
/// `MenuBar` does it for `CloseWindow`. macOS only.
#[cfg(target_os = "macos")]
pub fn answer_close<A: gpui::Action>(cx: &mut App) {
    answer_close_with::<A>(cx, || {
        let Some(mtm) = objc2::MainThreadMarker::new() else {
            return;
        };
        if let Some(window) = objc2_app_kit::NSApplication::sharedApplication(mtm).keyWindow() {
            window.performClose(None);
        }
    });
}

/// Answers `A` with `close`, run once GPUI has let go of the app. AppKit asks
/// a closing window's `on_window_should_close` within the call that closes
/// it, and GPUI closes the window without asking while the app is held, as it
/// is in an action's handler and in what the handler defers.
#[cfg(any(target_os = "macos", test))]
fn answer_close_with<A: gpui::Action>(cx: &mut App, close: impl Fn() + Clone + 'static) {
    cx.on_action(move |_: &A, cx| {
        let close = close.clone();
        cx.spawn(async move |_| close()).detach();
    });
}

/// Edit, on the focused field's own actions: AppKit routes Cut, Copy, Paste
/// and Select All through the responder chain, which GPUI answers with the
/// action, so the system's text panels (Open and Save) take them too.
fn edit_menu() -> Menu {
    let os = |name: &'static str, action: Box<dyn gpui::Action>, os: OsAction| MenuItem::Action {
        name: name.into(),
        action,
        os_action: Some(os),
        checked: false,
        disabled: false,
    };
    Menu::new("Edit").items([
        os("Undo", Box::new(field::Undo), OsAction::Undo),
        os("Redo", Box::new(field::Redo), OsAction::Redo),
        MenuItem::separator(),
        os("Cut", Box::new(field::Cut), OsAction::Cut),
        os("Copy", Box::new(field::Copy), OsAction::Copy),
        os("Paste", Box::new(field::Paste), OsAction::Paste),
        os(
            "Select All",
            Box::new(field::SelectAll),
            OsAction::SelectAll,
        ),
    ])
}

#[cfg(target_os = "macos")]
mod platform {
    use gpui::KeyBinding;
    use objc2::MainThreadMarker;
    use objc2::runtime::AnyObject;
    use objc2_app_kit::{
        NSAboutPanelOptionApplicationVersion, NSAboutPanelOptionKey, NSApplication,
    };
    use objc2_foundation::{NSDictionary, NSString};

    use super::*;

    /// The application's keys and the standard actions' answers. The window
    /// ones wait until GPUI has handed the window back: a menu's or key's
    /// action is dispatched while it holds the window.
    pub fn bind_and_answer(
        settings: bool,
        standard_about: bool,
        version: Option<SharedString>,
        cx: &mut App,
    ) {
        let mut keys = vec![
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-h", Hide, None),
            KeyBinding::new("cmd-alt-h", HideOthers, None),
            KeyBinding::new("cmd-m", Minimize, None),
            KeyBinding::new("cmd-w", CloseWindow, None),
        ];
        if settings {
            keys.push(KeyBinding::new("cmd-,", Settings, None));
        }
        cx.bind_keys(keys);
        if standard_about {
            cx.on_action(move |_: &About, _| about_panel(version.as_deref()));
        }
        cx.on_action(|_: &Hide, cx| cx.hide());
        cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
        cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.on_action(|_: &Minimize, cx| {
            cx.defer(|cx| {
                if let Some(window) = cx.active_window() {
                    let _ = window.update(cx, |_, window, _| window.minimize_window());
                }
            })
        });
        cx.on_action(|_: &Zoom, cx| {
            cx.defer(|cx| {
                if let Some(window) = cx.active_window() {
                    let _ = window.update(cx, |_, window, _| window.zoom_window());
                }
            })
        });
        answer_close::<CloseWindow>(cx);
    }

    /// AppKit's About panel: the name, version, build, icon and copyright
    /// from the bundle, with `version` over the bundle's where given.
    fn about_panel(version: Option<&str>) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let app = NSApplication::sharedApplication(mtm);
        match version {
            Some(version) => {
                let options = NSDictionary::<NSAboutPanelOptionKey, AnyObject>::from_slices(
                    &[unsafe { NSAboutPanelOptionApplicationVersion }],
                    &[&*NSString::from_str(version) as &AnyObject],
                );
                unsafe { app.orderFrontStandardAboutPanelWithOptions(&options) };
            }
            None => app.orderFrontStandardAboutPanel(None),
        }
        // A menu bar app (an accessory) is not active when its menu is
        // chosen, and the panel would open behind the app in front.
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use gpui::TestAppContext;

    use super::{CloseWindow, answer_close_with};

    /// A window closed from a command is asked first, as from its button.
    #[gpui::test]
    fn closing_from_a_command_asks_the_window(cx: &mut TestAppContext) {
        let mut cx = cx.add_empty_window();
        let asked = Rc::new(Cell::new(false));
        cx.update(|window, cx| {
            let asked = asked.clone();
            window.on_window_should_close(cx, move |_, _| {
                asked.set(true);
                true
            });
        });
        // Taken as it closes, so the app's handler does not keep the app.
        let closing = Rc::new(RefCell::new(Some(cx.clone())));
        cx.update(|_, cx| {
            answer_close_with::<CloseWindow>(cx, move || {
                if let Some(window) = closing.take() {
                    window.simulate_close();
                }
            })
        });
        cx.dispatch_action(CloseWindow);
        assert!(asked.get());
    }
}
