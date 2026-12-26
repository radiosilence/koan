//! How each glyph answers a press (`motion.css`), as koan-kit's `Gesture::of` gives them.

/// The motion of the glyph `name`, as `motion.css` names it. `None` for the ensō, which is drawn turning already, for a
/// score's stars, which nobody presses, and for a
/// name with no motion given, which a test refuses.
pub(super) fn of(name: &str) -> Option<&'static str> {
    Some(match name {
        "add-to-queue" | "cloud-kept" | "disk" | "disk-away" | "disk-saved" | "download"
        | "organize" | "paste" | "playlist" | "save" => "drop",
        "airplay" | "cloud" | "export" => "lift",
        "arrow-up" | "chevron-up" | "volume-high" => "up",
        "arrow-down" | "chevron-down" | "volume-low" => "down",
        "arrow-right" | "chevron-right" | "next" | "skip-forward" => "right",
        "chevron-left" | "previous" | "sidebar" | "skip-back" => "left",
        "envelope" | "open-external" => "out",
        "full-screen" | "leave-full-screen" | "pause" | "picture-in-picture" | "pin"
        | "pin-filled" | "play" | "play-mark" | "play-pause" | "plus" | "scope" | "select"
        | "select-all" | "selecting" => "pop",
        "close" | "cloud-off" | "cut" | "error" | "minus" | "remove" | "trash" => "wipe",
        "dice" | "pending" | "repeat" | "repeat-one" | "rescan" | "rescan-all" | "sync" => "turn",
        "undo" => "undo",
        "redo" => "redo",
        "play-next" => "next",
        "check" => "tick",
        "heart" | "heart-filled" => "heart",
        "account" | "album" | "alert" | "appearance" | "artist" | "bell" | "cable"
        | "chevron-up-down" | "clock" | "cloud-error" | "copy" | "devices" | "display"
        | "drive" | "extensions" | "filter" | "folder" | "folder-unknown" | "headphones"
        | "history" | "info" | "keyboard" | "laptop" | "library" | "link" | "list" | "lyrics"
        | "more" | "muted" | "people" | "phone" | "renderer" | "search" | "server" | "settings"
        | "shuffle" | "sleep" | "sleep-set" | "sort" | "speaker" | "television" | "track"
        | "tuning" | "unknown-album" | "volume" | "warning" | "wifi" | "wifi-blocked"
        | "wifi-off" => "wiggle",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_glyph_has_a_motion_the_stylesheet_draws() {
        let css = include_str!("../../motion.css");
        for glyph in crate::icon::ALL {
            match of(glyph.name) {
                None => assert!(
                    glyph.name == "enso" || glyph.name.starts_with("star"),
                    "{} has no motion",
                    glyph.name
                ),
                Some(motion) => assert!(
                    css.contains(&format!("[data-motion=\"{motion}\"]")),
                    "motion.css has no {motion}"
                ),
            }
        }
    }
}
