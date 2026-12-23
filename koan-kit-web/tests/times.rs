//! What the page's localiser does with its times, run in a browser.

mod page;

use koan_kit_web::Time;
use serde_json::json;

/// 14:55 UTC on 27 November 2026.
const AT: i64 = 1_795_791_300_000;

/// A time is there as the page opens, another comes with something larger, and a morph puts the server's reading back and
/// moves an instant.
#[test]
fn a_time_is_in_the_readers_zone_however_it_came() {
    let drawn = |id: &'static str| Time::millis(AT).id(id).to_string();
    let markup = format!("{}<ul id=\"rows\"></ul>", drawn("first"));
    let scenario = r"async kit => {
        const at = AT;
        const local = at => new Intl.DateTimeFormat([], {dateStyle: 'medium', timeStyle: 'short'}).format(at);
        const text = id => document.getElementById(id).textContent;
        const seen = [text('first') == local(at)];
        document.getElementById('rows').innerHTML = `<li><p>ADDED</p></li>`;
        await kit.settle();
        seen.push(text('added') == local(at));
        const first = document.getElementById('first');
        first.textContent = '2026-11-27 14:55 UTC';
        await kit.settle();
        seen.push(text('first') == local(at));
        first.dataset.at = at + 3600000;
        await kit.settle();
        seen.push(text('first') == local(at + 3600000));
        return seen;
    }"
    .replace("AT;", &format!("{AT};"))
    .replace("ADDED", &drawn("added"));
    let Some(seen) = page::run(&markup, &scenario) else {
        return;
    };
    assert_eq!(seen, json!([true, true, true, true]));
}
