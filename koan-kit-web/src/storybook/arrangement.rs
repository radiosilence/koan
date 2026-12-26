//! Which page of a storybook each component is on, and how the pages are grouped in its navigation.

use std::borrow::Cow;

/// A page, in the order of the navigation.
#[derive(Clone)]
pub struct Arranged {
    /// The heading it is under in the navigation.
    pub group: &'static str,
    /// Its address under the storybook's root: empty for the introduction's.
    pub slug: &'static str,
    /// Its heading, and its name in the navigation.
    pub title: &'static str,
    /// What it covers.
    pub intro: &'static str,
    /// Which to use when: a need, and what answers it.
    pub choices: &'static [(&'static str, &'static str)],
    /// The components on it, in order.
    pub components: &'static [&'static str],
    /// Written instructions, before the components: Markdown, each section under a `## ` heading.
    pub guide: Cow<'static, str>,
}

impl Arranged {
    /// A page written by a template of its own.
    const fn written(
        group: &'static str,
        slug: &'static str,
        title: &'static str,
        intro: &'static str,
    ) -> Self {
        Self {
            group,
            slug,
            title,
            intro,
            choices: &[],
            components: &[],
            guide: Cow::Borrowed(""),
        }
    }
}

/// Every page of this kit's.
pub const PAGES: &[Arranged] = &[
    Arranged::written("start", "", "introduction", ""),
    Arranged {
        group: "start",
        slug: "getting-started",
        title: "getting started",
        intro: "From an empty axum app to a button that asks first and a handler that answers it.",
        choices: &[],
        components: &[],
        // Its Rust is compiled by the doctests.
        guide: Cow::Borrowed(include_str!("getting-started.md")),
    },
    Arranged::written(
        "start",
        "contracts",
        "contracts",
        "What every component keeps to, what they rely on in the page, and the types their props take. Each component's own contract is under its examples.",
    ),
    Arranged::written(
        "basics",
        "colour",
        "colour",
        "Eleven colours, each with a value on the dark ground and on the light. Tailwind's own palette is removed, so these are the only ones a template can name.",
    ),
    Arranged::written(
        "basics",
        "type",
        "type and size",
        "Geist Mono throughout. Size and weight carry the hierarchy. The app's own words are lowercase, and what comes from a person keeps its case.",
    ),
    Arranged {
        group: "basics",
        slug: "icons",
        title: "icons",
        intro: "The kōan set, on a 24-unit grid, its stroke set by the size it is drawn at. Each is a constant of `kit::icon`.",
        choices: &[],
        components: &["Icon"],
        guide: Cow::Borrowed(""),
    },
    Arranged {
        group: "basics",
        slug: "buttons",
        title: "buttons and links",
        intro: "One type draws every action, and one every link. A button's weight is its constructor, its props qualify it, and one prop says what it does.",
        choices: &[
            (
                "The one thing the page is for",
                "`primary`. One on a page, a card or a form.",
            ),
            (
                "Any other action, or one repeated down a list",
                "`bordered`.",
            ),
            (
                "An action in a toolbar",
                "`standard`, or `quiet` where it should recede.",
            ),
            (
                "Something that cannot be undone",
                "Any weight with `bad`, and `confirm` or `preview` to ask first.",
            ),
            (
                "Going to another page",
                "[`Link`], or a button with `href` where it is the page's main way on.",
            ),
        ],
        components: &["Button", "Link"],
        guide: Cow::Borrowed(""),
    },
    Arranged::written(
        "basics",
        "containers",
        "containers",
        "A container whose markup is one element and a class stays a class, since a component would only rename it. Corners are square, and a region is told apart by its ground or a hairline.",
    ),
    Arranged {
        group: "forms",
        slug: "fields",
        title: "fields",
        intro: "A field is a label, a control and a note that describes it. The controls stand alone too, in a row or a toolbar, named by a label of their own.",
        choices: &[
            (
                "Something typed or chosen in a form",
                "[`Field`], which labels its control and ties its hint and error to it.",
            ),
            (
                "A control in a toolbar or a table",
                "[`Input`], [`Select`] or [`Textarea`] alone, with `label` to name it.",
            ),
            ("A box and the button it feeds", "[`Combo`]."),
            ("Several of the same thing", "[`RepeatField`]."),
            ("Narrowing a list as it is typed", "[`FilterField`]."),
            ("A small number", "[`Stepper`]."),
            ("A place along a range", "[`Slider`]."),
        ],
        components: &["Field", "Input", "Select", "Textarea", "controls in a row"],
        guide: Cow::Borrowed(""),
    },
    Arranged {
        group: "forms",
        slug: "choices",
        title: "choices",
        intro: "Checkboxes and radios, inline or as rows, and a value along a range.",
        choices: &[
            ("A choice in a form, or a row to tick", "[`Check`]."),
            (
                "A setting that is on or off, down a page of them",
                "[`Toggle`].",
            ),
            ("One of more than about five", "[`Select`]."),
            (
                "One of a long list, or a place to step into",
                "[`Choices`], which scrolls.",
            ),
            ("A value whose exact figure matters little", "[`Slider`]."),
        ],
        components: &["Check", "Choices", "Toggle", "Slider"],
        guide: Cow::Borrowed(""),
    },
    Arranged {
        group: "forms",
        slug: "joined-fields",
        title: "joined fields",
        intro: "Controls that work as one: a box with its button, a filter with its clear mark, a number with its steps, and a list that grows as it is filled.",
        choices: &[],
        components: &["Combo", "FilterField", "Stepper", "RepeatField"],
        guide: Cow::Borrowed(""),
    },
    Arranged {
        group: "forms",
        slug: "forms",
        title: "forms",
        intro: "A form keeps its real method and action, so it is a form before any script. Its submit is busy for as long as its request runs.",
        choices: &[],
        components: &["Form"],
        guide: Cow::Borrowed(""),
    },
    Arranged {
        group: "forms",
        slug: "selection",
        title: "selection",
        intro: "Rows to tick and act on together. The count, the select-all box and the bar of actions follow the rows by themselves.",
        choices: &[],
        components: &["Selection", "SelectionCount", "SelectionBar"],
        guide: Cow::Borrowed(""),
    },
    Arranged {
        group: "feedback",
        slug: "status",
        title: "status and notices",
        intro: "How something stands, in place. The word always says what the colour does.",
        choices: &[
            ("The state of one thing, in a word or two", "[`Status`]."),
            (
                "Something about the page a person should read",
                "[`Notice`].",
            ),
            ("What a person just did worked, or did not", "[`Flash`]."),
            ("A list with nothing in it", "[`Empty`]."),
        ],
        components: &["Status", "Notice", "Empty"],
        guide: Cow::Borrowed(""),
    },
    Arranged {
        group: "feedback",
        slug: "progress",
        title: "progress",
        intro: "How far along something is. Each is named for a screen reader.",
        choices: &[
            (
                "Bytes on their way",
                "[`Transfer`], which moves between the server's readings.",
            ),
            ("Any other progress with an end", "[`Meter`]."),
            ("A wait with no known end", "[`Spinner`]."),
            (
                "A region being replaced",
                "[`Cover`], which keeps what is there in view.",
            ),
        ],
        components: &["Transfer", "Meter", "Spinner", "Cover"],
        guide: Cow::Borrowed(""),
    },
    Arranged {
        group: "feedback",
        slug: "flash",
        title: "flash messages and toasts",
        intro: "What floats over the page: what an action did, and news of what happened elsewhere.",
        choices: &[
            ("What the reader just did worked, or did not", "[`Flash`]."),
            (
                "Something happened that they did not do",
                "[`Toast`], in the page's [`Toasts`].",
            ),
        ],
        components: &["Flash", "Toast", "Toasts"],
        guide: Cow::Borrowed(""),
    },
    Arranged {
        group: "feedback",
        slug: "dialogs",
        title: "dialogs",
        intro: "What opens over the page: a sheet for a task, a drawer beside the page, the one question asked before a change, and a menu of actions.",
        choices: &[
            ("A form or a detail over the page", "[`Sheet`]."),
            ("What is waiting, looked at beside the page", "[`Drawer`]."),
            ("More actions than a row has room for", "[`Menu`]."),
            (
                "Asking before a change",
                "`confirm` on a [`Button`], which fills the page's one [`Confirm`].",
            ),
            (
                "Showing what a change will do first",
                "`preview` on a [`Button`], whose answer fills the same sheet.",
            ),
        ],
        components: &["Sheet", "Drawer", "Confirm", "Menu"],
        guide: Cow::Borrowed(""),
    },
    Arranged {
        group: "content",
        slug: "cards",
        title: "cards and lists",
        intro: "What a page holds: things on panels, labels with their values, pictures, lists, and detail behind a summary.",
        choices: &[
            ("One thing with a state and actions", "[`Card`]."),
            ("Facts about one thing", "[`Pairs`]."),
            ("A thing with a name and no picture", "[`Pill`]."),
            ("A cover or a photo", "[`Artwork`]."),
            (
                "A small fact beside a thing, or over its picture",
                "[`Badge`].",
            ),
            ("A score out of a few", "[`Stars`]."),
            ("More pictures than fit", "[`Strip`], opening a [`Viewer`]."),
            ("Values someone else chose", "[`List`]."),
            ("Detail most people skip", "[`Disclosure`]."),
        ],
        components: &[
            "Card",
            "Pairs",
            "Pill",
            "Badge",
            "Stars",
            "Artwork",
            "Strip",
            "Viewer",
            "List",
            "Disclosure",
        ],
        guide: Cow::Borrowed(""),
    },
    Arranged {
        group: "content",
        slug: "values",
        title: "values",
        intro: "Times in the reader's own zone, and values to copy or scan.",
        choices: &[],
        components: &["Time", "CopyField", "Qr"],
        guide: Cow::Borrowed(""),
    },
    Arranged {
        group: "the page",
        slug: "shell",
        title: "shell",
        intro: "What the document itself needs: its head, the way past its navigation, and the owner of its history.",
        choices: &[],
        components: &["Head", "SkipLink", "Navigation", "Wash"],
        guide: Cow::Borrowed(""),
    },
    Arranged {
        group: "the page",
        slug: "bar",
        title: "bar and footer",
        intro: "The bar over every page, with the app's name leading home, and the foot beneath.",
        choices: &[],
        components: &["TopBar", "Wordmark", "Footer", "Release"],
        guide: Cow::Borrowed(""),
    },
    Arranged {
        group: "the page",
        slug: "tabs",
        title: "tabs",
        intro: "A row of addresses: an app's pages in its bar, or the views of one page.",
        choices: &[],
        components: &["Tabs", "Tab"],
        guide: Cow::Borrowed(""),
    },
];

/// This kit's components with a counterpart in koan-kit: the component, then koan-kit's page and its name there. Each
/// storybook links the other by it.
pub const COUNTERPARTS: &[(&str, &str, &str)] = &[
    ("Icon", "icons", "KoanIcon"),
    ("Button", "buttons", "Button"),
    ("Field", "forms", "FormRow"),
    ("Input", "fields", "TextField"),
    ("Textarea", "fields", "TextArea"),
    ("Select", "choices", "Picker"),
    ("Toggle", "choices", "Toggle"),
    ("Form", "forms", "Form"),
    ("SelectionBar", "selection", "SelectionBar"),
    ("Status", "status", "StatusLine"),
    ("Notice", "status", "Banner"),
    ("Empty", "status", "EmptyState"),
    ("Transfer", "progress", "ProgressRow"),
    ("Meter", "progress", "Meter"),
    ("Spinner", "progress", "Spinner"),
    ("Artwork", "covers", "Cover"),
    ("Strip", "covers", "Strip"),
    ("Menu", "menus", "MenuPanel"),
    ("FilterField", "fields", "FilterField"),
    ("Stepper", "ranges", "Stepper"),
    ("Slider", "ranges", "Slider"),
    ("Pill", "values", "Pill"),
    ("Badge", "status", "Badge"),
    ("Stars", "status", "Stars"),
    ("Sheet", "dialogs", "a sheet"),
    ("Pairs", "values", "DetailGroup"),
    ("CopyField", "values", "CopyText"),
    ("TopBar", "bars", "Toolbar"),
    ("Tabs", "bars", "TabStrip"),
];
