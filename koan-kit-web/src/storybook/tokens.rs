//! The theme's tokens as `tokens.css` states them, so the foundations page shows the values in force and the contrast
//! they reach.

const CSS: &str = include_str!("../../tokens.css");

/// A colour, in each scheme.
pub struct Colour {
    /// Its name: `muted`, for `--muted` and Tailwind's `text-muted`.
    pub name: &'static str,
    /// What it is for.
    pub purpose: &'static str,
    /// On the dark ground, then on the light.
    pub values: [Value; 2],
}

/// A colour's value in one scheme.
pub struct Value {
    /// As the stylesheet writes it: `#919191`.
    pub hex: &'static str,
    /// Its contrast on the page's ground and on a panel's, for a colour text is drawn in.
    pub contrast: Option<[f64; 2]>,
}

impl Value {
    /// The lesser contrast, as the page writes it: `4.6:1`. Cut rather than rounded, so a value short of a threshold
    /// never reads as reaching it.
    pub fn least(&self) -> Option<String> {
        self.contrast
            .map(|[ground, panel]| format!("{:.1}:1", (ground.min(panel) * 10.0).floor() / 10.0))
    }
}

/// The colours in the order the page shows them: the name, whether text is drawn in it, and what it is for.
const COLOURS: &[(&str, bool, &str)] = &[
    ("bg", false, "The page's ground."),
    (
        "surface",
        false,
        "A panel, a code value, a picture's empty square.",
    ),
    ("rule", false, "Hairlines between regions."),
    (
        "hover",
        false,
        "Under the pointer, at a part of its strength.",
    ),
    ("ink", true, "Text."),
    (
        "strong",
        true,
        "Headings, and the value a reader must not miss.",
    ),
    (
        "muted",
        true,
        "Secondary text, and a checkbox's or a button's outline.",
    ),
    (
        "brand",
        true,
        "The app's accent: links, the primary button, focus. Each app sets its own.",
    ),
    ("ok", true, "A status that is fine, the same in every app."),
    ("warn", true, "Needs attention but works."),
    ("bad", true, "Failed, refused, or destructive."),
];

/// Every colour in both schemes.
pub fn colours() -> Vec<Colour> {
    let (dark, light) = CSS
        .split_once("@media (prefers-color-scheme: light)")
        .expect("tokens.css states the light scheme after the dark");
    let schemes = [dark, light];
    COLOURS
        .iter()
        .map(|&(name, text, purpose)| Colour {
            name,
            purpose,
            values: schemes.map(|css| {
                let hex = declared(css, name);
                Value {
                    hex,
                    contrast: text.then(|| {
                        ["bg", "surface"].map(|ground| contrast(hex, declared(css, ground)))
                    }),
                }
            }),
        })
        .collect()
}

/// A step of the type scale.
pub struct Role {
    /// Its name: `meta`, for Tailwind's `text-meta`.
    pub name: &'static str,
    /// Its size.
    pub size: &'static str,
    /// The classes that draw it as the theme does.
    pub classes: &'static str,
    /// What it is for.
    pub purpose: &'static str,
}

/// The type scale, largest first.
pub fn roles() -> Vec<Role> {
    [
        (
            "display",
            "text-display font-thin text-strong",
            "The one largest thing on a site, such as its name.",
        ),
        (
            "title",
            "text-title font-extralight text-strong",
            "A page's title.",
        ),
        (
            "title-sm",
            "text-title-sm font-extralight text-strong",
            "A sheet's title, and the wordmark.",
        ),
        (
            "input",
            "text-input",
            "What is typed. iOS zooms into anything smaller.",
        ),
        (
            "body",
            "text-body",
            "The text of a page, a section's heading, a field's label.",
        ),
        ("control", "text-control", "A notice, a tab, a pill."),
        (
            "meta",
            "text-meta text-muted",
            "Secondary text, counts, a button's label.",
        ),
        ("fine", "text-fine text-muted", "Hints and fine print."),
    ]
    .map(|(name, classes, purpose)| Role {
        name,
        size: value(CSS, &format!("--text-{name}: ")),
        classes,
        purpose,
    })
    .into()
}

/// A measure the controls and containers are built to.
pub struct Measure {
    /// The custom property.
    pub name: &'static str,
    /// Its value.
    pub value: &'static str,
    /// What it sets.
    pub purpose: &'static str,
}

/// The measures an app lays out against.
pub fn measures() -> Vec<Measure> {
    [
        (
            "--control-height",
            "A field, a select and every weight of button but the link.",
        ),
        (
            "--control-height-compact",
            "The same at the compact size, for a row or a toolbar.",
        ),
        ("--container-form", "A form's width: max-w-form."),
        (
            "--container-panel",
            "A sheet's width away from a phone: max-w-panel.",
        ),
    ]
    .map(|(name, purpose)| Measure {
        name,
        value: value(CSS, &format!("{name}: ")),
        purpose,
    })
    .into()
}

fn declared(css: &'static str, name: &str) -> &'static str {
    value(css, &format!(" --{name}: "))
}

/// The value of the first declaration in `css` written `opening`.
fn value(css: &'static str, opening: &str) -> &'static str {
    css.split_once(opening)
        .and_then(|(_, rest)| rest.split_once(';'))
        .map_or_else(
            || panic!("tokens.css declares {opening:?}"),
            |(value, _)| value,
        )
}

/// WCAG's contrast between two `#rrggbb` colours.
fn contrast(one: &str, other: &str) -> f64 {
    let (one, other) = (luminance(one), luminance(other));
    (one.max(other) + 0.05) / (one.min(other) + 0.05)
}

fn luminance(hex: &str) -> f64 {
    let channel = |at: usize| {
        let byte = u8::from_str_radix(&hex[at..at + 2], 16)
            .unwrap_or_else(|_| panic!("{hex} is written #rrggbb"));
        let part = f64::from(byte) / 255.0;
        if part <= 0.04045 {
            part / 12.92
        } else {
            ((part + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(1) + 0.7152 * channel(3) + 0.0722 * channel(5)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_reaches_aa_on_the_ground_and_on_a_panel_in_both_schemes() {
        for colour in colours() {
            for value in &colour.values {
                for ratio in value.contrast.into_iter().flatten() {
                    assert!(
                        ratio >= 4.5,
                        "--{} at {} is {ratio:.2}:1",
                        colour.name,
                        value.hex
                    );
                }
            }
        }
    }

    #[test]
    fn text_reaches_aaa_where_more_contrast_is_asked_for() {
        let (base, more) = CSS
            .split_once("@media (prefers-contrast: more) {")
            .expect("tokens.css raises its contrast when asked");
        let (dark, light) = more
            .split_once("@media (prefers-contrast: more) and (prefers-color-scheme: light) {")
            .expect("and on the light ground");
        let (base_dark, base_light) = base
            .split_once("@media (prefers-color-scheme: light)")
            .expect("the light scheme follows the dark");
        for (raised, scheme) in [(dark, base_dark), (light, base_light)] {
            let held = |name: &str| {
                let css = if raised.contains(&format!(" --{name}: ")) {
                    raised
                } else {
                    scheme
                };
                declared(css, name)
            };
            for &(name, _, _) in COLOURS.iter().filter(|(_, text, _)| *text) {
                for ground in ["bg", "surface"] {
                    let ratio = contrast(held(name), held(ground));
                    assert!(ratio >= 7.0, "--{name} on --{ground} is {ratio:.2}:1");
                }
            }
        }
    }

    #[test]
    fn contrast_is_wcags() {
        assert!((contrast("#000000", "#ffffff") - 21.0).abs() < 0.001);
        assert!((contrast("#777777", "#ffffff") - 4.48).abs() < 0.01);
    }
}
