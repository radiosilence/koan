//! The kit's components one at a time, each with the Rust that draws it:
//! what kit.koan.rocks shows of koan-kit. `examples/specimens.rs` draws each
//! offscreen, dark and light, beside an index of their code, so a picture and
//! the code under it come from one run.

use std::sync::Arc;

use gpui::prelude::*;
use gpui::*;

use crate::components::chart::{Axis, Chart, Legend, Series, Swatch};
use crate::components::field::FieldState;
use crate::components::*;
// Named, since GPUI has types of these names too.
use crate::components::{Inspector, Menu, Text};
use crate::theme::{Icon, KoanIcon, KoanStyled, Look, Space, Tone, TypeRole};

/// What draws a specimen.
type Draw = fn(&Look, &mut Window, &mut App) -> AnyElement;

/// One component in one state.
pub struct Specimen {
    /// The component's name.
    pub of: &'static str,
    /// How wide it is given, in points; a component as wide as what it holds
    /// takes `None`.
    pub width: Option<f32>,
    /// The Rust that draws it.
    pub code: &'static str,
    pub draw: Draw,
}

/// `"Button", 320.0, |look, window, cx| expression`: the specimen, and the
/// expression as its code.
macro_rules! specimen {
    ($of:literal, _, |$look:tt, $window:tt, $cx:tt| $body:expr) => {
        specimen!(@ $of, None, $look, $window, $cx, $body)
    };
    ($of:literal, $width:literal, |$look:tt, $window:tt, $cx:tt| $body:expr) => {
        specimen!(@ $of, Some($width), $look, $window, $cx, $body)
    };
    (@ $of:literal, $width:expr, $look:tt, $window:tt, $cx:tt, $body:expr) => {
        Specimen {
            of: $of,
            width: $width,
            code: stringify!($body),
            draw: |$look: &Look, $window: &mut Window, $cx: &mut App| {
                IntoElement::into_any_element($body)
            },
        }
    };
}

/// A specimen drawn alone on the window's ground.
pub struct SpecimenView(pub Draw, pub Option<f32>);

/// The space round a specimen, which the picture is trimmed to.
pub const MARGIN: f32 = 4.0;

impl Render for SpecimenView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(window, cx);
        let drawn = (self.0)(&look, window, cx);
        let held = match self.1 {
            Some(width) => div().w(px(width)).child(drawn),
            None => div().flex().items_start().child(drawn),
        };
        div()
            .size_full()
            .font_family(crate::theme::FONT_FAMILY)
            .bg(look.palette.bg.hsla())
            .text_role(TypeRole::Body, &look)
            .text_color(look.palette.ink.hsla())
            .p(px(MARGIN))
            .child(held)
    }
}

/// Every specimen, a component's together.
pub fn all() -> Vec<Specimen> {
    [basics(), forms(), feedback(), content(), page()]
        .into_iter()
        .flatten()
        .collect()
}

fn basics() -> Vec<Specimen> {
    vec![
        specimen!("Tone", _, |_, _, _| {
            Stack::row().space(Space::L).children([
                Text::new(TypeRole::Body).tone(Tone::Ink).child("ink"),
                Text::new(TypeRole::Body).tone(Tone::Strong).child("strong"),
                Text::new(TypeRole::Body).tone(Tone::Muted).child("muted"),
                Text::new(TypeRole::Body).tone(Tone::Accent).child("accent"),
                Text::new(TypeRole::Body).tone(Tone::Bad).child("bad"),
                Text::new(TypeRole::Body).tone(Tone::Ok).child("ok"),
                Text::new(TypeRole::Body).tone(Tone::Warn).child("warn"),
            ])
        }),
        specimen!("TypeRole", _, |_, _, _| {
            Stack::column().space(Space::S).children([
                Text::new(TypeRole::Display).child("display"),
                Text::new(TypeRole::Title).child("title"),
                Text::new(TypeRole::TitleSmall).child("title small"),
                Text::new(TypeRole::Body).child("body"),
                Text::new(TypeRole::Control).child("control"),
                Text::new(TypeRole::Meta).child("meta"),
                Text::new(TypeRole::Fine).child("fine"),
            ])
        }),
        specimen!("KoanIcon", _, |_, _, _| KoanIcon::new(Icon::Album)),
        specimen!("KoanIcon", _, |_, _, _| {
            KoanIcon::new(Icon::Favourited)
                .role(TypeRole::Title)
                .tone(Tone::Accent)
        }),
        specimen!("Button", _, |_, _, _| {
            Button::new("play", ButtonKind::Prominent)
                .label("Play")
                .icon(Icon::Play)
        }),
        specimen!("Button", _, |_, _, _| {
            Button::new("shuffle", ButtonKind::Standard)
                .label("Shuffle")
                .icon(Icon::Shuffle)
        }),
        specimen!("Button", _, |_, _, _| {
            Button::new("sign-out", ButtonKind::Bordered).label("Sign out")
        }),
        specimen!("Button", _, |_, _, _| {
            Button::new("sync", ButtonKind::Bordered)
                .label("Sync")
                .busy(true)
        }),
        specimen!("Button", _, |_, _, _| {
            Button::new("favourite", ButtonKind::Compact)
                .label("Favourite")
                .icon(Icon::Favourite)
        }),
        specimen!("Button", _, |_, _, _| {
            Button::new("token", ButtonKind::Link).label("Find your token")
        }),
        specimen!("Button", _, |_, _, _| {
            Button::new("clear", ButtonKind::Text).label("Clear")
        }),
        specimen!("Button", _, |_, _, _| {
            Button::new("next", ButtonKind::Icon)
                .label("Next")
                .icon(Icon::Next)
        }),
        specimen!("Button", _, |_, _, _| {
            Button::new("pause", ButtonKind::IconOutlined)
                .label("Pause")
                .icon(Icon::Pause)
        }),
        specimen!("Button", _, |_, _, _| {
            Button::new("forget", ButtonKind::Bordered)
                .label("Forget")
                .destructive(true)
        }),
        specimen!("Button", _, |_, _, _| {
            Button::new("sign-in", ButtonKind::Prominent)
                .label("Sign in")
                .disabled(true)
        }),
        specimen!("Stack", _, |_, _, _| {
            Stack::row()
                .space(Space::M)
                .items_center()
                .child(Button::new("save", ButtonKind::Prominent).label("Save"))
                .child(Button::new("revert", ButtonKind::Standard).label("Revert"))
        }),
        specimen!("Text", _, |_, _, _| {
            Text::new(TypeRole::Meta)
                .tone(Tone::Muted)
                .child("12 tracks · 48 min")
        }),
        specimen!("Text", _, |_, _, _| {
            Text::new(TypeRole::Fine)
                .tone(Tone::Bad)
                .icon(Icon::Warning)
                .child("Clips by 2.1 dB at full scale.")
        }),
        specimen!("Divider", 360.0, |_, _, _| Divider::horizontal()),
        specimen!("TwoLines", 300.0, |_, _, _| {
            TwoLines::new("syncing the library").subtitle("312 of 1,024 records")
        }),
        specimen!("ScrollArea", 280.0, |look, _, _| {
            div().h(look.spaced(120.0)).child(ScrollArea::new(
                "tracks",
                Stack::column().space(Space::S).children(
                    (1..=12).map(|n| Text::new(TypeRole::Body).child(format!("Track {n}"))),
                ),
            ))
        }),
    ]
}

fn forms() -> Vec<Specimen> {
    vec![
        specimen!("TextField", 320.0, |_, window, cx| {
            let name = cx.new(|cx| FieldState::new(window, cx).default_value("Sunday morning"));
            TextField::new(&name)
        }),
        specimen!("TextField", 320.0, |_, window, cx| {
            let search = cx.new(|cx| FieldState::new(window, cx).placeholder("search"));
            TextField::new(&search)
        }),
        specimen!("TextField", 320.0, |_, window, cx| {
            let password = cx.new(|cx| {
                FieldState::new(window, cx)
                    .masked(true)
                    .default_value("correct horse")
            });
            TextField::new(&password)
        }),
        specimen!("TextField", 320.0, |_, window, cx| {
            let status = cx.new(|cx| FieldState::new(window, cx).default_value("signing in…"));
            TextField::new(&status).disabled(true)
        }),
        specimen!("TextField", 320.0, |_, window, cx| {
            let port = cx.new(|cx| FieldState::new(window, cx).default_value("4533"));
            TextField::new(&port).width(FieldWidth::Number)
        }),
        specimen!("TextField", 320.0, |_, window, cx| {
            let address = cx.new(|cx| FieldState::new(window, cx).default_value("koan blit cc"));
            TextField::new(&address).error(true)
        }),
        specimen!("TextField", 320.0, |_, window, cx| {
            let year = cx.new(|cx| FieldState::new(window, cx).default_value("2014"));
            TextField::new(&year).compact().width(FieldWidth::Figure)
        }),
        specimen!("TextField", 320.0, |_, window, cx| {
            let title = cx.new(|cx| FieldState::new(window, cx).default_value("Sunday morning"));
            TextField::new(&title).in_place()
        }),
        specimen!("TextArea", 320.0, |_, window, cx| {
            let curve = cx.new(|cx| {
                FieldState::new(window, cx)
                    .rows(4)
                    .default_value("20 -1.2\n100 0.4\n1000 0.0\n10000 -2.1")
            });
            TextArea::new(&curve)
        }),
        specimen!("FilterField", 320.0, |_, window, cx| {
            let filter = cx.new(|cx| FieldState::new(window, cx).default_value("low"));
            FilterField::new(&filter).fill()
        }),
        specimen!("SuggestionRow", 320.0, |_, _, _| {
            SuggestionRow::new("record", "Low Tide Arcade")
                .detail("Polar Bear")
                .figure("2014")
                .icon(Icon::Album)
                .lit(true)
        }),
        specimen!("Toggle", 320.0, |_, _, _| Toggle::new(
            "gapless", "Gapless", true
        )),
        specimen!("Toggle", 320.0, |_, _, _| Toggle::new(
            "fade",
            "Fade on pause",
            false
        )),
        specimen!("Toggle", 320.0, |_, _, _| {
            Toggle::new("locked", "Locked", true).disabled(true)
        }),
        specimen!("IconToggle", _, |_, _, _| {
            IconToggle::new("grouped", Icon::Album, "Group by record", true)
        }),
        specimen!("Segmented", _, |_, _, _| {
            Segmented::new("filter", ["All", "Favourites", "Lossless"], 0)
        }),
        specimen!("Picker", _, |_, _, _| {
            Picker::new("sort", ["Title", "Artist", "Year added"], Some(1))
        }),
        specimen!("ChoiceCards", 560.0, |_, _, _| {
            ChoiceCards::new("music", Some(0))
                .named("where is your music")
                .card(
                    Icon::Laptop,
                    "On this computer",
                    Some("Folders of music files, or a drive it reaches."),
                )
                .card(Icon::Server, "On a server", Some("Played from here."))
        }),
        specimen!("Slider", 360.0, |_, _, _| {
            Slider::new("position", 0.38).ends("1:24", "-2:17")
        }),
        specimen!("Level", 320.0, |_, _, _| Level::new("volume", 40, 100)
            .numbered()),
        specimen!("Stepper", _, |_, _, _| {
            Stepper::new("buffer", "Buffer", 4, 1..=8).shown("4 s")
        }),
        specimen!("Form", 560.0, |look, _, _| {
            Form::new("library")
                .section(
                    FormSection::titled("Library")
                        .row(FormRow::new("Folder").value("~/Music"))
                        .row(FormRow::new("Watch for changes").value("on"))
                        .footer("A folder is rescanned when its files change."),
                )
                .build(look)
        }),
        specimen!("FormRow", 560.0, |_, _, _| {
            FormRow::new("Output").value("Built-in Output")
        }),
        specimen!("FormRow", 560.0, |_, _, _| {
            FormRow::new("Server")
                .control(Button::new("leave", ButtonKind::Bordered).label("Sign out"))
        }),
        specimen!("SelectionBar", 560.0, |_, _, _| {
            SelectionBar::new("3 picked")
                .verb("play", "play", |_, _, _| {})
                .verb("queue", "add to queue", |_, _, _| {})
                .on_done(|_, _, _| {})
        }),
    ]
}

fn feedback() -> Vec<Specimen> {
    vec![
        specimen!("Status", _, |_, _, _| {
            Stack::row().space(Space::L).children([
                Status::new("connected", Tone::Ok),
                Status::new("out of date", Tone::Warn),
                Status::new("refused", Tone::Bad),
                Status::new("queued", Tone::Muted),
                Status::new("configured", Tone::Ink),
            ])
        }),
        specimen!("Status", _, |_, _, _| {
            Status::new("checking", Tone::Muted).busy(true)
        }),
        specimen!("StatusLine", 420.0, |_, _, _| {
            StatusLine::new("Signed in.", Tone::Muted, Some(Icon::Success))
        }),
        specimen!("StatusLine", 420.0, |_, _, _| {
            StatusLine::new(
                "Could not reach the server.",
                Tone::Bad,
                Some(Icon::WarningFilled),
            )
        }),
        specimen!("Banner", 560.0, |_, _, _| {
            Banner::new(Icon::Warning, "Signed out of your server", Tone::Bad)
                .action("sign in", |_, _, _| {})
        }),
        specimen!("Banner", 560.0, |_, _, _| {
            Banner::new(Icon::Speaker, "Waiting for USB DAC…", Tone::Muted)
                .action("retry", |_, _, _| {})
                .action("cancel", |_, _, _| {})
        }),
        specimen!("EmptyState", 420.0, |look, _, _| {
            div().h(look.spaced(170.0)).child(
                EmptyState::new(Icon::Playlist, "No playlists")
                    .detail("Make one from the queue, or drop tracks here."),
            )
        }),
        specimen!("Badge", _, |_, _, _| Badge::new("FLAC 24/96")),
        specimen!("Badge", _, |_, _, _| Badge::new("Bit-perfect").accent(true)),
        specimen!("ProgressBar", 320.0, |_, _, _| ProgressBar::new(
            "scan",
            Some(0.62)
        )),
        specimen!("ProgressRing", _, |look, _, _| {
            ProgressRing::new(Some(0.75), look.color(Tone::Muted))
        }),
        specimen!("ProgressRow", 260.0, |_, _, _| {
            ProgressRow::new("scan", "Scanning")
                .counts("1,204 of 5,120")
                .detail("Low Tide Arcade")
                .fraction(Some(0.24))
                .on_stop(|_, _, _| {})
        }),
        specimen!("Meter", 320.0, |_, _, _| Meter::new("space", 0.4)),
        specimen!("UsageBar", 360.0, |_, _, _| {
            UsageBar::new("storage")
                .capacity(Some(10.0))
                .kind(4.2, "saved 4.2 GB", Tone::Accent)
                .faint_kind(2.1, "cached to play 2.1 GB", Tone::Muted)
        }),
        specimen!("Spinner", _, |look, _, _| Spinner::new(look.spaced(24.0))),
        specimen!("Placeholder", _, |look, _, _| Placeholder::new(
            look.spaced(64.0)
        )),
        specimen!("MenuPanel", 260.0, |_, _, _| {
            MenuPanel::new()
                .child(MenuRow::new("off", "Off").checked(true))
                .child(MenuRow::new("quarter", "In 15 minutes").checked(false))
                .child(MenuRow::new("playlist", "Add to playlist").opens(true))
                .child(
                    MenuRow::new("forget", "Forget")
                        .icon(Icon::Clear)
                        .destructive(true),
                )
        }),
        specimen!("Menu", 340.0, |_, window, cx| {
            Menu::build(window, cx, |menu, _, _| {
                menu.section("output")
                    .item(
                        MenuEntry::new("system default")
                            .icon(Icon::Output)
                            .rich("whatever the system plays through")
                            .checked(false)
                            .on_click(|_, _, _| {}),
                    )
                    .item(
                        MenuEntry::data("Living room")
                            .icon(Icon::Speaker)
                            .rich("WiiM Pro · upnp")
                            .checked(true)
                            .on_click(|_, _, _| {}),
                    )
                    .note("ReplayGain does not apply there.")
            })
        }),
        specimen!("a sheet", 480.0, |look, _, _| {
            sheet::panel("rename", look).child(
                sheet::body("rename-body", look)
                    .head(sheet::head(
                        "rename the playlist",
                        vec![
                            Button::new("cancel", ButtonKind::Compact)
                                .label("cancel")
                                .into_any_element(),
                            Button::new("rename", ButtonKind::Prominent)
                                .label("rename")
                                .into_any_element(),
                        ],
                        look,
                    ))
                    .child(Text::new(TypeRole::Control).child("Sunday morning becomes Sunday.")),
            )
        }),
        specimen!("Tooltip", _, |_, _, cx| cx
            .new(|_| Tooltip::new("add to queue"))),
        specimen!("CommandBar", 600.0, |look, window, cx| {
            let query = cx.new(|cx| FieldState::new(window, cx).default_value("polar"));
            div().relative().h(look.spaced(300.0)).child(
                CommandBar::new("search", CommandBar::field(&query)).results(
                    CommandResults::new("results")
                        .section(
                            "Records",
                            vec![
                                SuggestionRow::new("peepers", "Peepers")
                                    .detail("Polar Bear")
                                    .figure("2010")
                                    .icon(Icon::Album),
                            ],
                        )
                        .lit(Some(0))
                        .key("↩", "play")
                        .key("esc", "clear"),
                ),
            )
        }),
        specimen!("Steps", 560.0, |_, _, _| {
            Steps::new("setup", ["welcome", "your music", "sharing", "keys"], 2)
        }),
        specimen!("CheckItem", 560.0, |_, _, _| {
            CheckItem::new("installed", Check::Done, "Tailscale is installed")
        }),
        specimen!("CheckItem", 560.0, |_, _, _| {
            CheckItem::new("running", Check::ToDo, "Tailscale is running")
                .detail("Open Tailscale and sign in.")
                .action(Button::new("open", ButtonKind::Bordered).label("Open Tailscale"))
        }),
    ]
}

fn content() -> Vec<Specimen> {
    vec![
        specimen!("TableRow", 560.0, |_, _, _| {
            TableRow::new("track", RowKind::Text)
                .title(Text::new(TypeRole::Body).child("Neon Breakwater"))
                .line(
                    Text::new(TypeRole::Meta)
                        .tone(Tone::Muted)
                        .child("Low Tide Arcade"),
                )
                .figure(
                    48.0,
                    Text::new(TypeRole::Meta).tone(Tone::Muted).child("5:17"),
                )
        }),
        specimen!("TableRow", 560.0, |_, _, _| {
            TableRow::new("picked", RowKind::Line)
                .selected(true)
                .title(Text::new(TypeRole::Body).child("A picked row of one line"))
        }),
        specimen!("ListRow", 560.0, |_, _, _| {
            ListRow::new("track")
                .number("3")
                .title("Coin Return")
                .detail("Low Tide Arcade")
                .figure("4:02")
        }),
        specimen!("ListRow", 560.0, |_, _, _| {
            ListRow::new("playing")
                .number("4")
                .title("Neon Breakwater")
                .detail("Low Tide Arcade")
                .figure("5:17")
                .playing(true)
        }),
        specimen!("DenseTable", 420.0, |_, _, _| {
            DenseTable::new(vec![
                Column::fixed(80.0, Align::End),
                Column::fixed(80.0, Align::End),
                Column::flex(),
            ])
            .header(["Hz", "dB", "Type"])
            .rows([
                DenseRow::new().cell("105").cell("+4.5").cell("low shelf"),
                DenseRow::new().cell("1,200").cell("-2.0").cell("peak"),
            ])
        }),
        specimen!("SectionHeading", 560.0, |_, _, _| {
            SectionHeading::new("Records").count("12")
        }),
        specimen!("Pill", _, |_, _, _| Pill::new(
            "artist",
            Icon::Artist,
            "Polar Bear"
        )),
        specimen!("Chip", _, |_, _, _| Chip::new("dac", "Topping E30")),
        specimen!("Cover", _, |look, _, _| {
            Cover::new(
                CoverArt::Colour(hsla(0.05, 0.6, 0.45, 1.0)),
                look.spaced(96.0),
            )
        }),
        specimen!("Cover", _, |look, _, _| {
            Cover::new(CoverArt::Missing, look.spaced(96.0))
        }),
        specimen!("Masthead", _, |look, _, _| {
            let room = size(look.spaced(360.0), look.spaced(170.0));
            Masthead::new(
                "masthead",
                room,
                "show the picture",
                "A. N. Other",
                |_, _, _| {},
            )
            .art(CoverArt::Colour(hsla(0.05, 0.6, 0.25, 1.0)))
            .header(
                PageHeader::data("Polar Bear")
                    .lead(PlayButton::new("masthead-play", "play"))
                    .detail("6 albums"),
            )
        }),
        specimen!("Strip", _, |look, _, _| {
            let (side, gap) = (look.spaced(96.0), look.spaced(12.0));
            let state = StripState::default();
            Strip::new(
                "strip",
                "pictures",
                &state,
                (side, gap, 3),
                7,
                move |ix, _, _, _| {
                    let hue = hsla(ix as f32 / 7.0, 0.4, 0.45, 1.0);
                    Cover::new(CoverArt::Colour(hue), side).into_any_element()
                },
            )
        }),
        specimen!("TileArt", _, |look, _, _| {
            TileArt::new(
                "record",
                look.spaced(140.0),
                TileSleeve::Colour(hsla(0.55, 0.5, 0.45, 1.0)),
            )
            .codec(Some("FLAC".into()))
            .heart(true, false, true)
        }),
        specimen!("Heart", _, |_, _, _| Heart::new("heart", true)),
        specimen!("Stars", _, |_, _, _| Stars::new("stars", 7, 5)),
        specimen!("PlayingBars", _, |look, _, _| {
            let levels = BarLevels::new();
            levels.hold([0.7, 0.45, 0.25]);
            PlayingBars::new(look.accent.hsla(), move |_, _, _| Some(levels.clone()))
        }),
        specimen!("DetailGroup", 480.0, |_, _, _| {
            DetailGroup::new("File")
                .row("Format", "FLAC 24/96")
                .row("Size", "48.2 MB")
                .row("Path", "~/Music/Low Tide Arcade/03 Neon Breakwater.flac")
        }),
        specimen!("Disclosure", 480.0, |_, _, _| {
            Disclosure::new("advanced", "Advanced").open(true).child(
                Text::new(TypeRole::Control).child("The port other devices reach this one at."),
            )
        }),
        specimen!("CopyField", 420.0, |_, _, _| {
            CopyField::new("address", "server address", "https://koan.example.org")
                .description("Type this into the app you are signing in.")
        }),
        specimen!("CopyText", _, |_, _, _| {
            CopyText::new("link", "koan.rocks/pair/7KQ2-M9XD").help("copy the link")
        }),
        specimen!("CopyButton", _, |_, _, _| {
            CopyButton::new("copy", "copy link", "https://koan.rocks/s/abc")
        }),
        specimen!("Chart", 560.0, |look, _, _| {
            let days: Arc<[f64]> = (0..120).map(f64::from).collect();
            let plays: Vec<f64> = days
                .iter()
                .map(|day| 50.0 + 18.0 * (day / 14.0).sin())
                .collect();
            Chart::new("plays", Axis::linear(0.0, 119.0), Axis::linear(0.0, 100.0))
                .height(px(180.0))
                .series([Series::line("plays", days, plays)
                    .width(2.0)
                    .color(look.accent.hsla())])
                .legend(Legend::new().key("Plays", Swatch::line(look.accent.hsla())))
        }),
        specimen!("Sparkline", _, |look, _, _| {
            Sparkline::new(
                (0..64)
                    .map(|at| (f64::from(at) / 6.0).sin() * 4.0)
                    .collect(),
                6.0,
                look.accent.hsla(),
            )
        }),
    ]
}

fn page() -> Vec<Specimen> {
    vec![
        specimen!("Page", 640.0, |look, _, _| {
            let form = Form::new("playback").section(
                FormSection::titled("playback")
                    .row(Toggle::new("shuffle", "shuffle", true))
                    .row(FormRow::new("quality").control(Segmented::new(
                        "quality",
                        ["original", "high", "low"],
                        0,
                    )))
                    .footer("Low quality is used only on a metered connection."),
            );
            div().h(look.spaced(300.0)).child(
                Page::new(PageHeader::new("playback").detail("this device")).body(form.build(look)),
            )
        }),
        specimen!("PageHeader", 600.0, |_, _, _| {
            PageHeader::new("albums")
                .detail(
                    Text::new(TypeRole::Control)
                        .tone(Tone::Muted)
                        .child("5,123 albums"),
                )
                .action(PlayButton::new("play", "play"))
                .action(ShuffleButton::new("shuffle", "albums"))
        }),
        specimen!("Toolbar", 600.0, |_, _, _| {
            Toolbar::new()
                .leading(ToolbarButton::new("sidebar", Icon::Sidebar, "sidebar"))
                .leading(ToolbarButton::new("back", Icon::Back, "back"))
                .principal(ToolbarTitle::new("queue"))
                .trailing(ToolbarButton::new("lyrics", Icon::Lyrics, "lyrics").selected(true))
        }),
        specimen!("TabStrip", 600.0, |_, _, _| {
            TabStrip::new()
                .tab(Icon::Album, "Library", true, |_, _, _| {})
                .tab(Icon::Server, "Server", false, |_, _, _| {})
                .tab(Icon::Speaker, "Playback", false, |_, _, _| {})
        }),
        specimen!("AccessoryBar", 420.0, |look, _, _| {
            AccessoryBar::new("sync")
                .progress(0.4, None)
                .child(Cover::new(
                    CoverArt::Colour(hsla(0.55, 0.5, 0.45, 1.0)),
                    AccessoryBar::picture(look),
                ))
                .child(TwoLines::new("syncing").subtitle("312 of 1,024 records"))
                .child(
                    ControlGroup::new()
                        .control(Button::icon_only("pause", Icon::Pause, "pause"))
                        .control(Button::icon_only("stop", Icon::Clear, "stop")),
                )
        }),
        specimen!("NavRow", 240.0, |_, _, _| {
            NavRow::new("queue", "Queue")
                .icon(Icon::QueueSection)
                .selected(true)
        }),
        specimen!("NavRow", 240.0, |_, _, _| {
            NavRow::new("albums", "Albums").icon(Icon::Album)
        }),
        specimen!("NavHeading", 240.0, |_, _, _| NavHeading::new("Playlists")),
        specimen!("NavNote", 240.0, |_, _, _| NavNote::new(
            "12 playlists",
            Tone::Muted
        )),
        specimen!("StatusBlock", 260.0, |_, _, _| {
            StatusBlock::new()
                .line(Icon::Server, "connected", Tone::Muted)
                .figure("5,123 tracks")
        }),
        specimen!("SplitView", 600.0, |look, _, _| {
            div().h(look.spaced(110.0)).child(
                SplitView::new("split", px(180.0), px(120.0), px(400.0), px(220.0))
                    .leading(NavRow::new("queue", "Queue").selected(true))
                    .trailing(PageHeader::new("queue")),
            )
        }),
        specimen!("Inspector", 320.0, |look, _, _| {
            div()
                .h(look.spaced(220.0))
                .child(Inspector::new("lyrics").body(SyncedLines::new(
                    "lines",
                    vec![
                        "low tide, and the lights".into(),
                        "are coming up the wall".into(),
                        "count the coins again".into(),
                    ],
                    Some(1),
                )))
        }),
    ]
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_pictures_are_of_these_specimens() {
        let index: serde_json::Value =
            serde_json::from_str(include_str!("../../../../site/kit/specimens.json")).unwrap();
        // Where the compiler breaks the lines is its own affair.
        let plain = |code: &str| code.split_whitespace().collect::<String>();
        let drawn: Vec<_> = index
            .as_array()
            .unwrap()
            .iter()
            .map(|each| {
                (
                    each["of"].as_str().unwrap(),
                    plain(each["code"].as_str().unwrap()),
                )
            })
            .collect();
        let specimens = super::all();
        let written: Vec<_> = specimens
            .iter()
            .map(|each| (each.of, plain(each.code)))
            .collect();
        assert!(
            drawn == written,
            "a specimen changed: run `mise run kit:specimens` on a Mac"
        );
    }
}
