//! What a control that sends a request does while it runs, in a browser with Datastar.

mod page;

use askama::Template;
use askama_datastar::script;
use koan_kit_web as kit;
use serde_json::json;

#[derive(Template)]
#[template(
    ext = "html",
    source = r#"{{ kit::Button::primary("scan").post("/scan").id("scan") }}
{%- let form = kit::Form::post("/name") -%}
<form {{ form.attrs() }}>{{ form.submit(kit::Button::primary("save").id("save")) }}</form>
<form id="ban"><input name="user" id="user"></form>
{{ kit::Button::primary("ban").post("/ban").sends("ban").confirm("Ban them?", "Ban").id("ask") }}
{{ kit::Button::bordered("retry").post("/retry").busy_key("job").id("retry") }}
{{ kit::Button::bordered("remove").post("/remove").busy_key("job").confirm("Remove it?", "Remove").id("remove") }}
{{ kit::Button::bordered("note").post("/note").sends("ban").busy_key("job").confirm("Note it?", "Note").id("note") }}
{{ kit::Confirm::new("cancel") }}
<script>
  const done = 'event: datastar-patch-signals\ndata: signals {"_kitconfirm":{"open":false,"done":true}}\n\n';
  window.asked = [];
  window.answer = () => {};
  window.fetch = url => (asked.push(String(url)), new Promise(answered => {
    window.answer = () => answered(new Response(done, {headers: {'content-type': 'text/event-stream'}}));
  }));
</script>
<script type="module">{{ datastar|safe }}</script>"#
)]
struct Page {
    datastar: &'static str,
}

/// Runs `scenario` once Datastar has begun, with `at` to find an element and `turn` to let requests go on.
fn run(scenario: &str) -> Option<serde_json::Value> {
    let page = Page {
        datastar: script::SOURCE,
    };
    let scenario = format!(
        r"async kit => {{
            const at = id => document.getElementById(id);
            const turn = async () => {{ for (let i = 0; i < 50; i++) await kit.settle(); }};
            for (let i = 0; i < 200 && !document.documentElement._kitkeyboard; i++) await kit.settle();
            await turn();
            {scenario}
        }}"
    );
    page::run(&page.render().unwrap(), &scenario)
}

/// A browser takes the focus from a disabled button and does not give it back.
#[test]
fn a_busy_button_keeps_the_focus_and_ignores_a_press() {
    for id in ["scan", "save"] {
        let Some(seen) = run(&format!(
            r"const button = at('{id}'), seen = [];
            const look = () => seen.push([document.activeElement === button, button.ariaDisabled, asked.length]);
            button.focus();
            button.click();
            await turn();
            look();
            button.click();
            await turn();
            look();
            answer();
            await turn();
            look();
            button.click();
            await turn();
            look();
            return seen;"
        )) else {
            return;
        };
        assert_eq!(
            seen,
            json!([
                [true, "true", 1],
                [true, "true", 1],
                [true, null, 1],
                [true, "true", 2]
            ]),
            "{id}"
        );
    }
}

/// The next time it is asked, the last answer is not still there.
#[test]
fn a_question_that_was_answered_empties_the_form_it_sent() {
    let Some(seen) = run(
        r"const yes = document.querySelector('#kit-confirm button[data-indicator]');
        at('user').value = 'somebody';
        at('ask').click();
        await turn();
        yes.focus();
        yes.click();
        await turn();
        const during = [document.activeElement === yes, yes.ariaDisabled, at('user').value];
        answer();
        await turn();
        return [during, at('kit-confirm').open, at('user').value, asked.map(url => new URL(url, 'file:///').pathname)];",
    ) else {
        return;
    };
    assert_eq!(
        seen,
        json!([[true, "true", "somebody"], false, "", ["/ban"]])
    );
}

/// Whichever way it opens its question.
#[test]
fn a_button_that_asks_waits_for_its_group() {
    for id in ["remove", "note"] {
        let Some(seen) = run(&format!(
            r"const button = at('{id}'), seen = [];
            const press = async () => {{
                button.click();
                await turn();
                seen.push([button.ariaDisabled, at('kit-confirm').open]);
                at('kit-confirm').close();
            }};
            at('retry').click();
            await turn();
            await press();
            answer();
            await turn();
            await press();
            return seen;"
        )) else {
            return;
        };
        assert_eq!(seen, json!([["true", false], [null, true]]), "{id}");
    }
}
