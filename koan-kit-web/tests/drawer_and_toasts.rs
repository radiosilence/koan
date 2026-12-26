//! A drawer and toasts, run in a browser with Datastar.

mod page;

use askama::Template;
use askama_datastar::script;
use koan_kit_web as kit;
use koan_kit_web::Wrap as _;
use serde_json::json;

#[derive(Template)]
#[template(
    ext = "html",
    source = r#"{{ kit::Button::quiet("waiting").opens_drawer("waiting").id("bell") }}
{{ drawer }}
{{ toasts }}
{{ kit::Confirm::new("cancel") }}
{{ kit::Button::quiet("reload").get("/page").id("reload") }}
<script type="module">{{ datastar|safe }}</script>"#
)]
struct Page {
    drawer: kit::Drawer<'static>,
    toasts: kit::Toasts<'static>,
    datastar: &'static str,
}

fn news() -> kit::Toast<'static> {
    kit::Toast::new("m-1", "ann")
        .href("#ann")
        .dismiss("dismiss")
}

fn page() -> String {
    let link = kit::Link::new("ann", "#ann").id("ann");
    Page {
        drawer: kit::Drawer::new("waiting", "notifications")
            .close("close")
            .action(
                kit::Button::quiet("clear")
                    .id("clear")
                    .confirm("Clear them all?", "clear")
                    .post("/clear"),
            )
            .wrap(link.into()),
        toasts: kit::Toasts::new().wrap(news().into()),
        datastar: script::SOURCE,
    }
    .render()
    .unwrap()
}

#[test]
fn a_drawer_closes_once_a_link_in_it_is_followed() {
    let scenario = r"async kit => {
        const drawer = document.getElementById('waiting');
        const is_open = () => drawer.matches(':popover-open');
        for (let i = 0; i < 200; i++) await kit.settle();
        const seen = [is_open()];
        document.getElementById('bell').click();
        seen.push(is_open(), document.activeElement.textContent);
        document.getElementById('ann').click();
        seen.push(is_open());
        return seen;
    }";
    if let Some(seen) = page::run(&page(), scenario) {
        assert_eq!(seen, json!([false, true, "close", false]));
    }
}

/// It is hidden and not removed, for a server that keeps the page in step to have what it takes away.
#[test]
fn a_toast_goes_once_dismissed_or_faded() {
    for gone in [
        "toast.querySelector('button').click()",
        "toast.dispatchEvent(new AnimationEvent('animationend', {bubbles: true}))",
    ] {
        let scenario = format!(
            r"async kit => {{
                const toast = document.getElementById('m-1');
                for (let i = 0; i < 200; i++) await kit.settle();
                const was = toast.hidden;
                {gone};
                await kit.settle();
                return [was, toast.hidden, toast.isConnected];
            }}"
        );
        if let Some(seen) = page::run(&page(), &scenario) {
            assert_eq!(seen, json!([false, true, true]), "{gone}");
        }
    }
}

/// The browser closes a popover as a dialog opens over it.
#[test]
fn a_drawer_is_back_once_what_a_button_in_it_asked_is_answered() {
    let scenario = r"async kit => {
        const drawer = document.getElementById('waiting');
        const seen = [];
        const is_open = () => drawer.matches(':popover-open');
        const look = async open => {
            for (let i = 0; i < 200 && is_open() != open; i++) await kit.settle();
            for (let i = 0; i < 20; i++) await kit.settle();
            seen.push([is_open(), !!document.querySelector('dialog:modal')]);
        };
        for (let i = 0; i < 200; i++) await kit.settle();
        document.getElementById('bell').click();
        await look(true);
        document.getElementById('clear').click();
        await look(false);
        const dialog = document.querySelector('dialog:modal');
        dialog.close();
        // The browser says so with its next frame, and headless there may be none.
        dialog.dispatchEvent(new Event('close'));
        await look(true);
        return [...seen, document.activeElement.id];
    }";
    if let Some(seen) = page::run(&page(), scenario) {
        assert_eq!(
            seen,
            json!([[true, false], [false, true], [true, false], "clear"])
        );
    }
}

/// A drawer is over everything else, and across a phone over all of it.
#[test]
fn toasts_are_above_an_open_drawer() {
    let scenario = r"async kit => {
        const [drawer, toasts] = ['waiting', 'toasts'].map(id => document.getElementById(id));
        const seen = [];
        const look = async () => {
            for (let i = 0; i < 20; i++) await kit.settle();
            seen.push([toasts.matches(':popover-open'), toasts.hasAttribute('popover')]);
        };
        for (let i = 0; i < 200; i++) await kit.settle();
        await look();
        drawer.showPopover();
        await look();
        drawer.hidePopover();
        await look();
        return seen;
    }";
    if let Some(seen) = page::run(&page(), scenario) {
        assert_eq!(seen, json!([[false, false], [true, true], [false, false]]));
    }
}

/// As when the page is sent whole once its stream is back.
#[test]
fn a_toast_that_has_gone_stays_so_as_the_page_is_drawn_again() {
    let again = kit::Toasts::new().wrap(news().into()).to_string();
    let answer = json!(format!(
        "event: datastar-patch-elements\ndata: elements {}\n\n",
        again.replace('\n', " ")
    ));
    let scenario = format!(
        r"async kit => {{
            window.fetch = async () => new Response({answer}, {{headers: {{'content-type': 'text/event-stream'}}}});
            for (let i = 0; i < 200; i++) await kit.settle();
            const toast = document.getElementById('m-1');
            const mark = document.createElement('i');
            toast.append(mark);
            toast.querySelector('button').click();
            document.getElementById('waiting').showPopover();
            for (let i = 0; i < 20; i++) await kit.settle();
            document.getElementById('reload').click();
            for (let i = 0; i < 400 && mark.isConnected; i++) await kit.settle();
            const toasts = document.getElementById('toasts');
            return [mark.isConnected, toast.isConnected, toast.hidden, toasts.matches(':popover-open')];
        }}"
    );
    if let Some(seen) = page::run(&page(), &scenario) {
        assert_eq!(seen, json!([false, true, true, true]));
    }
}
