//! Controls, and a [`Field`]: a control with its label and a note under it.
//!
//! The controls are the kit's plain elements, [`Input`], [`Select`] and [`Textarea`], each usable alone (in a
//! [`Combo`], beside a button) or in a field. A field links its note to its control by `aria-describedby`, so a
//! screen reader reads the hint or the error with the control, and marks an error with `aria-invalid`.

use std::fmt;

use askama::Template;

use crate::arg::{Amount, AsText, Content, Flag, Markup, Text, address};
use crate::attrs::{Attrs, attribute, component};
use crate::button::Button;
use crate::choice::Check;
use crate::slot::Wrap;

/// What an [`Input`] takes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InputKind {
    /// A line of text.
    #[default]
    Text,
    /// A secret, hidden as it is typed.
    Password,
    /// An email address.
    Email,
    /// A URL.
    Url,
    /// Words to search for.
    Search,
    /// A telephone number.
    Tel,
    /// A number, between [`min`](Input::min) and [`max`](Input::max).
    Number,
    /// A date.
    Date,
    /// A time.
    Time,
    /// A date and a time, in the reader's zone.
    DateTime,
    /// A colour.
    Color,
    /// Files to upload.
    File,
    /// A value along a range. [`Slider`](crate::Slider) draws one with the part done filled.
    Range,
    /// A value the page carries but does not show.
    Hidden,
}

impl InputKind {
    fn attribute(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Password => "password",
            Self::Email => "email",
            Self::Url => "url",
            Self::Search => "search",
            Self::Tel => "tel",
            Self::Number => "number",
            Self::Date => "date",
            Self::Time => "time",
            Self::DateTime => "datetime-local",
            Self::Color => "color",
            Self::File => "file",
            Self::Range => "range",
            Self::Hidden => "hidden",
        }
    }
}

/// Validates a signal name a control binds, which becomes part of an attribute's value Datastar reads as a name.
pub(crate) fn signal_name(name: &'static str) -> &'static str {
    assert!(
        !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.')),
        "{name:?} is not a signal name"
    );
    name
}

/// The props every control shares.
#[derive(Clone, Debug, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a prop of its own, as HTML's boolean attributes are"
)]
struct Common<'a> {
    name: Text<'a>,
    label: Text<'a>,
    required: bool,
    disabled: bool,
    autofocus: bool,
    compact: bool,
    short: bool,
    inline: Inline,
    submits: bool,
    bind: Option<&'static str>,
    attrs: Attrs<'a>,
}

/// Whether a control is drawn as a box, or as the text it holds, edited in place.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Inline {
    /// A box, as every control is.
    #[default]
    Boxed,
    /// The text it holds, in the body's type.
    Text,
    /// The text it holds, in the page heading's type.
    Heading,
}

/// What a control that [`submits`](Input::submits) does on `change`.
const SUBMITS: &str = "el.form?.requestSubmit()";

impl Common<'_> {
    /// `name`, the state props, the binding and the aria the control's field gives it.
    fn write(
        &self,
        f: &mut fmt::Formatter<'_>,
        label: Option<&str>,
        note: Option<&str>,
        invalid: bool,
    ) -> fmt::Result {
        if let Some(name) = self.name.present() {
            attribute(f, "name", name)?;
        }
        if let Some(label) = self.label.present() {
            attribute(f, "aria-label", label)?;
        }
        // Named by the field's label alone, so the note it holds is read once, as the description, not as part of the
        // name too.
        if let Some(label) = label {
            attribute(f, "aria-labelledby", label)?;
        }
        if let Some(note) = note {
            attribute(f, "aria-describedby", note)?;
        }
        if invalid {
            f.write_str(" aria-invalid=\"true\"")?;
        }
        if let Some(signal) = self.bind {
            write!(f, " data-bind=\"{signal}\"")?;
        }
        if self.submits {
            write!(f, " data-on:change=\"{SUBMITS}\"")?;
        }
        for (on, flag) in [
            (self.required, " required"),
            (self.disabled, " disabled"),
            (self.autofocus, " autofocus"),
        ] {
            if on {
                f.write_str(flag)?;
            }
        }
        write!(f, "{}", self.attrs)
    }

    fn class(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let compact = if self.compact { " compact" } else { "" };
        let short = if self.short { " short" } else { "" };
        let inline = match self.inline {
            Inline::Boxed => "",
            Inline::Text => " in-place",
            Inline::Heading => " in-place heading",
        };
        let classes = format!("{compact}{short}{inline}{}", self.attrs.classes());
        if !classes.is_empty() {
            write!(f, " class=\"{}\"", classes.trim_start())?;
        }
        Ok(())
    }
}

/// The props every control takes, generated for each.
macro_rules! control {
    ($control:ident) => {
        impl<'a> $control<'a> {
            /// Its name for a screen reader, when no field's label names it: in a [`Combo`], or alone.
            pub fn label(mut self, label: impl Into<Text<'a>>) -> Self {
                self.common.label = label.into();
                self
            }

            /// Must be filled before its form sends.
            pub fn required(mut self) -> Self {
                self.common.required = true;
                self
            }

            /// Unavailable, and drawn so.
            pub fn disabled(mut self, on: impl Into<Flag>) -> Self {
                self.common.disabled = on.into().get();
                self
            }

            /// Focused when its page or dialog opens.
            pub fn autofocus(mut self) -> Self {
                self.common.autofocus = true;
                self
            }

            /// The compact size, `meta` type and tight padding, for a field in a row or a toolbar: as tall as a
            /// compact button beside it. A `compact` class on any container does the same for every control inside.
            pub fn compact(mut self) -> Self {
                self.common.compact = true;
                self
            }

            /// Sends its form when its value changes, as a filter's select or date does: `requestSubmit`, so the
            /// form's own submit handler and its checks run. [`Form::live`](crate::Form::live) is the form sending as
            /// the person types; this is one control sending when it is changed. A control that sends only on some
            /// values writes its own `on:change` with [`datastar`](Self::datastar) instead.
            pub fn submits(mut self) -> Self {
                self.common.submits = true;
                self
            }

            /// Two-way bound to the Datastar signal `signal`. A signal starting `_` stays on the page; any other is
            /// sent with every request.
            ///
            /// # Panics
            ///
            /// When `signal` is not letters, digits, `_` and `.`.
            pub fn bind(mut self, signal: &'static str) -> Self {
                self.common.bind = Some(signal_name(signal));
                self
            }

            /// The control's id.
            pub fn id(mut self, id: impl Into<Text<'a>>) -> Self {
                self.common.attrs.set_id(id.into());
                self
            }

            /// Classes from the app's stylesheet for where it sits; see [`Button::class`](crate::Button::class).
            pub fn class(mut self, class: &'static str) -> Self {
                self.common.attrs.add_class(class);
                self
            }

            /// A `data-{key}` attribute; see [`Button::data`](crate::Button::data).
            ///
            /// # Panics
            ///
            /// When `key` is not lowercase letters, digits and hyphens, or names a Datastar attribute.
            pub fn data(mut self, key: &'static str, value: impl Into<Text<'a>>) -> Self {
                self.common.attrs.add_data(key, value.into());
                self
            }

            /// Another attribute; see [`Button::attr`](crate::Button::attr).
            ///
            /// # Panics
            ///
            /// When `name` is not an attribute name, or has a way in of its own.
            pub fn attr(mut self, name: &'static str, value: impl Into<Text<'a>>) -> Self {
                self.common.attrs.add_attr(name, value.into());
                self
            }

            /// A Datastar attribute the kit does not write itself; see [`Button::datastar`](crate::Button::datastar).
            ///
            /// # Panics
            ///
            /// When `name` holds anything an attribute name cannot.
            pub fn datastar(mut self, name: &'static str, expression: &'static str) -> Self {
                self.common.attrs.add_datastar(name, expression);
                self
            }

            /// The control's markup.
            pub fn html(&self) -> askama_datastar::Html {
                askama_datastar::Html::trusted(self.to_string())
            }
        }

        impl fmt::Display for $control<'_> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                ControlView {
                    control: Drawn::$control(self),
                    label: None,
                    note: None,
                    invalid: false,
                }
                .render_into(f)
                .map_err(|_| fmt::Error)
            }
        }

        impl askama::filters::HtmlSafe for $control<'_> {}

        impl<'a> From<$control<'a>> for Control<'a> {
            fn from(control: $control<'a>) -> Self {
                Self::$control(control)
            }
        }

        impl From<$control<'_>> for Markup {
            fn from(control: $control<'_>) -> Self {
                Markup::kit(control.to_string())
            }
        }

        impl From<$control<'_>> for askama_datastar::Html {
            fn from(control: $control<'_>) -> Self {
                control.html()
            }
        }
    };
}

/// An `<input>`: `kit::Input::email("email").required()`.
#[must_use = "an input draws nothing until it is rendered"]
#[derive(Clone, Debug)]
pub struct Input<'a> {
    kind: InputKind,
    value: Text<'a>,
    placeholder: Text<'a>,
    autocomplete: Option<&'static str>,
    readonly: bool,
    bounds: [Option<Amount>; 3],
    common: Common<'a>,
}

impl<'a> Input<'a> {
    /// An input of `kind` named `name`.
    pub fn new(kind: InputKind, name: impl Into<Text<'a>>) -> Self {
        Self {
            kind,
            value: Text::default(),
            placeholder: Text::default(),
            autocomplete: None,
            readonly: false,
            bounds: [None; 3],
            common: Common {
                name: name.into(),
                ..Common::default()
            },
        }
    }

    /// A line of text.
    pub fn text(name: impl Into<Text<'a>>) -> Self {
        Self::new(InputKind::Text, name)
    }

    /// A secret, hidden as it is typed.
    pub fn password(name: impl Into<Text<'a>>) -> Self {
        Self::new(InputKind::Password, name)
    }

    /// An email address.
    pub fn email(name: impl Into<Text<'a>>) -> Self {
        Self::new(InputKind::Email, name)
    }

    /// A URL.
    pub fn url(name: impl Into<Text<'a>>) -> Self {
        Self::new(InputKind::Url, name)
    }

    /// Words to search for.
    pub fn search(name: impl Into<Text<'a>>) -> Self {
        Self::new(InputKind::Search, name)
    }

    /// A number.
    pub fn number(name: impl Into<Text<'a>>) -> Self {
        Self::new(InputKind::Number, name)
    }

    /// A value the page carries but does not show.
    pub fn hidden(name: impl Into<Text<'a>>, value: impl Into<Text<'a>>) -> Self {
        Self::new(InputKind::Hidden, name).value(value)
    }

    /// What it holds as the page opens: the value last saved, or what was sent and refused.
    pub fn value(mut self, value: impl Into<Text<'a>>) -> Self {
        self.value = value.into();
        self
    }

    /// An example of what goes in it, shown while it is empty.
    pub fn placeholder(mut self, placeholder: impl Into<Text<'a>>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    /// `placeholder` when none was given.
    pub(crate) fn or_placeholder(self, placeholder: &'static str) -> Self {
        if self.placeholder.is_empty() {
            self.placeholder(placeholder)
        } else {
            self
        }
    }

    /// What a browser may fill it with: `"username"`, `"current-password"`, `"one-time-code"`, `"off"`.
    pub fn autocomplete(mut self, token: &'static str) -> Self {
        self.autocomplete = Some(token);
        self
    }

    /// Shown but not edited.
    pub fn readonly(mut self) -> Self {
        self.readonly = true;
        self
    }

    /// The least a number, date or range takes.
    pub fn min(mut self, min: impl Into<Amount>) -> Self {
        self.bounds[0] = Some(min.into());
        self
    }

    /// The most a number, date or range takes.
    pub fn max(mut self, max: impl Into<Amount>) -> Self {
        self.bounds[1] = Some(max.into());
        self
    }

    /// The steps a number or range moves in.
    pub fn step(mut self, step: impl Into<Amount>) -> Self {
        self.bounds[2] = Some(step.into());
        self
    }

    /// As wide as a few digits, for a number such as a limit or a port, rather than the width of its row.
    pub fn short(mut self) -> Self {
        self.common.short = true;
        self
    }

    /// Edited in place: drawn as the text it holds, across its row, with a hairline under it while pointed at and the
    /// accent's while focused. For a value read far more often than changed, such as a title, saved as it is typed. It
    /// keeps the case it was typed in.
    pub fn inline(mut self) -> Self {
        self.common.inline = Inline::Text;
        self
    }

    /// [`inline`](Self::inline), in the type of the page's heading, for the page's title edited in place. The page
    /// still needs its heading for a screen reader, since a field's value is not one.
    pub fn heading(mut self) -> Self {
        self.common.inline = Inline::Heading;
        self
    }

    /// The name it is sent under.
    pub(crate) fn field_name(&self) -> &str {
        self.common.name.as_str()
    }

    fn write(
        &self,
        f: &mut fmt::Formatter<'_>,
        label: Option<&str>,
        note: Option<&str>,
        invalid: bool,
    ) -> fmt::Result {
        self.common.class(f)?;
        if let Some(value) = self.value.present() {
            attribute(f, "value", value)?;
        }
        if let Some(placeholder) = self.placeholder.present() {
            attribute(f, "placeholder", placeholder)?;
        }
        if let Some(token) = self.autocomplete {
            attribute(f, "autocomplete", token)?;
        }
        for (name, bound) in ["min", "max", "step"].into_iter().zip(self.bounds) {
            if let Some(bound) = bound {
                attribute(f, name, &bound.to_string())?;
            }
        }
        if self.readonly {
            f.write_str(" readonly")?;
        }
        self.common.write(f, label, note, invalid)
    }
}

control!(Input);

/// One of a [`Select`]'s options: its value, and what it says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice<'a> {
    value: Text<'a>,
    label: Text<'a>,
}

impl<'a> Choice<'a> {
    /// `value`, saying `label`.
    pub fn new(value: impl Into<Text<'a>>, label: impl Into<Text<'a>>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
        }
    }
}

/// A value that says itself.
impl<'a, T: AsText + ?Sized> From<&'a T> for Choice<'a> {
    fn from(value: &'a T) -> Self {
        Self::new(value, value)
    }
}

impl<'a, V: Into<Text<'a>>, L: Into<Text<'a>>> From<(V, L)> for Choice<'a> {
    fn from((value, label): (V, L)) -> Self {
        Self::new(value, label)
    }
}

impl<'a> From<&'a (String, String)> for Choice<'a> {
    fn from((value, label): &'a (String, String)) -> Self {
        Self::new(value, label)
    }
}

impl<'a, 'b: 'a> From<&'a (&'b str, &'b str)> for Choice<'a> {
    fn from((value, label): &'a (&'b str, &'b str)) -> Self {
        Self::new(*value, *label)
    }
}

/// A `<select>`: `kit::Select::new("region").options(regions).selected(region)`.
#[must_use = "a select draws nothing until it is rendered"]
#[derive(Clone, Debug)]
pub struct Select<'a> {
    choices: Vec<Choice<'a>>,
    selected: Text<'a>,
    common: Common<'a>,
}

impl<'a> Select<'a> {
    /// A select named `name`, with no options yet.
    pub fn new(name: impl Into<Text<'a>>) -> Self {
        Self {
            choices: Vec::new(),
            selected: Text::default(),
            common: Common {
                name: name.into(),
                ..Common::default()
            },
        }
    }

    /// One option, after those already given.
    pub fn option(mut self, value: impl Into<Text<'a>>, label: impl Into<Text<'a>>) -> Self {
        self.choices.push(Choice::new(value, label));
        self
    }

    /// Options, after those already given: `(value, label)` pairs, or values that say themselves.
    pub fn options<C: Into<Choice<'a>>>(mut self, choices: impl IntoIterator<Item = C>) -> Self {
        self.choices.extend(choices.into_iter().map(Into::into));
        self
    }

    /// The option chosen as the page opens.
    pub fn selected(mut self, value: impl Into<Text<'a>>) -> Self {
        self.selected = value.into();
        self
    }

    fn write(
        &self,
        f: &mut fmt::Formatter<'_>,
        label: Option<&str>,
        note: Option<&str>,
        invalid: bool,
    ) -> fmt::Result {
        self.common.class(f)?;
        self.common.write(f, label, note, invalid)
    }
}

control!(Select);

/// A `<textarea>`: `kit::Textarea::new("notes").rows(4)`.
#[must_use = "a textarea draws nothing until it is rendered"]
#[derive(Clone, Debug)]
pub struct Textarea<'a> {
    value: Text<'a>,
    placeholder: Text<'a>,
    rows: Option<Amount>,
    readonly: bool,
    common: Common<'a>,
}

impl<'a> Textarea<'a> {
    /// A textarea named `name`.
    pub fn new(name: impl Into<Text<'a>>) -> Self {
        Self {
            value: Text::default(),
            placeholder: Text::default(),
            rows: None,
            readonly: false,
            common: Common {
                name: name.into(),
                ..Common::default()
            },
        }
    }

    /// What it holds as the page opens.
    pub fn value(mut self, value: impl Into<Text<'a>>) -> Self {
        self.value = value.into();
        self
    }

    /// An example of what goes in it, shown while it is empty.
    pub fn placeholder(mut self, placeholder: impl Into<Text<'a>>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    /// How many lines tall it is.
    pub fn rows(mut self, rows: impl Into<Amount>) -> Self {
        self.rows = Some(rows.into());
        self
    }

    /// Shown but not edited.
    pub fn readonly(mut self) -> Self {
        self.readonly = true;
        self
    }

    /// Edited in place: drawn as the text it holds, growing with it from two lines, with a hairline under it while
    /// pointed at and the accent's while focused. For a description or a caption, saved as it is typed.
    pub fn inline(mut self) -> Self {
        self.common.inline = Inline::Text;
        self
    }

    fn write(
        &self,
        f: &mut fmt::Formatter<'_>,
        label: Option<&str>,
        note: Option<&str>,
        invalid: bool,
    ) -> fmt::Result {
        self.common.class(f)?;
        if let Some(placeholder) = self.placeholder.present() {
            attribute(f, "placeholder", placeholder)?;
        }
        if let Some(rows) = self.rows {
            attribute(f, "rows", &rows.to_string())?;
        }
        if self.readonly {
            f.write_str(" readonly")?;
        }
        self.common.write(f, label, note, invalid)
    }
}

control!(Textarea);

/// A field's control: one of the kit's, or markup of the app's own.
#[derive(Clone, Debug)]
pub enum Control<'a> {
    /// An `<input>`.
    Input(Input<'a>),
    /// A `<select>`.
    Select(Select<'a>),
    /// A `<textarea>`.
    Textarea(Textarea<'a>),
    /// A control the kit lacks, as the app wrote it.
    Custom(Markup),
}

impl Control<'_> {
    fn name(&self) -> &str {
        match self {
            Self::Input(input) => input.common.name.as_str(),
            Self::Select(select) => select.common.name.as_str(),
            Self::Textarea(textarea) => textarea.common.name.as_str(),
            Self::Custom(_) => "",
        }
    }

    fn write(
        &self,
        f: &mut fmt::Formatter<'_>,
        label: Option<&str>,
        note: Option<&str>,
        invalid: bool,
    ) -> fmt::Result {
        let control = match self {
            Self::Input(input) => Drawn::Input(input),
            Self::Select(select) => Drawn::Select(select),
            Self::Textarea(textarea) => Drawn::Textarea(textarea),
            Self::Custom(markup) => return f.write_str(markup.as_str()),
        };
        ControlView {
            control,
            label,
            note,
            invalid,
        }
        .render_into(f)
        .map_err(|_| fmt::Error)
    }
}

/// One of the kit's controls, as its template draws it.
enum Drawn<'c, 'a> {
    Input(&'c Input<'a>),
    Select(&'c Select<'a>),
    Textarea(&'c Textarea<'a>),
}

/// A control drawn by its template, with the aria its field gives it.
#[derive(Template)]
#[template(path = "control.html")]
struct ControlView<'c, 'a> {
    control: Drawn<'c, 'a>,
    label: Option<&'c str>,
    note: Option<&'c str>,
    invalid: bool,
}

impl ControlView<'_, '_> {
    /// The control's attributes, after its tag's name.
    fn attributes(&self) -> ControlAttributes<'_, '_, '_> {
        ControlAttributes(self)
    }
}

/// A control's attributes, written by the control.
struct ControlAttributes<'v, 'c, 'a>(&'v ControlView<'c, 'a>);

impl fmt::Display for ControlAttributes<'_, '_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let view = self.0;
        match view.control {
            Drawn::Input(input) => input.write(f, view.label, view.note, view.invalid),
            Drawn::Select(select) => select.write(f, view.label, view.note, view.invalid),
            Drawn::Textarea(area) => area.write(f, view.label, view.note, view.invalid),
        }
    }
}

impl askama::filters::HtmlSafe for ControlAttributes<'_, '_, '_> {}

impl From<Markup> for Control<'_> {
    fn from(markup: Markup) -> Self {
        Self::Custom(markup)
    }
}

/// A labelled control with a note under it: `kit::Field::email("email", "email").required().hint("For sign-in only.")`.
///
/// The label leads and the control fills the width. The note is the [`error`](Self::error) when there is one, else
/// the [`warning`](Self::warning), else the [`hint`](Self::hint), and the control is described by it.
#[must_use = "a field draws nothing until it is rendered"]
#[derive(Clone, Debug, Template)]
#[template(path = "field.html")]
pub struct Field<'a> {
    label: Text<'a>,
    control: Control<'a>,
    hint: Content<'a>,
    error: Text<'a>,
    warning: Text<'a>,
    /// The id of the form it sits in, which its ids are built on.
    scope: Text<'a>,
    /// Where it fetches itself from as the page starts.
    loads: Text<'a>,
    /// Whether what it holds is still being found out.
    busy: bool,
    /// The box that sends it as cleared: its name and its words.
    clear: Option<(Text<'a>, Text<'a>)>,
    attrs: Attrs<'a>,
}

/// What a clearable field's box does as it is ticked or unticked: every other control in the field is disabled while
/// it is ticked, so the form sends the box and none of the values.
const CLEARS: &str = "(on => el.closest('.field').querySelectorAll('input, select, textarea').forEach(c => c.closest('.check') == el || (c.disabled = on)))(evt.target.checked)";

impl<'a> Field<'a> {
    /// `control`, labelled `label`.
    pub fn new(label: impl Into<Text<'a>>, control: impl Into<Control<'a>>) -> Self {
        Self {
            label: label.into(),
            control: control.into(),
            hint: Content::default(),
            error: Text::default(),
            warning: Text::default(),
            scope: Text::default(),
            loads: Text::default(),
            busy: false,
            clear: None,
            attrs: Attrs::default(),
        }
    }

    /// A box after the control, named `name` and saying `label`, that sends the field as cleared rather than left
    /// unchanged, as a batch edit's fields do: while it is ticked the field's other controls are disabled, so the form
    /// sends `name=1` and no value. The field is then drawn as a group named by its label, since a `<label>` cannot
    /// hold a second control.
    pub fn clearable(mut self, name: impl Into<Text<'a>>, label: impl Into<Text<'a>>) -> Self {
        self.clear = Some((name.into(), label.into()));
        self
    }

    /// Fetches itself from `url` as the page starts, for a control whose choices or value the server takes a moment to
    /// learn, such as a select filled from another service: until then the label shows and the control stands as a
    /// skeleton holding the ensō, disabled. The handler answers with this field, settled and without `loads`, under the
    /// same [`id`](Self::id), which it needs for the answer to find it.
    pub fn loads(mut self, url: impl fmt::Display) -> Self {
        self.loads = address(url);
        self.busy(true)
    }

    /// Still being found out, by something other than the field itself: drawn as one that [`loads`](Self::loads), and asks
    /// for nothing. For a live page, which sends the field again once its choices are known.
    pub fn busy(mut self, on: impl Into<Flag>) -> Self {
        self.busy = on.into().get();
        if self.busy {
            self.control = match self.control {
                Control::Input(control) => Control::Input(control.disabled(true)),
                Control::Select(control) => Control::Select(control.disabled(true)),
                Control::Textarea(control) => Control::Textarea(control.disabled(true)),
                custom @ Control::Custom(_) => custom,
            };
        }
        self
    }

    /// Builds its label's and note's ids on `scope`, the id of the form it sits in, unless it has an
    /// [`id`](Self::id) of its own: `{scope}-{name}-note`. [`Form::field`](crate::Form::field) gives it the form's.
    pub fn scope(mut self, scope: impl Into<Text<'a>>) -> Self {
        self.scope = scope.into();
        self
    }

    /// A field whose control is the markup of a `{% filter kit::wrap(field) %}` block: one the kit lacks, or a group
    /// of controls, such as a select with chips beside it and a box to clear it. It is drawn as a group named by its
    /// label and described by its note, since a `<label>` cannot hold more than one control; give each control inside
    /// its own `label` too.
    pub fn custom(label: impl Into<Text<'a>>) -> Self {
        Self::new(label, Markup::default())
    }

    /// A line of text named `name`.
    pub fn text(name: impl Into<Text<'a>>, label: impl Into<Text<'a>>) -> Self {
        Self::new(label, Input::text(name))
    }

    /// A secret named `name`.
    pub fn password(name: impl Into<Text<'a>>, label: impl Into<Text<'a>>) -> Self {
        Self::new(label, Input::password(name))
    }

    /// An email address named `name`.
    pub fn email(name: impl Into<Text<'a>>, label: impl Into<Text<'a>>) -> Self {
        Self::new(label, Input::email(name))
    }

    /// A URL named `name`.
    pub fn url(name: impl Into<Text<'a>>, label: impl Into<Text<'a>>) -> Self {
        Self::new(label, Input::url(name))
    }

    /// A number named `name`.
    pub fn number(name: impl Into<Text<'a>>, label: impl Into<Text<'a>>) -> Self {
        Self::new(label, Input::number(name))
    }

    /// A choice among `choices`, named `name`.
    pub fn select<C: Into<Choice<'a>>>(
        name: impl Into<Text<'a>>,
        label: impl Into<Text<'a>>,
        choices: impl IntoIterator<Item = C>,
    ) -> Self {
        Self::new(label, Select::new(name).options(choices))
    }

    /// Lines of text named `name`.
    pub fn textarea(name: impl Into<Text<'a>>, label: impl Into<Text<'a>>) -> Self {
        Self::new(label, Textarea::new(name))
    }

    /// A note under the control saying what goes in it. It keeps its case, since it may quote the outside world.
    pub fn hint(mut self, hint: impl Into<Content<'a>>) -> Self {
        self.hint = hint.into();
        self
    }

    /// What is wrong with what was sent, in place of the hint, with the exact fix. Empty is none, so an
    /// `Option<String>` passes as it is.
    pub fn error(mut self, error: impl Into<Text<'a>>) -> Self {
        self.error = error.into();
        self
    }

    /// What to watch for, in place of the hint. Empty is none.
    pub fn warning(mut self, warning: impl Into<Text<'a>>) -> Self {
        self.warning = warning.into();
        self
    }

    /// What the control holds as the page opens: an input's or textarea's text, a select's chosen option.
    pub fn value(mut self, value: impl Into<Text<'a>>) -> Self {
        self.control = match self.control {
            Control::Input(input) => Control::Input(input.value(value)),
            Control::Select(select) => Control::Select(select.selected(value)),
            Control::Textarea(area) => Control::Textarea(area.value(value)),
            other @ Control::Custom(_) => mismatched("value", other),
        };
        self
    }

    /// An example of what goes in it, shown while it is empty.
    pub fn placeholder(mut self, placeholder: impl Into<Text<'a>>) -> Self {
        self.control = match self.control {
            Control::Input(input) => Control::Input(input.placeholder(placeholder)),
            Control::Textarea(area) => Control::Textarea(area.placeholder(placeholder)),
            other => mismatched("placeholder", other),
        };
        self
    }

    /// What a browser may fill it with: `"username"`, `"current-password"`, `"one-time-code"`.
    pub fn autocomplete(self, token: &'static str) -> Self {
        self.input("autocomplete", |input| input.autocomplete(token))
    }

    /// Shown but not edited.
    pub fn readonly(mut self) -> Self {
        self.control = match self.control {
            Control::Input(input) => Control::Input(input.readonly()),
            Control::Textarea(area) => Control::Textarea(area.readonly()),
            other => mismatched("readonly", other),
        };
        self
    }

    /// Must be filled before its form sends.
    pub fn required(self) -> Self {
        self.each(
            "required",
            Input::required,
            Select::required,
            Textarea::required,
        )
    }

    /// Unavailable, and drawn so.
    pub fn disabled(self, on: impl Into<Flag>) -> Self {
        let on = on.into();
        self.each(
            "disabled",
            |input| input.disabled(on),
            |select| select.disabled(on),
            |area| area.disabled(on),
        )
    }

    /// Focused when its page or dialog opens.
    pub fn autofocus(self) -> Self {
        self.each(
            "autofocus",
            Input::autofocus,
            Select::autofocus,
            Textarea::autofocus,
        )
    }

    /// The compact size: the label, the control and the note in smaller type, the control as tall as a compact
    /// button. A custom control takes it from the field's `compact` class.
    pub fn compact(mut self) -> Self {
        self.attrs.add_class("compact");
        self
    }

    /// Two-way bound to the Datastar signal `signal`.
    ///
    /// # Panics
    ///
    /// When `signal` is not letters, digits, `_` and `.`.
    pub fn bind(self, signal: &'static str) -> Self {
        self.each(
            "bind",
            |input| input.bind(signal),
            |select| select.bind(signal),
            |area| area.bind(signal),
        )
    }

    /// The least a number takes.
    pub fn min(self, min: impl Into<Amount>) -> Self {
        let min = min.into();
        self.input("min", |input| input.min(min))
    }

    /// The most a number takes.
    pub fn max(self, max: impl Into<Amount>) -> Self {
        let max = max.into();
        self.input("max", |input| input.max(max))
    }

    /// The steps a number moves in.
    pub fn step(self, step: impl Into<Amount>) -> Self {
        let step = step.into();
        self.input("step", |input| input.step(step))
    }

    /// Sends its form when its value changes; see [`Input::submits`].
    pub fn submits(self) -> Self {
        self.each(
            "submits",
            Input::submits,
            Select::submits,
            Textarea::submits,
        )
    }

    /// As wide as a few digits; see [`Input::short`].
    pub fn short(self) -> Self {
        self.input("short", Input::short)
    }

    /// How many lines tall a textarea is.
    pub fn rows(mut self, rows: impl Into<Amount>) -> Self {
        let rows = rows.into();
        self.control = match self.control {
            Control::Textarea(area) => Control::Textarea(area.rows(rows)),
            other => mismatched("rows", other),
        };
        self
    }

    /// The option chosen as the page opens.
    pub fn selected(mut self, value: impl Into<Text<'a>>) -> Self {
        self.control = match self.control {
            Control::Select(select) => Control::Select(select.selected(value)),
            other => mismatched("selected", other),
        };
        self
    }

    /// A prop applied to whichever control the field holds.
    fn each(
        mut self,
        prop: &'static str,
        input: impl FnOnce(Input<'a>) -> Input<'a>,
        select: impl FnOnce(Select<'a>) -> Select<'a>,
        textarea: impl FnOnce(Textarea<'a>) -> Textarea<'a>,
    ) -> Self {
        self.control = match self.control {
            Control::Input(control) => Control::Input(input(control)),
            Control::Select(control) => Control::Select(select(control)),
            Control::Textarea(control) => Control::Textarea(textarea(control)),
            other @ Control::Custom(_) => mismatched(prop, other),
        };
        self
    }

    /// A prop only an input takes.
    fn input(mut self, prop: &'static str, input: impl FnOnce(Input<'a>) -> Input<'a>) -> Self {
        self.control = match self.control {
            Control::Input(control) => Control::Input(input(control)),
            other => mismatched(prop, other),
        };
        self
    }

    /// The note: the error, the warning or the hint, in that order.
    fn note(&self) -> Option<(Option<&'static str>, Content<'_>)> {
        if let Some(error) = self.error.present() {
            Some((Some("bad"), Content::from(error)))
        } else if let Some(warning) = self.warning.present() {
            Some((Some("warn"), Content::from(warning)))
        } else if self.hint.is_empty() {
            None
        } else {
            Some((None, self.hint.clone()))
        }
    }

    /// The note's id: the field's, or its control's name, and `-note`.
    fn note_id(&self) -> String {
        format!("{}-note", self.base())
    }

    /// What the label's and the note's ids are built from: the field's id, or its control's name, or for a group with
    /// neither its label, each after the form's id when it is [`scope`](Self::scope)d, so the same field renders the
    /// same ids and a patch morphs it in place. Two fields alike on a page are told apart by their forms' ids, or by
    /// [`id`](Self::id).
    fn base(&self) -> String {
        if !self.attrs.id().is_empty() {
            return self.attrs.id().to_owned();
        }
        let own = self.unscoped();
        match self.scope.present() {
            Some(scope) if !own.is_empty() => format!("{scope}-{own}"),
            _ => own,
        }
    }

    /// The base without a form's id.
    fn unscoped(&self) -> String {
        let name = self.control.name();
        if !name.is_empty() || !self.is_custom() {
            return name.to_owned();
        }
        let words: String = self
            .label
            .as_str()
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect();
        format!(
            "field-{}",
            words
                .split('-')
                .filter(|w| !w.is_empty())
                .collect::<Vec<_>>()
                .join("-")
        )
    }

    /// The label's id: the field's, or its control's name, and `-label`.
    fn label_id(&self) -> Option<String> {
        let base = self.base();
        (!base.is_empty()).then(|| format!("{base}-label"))
    }

    /// The element it is drawn as: a `<label>`, or a `div` round a control of the app's own.
    fn element(&self) -> &'static str {
        if self.is_group() { "div" } else { "label" }
    }

    /// Whether it is drawn as a group: round a control of the app's own, or round a control and its clearing box.
    fn is_group(&self) -> bool {
        self.is_custom() || self.clear.is_some()
    }

    /// The box that clears it, after its control.
    fn clear_box(&self) -> Option<Check<'_>> {
        self.clear.as_ref().map(|(name, label)| {
            Check::new(name.as_str(), label.as_str())
                .value("1")
                .datastar("on:change", CLEARS)
        })
    }

    /// Whether its control is the app's own, which may be a group a `<label>` cannot hold.
    fn is_custom(&self) -> bool {
        matches!(self.control, Control::Custom(_))
    }

    /// The control, described by the note when there is one.
    fn control(&self) -> FieldControl<'_, 'a> {
        FieldControl(self)
    }
}

/// A prop given to a field whose control does not take it: loud in a debug build, since it would otherwise vanish.
#[expect(
    clippy::manual_assert,
    reason = "assert! on cfg! is a constant assertion, which clippy refuses too"
)]
fn mismatched<'a>(prop: &'static str, control: Control<'a>) -> Control<'a> {
    if cfg!(debug_assertions) {
        panic!("this field's control takes no {prop}");
    }
    control
}

/// A field's control as the field draws it: described by its note, and invalid with an error.
struct FieldControl<'f, 'a>(&'f Field<'a>);

impl fmt::Display for FieldControl<'_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let field = self.0;
        let note = field.note().map(|_| field.note_id());
        let label = field.label_id();
        field.control.write(
            f,
            label.as_deref(),
            note.as_deref(),
            field.error.present().is_some(),
        )
    }
}

impl askama::filters::HtmlSafe for FieldControl<'_, '_> {}

impl Wrap for Field<'_> {
    fn wrap(mut self, content: Markup) -> Self {
        self.control = Control::Custom(content);
        self
    }
}

component!(Field);

/// A control joined to the button it feeds, reading as one: `kit::Combo::new(kit::Input::search("q").label("search"),
/// kit::Button::primary("grab"))`. [`compact`](Self::compact) draws both at the compact size.
#[must_use = "a combo draws nothing until it is rendered"]
#[derive(Clone, Debug, Template)]
#[template(path = "combo.html")]
pub struct Combo<'a> {
    control: Control<'a>,
    button: Button<'a>,
    attrs: Attrs<'a>,
}

impl<'a> Combo<'a> {
    /// `control` and `button`, edge to edge. Name the control with its own `label`, since no field names it.
    pub fn new(control: impl Into<Control<'a>>, button: Button<'a>) -> Self {
        Self {
            control: control.into(),
            button,
            attrs: Attrs::default(),
        }
    }

    /// The control and the button at the compact size, level with a compact field or button beside them.
    pub fn compact(mut self) -> Self {
        self.attrs.add_class("compact");
        self
    }

    fn control(&self) -> ComboControl<'_, 'a> {
        ComboControl(&self.control)
    }
}

struct ComboControl<'c, 'a>(&'c Control<'a>);

impl fmt::Display for ComboControl<'_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.write(f, None, None, false)
    }
}

impl askama::filters::HtmlSafe for ComboControl<'_, '_> {}

component!(Combo);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flat::Flat as _;

    #[test]
    fn a_field_edited_in_place_is_drawn_as_its_text() {
        let title = Input::text("title")
            .value("Holiday")
            .heading()
            .label("title")
            .to_string();
        assert!(title.contains("class=\"in-place heading\""), "{title}");
        let caption = Textarea::new("caption").inline().compact().to_string();
        assert!(caption.contains("class=\"compact in-place\""), "{caption}");
        let boxed = Input::text("title").to_string();
        assert!(!boxed.contains("in-place"), "{boxed}");
    }

    #[test]
    fn a_hint_is_named_by_its_field() {
        let field = Field::password("token", "api token")
            .hint("Stored sealed.")
            .to_string();
        assert!(field.contains("aria-describedby=\"token-note\""), "{field}");
        assert!(
            field.contains("<small id=\"token-note\">Stored sealed.</small>"),
            "{field}"
        );
        assert!(!field.contains("aria-invalid"), "{field}");
    }

    #[test]
    fn an_error_replaces_the_hint_and_marks_the_control_invalid() {
        let error: Option<String> = Some("Not a URL: it must start with https://.".into());
        let field = Field::url("server", "server url")
            .hint("Your server.")
            .error(&error)
            .to_string();
        assert!(field.contains("class=\"field bad\""), "{field}");
        assert!(field.contains("aria-invalid=\"true\""), "{field}");
        assert!(field.contains("must start with https://."), "{field}");
        assert!(!field.contains("Your server."), "{field}");
        let none: Option<String> = None;
        let fine = Field::url("server", "server url").error(&none).to_string();
        assert!(!fine.contains("bad"), "no error is no error: {fine}");
    }

    #[test]
    fn two_fields_of_one_name_are_told_apart_by_id() {
        let first = Field::text("name", "name")
            .hint("a")
            .id("rename-name")
            .to_string();
        assert!(first.contains("id=\"rename-name-note\""), "{first}");
        assert!(
            first.contains("aria-describedby=\"rename-name-note\""),
            "{first}"
        );
    }

    #[test]
    fn a_busy_field_is_drawn_as_one_that_loads_and_asks_for_nothing() {
        let field = || Field::new("calendar", Select::new("calendar")).id("calendar");
        let busy = field().busy(true).to_string();
        let loads = field().loads("/calendars").to_string();
        assert_eq!(
            busy,
            loads.replace(
                " data-url=\"/calendars\" data-init=\"@get(el.dataset.url)\"",
                ""
            )
        );
        assert!(busy.contains("aria-busy=\"true\""), "{busy}");
        assert_eq!(field().busy(false).to_string(), field().to_string());
    }

    #[test]
    fn a_field_that_loads_stands_as_a_skeleton_until_answered() {
        let field = Field::select("model", "model", ["…"])
            .loads("/settings/model")
            .id("model")
            .to_string();
        assert!(field.contains("data-url=\"/settings/model\""), "{field}");
        assert!(
            field.contains("data-init=\"@get(el.dataset.url)\""),
            "{field}"
        );
        assert!(field.contains("aria-busy=\"true\""), "{field}");
        assert!(
            field.contains("<span class=\"skeleton\" inert><select"),
            "{field}"
        );
        let group = Field::custom("types")
            .loads("/types")
            .id("types")
            .wrap(Markup::kit("<input name=\"t\">".into()))
            .to_string();
        assert!(
            group.contains("<span class=\"skeleton\" inert><input"),
            "a group's own controls cannot be reached or sent while it loads: {group}"
        );
        assert!(field.contains(" disabled"), "{field}");
        let settled = Field::select("model", "model", ["opus"])
            .id("model")
            .to_string();
        assert!(
            !settled.contains("data-init"),
            "the answer stops fetching: {settled}"
        );
    }

    #[test]
    fn a_custom_field_is_a_group_named_by_its_label() {
        let field = Field::custom("release type")
            .hint("Replaces each album's type.")
            .id("types")
            .wrap(Markup::kit("<select name=\"t\"></select>".into()))
            .to_string();
        assert!(field.starts_with("<div class=\"field\""), "{field}");
        assert!(field.contains("role=\"group\""), "{field}");
        assert!(field.contains("aria-labelledby=\"types-label\""), "{field}");
        assert!(field.contains("aria-describedby=\"types-note\""), "{field}");
        assert!(field.contains("<span id=\"types-label\">"), "{field}");
    }

    #[test]
    fn a_group_without_an_id_is_named_the_same_on_every_render() {
        let render = || {
            Field::custom("Release type")
                .hint("x")
                .wrap(Markup::kit("<select name=\"t\"></select>".into()))
                .to_string()
        };
        let field = render();
        assert_eq!(field, render(), "a patch must morph it in place");
        assert!(
            field.contains("aria-labelledby=\"field-release-type-label\""),
            "{field}"
        );
    }

    #[test]
    fn compact_reaches_the_control() {
        let input = Input::text("split").compact().class("w-24").to_string();
        assert!(input.contains("class=\"compact w-24\""), "{input}");
        let combo = Combo::new(Input::text("q"), Button::bordered("go"))
            .compact()
            .to_string();
        assert!(
            combo.starts_with("<span class=\"combo compact\""),
            "{combo}"
        );
    }

    #[test]
    fn a_select_marks_its_chosen_option() {
        let regions = vec![
            ("eu".to_string(), "eu-west".to_string()),
            ("us".to_string(), "us-east".to_string()),
        ];
        let select = Select::new("region")
            .options(&regions)
            .selected("us")
            .flat();
        assert!(
            select.contains("<option value=\"us\" selected>us-east</option>"),
            "{select}"
        );
        assert!(
            select.contains("<option value=\"eu\">eu-west</option>"),
            "{select}"
        );
    }

    #[test]
    #[expect(
        clippy::needless_borrows_for_generic_args,
        reason = "the test hands over a reference as a template does"
    )]
    fn a_number_carries_its_bounds() {
        let most = 10_u32;
        let input = Input::number("slots").min(0).max(&most).step(1).to_string();
        assert!(input.contains("min=\"0\" max=\"10\" step=\"1\""), "{input}");
    }
}
