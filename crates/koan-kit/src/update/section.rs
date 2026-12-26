//! The updates section an app's settings show: updating automatically, the
//! channel, this build, what the updater is doing and the one button that
//! follows it. The app keeps the choices and passes them as its settings
//! show them, edits not yet written included, so a toggle moves when it is
//! clicked; each change goes to the app's callbacks, which store it and give
//! it back through `follow`.
//! The view drawing it observes `fetch` so the download's progress redraws.

use crate::app::*;
use crate::components::{
    Button, ButtonKind, FormSection, ProgressRow, Spinner, Stack, Toggle, form_buttons, form_note,
    form_text,
};
use crate::format::{bytes, eta};
use crate::theme::{Icon, Look, Space, Tone, TypeRole};

use super::{Channel, Install, Prefs, State, Updates};

/// The section, or nothing for a build from source, which never updates.
pub fn section(
    prefs: Prefs,
    on_auto: impl Fn(bool, &mut App) + 'static,
    on_channel: impl Fn(Channel, &mut App) + 'static,
    look: &Look,
    cx: &App,
) -> Option<AnyElement> {
    let updates = cx.try_global::<Updates>()?;
    let name = updates.app.product.name;
    let version = updates.app.product.version;
    let told = match &updates.install {
        Install::Unknown | Install::Source => return None,
        Install::Told(why) => Some(why.clone()),
        Install::Bundle { .. } | Install::AppImage(_) | Install::Helper(_) => None,
    };
    let auto = prefs.auto;
    let channel = prefs.channel_for(version);
    let state = updates.state.clone();
    let label = if told.is_some() {
        "Check for new versions"
    } else {
        "Update automatically"
    };
    let toggle = Toggle::new("updates-auto", label, auto)
        .on_change(move |on, _, cx| on_auto(*on, cx))
        .into_any_element();
    let main = Toggle::new(
        "updates-main",
        "Get builds from main",
        channel == Channel::Main,
    )
    .on_change(move |on, _, cx| on_channel(if *on { Channel::Main } else { Channel::Stable }, cx))
    .into_any_element();
    let busy = matches!(state, State::Checking | State::Fetching(_));
    let status = match &state {
        State::Idle => None,
        State::Checking => Some(("Checking…".to_owned(), Tone::Muted)),
        State::Current => Some(("This is the latest version".to_owned(), Tone::Muted)),
        // Drawn as the download's progress below.
        State::Fetching(_) => None,
        State::Ready(v) => Some((
            format!("{name} {v} is downloaded, and installed when {name} quits"),
            Tone::Ink,
        )),
        State::Ahead { release, .. } => Some((
            format!("This build from main is ahead of the latest release, {release}"),
            Tone::Muted,
        )),
        State::Available { version, .. } => Some((format!("{name} {version} is out"), Tone::Ink)),
        State::Failed(e) => Some((e.clone(), Tone::Bad)),
        State::Replaced => Some((
            format!(
                "Another copy was installed over this one. Until {name} restarts, macOS may keep it from devices on the local network."
            ),
            Tone::Ink,
        )),
    };
    // One button, following the state: look, take what was found, or read
    // about what this install cannot take itself.
    let button = match &state {
        State::Ahead { release, .. } if told.is_none() => {
            let release = release.clone();
            Button::new("updates-back", ButtonKind::Bordered)
                .label(format!("Go back to {release}…"))
                .on_click(move |_, _, cx| super::offer_back(release.clone(), cx))
        }
        State::Ready(_) => Button::new("updates-restart", ButtonKind::Prominent)
            .label("Update now")
            .on_click(|_, _, cx| super::restart(cx)),
        State::Replaced => Button::new("updates-reopen", ButtonKind::Prominent)
            .label(format!("Restart {name}"))
            .on_click(|_, _, cx| super::restart(cx)),
        State::Available { page, .. } | State::Ahead { page, .. } => {
            let page = page.clone();
            Button::new("updates-page", ButtonKind::Bordered)
                .label("Release notes")
                .on_click(move |_, _, cx| cx.open_url(&page))
        }
        _ => Button::new("updates-check", ButtonKind::Bordered)
            .label("Check now")
            .disabled(busy)
            .on_click(|_, _, cx| super::check(cx)),
    };
    let mut rows = vec![toggle];
    // An install that cannot replace itself takes no build from main: a
    // .deb has none, and the rest must be moved or upgraded first.
    if told.is_none() {
        rows.push(main);
    }
    rows.push(
        form_text(
            format!("{name} {version} ({})", updates.app.build),
            TypeRole::Body,
            Tone::Ink,
            look,
        )
        .into_any_element(),
    );
    if let State::Fetching(version) = &state {
        rows.push(fetching(name, version, cx));
    }
    if let Some((status, tone)) = status {
        let line = form_text(status, TypeRole::Fine, tone, look);
        rows.push(if busy {
            Stack::row()
                .space(Space::S)
                .items_center()
                .child(
                    Spinner::new(look.font_size(TypeRole::Fine))
                        .color(look.text_color(tone))
                        .glow(),
                )
                .child(line)
                .into_any_element()
        } else {
            line.into_any_element()
        });
    }
    if channel == Channel::Main && told.is_none() {
        rows.push(form_note(
            format!(
                "Builds from main may change {name}'s data in ways a release cannot read yet. Turned off, this build stays until a release passes it, or until you go back to the latest one."
            ),
            Icon::Warning,
            Tone::Muted,
            look,
        ));
    }
    let mut buttons = vec![button.into_any_element()];
    if matches!(state, State::Ahead { .. }) {
        buttons.push(
            Button::new("updates-check", ButtonKind::Bordered)
                .label("Check now")
                .on_click(|_, _, cx| super::check(cx))
                .into_any_element(),
        );
    }
    rows.push(form_buttons(buttons, look));
    let footer = told.unwrap_or_else(|| match channel {
        Channel::Stable => {
            format!("New versions are downloaded from GitHub, checked, and installed when {name} quits.")
        }
        Channel::Main => format!(
            "Each change to {name} arrives once its checks pass, ahead of the next release: downloaded from GitHub, checked, and installed when {name} quits."
        ),
    });
    Some(
        FormSection::titled("Updates")
            .rows(rows)
            .footer(footer)
            .into_any_element(),
    )
}

/// The release's file arriving: how much of how much, its rate and the time
/// left, over a bar that fills between reports on the GPU. Once it has all
/// arrived, it is checked.
fn fetching(name: &str, version: &str, cx: &App) -> AnyElement {
    let title = format!("Downloading {name} {version}");
    let fetch = super::fetch(cx);
    let Some(f) = fetch.as_ref().and_then(|fetch| fetch.read(cx).0.as_ref()) else {
        return ProgressRow::new("updates-fetch", title)
            .flush(true)
            .into_any_element();
    };
    let counts = match f.total {
        Some(total) => format!("{} of {}", bytes(f.written), bytes(total)),
        None => bytes(f.written),
    };
    let detail = match f.total {
        Some(total) if f.written >= total => "Checking the download…".to_owned(),
        _ if f.written == 0 => "Starting…".to_owned(),
        _ if f.rate == 0 => "Stalled".to_owned(),
        total => {
            let left = total
                .and_then(|total| eta(total.saturating_sub(f.written), f.rate))
                .map(|eta| format!(" · {eta} left"))
                .unwrap_or_default();
            format!("{}/s{left}", bytes(f.rate))
        }
    };
    let row = ProgressRow::new("updates-fetch", title)
        .flush(true)
        .counts(counts)
        .detail(detail);
    match f.total {
        Some(total) => row
            .fraction(Some((f.written as f32 / total as f32).min(1.0)))
            .glide(f.bar()),
        None => row,
    }
    .into_any_element()
}
