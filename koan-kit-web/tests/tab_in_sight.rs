//! A row of tabs that scrolls, laid out in a browser by the kit's own rules.

mod page;

use koan_kit_web::{Tab, Tabs};
use serde_json::json;

/// What Tailwind gives the row from the `@apply` that a browser drops, with every tab as wide as the next.
const LAYOUT: &str = ".tabs { display: flex; gap: 20px; width: 400px; overflow-x: auto }
    .tab { flex: none; width: 60px }
    .tab.current { position: relative }
    .tab.current::before { position: absolute; inset-inline-end: 100% }";

/// The current tab is in sight with room beside it as the row is drawn and as another tab becomes the current one. A
/// row that has the whole of it in sight already stays where somebody scrolled it, and so does one whose current tab they scrolled
/// away from while the page is the same.
#[test]
fn the_current_tab_is_brought_in_where_it_is_out_of_sight() {
    let tabs = Tabs::new("pages")
        .scrolls()
        .tabs((0..12).map(|n| Tab::new(n.to_string(), format!("/{n}")).current(n == 8)));
    let markup = format!(
        "<style>{}</style><style>{LAYOUT}</style>{tabs}",
        include_str!("../kit.css")
    );
    let Some(seen) = page::run(
        &markup,
        r"async kit => {
            const row = document.querySelector('.tabs'), tabs = [...row.children];
            const turns = async () => { for (let i = 0; i < 20; i++) await kit.settle(); };
            // The page is laid out, and then the millisecond passes that the row has to move in: no frame of the
            // browser's own ends it here.
            const drawn = async () => {
                await turns();
                for (const moving of row.getAnimations({subtree: true})) moving.finish();
                await turns();
            };
            const beside = () => {
                const at = row.getBoundingClientRect(), tab = row.querySelector('.current').getBoundingClientRect();
                return Math.min(tab.left - at.left, at.right - tab.right) >= 30;
            };
            const show = async n => {
                row.querySelector('.current').classList.remove('current');
                tabs[n].classList.add('current');
                await drawn();
            };
            await drawn();
            const seen = {loaded: beside()};
            row.scrollLeft = 300;
            await drawn();
            await show(6);
            seen.in_sight = [beside(), row.scrollLeft];
            await show(2);
            seen.before_it = beside();
            tabs[5].style.width = '200px';
            row.scrollLeft = 160;
            await drawn();
            await show(5);
            seen.wide_and_partly_in_sight = [beside(), row.scrollLeft > 160];
            tabs[5].style.width = '';
            await show(2);
            row.scrollLeft = 500;
            tabs[2].append(' and more');
            await drawn();
            seen.scrolled_away = [beside(), row.scrollLeft];
            await show(5);
            seen.gone_back_to = beside();
            return seen;
        }",
    ) else {
        return;
    };
    assert_eq!(
        seen,
        json!({
            "loaded": true,
            "in_sight": [true, 300],
            "before_it": true,
            "wide_and_partly_in_sight": [true, true],
            "scrolled_away": [false, 500],
            "gone_back_to": true,
        })
    );
}
