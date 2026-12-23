//! The transfers' mover (`server_clock`'s script) run in a browser: a page holding the clock and a `Transfer` is
//! opened in headless Chromium, its frames stepped by the test (`page/page.js`), readings set through
//! `data-bytes`, `data-total`, `data-rate` and `data-at` as a page's script sets them, and what the meter and the
//! line drew checked here. The unit tests beside the script read its text, which a wrong condition worded the same
//! passes.
#![allow(
    clippy::cast_precision_loss,
    reason = "byte counts here are far below 2^52"
)]

mod page;

use koan_kit_web::{Transfer, Units};
use serde_json::Value;

const MB: u64 = 1 << 20;
const KB: u64 = 1 << 10;
/// When the first reading was taken; later ones are offsets from it.
const AT: i64 = 1_790_000_000_000;

/// Runs `scenario` on a page holding `transfers`.
fn run(transfers: &[Transfer<'_>], scenario: &str) -> Option<Value> {
    let transfers: String = transfers.iter().map(ToString::to_string).collect();
    let scenario = format!("(MB => KB => AT => ({scenario}))({MB})({KB})({AT})");
    page::run(&transfers, &scenario)
}

fn number(value: &Value) -> f64 {
    value
        .as_f64()
        .unwrap_or_else(|| panic!("not a number: {value}"))
}

fn numbers(value: &Value) -> Vec<f64> {
    value.as_array().unwrap().iter().map(number).collect()
}

fn mb(bytes: f64) -> String {
    format!("{:.3} MB", bytes / MB as f64)
}

/// Readings ten times a second claiming 4 MB/s while 1 MB/s arrives, as a page's script reports an upload's buffered
/// bytes: each one lands behind where the mover had carried the last, and the meter waits for it rather than jumping
/// back.
#[test]
fn readings_that_overstate_the_rate_never_move_the_meter_back() {
    let Some(seen) = run(
        &[Transfer::new(0_u64, 100 * MB).rate(4 * MB, AT).id("t")],
        r"async kit => {
            const t = kit.transfer('t'), values = [];
            for (let i = 1; i <= 30; i++) {
                await kit.frames(100, () => values.push(kit.value(t)));
                await kit.read(t, {bytes: Math.round(i * MB / 10), rate: 4 * MB, at: AT + i * 100});
                values.push(kit.value(t));
            }
            return values;
        }",
    ) else {
        return;
    };
    let values = numbers(&seen);
    assert_eq!(values.len(), 30 * 11);
    for (i, pair) in values.windows(2).enumerate() {
        assert!(
            pair[1] >= pair[0],
            "drawn {} after {} at sample {}",
            mb(pair[1]),
            mb(pair[0]),
            i + 1
        );
    }
    let last = values[values.len() - 1];
    assert!(
        last > 3.0 * MB as f64 && last <= 3.4 * MB as f64,
        "3 MB arrived, read last at 4 MB/s for 100ms: drawn {}",
        mb(last)
    );
}

/// 40 MB of 48.3 MB at 10 MB/s reaches the total within a second and stops there; a reading of 42 MB at 1 MB/s then
/// draws 42 MB at once and moves on from it, rather than staying at the total it was carried to.
#[test]
fn a_meter_at_the_total_draws_a_lower_reading_and_moves_on() {
    let total = 483 * MB / 10;
    let Some(seen) = run(
        &[Transfer::new(40 * MB, total).rate(10 * MB, AT).id("t")],
        r"async kit => {
            const t = kit.transfer('t');
            await kit.frames(1500);
            const clamped = kit.value(t);
            await kit.read(t, {bytes: 42 * MB, rate: MB, at: AT + 1500});
            const read = kit.value(t), line = kit.done(t);
            await kit.frames(500);
            return {clamped, read, line, later: kit.value(t)};
        }",
    ) else {
        return;
    };
    let clamped = number(&seen["clamped"]);
    assert!(
        (clamped - total as f64).abs() < 1.0,
        "carried to the total: {}",
        mb(clamped)
    );
    let read = number(&seen["read"]);
    assert!(
        (read - 42.0 * MB as f64).abs() < 0.01 * MB as f64,
        "the reading is drawn: {}",
        mb(read)
    );
    assert_eq!(seen["line"], "42.0 MB");
    let later = number(&seen["later"]);
    assert!(
        (later - 42.5 * MB as f64).abs() < 0.02 * MB as f64,
        "half a second on at 1 MB/s: {}",
        mb(later)
    );
}

/// 10 MB at 5 MB/s, carried to 15 MB in a second, then 12 MB at 100 KB/s: the meter holds at 15 MB through the
/// reading's window, two report intervals, and then draws what the reading says, 12 MB and two seconds at its rate,
/// not the old rate's overshoot.
#[test]
fn a_hold_lapses_with_the_readings_window() {
    let Some(seen) = run(
        &[Transfer::new(10 * MB, 100 * MB).rate(5 * MB, AT).id("t")],
        r"async kit => {
            const t = kit.transfer('t');
            await kit.frames(1000);
            const before = kit.value(t), read = kit.now(), values = [];
            await kit.read(t, {bytes: 12 * MB, rate: 100 * KB, at: AT + 1000});
            await kit.frames(2500, () => values.push([kit.now() - read, kit.value(t)]));
            return {before, values, line: kit.done(t)};
        }",
    ) else {
        return;
    };
    let before = number(&seen["before"]);
    assert!(
        (before - 15.0 * MB as f64).abs() < 0.01 * MB as f64,
        "a second at 5 MB/s: {}",
        mb(before)
    );
    let values = seen["values"].as_array().unwrap();
    for sample in values {
        let (since, value) = (number(&sample[0]), number(&sample[1]));
        if since < 2000.0 {
            assert!(
                value >= before,
                "{}ms into the window: {}",
                since,
                mb(value)
            );
        }
    }
    let last = number(&values[values.len() - 1][1]);
    let most = (12 * MB + 2 * 100 * KB) as f64;
    assert!(
        last >= 12.0 * MB as f64 && last <= most,
        "the window lapsed: drawn {}, at most {}",
        mb(last),
        mb(most)
    );
    assert_eq!(seen["line"], "12.2 MB");
}

/// A reading whose bytes went back, as a transfer that restarted sends, is drawn at once.
#[test]
fn bytes_that_go_back_draw_at_once() {
    let Some(seen) = run(
        &[Transfer::new(20 * MB, 100 * MB).rate(MB, AT).id("t")],
        r"async kit => {
            const t = kit.transfer('t');
            await kit.frames(500);
            const before = kit.value(t);
            await kit.read(t, {bytes: 5 * MB, at: AT + 500});
            return {before, after: kit.value(t), line: kit.done(t)};
        }",
    ) else {
        return;
    };
    assert!(number(&seen["before"]) > 20.0 * MB as f64);
    let after = number(&seen["after"]);
    assert!(
        (after - 5.0 * MB as f64).abs() < 0.02 * MB as f64,
        "{}",
        mb(after)
    );
    assert_eq!(seen["line"], "5.0 MB");
}

/// The mover writes sizes in the `data-base` the transfer carries: a transfer in steps of 1000 reads 50 000 000
/// bytes as 50.0 MB where one in the kit's own 1024s reads 47.7 MB, and takes the next unit as soon as a size rounds
/// to one of it.
#[test]
fn the_mover_counts_in_the_transfers_base() {
    let Some(seen) = run(
        &[
            Transfer::new(0_u64, 100_000_000_u64)
                .units(Units::Decimal)
                .id("decimal"),
            Transfer::new(0_u64, 100_000_000_u64).id("binary"),
        ],
        r"async kit => {
            const decimal = kit.transfer('decimal'), binary = kit.transfer('binary');
            const drawn = [kit.done(decimal)];
            await kit.read(decimal, {bytes: 50000000, at: 1});
            await kit.read(binary, {bytes: 50000000, at: 1});
            drawn.push(kit.done(decimal), kit.done(binary));
            await kit.read(decimal, {bytes: 999950, at: 2});
            drawn.push(kit.done(decimal));
            return drawn;
        }",
    ) else {
        return;
    };
    assert_eq!(
        seen,
        serde_json::json!(["0 B", "50.0 MB", "47.7 MB", "1.0 MB"])
    );
}

#[test]
fn a_transfer_says_what_it_waits_for_until_it_is_done() {
    let Some(seen) = run(
        &[Transfer::new(MB, 10 * MB)
            .rate(MB, AT)
            .still("next file")
            .id("t")],
        r"async kit => {
            const t = kit.transfer('t');
            const said = () => t.querySelector('[data-kit-rate]').textContent;
            const seen = [said()];
            await kit.read(t, {rate: 0, at: 0});
            seen.push(said());
            await kit.read(t, {bytes: 10 * MB});
            seen.push(said());
            return seen;
        }",
    ) else {
        return;
    };
    assert_eq!(seen, serde_json::json!(["1.0 MB/s", "next file", ""]));
}
