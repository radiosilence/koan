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
<p id="codes"></p>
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

/// What is last in the head of the sheet that is open.
const ANSWER: &str = "dialog[open] > header button:last-child";

/// Presses `button`, and the sheet's answer if one opens, with every request answered by `event`. Says if the sheet is still
/// open, what went wrong according to it, and what is said over the page.
fn pressed(button: &str, event: &str) -> Option<Value> {
    then_pressed(button, &[(ANSWER, event)])
}

/// The same, with each of `then` pressed in the sheet in its turn and answered by the event beside it.
fn then_pressed(button: &str, then: &[(&str, &str)]) -> Option<Value> {
    let scenario = r"async (kit, wait) => {
        // As askamastar's body does with the error that comes in an event.
        document.addEventListener('datastar-fetch', ({detail}) => detail.type == 'datastar-failed' && (detail.type = 'error'), true);
        const then = THEN;
        let answer = then[0][1];
        window.fetch = async () => new Response(answer, {headers: {'content-type': 'text/event-stream'}});
        document.getElementById(BUTTON).click();
        await wait(() => document.querySelector(then[0][0])?.disabled === false);
        const sheet = document.querySelector('dialog[open]');
        for (const [inside, event] of then) {
            answer = event;
            document.querySelector(inside)?.click();
            await wait(() => false);
        }
        const wrong = sheet?.querySelector(':scope > .notice:not([hidden])')?.textContent ?? null;
        const said = document.getElementById('flash').firstElementChild;
        return [!!sheet?.open, wrong, said && [said.className, said.textContent]];
    }"
    .replace("THEN", &json!(then).to_string())
    .replace("BUTTON", &json!(button).to_string());
    run(&scenario)
}

/// Runs `scenario` on the page once Datastar has begun, with a function that waits until something is so.
fn run(scenario: &str) -> Option<Value> {
    let scenario = r"async kit => {
        const wait = async until => { for (let i = 0; i < 200 && !until(); i++) await kit.settle(); };
        // The question's yes waits to be asked.
        await wait(() => document.querySelector('#kit-confirm > header button:last-child').disabled);
        return (SCENARIO)(kit, wait);
    }"
    .replace("SCENARIO", scenario);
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

/// A view is what was done, such as codes that are shown once. What it puts in the sheet is not.
#[test]
fn a_question_closes_when_its_answer_is_put_on_the_page() {
    let view = "event: datastar-patch-elements\ndata: elements <p id=\"codes\">1234</p>\n\n";
    let wrong = "event: datastar-patch-elements\ndata: elements <p id=\"kit-confirm-error\" class=\"notice bad\">Not now.</p>\n\n";
    for (answer, expected) in [
        (view, json!([false, null, null])),
        (wrong, json!([true, "Not now.", null])),
    ] {
        let Some(seen) = pressed("ban", answer) else {
            return;
        };
        assert_eq!(seen, expected);
    }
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
    for inside in [ANSWER, "#look"] {
        let Some(seen) = then_pressed("add", &[(inside, failed)]) else {
            return;
        };
        assert_eq!(seen, json!([true, "<b> is no link", null]), "{inside}");
    }
}

/// Only what is in its head is what it was opened for.
#[test]
fn a_sheet_stays_for_a_button_of_its_body() {
    let went = "event: datastar-go\ndata: to /\n\n";
    let Some(seen) = then_pressed("add", &[("#look", went)]) else {
        return;
    };
    assert_eq!(seen, json!([true, null, null]));
}

#[test]
fn what_went_wrong_in_a_sheet_goes_as_something_else_is_asked() {
    let failed = "event: datastar-failed\ndata: status 422\ndata: text That is no link.\n\n";
    let went = "event: datastar-go\ndata: to /\n\n";
    let Some(seen) = then_pressed("add", &[(ANSWER, failed), ("#look", went)]) else {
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

/// A page that is followed has the mark of a stream on its `<body>`, which the event names.
#[test]
fn a_page_stays_and_says_so_where_nothing_answers_a_link() {
    let gone = json!(["toast bad", "It is gone."]);
    for (has_words, cancelable, expected) in [
        (true, true, json!([false, gone])),
        // Where the browser cannot stay, it leaves, and there is nobody to tell.
        (true, false, json!([true, null])),
        (false, true, json!([true, null])),
    ] {
        let scenario = r"async (kit, wait) => {
            document.body.dataset.reopenUrl = '/';
            HAS_WORDS || delete document.getElementById('flash-failures').dataset.unreachable;
            const detail = {type: 'datastar-unreached', el: document.body, argsRaw: {to: 'https://example.com/'}};
            const leaves = document.dispatchEvent(new CustomEvent('datastar-fetch', {cancelable: CANCELABLE, detail}));
            await wait(() => false);
            const said = document.getElementById('flash').firstElementChild;
            return [leaves, said && [said.className, said.textContent]];
        }"
        .replace("HAS_WORDS", &has_words.to_string())
        .replace("CANCELABLE", &cancelable.to_string());
        let Some(seen) = run(&scenario) else {
            return;
        };
        assert_eq!(seen, expected);
    }
}

/// The signal of the button that was pressed is let go as the answer takes its place, and takes nothing off that one.
#[test]
fn a_button_answered_as_busy_and_disabled_is_both() {
    let answer = kit::Button::bordered("saved")
        .busy(true)
        .disabled(true)
        .id("save");
    let scenario = r"async (kit, wait) => {
        window.fetch = async () => new Response(ANSWER, {headers: {'content-type': 'text/event-stream'}});
        const save = document.getElementById('save');
        save.click();
        await wait(() => save.textContent == 'saved');
        await wait(() => false);
        return [save.textContent, save.disabled, save.className];
    }"
    .replace(
        "ANSWER",
        &json!(format!(
            "event: datastar-patch-elements\ndata: elements {answer}\n\n"
        ))
        .to_string(),
    );
    let Some(seen) = run(&scenario) else {
        return;
    };
    assert_eq!(seen, json!(["saved", true, "busy"]));
}
