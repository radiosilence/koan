//! Which page of the storybook each component is on, and how the pages are grouped in its navigation.

/// A page, in the order of the navigation.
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
        }
    }
}

/// Every page.
pub const PAGES: &[Arranged] = &[
    Arranged::written("start", "", "introduction", ""),
    Arranged::written(
        "start",
        "getting-started",
        "getting started",
        "From an empty axum app to a button that asks first and a handler that answers it.",
    ),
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
        ],
        components: &["Field", "Input", "Select", "Textarea", "controls in a row"],
    },
    Arranged {
        group: "forms",
        slug: "choices",
        title: "choices",
        intro: "Checkboxes and radios, inline or as rows.",
        choices: &[
            ("A choice in a form, or a row to tick", "[`Check`]."),
            (
                "A setting that is on or off, down a page of them",
                "[`Toggle`].",
            ),
            ("One of more than about five", "[`Select`]."),
        ],
        components: &["Check", "Toggle"],
    },
    Arranged {
        group: "forms",
        slug: "joined-fields",
        title: "joined fields",
        intro: "Controls that work as one: a box with its button, and a list that grows as it is filled.",
        choices: &[],
        components: &["Combo", "RepeatField"],
    },
    Arranged {
        group: "forms",
        slug: "forms",
        title: "forms",
        intro: "A form keeps its real method and action, so it is a form before any script. Its submit is busy for as long as its request runs.",
        choices: &[],
        components: &["Form"],
    },
    Arranged {
        group: "forms",
        slug: "selection",
        title: "selection",
        intro: "Rows to tick and act on together. The count, the select-all box and the bar of actions follow the rows by themselves.",
        choices: &[],
        components: &["Selection", "SelectionCount", "SelectionBar"],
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
    },
    Arranged {
        group: "feedback",
        slug: "flash",
        title: "flash messages",
        intro: "What floats over the page after an action, from a handler or from the page's own script.",
        choices: &[],
        components: &["Flash"],
    },
    Arranged {
        group: "feedback",
        slug: "dialogs",
        title: "dialogs",
        intro: "What opens over the page: a sheet for a task, and the one question asked before a change.",
        choices: &[
            ("A form or a detail over the page", "[`Sheet`]."),
            (
                "Asking before a change",
                "`confirm` on a [`Button`], which fills the page's one [`Confirm`].",
            ),
            (
                "Showing what a change will do first",
                "`preview` on a [`Button`], whose answer fills the same sheet.",
            ),
        ],
        components: &["Sheet", "Confirm"],
    },
    Arranged {
        group: "content",
        slug: "cards",
        title: "cards and lists",
        intro: "What a page holds: things on panels, labels with their values, lists, and detail behind a summary.",
        choices: &[
            ("One thing with a state and actions", "[`Card`]."),
            ("Facts about one thing", "[`Pairs`]."),
            ("Values someone else chose", "[`List`]."),
            ("Detail most people skip", "[`Disclosure`]."),
        ],
        components: &["Card", "Pairs", "List", "Disclosure"],
    },
    Arranged {
        group: "content",
        slug: "values",
        title: "values",
        intro: "Times in the reader's own zone, and values to copy or scan.",
        choices: &[],
        components: &["Time", "CopyField", "Qr"],
    },
    Arranged {
        group: "the page",
        slug: "shell",
        title: "shell",
        intro: "What the document itself needs: its head, the way past its navigation, and the owner of its history.",
        choices: &[],
        components: &["Head", "SkipLink", "Navigation"],
    },
    Arranged {
        group: "the page",
        slug: "bar",
        title: "bar and footer",
        intro: "The bar over every page, with the app's name leading home, and the foot beneath.",
        choices: &[],
        components: &["TopBar", "Wordmark", "Footer", "Release"],
    },
    Arranged {
        group: "the page",
        slug: "tabs",
        title: "tabs",
        intro: "A row of addresses: an app's pages in its bar, or the views of one page.",
        choices: &[],
        components: &["Tabs", "Tab"],
    },
];
