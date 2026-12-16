//! Figures as people read them: sizes and the time a transfer has left.

/// A size in bytes, in the largest unit that keeps it above one, as
/// Foundation's file-size style writes it (decimal units).
pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    if n < 1000 {
        return format!("{n} {}", if n == 1 { "byte" } else { "bytes" });
    }
    let mut value = n as f64;
    let mut unit = 0;
    // Past 999.5 the next unit up, so nothing reads "1000 MB".
    while value >= 999.5 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    let shown = if value >= 100.0 {
        format!("{value:.0}")
    } else if value >= 10.0 {
        format!("{value:.1}")
    } else {
        format!("{value:.2}")
    };
    let shown = if shown.contains('.') {
        shown.trim_end_matches('0').trim_end_matches('.')
    } else {
        &shown
    };
    format!("{shown} {}", UNITS[unit])
}

/// How long `left` bytes take at `rate` a second, said roughly: "40 s",
/// "12 min", "1 h 20 min". `None` while nothing is arriving.
pub fn eta(left: u64, rate: u64) -> Option<String> {
    if rate == 0 {
        return None;
    }
    let secs = left.div_ceil(rate);
    Some(match secs {
        0..60 => format!("{secs} s"),
        60..3600 => format!("{} min", secs.div_ceil(60)),
        _ => match (secs / 3600, (secs % 3600) / 60) {
            (h, 0) => format!("{h} h"),
            (h, m) => format!("{h} h {m} min"),
        },
    })
}
