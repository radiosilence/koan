//! The pages of koan-kit's storybook, in the groups the kōan kit for web's has, so that a subject is in the same place in
//! both.

use std::borrow::Cow;

use koan_kit_web::storybook::Arranged;

/// A page: its group, address, title and introduction, which to use when, its components, and its instructions.
fn page(
    (group, slug, title): (&'static str, &'static str, &'static str),
    intro: &'static str,
    choices: &'static [(&'static str, &'static str)],
    components: &'static [&'static str],
    guide: &'static str,
) -> Arranged {
    Arranged {
        group,
        slug,
        title,
        intro,
        choices,
        components,
        guide: Cow::Borrowed(guide),
    }
}

/// Every page. `first_window` is the example the kit compiles, which getting started shows.
#[allow(clippy::too_many_lines)] // One list of pages.
pub fn pages(first_window: &str) -> Vec<Arranged> {
    let mut started = page(
        ("start", "getting-started", "getting started"),
        "From an empty crate to a window with a form in it.",
        &[],
        &[],
        "",
    );
    started.guide = Cow::Owned(
        include_str!("../kit/getting-started.md").replace("first-window\n", first_window),
    );
    vec![
        page(("start", "", "introduction"), "", &[], &[], ""),
        started,
        page(
            ("start", "contracts", "contracts"),
            "What holds for every component. Each one's own constructors and props are under its pictures.",
            &[],
            &[],
            include_str!("../kit/contracts.md"),
        ),
        page(
            ("basics", "colour", "colour"),
            "Colours are named by what they are for, and each has a value on the dark ground and on the light.",
            &[],
            &["Tone"],
            include_str!("../kit/colour.md"),
        ),
        page(
            ("basics", "type", "type and space"),
            "One typeface, a short list of roles, and one scale of gaps.",
            &[],
            &["TypeRole", "Space"],
            include_str!("../kit/type.md"),
        ),
        page(
            ("basics", "icons", "icons"),
            "The kōan set, the same drawings as the web kit's, its stroke set by the size it is drawn at. Each is a variant of `Icon`.",
            &[],
            &["KoanIcon"],
            "",
        ),
        page(
            ("basics", "buttons", "buttons"),
            "One type draws every action. Its weight is its `ButtonKind`.",
            &[
                (
                    "The one thing the window is for",
                    "`Prominent`. One in a window, a form or a sheet.",
                ),
                ("Any other action in a page's header", "`Standard`."),
                (
                    "An action in a form's row, or repeated down a list",
                    "`Bordered`.",
                ),
                (
                    "A small action beside what it acts on",
                    "`Compact`, or `Icon` where the glyph is enough.",
                ),
                (
                    "Something that cannot be undone",
                    "Any weight with `destructive`, and `sheet::confirm` to ask first.",
                ),
                ("Going somewhere else", "`Link`."),
            ],
            &["Button"],
            "",
        ),
        page(
            ("basics", "containers", "containers"),
            "What a page arranges its parts with. Gaps come from the spacing scale, and text from the roles.",
            &[
                ("Parts in a row or a column", "[`Stack`]."),
                ("A line of text", "[`Text`], in a role and a tone."),
                ("A name over a quieter line", "[`TwoLines`]."),
                (
                    "More than fits",
                    "[`ScrollArea`], or a list that draws only the rows showing.",
                ),
            ],
            &["Stack", "Text", "Divider", "TwoLines", "ScrollArea"],
            "",
        ),
        page(
            ("forms", "fields", "fields"),
            "Text a person types. The text, its caret and its undo are in a `FieldState` the view keeps.",
            &[
                (
                    "A line of text in a form",
                    "[`TextField`], as wide as what it holds is long.",
                ),
                ("Several lines", "[`TextArea`]."),
                (
                    "Narrowing a list as it is typed",
                    "[`FilterField`], which Escape clears.",
                ),
            ],
            &["TextField", "TextArea", "FilterField", "SuggestionRow"],
            "",
        ),
        page(
            ("forms", "choices", "choices"),
            "One of several, or on and off. Each is given what is chosen and reports what a person picks.",
            &[
                (
                    "A setting that is on or off",
                    "[`Toggle`], as a row of a form.",
                ),
                ("The same in a toolbar", "[`IconToggle`]."),
                ("One of two to four short names", "[`Segmented`]."),
                ("One of more", "[`Picker`]."),
                ("A choice that needs explaining", "[`ChoiceCards`]."),
            ],
            &["Toggle", "IconToggle", "Segmented", "Picker", "ChoiceCards"],
            "",
        ),
        page(
            ("forms", "ranges", "ranges"),
            "A value between two ends.",
            &[
                (
                    "A position that moves by itself, or a value dragged by eye",
                    "[`Slider`].",
                ),
                (
                    "A level a device reports back",
                    "[`Level`], which keeps the value let go of until it does.",
                ),
                ("A small whole number", "[`Stepper`]."),
            ],
            &["Slider", "Level", "Stepper"],
            "",
        ),
        page(
            ("forms", "forms", "forms"),
            "Settings in sections, each row a label and what it sets. The form owns the margins and the rules between rows.",
            &[],
            &["Form", "FormRow"],
            "",
        ),
        page(
            ("forms", "selection", "selection"),
            "What can be done with the rows picked in a list, over its foot while any are.",
            &[],
            &["SelectionBar"],
            "",
        ),
        page(
            ("feedback", "status", "status and notices"),
            "How something stands, in place. The words say what the colour does.",
            &[
                ("The state of one thing", "[`Status`]."),
                ("How the last thing went", "[`StatusLine`]."),
                (
                    "Something wrong over the whole window, with a way to put it right",
                    "[`Banner`].",
                ),
                ("Nothing to show", "[`EmptyState`]."),
                ("A word about one thing", "[`Badge`]."),
                ("A score out of a few", "[`Stars`]."),
            ],
            &[
                "Status",
                "StatusLine",
                "Banner",
                "EmptyState",
                "Badge",
                "Stars",
            ],
            "",
        ),
        page(
            ("feedback", "progress", "progress"),
            "How far along something is. What moves is moved by the GPU, so a bar that fills draws no view again.",
            &[
                (
                    "A task with a name and a way to stop it",
                    "[`ProgressRow`].",
                ),
                (
                    "A bar, or a ring in the space of a glyph",
                    "[`ProgressBar`] and [`ProgressRing`].",
                ),
                (
                    "How full something is",
                    "[`Meter`], or [`UsageBar`] for what fills it.",
                ),
                ("A wait with no length", "[`Spinner`]."),
            ],
            &[
                "ProgressRow",
                "ProgressBar",
                "ProgressRing",
                "Meter",
                "UsageBar",
                "Spinner",
                "Placeholder",
            ],
            "",
        ),
        page(
            ("feedback", "menus", "menus"),
            "What opens beside a control: a menu, a tooltip, the command bar.",
            &[
                ("Actions on a thing, or a choice with headings", "[`Menu`]."),
                (
                    "What a control with no words does",
                    "[`Tooltip`], which `help` on the control makes.",
                ),
                ("Finding anything from the keyboard", "[`CommandBar`]."),
            ],
            &["Menu", "MenuPanel", "Tooltip", "CommandBar"],
            "",
        ),
        page(
            ("feedback", "dialogs", "dialogs"),
            "What opens over the window: a sheet for a task, and the one question asked before a change.",
            &[],
            &["a sheet"],
            include_str!("../kit/dialogs.md"),
        ),
        page(
            ("feedback", "steps", "guided steps"),
            "A flow in order, such as setting an app up.",
            &[],
            &["Steps", "CheckItem"],
            "",
        ),
        page(
            ("content", "rows", "rows and tables"),
            "Lists of things. Every kind of row is one height at a text size, so a long list draws only what shows.",
            &[
                (
                    "Rows of a library or a queue",
                    "[`TableRow`], which takes any parts.",
                ),
                ("A plain numbered list", "[`ListRow`]."),
                ("Figures to edit, many to a screen", "[`DenseTable`]."),
            ],
            &["TableRow", "ListRow", "DenseTable", "SectionHeading"],
            "",
        ),
        page(
            ("content", "covers", "covers and tiles"),
            "Pictures of records and what is drawn over them.",
            &[],
            &[
                "Cover",
                "TileArt",
                "Masthead",
                "Strip",
                "Heart",
                "PlayingBars",
            ],
            "",
        ),
        page(
            ("content", "values", "values"),
            "Facts about one thing, names to press, and values to copy.",
            &[],
            &[
                "DetailGroup",
                "Disclosure",
                "CopyText",
                "CopyButton",
                "CopyField",
                "Pill",
                "Chip",
            ],
            "",
        ),
        page(
            ("content", "charts", "charts"),
            "Lines and areas tessellated once for each change of data and drawn by the GPU.",
            &[],
            &["Chart", "Axis", "Series", "Sparkline"],
            "",
        ),
        page(
            ("the page", "page", "page"),
            "A header, then what the page holds, at the margins every page shares.",
            &[],
            &["Page", "PageHeader"],
            "",
        ),
        page(
            ("the page", "bars", "bars"),
            "What runs across the window: the toolbar, the tabs of a window, and a touch window's bar over its tabs.",
            &[],
            &["Toolbar", "TabStrip", "AccessoryBar"],
            "",
        ),
        page(
            ("the page", "navigation", "sidebar and panels"),
            "A window's sections down its side, and a panel beside its page.",
            &[],
            &[
                "NavRow",
                "NavHeading",
                "NavNote",
                "StatusBlock",
                "SplitView",
                "Inspector",
            ],
            "",
        ),
        page(
            ("the page", "motion", "motion"),
            "How things move, shown by the kit's own storybook, where each can be played.",
            &[],
            MOVING,
            include_str!("../kit/motion.md"),
        ),
    ]
}

/// Types a picture says nothing about, so shown by their contracts alone.
pub const UNDRAWN: &[&str] = &["Space", "Axis", "Series"];

/// What moves, which has no picture either.
pub const MOVING: &[&str] = &[
    "Veil",
    "Rise",
    "SlideUp",
    "Fading",
    "Glide",
    "Animated",
    "AnimatedQuad",
    "PageStack",
    "Spring",
    "Decay",
];
