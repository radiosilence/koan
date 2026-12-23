//! What a page says of a request's answer, run in a browser with Datastar.

mod page;

use askama::Template;
use askama_datastar::script;
use koan_kit_web as kit;
use serde_json::{Value, json};

#[derive(Template)]
#[template(
    ext = "html",
    source = r#"{{ kit::Flash::region().failed("It failed.").unreachable("It is gone.") }}
{{ kit::Confirm::new("cancel") }}
{{ kit::Button::bordered("ban").post("/ban").confirm("Ban them?", "ban").id("ban") }}
{{ kit::Button::bordered("save").post("/save").id("save") }}
{{ kit::Button::bordered("add").opens("adds").id("add") }}
{% filter kit::wrap(kit::Sheet::new("adds", "add one").close("cancel").action(kit::Button::primary("add").post("/add").sends("adding"))) %}
<form id="adding"><input name="link" value="as drawn"></form>
{{ kit::Button::bordered("look").post("/look").id("look") }}
{% endfilter %}
<script type="module">{{ datastar|safe }}</script>"#
)]
struct Page {
    datastar: &'static str,
}

/// Presses `button`, and the last in the head of the sheet that opens if one does, with every request answered by `event`.
/// Says if that is still open, what went wrong according to it, and what is said over the page.
fn pressed(button: &str, event: &str) -> Option<Value> {
    then_pressed(button, "dialog[open] > header button:last-child", event)
}

/// The same, with the button that `inside` finds pressed in the sheet.
fn then_pressed(button: &str, inside: &str, event: &str) -> Option<Value> {
    let scenario = r"async kit => {
        // As askamastar's body does with the error that comes in an event.
        document.addEventListener('datastar-fetch', ({detail}) => detail.type == 'datastar-failed' && (detail.type = 'error'), true);
        window.fetch = async () => new Response(EVENT, {headers: {'content-type': 'text/event-stream'}});
        const wait = async until => { for (let i = 0; i < 200 && !until(); i++) await kit.settle(); };
        // Until Datastar has begun: the question's yes waits to be asked.
        await wait(() => document.querySelector('#kit-confirm > header button:last-child').disabled);
        document.getElementById(BUTTON).click();
        await wait(() => document.querySelector(INSIDE)?.disabled === false);
        const sheet = document.querySelector('dialog[open]');
        document.querySelector(INSIDE)?.click();
        await wait(() => false);
        const wrong = sheet?.querySelector(':scope > .notice:not([hidden])')?.textContent ?? null;
        const said = document.getElementById('flash').firstElementChild;
        return [!!sheet?.open, wrong, said && [said.className, said.textContent]];
    }"
    .replace("EVENT", &json!(event).to_string())
    .replace("BUTTON", &json!(button).to_string())
    .replace("INSIDE", &json!(inside).to_string());
    let page = Page {
        datastar: script::SOURCE,
    };
    page::run(&page.render().unwrap(), &scenario)
}

#[test]
fn a_question_closes_when_its_answer_says_where_to_go() {
    let Some(seen) = pressed("ban", "event: datastar-go\ndata: to /users\n\n") else {
        return;
    };
    assert_eq!(seen, json!([false, null, null]));
}

#[test]
fn a_question_closes_when_its_answer_says_what_was_done() {
    let Some(seen) = pressed("ban", "event: datastar-said\ndata: text <b> is banned\n\n") else {
        return;
    };
    assert_eq!(seen, json!([false, null, ["toast brief", "<b> is banned"]]));
}

#[test]
fn a_question_says_why_its_action_failed_and_nothing_else_does() {
    let failed = "event: datastar-failed\ndata: status 409\ndata: text <b> is away\n\n";
    let Some(seen) = pressed("ban", failed) else {
        return;
    };
    assert_eq!(seen, json!([true, "<b> is away", null]));
}

#[test]
fn a_failure_with_nothing_to_say_is_said_in_the_regions_words() {
    let failed = "event: datastar-failed\ndata: status 500\n\n";
    let Some(seen) = pressed("ban", failed) else {
        return;
    };
    assert_eq!(seen, json!([true, null, ["toast bad", "It failed."]]));
}

#[test]
fn a_sheet_closes_once_its_action_is_done() {
    for (event, said) in [
        ("event: datastar-go\ndata: to /\n\n", json!(null)),
        (
            "event: datastar-said\ndata: text Added.\n\n",
            json!(["toast brief", "Added."]),
        ),
    ] {
        let Some(seen) = pressed("add", event) else {
            return;
        };
        assert_eq!(seen, json!([false, null, said]));
    }
}

#[test]
fn a_sheet_says_why_what_was_asked_from_inside_it_failed() {
    let failed = "event: datastar-failed\ndata: status 422\ndata: text <b> is no link\n\n";
    for inside in ["dialog[open] > header button:last-child", "#look"] {
        let Some(seen) = then_pressed("add", inside, failed) else {
            return;
        };
        assert_eq!(seen, json!([true, "<b> is no link", null]), "{inside}");
    }
}

/// Only what is in its head is what it was opened for.
#[test]
fn a_sheet_stays_for_a_button_of_its_body() {
    let went = "event: datastar-go\ndata: to /\n\n";
    let Some(seen) = then_pressed("add", "#look", went) else {
        return;
    };
    assert_eq!(seen, json!([true, null, null]));
}

#[test]
fn an_action_that_asked_nothing_says_what_it_did_or_why_not() {
    let failed = "event: datastar-failed\ndata: status 409\ndata: text <b> is away\n\n";
    let said = "event: datastar-said\ndata: text Saved.\n\n";
    let (Some(failed), Some(said)) = (pressed("save", failed), pressed("save", said)) else {
        return;
    };
    assert_eq!(failed, json!([false, null, ["toast bad", "<b> is away"]]));
    assert_eq!(said, json!([false, null, ["toast brief", "Saved."]]));
}
