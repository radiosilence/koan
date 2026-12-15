//! The storybook's pages for containers and moving parts: collections,
//! tables and lists, panels and sheets, motion and drag, and a guided
//! flow's parts.

use crate::components::field::FieldState as InputState;
use gpui::prelude::*;
use gpui::*;

use super::{Story, StoryContent, text};
use crate::components::{
    Align, BarLevels, Burst, Check, CheckItem, ChoiceCards, Collection, CollectionSection,
    CollectionWidth, Column, CommandBar, CommandResults, CopyButton, CopyText, CoverArt, DenseRow,
    DenseTable, DetailGroup, DragChip, DropTarget, EmptyState, FadeIn, FilterField, Form, FormRow,
    FormSection, Glide, Inspector, KoanContextMenu, MenuEntry, Mosaic, NavHeading, NavNote, NavRow,
    PageHeader, Pill, PlayButton, PlayingBars, Prism, QrCode, Reveal, RowKind, RowList,
    RowListState, SectionHeader, SectionHeading, Sheen, ShuffleButton, Slider, SplitView, Steps,
    SuggestionHeading, SuggestionPanel, SuggestionRow, SyncedLines, TableRow, TileArt, TileGrid,
    TileSleeve, Viewer, link_action, link_text, name_line, plain_text, table_list,
};
use crate::components::{
    ChainEnd, ChainJoin, ChainLink, ChainSlot, ChainStage, Divider, FieldLead, FieldWidth, Stack,
    Text, TextField,
};
use crate::theme::{HAIRLINE, Icon, KoanStyled, Look, Space, Tone, TypeRole};

/// What the components on these pages hold.
pub struct State {
    collection: CollectionWidth,
    filter: Entity<InputState>,
    /// One field each for the widths, since fields over one state would
    /// share its geometry and select against whichever painted last.
    widths: [Entity<InputState>; 4],
    command: Entity<InputState>,
    rows: RowListState,
    split: Pixels,
    line: usize,
    picked: [bool; 3],
    arriving: bool,
    dropped: usize,
    viewing: bool,
    bars: BarLevels,
    qr: QrCode,
    prism: Prism,
    confetti: Burst,
    sweep: Burst,
    sticker: Burst,
    glide: Glide,
    choice: Option<usize>,
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<StoryContent>) -> Self {
        let rows = RowListState::new();
        rows.reset(LIST.len() * 4, RowKind::Text);
        let bars = BarLevels::new();
        bars.hold([0.7, 0.45, 0.25]);
        Self {
            collection: CollectionWidth::default(),
            filter: cx.new(|cx| InputState::new(window, cx).default_value("low")),
            widths: [
                "1984",
                "4533",
                "polar bear",
                "https://pics.example/albums/w1xn5c",
            ]
            .map(|value| cx.new(|cx| InputState::new(window, cx).default_value(value))),
            command: cx.new(|cx| InputState::new(window, cx).default_value("polar")),
            rows,
            split: px(220.0),
            line: 2,
            picked: [true, false, false],
            arriving: true,
            dropped: 0,
            viewing: false,
            bars,
            qr: sample_code(),
            prism: Prism::new(),
            confetti: Burst::confetti(),
            sweep: Burst::sweep(),
            sticker: Burst::sticker(),
            glide: {
                let glide = Glide::new();
                glide.set(0.62, 0.0, std::time::Instant::now());
                glide
            },
            choice: None,
        }
    }
}

/// A drag of three tracks, as the storybook's drop target expects.
struct Dragged;

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        DragChip::new("3 tracks").sleeve(CoverArt::Colour(WARM))
    }
}

const WARM: Hsla = Hsla {
    h: 0.05,
    s: 0.6,
    l: 0.45,
    a: 1.0,
};
const COOL: Hsla = Hsla {
    h: 0.55,
    s: 0.5,
    l: 0.4,
    a: 1.0,
};

const LIST: [(&str, &str, &str); 3] = [
    ("Shoreline Pinball", "Low Tide Arcade", "3:41"),
    ("Coin Return", "Low Tide Arcade", "4:02"),
    ("Neon Breakwater", "Low Tide Arcade", "5:17"),
];

const LYRICS: [&str; 6] = [
    "the tide pulls the lights out",
    "one coin at a time",
    "we kept the high score",
    "under the boardwalk",
    "and the sea took the rest",
    "♪",
];

impl StoryContent {
    fn update(
        entity: &Entity<StoryContent>,
        change: impl Fn(&mut StoryContent) + 'static,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        let entity = entity.clone();
        move |_, _, cx| {
            entity.update(cx, |story, cx| {
                change(story);
                cx.notify();
            })
        }
    }

    pub(super) fn more(
        &mut self,
        look: &Look,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let entity = cx.entity();
        let frame = |height: f32| {
            div()
                .h(look.spaced(height))
                .border(HAIRLINE)
                .border_color(look.palette.rule.hsla())
        };
        match self.story {
            Story::Collections => {
                let grid = self
                    .more
                    .collection
                    .grid(look)
                    .unwrap_or_else(|| TileGrid::for_width(look.spaced(800.0), &look.scale));
                let picked = self.more.picked;
                let pills = ["Low Tide Arcade", "Polar Bear", "Phace"]
                    .into_iter()
                    .enumerate()
                    .map(|(index, name)| {
                        Pill::new(("story-pill", index), Icon::Artist, name)
                            .ticking(picked[index])
                            .on_click(Self::update(&entity, move |story| {
                                story.more.picked[index] = !story.more.picked[index];
                            }))
                    });
                let tiles = [WARM, COOL, WARM]
                    .into_iter()
                    .enumerate()
                    .map(|(index, colour)| {
                        div()
                            .flex()
                            .flex_col()
                            .gap(look.space(Space::Xs))
                            .child(TileArt::new(
                                ("grid-tile", index),
                                grid.side,
                                TileSleeve::Colour(colour),
                            ))
                            .child(text(
                                ["Low Tide Arcade", "Breakwater", "Coin Return"][index],
                                TypeRole::Control,
                                Tone::Ink,
                                look,
                            ))
                            .into_any_element()
                    });
                let rows = LIST
                    .into_iter()
                    .enumerate()
                    .map(|(index, (title, artist, length))| {
                        TableRow::new(("story-collection-row", index), RowKind::Text)
                            .title(text(title, TypeRole::Body, Tone::Ink, look))
                            .line(text(artist, TypeRole::Meta, Tone::Muted, look))
                            .figure(48.0, text(length, TypeRole::Meta, Tone::Muted, look))
                            .into_any_element()
                    });
                vec![
                    SectionHeader::new("Page header with play and shuffle").into_any_element(),
                    PageHeader::new("Low Tide Arcade")
                        .art(Mosaic::new(
                            vec![
                                CoverArt::Colour(WARM),
                                CoverArt::Colour(COOL),
                                CoverArt::Loading,
                                CoverArt::Missing,
                            ],
                            look.spaced(120.0),
                        ))
                        .detail(text(
                            "12 tracks · 48 min",
                            TypeRole::Control,
                            Tone::Muted,
                            look,
                        ))
                        .action(PlayButton::new("story-play", "play"))
                        .action(ShuffleButton::new("story-shuffle", "Low Tide Arcade"))
                        .action(PlayButton::new("story-play-loading", "play").loading(true))
                        .into_any_element(),
                    SectionHeader::new("A collection: pills, tiles and rows").into_any_element(),
                    frame(520.0)
                        .child(
                            Collection::new("story-collection", &self.more.collection)
                                .section(CollectionSection::pills(
                                    SectionHeading::new("Artists").count("3"),
                                    pills,
                                ))
                                .section(CollectionSection::tiles(
                                    SectionHeading::new("Records")
                                        .count("3")
                                        .on_open("story-records-open", |_, _, _| {}),
                                    grid,
                                    tiles,
                                ))
                                .section(CollectionSection::rows(
                                    SectionHeading::new("Tracks"),
                                    rows,
                                )),
                        )
                        .into_any_element(),
                    SectionHeader::new("An empty collection").into_any_element(),
                    frame(200.0)
                        .child(
                            Collection::new("story-empty", &CollectionWidth::default()).empty(
                                EmptyState::new(Icon::Favourite, "No favourites")
                                    .detail("Hearts put records, artists and tracks here."),
                            ),
                        )
                        .into_any_element(),
                ]
            }
            Story::Lists => {
                let ink = look.palette.ink.hsla();
                vec![
                    SectionHeader::new(
                        "The scrollbar: shown as it scrolls or under the pointer, faded out after a rest",
                    )
                    .into_any_element(),
                    div()
                        .w(look.spaced(260.0))
                        .h(look.spaced(160.0))
                        .border(look.hairline)
                        .border_color(look.palette.rule.hsla())
                        .child(crate::components::ScrollArea::new(
                            "story-scrollbar",
                            div().flex().flex_col().children((1..=40).map(|n| {
                                div()
                                    .px(look.space(Space::M))
                                    .py(look.space(Space::Xs))
                                    .text_role(TypeRole::Body, look)
                                    .text_color(look.palette.ink.hsla())
                                    .child(format!("Track {n}"))
                            })),
                        ))
                        .into_any_element(),
                    SectionHeader::new("Navigation headings and notes").into_any_element(),
                    div()
                        .w(look.spaced(240.0))
                        .flex()
                        .flex_col()
                        .child(NavHeading::new("Playlists"))
                        .child(NavRow::new("story-nav-1", "Sunday morning").icon(Icon::Playlist))
                        .child(NavNote::new("Signed out of your server", Tone::Bad))
                        .child(NavNote::new("12 playlists", Tone::Muted))
                        .into_any_element(),
                    SectionHeader::new("Links").into_any_element(),
                    div()
                        .w(look.spaced(260.0))
                        .child(name_line(
                            vec![
                                link_text(
                                    "story-link-1",
                                    "Low Tide Arcade",
                                    ink,
                                    Some(link_action(|_, _, _| {})),
                                )
                                .into_any_element(),
                                div().child(", ").into_any_element(),
                                link_text(
                                    "story-link-2",
                                    "The Breakwater Collective featuring Coin Return",
                                    ink,
                                    Some(link_action(|_, _, _| {})),
                                )
                                .into_any_element(),
                            ],
                            TypeRole::Body,
                            look.palette.muted.hsla(),
                            look,
                        ))
                        .into_any_element(),
                    SectionHeader::new("Details").into_any_element(),
                    div()
                        .w(look.spaced(360.0))
                        .child(
                            DetailGroup::new("File")
                                .row("Format", "FLAC 24/96")
                                .row("Size", "48.2 MB")
                                .row("Path", "~/Music/Low Tide Arcade/03 Neon Breakwater.flac"),
                        )
                        .into_any_element(),
                    SectionHeader::new("A dense table").into_any_element(),
                    DenseTable::new(vec![
                        Column::fixed(80.0, Align::End),
                        Column::fixed(80.0, Align::End),
                        Column::flex(),
                    ])
                    .header(["Hz", "dB", "Type"])
                    .rows([
                        DenseRow::new().cell("105").cell("+4.5").cell("low shelf"),
                        DenseRow::new().cell("1,200").cell("-2.0").cell("peak"),
                        DenseRow::new()
                            .cell("8,400")
                            .cell("+1.5")
                            .cell("high shelf"),
                    ])
                    .into_any_element(),
                    SectionHeader::new("A virtual table").into_any_element(),
                    frame(180.0)
                        .child(
                            table_list("story-table-list", 40, move |range, _, _| {
                                range
                                    .map(|index| {
                                        TableRow::new(("story-virtual", index), RowKind::Line)
                                            .title(div().child(format!("Row {}", index + 1)))
                                    })
                                    .collect()
                            })
                            .size_full(),
                        )
                        .into_any_element(),
                    SectionHeader::new("Rows that wrap: the cells on the first line")
                        .into_any_element(),
                    div()
                        .w(look.spaced(360.0))
                        .border(look.hairline)
                        .border_color(look.palette.rule.hsla())
                        .children(
                            [
                                (
                                    "1",
                                    "Symphony No. 7 in D minor, Op. 70: I. Allegro maestoso",
                                    "Czech Philharmonic, Jiří Bělohlávek",
                                ),
                                ("2", "Largo", "Czech Philharmonic"),
                                (
                                    "3",
                                    "Symphony No. 7 in D minor, Op. 70: III. Scherzo. Vivace – Poco meno mosso",
                                    "Czech Philharmonic, Jiří Bělohlávek",
                                ),
                            ]
                            .into_iter()
                            .enumerate()
                            .map(|(ix, (number, title, credit))| {
                                TableRow::new(("story-wrap", ix), RowKind::Text)
                                    .wraps(true)
                                    .lead(20.0, number)
                                    .title(div().child(title))
                                    .line(div().child(credit))
                                    .figure(40.0, "9:41")
                            }),
                        )
                        .into_any_element(),
                    SectionHeader::new("Rows measured as drawn").into_any_element(),
                    frame(180.0)
                        .child(RowList::new(&self.more.rows, move |index, _, _| {
                            let (title, artist, _) = LIST[index % LIST.len()];
                            TableRow::new(("story-row-list", index), RowKind::Text)
                                .title(div().child(title))
                                .line(div().child(artist))
                                .into_any_element()
                        }))
                        .into_any_element(),
                ]
            }
            Story::Panels => {
                let split = self.more.split;
                let line = self.more.line;
                let lines = LYRICS
                    .iter()
                    .map(|line| SharedString::from(*line))
                    .collect();
                vec![
                    SectionHeader::new("A form").into_any_element(),
                    frame(240.0)
                        .child(
                            Form::new("story-form")
                                .section(
                                    FormSection::titled("Library")
                                        .row(FormRow::new("Folder").value("~/Music"))
                                        .row(FormRow::new("Watch for changes").value("on"))
                                        .footer("kōan rescans a folder when its files change."),
                                )
                                .section(FormSection::new().row(
                                    FormRow::new("Share link").control(CopyButton::new(
                                        "story-copy",
                                        "copy link",
                                        "https://koan.rocks/s/abc",
                                    )),
                                ))
                                .build(look),
                        )
                        .into_any_element(),
                    SectionHeader::new("Copyable text").into_any_element(),
                    CopyText::new("story-copy-text", "koan.rocks/pair/7KQ2-M9XD")
                        .help("copy the link")
                        .into_any_element(),
                    SectionHeader::new("Popover panel").into_any_element(),
                    crate::components::popover_panel(240.0, look)
                        .child(div().child("Codec: FLAC"))
                        .child(div().child("Sample rate: 96 kHz"))
                        .into_any_element(),
                    SectionHeader::new("Filter field and suggestions").into_any_element(),
                    div()
                        .relative()
                        .w(look.spaced(320.0))
                        .h(look.spaced(220.0))
                        .child(
                            div()
                                .relative()
                                .child(FilterField::new(&self.more.filter).fill())
                                .child(
                                    SuggestionPanel::new("story-suggestions")
                                        .child(SuggestionHeading::new("Records"))
                                        .child(
                                            SuggestionRow::new(
                                                "story-suggest-1",
                                                "Low Tide Arcade",
                                            )
                                            .detail("Low Tide Arcade")
                                            .icon(Icon::Album)
                                            .lit(true),
                                        )
                                        .child(
                                            SuggestionRow::new("story-suggest-2", "Lowlands")
                                                .detail("Polar Bear")
                                                .figure("2014")
                                                .icon(Icon::Album),
                                        )
                                        .child(SuggestionHeading::new("Artists"))
                                        .child(
                                            SuggestionRow::new(
                                                "story-suggest-3",
                                                "Low Tide Arcade",
                                            )
                                            .icon(Icon::Artist)
                                            .picked(true),
                                        ),
                                ),
                        )
                        .into_any_element(),
                    SectionHeader::new("Command bar").into_any_element(),
                    frame(420.0)
                        .relative()
                        .child(
                            CommandBar::new("story-command", CommandBar::field(&self.more.command))
                                .results(
                                    CommandResults::new("story-command-results")
                                        .section(
                                            "Records",
                                            vec![
                                                SuggestionRow::new("story-command-1", "Polar Bear")
                                                    .detail("Polar Bear")
                                                    .figure("2008")
                                                    .icon(Icon::Album),
                                                SuggestionRow::new("story-command-2", "Peepers")
                                                    .detail("Polar Bear")
                                                    .figure("2010")
                                                    .icon(Icon::Album)
                                                    .picked(true),
                                            ],
                                        )
                                        .section(
                                            "Artists",
                                            vec![
                                                SuggestionRow::new("story-command-3", "Polar Bear")
                                                    .icon(Icon::Artist),
                                            ],
                                        )
                                        .lit(Some(0))
                                        .key("↩", "play")
                                        .key("⌘↩", "play next")
                                        .key("⌥↩", "add to queue")
                                        .key("⇥", "tick")
                                        .key("esc", "clear"),
                                ),
                        )
                        .into_any_element(),
                    SectionHeader::new("Inspector and synced lines").into_any_element(),
                    frame(280.0)
                        .w(look.spaced(320.0))
                        .child(Inspector::new("lyrics").body(
                            SyncedLines::new("story-lines", lines, Some(line)).on_line({
                                let entity = entity.clone();
                                move |index, _, cx| {
                                    let index = *index;
                                    entity.update(cx, |story, cx| {
                                        story.more.line = index;
                                        cx.notify();
                                    })
                                }
                            }),
                        ))
                        .into_any_element(),
                    frame(160.0)
                        .w(look.spaced(320.0))
                        .child(Inspector::new("lyrics").body(plain_text(
                            "Plain lyrics, with no timings,\nas a block of text.",
                            look,
                        )))
                        .into_any_element(),
                    SectionHeader::new("A split view").into_any_element(),
                    frame(160.0)
                        .child(
                            SplitView::new("story-split", split, px(120.0), px(400.0), px(220.0))
                                .leading(div().p(look.space(Space::M)).child("leading"))
                                .trailing(
                                    div()
                                        .p(look.space(Space::M))
                                        .child("trailing; drag the edge"),
                                )
                                .on_resize({
                                    let entity = entity.clone();
                                    move |width, _, cx| {
                                        let width = *width;
                                        entity.update(cx, |story, cx| {
                                            story.more.split = width;
                                            cx.notify();
                                        })
                                    }
                                }),
                        )
                        .into_any_element(),
                    SectionHeader::new("A code to scan").into_any_element(),
                    div()
                        .child(self.more.qr.element(look.spaced(160.0), look.spaced(12.0)))
                        .into_any_element(),
                    SectionHeader::new("The artwork viewer").into_any_element(),
                    crate::components::Button::new(
                        "story-view",
                        crate::components::ButtonKind::Bordered,
                    )
                    .label("open the viewer")
                    .on_click(Self::update(&entity, |story| story.more.viewing = true))
                    .into_any_element(),
                ]
            }
            Story::Motion => {
                let arriving = self.more.arriving;
                let dropped = self.more.dropped;
                let levels = self.more.bars.clone();
                let side = look.spaced(96.0);
                vec![
                    SectionHeader::new("Fade in and reveal").into_any_element(),
                    div()
                        .flex()
                        .gap(look.space(Space::M))
                        .child(FadeIn::new(
                            ("story-fade", arriving as usize),
                            crate::components::Cover::new(CoverArt::Colour(WARM), side),
                        ))
                        .child(
                            Reveal::new(
                                "story-reveal",
                                size(side, side),
                                crate::components::Cover::new(CoverArt::Colour(COOL), side),
                            )
                            .arriving(arriving),
                        )
                        .into_any_element(),
                    crate::components::Button::new(
                        "story-again",
                        crate::components::ButtonKind::Bordered,
                    )
                    .label("again")
                    .on_click(Self::update(&entity, |story| {
                        story.more.arriving = !story.more.arriving
                    }))
                    .into_any_element(),
                    SectionHeader::new(
                        "A ticker: a line too long for its room scrolls through it; one that fits stands",
                    )
                    .into_any_element(),
                    Stack::column()
                        .space(Space::S)
                        .w(look.spaced(240.0))
                        .child(
                            Text::new(TypeRole::TitleSmall).tone(Tone::Strong).child(
                                crate::components::Ticker::new(
                                    "story-ticker",
                                    "Symphony No. 1 in C minor, Op. 3 \"The Bells of Zlonice\": I. Maestoso – Allegro",
                                ),
                            ),
                        )
                        .child(
                            Text::new(TypeRole::Meta).tone(Tone::Muted).child(
                                crate::components::Ticker::new(
                                    "story-ticker-twice",
                                    "Dvořák: The Symphonies – Czech Philharmonic, Jiří Bělohlávek (twice, then rests)",
                                )
                                .cycles(2),
                            ),
                        )
                        .child(
                            Text::new(TypeRole::Body)
                                .tone(Tone::Ink)
                                .child(crate::components::Ticker::new("story-ticker-fits", "Largo")),
                        )
                        .into_any_element(),
                    SectionHeader::new("Playing bars").into_any_element(),
                    div()
                        .flex()
                        .items_center()
                        .gap(look.space(Space::S))
                        .child(PlayingBars::new(look.accent.hsla(), move |_, _, _| {
                            Some(levels.clone())
                        }))
                        .child(text(
                            "bands held at 70, 45 and 25 %",
                            TypeRole::Meta,
                            Tone::Muted,
                            look,
                        ))
                        .into_any_element(),
                    SectionHeader::new("Drag and drop").into_any_element(),
                    div()
                        .flex()
                        .gap(look.space(Space::L))
                        .child(
                            div()
                                .id("story-drag")
                                .p(look.space(Space::M))
                                .border(HAIRLINE)
                                .border_color(look.palette.rule.hsla())
                                .cursor_grab()
                                .child("drag me")
                                .on_drag(Dragged, |_, _, _, cx| cx.new(|_| Dragged)),
                        )
                        .child(
                            div()
                                .id("story-drop")
                                .w(look.spaced(220.0))
                                .p(look.space(Space::M))
                                .border(HAIRLINE)
                                .border_color(look.palette.rule.hsla())
                                .drop_highlight::<Dragged>(look)
                                .child(format!("drop here ({dropped} so far)"))
                                .on_drop({
                                    let entity = entity.clone();
                                    move |_: &Dragged, _, cx| {
                                        entity.update(cx, |story, cx| {
                                            story.more.dropped += 1;
                                            cx.notify();
                                        })
                                    }
                                }),
                        )
                        .into_any_element(),
                    SectionHeader::new("A context menu").into_any_element(),
                    div()
                        .id("story-context")
                        .w(look.spaced(220.0))
                        .p(look.space(Space::M))
                        .border(HAIRLINE)
                        .border_color(look.palette.rule.hsla())
                        .child("right-click for a menu")
                        .koan_context_menu("story-context-menu", window, cx, |menu, _, _| {
                            menu.item(
                                MenuEntry::new("play")
                                    .icon(Icon::Play)
                                    .on_click(|_, _, _| {}),
                            )
                            .item(
                                MenuEntry::new("add to queue")
                                    .icon(Icon::QueueSection)
                                    .on_click(|_, _, _| {}),
                            )
                            .item(
                                MenuEntry::new("forget")
                                    .destructive()
                                    .on_click(|_, _, _| {}),
                            )
                        })
                        .into_any_element(),
                ]
            }
            Story::Guide => {
                let chosen = self.more.choice;
                vec![
                    SectionHeader::new("Steps").into_any_element(),
                    Steps::new(
                        "story-steps",
                        ["welcome", "your music", "sharing", "playback", "keys"],
                        2,
                    )
                    .into_any_element(),
                    SectionHeader::new("Choice cards").into_any_element(),
                    ChoiceCards::new("story-cards", chosen)
                        .named("where is your music")
                        .card(
                            Icon::Laptop,
                            "On this computer",
                            Some("Folders of music files on this computer, or on a drive it reaches."),
                        )
                        .card(
                            Icon::Server,
                            "On a server",
                            Some("A kōan, Navidrome or Subsonic server, played from here."),
                        )
                        .on_change({
                            let entity = entity.clone();
                            move |index, _, cx| {
                                let index = *index;
                                entity.update(cx, |story, cx| {
                                    story.more.choice = Some(index);
                                    cx.notify();
                                })
                            }
                        })
                        .into_any_element(),
                    SectionHeader::new("Checklist").into_any_element(),
                    CheckItem::new("story-done", Check::Done, "Tailscale is installed")
                        .detail("Found at /Applications/Tailscale.app.")
                        .into_any_element(),
                    CheckItem::new("story-todo", Check::ToDo, "Tailscale is running")
                        .detail("Open Tailscale and sign in.")
                        .action(
                            crate::components::Button::new("story-open", crate::components::ButtonKind::Bordered)
                                .label("Open Tailscale"),
                        )
                        .into_any_element(),
                    CheckItem::new("story-looking", Check::Looking, "Funnel is allowed")
                        .into_any_element(),
                ]
            }
            Story::Layout => {
                let step = |name: &'static str, space: Space| {
                    Stack::row()
                        .space(Space::M)
                        .items_center()
                        .child(Text::new(TypeRole::Meta).tone(Tone::Muted).child(name))
                        .child(Stack::row().space(space).children((0..3).map(|_| {
                            div()
                                .size(look.space(Space::M))
                                .bg(look.palette.muted.hsla())
                        })))
                };
                let chain_lit = self.more.choice.is_some();
                vec![
                    SectionHeader::new("Stack: the spacing steps").into_any_element(),
                    Stack::column()
                        .space(Space::S)
                        .child(step("xxs", Space::Xxs))
                        .child(step("xs", Space::Xs))
                        .child(step("s", Space::S))
                        .child(step("m", Space::M))
                        .child(step("l", Space::L))
                        .child(step("xl", Space::Xl))
                        .child(step("xxl", Space::Xxl))
                        .into_any_element(),
                    SectionHeader::new("Text: roles, tones and a glyph").into_any_element(),
                    Stack::column()
                        .space(Space::Xs)
                        .child(Text::new(TypeRole::Body).tone(Tone::Ink).child("Body, in ink."))
                        .child(Text::new(TypeRole::Meta).tone(Tone::Muted).child("Meta, muted."))
                        .child(
                            Text::new(TypeRole::Fine)
                                .tone(Tone::Accent)
                                .icon(Icon::Check)
                                .child("matched"),
                        )
                        .child(
                            Text::new(TypeRole::Fine)
                                .tone(Tone::Bad)
                                .icon(Icon::Warning)
                                .child("Clips by 2.1 dB at full scale."),
                        )
                        .into_any_element(),
                    SectionHeader::new("Divider").into_any_element(),
                    Divider::horizontal().into_any_element(),
                    SectionHeader::new("A measured column").into_any_element(),
                    Stack::column()
                        .measure(crate::theme::Measure::Prose)
                        .child(Text::new(TypeRole::Control).tone(Tone::Muted).child(
                            "Prose keeps to a reading measure however wide the window: past it a line is too long to follow back to its start, so a biography or a long note wraps here.",
                        ))
                        .into_any_element(),
                    SectionHeader::new("Field widths").into_any_element(),
                    Stack::row()
                        .space(Space::M)
                        .child(TextField::new(&self.more.widths[0]).width(FieldWidth::Figure))
                        .child(TextField::new(&self.more.widths[1]).width(FieldWidth::Number))
                        .child(TextField::new(&self.more.widths[2]).width(FieldWidth::Name))
                        .into_any_element(),
                    TextField::new(&self.more.widths[3])
                        .width(FieldWidth::Fill)
                        .into_any_element(),
                    SectionHeader::new("A phone list's leading field").into_any_element(),
                    FieldLead::new(FilterField::new(&self.more.filter).label("filter").fill())
                        .into_any_element(),
                    SectionHeader::new("Chain").into_any_element(),
                    Stack::column()
                        .measure(crate::theme::Measure::Page)
                        .child(ChainEnd::new(Icon::Track, "music in"))
                        .child(ChainLink::new(chain_lit))
                        .child(
                            ChainStage::new("story-stage", "correction", "Sundara (oratory1990)")
                                .detail(Some("parametric · 10 bands · to Harman over-ear"))
                                .lit(chain_lit)
                                .control(
                                    crate::components::Button::new(
                                        "story-stage-show",
                                        crate::components::ButtonKind::Link,
                                    )
                                    .label("Show"),
                                ),
                        )
                        .child(
                            ChainJoin::new(chain_lit).child(
                                Text::new(TypeRole::Fine)
                                    .tone(Tone::Accent)
                                    .icon(Icon::Check)
                                    .child("matched"),
                            ),
                        )
                        .child(ChainSlot::new("story-slot", "add eq").lit(chain_lit))
                        .child(ChainLink::new(chain_lit))
                        .child(ChainEnd::new(Icon::Speaker, "desk dac out"))
                        .into_any_element(),
                ]
            }
            Story::Rainbow => {
                let prism = self.more.prism.clone();
                prism.run(true);
                prism.style(look.dark, false, window.scale_factor());
                prism.ball_at(56.0, 56.0);
                let bars = self.more.bars.clone();
                let side = look.spaced(96.0);
                let stage = look.spaced(340.0);
                let middle = point(look.spaced(300.0), stage / 2.0);
                let fire = |burst: &Burst, label: &'static str, id: &'static str| {
                    let burst = burst.clone();
                    crate::components::Button::new(id, crate::components::ButtonKind::Bordered)
                        .label(label)
                        .on_click(move |_, window, _| {
                            burst.fire(middle, window.scale_factor(), false)
                        })
                };
                let beat = {
                    let prism = prism.clone();
                    crate::components::Button::new(
                        "story-beat",
                        crate::components::ButtonKind::Bordered,
                    )
                    .label("beat")
                    .on_click(move |_, _, _| {
                        let frame = std::time::Duration::from_millis(16);
                        prism.hear([0.1, 0.4, 0.5], frame);
                        prism.hear([1.0, 0.7, 0.9], frame);
                    })
                };
                let overlay =
                    |quad: AnyElement| div().absolute().top_0().left_0().size_full().child(quad);
                vec![
                    SectionHeader::new("The prism over a page").into_any_element(),
                    frame(340.0)
                        .relative()
                        .overflow_hidden()
                        // The stage is the prism's window: its size, as laid
                        // out, is what the spots and hearts are placed in.
                        .child({
                            let prism = prism.clone();
                            canvas(
                                move |bounds, _, _| {
                                    prism.window(
                                        f32::from(bounds.size.width),
                                        f32::from(bounds.size.height),
                                    )
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .size_full()
                        })
                        .child(overlay(prism.wash().size_full().into_any_element()))
                        .child(overlay(prism.disco().size_full().into_any_element()))
                        .child(overlay(prism.party().size_full().into_any_element()))
                        .child(
                            div()
                                .absolute()
                                .top(look.spaced(24.0))
                                .right(look.spaced(24.0))
                                .size(look.spaced(64.0))
                                .child(prism.ball().size_full()),
                        )
                        .child(
                            div()
                                .absolute()
                                .left(look.spaced(24.0))
                                .bottom(look.spaced(24.0))
                                .flex()
                                .gap(look.space(Space::L))
                                .items_end()
                                .child(
                                    div()
                                        .relative()
                                        .child(crate::components::Cover::new(
                                            CoverArt::Colour(WARM),
                                            side,
                                        ))
                                        .child(Sheen::new("story-sheen")),
                                )
                                .child(
                                    div()
                                        .relative()
                                        .child(crate::components::Cover::new(
                                            CoverArt::Colour(COOL),
                                            side,
                                        ))
                                        .child(Sheen::new("story-sheen-brat").brat(true)),
                                )
                                .child(
                                    PlayingBars::new(look.accent.hsla(), move |_, _, _| {
                                        Some(bars.clone())
                                    })
                                    .prism(Some(false)),
                                ),
                        )
                        .child(overlay(
                            self.more.sweep.element().size_full().into_any_element(),
                        ))
                        .child(overlay(
                            self.more.confetti.element().size_full().into_any_element(),
                        ))
                        .child(overlay(
                            self.more.sticker.element().size_full().into_any_element(),
                        ))
                        .into_any_element(),
                    div()
                        .flex()
                        .gap(look.space(Space::M))
                        .child(beat)
                        .child(fire(&self.more.confetti, "confetti", "story-confetti"))
                        .child(fire(&self.more.sweep, "sweep", "story-sweep"))
                        .child(fire(&self.more.sticker, "sticker", "story-sticker"))
                        .into_any_element(),
                    SectionHeader::new("The palette as a gradient").into_any_element(),
                    div()
                        .w(look.spaced(420.0))
                        .h(look.spaced(6.0))
                        .child(crate::components::PrismFill::new("story-gradient", false))
                        .into_any_element(),
                    SectionHeader::new("The seek bar's trail").into_any_element(),
                    div()
                        .w(look.spaced(420.0))
                        .child(
                            Slider::new("story-trail", 0.62)
                                .compact()
                                .glide(&self.more.glide)
                                .prism(Some(false)),
                        )
                        .into_any_element(),
                ]
            }
            _ => Vec::new(),
        }
    }

    /// The artwork viewer over the whole storybook, while it is open.
    pub(super) fn viewer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let entity = cx.entity();
        self.more.viewing.then(|| {
            div()
                .absolute()
                .size_full()
                .child(
                    Viewer::new("story-viewer", CoverArt::Colour(WARM), "Low Tide Arcade")
                        .detail("Low Tide Arcade · 2024")
                        .on_click(Self::update(&entity, |story| story.more.viewing = false)),
                )
                .into_any_element()
        })
    }
}

/// A sample code: the three finder squares and a scatter between them.
fn sample_code() -> QrCode {
    const SIDE: usize = 25;
    let mut dark = vec![false; SIDE * SIDE];
    let finder = |dark: &mut Vec<bool>, top: usize, left: usize| {
        for y in 0..7 {
            for x in 0..7 {
                let ring = x == 0 || y == 0 || x == 6 || y == 6;
                let core = (2..5).contains(&x) && (2..5).contains(&y);
                dark[(top + y) * SIDE + left + x] = ring || core;
            }
        }
    };
    finder(&mut dark, 0, 0);
    finder(&mut dark, 0, SIDE - 7);
    finder(&mut dark, SIDE - 7, 0);
    for y in 0..SIDE {
        for x in 0..SIDE {
            let free = !((y < 8 && !(8..SIDE - 8).contains(&x)) || (y >= SIDE - 8 && x < 8));
            if free && (x * 7 + y * 13 + x * y) % 5 < 2 {
                dark[y * SIDE + x] = true;
            }
        }
    }
    QrCode::new(&dark, SIDE)
}
