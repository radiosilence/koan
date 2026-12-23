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
<script type="module">{{ datastar|safe }}</script>"#
)]
struct Page {
    datastar: &'static str,
}

/// Presses `button`, and yes if that asks, with every request answered by `event`. Says if it still asks, what went wrong
/// according to the question, and what is said over the page.
fn pressed(button: &str, event: &str) -> Option<Value> {
    let scenario = r"async kit => {
        // As askamastar's body does with the error that comes in an event.
        document.addEventListener('datastar-fetch', ({detail}) => detail.type == 'datastar-failed' && (detail.type = 'error'), true);
        window.fetch = async () => new Response(EVENT, {headers: {'content-type': 'text/event-stream'}});
        const wait = async until => { for (let i = 0; i < 200 && !until(); i++) await kit.settle(); };
        const asks = document.getElementById('kit-confirm');
        const yes = asks.querySelectorAll('button')[1];
        await wait(() => yes.disabled);
        document.getElementById(BUTTON).click();
        await wait(() => asks.open && !yes.disabled);
        if (asks.open) yes.click();
        await wait(() => false);
        const wrong = document.getElementById('kit-confirm-error');
        const said = document.getElementById('flash').firstElementChild;
        return [asks.open, wrong.hidden ? null : wrong.textContent, said && [said.className, said.textContent]];
    }"
    .replace("EVENT", &json!(event).to_string())
    .replace("BUTTON", &json!(button).to_string());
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
fn an_action_that_asked_nothing_says_what_it_did_or_why_not() {
    let failed = "event: datastar-failed\ndata: status 409\ndata: text <b> is away\n\n";
    let said = "event: datastar-said\ndata: text Saved.\n\n";
    let (Some(failed), Some(said)) = (pressed("save", failed), pressed("save", said)) else {
        return;
    };
    assert_eq!(failed, json!([false, null, ["toast bad", "<b> is away"]]));
    assert_eq!(said, json!([false, null, ["toast brief", "Saved."]]));
}
