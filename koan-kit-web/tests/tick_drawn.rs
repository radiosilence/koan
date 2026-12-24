//! A tick drawn along its stroke, laid out in a browser by the kit's own rules.

mod page;

use koan_kit_web::{Button, icon};
use serde_json::json;

/// A toggle's tick is drawn while it is the glyph that shows, whichever of the two it is.
#[test]
fn a_toggles_tick_is_drawn_while_it_shows() {
    let toggle = |glyph, pressed, on| Button::quiet("done").icon_only(glyph).toggles(pressed, on);
    let markup = format!(
        "<style>{}</style>{}{}{}{}",
        include_str!("../motion.css"),
        toggle(icon::MINUS, icon::CHECK, true),
        toggle(icon::MINUS, icon::CHECK, false),
        toggle(icon::CHECK, icon::MINUS, false),
        toggle(icon::CHECK, icon::MINUS, true),
    );
    let Some(seen) = page::run(
        &markup,
        r#"async () => [...document.querySelectorAll('[data-motion="tick"]')].map(tick => {
            const {opacity} = getComputedStyle(tick);
            const {strokeDashoffset} = getComputedStyle(tick.querySelector('path'));
            return opacity === '1' && parseFloat(strokeDashoffset) === 0;
        })"#,
    ) else {
        return;
    };
    assert_eq!(
        seen,
        json!([true, false, true, false]),
        "pressed and not, where it shows while pressed; not and pressed, where it shows the rest of the time"
    );
}
