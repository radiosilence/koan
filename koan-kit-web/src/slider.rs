//! A value along a range: [`Slider`].

use askama::Template;

use crate::arg::{Amount, Flag, Text};
use crate::attrs::{Attrs, component};

/// Draws how far it is, and how far what it moves through has arrived, from the element's own numbers: a style set from
/// script, which the CSP allows and a `style` attribute it does not.
const FILL: &str = "(set => (set('--fill', el.value), 'reach' in el.dataset && set('--reach', el.dataset.reach)))\
    ((name, at) => el.style.setProperty(name, (+el.max > +el.min ? Math.min(1, Math.max(0, (at - el.min) / (el.max - el.min))) * 100 : 0) + '%'))";

/// A value along a range, such as a volume or a place in a recording: `kit::Slider::new("volume").value(70).max(100)`.
///
/// A hairline with the part done thicker in the accent, and a square thumb while it is in use, on a target 44 pixels
/// tall. With a [`reach`](Self::reach) the hairline is fainter past what has arrived, as a track still downloading is.
/// It is an `<input type="range">`, so it takes the arrow keys and sends its value with its form. A page's script that
/// moves it sets `value`, and the custom properties `--fill` and `--reach`, each a percentage of the range, with it.
#[must_use = "a slider draws nothing until it is rendered"]
#[derive(Clone, Debug, Template)]
#[template(path = "slider.html")]
pub struct Slider<'a> {
    label: Text<'a>,
    name: Text<'a>,
    min: Amount,
    max: Amount,
    value: Amount,
    step: Option<Amount>,
    stepless: bool,
    reach: Option<Amount>,
    disabled: bool,
    attrs: Attrs<'a>,
}

impl<'a> Slider<'a> {
    /// A slider from 0 to 100, at 0, named `label` for a screen reader.
    pub fn new(label: impl Into<Text<'a>>) -> Self {
        Self {
            label: label.into(),
            name: Text::default(),
            min: 0.into(),
            max: 100.into(),
            value: 0.into(),
            step: None,
            stepless: false,
            reach: None,
            disabled: false,
            attrs: Attrs::default(),
        }
    }

    /// The name its form sends it under.
    pub fn name(mut self, name: impl Into<Text<'a>>) -> Self {
        self.name = name.into();
        self
    }

    /// Where it stands as the page opens.
    pub fn value(mut self, value: impl Into<Amount>) -> Self {
        self.value = value.into();
        self
    }

    /// The least it goes to, 0 unless given.
    pub fn min(mut self, min: impl Into<Amount>) -> Self {
        self.min = min.into();
        self
    }

    /// The most it goes to, 100 unless given.
    pub fn max(mut self, max: impl Into<Amount>) -> Self {
        self.max = max.into();
        self
    }

    /// The steps it moves in, 1 unless given.
    pub fn step(mut self, step: impl Into<Amount>) -> Self {
        self.step = Some(step.into());
        self
    }

    /// Moves to any place rather than in steps, as through a recording (`step="any"`), where a step would round the
    /// place a script sets.
    pub fn stepless(mut self) -> Self {
        self.stepless = true;
        self
    }

    /// Laid over a picture or a video, or in a bar that is: on a veil of the ground, its track in the ink and heavier, so
    /// that it and what has arrived read on any picture.
    pub fn over(mut self) -> Self {
        self.attrs.add_class("over");
        self
    }

    /// How far what it moves through has arrived, in the slider's own terms: the seconds of a recording downloaded.
    pub fn reach(mut self, reach: impl Into<Amount>) -> Self {
        self.reach = Some(reach.into());
        self
    }

    /// Unavailable, and drawn so.
    pub fn disabled(mut self, on: impl Into<Flag>) -> Self {
        self.disabled = on.into().get();
        self
    }
}

component!(Slider);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flat::Flat as _;

    #[test]
    fn a_slider_is_a_range_with_its_bounds_before_its_value() {
        let html = Slider::new("position")
            .max(240)
            .step(0.1)
            .value(60)
            .reach(120)
            .flat();
        assert!(
            html.starts_with(
                "<input type=\"range\" class=\"slider\" aria-label=\"position\" min=\"0\" max=\"240\" step=\"0.1\" \
                 value=\"60\" data-reach=\"120\""
            ),
            "{html}"
        );
        let listening = Slider::new("volume")
            .datastar("on:input", "$volume = el.value")
            .flat();
        assert_eq!(listening.matches("data-on:input=").count(), 1);
        assert!(listening.contains("; $volume = el.value\""), "{listening}");
        assert!(
            !html.contains(concat!(" sty", "le=")),
            "the CSP refuses an inline style"
        );
        assert!(
            !Slider::new("volume").flat().contains("data-reach"),
            "all of it has arrived unless told"
        );
        let player = Slider::new("position").stepless().over().flat();
        assert!(
            player.contains("class=\"slider over\"") && player.contains("step=\"any\""),
            "{player}"
        );
    }
}
