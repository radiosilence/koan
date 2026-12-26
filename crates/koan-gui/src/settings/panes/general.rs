//! General: what kōan does as an app, before any library or device. Keeping
//! running with the window closed and opening at login, and keeping this
//! copy up to date.

use crate::components::Toggle;
use crate::theme::{Icon, Look, Tone};
use koan_kit::app::*;

use crate::settings::Ctx;
use crate::settings::form::{note, page, section};

pub struct GeneralPane {
    ctx: Ctx,
    _fetch: Option<Subscription>,
}

impl GeneralPane {
    pub fn new(ctx: Ctx, cx: &mut Context<Self>) -> Self {
        let fetch =
            koan_kit::update::fetch(cx).map(|fetch| cx.observe(&fetch, |_, _, cx| cx.notify()));
        Self { ctx, _fetch: fetch }
    }
}

impl Render for GeneralPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(window, cx);
        let Some(settings) = self.ctx.model.read(cx).settings().cloned() else {
            return page("general", &look, Vec::new());
        };
        let model = self.ctx.model.clone();
        let mut sections = vec![background(&settings, &model, &look, cx)];
        sections.extend(updates(&settings, &model, &look, cx));
        page("general", &look, sections)
    }
}

/// Staying reachable with the window closed, as the Mac's "In the
/// background": kept running, and opening at login, which the system owns.
fn background(
    settings: &koan_runtime::Settings,
    model: &Entity<crate::settings::model::SettingsModel>,
    look: &Look,
    cx: &App,
) -> AnyElement {
    use crate::platform::residency::{self, Login};
    let mut rows = Vec::new();
    {
        let model = model.clone();
        let label = if cfg!(target_os = "macos") {
            "Keep running in the menu bar"
        } else {
            "Keep running with the window closed"
        };
        rows.push(
            Toggle::new("keep-running", label, settings.devices_keep_running)
                .on_change(move |on, _, cx| {
                    let on = *on;
                    // Applied once it is in the file: a write that fails
                    // leaves kōan as the file says.
                    model.update(cx, |m, cx| {
                        m.edit(cx, move |s| s.devices_keep_running = on);
                        m.when_written(cx, move |_, cx| residency::apply(on, cx));
                    });
                })
                .into_any_element(),
        );
    }
    if cfg!(target_os = "macos") && settings.devices_keep_running {
        let model = model.clone();
        rows.push(
            Toggle::new(
                "menu-bar-title",
                "Name the playing track in the menu bar",
                settings.devices_menu_bar_title,
            )
            .on_change(move |on, _, cx| {
                let on = *on;
                model.update(cx, |m, cx| {
                    m.edit(cx, move |s| s.devices_menu_bar_title = on);
                    m.when_written(cx, move |_, cx| residency::set_menu_bar_title(on, cx));
                });
            })
            .into_any_element(),
        );
    }
    let login = residency::login(cx);
    if login != Login::Unavailable {
        rows.push(
            Toggle::new(
                "open-at-login",
                "Open at login",
                matches!(login, Login::On | Login::NeedsApproval),
            )
            .on_change(move |on, _, cx| residency::set_login(*on, cx))
            .into_any_element(),
        );
    }
    if let Some(error) = residency::login_error(cx) {
        rows.push(note(error, Icon::Warning, Tone::Bad, look));
    }
    if login == Login::NeedsApproval {
        rows.push(note(
            "Allow kōan in System Settings ▸ General ▸ Login Items.",
            Icon::Warning,
            Tone::Bad,
            look,
        ));
    }
    let footer = if cfg!(target_os = "macos") {
        "With its window closed, kōan stays in the menu bar, signed in to your server and listening on this network, so your other devices can see and control this Mac. A Mac cannot be woken from another device: once kōan is quit, it is out of reach until kōan is opened again."
    } else {
        "With its window closed, kōan keeps running, signed in to your server and listening on this network, so your other devices can see and control this computer; opening kōan again brings its window back. A computer cannot be woken from another device: once kōan is quit, it is out of reach until kōan is opened again."
    };
    section(Some("In the background"), rows, Some(footer.into()), look)
}

/// Keeping this copy of kōan up to date: koan-kit's section, its choices
/// written to `config.toml` and followed once they are in the file.
fn updates(
    settings: &koan_runtime::Settings,
    model: &Entity<crate::settings::model::SettingsModel>,
    look: &Look,
    cx: &App,
) -> Option<AnyElement> {
    use koan_kit::update::Channel;
    let auto = model.clone();
    let main = model.clone();
    koan_kit::update::section(
        crate::platform::update::prefs(settings),
        move |on, cx| {
            auto.update(cx, |m, cx| {
                m.edit(cx, move |s| s.updates_auto = on);
                m.when_written(cx, |m, cx| follow_written(m, cx));
            })
        },
        move |channel, cx| {
            main.update(cx, |m, cx| {
                m.edit(cx, move |s| s.updates_main = Some(channel == Channel::Main));
                m.when_written(cx, |m, cx| follow_written(m, cx));
            })
        },
        look,
        cx,
    )
}

fn follow_written(model: &crate::settings::model::SettingsModel, cx: &mut App) {
    if let Some(settings) = model.settings() {
        crate::platform::update::follow(settings, cx);
    }
}
