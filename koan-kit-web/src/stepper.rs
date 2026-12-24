//! A number moved a step at a time: [`Stepper`].

use askama::Template;

use crate::arg::Text;
use crate::attrs::{Attrs, component};
use crate::field::Input;
use crate::icon;

/// Disables each button at its end of the range. Run as the page starts and whenever the number changes.
const ENDS: &str = "(([less, more], i) => (less.disabled = i.disabled || i.min != '' && i.value != '' && +i.value <= +i.min, \
    more.disabled = i.disabled || i.max != '' && i.value != '' && +i.value >= +i.max))\
    (el.querySelectorAll('button'), el.querySelector('input'))";

/// Steps the number the way the button pressed goes, and says so as typing would.
const STEP: &str = "(b => b && (i => (b.dataset.step == 'less' ? i.stepDown() : i.stepUp(), \
    i.dispatchEvent(new Event('input', {bubbles: true})), i.dispatchEvent(new Event('change', {bubbles: true}))))\
    (el.querySelector('input')))(evt.target.closest('[data-step]'))";

/// A number between two buttons that step it:
/// `kit::Stepper::new(kit::Input::number("slots").value(4).min(0).max(20).label("upload slots"), "fewer", "more")`.
///
/// The number can be typed as well. Each button moves it by the input's [`step`](Input::step) and is disabled at its end
/// of the range. In a form it goes in a [`Field::custom`](crate::Field::custom), which labels it.
#[must_use = "a stepper draws nothing until it is rendered"]
#[derive(Clone, Debug, Template)]
#[template(path = "stepper.html")]
pub struct Stepper<'a> {
    input: Input<'a>,
    less: Text<'a>,
    more: Text<'a>,
    attrs: Attrs<'a>,
}

impl<'a> Stepper<'a> {
    /// A stepper over `input`, a number, its buttons named `less` and `more` for a screen reader.
    pub fn new(input: Input<'a>, less: impl Into<Text<'a>>, more: impl Into<Text<'a>>) -> Self {
        Self {
            input: input.short().compact(),
            less: less.into(),
            more: more.into(),
            attrs: Attrs::default(),
        }
    }
}

component!(Stepper);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flat::Flat as _;

    #[test]
    fn a_stepper_names_its_buttons_and_holds_the_number() {
        let html = Stepper::new(
            Input::number("slots")
                .value("4")
                .min(0)
                .max(20)
                .label("upload slots"),
            "fewer",
            "more",
        )
        .flat();
        assert!(html.starts_with("<span class=\"stepper\""), "{html}");
        assert!(
            html.contains("data-step=\"less\" aria-label=\"fewer\"")
                && html.contains("data-step=\"more\" aria-label=\"more\""),
            "{html}"
        );
        assert!(
            html.contains("class=\"compact short\" value=\"4\" min=\"0\" max=\"20\""),
            "{html}"
        );
    }
}
