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
<script type="module">{{ datastar|safe }}</script>"#
)]
struct Page {
    drawer: kit::Drawer<'static>,
    toasts: kit::Toasts<'static>,
    datastar: &'static str,
}

fn page() -> String {
    let link = kit::Link::new("ann", "#ann").id("ann");
    let news = kit::Toast::new("m-1", "ann")
        .href("#ann")
        .dismiss("dismiss");
    Page {
        drawer: kit::Drawer::new("waiting", "notifications")
            .close("close")
            .wrap(link.into()),
        toasts: kit::Toasts::new().wrap(news.into()),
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
