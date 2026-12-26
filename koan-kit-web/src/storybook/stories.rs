//! What the storybook shows: each component in each state, on its page, with the half of its contract its signatures do
//! not say.

#![allow(
    clippy::too_many_lines,
    reason = "each page is one list of components and their examples"
)]

use askama::Template;
use askama_datastar::Html;

use super::contract::{Ask, Need, Piece};
use super::{Component, Entry, STORY_AT, prose};
use crate as kit;
use crate::attrs::render;

macro_rules! entry {
    ($component:expr) => {
        Entry {
            code: prose::layout(stringify!($component)),
            html: Html::from($component),
            wide: false,
            markup: true,
        }
    };
}

/// An example written as an app writes it, in a template: the code shown is the template that drew it.
macro_rules! story {
    ($name:ident, $file:literal $(, $field:ident: $ty:ty = $value:expr)*) => {{
        #[derive(Template)]
        #[template(path = $file)]
        struct $name {
            $($field: $ty,)*
        }
        Entry {
            code: include_str!(concat!("../../templates/", $file)).trim_end().to_owned(),
            html: render(&$name { $($field: $value,)* }),
            wide: true,
            markup: true,
        }
    }};
}

/// A component a page holds once, in its shell, so shown as its call alone: a second would take the first's work.
fn placed(code: &str) -> Entry {
    Entry {
        code: code.to_owned(),
        html: Html::new(),
        wide: true,
        markup: true,
    }
}

fn need(piece: Piece, by: &'static [&'static str]) -> Need {
    Need { piece, by }
}

fn ask(by: &'static str, sends: &'static str, answer: &'static str) -> Ask {
    Ask { by, sends, answer }
}

const ITSELF: &str = "The component again with the same id, settled and without `loads`: `events([settled.patch().into()])`.";
const PAGE: &str = "The regions that changed, and the signal `url` set to the address drawn, which Navigation puts in the address bar.";

/// A whole page, drawn with the kit: what the overview opens on.
pub fn sample() -> Entry {
    story!(Sample, "story/sample.html")
}

/// The containers whose markup is one element and a class.
pub fn containers() -> Vec<Entry> {
    vec![
        story!(Headings, "story/headings.html"),
        story!(Panel, "story/panel.html"),
        story!(RowsStory, "story/rows.html"),
        story!(Dense, "story/dense.html"),
        story!(ControlsStory, "story/controls.html"),
        story!(CompactRow, "story/compact_row.html"),
        story!(Prose, "story/prose.html"),
        story!(Codes, "story/codes.html"),
        story!(Waiting, "story/waiting.html"),
        story!(BarFoot, "story/bar_foot.html"),
    ]
}

/// Every component, whichever page it is on.
///
/// # Panics
///
/// Never: its QR code's link is short enough for a code.
#[must_use]
pub fn components() -> Vec<Component> {
    [
        icons(),
        buttons(),
        fields(),
        forms(),
        status(),
        messages(),
        content(),
        frame(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn icons() -> Vec<Component> {
    vec![Component {
        name: "Icon",
        needs: vec![],
        asks: vec![],
        entries: vec![
            entry!(kit::icon::HEART.svg(15)),
            entry!(kit::icon::HEART_FILLED.svg(24).label("favourite")),
            entry!(kit::icon::ALBUM.svg(48)),
        ],
    }]
}

fn buttons() -> Vec<Component> {
    vec![
        Component {
            name: "Button",
            needs: vec![
                need(Piece::Datastar, &["post", "get", "in_place"]),
                need(Piece::Confirm, &["confirm", "preview"]),
                need(Piece::Navigation, &["in_place"]),
            ],
            asks: vec![
                ask(
                    "post",
                    "`POST` to the URL when pressed, with the page's signals as JSON.",
                    "Whatever changed, as patches, and `kit::Flash::ok(…)` when nothing on the page shows it.",
                ),
                ask(
                    "sends",
                    "The same `POST`, carrying that form's fields in place of the signals.",
                    "As for `post`.",
                ),
                ask(
                    "get",
                    "`GET` the URL when pressed, with the page's signals in the query.",
                    "The fragment asked for, as a patch.",
                ),
                ask(
                    "confirm",
                    "Nothing until the person says yes; then the `POST`.",
                    "`kit::Confirm::close()` once the change is made, `kit::Confirm::error(…)` to say in the sheet why it was not, or `kit::Confirm::go(…)` when the page it was asked on is gone.",
                ),
                ask(
                    "preview",
                    "`GET` the preview's URL as the question opens, then the `POST` on yes.",
                    "`events(kit::Confirm::preview(plan))` to the first, which enables yes; as for `confirm` to the second.",
                ),
                ask(
                    "in_place",
                    "`GET` the link's address on a plain click. A modified click follows the link.",
                    PAGE,
                ),
            ],
            entries: vec![
                entry!(kit::Button::primary("connect")),
                entry!(kit::Button::bordered("bordered")),
                entry!(kit::Button::standard("standard")),
                entry!(kit::Button::quiet("quiet")),
                entry!(kit::Button::link("link")),
                entry!(kit::Button::over("next image").icon_only(kit::icon::CHEVRON_RIGHT)),
                entry!(kit::Button::bordered("disconnect").bad()),
                entry!(kit::Button::bordered("delete").bad().fill()),
                entry!(kit::Button::quiet("remove").bad()),
                entry!(kit::Button::bordered("filled").fill()),
                entry!(kit::Button::bordered("export").icon(kit::icon::EXPORT)),
                entry!(kit::Button::quiet("more").icon_only(kit::icon::MORE)),
                entry!(
                    kit::Button::quiet("play")
                        .icon_only(kit::icon::PLAY)
                        .toggles(kit::icon::PAUSE, false)
                ),
                entry!(
                    kit::Button::quiet("mute")
                        .icon_only(kit::icon::VOLUME)
                        .toggles(kit::icon::MUTED, true)
                ),
                entry!(kit::Button::bordered("re-tag").compact()),
                entry!(kit::Button::primary("apply").compact()),
                entry!(
                    kit::Button::quiet("pin")
                        .icon_only(kit::icon::PIN)
                        .compact()
                ),
                entry!(kit::Button::primary("connecting").busy(true)),
                entry!(kit::Button::bordered("disabled").disabled(true)),
                entry!(kit::Button::primary("sign in").href("#Button")),
                entry!(
                    kit::Button::link("load in place")
                        .href("/stub/place?button")
                        .in_place()
                ),
                entry!(kit::Button::primary("rescan").post("/stub/slow")),
                entry!(
                    kit::Button::bordered("retry")
                        .post("/stub/slow")
                        .busy_key("card-1")
                ),
                entry!(
                    kit::Button::bordered("next copy")
                        .post("/stub/slow?next")
                        .busy_key("card-1")
                ),
                entry!(
                    kit::Button::bordered("remove album")
                        .bad()
                        .post("/stub/slow")
                        .confirm(
                            "remove Held on the Tips of Fingers from the library?",
                            "remove"
                        )
                ),
                entry!(
                    kit::Button::quiet("close unpinned")
                        .post("/stub/slow")
                        .confirm("close every unpinned search?", "close them")
                        .detail("Pinned searches stay open; the rest lose their results.")
                        .yes_bad()
                ),
                entry!(
                    kit::Button::primary("rename files")
                        .post("/stub/slow")
                        .preview("/stub/preview", "rename three files?", "rename")
                ),
            ],
        },
        Component {
            name: "Menu",
            needs: vec![need(Piece::Datastar, &["item"])],
            asks: vec![],
            entries: vec![story!(MenuStory, "story/menu.html")],
        },
        Component {
            name: "Link",
            needs: vec![
                need(Piece::Datastar, &["in_place"]),
                need(Piece::Navigation, &["in_place"]),
            ],
            asks: vec![ask(
                "in_place",
                "`GET` its address on a plain click. A modified click follows the link.",
                PAGE,
            )],
            entries: vec![
                entry!(kit::Link::new("accounts", "#Link")),
                entry!(
                    kit::Link::new("load in place", "/stub/place")
                        .in_place()
                        .busy_key("story-place")
                ),
                story!(CardLink, "story/card.html"),
            ],
        },
    ]
}

fn fields() -> Vec<Component> {
    vec![
        Component {
            name: "Field",
            needs: vec![need(
                Piece::Datastar,
                &["loads", "submits", "bind", "clearable"],
            )],
            asks: vec![
                ask(
                    "loads",
                    "`GET` the URL as the page starts, standing as a skeleton until then.",
                    ITSELF,
                ),
                ask(
                    "submits",
                    "Its form, submitted as its value changes.",
                    "As for the form.",
                ),
            ],
            entries: vec![
                entry!(
                    kit::Field::password("token", "api token")
                        .placeholder("paste the token")
                        .hint("Stored sealed; the gateway never shows it again.")
                ),
                entry!(
                    kit::Field::url("server", "server url")
                        .value("htp://example")
                        .error("Not a URL: it must start with https://.")
                ),
                entry!(
                    kit::Field::textarea("notes", "notes")
                        .value("Text a person wrote keeps its Case.")
                        .warning("Saved on this device only.")
                ),
                entry!(
                    kit::Field::select(
                        "region",
                        "region",
                        [("eu-west", "eu-west"), ("us-east", "us-east")]
                    )
                    .value("us-east")
                ),
                entry!(
                    kit::Field::number("slots", "upload slots")
                        .value("4")
                        .min(0)
                        .max(20)
                        .short()
                ),
                entry!(
                    kit::Field::number("slots", "upload slots")
                        .value("4")
                        .compact()
                ),
                entry!(
                    kit::Field::text("a-genre", "genre")
                        .placeholder("leave as is")
                        .clearable("clear-genre", "clear")
                ),
                entry!(
                    kit::Field::select(
                        "show",
                        "which albums",
                        [("", "every album"), ("dups", "held more than once")]
                    )
                    .submits()
                ),
                entry!(
                    kit::Field::select("model", "model", ["…"])
                        .loads("/stub/model")
                        .id("story-model")
                ),
                story!(Group, "story/group.html"),
            ],
        },
        Component {
            name: "Input",
            needs: vec![need(Piece::Datastar, &["bind", "submits"])],
            asks: vec![],
            entries: vec![
                entry!(
                    kit::Input::text("split")
                        .placeholder("split on")
                        .label("separator")
                ),
                entry!(
                    kit::Input::text("split")
                        .placeholder("split on")
                        .label("separator")
                        .compact()
                ),
                entry!(
                    kit::Input::text("title")
                        .value("Holiday, 2024")
                        .placeholder("untitled")
                        .label("title")
                        .heading()
                ),
                entry!(
                    kit::Input::text("room")
                        .label("room")
                        .placeholder("bound to $room")
                        .bind("room")
                ),
            ],
        },
        Component {
            name: "Select",
            needs: vec![need(Piece::Datastar, &["bind", "submits"])],
            asks: vec![],
            entries: vec![
                entry!(
                    kit::Select::new("sort")
                        .options(["newest", "oldest"])
                        .selected("oldest")
                        .label("sort")
                ),
                entry!(
                    kit::Select::new("sort")
                        .options(["newest", "oldest"])
                        .label("sort")
                        .compact()
                        .submits()
                ),
            ],
        },
        Component {
            name: "Textarea",
            needs: vec![need(Piece::Datastar, &["bind", "submits"])],
            asks: vec![],
            entries: vec![
                entry!(
                    kit::Textarea::new("notes")
                        .rows(3)
                        .placeholder("notes")
                        .label("notes")
                        .bind("notes")
                ),
                entry!(
                    kit::Textarea::new("caption")
                        .placeholder("Add a caption")
                        .label("caption")
                        .inline()
                ),
            ],
        },
        Component {
            name: "Combo",
            needs: vec![],
            asks: vec![],
            entries: vec![
                entry!(kit::Combo::new(
                    kit::Input::search("query")
                        .value("Artist Album")
                        .label("search"),
                    kit::Button::primary("grab")
                )),
                entry!(
                    kit::Combo::new(
                        kit::Input::search("q")
                            .placeholder("filter")
                            .label("filter"),
                        kit::Button::bordered("go")
                    )
                    .compact()
                ),
            ],
        },
        Component {
            name: "FilterField",
            needs: vec![need(Piece::Datastar, &[])],
            asks: vec![],
            entries: vec![
                entry!(kit::FilterField::new(
                    kit::Input::search("q")
                        .placeholder("filter albums")
                        .label("filter"),
                    "clear"
                )),
                entry!(kit::FilterField::new(
                    kit::Input::search("q")
                        .placeholder("filter albums")
                        .value("polar bear")
                        .label("filter"),
                    "clear"
                )),
            ],
        },
        Component {
            name: "Stepper",
            needs: vec![need(Piece::Datastar, &[])],
            asks: vec![],
            entries: vec![entry!(kit::Stepper::new(
                kit::Input::number("slots")
                    .value("4")
                    .min(0)
                    .max(20)
                    .label("upload slots"),
                "fewer",
                "more"
            ))],
        },
        Component {
            name: "Slider",
            needs: vec![need(Piece::Datastar, &[])],
            asks: vec![],
            entries: vec![
                entry!(kit::Slider::new("volume").value(70)),
                entry!(kit::Slider::new("position").max(240).value(60).reach(150)),
                entry!(kit::Slider::new("volume").value(40).disabled(true)),
                story!(SliderOver, "story/slider_over.html"),
            ],
        },
        Component {
            name: "RepeatField",
            needs: vec![need(Piece::Datastar, &[])],
            asks: vec![],
            entries: vec![entry!(
                kit::RepeatField::new(
                    "magnet links",
                    kit::Input::url("magnet").placeholder("paste a magnet link"),
                    "add another",
                    "remove this link"
                )
                .values(["magnet:?xt=urn:btih:1", "magnet:?xt=urn:btih:2"])
                .paste("paste from the clipboard")
                .split_words()
                .hint("Paste several at once and each takes a row.")
            )],
        },
        Component {
            name: "Check",
            needs: vec![need(Piece::Datastar, &["bind"])],
            asks: vec![],
            entries: vec![
                entry!(kit::Check::new("lossless", "lossless only").checked(true)),
                entry!(kit::Check::radio("quality", "lossless", "lossless").checked(true)),
                entry!(kit::Check::radio("quality", "any", "any")),
                entry!(
                    kit::Check::new("path", "select Untrue")
                        .bare()
                        .value("/music/untrue")
                ),
                entry!(
                    kit::Check::radio("to", "", "a new album")
                        .picture_icon(kit::icon::PLUS)
                        .checked(true)
                ),
                entry!(
                    kit::Check::radio("to", "a1", "Holiday, 2024")
                        .picture("")
                        .detail("12 images · 48 MB")
                ),
                entry!(kit::Check::new("spares", "spares too").bind("spares")),
            ],
        },
        Component {
            name: "Choices",
            needs: vec![],
            asks: vec![],
            entries: vec![
                story!(
                    ChoicesStory,
                    "story/choices.html",
                    folders: Vec<&'static str> = vec![
                        "Films",
                        "Music",
                        "Lectures, 2019 to 2024, part 1 of 2 (the sound only)",
                        "Lectures, 2019 to 2024, part 2 of 2 (the sound only)",
                        "TV",
                    ]
                ),
                entry!(
                    kit::Choices::new("albums")
                        .choice(kit::Check::radio("album", "a1", "Holiday, 2024").checked(true))
                        .choice(kit::Check::radio("album", "a2", "Garden"))
                ),
                entry!(kit::Choices::new("folders").empty("this folder is empty")),
            ],
        },
        Component {
            name: "Toggle",
            needs: vec![need(Piece::Datastar, &["bind"])],
            asks: vec![],
            entries: vec![
                entry!(kit::Toggle::new("notify", "notify when done").checked(true)),
                entry!(kit::Toggle::new("lossy", "include lossy copies").bind("lossy")),
            ],
        },
        Component {
            name: "controls in a row",
            needs: vec![],
            asks: vec![],
            entries: vec![story!(Heights, "story/heights.html")],
        },
    ]
}

fn forms() -> Vec<Component> {
    vec![
        Component {
            name: "Form",
            needs: vec![need(Piece::Datastar, &["post", "get", "live"])],
            asks: vec![
                ask(
                    "post",
                    "`POST` to the action with its fields, once the browser finds them valid.",
                    "The form again with each `kit::Field::error(…)` when refused; when taken, what changed and `kit::Flash::ok(…)`.",
                ),
                ask(
                    "get",
                    "`GET` the action with its fields as the query.",
                    "The results' region, as a patch.",
                ),
                ask(
                    "live",
                    "The same request a third of a second after the person stops typing, each one cancelling the last.",
                    "As for `get`.",
                ),
                ask(
                    "plain",
                    "A `POST` the browser makes, with no script and no Datastar header. The route checks the request's origin itself.",
                    "A page, or a redirect to one.",
                ),
            ],
            entries: vec![
                story!(FormStory, "story/form.html"),
                story!(Search, "story/search.html"),
                story!(Actions, "story/actions.html"),
                story!(AskingForm, "story/asking_form.html"),
                story!(
                    Repeated,
                    "story/repeated.html",
                    credentials: Vec<(&'static str, &'static str)> = vec![
                        ("story-cred-github", "/stub/slow?github"),
                        ("story-cred-slack", "/stub/slow?slack"),
                    ]
                ),
            ],
        },
        Component {
            name: "Selection",
            needs: vec![need(Piece::Datastar, &[])],
            asks: vec![ask(
                "new",
                "What each action in it asks for with `sends`: the ticked rows' values under the selection's name, or `all=1`. With nothing ticked, nothing.",
                "The rows that changed. The answer does not need to untick the rest.",
            )],
            entries: vec![
                story!(
                    SelectionStory,
                    "story/selection.html",
                    albums: Vec<(&'static str, &'static str, &'static str)> = vec![
                        ("/music/untrue", "Burial: Untrue", ""),
                        ("/music/love", "Phace: Love Songs", "spare"),
                        ("/music/held", "Polar Bear: Held on the Tips of Fingers", ""),
                    ]
                ),
                story!(
                    SelectionInlineStory,
                    "story/selection_inline.html",
                    plays: Vec<&'static str> = vec!["Archangel", "Near Dark", "Ghost Hardware"]
                ),
                entry!(kit::Selection::new("story-bare", "path")),
            ],
        },
        Component {
            name: "SelectionCount",
            needs: vec![need(Piece::Datastar, &[])],
            asks: vec![],
            entries: vec![],
        },
        Component {
            name: "SelectionBar",
            needs: vec![need(Piece::Datastar, &[])],
            asks: vec![],
            entries: vec![],
        },
    ]
}

fn status() -> Vec<Component> {
    vec![
        Component {
            name: "Status",
            needs: vec![need(Piece::Datastar, &["loads", "busy_with"])],
            asks: vec![ask("loads", "`GET` the URL as the page starts.", ITSELF)],
            entries: vec![
                entry!(kit::Status::ok("connected")),
                entry!(kit::Status::warn("not configured")),
                entry!(kit::Status::bad("rejected")),
                entry!(kit::Status::wait("queued")),
                entry!(kit::Status::neutral("configured")),
                entry!(kit::Status::wait("checking").busy(true)),
                entry!(kit::Status::wait("last checked an hour ago").italic()),
                entry!(kit::Status::wait("busy with its card").busy_with("card-1")),
                entry!(
                    kit::Status::wait("checking")
                        .loads("/stub/status")
                        .id("story-status")
                ),
            ],
        },
        Component {
            name: "Meter",
            needs: vec![],
            asks: vec![],
            entries: vec![
                entry!(kit::Meter::new(40, 100).label("download")),
                entry!(kit::Meter::new(80, 100).tone(kit::Tone::Ok).label("scan")),
                entry!(kit::Meter::new(30, 100).tone(kit::Tone::Warn).label("disk")),
                entry!(
                    kit::Meter::new(60, 100)
                        .tone(kit::Tone::Bad)
                        .label("errors")
                ),
                entry!(kit::Meter::waiting().label("connecting")),
            ],
        },
        Component {
            name: "Transfer",
            needs: vec![need(Piece::Datastar, &[]), need(Piece::ServerClock, &[])],
            asks: vec![],
            entries: vec![
                entry!(
                    kit::Transfer::new(12_900_000_u64, 48_300_000_u64)
                        .rate(1_400_000_u64, STORY_AT)
                        .label("download")
                ),
                entry!(
                    kit::Transfer::new(31_000_000_u64, 48_300_000_u64)
                        .tone(kit::Tone::Warn)
                        .label("download")
                ),
                entry!(
                    kit::Transfer::new(31_000_000_u64, 48_300_000_u64)
                        .still("next file")
                        .label("download")
                ),
                entry!(
                    kit::Transfer::new(2_400_000_u64, 0_u64)
                        .rate(310_000_u64, STORY_AT)
                        .label("upload")
                ),
                entry!(
                    kit::Transfer::new(31_000_000_u64, 48_300_000_u64)
                        .rate(2_100_000_u64, STORY_AT)
                        .units(kit::Units::Decimal)
                        .label("upload")
                ),
                // Drawn with nothing done, for the page's script to feed by setting its data attributes.
                entry!(
                    kit::Transfer::new(0_u64, 0_u64)
                        .label("upload")
                        .id("story-upload")
                ),
            ],
        },
        Component {
            name: "Spinner",
            needs: vec![],
            asks: vec![],
            entries: vec![
                entry!(kit::Spinner::new()),
                entry!(kit::Spinner::new().label("loading the album")),
                entry!(kit::Spinner::new().large().label("buffering")),
            ],
        },
        Component {
            name: "Cover",
            needs: vec![need(Piece::Datastar, &[])],
            asks: vec![],
            entries: vec![
                story!(CoverStory, "story/cover.html"),
                entry!(
                    kit::Cover::with("story-picker")
                        .content(kit::Status::ok("held underneath"))
                        .busy(true)
                ),
            ],
        },
    ]
}

fn messages() -> Vec<Component> {
    vec![
            Component {
                name: "Notice",
                needs: vec![],
                asks: vec![],
                entries: vec![
                    entry!(kit::Notice::new("Saved. The next sign-in uses it.")),
                    entry!(kit::Notice::warn("The token expires in two days.")),
                    entry!(kit::Notice::bad("The server refused the token: 401.")
                        .action(kit::Button::bordered("retry").post("/stub/slow"))),
                    entry!(kit::Notice::warn("Unreachable since 14:02.").icon(kit::icon::WARNING)),
                ],
            },
            Component {
                name: "Empty",
                needs: vec![],
                asks: vec![],
                entries: vec![
                    entry!(kit::Empty::new("nothing downloading")
                        .detail("Albums you grab appear here.")
                        .icon(kit::icon::DOWNLOAD)),
                    entry!(kit::Empty::new("no rooms joined").compact()),
                ],
            },
            Component {
                name: "Flash",
                needs: vec![need(Piece::Datastar, &[])],
                asks: vec![],
                entries: vec![
                    placed(
                        "// once, in the shell\nkit::Flash::region().failed(\"That did not work.\").unreachable(\"No connection.\").sign_in(\"/login\")",
                    ),
                    placed(
                        "// from any handler\nevents([kit::Flash::ok(\"Moved 3 images.\").link(\"/a/x1\", \"open that album\").patch().into()])",
                    ),
                    entry!(kit::Button::bordered("say saved").get("/stub/flash")),
                    entry!(kit::Button::bordered("say it failed").get("/stub/failed")),
                    entry!(kit::Button::bordered("move with a link").get("/stub/moved")),
                    entry!(kit::Button::bordered("fail on the server").get("/stub/error")),
                    entry!(kit::Button::bordered("raise from script").datastar(
                        "on:click",
                        "dispatchEvent(new CustomEvent('kit-flash', {detail: {message: 'Raised by the page.', stays: true}}))"
                    )),
                ],
            },
            Component {
                name: "Toast",
                needs: vec![need(Piece::Datastar, &[])],
                asks: vec![],
                entries: vec![
                    placed(
                        "// from any handler\nevents([kit::Toast::new(id, \"burial-fan\").detail(\"have you got the vinyl rip?\").href(\"/chat\").dismiss(\"dismiss\").show().into()])",
                    ),
                    entry!(kit::Button::bordered("a message comes").get("/stub/toast")),
                    entry!(kit::Button::bordered("a download fails").get("/stub/toast?bad")),
                ],
            },
            Component {
                name: "Toasts",
                needs: vec![],
                asks: vec![],
                entries: vec![placed(
                    "// once, in the shell, with the flash region in it\n{% filter kit::wrap(kit::Toasts::new()) %}{{ kit::Flash::region() }}{% endfilter %}",
                )],
            },
            Component {
                name: "Drawer",
                needs: vec![need(Piece::Datastar, &[])],
                asks: vec![],
                entries: vec![
                    entry!(kit::Button::quiet("notifications")
                        .icon_only(kit::icon::BELL)
                        .count(2)
                        .opens_drawer("story-drawer")),
                    entry!(kit::Drawer::new("story-drawer", "notifications")
                        .close("close")
                        .body("A panel along the trailing edge. The page beside it can still be read.")),
                ],
            },
            Component {
                name: "Sheet",
                needs: vec![need(Piece::Datastar, &[])],
                asks: vec![
                    ask(
                        "loads",
                        "`GET` the URL each time a button opens it.",
                        "`kit::Sheet::fill(id, body)`. An error answer closes the sheet and leaves the failure to the flash region.",
                    ),
                    ask(
                        "action",
                        "What the button in its head asks.",
                        "`kit::Sheet::dismiss(id)` once the work is done, beside what changed.",
                    ),
                ],
                entries: vec![
                    entry!(kit::Button::primary("add a server").opens("story-sheet")),
                    entry!(kit::Sheet::new("story-sheet", "add a server")
                        .close("cancel")
                        .body("A dialog that rises from the bottom on a phone and is a centred panel elsewhere.")
                        .action(kit::Button::primary("add").closes("story-sheet"))),
                    entry!(kit::Button::bordered("move to…").opens("story-loads")),
                    entry!(kit::Sheet::new("story-loads", "move to").loads("/stub/sheet").close("close")),
                    entry!(kit::Button::bordered("open a wrapped sheet").opens("story-wrapped")),
                    story!(Wrapped, "story/wrap.html"),
                ],
            },
            Component {
                name: "Confirm",
                needs: vec![need(Piece::Datastar, &[])],
                asks: vec![],
                entries: vec![
                    placed("// once, in the shell\nkit::Confirm::new(\"cancel\")"),
                    entry!(kit::Button::bordered("ban")
                        .bad()
                        .post("/stub/slow")
                        .confirm("ban this user?", "ban")),
                ],
            },
    ]
}

fn content() -> Vec<Component> {
    vec![
            Component {
                name: "Card",
                needs: vec![],
                asks: vec![],
                entries: vec![
                    story!(TitledCard, "story/titled_card.html"),
                    entry!(kit::Card::new("too slow").trailing("12").tone(kit::Tone::Warn).about("The last 30 days.")),
                    entry!(kit::Card::new("burial-fan").tone(kit::Tone::Bad).status(kit::Status::bad("banned"))),
                    entry!(kit::Card::new("Living Room").heading(3).edge(kit::Tone::Ok).about("Playing here.")),
                    entry!(kit::Card::new("Untrue")
                        .within("Music", "#Card")
                        .within("Burial", "#Card")
                        .href("https://koan.rocks")
                        .new_tab()
                        .status(kit::Status::ok("shared"))
                        .status(kit::Status::warn("incomplete"))),
                ],
            },
            Component {
                name: "Pairs",
                needs: vec![],
                asks: vec![],
                entries: vec![
                    entry!(kit::Pairs::new()
                        .pair("format", "FLAC 24/96")
                        .pair("size", "1.2 GB")
                        .optional("label", None::<&str>)
                        .pair("source", kit::Button::link("soulseek").href("#Pairs"))),
                    entry!(kit::Pairs::new().pair("released", "2007").pair("label", "Hyperdub").tight()),
                    entry!(kit::Pairs::new().pair("codec", "FLAC").pair("bit depth", "24").dense()),
                    entry!(kit::Pairs::new()
                        .pair("01 track.flac", "01 Held on the Tips of Fingers.flac")
                        .pair("02 track.flac", "02 Fluffy.flac")
                        .stacked()),
                    story!(
                        PairsStory,
                        "story/pairs.html",
                        referrers: Vec<(&'static str, u32)> = vec![("example.com", 30), ("other sites", 12)]
                    ),
                ],
            },
            Component {
            name: "Pill",
            needs: vec![],
            asks: vec![],
            entries: vec![story!(Pills, "story/pills.html")],
        },
        Component {
            name: "Badge",
            needs: vec![],
            asks: vec![],
            entries: vec![
                entry!(kit::Badge::new("FLAC 24/96")),
                entry!(kit::Badge::new("lossless").accent(true)),
                entry!(kit::Badge::new("3:12").icon(kit::icon::PLAY)),
                story!(BadgeOver, "story/badge_over.html"),
            ],
        },
        Component {
            name: "Stars",
            needs: vec![],
            asks: vec![],
            entries: vec![
                entry!(kit::Stars::new(7, 5)),
                entry!(kit::Stars::new(8, 4)),
            ],
        },
        Component {
            name: "Strip",
            needs: vec![need(Piece::Datastar, &[])],
            asks: vec![],
            entries: vec![story!(StripStory, "story/strip.html")],
        },
        Component {
            name: "Viewer",
            needs: vec![need(Piece::Datastar, &[])],
            asks: vec![],
            entries: vec![entry!(kit::Viewer::new("story-viewer", "Pictures")
                .slides((1..=12).map(|n| kit::Slide::new("/stub/missing.jpg")
                    .alt(format!("Picture {n}"))
                    .caption(format!("A. Person, {n}")))))],
        },
        Component {
            name: "Artwork",
            needs: vec![need(Piece::Datastar, &["new"])],
            asks: vec![],
            entries: vec![story!(ArtworkStory, "story/artwork.html")],
        },
        Component {
                name: "List",
                needs: vec![],
                asks: vec![],
                entries: vec![
                    entry!(kit::List::new(["mail.example.com", "calendar.read", "an.unbroken.value.that.wraps.anywhere.rather.than.running.off.the.page"]).strong()),
                    entry!(kit::List::new(Vec::<&str>::new()).empty("no scopes asked for")),
                ],
            },
            Component {
                name: "Disclosure",
                needs: vec![need(Piece::Datastar, &["loads"])],
                asks: vec![ask(
                    "loads",
                    "`GET` the URL each time it opens, until an answer without `loads` replaces it.",
                    "Itself with the same id, open, holding its body; or `kit::Disclosure::fill(id, body)` to replace the body alone and be asked again next time.",
                )],
                entries: vec![
                    entry!(kit::Disclosure::new("connection details").body("What only some readers need.")),
                    entry!(kit::Disclosure::new("files").loads("/stub/files", "Reading…").id("story-files")),
                    story!(Summary, "story/summary.html"),
                ],
            },
            Component {
                name: "CopyField",
                needs: vec![need(Piece::Datastar, &[])],
                asks: vec![],
                entries: vec![
                    entry!(kit::CopyField::new("mcp url", "https://mcp.example.com/mcp/github", "copy").copied("copied")),
                    entry!(kit::CopyField::new("connector url", "https://mcp.example.com/mcp/github", "copy")
                        .copied("copied")
                        .description("Settings → Connectors → Add custom connector, paste this URL, and sign in when prompted.")
                        .id("story-connector")),
                    entry!(kit::CopyField::new("share link", "https://dither.example/a/x1", "copy").copied("copied").icon_only().name("link").id("story-share")),
                    entry!(kit::CopyField::new("album link", "https://dither.example/a/x1", "copy link").copied("copied").grows().name("album").id("story-grows")),
                ],
            },
            Component {
                name: "Time",
                needs: vec![need(Piece::ServerClock, &[])],
                asks: vec![],
                entries: vec![
                    entry!(kit::Time::millis(1_795_791_315_000)),
                    entry!(kit::Time::millis(1_795_791_315_000).date()),
                    entry!(kit::Time::millis(1_795_791_315_000).clock()),
                    entry!(kit::Time::millis(1_795_791_315_000).relative()),
                    entry!(kit::Time::millis(1_795_791_315_000).elapsed().as_of(1_795_791_562_000)),
                    entry!(kit::Time::millis(1_795_795_215_000).remaining().as_of(1_795_791_315_000)),
                ],
            },
            Component {
                name: "Qr",
                needs: vec![],
                asks: vec![],
                entries: vec![entry!(kit::Qr::new("https://koan.rocks/join/x1").expect("fits").label("invite link"))],
            },
    ]
}

fn frame() -> Vec<Component> {
    vec![
        Component {
            name: "Head",
            needs: vec![],
            asks: vec![],
            entries: vec![placed(
                include_str!("../../templates/story/shell.html").trim_end(),
            )],
        },
        Component {
            name: "TopBar",
            needs: vec![
                need(Piece::Datastar, &["in_place"]),
                need(Piece::Navigation, &["in_place"]),
            ],
            asks: vec![],
            entries: vec![
                entry!(kit::TopBar::new("dïther", "#TopBar").in_place()),
                story!(BareBar, "story/bare_bar.html"),
                story!(Frame, "story/topbar.html"),
            ],
        },
        Component {
            name: "Tabs",
            needs: vec![],
            asks: vec![],
            entries: vec![entry!(
                kit::Tabs::new("pages")
                    .scrolls()
                    .tab(kit::Tab::new("search", "/stub/place?search").in_place())
                    .tabs(
                        [
                            "downloads",
                            "uploads",
                            "library",
                            "triage",
                            "rooms",
                            "messages",
                            "users",
                            "bans",
                            "settings",
                            "log"
                        ]
                        .map(|page| kit::Tab::new(page, "/stub/place")
                            .current(page == "messages")
                            .in_place())
                    )
            )],
        },
        Component {
            name: "Tab",
            needs: vec![
                need(Piece::Datastar, &["in_place"]),
                need(Piece::Navigation, &["in_place"]),
            ],
            asks: vec![ask(
                "in_place",
                "`GET` its address on a plain click, as a `Link` does.",
                PAGE,
            )],
            entries: vec![
                entry!(
                    kit::Tab::new("Burial", "/stub/place?burial")
                        .current(true)
                        .in_place()
                ),
                entry!(
                    kit::Tab::new("Phace", "/stub/place?phace")
                        .count(12)
                        .action(
                            kit::Button::quiet("close")
                                .icon_only(kit::icon::CLOSE)
                                .compact()
                                .post("/stub/slow")
                        )
                ),
                entry!(kit::Tab::new("Moodymann", "/stub/place?moodymann").busy(true)),
                entry!(kit::Tab::new("Basic Channel", "/stub/place?basic").tone(kit::Tone::Bad)),
                entry!(
                    kit::Tab::new("Shackleton", "/stub/place?shackleton")
                        .count(31)
                        .italic()
                ),
                entry!(
                    kit::Tab::new(
                        "Godspeed You! Black Emperor Lift Your Skinny Fists Like Antennas to Heaven",
                        "/stub/place?godspeed"
                    )
                    .truncates()
                ),
            ],
        },
        Component {
            name: "Navigation",
            needs: vec![need(Piece::Datastar, &[])],
            asks: vec![ask(
                "new",
                "`GET` the address of any link pressed inside an element marked `data-kit-in-place`, and of the entry Back or Forward lands on.",
                PAGE,
            )],
            entries: vec![
                placed("// once, in the shell\nkit::Navigation::new()"),
                story!(InPlace, "story/in_place.html"),
            ],
        },
        Component {
            name: "Wash",
            needs: vec![],
            asks: vec![ask(
                "new",
                "`GET` the address in the `data-wash` or `data-wash-item` in front, for a page with the script (`Head::wash`).",
                "the picture the crate's `wash::Field` draws, as a PNG kept for good under its address",
            )],
            entries: vec![placed(
                "// once, in the shell, straight inside <body>\nkit::Wash::new()",
            )],
        },
        Component {
            name: "Wordmark",
            needs: vec![
                need(Piece::Datastar, &["in_place"]),
                need(Piece::Navigation, &["in_place"]),
            ],
            asks: vec![],
            entries: vec![
                entry!(kit::Wordmark::new("dïther", "#Wordmark").home_label("dïther: your albums")),
                entry!(kit::Wordmark::new("séanced", "/stub/place?home").in_place()),
            ],
        },
        Component {
            name: "SkipLink",
            needs: vec![],
            asks: vec![],
            entries: vec![placed(
                "// the first thing in the <body>, seen once Tab reaches it\nkit::SkipLink::new(\"skip to content\", \"main\")",
            )],
        },
        Component {
            name: "Footer",
            needs: vec![],
            asks: vec![],
            entries: vec![entry!(kit::Footer::new().body(kit::Release::new(
                "dïther",
                "0.18.6",
                "https://github.com/radiosilence/dither"
            )))],
        },
        Component {
            name: "Release",
            needs: vec![],
            asks: vec![],
            entries: vec![entry!(kit::Release::new(
                "séanced",
                "0.25.0",
                "https://github.com/radiosilence/seanced"
            ))],
        },
    ]
}
