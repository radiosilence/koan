# The kōan theme

The look koan.rocks and the web UI have, set down so a native app can be drawn in it: the tokens, and the few components every screen is made of. The Mac, iPhone and Apple TV apps are drawn in it by default (`appearance.theme = "koan"`; Settings → Appearance → Theme offers the platform's look instead), and so is the Android app. On the web it is built as a kit (`koan-kit-web/`, every component shown at [kit.koan.rocks](https://kit.koan.rocks)): the tokens, element defaults and classes for every control, and the `koan-kit-web` crate's askama components that write the markup around them, wired for Datastar, which the web UI and the share page are drawn with, as are radiosilence's other server-rendered pages. Its `kit-check` fails CI on markup outside the kit. koan.rocks, whose markup is its own, imports the tokens alone.

Two variants differ only in icons. **Plain** has labels alone. **With icons**, the default, has the app's icons beside them, drawn as described under [Icons](#icons). "Show icons" in Settings → Appearance (`appearance.theme_icons`) chooses between them.

## Rules

New screens follow these by default; a screen that breaks one says why in its PR.

- **One prominent action per screen.** Controls carry one of three weights: *prominent* (the accent, `body` type), *standard* (the label in `ink`, no outline, `control` type) and *compact* (`meta` type, tight padding). The prominent one is what the screen is for: Play on a record, play/pause in Now Playing, Sign In, the confirm on a sheet that makes or changes something. Everything else is standard, and repeated or secondary controls (favourite, ⋯, share, cancel, every control in a table) are compact. Destructive actions are compact and in `bad`. Buttons side by side are one size, so in the web kit a sheet's cancel and its verb are both full size. A browsing screen (search, the library root, the queue, the device tray) has no prominent action. *Why:* when every button shouts, none of them tells the eye where to go, and a row of outlined buttons reads as a form to fill in rather than a choice to make.
- **Shared edges.** A header's text starts on the same vertical edge as the content below it: the cover is the width of the album grid's first column, and the text column starts on its second. Headers are top-aligned, so the cover's top meets the title's first line, and the primary action aligns to that line too. On a phone, where the text beside a cover would wrap at every word, the cover stacks above the text on the same leading edge, as the iPhone's and Android's record, artist and playlist headers do. Album, artist and playlist pages share one header layout, and the library's own pages (albums, artists, tracks, the shelves, history) take the same one without a cover: the title, its count under it, and the page's actions trailing. *Why:* aligned edges let the eye run down the page without re-finding where things begin; a centred cover beside a top-aligned title leaves a ragged gap that reads as a mistake.
- **One spacing scale.** Every gap comes from `KoanTheme.Space` (2, 4, 8, 12, 16, 22, 32), and every rule is `KoanTheme.hairline`. Lists have no rules between rows; regions are separated by space, with at most a faint hairline. *Why:* arbitrary values drift screen by screen until nothing lines up, and a reviewer cannot tell a deliberate gap from an accident.
- **No Liquid Glass with the theme on, on any platform.** macOS, iOS, iPadOS and tvOS alike: no glass effects, materials, blurs, glass toolbar panes, glass search fields or system popovers. Every one goes through a role that draws the theme's ground or a square hairline panel in the theme and the platform's look, untouched, with it off. On the Mac a popover is the theme's panel (`.koanPopover(isPresented:arrowEdge:content:)`): square, `bg`, a hairline `rule`, no arrow, opening on whichever side of its control has more of the window; the transport's quick menus (sleep, EQ presets) and the toolbar's sort menus are `KoanMenu`, which opens that panel with its buttons as rows. Context menus and menu-bar menus are `NSMenu`, whose chrome no app can draw, and keep it. In the GPUI apps the one blur is koan-kit's `Frost` under a page's header and the transport while content passes beneath, opaque with Reduce Transparency (see [Spacing and shape](#spacing-and-shape)). *Why:* glass samples and tints whatever is behind it, so it puts the platform's look back into a design that is flat by rule, and it creeps in through defaults: every bar item, sheet and popover on the 26 releases is glass unless something says otherwise.
- **Controls are flat and square.** A dropdown is the theme's bordered button (`KoanPicker`, `KoanListPicker`, or `.koanControl()` and `.koanMenuButton(_:)` on a `Menu`); a choice laid out in a form is ticked rows (`KoanChoices`), not AppKit's round radio buttons; segmented controls, toggles, icon toggles, fields, sliders and steppers are `KoanSegmentedPicker`, `.koanToggle()`, `KoanIconToggle`, `.koanField()`, `KoanSlider` and `KoanStepper`. The list a menu opens is the system's `NSMenu` or `UIMenu`, which no app can draw, except where `KoanMenu` draws the theme's panel on the Mac. Alerts and their fields, confirmation dialogs, context menus and the menu bar stay the system's for the same reason.
- **No system chrome in the kōan look.** No glass, materials, rounded inset cards or system fonts. Lists and forms sit on the theme's ground with their rows' own backgrounds given up (`washedRow()` on the list's content, which the shared containers apply). A page pushed onto a stack takes `.koanPushedPage()`: a stack paints an opaque ground behind every page it pushes, black in dark mode, so each page hands over the wash as its own, or the sheet's `bg` in a sheet's stack (`.koanSheetStack()`). Sheets and trays take `.koanSheet()`: the ground, one header style, rows on `RowMetrics`. Navigation titles and subtitles are in Geist Mono, through the bar's appearance. Section headers are lowercase. The platform's look keeps all of the system's chrome. *Why:* one stray card, glass circle or proportional label is enough to make the theme look applied rather than designed, and every one found so far came from a platform default nobody asked for.
- **A tab's own page has no title on iOS.** The queue, library, search and settings roots leave their name to the tab bar, or the iPad's sidebar, where it is already lit; the theme's back chevron names nothing, so nothing pushed above them needs it either. A title that says more than the tab stays: a search's query, the playlist or record the queue follows. *Why:* the same word twice, a centimetre apart, is the screen telling you something it has already told you.
- **No gradient fades or scrims; the wash is the only gradient.** Bars, toolbars, panels and lists are flat. Where a bar sits on the wash (the Mac's toolbar and transport), the page stops at its edge instead of passing under it behind a fade, and legibility over the wash comes from its luminance clamp and the text tokens. A flat dim over artwork is not a fade and is allowed. The picture at the head of an artist's page is the exception ([Spacing and shape](#spacing-and-shape) has its shade), since the bar and the page's header are read on it. *Why:* a fade reads as a second, weaker wash competing with the real one, and it hides the edge it was meant to soften.
- **Dense views for technical data.** Tables of numbers (EQ filters, formats, transfer stats) use `meta` and `fine` type, compact rows (a header in `fine`, `muted`, over a hairline, rows 4 apart and columns 16), short labels with the full name in the menu or on hover, and right-aligned figures. *Why:* the people who open those views are reading values across rows, and the generous row height that suits a track list spreads a ten-band EQ over three screens.

## Tokens

### Colour

| Token | Dark | Light | Use |
|-------|------|-------|-----|
| `bg` | `#1e1e1e` | `#ffffff` | Window and page background |
| `surface` | `#2a2a2a` | `#f2f2f2` | A raised field, a sheet. Used sparingly; most separation is by rule |
| `rule` | white at 11% (`#383838` over `bg`) | black at 12% (`#e0e0e0` over `bg`) | Hairlines between rows and around regions; translucent, so a rule over the wash takes its colour |
| `hover` | `#4d4d4d` | `#c4c4c4` | Pointer hover and pressed fill |
| `ink` | `#cccccc` | `#333333` | Body text and icons |
| `strong` | `#ffffff` | `#111111` | Titles and the playing track's name |
| `muted` | `#919191` | `#666666` | Secondary text, unselected navigation, control outlines. Was `#8c8c8c`, which is 4.3:1 on `surface` |
| `accent` | `#7dd3a7` | `#1f7a50` | Selection, the primary action, progress, the playing row, toggles on, focus. Mint is its value with nothing playing; see [Accent](#accent) |
| `bad` | `#ef6b73` | `#c43f3f` | Errors and destructive actions |
| `ok` | `#7dd3a7` | `#1f7a50` | A status that is fine: connected, done, moving. Mint whatever the accent, so a status reads the same in every app |
| `warn` | `#e6b450` | `#8a6100` | A status that needs attention but has not failed |
| `field` | white at 3.5% | black at 5% | A field's ground, translucent rather than a solid fill; white at 5.5% and black at 8% under the pointer, so that a `muted` placeholder keeps 4.5:1 |
| `selection` | white at 18% (`#464646` over `bg`) | black at 64% (`#5c5c5c` over `bg`) | A picked list row's fill, translucent over the wash |
| `on_selection` | `#ffffff` | `#ffffff` | Everything on a picked row: text, numbers, marks and errors |

`accent` is `--color-brand` in the web kit's `tokens.css`.

With more contrast asked for (Increase Contrast, a desktop's high-contrast setting, `prefers-contrast: more` on the web) the palette moves: `ink` `#f0f0f0` / `#111111`, `strong` `#ffffff` / `#000000`, `muted` `#c8c8c8` / `#3d3d3d`, `bad` `#ff9ea4` / `#9e1f1f`, `hover` `#5a5a5a` / `#b8b8b8`, `rule` white at 48% / black at 54%, and rules are 2 points. Every text token then reaches 7:1 on `bg` and `surface`, and `rule` 3:1.

Contrast, against `bg` unless stated (WCAG 2.2):

| Pair | Dark | Light | Rule that follows |
|------|------|-------|-------------------|
| `ink` | 10.4 | 12.6 | Body text at any size |
| `muted` | 5.3 | 5.7 | Secondary text at any size, on `bg` or `surface` (4.6 dark, 5.1 light) |
| `accent` (mint) | 9.3 | 5.3 | Text at any size. A record's accent is held to 4.5:1 or kept off text |
| `bad` | 5.6 | 5.1 | Text at any size |
| `rule` | 1.4 | 1.3 | Decoration only. Under the 3:1 a control's boundary needs, so a rule never alone marks where a control is: outlines of controls use `muted` |

### Type

One face, Geist Mono (variable, weights 100–900), bundled with the app. Sizes are points on Apple platforms and sp on Android, and each scales with the platform's text size setting from the role named.

| Role | Size | Weight | Line height | Scales with |
|------|------|--------|-------------|-------------|
| `display` | 34 | 100 | 1.1 | Large Title |
| `title` | 26 | 200 | 1.2 | Title 1 |
| `title-sm` | 22 | 200 | 1.2 | Title 2 |
| `body` | 15 | 400 | 1.45 | Body |
| `control` | 14 | 400 | 1.3 | Callout |
| `meta` | 13 | 400 | 1.35 | Subheadline |
| `fine` | 12 | 400 | 1.35 | Footnote |

`title` is a page's title and `title-sm` a sheet's; `display` is kept for the one largest thing on a screen, such as a site's front page.

On the Mac the scale is drawn at 0.86 of these sizes, so `body` is 12.9 points. Measured against the system face, that is where Geist Mono's cap height and x-height meet those of the system's 13-point body; its lines still run about a quarter wider, which no size fixes without making the type too small to read. **Text size** (Settings → Appearance, and View → Bigger, Smaller, Actual Size) multiplies it again, from 80 % to 130 % in steps of 5. Spacing and the theme's row padding follow at half the rate (0.93 at 100 %), so the theme keeps more air than the system's look; row heights follow the text size alone. The platform's look, and iOS and tvOS, are not scaled.

- **Case.** Navigation, headings, buttons and labels the app writes are lowercase, as on the site. Text from the library (titles, artists, albums, genres) and from people (playlist names) keeps its own case. Accessibility labels keep proper case.
- **Numbers.** Geist Mono's figures are tabular, so durations and counts align without a separate style.
- **Truncation.** Monospace runs about 15–20 % wider than the system face at the same size: one line, truncated at the tail, for titles in rows and tiles, and two lines for titles on their own page.

### Spacing and shape

- **Spacing** in steps of the scale: 2, 4, 8, 12, 16, 22, 32, scaled on the Mac as [Type](#type) says. Page margins are 16, on every side. Rows have 11–14 vertical padding.
- **Rules** are 1 px (one device pixel on a 2× display is too faint at `rule`'s contrast; use 1 point). A selected navigation row is marked by a 2-point `accent` rule on its leading edge.
- **Corners** are square: controls, covers, sheets and the transport. The window's own corners are the system's.
- **No materials.** No glass, vibrancy or shadows. A region is told apart by a rule, or rarely by `surface`. The [wash](#wash) is the one thing under the ground that is not flat. The one blur is the frost, koan-kit's `BlurHeader` and `Frost` in the GPUI apps and the web kit's top and foot bars: the ground of a page's header, which has no rule, of the transport and of a [sheet's](#sheet) head, clear while nothing is under them and blurring what passes beneath while a page scrolls under them; with Reduce Transparency it is the opaque ground instead. A phone's foot, the mini player over the tabs, is never frosted, in the app or on the web: it is the opaque ground, with a rule between the two. The frost blurs by 14 points, which a top bar and a sheet's head reach a point at a time over the first 14 scrolled; a foot bar and a sheet's head also lay the ground over the blur at 45 %, a top bar the blur alone. Over the picture at the head of an artist's page a top bar has a shade of the ground in place of the frost, 55 % at the top and none by just past the foot, and the buttons at each end are drawn light or dark to suit the picture behind them. Where the ends differ there is no shade. As the page scrolls the bar gains its own ground, from where half of what showed of the picture below the bar has gone under it to where its foot does: the shade gives way to the blur under 70 % of the page's ground, and the buttons are drawn as the window is once that ground is past middle grey. It keeps that ground for the rest of the page, so nothing changes as the picture leaves. The page's header stands at the foot of the same picture, light or dark to suit it, over the same shade: none 32 points above the header, 55 % from its middle down. The web's top bar lays the ground over it at 75 %, since it has no wash to tone what passes under it, and every other frost on the web, sheet heads included, at 45 %. On the web it is `backdrop-filter`, shown as the page scrolls under the bar by a scroll-driven animation, always shown where a browser has no scroll timelines, and the opaque ground under `prefers-reduced-transparency`.
- **Motion.** Fast and direct: a quick-out curve, a snappy start and a decisive stop, with no tail, delay, stagger or overshoot, and no springs, scale pops or glass morphs. A state (pressed, hover, selection, a toggle) shows at once as it comes on and lingers for 130 ms as it goes off (`Motion::LEAVE` in koan-kit), barely seen, so the pointer leaving a control is not a hard cut; the Swift apps still take 80 ms both ways (`Motion.fast`); a marker moving between places, a tab's underline, goes straight to its target in 120 ms (`Motion.normal`); the accent arriving with a record turns with the wash's dissolve, over 2 s on its in-out curve and in OKLab (`Motion::DISSOLVE` in koan-kit; the Swift apps still ease it over 250 ms, `Motion.settle`), and never draws the eye. A picture as wide as its page comes up over 600 ms on that curve where it lands as the page is first drawn or after (`Motion::EMERGE`), since at that size a quick-out reads as a cut; one loaded before the page was opened is drawn with it. A tab switch swaps the page at once. With Reduce Motion all of it is instant. Components take these tokens through `.koanAnimation`, never their own `.animation`. System transitions (navigation pushes, sheets) stay as the platform draws them. The web kit takes the same figures (`--duration-leave`, `--ease-out`, `--ease-in-out`): a button, a tab or a check shows its state at once and lets it go over 130 ms.

### Accent

The accent follows the record playing, and is tone-mapped the same way in both themes: the platform's look tints its controls with the same colour. Its hue is the sleeve's, from the analysis the wash already runs (`Color.dominant`: a mean of hue weighted by how colourful each sample is). Its lightness and chroma are moved into a band per appearance, in OKLCH, so a dark or muddy sleeve gives a clean, bright version of its hue and light mode never goes pastel:

| Token | Dark | Light |
|-------|------|-------|
| `accent-lightness` | 0.70–0.85 | 0.45–0.60 |
| `accent-chroma` | 0.10–0.19 | 0.10–0.19 |
| `accent-no-hue` | 0.04 | 0.04 |

- Within the band, the accent takes the most vivid lightness that reaches 4.5:1 on `bg` and `surface`: the darkest of the band in dark mode, the lightest in light.
- Where no lightness in the band does, the accent is used for fills, indicators and rings only, at 3:1, and text that would have been the accent is `ink`.
- A sleeve whose chroma is under `accent-no-hue`, and no record at all, give mint.
- The hue is never moved. A red record gives a red accent, even one close to `bad`; errors are told apart by where they appear and what they say, not by hue alone.
- A change of record eases to the new accent over 250 ms (`Motion.settle`) when the colour was not already known, and lands with the record when it was, in the SwiftUI and Compose apps. The GPUI app turns the accent to the new colour as the wash dissolves to the record, over the same length and curve.
- "Colours from the record" (`appearance.record_colours`) off pins the accent to mint and removes the wash, in both themes.

### Wash

The playing record's sleeve, blurred to colour fields and drifting, behind the ground. It is the one element that is not flat, and it carries data. Surfaces stay flat tokens drawn over it; it shows where the design leaves the ground bare: the Mac's content column, and Now Playing and page backgrounds on iOS, tvOS and Android. Nothing glass sits on it.

On the Mac, "wash the whole window" (`appearance.wash_window`) runs it under the toolbar and the sidebar as well, edge to edge from the toolbar down to the transport. Those have no ground and no material then: the sidebar's system glass draws nothing, and the sidebar meets the page at a hairline and the toolbar, frosted, at none, where the page stops rather than passing beneath. The transport keeps its `bg` and spans the whole window beneath every column, as the phone's mini player does, and the sidebar, page and lyrics all stop at its rule. Off, toolbar and sidebar keep `bg` and the transport spans the page only. Either way the sidebar's ground is the page's: never a lighter panel.

Each sample of the baked sleeve is held to a luminance limit before it is drawn: in dark mode no brighter than the level at which `muted` text keeps 4.6:1, and in light mode no darker than keeps the wash, drawn over `bg`, at least as light as `surface` — so whatever reads on `surface`, the accent and `bad` included, reads over the wash. The wash so carries the record's hue and never its brightness, and every text token passes over any sleeve. How far each sample moves toward the limit is the person's "theme tint" (`appearance.wash_tint`, Settings → Appearance), all the way by default; below that the sleeve's own brightness comes through and the contrast guarantee is theirs to trade. `wash` is its strength, the share of the toned sleeve over `bg`: 0.6 on the Mac and iPhone, 0.5 on a television. The graphics level in Settings → Appearance governs it as in the platform's look: lower levels stop the drift, then remove the wash.

Those are the level a record is drawn at, behind pages of text. An app whose pages are pictures may take the bright level instead (koan-kit's `wash::Level::Bright`, koan-kit-web's `kit::wash::Level::Bright`): the whole of the picture's colour, held to a luminance of 0.06 in dark mode and 0.75 in light, with `muted` and `bad` moved away from the ground to keep 4.5:1 over it. With more contrast asked for it is drawn as a record's. dither uses it.

A picture that takes another's place dissolves over it, and the ones beneath carry on until it covers them, so a change part-way through another starts from the colours on screen and shows no seam. Two changes start at least 250 ms apart, the newest asked for winning, so scrolling fast through a listing shows a few of its pictures rather than all of them.

On the web the wash is the compositor's alone. The server reduces the cover to 16 by 16 colours and draws them, already held to the limit, as a picture 64 pixels a side for each scheme; the browser magnifies it, and the drift is CSS keyframes in fifteen steps a second, so the page is never laid out or painted for it. Without more motion it stands still, and without transparency there is none.

## Components

Each is described by its parts and states, so it can be built on any platform.

### Button

Three weights, assigned by the [rules](#rules); labels are lowercase and stay on one line.

- **Prominent:** filled with `accent`, the label in `bg`, no outline, `body` type, 20 of padding either side and the height of a bordered button, so the two line up in a row. The fill is dimmed 10 % under the pointer and further while pressed. Where the accent does not reach 4.5:1 as text the fill is `ink`, so the label always reads. At most one per screen. This is koan-kit and the web; the SwiftUI and Android apps draw it as an `accent` outline with the label in `accent`, padding 12 × 20.
- **Standard:** the label (and glyph) in `ink`, no outline, `control` type, padding 8 × 4. `strong` under the pointer.
- **Compact:** as standard in `meta` type, padding 4 × 8.
- **Bordered:** compact, in a 1-point `muted` outline, padding 6 × 12. A secondary action standing in a form row, such as copy, scan or sign out, where bare text would not read as something to press. Under the pointer, `hover` at 30 % behind it; pressed, `hover`.
- **Link:** the label in `muted`, underlined, no outline; `ink` under the pointer and when pressed. Anything that goes somewhere (a web page, another page) and a lesser action inline with text.
- **Destructive:** compact or bordered, in `bad`. The web kit also has a filled one, `bad` with the label in `bg`, for a confirmation whose verb destroys.
- **Text button:** the label in `muted`, `meta` type, no outline, used in bars ("clear", "sleep"). Hover: `ink`.
- **Icon button** (transport): the glyph in `ink`, 40 × 40 to hit under a pointer and 44 × 44 under touch, with no outline and no fill under the pointer, except play/pause, which has a square 1-point `ink` outline.
- **Over a picture:** a glyph alone on a 48-point target, on a veil of `bg` at 60 % (80 % under the pointer, 90 % pressed), for a control laid over artwork or a video.
- **Toolbar button** (Mac): the glyph in `ink` centred in a 36 × 36 pt cell, the size of the platform’s toolbar button. `strong` under the pointer, `accent` pressed, with no fill. Back, forward, the sidebar and lyrics toggles, filter, sort and select.
- **Disabled:** label and outline at 40 % opacity. A filled button fades its fill alone, so the label still reads on it.
- **Busy:** the label stays and the ensō ([Loader](#loader)) turns after it, in the label's colour, until the request ends.
- **A pressed link (web):** faded a little while the finger is on it. In the main navigation, and in the lists on a phone's Library page, once its page has taken a quarter of a second, what it holds is faded further and the ensō turns over it. No other link shows a wait. *Why:* a finger has no hover, so the press has to show. Those lead to whole libraries, which can be slow. A wait drawn for a page that comes at once is a second redraw, and makes it look slower.
- **Focus** (keyboard, and tvOS): a 2-point `accent` ring 2 points outside the control, on buttons and fields alike. On a television, no lift, shadow or glass.

Whatever a button draws takes the click: its outline, its padding and the cell around its glyph, not only the glyph's own strokes. A label drawn by hand in a plain button sets a content shape over all of it.

A text action that is not standard or prominent and not in a bar is bordered or underlined: bordered is a button, underlined is a link. *Why:* bare text in a form row reads as a value rather than something to press, and an underline is the long-standing sign that text goes somewhere.

### Toggle

A square box, 14 × 14 within a 44-point hit area. Off: a 1-point `muted` outline. On: filled `accent` with a `bg`-coloured check. The label leads, in `body`, and the box sits at the row's trailing edge, where a switch would.

### Icon toggle

One glyph that switches a single thing on and off where a toolbar has no room for a segmented control, such as the queue's and a playlist's grouping. On: `ink`, underlined with a 1-point `accent` line. Off: `muted`. The glyph itself never changes, so it reads one way: a glyph that swapped with the state would have to name either the state in force or the one a tap gives. It is a toggle to VoiceOver and a switch to TalkBack.

### Segmented control

A row of text options, `control` type, 18 apart. Unselected: `muted`. Selected: `ink`, underlined with a 1-point `accent` line 5 points below the baseline. No track, no background and no rule under the row. The web kit's tabs, a row of addresses, are drawn the same way. Where more of them than fit scroll sideways, the current one is always in sight as a page is shown, with room beside it for the next. *Why:* it says which page this is, and that the row goes on.

### Form row

The label leads in `body`, `ink`, lowercase, whether the row is a toggle, a picker, a stepper or a field; a value it shows trails in `control`, `muted`. A label that is data rather than the app's words (an AutoEQ maker, a server extension) keeps its case. A pop-up picker's value is a menu, drawn as the bordered button: the chosen option in `control`, `ink`, with the up-and-down chevron glyph.

### Field

A field's ground is `field`, translucent, so it darkens the ground in light mode and lightens it in dark rather than covering it with a solid fill; a step stronger under the pointer. No outline: focus is the 2-point `accent` ring, and an error a 1-point `bad` outline with its note under the field in `fine`, `bad` (`warn` for a warning). Text in `control` (16 px on the web, where iOS zooms into anything smaller), padding 8 × 12; the label stacked above it in `body` with 8 between, or leading in a form row; a note under it in `fine`, `muted`. A field edited in place has no ground: a hairline under its text while under the pointer, an `accent` one while focused. A filter field has no ground either: the search glyph and the prompt in `muted`, the kit's clear mark once it holds text, and Escape empties it. *Why:* a solid fill read as a slab laid on the page; a translucent one sits in it, over the wash as over `bg`. Its edge is under the 3:1 a control's boundary asks until it is focused, which the user chose for a quieter form.

### Status and notice

A status is a 6-point square mark in its tone and a word after it, `meta`, lowercase: `ok`, `warn`, `bad`, `ink` for one settled but not verified, and the ensō in place of the mark while it is found out. A notice, a result or an error standing in a page, has a 2-point rule in its tone on its leading edge, its text in `control`, and an action after it if it has one. A flash, a notice that goes by itself, shows for 4 seconds. A toast, news of something the reader did not do, is a square `bg` panel in a hairline `rule` (`warn` or `bad` where it wants a person): its title in `control`, `strong`, over up to two lines in `meta`, `muted`. It shows for 10 seconds, which wait while it is pointed at, and toasts stack along the page's foot with the newest lowest.

### Meter

A 1-point `rule` track with a 3-point fill in its tone up to the amount, as the slider's. An unknown amount is a quarter of the track sweeping end to end every 1.6 seconds; under Reduce Motion, the 3-point bar in `rule` with no fill.

### Empty state

The glyph at 28 points in `muted`, the title in `body`, `strong`, the detail in `meta`, `muted`, 8 apart, centred and no wider than 480.

### Slider

A 1-point `rule` track with a 3-point `accent` fill up to the value, and a square 8 × 8 `ink` thumb shown only on hover, focus or drag, and always under touch. The hit area is 44 points tall. Times or values sit at either end in `fine`, `muted`.

### List row

The title in `body`, `ink`; secondary text in `meta`, `muted`; numbers right-aligned in `meta`, `muted`. No rule between rows in the native apps: rows are told apart by their rhythm and alignment, which a grey grid over the wash only obscures. Where a region would otherwise run into the next, a faint hairline of `ink` at 12 % opacity (`koanRowRule`) may mark it. Outlines stay on prominent buttons. Hover: `hover` at 30 % behind the row. The playing row's title and number are `accent`. A selected row has a `surface` fill.

### Navigation row (sidebar)

The label in `body`, `muted`, lowercase, after its glyph when icons are on (see [Icons](#icons)). Selected: `accent`, with the 2-point leading rule, and no fill. On the Mac the list keeps AppKit's selection, which is what VoiceOver announces and the arrow keys move, but does not draw its rounded highlight. Section headings in `fine`, `ink`, with 16 points above.

### Sidebar (Mac)

The page's ground, with no system glass: the wash with it under the whole window, `bg` otherwise. At the top, the theme's search field: no box of its own, on the page's ground, the glyph and placeholder in `muted`. Its suggestions open beneath it as a square `bg` panel in a hairline `rule`, over the rows: up to five tracks, four records and four artists under `fine`, `muted` headings, each a square sleeve with its title in `meta` and the rest in `fine`, `muted`, the row under the pointer or the arrow keys on `surface`. Return takes that row, or with none lit opens every result; Escape empties the field; `/` focuses it. Playlist sleeves are square. The library counts sit at the foot on the same ground, below a hairline of `koanRowRule`, and the rows stop at both edges rather than passing beneath.

### Filter panel (Mac)

The toolbar's filter field, on the browsers and history, is the sidebar's search field: no box, the glyph and a lowercase prompt in `muted`. The album, artist and track browsers' filters open in the theme's square panel at a fixed 300 points wide and their own height, never the window's. Three groups between hairlines of `koanRowRule`: the toggles as the theme's square boxes, then codec and genre as the theme's bordered menu buttons and the years as two `surface` fields, each row's label leading in `body`, lowercase, and its control trailing; then reset, a bordered button, trailing.

### Tab bar (phone)

Flat and full-width, with a 1-point `rule` along its top and `bg` beneath, 49 points tall, iOS's own. Labels in `fine`, lowercase, with no glyphs. Unselected: `muted`. Selected: `accent`, with a 28-point `accent` rule under it that glides from the tab chosen before. The mini player sits directly above it as a row with its own top rule, whose first part is the playhead in a 2-point `accent` line.

### Tabs (television)

A row across the top of the screen on no ground, centred: each tab its label in `body`, lowercase, with no glyph; unselected `muted`, selected `accent` and underlined, focus the 2-point `accent` ring. They behave as the platform's do: shown at a tab's root and faded out on a page pushed over it, whose layout keeps their room so nothing moves, moving onto a tab chooses it, coming up from a page lands on the tab showing, Menu at a tab's root goes up to them and Menu on them leaves the app. The platform's tab bar is a glass capsule with a white platter for focus, and no appearance reaches either, so the theme hides it; the platform's look keeps it.

### Settings tabs (Mac)

The Settings window's panes are chosen from the tab bar's items, drawn by the theme in a row along the top of the window, with no rule beneath: labels in `fine`, lowercase, each under its glyph when icons are on; unselected `muted`, selected `accent` and underlined. The window is on `bg`, its titlebar transparent, with no title and no separator, so only the window's buttons sit above the row. The system's toolbar tabs are glass buttons no role reaches, so the theme does not use them; the platform's look keeps them.

### Select bar (phone)

Select mode is switched by a checkbox glyph, an icon button, in a page's bar (in the queue's header, which has no bar): an empty square while off, ticked while on, and a second tap ends the mode. A glyph rather than the word, which a crowded bar cuts short. VoiceOver reads it as "Select", with its value on or off. Rows take the List's ticks and tiles a ring; a bar along the foot of the page, over the mini player, says how many are picked with "done" beside it, and below, the verbs laid out as the tab bar's items are, each with its glyph above: play, play next, add to queue, add to playlist, favourite, and remove where the page holds the things picked (the queue, a playlist, history). Each verb ends the mode. VoiceOver reads each tick as selected or not, and each verb by its full name.

### Transport (Mac)

A full-width bar on `bg`, 64 points tall, with a 1-point `rule` along its top and no shadow, material or scrim. With the wash under the whole window it runs under the sidebar and lyrics too, and every column above ends at its rule. Left: the cover, square, 40 points, then the title in `meta`, `strong` and the artist and album in `fine`, `muted`. Centre: shuffle, previous, play/pause, next and repeat as icon buttons, over the slider with times at either end, the two rows centred so the space above the play button's outline equals the space below the slider's row. Right: the format badge (`fine`, a 1-point `rule` outline, `ink`), then sleep, output and lyrics, as text buttons in the plain variant or icon buttons with icons.

### Loader

The ensō drawing itself: its head runs round and its tail follows it off, a turn every 1.6 seconds, each half smooth at both ends, in the colour of what it stands for (the text beside it, a status's tone). It is the one mark for anything on its way, whatever the size: beside a label while its request runs, as a status's mark while the state is found out, before a placeholder, over a buffering video. Under reduced motion the whole mark stands still. *Why:* one shape for every wait reads as kōan's, where a breathing square, a pulsing fill and a rotating bar each said "loading" in a different voice.

### Sheet

A square panel on `bg` over the page, which a veil of `bg` at 60 % dims. Its title in `title-sm`; its buttons trailing beside it, or under it where they would leave the title no room. Padding 16 at the sides, 16 over the title and 12 under it, 16 under the body. No taller than 80 % of the window. The head has no rule: it is a frosted bar the body scrolls beneath, as a page's header is, clear while nothing is under it, and the opaque ground with Reduce Transparency. Its frost is the blur with the ground laid over it at 45 %. A foot, where a sheet has one, is held over the body's end the same way. A head over something that does not scroll beneath it, such as the EQ's graph, needs no frost, and a rule marks where the body stops. A question or a confirmation says what will change, its detail and preview in `control`, and keeps its buttons in the head: cancel, then the verb prominent, or in `bad` when it destroys. The two are one size: in the web kit, the full one.

### Drawer

A panel on `bg` along the trailing edge, as tall as the window and 416 wide with a hairline `rule` on its leading side, or a phone's whole width. The page beside it is not dimmed and stays live. Its head is a sheet's. *Why:* what is waiting is looked at beside the page and acted on in it, so taking the page over, as a sheet does for a task, would be in the way.

### Menu

A square `bg` panel in a hairline `rule`, at least 180 wide, opening under the control that opened it on whichever side has more room, with no arrow. Rows in `control`, padded 4 × 12, `surface` under the pointer or the arrow keys; a group's heading in `fine`, `muted`; groups apart by a hairline with 4 above and below. A press outside, Escape or the control itself closes it.

### Selection bar

Full-width along the foot of what it picks from, with a rule along its top only: the count in `meta`, `ink`, then the verbs 16 apart, padded 12 × 16.

### Page

Margins of 16 on every side. The header: the title in `title`, its count under it in `meta`, `muted`, the page's actions trailing; on a record, artist or playlist page the cover leads at 132 points, 16 from the text. A section's heading in `body`, `strong`, 16 above it and 12 under; a group's heading in a form in `fine`, `ink`, 16 above. Tiles are at least 160 wide, 18 apart across and 22 down. A cover still loading or missing is the ensō on `surface`.

### Compact controls

Where a field sits in a row or a toolbar rather than a form, such as a filter above a list or a value beside the action that uses it, the field and the buttons beside it are drawn compact: `meta` type and 4 × 8 padding, so a field, a select and a button at that size are one height and line up. In a form a field keeps its full size, large enough to type in on a phone, and a bordered button beside it is stretched to its height. *Why:* a full-size field beside a compact button reads as two rows that missed each other.

## Icons

With icons (`appearance.theme_icons = true`), each transport control and action has its glyph. Glyphs never replace a label that the plain variant shows.

Navigation within a page follows "Show icons" like everything else: the Mac's and the iPad's sidebars, the Mac's Settings tabs, and the lists of Library sections and Settings panes on the phone each carry the place's glyph. The bars that stay on screen are words alone, with icons or without: the phone's tab bar and the television's tabs, whose `KoanTabItem`s pass no icon, and the television's Library and Settings lists, which set `koanIcons` off. The platform's look keeps its tab and sidebar symbols.

The theme draws its own set, in `apps/ios/Resources/Icons`: one SVG per glyph, naming in `data-sf` the SF Symbols it stands in for. The platform's look keeps those SF Symbols.

- **Grid.** 24 units square, with a 2-unit margin the strokes stay inside, caps included. The glyph's square is 1.2 times the point size of the type beside it, centred on that type's capitals, so a glyph sits where an SF Symbol of the same size would.
- **Stroke.** One line, monochrome, in the colour of the text beside it. Its width is set by size, not scaled with the drawing: 1.2 points beside 15-point type, 1.4 beside 20, never under a point (0.6 + 0.04 × the point size). Square caps and mitred joins. Curves where the thing is round (a heart, a cloud, a lens); square corners everywhere else, including frames that are circles in SF Symbols.
- **Fills.** None, except in glyphs whose state is the point: favourited (the heart), selecting (the ticked square) and a score's stars, full and half, whose outline is drawn over the fill. Their fill takes the stroke colour, and any stroke inside it is cut out; given a second colour, as the album grid's tick is, the fill takes that instead.
- **States are glyphs.** Where SF Symbols fill a shape for a state (`cloud.fill`, `moon.zzz.fill`), the set draws a second glyph with a mark inside.

`mise run icons` compiles the SVGs into `Support/KoanGlyphs.swift`; for every web page, into the web kit's `koan-kit-web/src/icon/glyphs.rs` (`koan_kit_web::icon`, which draws a glyph as inline SVG on the same stroke rule), with the few glyphs only the web draws, from `koan-kit-web/icons/`; and for the desktop app, into `crates/koan-kit/src/theme/icons/glyphs.rs`, with the `Icon` enum. `mise run icons --check` fails if any of them is stale.

On Android the same SVGs are compiled by `apps/android/scripts/icons.py` into vector drawables (`res/drawable/koan_*.xml`) and `KoanIcons`, which names each glyph as `Icon` does in Swift. `KoanIcon` redraws a drawable's paths with the stroke the text size calls for and cuts the strokes out of a fill; the drawables themselves carry the source's 1.5-unit stroke for the places Android draws them (notifications, the media session), where a fill glyph's strokes cannot be cut out. Android has no symbol set the glyphs stand in for, so the platform's look draws them too.

## On the platforms

- **macOS, iOS and tvOS:** `Support/KoanTheme.swift`. Views name roles and never a colour, font, corner or material:
  - text: `.koanText(role, tone)`, or `Font.role(_:system:)` and `KoanTheme.style(_:system:)` where a view takes a font or style; `.koanCase()` lowercases a title on screen, and `KoanTheme.label(_:)` the bare strings (navigation titles, AppKit labels) that cannot be;
  - motion: `KoanTheme.Motion` through `.koanAnimation(_:value:)`;
  - spacing: `KoanTheme.Space` and `KoanTheme.hairline`;
  - ground: `.koanSurface()`, `.koanRule()`, `.koanBar(radius:inset:)` for the transport, `.koanToolbar(glass:)`, `.koanSidebar()`, `.koanSheet()`;
  - controls: `.koanButton(kind)`, or `.koanButton(kind, system:)` where the platform's look had a style of its own, and `.koanButtons(kind)` for a group, in the theme only; `.koanToggle()`, `KoanIconToggle`, `KoanSegmentedPicker`, `KoanPicker` for pop-up pickers (a menu in the theme, since AppKit's pop-up button and UIKit's picker ignore the theme's type), `KoanSlider`, `KoanStepper`, `.koanControl()` for other menus, `.koanField()` (`.koanField(value, prompt:)` for a field the Apple TV shows, where the theme draws the box and text over the system's rounded platter), `.koanChip()`, `.koanBadge()`; toolbar items leave their glass panes through `KoanTheme.pane(_:)`;
  - lists and forms: `.koanList()` (every list in the wash takes it through `washedGround()`) and `washedRow()` on a list's content, since a row's background is set per row and a list does not pass one down, `.koanNavRow(selected:)`, `KoanForm` (a form; in the theme, square sections without cards: stacked on the Mac and tvOS, a grouped list on iOS; on tvOS each row is one of the theme's controls), `KoanSectionHeader`, `KoanDivider`; `.koanRow(selected:)` for a row drawn in SwiftUI, which the Mac's AppKit tables are not;
  - pages: `.koanPushedPage()` on every page a stack pushes, `.koanSheetStack()` on a stack presented as a sheet;
  - pieces: `KoanLabel(title, icon:)` for every label with an icon, `KoanTabItem` for the phone's tab bar and the television's tabs, `KoanUnavailable` for an empty page;
  - shape: `KoanTheme.radius(_:)` and `KoanTheme.shadow(_:)`, which give square corners and no shadow in the theme;
  - values: `KoanTheme.metric(_:system:)` for a measure, colour, symbol or shape a view takes as a plain value, `KoanTheme.style(_:system:)` for a tone, `KoanTheme.ground(_:)` for a page's ground, `Font.role`, `NSFont.role` and `UIFont.role` for a font, and `KoanTheme.hasTextSize` for the text size the theme alone has. `KoanTheme.isOn` itself is for the roles, for views whose layout or presentation differs between the looks, and for an AppKit flag that is the switch itself (a table's floating group rows);
  - focus on tvOS: `.koanFocus()`, which the television's own button and row styles (`TelevisionButton`, `TelevisionRow`) draw in the theme in place of the system's platter.

  Each draws the platform's look exactly as before when the theme is off, so the "system" theme is the same roles with different answers. The accent is the environment's tint (`roomTint` for layer-drawn views), with `koanAccent` beside it saying whether it reads as text; whether icons are drawn is `koanIcons`, set at each scene's root by `.koanTheme(_:)`. Icons are `Icon.*` names asked for through `KoanIcon` (sized by the font), or `Image(koan:)`, `Label(_:koan:)` and `Button(_:koan:)` where only an image will do (menus, toolbar items, segments); layer-drawn rows get theirs from `Symbol.image`. AppKit-drawn views read `NSColor.koan*` (`koanBad`, `koanSeparator` and `koanSelection` among them) and `NSFont.role`. The platform's glass becomes `surface` in the theme through `.glass(_:fallback:in:)`, a material through `.koanMaterial(_:in:)`, a popover through `.koanPopover(isPresented:arrowEdge:content:)` (the theme's square panel on the Mac), a menu of actions through `KoanMenu` and `KoanMenuChoices`, and a search field through `.koanSearchable`; the album grid's AppKit heart draws its own flat ground. The Mac's tables keep AppKit's selection fill. The setting is `appearance.theme`, `"koan"` (the default) or `"system"`, read at launch; the Theme picker in Settings → Appearance writes it, and "Show icons" appears there only with the kōan theme.
- **Web (the server's UI and share page):** drawn with the web kit, `koan-kit-web/`. Plain elements come out in the theme, the crate's components write the markup a control needs (its label and note, its busy state, a sheet's question), and its classes give the rest: `.primary`, `.standard`, `.quiet` and `.link` for the button weights beside the bordered default, `.over` for one laid over a picture or a video (on a veil of the ground, a glyph alone on a 48px target), `.bad` destructive, `.in-place` for a field edited in place (its text rather than a box, `.heading` in the page heading's type), `.field` for a labelled control, `.panel` for a region, `.notice` for a result or error, `.status` for a state in a tone (`neutral`, in the ink, for one settled but not verified), `.meter` for progress, `.strip` for a row of pictures scrolled sideways out to the page's edges, `.viewer` for one of them whole over the page, `.drawer` for a panel along the trailing edge, `.toasts` for where news stacks, `.sheet` for a dialog (kept above an on-screen keyboard, its body read from the server as it opens when it `loads`), `.list` for values someone else chose, each behind a square marker and wrapped anywhere, `.prose` for rendered Markdown, `.topbar` and `.footer` for the frame of an app's pages, clear of a phone's notch and home indicator, `.repeat` for a field of rows of one input, `.grows` on a copy field that takes the room it is given, `.qr` for a code to scan (drawn by `Qr`) and `.codes` for one-time codes to keep, `.tabs` and `.tab` for a row of addresses (drawn as the [segmented control](#segmented-control)), `.frost` for a bar a page scrolls beneath (and `.frost.foot` along the foot), `.section-title` for a section's heading, `hr` for a divider, `a.card` for a link holding a block, and `.cover` for a region faded and inert while a busy group runs. Markup reaches the kit's slots only from its components, a `wrap` block or a rendered template, never from a string. The components beyond the plain elements include `Menu` (a popover of actions), `FilterField`, `Stepper`, `Slider`, `Pill`, `Artwork` (a picture with the ensō behind it) and `Pairs::dense`. `crates/koan-server/styles/ui.css` holds only koan's own: the shell's layout and the track lists. The app's own words are lowercased by CSS, so markup and screen readers keep proper case; a heading showing a title or name from the library takes `normal-case`. The accent is mint: it does not follow the record yet. The playing record's [wash](#wash) is behind every page, as `Wash` and the kit's `wash.js` draw it, and stands still while nothing plays. Icons are the apps' set, drawn by the kit's `icon` module, with the few only the web draws (a pin, and a video player's mute, full screen and picture in picture) beside them. Every wait the kit draws is the ensō: a busy button, a busy status, a disclosure, a field or a link loading, a covered region, a sheet's preview on its way, and `Spinner` alone. A page that loads in place places `Navigation` once, so its links and Back and Forward load in place, and its flash region says a request that failed. Controls in a row take the compact size with a `compact` class or prop. A time is drawn in UTC and rewritten by the browser in the reader's zone (`Time`), since the server does not know the reader's zone.
- **Desktop (`crates/koan-kit`, GPUI, which the desktop app builds on):** `src/theme/` holds the tokens (`tokens.rs`), the accent (`accent.rs`, the Swift analysis and tone mapping value for value), the icon set (`icons.rs`) and the wash (`wash.rs`); `src/components/` the components, each a GPUI element that reads the window's `Look`. There is no platform look, so every role has the theme's answer only. Type is drawn at the Mac's 0.86 and the text size, Geist Mono bundled as static 200, 300 and 400 faces. The wash is baked as Android's is and drawn as one textured quad; GPUI's image sprites take no transform, so it breathes and travels but does not turn. `src/storybook.rs` shows every component, in a window from `cargo run -p koan-kit`; `cargo run -p koan-kit --example storybook -- DIR` draws each of its pages offscreen, dark and light.
- **Android:** `apps/android/app/src/main/kotlin/cc/blit/koan/ui/theme/`. `KoanRoot` (in `ui/`) draws the app in `KoanTheme(koan, icons, accent)` from `[appearance]` and the playing record's sleeve; a record's page takes its own accent through `KoanRecordAccent(sleeve)`, which keeps the rest of the look. The theme is read through the `KoanTheme` object (`isOn`, `colors`, `color(tone)`, `textColor(tone)`, `label(text)`). The roles are the Swift ones in Compose's form: `KoanText(text, role, tone, appText)`, `KoanType.style`, `Modifier.koanSurface`, `koanRule`, `koanRow`, `koanChip`, `koanPill` (a `rule` fill, for an artist among results) and `koanFocusRing`, `KoanButton(kind)`, `KoanToggle`, `KoanIconToggle`, `KoanSegmented`, `KoanSlider`, `KoanField`, `KoanPicker`, `KoanFormRow`, `KoanNavRow`, `KoanTabBar` and `KoanTabItem`, `KoanLabel`, `KoanBadge`, `KoanSectionHeader`, `KoanDivider`, `KoanUnavailable`; motion is `KoanMotion`, spacing `KoanSpace` and `KoanHairline`. Geist Mono is bundled as a variable TTF, one instance per weight on the `wght` axis. The accent is `KoanAccent.of(sleeve)`, the Swift analysis and tone mapping ported value for value, so a record gives the same accent on every device. With the theme on, the tokens also fill Material 3's `ColorScheme` (`accent` → `primary`, `ink` → `onSurface` and `onBackground`, `muted` → `onSurfaceVariant` and `outline`, `rule` → `outlineVariant`, `bad` → `error`, and every surface and container `bg` or `surface`, since Material puts pages on `surface` and would otherwise tint its containers by elevation), the type roles fill `Typography`, and `Shapes` are all square, so the Material components the theme keeps (dialogs, menus) match. With it off, each role draws its Material counterpart in Material You's dynamic colour, and a record's accent replaces the dynamic primary. Hit areas are 48 dp, Android's minimum, where the Apple apps use 44 points. The wash is `ProvideRecordWash` in `KoanRoot` and `Modifier.recordWash()` on the shell and Now Playing; pages leave their ground bare, and a swiped row takes one only while it is swiped. Each record is baked once into a 128-pixel opaque texture, blurred and toned on the CPU and laid over the ground at the wash's strength, and the drift moves it in a layer of its own below the page, so a frame of the drift redraws one magnified bitmap and never the page (`WashFrameTest`). It drifts only while something plays, the app is in view, the system's animations are on and power saving is off. `ThemeSheet` shows every component, the wash included; in a debug build, `adb shell am start -n cc.blit.koan/.ui.theme.ThemeSheetActivity` opens it.
