# koan-kit: the design system

How the desktop app stays consistent: one design system, the one the Mac app already has (`docs/design/koan-theme.md` and the roles in `apps/ios/Sources/Koan/Support/KoanTheme.swift`), rebuilt for GPUI role for role. Pages declare what they show; where it sits, how big it is and what colour it takes are decided below them.

## Why

The Mac app got its consistency from SwiftUI's containers. `Form`, `Section`, `List`, `.toolbar` and the environment decide spacing, row metrics and type, and `KoanTheme` restyles those containers once. A page written against them cannot drift, because the spacing is not its to choose. GPUI has no such containers: every `div()` takes any padding, size and colour, so a page built by hand chooses all three and drifts. The foundation puts the containers back.

## Crates

```
GPUI (radiosilence/gpui, gpui-koan-*)  ->  koan-kit  ->  koan-gui
```

koan-kit takes GPUI, its platform and its test harness from the vendored GPUI crates, and every component from itself: the text field, the window's root (`Root`) and focus trap (`focus_trap`), the scrollbar (`Scrollbar`) and the panels controls open (`opens_panel`).

**koan-kit** (`crates/koan-kit`) is the design system: the theme (tokens, type roles, Geist Mono, the icon set, the accent, the wash), every control and container below, the placeholder and spinner, and the role map in this document. It knows nothing of the engine or kōan's data (no `koan-ffi`, no `koan-core`), so it builds and is tested alone, and `cargo run -p koan-kit` opens its storybook: every component and container on a page of its own, in each state, with the appearance, the accent (a sample sleeve among them, for its tone mapping and the wash), the text size, Reduce Motion and Show icons to switch. `examples/storybook.rs` draws each page offscreen, dark and light, to a PNG.

**koan-gui** builds pages from koan-kit only: koan-kit re-exports what pages need to be views (entities, contexts, windows, tasks, actions, key bindings, `div`, `list`, `uniform_list`, `img`, events, drag and drop, the `Styled` and `ParentElement` traits) and leaves out what would let a page choose a look (`px`, `rems`, `rgb`, `rgba`, `hsla`, `Hsla` construction, `font`, fonts and text styles). Going around the system is then a compile error rather than a lint. What a type cannot stop, a method on a re-exported trait, the lint below catches.

## Beyond kōan

koan-kit is written to be used by other projects (sbr, say) and published to crates.io later, so it stays project-agnostic: no koan-gui types, none of the app's wording, routes or data. Words a component draws come from its caller; a cover is `CoverArt`, never a library record. The kōan look is its default; an app supplies its own accent (the theme's `AccentFeed` takes any colour) and, in time, its own icon set through the asset source. It has a standalone storybook, its own docs, and tests of its own.

One thing does not travel: the GPUI patch that stops an idle window waking at every display refresh (#1614) is vendored in this workspace through `[patch.crates-io]`, which applies to this workspace alone. Another project using koan-kit gets GPUI as published until the patch is taken upstream.

### Composition

The kit is built for applications of any kind, so it is mostly small parts that compose, in the manner of atomic design. Atoms are the indivisible parts: `Text`, `KoanIcon`, `Button`, `Divider` and the spacing steps. Molecules combine a few atoms into a part with one job, such as `TwoLines` (a title over a subtitle), `ControlGroup` (touch-sized controls on one rhythm) or a `TableRow`. A few generic organisms hold molecules in a layout of their own: bars (`Toolbar`, `AccessoryBar`), sheets and the page. Anything named for one domain, such as a music player's mini player, is a composition in the app from these parts rather than a component in the kit; a kit name says what the part is (`BarControl`, `bar_item`), not what one app uses it for.

## Built without the Mac's glitches

The Swift app fixed its glitches one at a time: a seek bar that snapped back, menus that reopened when their button was clicked to close them, hover jank, scroll jumps, layout shifts on load, covers jumping while a window resized. Each koan-kit component is built from its Swift counterpart's history (`git log -p` on the view, and the merged PRs that fixed it), so it has those fixes by construction, with a test where one can be written, and its docs list them. Two so far:

- **Seeking.** The playhead shown is the engine's; nothing predicts a seek. A thumb let go stands where it was let go until the Playhead slice whose `seek` count is past the one read at release, which answers that seek wherever the engine put it.
- **Menus and popovers toggle.** A trigger whose menu is open closes it, including when the click outside that dismisses the menu and the trigger's own click arrive in one event. Part of the anchor every menu and popover trigger uses.

## Layers

| Layer | Where | Owns |
|---|---|---|
| Tokens | `koan-kit/theme/tokens.rs` | The palette, `TypeRole` (sizes, weights, line heights), `Space`, `Scale` (text size), `Motion`, `HAIRLINE`, `HIT` |
| Environment | `koan-kit/theme`: `Look::of(window, cx)` | The tokens resolved for this window: appearance, text size, icons on or off, the record's accent, and the system's contrast and transparency settings |
| Roles | `koan-kit/theme` | `text_role`, `Tone`, `label()` (app words lowercase), `KoanIcon` and the glyph set |
| Controls | `koan-kit/components` | One interactive thing each: buttons, toggles, fields, sliders, steppers, pickers, badges, spinner, placeholder |
| Containers | `koan-kit/components` | Layout: page, page header, toolbar, form, table and rows, menu, empty state, sheet, scroll area |
| Pages | koan-gui: `library/`, `search/`, `queue/`, `settings/`, `dsp/`, `shell.rs`, `sidebar.rs`, `transport.rs` | Content only, composed from containers and controls, and the engine's data |

Each layer reads only the ones above it. A page never reaches into tokens for a number.

## How theme values reach components

As SwiftUI's environment reaches a view: from one place, inherited, never passed by hand. Every component calls `Look::of(window, cx)` in its `render`. The window's appearance, the text size, "show icons" and the accent all live there. A component takes semantic parameters (a `Tone`, a `TypeRole`, a `RowKind`, a `ButtonKind`) and never a colour, a size in points or a font. A cached view that draws the accent calls `theme::observe_accent` so an accent change reaches it. Nothing in a page computes a size from the scale; the containers do (`RowMetrics`, `Look::space`, `Look::spaced`).

### The system's settings

The theme follows what the system asks for, read where the platform says it and again on its change notifications, never polled:

- **Reduce Motion** (macOS, iOS): every transition, fade and ease lands at once, the wash and the spinner stand still, and an unknown amount of progress is a still arc. Low Power Mode does the same for decorative motion alone: what a finger lets go of settles as it always does.
- **Increase Contrast** (macOS), Darker System Colors (iOS) and high contrast (the desktop portal's `contrast`, which GNOME sets): `Look` takes the contrast palettes (`Palette::DARK_CONTRAST`, `LIGHT_CONTRAST`), where every text token reaches 7:1 on `bg` and `surface` and `rule` 3:1; the accent is held to 7:1 on both grounds (`Shade::held`); rules are twice as thick (`Look::hairline`); and a picked row is outlined as well as filled. `every_text_token_reads_on_every_ground` checks the palettes.
- **Reduce Transparency** (macOS, iOS): no wash, the window's ground in its place, and the veils behind sheets and the artwork viewer near opaque (`Look::veil`).
- **Text size** (GNOME's `text-scaling-factor`, through the portal; iOS's Dynamic Type, as each category's body size over Large's 17 pt): the app's own text size multiplies it, so 100 % is the system's size (`Scale::at`). macOS has no system-wide size, and the app's setting is the control there.

### Touch

GPUI's iOS backend draws through the same Metal renderer as macOS, so koan-kit runs there unchanged; `mise run kit:ios [STORY] [SHOT]` puts the storybook on a simulator. What a touch screen changes is the theme's and the components', never a page's:

- **Targets.** `KoanTheme::touch` (on by default on iOS and Android; the storybook's "touch" switch previews it) makes every button, row, toggle and segmented control at least `HIT` (44 pt) tall: `Look::target`, which `RowMetrics` and the controls take.
- **Width decides the layout, input the controls.** `Look::touch` says a finger is the pointer, whatever the window's size: targets stay at `HIT` on a 13-inch iPad. `Look::compact` says the window is a touch window narrower than `COMPACT_WIDTH`, 660 points: full-width sheets, columns dropped, panels in the page's flow. Half of a 13-inch iPad in landscape is regular and a third of it compact, so a layout asks the width, read each frame, and never the device.
- **The secondary press is a held touch.** `koan_context_menu` opens on a long press where the touch went down, claimed by the innermost element listening (`KoanLongPress` for anything else that wants one). If the same press moves, the element's drag lifts (GPUI's `on_drag`, from a held touch) and the menu makes way, as on iOS.
- **Haptics where UIKit has them** (`cx.perform_haptic`, nothing where the device has no Taptic Engine): a long press taking (medium), a toggle or the heart changing (selection), a pull from a page's top crossing the point where letting go refreshes, and a swipe crossing the point where letting go acts (light), a dragged row's insertion point moving and a drag entering a target lit by `drop_highlight` (selection), and a drop landing (light, `landed`, which `NavRow::accept` calls for its owner). Nothing else buzzes; a haptic is an answer to the finger, never decoration.
- **The system's insets.** `KoanInsets::clear_of_system` holds content clear of the status bar, notch and home indicator, and of the keyboard with `Clear::Keyboard`; grounds and the wash run under them.

## What pages decide, and what they may not

Pages decide **what**: which content, in what order, which verbs a header or menu offers, which columns a table shows (from the set the table defines), what an empty page says, what a write asks before it runs.

Pages may not decide **where or how it looks**:

- no `px(…)`, `rgb(…)`, `hsla(…)`, font sizes or line heights;
- no margins, gaps or padding between sections, rows or header parts;
- no row heights, sleeve sizes or column widths of their own;
- no header, toolbar button, table row, menu panel, placeholder or loading state built from `div()`s;
- no `.gap(…)`, `.p(…)`, `.w(…)`, `.text_color(…)` or `.text_role(…)` on a `div`: `Stack` and `Text` take the theme's steps, roles and tones instead.

When a page needs something no container offers, the container grows the capability (or a new one is added here) and every page gets it. That is the only way a new look enters the app.

## The pieces

API sketches; the module docs are authoritative once each lands.

### Stack, Text and Divider (SwiftUI's `VStack`, `HStack`, `Text`, `Divider`)

What a page arranges between the containers: `Stack::column()`, `row()`, `wrapping()` and `block()`, with `space(Space)` between children and `Inset` on the edges (`inset_x(Space)`, `page_margins()`, `page_head()`, …) and `measure(Measure)` for a column's widest; `Text::new(TypeRole)` with `tone(Tone)`, `icon(Icon)` for a glyph that says what the line is, and `picked` on a selected row; `Divider` for a hairline in `rule`. Each is a `div` that reads the window's `Look` as it lays out, so a page names a step, a role or a tone and never a length or a colour, and everything else a `div` takes (flex alignment, ids, handlers) goes on as before. The steps are `Space`'s, from `Xxs` (2) to `Xxl` (32).

### Chain (Mac: the EQ page's chain)

A signal chain down the page: `ChainEnd` where it starts and ends, `ChainStage` for a stage (outlined, its words over the picture and controls below the compact width), `ChainSlot` for an empty one, `ChainLink` and `ChainJoin` for the line between them, in the accent while the chain is `lit`.

### Page and PageHeader (Mac: `PageHeader`, the stage's page edges)

```rust
Page::new(
    PageHeader::new("history")                // app words: lowercase
        .detail("1,204 plays")                // control, muted
        .art(cover)                           // optional, top-aligned
        .lead(play_and_shuffle)               // optional, above the title
        .action(verb)                         // optional, under the detail
        .trailing(filter_and_sort),           // optional, far edge
)
.body(table)
```

`Page` owns the margins: 16 at the sides and above (`RowMetrics::page_margin`, where the spec gives 32; see [Page margins](#where-the-spec-and-the-swift-app-disagree) below), 12 to the body. `PageHeader` owns the Mac header's layout: 18 between art and text, 6 between title and detail, the title in `title`/`strong` on two lines at most. `PageHeader::data` keeps a title's case (a record, a playlist).

### Toolbar and ToolbarButton (Mac: `.toolbar` placements, `koanButton(.toolbar)`)

```rust
Toolbar::new()
    .leading(ToolbarButton::new("back", Icon::Back, "back").disabled(!can_go_back))
    .principal(title)
    .trailing(ToolbarButton::new("lyrics", Icon::Lyrics, "lyrics").selected(open))
```

`BlurHeader::new(id).toolbar(toolbar).notices(notices).clear_of(insets)` is the header over a page, and every shell's: clear while the page is at its top, with its ground coming in as the page scrolls under it. Over any page that is a blur, growing a point for each point scrolled up to 14, as a sheet's head does; over a `Masthead` it waits for half the picture to go and suits its buttons to it. It is read from the page's place as the header paints, so it follows the finger. The shell draws it after the page, in a `relative` parent both fill, and names the page it shows with `page_shown`. The page scrolls with `under_bar()` (`ScrollArea`, `Collection`, `RowList`), which leaves the header its room at the top and tells it how far the page has gone. Notices hang under the toolbar and stay frosted, so a line of text can be read on any picture. Without a toolbar it is the ground of the status bar alone, for a phone's page that has none. A shell that draws the page under the one in front, as `PageStack` has it, wraps that page and its header in `PageBehind`, named as `page_shown` names it: each page's header is then as that page lies, and stays so as a swipe back lands. With Reduce Transparency the header is the opaque ground while anything is under it.

`ToolbarMetrics` holds the Mac's unified toolbar, measured at 2x: 52 points tall with the traffic lights centred on it, 8 in from the edges, separate items 8 apart. A page's `ToolbarGroup` declares its groups (`spacer()` between them) and the toolbar spaces them: 2 points between the buttons of a group, a 16-point spacer between groups. `ToolbarButton` is the spec's toolbar button: the glyph in `ink` in a 36-point cell with no ground, `strong` under the pointer and the accent pressed; on (`selected`) it rests at `strong` and the pointer takes it to the accent; the focus ring, 40 % disabled; the word in the cell with icons off.

`ToolbarGroup::selection(ToolbarSelection::new("3 selected").lasting(length).action(id, label, run))`: what a toolbar says while things are picked, the Mac's selection bar: the count in `ink` and how long they last, then text buttons in the accent, the toolbar's group spacing between each. In a narrow toolbar the length is cut short, never the count or a button.

`ToolbarSummary::new("42 tracks · 2:51:07")`: what a page's header says of what it holds, in `muted`, for the toolbar to say while that header is scrolled away (`RowListState::lead_shown`).

`ToolbarMenu::new(id, button, content)`: a toolbar button that opens a menu panel under it (a page's ⋯, a sort), the panel built each time it opens, its rows given a `Dismiss` to call before they act.

### Drag and drop (Mac: the drag image, the list's drop indicator)

`DragChip::new(label).sleeve(art)` is what a drag shows under the pointer: the first record's sleeve, when the page knows one, and what is carried ("3 tracks", or the one thing's name). `.drop_highlight::<T>(look)` (`DropTarget`) lights a target in the accent while a drag of `T` is over it, and only then, so a drag over something that refuses it shows nothing. Between a list's rows, where a drop lands is the insertion line, `INSERTION` thick, in the accent. A page hears a drag's moves over the whole of itself and asks its list where a drop would go (`RowListState::gap_at`), and `RowListState::scroll_under_drag` scrolls the list while the drag is held near its top or foot, asking again after each step, since a finger held still sends no moves. A finger at the end of a phone's list is over the mini player or the tabs, so what a shell draws over its pages (`over_pages`) lets a drag through to them, and the gap is the nearest that shows.

### FilterField (Mac: `KoanSearchField`, the filter panel's field)

`FilterField::new(&input)`: no box, the search glyph and, 10 points after it, a lowercase prompt in `muted` that names what it narrows ("filter albums"); 167 points from the glyph to the end of the text at 100 %, as the Mac's field. The input takes the rest of the field's width: given only its content's, it is zero wide, shows no prompt and takes no click. A click anywhere on the field, a toolbar button's height, focuses it; in a narrow page column it gives up width down to 64 points before any toolbar button goes. The page owns the `InputState` and what typing does.

`FilterButton::new(id, text, prompt)` is the same look standing for a search typed elsewhere: the glyph and the query (or the prompt in `muted`), the whole row a button. The sidebar's search field, which opens the search box over the window.

With text in it the field shows a clear mark at its trailing edge, `muted` and `ink` under the pointer; a press on it empties the field and keeps the keyboard there, and Escape does the same, going on to whatever Escape means around the field once it is empty. Emptying is an `InputEvent::Change` like typing. `.fill()` makes it as wide as what holds it, as the sidebar's search is. The input's types are `koan_kit::app::input`.

`SuggestionPanel` hangs under the nearest `relative` parent and paints over the window: `SuggestionHeading`s over groups of `SuggestionRow`s, each a sleeve (`art`) or a glyph (`icon`), a title and a line of `detail`, `lit` on `surface`. In a list things are picked from, `picked` puts the tick in the art's place and `figure` a length at the trailing edge.

### Table, TableRow and RowMetrics (Mac: `KoanTable`, `TableRow`, `TrackTableRow`, `RowMetrics`)

```rust
TableRow::new(id, RowKind::Art)
    .selected(picked)
    .lead(MARK, mark)            // a fixed cell, its content at its trailing edge
    .lead_exact(sleeve_side, sleeve)
    .title(title)                // flexes and truncates
    .line(credit)
    .figure(FORMAT, quality)     // fixed, right-aligned
    .figure(LENGTH, duration)
```

`RowMetrics` gives heights (line 24, text 34, art 40, times the text size, plus 4 above and below), the sleeve (32), the page margin and the gap between columns. A fixed cell's width is passed in points at 100 % and grows with the text size; each list names its widths as constants of its own (the queue's `MARK`), so nothing yet makes one figure the same width in every list. Rows have no hover fill (the user's call); a picked row is `selection` with its text in `on_selection`, and the current row is in the accent. A table is a `uniform_list` of rows inside `Page`'s body; `RowMetrics::page_margin` is the row's inset, so content lines up under the header.

### CommandBar (Arc's and Dia's command bars)

`CommandBar::new(id, field).results(CommandResults::new(id).section(title, rows).lit(ix).key("⌘↩", "play next").empty(…)).on_dismiss(…)`: a search over everything, centred over the dimmed window, the query in `title_small` across its top (`CommandBar::field(&input)`, a `CommandField`: a clear mark at its trailing edge while it holds text, `.label` for what a screen reader names it in place of "search", `.role` for another type role, `.disabled` for a field that takes no input and draws no mark), results in headed groups of `SuggestionRow`s with the lit one kept in view, scrolling between the query and the keys when the panel is short, and along its foot what each key does. The owner holds the query and decides what is found and what each key does. The field and the results are passed apart so the owner can draw each in a cached view of its own: a keystroke then draws the field alone, and the results only when an answer lands, however many rows and sleeves they hold.

### Collection, CollectionSection, Pill (Mac: `MixedCollection`, `ArtistPill`)

```rust
Collection::new("shelf", &width)               // width: the page's CollectionWidth
    .header(PageHeader::new("favourites").detail(counts))
    .section(CollectionSection::pills(heading, pills))
    .section(CollectionSection::tiles(heading, grid, tiles))   // grid: width.grid(look)
    .section(CollectionSection::rows(heading, rows))
    .empty(EmptyState::new(icon, title))
```

Different kinds of thing answering one question, stacked in sections: pills wrapping, record tiles in as many columns as fit (`TileGrid`, the album grid's metrics), table rows the full width. The collection owns the margins, the section spacing, the pills' flow and the tiles' columns; it measures its width into the page's `CollectionWidth` and redraws the page when it changes, so the page builds tiles at the size they are laid out at. A section with nothing in it is left out. `SectionHeading::count` and `on_open` give a preview's heading its total and its "see all". `Pill::new(id, icon, name)` is a thing named as a chip, `ticking(picked)` while the page picks.

### Inspector, SyncedLines, Viewer, DetailGroup (Mac: the inspector, `LyricsPanel`, `ArtworkViewer`, `TrackInfoView`)

`Inspector::new("lyrics").trailing(source).body(…)` is a panel beside the page, `RowMetrics::inspector` wide, with a hairline down its leading edge and under its head; `clear(true)` leaves its ground to the wash. `SyncedLines::new(id, lines, active).on_line(…)` is timed text with the line at `active` emphasised and kept mid-panel, the sung line in `title small` and the rest in `control`, as the Mac draws them; `plain_text` is text that does not follow the song. `Viewer::new(id, art, title).detail(…)` is a picture as large as the window allows over everything, caption under it, closed by its owner on a click or Escape; `Viewer::side` is the size to decode it at. `DetailGroup::new(title).row(name, value)` lists named values densely under a section header, names in a column as wide as the longest. `Disclosure::new(id, summary).child(body)` is a summary whose chevron turns as it opens onto its body; it keeps whether it is open under its id.

`SyncedLines` draws a song's lines as one layer under the `LYRICS` program, at rest as well as in motion. When the song reaches a line, the column glides to centre it (`Motion::SETTLE`, ease in and out), the sung line eases into emphasis and the one before settles back (`SETTLE`, quick-out), all timed from when the playhead reached the line (`since`). The sung line is drawn in `title small` and the others in `control`, every line in one colour, and the program sets each line's opacity: sung 1, to come 0.5, past 0.3. A change of line resizes two lines, so the column is placed a frame later, once the new sizes are laid out, and a line that wraps only at the sung size still lands mid-panel. The panel's top and bottom edges fade, so lines enter and leave softly, and the strip a glide reveals beyond the scroll's view falls inside the fade. A glide is only for a move forward of less than half the panel; a seek or a new song lands at once. A line reached while a glide and its emphasis still run carries on from where they had brought the column and the line before, rather than snapping. A new song (`song`, the track; the lines' text where none is given) starts afresh once its lines are laid out, never from the last song's. `SyncedLines::cue(starts, position, playing, now)` says where lines starting at those seconds stand: the line being sung, when it started (what `since` takes) and how long until the next, so following a song costs one timer per line. A click mid-glide lands on the line drawn under the pointer. The first draw shows its line still. Under Reduce Motion everything lands at once, and the emphasis still shows. It is an `AnimatedLayer` composed by `LYRICS` at rest too (`program`), its motion information rather than decoration (`informative`), the lines' places written as it paints (`placed`).

### Form, FormSection, FormRow (Mac: `KoanForm`, `KoanSectionHeader`, `KoanLabeledContentStyle`)

```rust
Form::new("playback")
    .section(FormSection::titled("output").row(FormRow::new("device").control(picker)))
    .section(FormSection::new().row(toggle).footer("Why this matters."))
```

`Form` scrolls, padded 16, sections 16 apart. `FormSection` lays out its header (`fine`, `ink`, 16 above), its rows and its footer (`fine`, `muted`) 16 apart, as a SwiftUI `Section` in the Mac's form column does: the section's parts are the column's own children. `FormRow` is the Mac's two columns: the label in `body` in a 200-point column, then the value (`control`, `muted`) or the control.

### Menu (Mac: `KoanMenu`, the menus' `Label(…, koan:)`)

```rust
Menu::build(window, cx, |m, window, cx| {
    m.item(MenuEntry::new("play").icon(Icon::Play))
     .item(MenuEntry::new("play next").icon(Icon::PlayNext))
     .section("add to playlist")
     .submenu_icon("add to playlist", Icon::Playlist, window, cx, …)
})
```

Built from entries, separators, sections and submenus; an entry's `keys` shows the keys that do the same at the row's end, for menus drawn where there is no menu bar; the panel, rows, glyph column, check, padding and keyboard handling are the menu's. Every verb carries the glyph the Mac's menu gives it.

`control(make)` puts a control in a row of its own, in the rows' insets (a renderer's volume), and `note(text)` a sentence about the rows around it, wrapped at the Mac picker's width rather than widening the panel. `MenuSlot::trigger` opens a menu above its button (the transport's), `trigger_below` below it (a toolbar's). A menu whose content arrives after it opens (renderers answering a search) is made again in place with `refill`, reached through `MenuSlot::menu(which)`; the highlight stays on its row while the row is there. A press outside an open menu closes it and does nothing to what it lands on; the secondary button's goes on, to open the menu there. An entry that is `stays_open` leaves the menu open when chosen, for a choice among outputs or devices, where the tick and the details moving are the answer. A rich entry's second line is one line, ending in an ellipsis with the rest in its tooltip, so a long one never widens the menu. What acts on a row without choosing it is an `action`: a quiet glyph with a tooltip naming it (`lit_action` in the accent while on, as an output's EQ), or a `text_action`, a word or two ("move here"). Where a row's last action is words, a choice's tick shares that last slot with it, as what is chosen is never moved to; beside glyphs the tick keeps its own column. Ticks are in the accent, and the chosen row of a menu of choices stands on the accent at 12%, inset from the panel's edges and rounded, as the Mac's picker draws it; every row's ground is inset and rounded alike. A rich row keeps two lines' height without a second line, its title centred. A menu whose rows change while it is open keeps a `min_width`; pickers of places (outputs, devices) take `Menu::PICKER_WIDTH`, sized for a rich row with its detail and a "move here", so they hold their size. Every row keeps as many slots at its end as the most any row of the menu has, filled from the end, so the actions line up whichever rows have them.

### Controls

`ScrollArea::items(id, items).reveal(ix)` is a scrolling column whose arrow-key position is kept in view. A `ScrollArea` keeps the field being typed in clear of a phone's keyboard; `handle` scrolls it through the owner's `ScrollHandle`, for a page that changes with how far its body is scrolled, as the EQ profile's sheet folds its graph.

`Button::help` and `ToolbarButton::help` give the tooltip as the Mac's buttons do, what it does and its keys ("back (⌘[)"), in place of a glyph-only button's label.

`Button` with the spec's kinds (`Prominent`, `Standard`, `Compact`, `Bordered`, `Link`, `Text`, `Icon`, `IconOutlined`, `Toolbar`) and `busy(true)` while what it does is under way (the ensō after its label, no press taken), `Toggle`, `IconToggle`, `Segmented`, `Picker`, `Slider`, `Stepper`, `TextField`, `Badge`, `Chip`, `Tooltip`, `ScrollArea` and the overlay scrollbar, and `RowList`, the virtualised list of measured rows the queue and playlists scroll in, as they are now.

`TextField::new(&state)` and `TextArea::new(&state)` draw a `FieldState` the page owns (`.placeholder`, `.default_value`, `.masked`, `.read_only`, `.rows(n)` for several lines, `.highlight(spans)` for code; `value`, `set_value`, `clean`, `clear`, `focus`), named by `.label` or by the `FormRow` it sits in (`labelled`, which any row of a label and a control can use), and says `InputEvent::Change`, `PressEnter`, `Focus` and `Blur`. They are koan-kit's own, on GPUI's `EntityInputHandler`: an input method composes in place, underlined; the selection takes Shift with the arrows, a click, a drag, and double and triple clicks, which select and then extend by words and lines; words and lines move as the Mac's fields move them; the clipboard (never for a masked field), undo and redo (typing undoes as one step); a line longer than the field scrolls to keep the caret in view. A single line leaves Up, Down and Escape to its owner, so a field that leads a list hands it the arrows. `set_value` is the owner's: it says no `Change` and starts the history afresh. `clean` empties the field at once, as the person's edit; `clear` is what a clear mark and an owner's key that clears (Escape) call: what the field held fades out leftward from where it stood, and the placeholder waits until it has gone or the field is edited again. Several lines and Reduce Motion empty at once, and a read-only field keeps its text and shows no clear mark. The caret is the accent, one point wide, a shader quad whose blink presents the frame again and draws nothing; it holds steady while the person types or moves, and shows and blinks only in a focused field of the active window. The selection is the accent at 30 % (45 % with Increase Contrast), the caret the hairline's width, so it thickens with contrast too; the placeholder `muted`. The ground is translucent (`field`, `field_hover` under the pointer), so the wash shows through it, with no outline and the focus ring for as long as the field has the keyboard, however it came by it, since a field is the one control a click leaves the keyboard in. `error(true)` outlines it in `bad`, or underlines a field with no ground; the reason goes under it in `fine`. `compact()` is as tall as a compact button; `in_place()` is the text alone with a line under it, `rule` under the pointer and the accent while typed in; a `bare()` one shows only its caret. `CopyField::new(id, name, value)` is a read-only field joined to its `CopyButton`, a `description` above. A code field is the same field: `.highlight` takes a function from the text to tone spans, run again whenever the text changes, so Organise's pattern field colours its `%fields%` and `$functions(` without a field of its own; input assistance (autocorrect, substitution) is never asked of the platform. A screen reader meets a text input (a password input when masked, a multi-line one for several rows) named by its label, with its value (never a masked one's), its placeholder, its selection on a text run, read-only or disabled, and a value its owner sets announced politely; it can set the value, which is an edit like typing. A disabled field takes no focus. A password is never handed to the platform's text services, which are told bullets. A click during a composition ends it, and on macOS the input method discards it whenever the app changes the text or selection itself. Nothing in the field is platform-specific: editing goes through GPUI's input handler, so a touch platform's keyboard drives it as a hardware one does.

A glyph-only button is made with `Button::icon_only(id, icon, help)` (or `icon_outlined`), which takes its tooltip: what it does, with its keys where it has them (koan-gui's `platform::actions::help`, "back (⌘[)"). A glyph-only button made any other way without help or a label fails a debug assertion, so none goes without saying what it does.

`form_entry(field, verbs)` and `form_field(field, points, verbs)`: a field with its verbs after it on one line, the field the form's width or `points` wide, the verbs stretched to the field's height whatever their kind's type.

`Slider::ends(low, high).ends_width(chars)`: the words at the rail's ends in slots so many characters of their face wide, so sliders one above another in a form start and stop their rails level whatever their words.

`Slider::glide(&Glide)`: a value that moves on its own, as a seek bar's playhead does. The owner keeps a `Glide`, sets the value at a moment and its rate (`set`) and whether it is moving (`set_moving`); on macOS the fill and the thumb are then a shader quad that reckons the value at each present, so the slider glides with no frame drawn.

`Masthead::new(id, room, label, tip, on_click).art(small).art(whole)` is a picture across the top of a page, out to its edges and under the bar, `Masthead::room(width, window, cx)` large. Each `art` is laid over the one before as it lands. What does not fit is cut from the foot more than the head. `header(PageHeader)` stands the page's header in its bottom left corner, drawn as the dark appearance is on a dark picture and as the light one on a light picture, whatever the window's, over a shade of the ground that keeps it legible on a bright patch; nothing in it is `muted`, which a picture swallows. Presses on the header's controls are theirs and the rest are the picture's. A header taller than the room makes the picture taller. A picture that lands after the masthead is drawn comes up over `Motion::EMERGE`, over the ground or the picture it takes the place of; the shades under the header and the bar's buttons come up with it, and both turn light or dark once it is half way there. One that is here when the masthead is first drawn stands at once, so scrolling back to it fades nothing in; `arriving(true)` has it come up all the same, for a page drawn only once it has read what it shows, by when a picture may just have landed. A page drawn before it was known to have a picture says when that was, and how tall its header then stood, with `found(at, height)`: the room opens from there over `Motion::SETTLE`, what is under it moving with it frame by frame, and the ground and the picture come up in it. A page whose list has the header out of sight says nothing, since the list would keep the height of a room still opening. With Reduce Transparency or more contrast asked for the header stands under the picture instead. A page with several pictures to choose from asks `Masthead::suits(Masthead::lightness(&picture), dark)`. Under it the bar is clear, but for a shade that fades out past it, and the page's `BlurHeader` draws the buttons at each end light or dark by how light the picture is behind them. As the page scrolls the bar gains the page's own ground over a blur, from where half of what showed of the picture below the bar has gone under it to where its foot does (or from where the header first runs under it, on a picture tall enough for that to be later), and its buttons are as the window is once that ground is past middle grey. It is read from the page's place as the bar paints, so it follows the scroll with no frame of its own. The bar keeps that ground once the picture has scrolled past, which the page's list, no longer laying the masthead out, is told by `Scrollbar::headed`; while a panel beside the page has part of the bar over it, it is frosted as ever. `Strip::new(id, title, &state, (side, gap, columns), count, tile)` is one row of tiles that scrolls sideways under a heading with arrows (none on a touch screen), on the columns of the page's grid; `tile` is told which are near enough to fetch. The page keeps its `StripState`, and may call `StripState::drift` every `StripState::RESTS` to have the row move one tile along: it stands still under the pointer, once moved by hand, and under Reduce Motion.

`Placeholder::new(side)`: what a sleeve, photo or playlist face shows while it has none or none yet, the app icon's ensō faded back on `rule` (the Mac's `EnsoPlaceholder`), one atlas sprite per size. A record's average colour still stands in while its bitmap uploads, since that carries the record. While what it stands for is still loading (`CoverArt::Loading`, `Placeholder::loading(true)`), the same ensō draws itself: the `Spinner`, placed so its stroke lies exactly on the mark (same diameter, brush and centre) in the mark's colour, so loading that ends in no picture leaves the mark where it was. A `Cover` given an `id` fades its picture in over the spinner when it arrives after loading.

`Level::new(id, value, max)`: a whole number on a `Slider` between two glyphs (a volume's speakers by default), `numbered()` to write it after them. A drag moves only the slider and commits once, when let go or stepped by a key: for a value set over the network, where every step would be a round trip and the value reported back lags the hand.

`Spinner::new(side)`, and `.reserving(size)` to hold exactly the room of what is loading, so nothing moves when it arrives. It is the one loading mark: a pane waiting on its rows shows it rather than a word. On the shader path the ensō is drawn from a field baked once (how far along the brush and how far from it each texel is), its head and tail moving with `time`, so it turns smoothly at any size with no frame drawn.

### Motion: the principles

Motion is what makes the app feel made with care, and it is easy to spoil with too much of it. Each rule below is one every component follows, so a page that uses the kit gets the same motion everywhere and writes none of its own.

- **Motion says what happened.** An animation answers something the person did or something that changed: a favourite set, music arriving in the queue, a download finishing, a panel opening. Nothing moves without a change behind it, and nothing moves only to decorate. The playing bars and the wash carry the music's own levels and colour; the motion between their values smooths real data, and is never invented.
- **Quick and quiet.** Every transition is within the motion tokens: `FAST` (80 ms) for a state flipping, `NORMAL` (120 ms) for a marker moving between places, `LEAVE` (130 ms) for something going, `ARRIVE` (200 ms) for something arriving and for a ring answering a press, `SETTLE` (250 ms) for the longest a control takes: an answer that travels, a panel opening. `DISSOLVE` (2 s) is a record arriving alone: the wash dissolving into its field and the accent turning to its colour, together, behind everything. An answer is the accent at low opacity, drawn around or under what was acted on and never over its text. If an animation is noticed for itself, it is too large.
- **Arrive at once, leave with a fade.** What the person causes shows the moment they cause it: a pressed button, a hovered row and a lit control respond on the frame they are touched. What goes lingers for `LEAVE`, so the eye follows it out. A response that waits for its own animation reads as lag.
- **Nothing jumps.** A change mid-flight starts from what is on screen, and a spring carries its speed into the new target (`Animated::to`). Content laid out by a moving size is laid out at its full size and clipped, so a sliding panel or a growing slot moves what is beside it and reflows nothing inside.
- **Motion goes where the thing went.** A sweep draws from the leading edge toward the trailing one; music sent somewhere answers at its destination, the sidebar's queue or playlist row, not where it left.
- **What is first seen stands still.** A page drawn for the first time, a row scrolled in, or a heart drawn fresh shows its state without animating to it. Only a change seen while the thing is on screen answers (`Answerer::follow`).
- **The same interaction moves the same way everywhere.** Motion lives in the kit's components (buttons, toggles, rows, hearts, copy controls, menus, panels), never in a page. A new interaction gets a variant of an existing answer before it gets a new one.
- **Curves.** Quick-out (`Ease::QuickOut`) for what arrives or settles; ease in and out for what loops or breathes, and for what gathers or dissolves in place rather than travelling (a heart emptying, a record's wash and accent arriving); a spring for what the person drags or retargets often; linear only for progress, where the speed itself is information.
- **Free at rest.** Everything that moves is keyframes the GPU interpolates at the display's refresh rate (below). Nothing is capped, paced or stepped by a timer. Nothing runs at rest, off screen or in a hidden window.
- **Reduce Motion is honoured whole.** Transitions land at once, decorative motion stands still, and answers are not drawn. Progress still shows, since it is information.

### Animated (GPU-drawn motion)

Every aspect of the UI is smooth and moves with ease, because any animation is drawn by the GPU through shaders: at the display's refresh rate (120 Hz on ProMotion), with next to no CPU per frame, and nothing at all while nothing moves. No animation is stepped by a timer, and nothing a person moves or answers (a transition, a sheet, a press, a scroll, a drag) is ever paced. Decorative motion that runs for minutes on end and moves less than a pixel a frame is paced instead (`Animated::pace`): the wash's drift and dissolves at thirty presents a second, a seek bar's or download's fill at fifteen, the playing bars at the analyser's thirty. A write to a paced handle is still shown at once, and while only paced motion is on screen an iPhone's or iPad's display link slows to it, so a ProMotion screen refreshes no faster than it needs to. The Mac keeps its display's rate and skips the refreshes no paced motion is due at, since its display link shows each frame at a time chosen ahead and a link slowed and sped up again would show a newer frame before an older one. At every refresh, a wash drifting behind a playing record would cost four presents of the whole window for each one anyone could tell from it, for as long as the music played. An inactive window holds every present to thirty a second, paced or not. Low Power Mode does not: its decorative motion stands still, and what a person moves keeps the display's rate.

Every animation is keyframes the GPU interpolates (#1859), as a browser's compositor does. Anything that moves (the playing bars, a seek bar's playhead, the wash's drift, a download's ring, a control's fill, the spinner) is an `AnimatedQuad`: an element drawn by a fragment program from an `Animated` handle the page writes from any thread. The handle holds sixteen plain values (colours, sizes, flags, written when they change) and eight **tracks**. A track is one segment of a moving value: from, to, when it starts, how long it takes, and its curve. The CPU writes a track when its data changes, at that data's own rate; the program evaluates it at the present's time with `koan_track(u, k, time)`, at the display's rate, with no CPU work per frame. The page and the views around it are not drawn again, and GPUI draws no frame.

```rust
static RING: ShaderProgram = ShaderProgram { name: "koan-ring", msl: r#"…"#, wgsl: r#"…"#, prepare: None };

let progress = Animated::new();                  // kept by the view, cloned to a worker
AnimatedQuad::new(&RING, &progress).size(side)   // declared in render
progress.to(0, share, Duration::from_millis(66), Ease::Linear);  // as the engine reports, ~15 Hz
```

- **`to(k, value, length, ease)`** moves track `k` from where it stands now (read on the present clock, `Animated::now()`) to `value`: a retarget mid-flight starts from what is on screen, and a spring carries its velocity on.
- **`segment(k, from, to, start, length, ease, repeat)`** writes the whole segment, for values whose start is known: an analyser frame at its own time, a playhead from its anchor, a drift that breathes (`Repeat::Alternate`) or a turn that loops (`Repeat::Loop`). **`hold(k, value)`** stands still.
- **Curves** (`Ease`): linear, ease in and out, the theme's quick-out, any CSS cubic Bézier, and a damped spring in closed form. The CPU's `Animated::at` evaluates a track exactly as the program does.
- **Rates are the engine's:** a view hands each value the engine sends to its `Animated` as the next keyframe, and the GPU interpolates. The bars' bands glide over the gap between the analyser's frames; a seek bar's playhead takes each anchor the engine reports (a seek, a pause, a skip), its downloaded part each reading of the download; the wash, the controls' fills and the spinner are written once and run by themselves. No rate is set or assumed in koan-kit or koan-gui.
- **States** arrive at once and leave over `Motion::LEAVE` (130 ms): the pointer reaching a control lights it, and its fill fades out once the pointer has gone (`transition` and `fill` in `components/mod.rs`), on the ease-in-out curve rather than the quick-out, whose fade is three quarters gone in two frames and reads as a cut. Every control and row follows this rule; Reduce Motion makes both instant. Text, glyphs and edges fade the same way through colour slots: a control holds one only while its leave fade runs. A row a click acts on that is not one of the kit's rows takes `lit_row`, which lights it the same way. A control of a page's own whose colour changes under the pointer (the transport's trailing items) takes `hover_tint(id, rest, lit)`. The record's accent is drawn through slots of its own (fill and text, per appearance), so a new record's accent turns on the GPU as the wash dissolves to it, over `Motion::DISSOLVE` on the same in-out curve, mixed in OKLab so the hue turns rather than passing through grey.
- **Parking** is the kit's: a window presents while any track on screen moves and once more as the last comes to rest, then parks; a hidden or occluded one is not woken; a quad off screen is not in the scene.
- **Reduce Motion:** a `.decorative()` quad's tracks stand at their ends, a repeating one at its start. Progress is not decorative.
- **`AnimatedLayer`** moves what an element paints: its content is drawn into a texture of its own (a GPUI layer group) and composed at each present with opacity, offset and reveal tracks (`LAYER`). It is a layer only while a track moves, painted plainly once settled; shaders inside it are drawn over it at their own place. `FadeIn` and `Reveal` are built on it.
- **Motion a finger drives** (`components/follow.rs`) is a layer too, composed at rest as well while a finger holds it away from its place. Each gesture event holds the track at the finger's value (`hold`), with no frame drawn; the release hands the GPU the rest of the way as a segment, and the owner draws again only when the layer is let go, a timer of the settle's length later (`settle_length`, nothing under Reduce Motion, which lands a release at once but still follows the finger). `Follow` offsets a layer (Now Playing pulled down, a queue row swiped). Every release carries on at the speed the finger let go at, read by `Speed` from the gesture's steps: `Follow::release` lands at rest on a curve whose first slope is that speed and whose last is zero, so nothing overshoots, and `Push::release` on the navigation stack's critically damped spring (`Spring::PUSH`), its velocity clamped so it never passes its place; `Follow::fling` leaves at it, for a page or row thrown off the screen; the rubber band springs back from it. Nothing a finger moves starts again from rest when it lets go, and a quick flick (`Speed::FLICK`) does what the swipe was going to however short it was; `SwipeAction` slides a row over the action filling the strip it uncovers; `Push` is a navigation stack's push, one progress track that the page in front (`PUSH_FRONT`) and the page under it (`PUSH_UNDER`: a third of its way behind, clipped to the uncovered strip, under a fading veil) both read. `PageStack` (`components/stack.rs`) is the whole stack's motion over a `Push`, for any app: a page pushed coming in, back by a button, and the swipe from the leading edge, its owner keeping the history and implementing `Stacked` for the step back and the push come to rest. The page under is drawn from the swipe's first move, since one the platform offers may go to a scroll instead and is then never heard of again. The numbers every one of these moves by (deceleration, projection, the rubber band, springs by response and bounce, the commit rule) are iOS's, in `components/physics.rs`; `docs/design/motion.md` says where each comes from. The phone tab bar's rule glides by an offset track on its layer the same way. `Elastic` is a phone page's rubber band: it listens to touch scrolls in both phases, so a pan or a fling that nothing under the finger could take pulls the whole page, as one layer, along UIKit's rubber-band curve and bounces back on a spring (`Animated::throw`); a list of any kind has it without knowing. `Giving` is the same band for a list with something standing around it, in its own place and clipped to it: a sheet's `body`, a `ScrollArea` that `gives`, a picker's rows. It is turned on per list, for one no `Elastic` page holds, since both would give at once; a list that fits does not give.
- **Only reflow is computed on the CPU**: motion where layout changes, such as `SplitView` and `Slide` opening a column and the filter field opening across a phone's toolbar (its text, caret and clear mark are laid out at each width). Everything else is tracks. `request_animation_frame` remains only for that reflow, for waiting on a layout to measure, for pacing sleeves into the atlas, and in the fallbacks for a renderer without shaders.
- An element that lays itself out (the bars' slot, the slider's rail) calls `Animated::attach` in prepaint and `Animated::paint` in paint instead of declaring an `AnimatedQuad`.
- `SHADED` says whether the platform draws them: Metal on macOS, wgpu on Linux. Where it does not (Windows, not yet built), the component draws its fallback from `Animated::at`.

The renderer keeps the last drawn frame as layers split at the shaders, so a present composes the layers and the quads rather than drawing the scene: its cost is the quads and a few full-window copies (the fork's shader quad commit describes the layering).

### Chart (Mac: the EQ's response graph)

`Chart` draws data on the keyframe layer above, so data, ranges and points move on the GPU and a chart at rest costs nothing. A page declares it each render: an x and a y `Axis` (linear or logarithmic, ticks chosen or given, labels formatted), `Series` (a line, solid or dashed, or an area from a line to a level or to another line), horizontal `Rule`s with an optional label, `ChartPoint`s that drag within ranges, and a `Legend` that wraps. It is as wide as its container, and as tall as a height given or, with `fill`, as its container leaves it, so a frame that folds carries the plot with it; its y labels' column is as wide as its widest label. The chart compares what it is given with what it last drew and writes only what changed.

- **Data is an image.** A series' samples are packed into a small image, five rows of 24-bit values (x, the y it moves from and to, and an auxiliary row moving with it: a line's length so far for its dashes, or an area's second line). A fragment program draws the line from it by its distance to the nearest segments, or the area between its edges. New values make a new image whose `from` row is the series as drawn at that moment, and track 0 moves the phase between the rows, so a series eases between data sets with no frame drawn.
- **Data and display rates are decoupled.** Each series says how it meets new values (`DataMotion`): eased over a length; interpolated over the sample interval, drawn one sample behind and exactly through every sample; or extrapolated, drawn current as each sample lands and carried along the last two samples' rate for one interval, which the next sample corrects. A feed at 15 Hz is fifteen images a second and the GPU draws every frame between them.
- **Axes are tracks.** An axis's range is an affine map from a value to its share of the plot, and a rescale eases the map's two coefficients. Every value then moves in a straight line between where the two ranges put it, so the series (whose tracks hold the map framed for their own box), the grid, the points and the labels (as `LAYER`s moved by offset tracks with the same curve and start) move together exactly.
- **Points** stand under the pointer while dragged and settle where their owner puts them. A drag calls `on_press`, `on_step` and `on_release` with the values under the pointer, held to the point's ranges, and the owner moves the point; a drag on the plot away from every point is reported the same way, for painting a curve. Under touch the plot claims a drag (`koan_touch_drag`) and a point is taken within a finger's reach.
- **Only layout runs on the CPU**: the ticks, which labels fit (thinned by rank so they never collide as the plot narrows: decades before 2s and 5s on a logarithmic axis, every other step on a linear one), and the images, made again when the data, the plot's size or a dashed line's range changes.
- **A mark's quad covers only what it can reach.** Every present runs each mark's program over its quad, so a quad is the box its data spans under both ends of any axis glide (a point's, from where it is drawn to where it settles), and an area to a level only where it stands off the level. The program is told where its quad sits in the plot and reads positions in the whole plot. An EQ of fifteen bands costs its bands rather than fifteen plots: on a phone, a tenth of the fragments it took when every mark covered the plot.
- Under Reduce Motion every change lands at once. Where the renderer draws no shaders the chart paints its resting state as paths.

The EQ's response graph is a client: it hands the chart the core's values at the core's frequencies (the AutoEQ grid), the bands' handles as points, the level as a dashed rule, and its drag rules (Option for Q, painting a graphic curve) as handlers. The storybook's charts page shows each part.

### Answers (Mac: `symbolEffect(.bounce)`, the toggles' and fields' transitions)

A control answers what was done to it, by itself, so every page that uses it answers alike: `Answerer::of(id)` taken as the control draws, `start(answer, colour)` from its own handler, and `layer()` as its last child, one `ANSWER` shader quad over the control and a little past it, in the accent at low opacity. Two tracks move it: its time, which its fade follows, and its travel on the answer's own curve. Nothing moves at rest, and the quad leaves the scene when the answer ends; under Reduce Motion, or where the renderer draws no shaders, nothing is drawn.

The showpieces answer through the glyph itself (#1750): `Answer::Fill` and `Answer::Empty` for the heart (the fill pops in past its size with particles thrown out, or deflates, squashing), `Answer::Morph` for play folding into pause, shuffle's arrows crossing and repeat spinning round with its "one", and `Answer::Nudge` for a skip. One program, `GLYPH`, draws the icons' own strokes on their 24-point grid while the answer runs, and the control hides its icon meanwhile (`Answerer::glyph_live`, `glyph_layer`), so at rest and at either end the icon is the one drawn everywhere else. `Heart`, `BarControl` and `Button` follow the state they show, so a change from a shortcut or another device moves the glyph as a click does. `examples/glyph_frames.rs` draws each at points through its run into a PNG.

Every other glyph on a `Button` answers through `Gesture` (#2170): one program, `GESTURE`, samples the icon's own raster (`gesture_raster`, made on its first press and kept per icon, stroke and size) and moves it as its verb means, in place of the ring or the lift. Something put somewhere drops onto a line drawn under it in the accent (queue, add to a playlist, download, save, organise); something sent out lifts (share, export); something added or chosen pops; something taken away squeezes thin; something run again turns once; undo and redo swing; arrows and chevrons step the way they point; play next's triangle steps forward as its lines make room; the rest rock on their centre. `Gesture::of` matches every icon without a wildcard, so a new icon is given its motion there. `examples/gesture_frames.rs` draws one icon per gesture through its run. The web kit's glyphs answer with the same motions, by the same figures (`koan-kit-web/motion.css`), as their control is let go.

A change the control learns of rather than sees done (a favourite set by a shortcut or another device, music queued from a menu) answers through `follow(mark, answer, colour)` as the control draws: `mark` names the state, and a draw that finds it moved starts the answer. A control's first draw only notes the mark, so a row scrolled in shows its state still, and a change the control answered from its own handler a moment earlier is not answered twice. `announce` answers the first draw too, for something whose appearing is the news, and `note` records a mark without answering, for a state answered only on the way in. A toggle turned on and a segment chosen answer this way, so the arrow keys, a shortcut or Settings read again answer as a click does.

| Control | Answer | Length, curve |
|---|---|---|
| `Button` glyphs (each its `Gesture`: drop, lift, pop, wipe, turn, swing, nudge, wiggle) | the icon moved as its verb means | `SETTLE`, quick-out |
| `Button` (glyph kinds, toolbar, where the glyph has no gesture), `BarControl`, `IconToggle` and `Toggle` turned on, `AvailabilityMark` as a download lands | a ring leaving the glyph or box | `ARRIVE`, quick-out |
| `BarControl` with `answer(Answer::Streak(forward))`: previous and next | a short streak leaving the glyph the way it points | `ARRIVE`, quick-out |
| `Button` with a word (every kind but the glyph-only ones: a press is never left unanswered), the stepper's buttons, `CopyButton`, `NavRow::arrivals` (music sent to the queue or a playlist from a button or menu, seen from across the window) | the ground lifting and settling | `SETTLE`, quick-out |
| `Heart` filling, the album tile's included, however the favourite changed | six dots leaving the heart | `SETTLE`, quick-out |
| `Heart` emptying | a ring closing in on it | `ARRIVE`, ease in and out |
| `TableRow::landed` (rows dropped, moved or added to the queue) | the ground lifting under the text and settling | `SETTLE`, quick-out |
| `Segmented`, a `TextField` taking the keyboard, `NavRow::accept` (a drop on a sidebar row), `CopyText`, `NavNote::said` (a notice appearing) | a line drawn in under it from its leading edge | `SETTLE`, quick-out |

`SplitView::shown(bool)` opens and closes the leading column, and `Slide::new(id, &state, shown, width)` does the same for a panel at a page's trailing edge (the lyrics), its owner letting the panel go once `SlideState::closed`. Both ease the width over `Motion::SETTLE` on the CPU, re-laying out the page beside them at each frame's width; the panel's own content is laid out at full width and clipped, so it does not reflow. At once under Reduce Motion, and a closed panel draws nothing.

The storybook's motion playground plays a value on one track as a component would: what it moves (position, opacity, scale, colour), the easing (linear, in-out, quick-out, a Bézier whose handles drag on the plotted curve, a spring with its stiffness and damping), the length and the repeat, on a sample drawn at the display's rate, with a scrubber and the `Animated::segment` call to copy. It doubles as a visual test of every easing.

`PlayingBars::new(color, attach)` (Mac: `PlayingLevels`): the playing bars, `BarMetrics` in size, an animated quad drawn from the bands in a `BarLevels` that the app writes. Where the renderer draws no shaders, `attach` records each slot's `BarsPlace` and the app paints them as quads over the window's content inside `bars_overlay`. `renderer_mark(color)` takes the bars' place while the music plays on a renderer handed the file itself, where nothing passes through to measure. `live_bars(color)` is bars the kit's one feed moves: the app says where the bands come from once (`install_bars`, a stream of heights that yields only frames that moved), and the feed reads it only while a bar is on screen in a window that shows (the roots report hiding and showing with `bars_visibility`, observe `bars_feed` and draw `paint_bars` last), gliding each frame over the gap since the last into every slot and the window's prism (`bars_prism`).

`Prism`, `Burst` and `Sheen` (Mac: `Support/Rainbow.swift`'s flourishes): the hidden rainbow appearance, every part a decorative quad on `Animated`. A `Prism` is one window's uniforms, fed the analyser's bands through `hear`, which finds the beat as an onset of the low band over its running average and records its strength and moment; the programs decay it, so a beat fades with nothing written. It draws a layer over the wash (`wash`: a kaleidoscope of plasma through the palette, rippling with the low band), the beat's glow at the edges (`pulse`), a mirror ball (`ball`), turning only while it runs, and over the page the disco (`disco`): the ball's spots wheeling across the window from where it hangs (`ball_at`), stage beams sweeping up from the foot, four-pointed glimmers, falling glitter and a flash on the beat. Every flash rides the beat or a burst (the sweep between records, confetti, the sticker), and flashes start at most three times a second in a window: its prism and its bursts share one gate (`Prism::gate`, `Burst::sharing`) that keeps `MIN_BEAT_GAP` between any two starts, WCAG's general limit for flashing. Over that, the party (`party`): six lasers criss-crossing from the top corners, pyro shooting up from the foot on each beat, glossy hearts floating up. Beats are at least a third of a second apart, so no flash comes more than three times a second. A `Burst` is thrown from a point and stops by itself: `confetti`, `sweep`, the ring of colour between records, or `sticker`, brat's wordmark on lime or a chrome star popping in mid-window as the appearance comes out. `hang_ball` and `hung_ball` hang the ball in the window's top right corner, clear of a toolbar, and lay it out there. While `KoanTheme::prism` says the appearance is drawn, what carries the accent as a fill carries the palette's gradient instead (`PrismFill`): a progress bar's fill, the chosen tab's rule. `Sheen::glitch` splits what it covers into pink and cyan for a blink every five seconds, as the Mac's title glitches. `Sheen` passes a band of the palette over its parent. `PlayingBars::prism` and `Slider::prism` switch the bars and a gliding fill to rainbow programs with the same uniforms. Two palettes, hyperpop and brat's lime. An app mounts none of it while the appearance is off, so off costs nothing; under Reduce Motion every clock stands still, the app mounts none of the window's layers, and a `Sheen` draws nothing. A prism's clock runs only while music plays and its window is in front and shown; a window's root registers its prism (`Prisms::set`), and every `Sheen` and `PrismFill` drawn in that window runs and stops with it, so nothing of the appearance presents while paused or behind. A burst's quad is mounted only while it flies (`Burst::live`). The disco's spots take their places from their index by the golden ratio's fractions and skip a pixel outside them before working out a colour, since they are 48 tests a pixel. The prism's sizes, and the ball's place in points, grow with the spacing (`style` takes the device scale times `Scale::space`), so the spots wheel from the ball where it is laid out at any spacing. `Slider::prism(Some(brat))` draws the trail in brat's lime as everything else in brat goes.

`SectionHeading::new(title)` (Mac: the artist page's section titles): the heading over one of a page's sections, `body` in `strong`, its room above and below its own; `trailing` takes the section's own verbs. Every section is headed, a single one included, where the Mac's artist page heads sections only when there are several: a discography of albums alone still says what it is. A list measuring its items takes `SectionHeading::height`; a uniform list, whose items share one height, draws it `in_row` at a row's height with the title at the row's foot (the artist browser's initials), and `id` names it where one title heads several sections.

`FadeIn::new(id, element)`: what arrives after its page (a photograph, a biography) fading in over `Motion::NORMAL`, or appearing under Reduce Motion; `slowly()` takes `Motion::EMERGE` (600 ms, ease in and out), for a picture as wide as its page. It takes no size of its own, so the element lays out as it would unwrapped: a wrapper that fills its parent takes the whole header row from the title beside a photo.

`Reveal::new(id, size, element).arriving(true)`: room made for what arrives late, as an artist's photo does: the slot grows from nothing to `size` over `Motion::NORMAL`, moving what is beside it along, while what it holds fades in, laid out at full size and clipped rather than squeezed. Not arriving (known when the page first drew), it stands at its size. A layout change, so it runs on GPUI frames for its length; instant under Reduce Motion.

`EmptyState::new(icon, title).detail(…)` (Mac: `KoanUnavailable`), centred by the page's body. It measures the area it is given and, where that is narrower than a short title needs or shorter than its glyph, title and detail, draws itself smaller to fit, down to half size; past that it is clipped to the area, so a narrow queue column or the lyrics beside a small window never draws it over the sidebar. The scale follows the area a frame after it changes.

### AvailabilityMark (Mac: `AvailabilityMark`, `TransferMeter`)

`AvailabilityMark::new(Some(Availability::…))`, `.picked(selected)`: where a track's file is (kept on the server, downloaded from it, a local file) or how its download is going (next, queued, failed, a ring filling as the bytes land), `fine`-sized and right-aligned, a word where the look hides icons. A transferring mark is handed the transfer's `Glide` (its share at the last report and its rate) and draws `ProgressRing::glide`, a shader quad reckoning the share per present, so the ring fills with no frame drawn and nothing is read while it does; where the renderer draws no shaders it draws the glide's last value each frame it shows. `Slider::reach(&Glide)` is the seek bar's counterpart: the rule dimmed past what has arrived, the arrived part drawn by the glide's own shader. Every row that says where a track is draws this one mark: the queue, the library's track rows, playlists. `ProgressGlides` keeps one thing's glides, a ring's per colour, a slider's reach and a bar's, fed by its `ProgressReport`s: a share lower than the last starts the glides afresh, and `end` stops them where they stand.

### SelectionBar (Mac: iOS's `SelectionBar`, the Mac's menu on a multi-selection)

`SelectionBar::new("3 picked").verb(id, text, run).element(trigger).on_done(run)`: along the foot of a page while picking, the count leading and the verbs trailing as `Text` buttons, then done. One bar for every page that picks, so its verbs read the same everywhere.

### Banner (Mac: `ServerBanner`)

`Banner::new(icon, message, tone).action(label, run)`: a line across the top of the page column for something true of every page until it is put right, the server this device cannot use. `fine` in its tone over a rule, two lines at most, the action a compact button at the far edge.

### Record tile (Mac: `AlbumGridCell`, `AlbumCollection`'s tiles)

`TileGrid::for_width(width, scale)` lays a record grid out: `TileColumns` across, the page's margin, each row's height with its caption, and the measures a tile's owner tells its parts apart by (`caption_lines`, `TileArt::on_heart`). `TileArt::new(id, side, sleeve)` is the sleeve (`id` names the record, so each tile's heart answers on its own) and what lies over it: the codec and the release's badge, the play mark or the starting ellipsis over a dim, the playing bars, the share on this device as a bar along the foot, the heart on its disc, and while picking the tick and the picked outline. While a sleeve is on its way the ensō draws itself (`TileSleeve::Loading`); one that arrives fades in over the record's colour, or over that ensō where no colour stood in. The tile's one interactive element and its engine wiring stay with the page.

### Lists (Mac: `KoanTable`, `NSCollectionView`)

`uniform_list` and `list` with their handles, `list_scrollbar` over either, `offset_down` for a handle's offset, `OVERDRAW` for a `list`'s layout past the screen, and `width_probe`, which keeps a page's width and redraws it when it changes. A page of `TableRow`s takes `table_list`; one laying out tiles a row at a time takes these.

A list's keyboard cursor is a `ListCursor` (`list_keys`), placed by a click with `click`, which keeps the pick's origin on a ⇧-click so the arrows and ⇧-clicks extend the same pick, and kept on its row through a reload by `relocate`. Where the cursor is laid out is the page's `CursorSpot`, handed to what draws the cursor (`TableRow::spot`, `NavRow::spot`, `TileArt::spot`, `Pill::spot`): its ring writes its bounds there as it is laid out. `ScrollArea::follow` and `Collection::follow` scroll a cursor into view from those bounds each time the keys move it (`CursorSpot::moved`), a pill in its flow or a tile in its row included, and `koan_context_menu_at` opens the menu key's menu under it. A question, a presented sheet and an open menu are focus traps: Tab stays among their controls, through the window's root or, for an app that binds Tab itself, `sheet::step_focus`.

### Names, tabs and status (Mac: `LinkText`, Settings' tabs, its status line)

`link_text(id, text, ink, link_action(...))` is a name that leads somewhere, underlined under the pointer; `name_line` sets a line of them on one baseline, each ending in an ellipsis rather than cut mid-glyph. `TabStrip` is a window's tabs, glyph over label, the chosen one in the accent and underlined. `Status::new(word, tone)` is a state as a square mark and a word in its tone, the mark the ensō while `busy`. `StatusLine` is the one line at a window's foot that says what is under way or how it went. `Sparkline` is a small line through a series of values, an EQ curve's thumbnail. `FormRow::compact()` takes an 80-point label column for a popover's rows. `SecondaryWindow::transparent_titlebar()` runs the content under the title bar, the window drawing its top `strip_height()` itself.

### Sheet (Mac: `koanSheet`, `KoanSheetAction`)

`sheet::{panel, wide_panel, screen, content, head, head_data, band, body, foot, note, scrim}`: the square panel (`wide_panel` for a body ending in a table of paths), its head with the title and trailing actions, its scrolling body, and a foot where it needs one. The head is given to the body, `body(id, look).head(head(…))`, and the foot likewise with `.foot(…)`: the body passes beneath them, and each is frosted while it does and clear otherwise, in place of a rule. A head over content that does not scroll (organise's form) is drawn first instead. A panel is as tall as its content up to the room the window leaves it, and its body scrolls past that; a view drawn inside a panel makes `content` its root, since a plain column would keep its content's height and run off the window rather than let the body scroll. On a phone the scrim holds the panel inside the safe area on every edge and above the keyboard. `screen` is a sheet that is a screen on a phone (the EQ sheets, which the SwiftUI app pushes as pages): the whole window, standing on the window's wash (`wash::WindowWash`, as Now Playing does) rather than an opaque ground, its content inside the safe area; on the desktop it is a panel over a scrim like any other. `sheet::present(view, window)` shows a sheet that is a view of the app's own, one that lives while it shows (organise, previewing as it is typed), over the shell and under any question it asks, holding the keyboard while it does; `sheet::close`, or Escape once nothing inside it has taken the key, takes it away. A sheet busy with something it must see through (organise moving files) calls `sheet::hold(true)` and Escape leaves it showing until it lets go or closes. `sheet::layered(Layer, element)` draws an overlay after the window's content, so a panel, a sheet or a question covers the playing bars the root paints over the page; `Layer` orders them (panel, sheet, question). Everything it draws carries the `sheet::MODAL` key context, which the app binds its shortcuts outside, and stops a ⌘ or Ctrl key nothing inside it bound, so neither a shortcut nor the macOS menu bar's key equivalent acts behind a sheet. `sheet::Asking` is a window's one host for the question a write asks first (`confirm` with the lines that will change, `name`), drawn over the shell, its buttons trailing in the head: the way out compact, then the verb, prominent, or compact in `bad` where it destroys something. A head whose actions would leave its title no room puts them under it. Every sheet in koan-gui is built from these.

A sheet, a question or the command bar comes up with its veil fading in under it (`Veil`, which `scrim` draws) and its panel rising a step as it fades in (`Rise`, around the panel), over `Motion::ARRIVE` (200 ms) on the ease-in-out curve, so it reads as arriving over the page rather than replacing it. Put away, it fades out over `Motion::LEAVE` (130 ms), on the same curve, where it stood (`Fading`): `sheet::Asking` keeps the presented sheet and the question for that long, and an owner drawing its own (the shell's command bar and shortcuts) does the same, drawing it under the ids it had so its entrance does not run again, covered so it takes no input. Under touch a panel comes up from the foot and goes back down to it, over `Motion::SETTLE`, while its veil lifts. All are GPU layers; under Reduce Motion or Low Power Mode they come and go at once. An entrance runs once per place, so a sheet replaced in place does not rise again.

Motion that explains where something came from is drawn the same way: `ZoomIn` opens a held menu or the artwork out of the press (`ZOOM`, scaling about a point), `Flying` carries the mini player's sleeve into Now Playing's art, `Hang` drops a notice from behind the bar and takes it back, and `Shifted` moves a row from where it was to where a neighbour's change put it.

The question host gives the keyboard back to whatever had it when it asked, once the question is answered or put away.

### DenseTable (Mac: the EQ's band table)

`table_list(id, count, rows)`: a virtualised list of `TableRow`s, made a screenful at a time, for a table too long to build whole (a library's organise plan).

`DenseTable::new(columns).header(…).rows(…)` with `Column::fixed(width)` or `Column::flex()` and an `Align` each: the compact table an editor shows, where every cell may be a field. A `DenseRow` can `span` cells (a graphic EQ's curve across four columns) and carries a `trailing` menu; `trailing_width` keeps that room on every row, the header's included, so the columns line up whichever rows have one. Columns, gutters (16, or 8 at a phone's width, which has no room for more) and row height are the table's, as is the rule under the header; rows declare cells.

### ProgressRow and StatusBlock (Mac: `ActivityIndicator`, `SidebarView`'s foot)

`ProgressRow::new(title).counts(…).detail(…).fraction(Some(f))` with an optional `on_stop`: one running task, its bar determinate or not, a hairline under a 3-point fill as `ProgressBar` and `Meter` draw it, padded so the bar never meets the next row. `StatusBlock` is a sidebar's foot under a row rule: `line(icon, text, tone)` for what the device is connected to, `figure(text)` for each count beneath it. A `link` line ("connected to …") opens what its tooltip names when clicked.

### Choice menus (Mac: the EQ's pop-up menus)

`choice::menu(id, shown, Trigger::Field | Trigger::Word, items, window, cx)`: a control showing what is chosen (a field with a chevron, or a quiet word) that opens a menu panel under it, of `Item::choice` rows ticked where in force, `Item::action`, `Item::destructive`, `Item::Heading` and `Item::Rule`. The window keeps its open state under the id; escape, a press outside or a choice closes it. `Picker` stays the form's control for picking one of a list.

### QrCode (Mac: the invite and pairing codes)

`QrCode::new(dark, side)` from the modules row by row, and `element(side)`, `QrCode::SIDE` across unless there is a reason: dark runs as quads on a light quiet zone of four modules and a 12-point border in either appearance, since phones read that best.

### SecondaryWindow (Mac: Settings, About)

`SecondaryWindow::new(title, app_id).size(w, h).min(w, h)` or `.fixed()`, then `open(cx, build)` (or `options(cx)`): a window beside the main one, centred at its size in points, its content under the root the kit's sheets, menus and fields draw in. `MainWindow::new(title, app_id).place(saved).min(size).buttons_at(origin).open(cx, build)` is the app's own window: put back where it was left, its content under the title bar on macOS with the window's buttons on the toolbar's ground. `moves_window(area)` makes bare space move the window and zoom it on a double click, as a title bar does; where the compositor leaves the decorations to the app (`draws_decorations`), `window_buttons(on_close)` and `close_button(on_close)` are the buttons a toolbar or a top strip carries.

`opens_panel(id, trigger, content)` is a control that opens a panel under it, made each time it opens, with a `Dismiss` for its rows; `ToolbarMenu` is one with a toolbar button, `TextTrigger` the word that opens one in a form row or the selection bar. `anchored_panel` stands a panel by the control that opened it and keeps it in the window. `popover_panel` is the popover for controls rather than a menu's rows (a browser's filters). `CopyButton` copies a value under a label that says what it copies ("copy link"); `CopyText` is a value that copies itself when clicked or, focused, on Return or Space, a button to a screen reader named by what it copies. Each says "copied" for a moment after. `title_text` is a title outside a page's header (About, a confirmation). `TextArea` (with `AreaState`) is several lines of text on a field's ground. `sheet::trap_focus` keeps Tab inside a sheet its owner draws. `RowMetrics::lead_width(count)` is a number column measured in the face its numbers are drawn in.

### MenuBar (Mac: the standard app, Edit and Window menus)

`menu_bar::MenuBar::new(name).settings().version(v).menu(own).install(cx)` gives an app the baseline every Mac app has, so one built on the kit does not start with an empty menu bar and a dead ⌘Q. The app menu has About, Settings… (with `settings`), Services, Hide, Hide Others, Show All and Quit; Edit has Undo, Redo, Cut, Copy, Paste and Select All; Window has Minimize, Zoom and Close; the app's own menus go between Edit and Window. The kit answers everything but `Settings`, which the app handles, and `About`, which shows AppKit's standard panel unless the app takes it with `own_about`; `version` puts the app's version in that panel when no bundle supplies one. Close asks the window's `on_window_should_close`, as its close button does; an app with menus of its own answers its own close command the same way with `menu_bar::answer_close::<A>(cx)`.

The application's keys (⌘Q, ⌘H, ⌥⌘H, ⌘M, ⌘W, ⌘,) are bound with no context, so they work with any window in front, or through the menu bar with none, and collide with no field's key. Edit's items are the text field's own actions, so they show the field's keys, act on the focused field, and are greyed where none has the keyboard. `install` runs once, at start-up. The keys and the answers are macOS's alone: elsewhere `install` only sets the menus, since a desktop with no global menu bar has its own keys for quitting and closing, and GPUI cannot close a window there as its close button does.

`koan_kit::app::platform` holds what the app asks of the platform beyond its windows' content (start-up, the menu bar and the Dock's menu, the system, the keymap, a scroll's phase), `app::image` the decoded sleeves the components draw, and `app::test` the test harness. koan-gui reaches `raw` only where it draws by hand: the EQ graph and the profiler's measurements.

## Accessibility

Every koan-kit component reports itself to the accessibility tree GPUI builds over AccessKit (VoiceOver, Orca, UI Automation), so a page made from the kit is read without code of its own. The tree is built only while assistive technology is attached, so this costs nothing otherwise. Each sets its role and name beside its id (`accessible` in `components/mod.rs`) and answers a reader's click with the handler a pointer would call (`answers_click`):

A node's id must be unique among its siblings with ids, or GPUI's tree builder asserts. A component named by its text (`Badge`, a section heading) takes `key` where the same text stands in rows with no id of their own. A slider or segmented control its owner did not name is named by its id read as words. A sheet's panel takes its name (`sheet::panel(name, look)`): a dialog met unnamed says nothing of what it asks. A submenu's row says whether its submenu shows (`MenuRow::expanded`).

| Component | Role, name and state |
|---|---|
| `Button`, `ToolbarButton`, `PlayButton`, `ShuffleButton` | Button, named by the label or a glyph's tooltip ("shuffle Hounds of Love") |
| `Toggle`, `IconToggle` | Switch, toggled |
| `Slider` (`named`), `Level` | Slider: the value, its range and step, and the low end's text as the value said ("1:00"); Increment and Decrement step it as the arrow keys do |
| `Stepper` | SpinButton, with value, range and step; Increment and Decrement |
| `Segmented` | RadioGroup of RadioButtons, the chosen one toggled, with their place in the set |
| `Picker` (`named`) | ComboBox, named by its form row's title, the choice as its value, expanded while open |
| `MenuPanel`, `MenuRow` | Menu of MenuItems, a checkbox item where it ticks, its second line as the description |
| `NavRow`, `NavHeading` | Link, selected where it is; Heading |
| `PageHeader`'s title, `SectionHeading` | Heading, levels 1 and 2 |
| `Badge` | Label |
| `Stars` | Label, the score in words ("3.5 out of 5") |
| `Masthead` | Button, named by what a press does |
| `Strip` | Its heading, its arrows as Buttons; its tiles are the page's |
| `ProgressRow` | ProgressIndicator, with its share and its counts |
| `EmptyState` | Group, named by what it says |
| sheets' `panel`, `Viewer` | Dialog |
| `Toolbar` | Toolbar |
| `TableRow` (`spoken`, `place`, `on_reveal`) | ListItem, or Heading for a record's heading, read as one line ("Cloudbusting, Kate Bush, Hounds of Love, 5:10, favourite"); its place in the list; selected. The links and the heart inside stay reachable as its children |
| `RowList` (`named`), `spoken_list` around a `uniform_list` | List, named for what it holds |
| `Banner`'s message, `NavNote` | Status, announced politely as it appears; Alert, announced at once, where something went wrong |

A disabled control is reported as disabled (`aria_disabled`, from koan's fork of GPUI) and drops its actions. Live regions are `aria_live`, also the fork's. An announcement carries its words as both name and value, since VoiceOver reads a live node's value and Orca its name, and sits on a leaf: a live region's descendants are live too, so a button or link inside it would be announced again. A progress row is not live; a reader reads its counts when it comes to it, rather than at every tick of a scan.

What only a reader reads, a row's spoken line, its place and its reveal, is worked out only while one is attached (`Window::is_a11y_active`; koan-gui's `Paint::a11y`), since a list's rows are made again at every scroll frame.

A virtual list draws only the rows on screen, and only rows drawn are in the tree. Each row says where it is (`place`: "row 412 of 5,000"), and when a reader moves to one it asks the list to bring it on screen (`ScrollIntoView`), which `on_reveal` answers by scrolling the row's neighbours into view (`RowListState::reveal_around`; `reveal_around` for a `uniform_list`, which keeps one scroll and so asks for the neighbour the reader is heading for), so the next row is drawn before the reader reaches it.

Pages say what no component says for them through `koan_kit::app::a11y`: the sidebar is navigation, the stage main, an album tile a link to its record, the transport's track line a polite live region.

`Placeholder` and the wash take no role and stay out of the tree. A node's id is its global element id, so components whose ids are made from content keep them stable. A text field is a text input (a password input, masked, or a multi-line one) with its value, placeholder and selection: one text run as a synthetic child, the selection set on it, so a screen reader reads where the caret is and what is selected; it takes a screen reader's focus and its request to set the value. `tests/a11y.rs` reads each component's node out of the tree, its state included, and sends a click, an increment and a scroll into view through `Window::dispatch_a11y_action` as a screen reader would; `Window::set_a11y_active_for_test` attaches one, since GPUI's test platform never does.

## Swift roles and their GPUI components

| Swift (`KoanTheme.swift`, `Views/`) | GPUI |
|---|---|
| `KoanType`, `.koanText(role, tone)` | `TypeRole`, `KoanStyled::text_role`, `Tone` |
| `KoanTheme.Space`, `spaceScale`, `sizeScale` | `Space`, `Look::space`, `Scale` |
| `KoanTheme.hairline`, `KoanDivider` | `HAIRLINE`, `MenuSeparator`; a `Divider` component (gap) |
| `Motion`, `.koanAnimation` | `Motion`, the components' `fade` |
| `KoanIcon`, `Icons.swift`, `LayerSymbol` | `KoanIcon`, `Icon`, the glyph atlas |
| `KoanLabel` | `Button`/`NavRow` with an icon; a `Label` component (gap) |
| `koanButton(kind)`, `KoanButtonStyle` | `Button`, `ButtonKind` |
| `KoanToggleStyle`, `KoanIconToggle` | `Toggle`, `IconToggle` |
| `KoanSegmentedPicker`, `KoanPicker`, `KoanListPicker` | `Segmented`, `Picker` |
| `KoanSlider`, `KoanStepper` | `Slider`, `Stepper` |
| `koanField`, `KoanSearchField` | `TextField`, `FilterField` |
| `koanBadge`, `koanChip` | `Badge`, `Chip` |
| `KoanForm`, `KoanSectionHeader`, `KoanLabeledContentStyle` | `Form`, `FormSection`, `SectionHeader`, `FormRow` |
| `KoanMenu`, `koanMenuButton` | `Menu`, `MenuEntry`, `KoanContextMenu`, `MenuPanel` |
| `koanRow`, `koanNavRow`, `koanSidebar` | `ListRow`, `NavRow` |
| `KoanTable`, `TableRow`, `TrackTableRow`, `RowMetrics` | `TableRow`, `Column`, `RowMetrics` |
| `PageHeader`, the stage's edges | `Page`, `PageHeader` |
| `.toolbar`, `ToolbarItem`, the toolbar kind | `Toolbar`, `ToolbarButton` |
| `KoanUnavailable` | `EmptyState` |
| `EnsoPlaceholder`, `AlbumArtwork`'s ground | `Placeholder` |
| `ProgressView` in the theme | `Spinner` |
| `PlayingLevels`, the playing bars | `PlayingBars`, `BarLevels` |
| `koanSheet`, `KoanSheetAction` | `sheet` parts, `Asking` |
| `ActivityIndicator` | `ProgressRow`, `ProgressBar` |
| `SidebarView`'s status foot | `StatusBlock` |
| `koanPopover` | `opens_panel` with a `MenuPanel` |
| `KoanTabItem` (Settings tabs) | `settings/sheet.rs`'s tabs; a `Tabs` component (gap) |

## Where the spec and the Swift app disagree

The spec wins, except for these, each a deliberate choice for the desktop.

- **Page margins.** The spec gives 32 on the Mac; the Swift pages use 16 for lists and 20 for grids (`RowMetrics.pageEdge`, `collectionMargin`). `Page` takes one margin on every side, above the header included (`RowMetrics::page_margin`): 16, as the Swift lists use, and the tile grids take the same (`RowMetrics::page_margin_on`).
- **Toggle and form rows: 24 points, a deliberate deviation for the desktop.** The spec gives a 44-point hit area; the Mac draws its toggles 24 tall (`KoanToggleStyle.hit`), and 44-point rows made Settings looser than the Mac. Rows are 24 at desktop density, the whole row's width taking the click. 44 stays the rule for touch platforms, should koan-kit ever reach one.
- **Form label column.** Swift's is 200; koan-gui had 210. 200.

## Enforcement

Two parts, the compiler first.

**The crate boundary.** Pages are written in `koan_kit::app`, which leaves out `px`, `rgb`, `hsla` and fonts. koan-gui still depends on GPUI itself, as `gpui`, since GPUI's derive macros name `gpui::` paths, so the boundary is a convention the check below holds rather than a compile error. Sizes reach pages as values the system computed (`RowMetrics`, `Look::space`); where a component takes a figure in points (`TableRow::figure`, `Look::spaced`), it is a column's or a gap's width the component scales, and the check does not count it.

### Updates (Mac: Sparkle's updater and its preferences)

`update::init(Updater { product, build, entered, helper, cache, state, window, notice }, cx)` keeps a desktop app up to date from its GitHub releases. `product` is who the app is and what its releases carry (`Product { name, repo, version, dmg, appimage, cask }`; a DMG named per version is given as `name-{version}.dmg`). The DMG's app and the AppImage replace themselves, checked against the digest GitHub published and, on macOS, the running app's Developer ID; other installs are told a version is out and how to take it. The app keeps the person's choices (`Prefs`: automatic, and the channel) with its own settings and hands them to `update::follow` whenever they change, `update::section(prefs, on_auto, on_channel, look, cx)` is the Updates section for wherever its settings are shown, and `MenuBar::updates()` adds Check for Updates…. Why in the kit: every desktop app built on it needs the same updater, and one written per app drifts.

**Channels.** The numbered releases, and main, a rolling `main-build` prerelease of each change once its checks pass, which follows the releases too. A build from main carries a prerelease version (`0.78.1-main.412`), ordered between the releases by `update::is_newer`. It is one app on either channel, with one name, icon and bundle id, so settings and permissions carry over and the box in Settings is the only difference. Leaving main is looked at straight away, automatic updates or not, and a build ahead of the latest release then offers "Go back to" it. Going back is never automatic: it is an older version, and what changed since may be lost.

**Putting it in place.** A new version is staged and swapped in once the app has quit, by the app's own executable started again in a mode of its own. So `update::enter(data)` is called first in `main`, before logging, an instance lock or anything else the app starts, and `Updater` takes what it returns, so that the call cannot be left out. The swap exchanges the two bundles' names in one step (`renamex_np` with `RENAME_SWAP`) where the volume can, since macOS takes a missing app as uninstalled and removes the system extension it brought; elsewhere it is two renames. An app opened while this runs waits in `enter` and then becomes the version that is there, since the one being left would migrate the data just put back.

**Data.** `enter` takes `Some(Data { keep, can_put_back, reads, put_back })` from an app whose data a build from main may change past what a release reads, and `None` from one with nothing to protect. `keep` runs as the app quits to move from a release to a build from main, after the quit handlers registered before `init`, so call `init` after the app's own; if it fails nothing is installed, and the next launch says why. `can_put_back` is asked before the person is, so that a refusal comes before a download. `reads` is asked of the release gone back to, by running its staged executable, when that release is later than the one the copy was kept from (an older one may not know the question): where it reads the data as it stands, nothing is put back. `put_back` runs in a process of its own once the app has gone and before the older version is in place; if it fails the build from main stays. The app decides whether anything has to be put back at all.

**A sandboxed app** can neither write over its bundle nor check one, so it is only told of new versions unless it carries the helper: an XPC service in its bundle, outside the sandbox, which fetches, checks, stages and swaps. `Updater::helper` names it. The helper trusts the app with the choice of channel, whether the older release was asked for, and whether to open the app again or put its data back (asking the new version first or not), and nothing else: the repository, signing identifier and team are fixed in its binary, the bundle it replaces is the one it is in, and the process it waits for is the one the system names. It installs only a newer version than the app's or, when asked, the latest release, with the digest GitHub published and signed by that team as that identifier. What a consumer adds:

- A binary depending on `koan-update` alone, which links no GPUI: `fn main() { koan_update::helper::run(Helper { product, app_id, team }) }`, `product` being the same constant the app gives its updater. Its version must be the app's.
- The bundle `Contents/XPCServices/<helper id>.xpc/`, with the binary at `Contents/MacOS/<name>` and an `Info.plist` of `CFBundleIdentifier` (the helper's id, which `Updater::helper` names), `CFBundleExecutable`, `CFBundlePackageType` `XPC!`, the two version keys, and `XPCService` with `ServiceType` `Application`.
- Signing before the app, with the same Developer ID, the hardened runtime and a timestamp, and without `com.apple.security.app-sandbox`. Not with `codesign --deep` on the app, which would give it the app's entitlements.
- For the app, `com.apple.security.network.client`, since it asks GitHub for itself what there is before the helper does.

**`mise run gui:theme-leaks`**, in CI's GUI job: sizes and colours written as numbers (`px(`, `rgb(`, `hsla(` and the like), methods of the `Styled` trait that fix a size (`.p_4()`, `.text_xs()`, `.w_64()`, `.line_height(`), hand-built containers in koan-gui (`TypeRole::Title` outside a `PageHeader`, `ButtonKind::Toolbar`), `gpui::` named directly, each name taken from `koan_kit::raw`, and what a page styles itself: a length on the scale written as points (`look.spaced(18.0)`), a gap, padding or margin, a size or a place, a colour or a type role set on a `div`. What is left of those is drawing of kōan's own (the EQ graph's frame, the shell's safe areas, a measured height) and is listed in the baseline.

Pages are written in `koan_kit::app`: the app model (entities, contexts, views, events, actions, focus, globals, tasks), `div` with the traits that give it children, layout and listeners, and the platform services the app uses (the clipboard, dropped files, the file picker). Sizes, colours, fonts, images, canvases, lists, overlays and animation are not in it.

What koan-kit does not cover yet is reached through `koan_kit::raw`, by name and never by glob, each import or path under a comment saying why koan-kit cannot cover it; the check refuses a raw use without one. `crates/koan-gui/theme-leaks.toml` holds each file's count of leaks, raw names among them. The check fails when a count grows or a new file appears; an area that has moved drops its entry, and once none is left `koan_kit::raw` is deleted. The baseline only ever shrinks.
