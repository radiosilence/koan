//! What the download cache keeps, read from the limit as the core reads it,
//! and turning a typed limit into one.

use koan_core::config::{DOWNLOAD_AHEAD_ALL, DOWNLOAD_AHEAD_DEFAULT};

/// How much of what is downloaded to play the cache keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keeping {
    Limited,
    Unlimited,
    /// Only what plays next.
    Off,
}

impl Keeping {
    pub const ALL: [Keeping; 3] = [Keeping::Limited, Keeping::Unlimited, Keeping::Off];

    pub fn label(self) -> &'static str {
        match self {
            Keeping::Limited => "Up to a limit",
            Keeping::Unlimited => "Without limit",
            Keeping::Off => "Only what plays next",
        }
    }

    /// No limit set is no limit, and a limit of nothing is no cache.
    pub fn of(limit: &str) -> Keeping {
        if limit.is_empty() {
            Keeping::Unlimited
        } else if koan_runtime::size_in_bytes(limit.to_owned()) == Some(0) {
            Keeping::Off
        } else {
            Keeping::Limited
        }
    }
}

const GIB: f64 = 1_073_741_824.0;

/// The limit in gigabytes, however it was written in the config, to two
/// places at most.
pub fn limit_gb(limit: &str) -> String {
    match koan_runtime::size_in_bytes(limit.to_owned()) {
        Some(bytes) if bytes > 0 => places(bytes as f64 / GIB),
        _ => String::new(),
    }
}

fn places(value: f64) -> String {
    let shown = format!("{value:.2}");
    shown.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// A typed limit in gigabytes as the config writes it ("50GB"), or why it
/// is not one. `None` for nothing typed.
pub fn parse_limit(typed: &str) -> Option<Result<String, &'static str>> {
    let typed = typed.trim().replace(',', ".");
    if typed.is_empty() {
        return None;
    }
    // Two places, as the limit is written: less would round to no cache.
    match typed.parse::<f64>() {
        Ok(gb) if gb.is_finite() && gb >= 0.01 => Some(Ok(format!("{}GB", places(gb)))),
        _ => Some(Err("A limit is a number of gigabytes, such as 50.")),
    }
}

/// Whether setting `limit` deletes downloads, so it asks first: only when
/// it comes down below what is stored and below the limit set now.
pub fn lowers(limit: &str, current: &str, stored: u64) -> bool {
    let Some(bytes) = koan_runtime::size_in_bytes(limit.to_owned()) else {
        return false;
    };
    let now = match Keeping::of(current) {
        Keeping::Unlimited => None,
        _ => koan_runtime::size_in_bytes(current.to_owned()),
    };
    bytes < stored && now.is_none_or(|now| bytes < now)
}

/// Download ahead's stops along its slider, the whole queue last. Unset
/// counts as the default's stop; a number set by hand between two stops is a
/// stop of its own.
pub fn ahead_stops(set: Option<u32>) -> Vec<u32> {
    let mut stops = vec![0, 1, 2, 3, 5, 10, 25, 50, 100, 250, DOWNLOAD_AHEAD_ALL];
    if let Some(n) = set.filter(|n| !stops.contains(n)) {
        let at = stops.partition_point(|s| *s < n);
        stops.insert(at, n);
    }
    stops
}

/// Where `set` sits among `stops`.
pub fn ahead_stop(stops: &[u32], set: Option<u32>) -> usize {
    let n = set.unwrap_or(DOWNLOAD_AHEAD_DEFAULT);
    stops.iter().position(|s| *s == n).unwrap_or(0)
}

/// A download-ahead value in words, for its row.
pub fn ahead_label(n: u32) -> String {
    match n {
        0 => "Playing track only".into(),
        1 => "1 track".into(),
        DOWNLOAD_AHEAD_ALL => "Whole queue".into(),
        n => format!("{n} tracks"),
    }
}

/// The note under the downloads section.
pub fn downloads_note(ahead: u32, keeping: Keeping) -> String {
    let mut lines = Vec::new();
    if ahead == 0 {
        lines.push(
            "Nothing plays gaplessly, and each track waits for its download before it starts.",
        );
    }
    match keeping {
        Keeping::Off => lines.push("Tracks are deleted once played. What you pin and favourite records stay."),
        Keeping::Limited => lines.push("Past the limit, the tracks played longest ago are deleted first. What you pin and favourite records stay."),
        Keeping::Unlimited => {}
    }
    lines.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_limit_as_the_core_does() {
        assert_eq!(Keeping::of(""), Keeping::Unlimited);
        assert_eq!(Keeping::of("0"), Keeping::Off);
        assert_eq!(Keeping::of("50GB"), Keeping::Limited);
        assert_eq!(limit_gb("50GB"), "50");
        assert_eq!(limit_gb("512MB"), "0.5");
        assert_eq!(limit_gb(""), "");
    }

    #[test]
    fn parses_a_typed_limit() {
        assert_eq!(parse_limit("  "), None);
        assert_eq!(parse_limit("50"), Some(Ok("50GB".into())));
        assert_eq!(parse_limit("2,5"), Some(Ok("2.5GB".into())));
        assert!(parse_limit("0.001").unwrap().is_err());
        assert!(parse_limit("lots").unwrap().is_err());
    }

    #[test]
    fn asks_only_when_downloads_go() {
        let gb = 1 << 30;
        // Down below what is stored, from no limit: asks.
        assert!(lowers("10GB", "", 20 * gb));
        // Below what is stored but above the limit set now: nothing new goes.
        assert!(!lowers("10GB", "5GB", 20 * gb));
        // Above what is stored: nothing goes.
        assert!(!lowers("50GB", "", 20 * gb));
        assert!(lowers("1GB", "5GB", 20 * gb));
    }

    #[test]
    fn stops_download_ahead() {
        let stops = ahead_stops(None);
        assert_eq!(stops.first(), Some(&0));
        assert_eq!(stops.last(), Some(&DOWNLOAD_AHEAD_ALL));
        assert_eq!(stops[ahead_stop(&stops, None)], DOWNLOAD_AHEAD_DEFAULT);
        let by_hand = ahead_stops(Some(7));
        assert_eq!(by_hand[ahead_stop(&by_hand, Some(7))], 7);
        assert!(by_hand.is_sorted());
        assert_eq!(ahead_label(DOWNLOAD_AHEAD_ALL), "Whole queue");
    }
}
