//! A selection's own script run in a browser: what it does depends on which boxes the page holds, and when.

mod page;

use askama::Template;
use koan_kit_web as kit;
use serde_json::json;

#[derive(Template)]
#[template(
    ext = "html",
    source = r#"{% filter kit::wrap(kit::Selection::new("albums", "path").total(9)) %}
{{ kit::Selection::select_all("all") }}
<ul id="rows"><li>{{ kit::Check::new("path", "One").value("1") }}</li><li>{{ kit::Check::new("path", "Two").value("2") }}</li></ul>
{{ kit::SelectionCount::new("{} album", "{} albums") }}
{% endfilter %}"#
)]
struct Albums;

/// Presses "all" when `all`, adds a third row, and then unticks it, saying at each step which rows are ticked, whether
/// "all" is, and what the count reads.
fn a_row_arrives(all: bool) -> Option<serde_json::Value> {
    let scenario = r"async kit => {
        const form = document.getElementById('albums');
        kit.init(form, 'data-init');
        const change = box => Function('el', 'evt', form.getAttribute('data-on:change'))(form, {target: box});
        const press = box => { box.checked = !box.checked; change(box); };
        const now = () => [
            [...form.elements].filter(box => box.name == 'path').map(box => box.checked),
            form.elements.namedItem('all').checked,
            form.querySelector('[data-kit-count]').textContent,
        ];
        if (ALL) press(form.elements.namedItem('all'));
        const row = document.querySelector('#rows li').cloneNode(true);
        row.querySelector('input').checked = false;
        document.getElementById('rows').append(row);
        await kit.settle();
        await kit.frames(20);
        const arrived = now();
        press(row.querySelector('input'));
        return [arrived, now()];
    }"
    .replace("ALL", if all { "true" } else { "false" });
    page::run(&Albums.render().unwrap(), &scenario)
}

#[test]
fn a_row_that_arrives_while_all_are_ticked_is_ticked() {
    let Some(seen) = a_row_arrives(true) else {
        return;
    };
    assert_eq!(seen[0], json!([[true, true, true], true, "9 albums"]));
    assert_eq!(
        seen[1],
        json!([[true, true, false], false, "2 albums"]),
        "unticking it is still a choice of the rest"
    );
}

#[test]
fn a_row_that_arrives_otherwise_is_not() {
    let Some(seen) = a_row_arrives(false) else {
        return;
    };
    assert_eq!(seen[0], json!([[false, false, false], false, "0 albums"]));
    assert_eq!(seen[1], json!([[false, false, true], false, "1 album"]));
}
