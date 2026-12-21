//! General: what kōan does as an app, before any library or device. Keeping
//! running with the window closed and opening at login, keeping this copy up
//! to date, and where artists are looked up.

use crate::components::{Button, ButtonKind, FieldWidth, TextField, Toggle};
use crate::theme::{Icon, Look, Tone};
use koan_kit::app::input::{InputEvent, InputState};
use koan_kit::app::*;

use crate::settings::Ctx;
use crate::settings::form::{Row, buttons, note, page, section};
use crate::settings::model::describe;

pub struct GeneralPane {
    ctx: Ctx,
    /// Where metamuse is, and the key it asks for.
    address: Entity<InputState>,
    key: Entity<InputState>,
    error: Option<String>,
    /// The address is being tried, or forgotten.
    saving: Option<Task<()>>,
    _fetch: Option<Subscription>,
    _fields: [Subscription; 2],
}

impl GeneralPane {
    pub fn new(ctx: Ctx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let address = cx.new(|cx| InputState::new(window, cx).placeholder("https://"));
        let key = cx.new(|cx| InputState::new(window, cx).masked(true));
        let fields = [&address, &key].map(|field| {
            cx.subscribe_in(
                field,
                window,
                |pane, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => pane.use_metamuse(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            )
        });
        let fetch =
            koan_kit::update::fetch(cx).map(|fetch| cx.observe(&fetch, |_, _, cx| cx.notify()));
        Self {
            ctx,
            address,
            key,
            error: None,
            saving: None,
            _fetch: fetch,
            _fields: fields,
        }
    }

    fn use_metamuse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.address.read(cx).value().trim().to_owned();
        let key = self.key.read(cx).value().trim().to_owned();
        if !url.is_empty() {
            self.set_metamuse(url, key, window, cx);
        }
    }

    /// Asks the engine to use the address given, or none for an empty one.
    fn set_metamuse(
        &mut self,
        url: String,
        key: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.saving.is_some() {
            return;
        }
        let engine = self.ctx.model.read(cx).engine().clone();
        self.error = None;
        self.saving = Some(cx.spawn_in(window, async move |this, cx| {
            let set = engine.set_metamuse(url, key).await;
            this.update_in(cx, |pane, window, cx| {
                pane.saving = None;
                match set {
                    Ok(()) => {
                        for field in [&pane.address, &pane.key] {
                            field.update(cx, |s, cx| s.set_value("", window, cx));
                        }
                    }
                    Err(e) => pane.error = Some(describe(&e)),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn artists(&self, look: &Look, cx: &mut Context<Self>) -> AnyElement {
        let held = self.ctx.model.read(cx).engine().metamuse();
        let entity = cx.entity();
        let busy = self.saving.is_some();
        let mut rows = Vec::new();
        if held.url.is_empty() {
            let ready = !busy && !self.address.read(cx).value().trim().is_empty();
            for (title, field) in [("Address", &self.address), ("Key", &self.key)] {
                rows.push(
                    Row::new(title)
                        .stacked()
                        .control(TextField::new(field).width(FieldWidth::Fill))
                        .into_any_element(),
                );
            }
            rows.push(buttons(
                vec![
                    Button::new("use-metamuse", ButtonKind::Prominent)
                        .label("Connect")
                        .disabled(!ready)
                        .on_click(move |_, window, cx| {
                            entity.update(cx, |pane, cx| pane.use_metamuse(window, cx))
                        })
                        .into_any_element(),
                ],
                look,
            ));
        } else {
            rows.push(note(held.url, Icon::Check, Tone::Ink, look));
            rows.push(buttons(
                vec![
                    Button::new("forget-metamuse", ButtonKind::Bordered)
                        .label("Disconnect")
                        .disabled(busy)
                        .on_click(move |_, window, cx| {
                            entity.update(cx, |pane, cx| {
                                pane.set_metamuse(String::new(), String::new(), window, cx)
                            })
                        })
                        .into_any_element(),
                ],
                look,
            ));
        }
        if let Some(error) = &self.error {
            rows.push(note(error.clone(), Icon::Warning, Tone::Bad, look));
        }
        section(
            Some("Metamuse"),
            rows,
            Some("Artists' biographies and photographs come from your metamuse service rather than from MusicBrainz and Wikipedia directly. An artist in your kōan server's library is looked up by the server. The key is only for a metamuse that asks for one.".into()),
            look,
        )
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
        sections.push(self.artists(&look, cx));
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
