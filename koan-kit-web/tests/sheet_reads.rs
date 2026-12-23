//! A sheet that reads its body as it opens, run in a browser with Datastar.

mod page;

use askama::Template;
use askama_datastar::script;
use koan_kit_web as kit;
use serde_json::json;

#[derive(Template)]
#[template(
    ext = "html",
    source = r#"{{ kit::Button::bordered("open").opens("folders").id("open") }}
{{ kit::Sheet::new("folders", "folders").loads("/folders") }}
<script>
  const body = 'event: datastar-patch-elements\ndata: selector #folders > section\ndata: mode inner\ndata: elements <b>Films</b>\n\n';
  window.asked = [];
  window.fetch = async url => (asked.push(String(url)), new Response(body, {headers: {'content-type': 'text/event-stream'}}));
  {% if is_early %}document.getElementById('open').click();{% endif %}
</script>
<script type="module">{{ datastar|safe }}</script>"#
)]
struct Page {
    is_early: bool,
    datastar: &'static str,
}

/// A button that is pressed as soon as it is drawn has the browser open the sheet, before Datastar has begun.
#[test]
fn a_sheet_reads_its_body_once_however_early_it_was_opened() {
    let scenario = r"async kit => {
        const begun = () => document.documentElement._kitkeyboard;
        for (let i = 0; i < 200 && !begun(); i++) await kit.settle();
        const sheet = document.getElementById('folders');
        const was = sheet.open;
        if (!was) document.getElementById('open').click();
        for (let i = 0; i < 200; i++) await kit.settle();
        return [was, sheet.open, asked.length, sheet.querySelector(':scope > section').textContent];
    }";
    for is_early in [true, false] {
        let page = Page {
            is_early,
            datastar: script::SOURCE,
        };
        let Some(seen) = page::run(&page.render().unwrap(), scenario) else {
            return;
        };
        assert_eq!(seen, json!([is_early, true, 1, "Films"]));
    }
}
