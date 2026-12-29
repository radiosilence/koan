# Changelog

## 0.34.0

### Changed

- **A control is `aria-disabled` and not `disabled` while its request runs.** A browser takes the focus from a disabled button and does not give it back, so somebody using a keyboard was at the top of the page after each press. The button, everything that shares its `busy_key`, a `Form`'s submit and a `Confirm`'s yes now keep the focus and ignore a press until the request is done. The stylesheet draws `[aria-disabled="true"]` as it does `:disabled`; an app that styles or looks for `:disabled` on a busy button has to look for both.

### Fixed

- **A `Confirm` resets the form it sent once what it asked for is done**, as a `Sheet` does. The last answer was still there the next time it was asked. An app that emptied the form itself on `kit-confirmed` no longer has to. A form that edits something and stays on the page goes back to what it was drawn with, so its handler has to draw it again with what was saved. A `Selection` counts again when its form is reset.
- **A button that asks first waits for its group.** One with a `busy_key` took a press, and was drawn as if it could, while another control of the group was busy.
- **`Form` says when to use an askamastar action's own form in its place.** On a page served by askamastar, what somebody was typing in a kit `Form` was lost when another window changed the page.

## 0.33.0

### Added

- **`Tab::truncates` cuts a tab's words short with an ellipsis.** It is for words somebody typed, such as a search, where one long tab would take the row from the rest. An app had to style the link inside the tab to do it.

## 0.32.1

### Changed

- **The drawer's and the toast's opening tags are written over several lines.** Whitespace alone; what they draw is unchanged.

## 0.32.0

### Added

- **`Drawer` is a panel along the page's trailing edge.** It is for what is waiting beside the page, where a `Sheet` takes the page over for a task. A button opens it with `opens_drawer`, with no script, and following a link in it closes it. What it holds can be patched while it is open. A button in it that asks first has it back once the question is answered.
- **`Toast` is news of something the reader did not do, and `Toasts` is where several stack.** A `Flash` is one message that the next replaces, so two things that happened at once showed as one. A toast has a title that leads somewhere, a line of detail and a button that dismisses it, and goes after ten seconds that wait while it is pointed at. The page's `Flash` region can stand in the same region, so neither covers the other, and both are raised above an open drawer. The newest four toasts show at once. `Flash` itself is used as before.
- **`Button::count` says how many there are of what a button leads to**, after its words or on the corner of a glyph alone, and in its name for a screen reader.
- **`icon::BELL`.**

### Changed

- **A brief flash takes no room once it has faded.** It was only invisible, which would hold a gap open among toasts.

## 0.31.2

### Fixed

- **A toggle draws its tick.** Only a button that copies did, so one made with `Button::toggles(icon::CHECK, …)` was blank while pressed, and one with a tick for its own glyph was blank until it was, but for somebody who asks for reduced motion.

## 0.31.1

### Fixed

- **Code is in Geist Mono with the tokens alone.** `tokens.css` set the typeface of a page and not that of `<code>` and `<pre>`, which only `kit.css` puts right, so a site that takes the tokens by themselves had its code in whatever the browser has, without Geist Mono's ligatures.

## 0.31.0

### Added

- **`Artwork::watched(false)` leaves a picture that fails to the page.** Each picture sees to its own failing, by two attributes that Datastar reads. On a page of thousands that is a large part of what a visit costs. A page with one script for all of them gives the `<img>` that failed the class `missing`.

### Fixed

- **A patch no longer has Safari work out the style of the whole page again.** Datastar puts an element after the `<body>` as it patches, and four rules of the stylesheet asked of any element whether it is the last, the `<body>` included. On a page of 5,000 tiles a press on one button stood still for a quarter of a second. An application's own stylesheet can do the same with `space-y`, `divide-y` or `last:`: naming the element, as in `li:last-child`, avoids it.

## 0.30.1

### Fixed

- **The current tab is in sight in a row that scrolls.** `Tabs::scrolls` started at its first tab whichever was the current one, which was off the side of a phone for most pages of an app with many. The row brings it in as it is drawn and as another tab becomes the current one, before anything is seen, and with room for the tab beside it to show. A tab that is in sight already is left where it is, and so is a row that somebody has scrolled while the page stays the same. It is all in the stylesheet. The row now takes the width that there is, also where its tabs need less, so give what stands beside it in a flex row `flex-none`.

## 0.30.0

### Changed

- **Only a link of the main navigation shows that its page is on its way, and only once that takes a quarter of a second.** Every pressed link had the ensō over it at once, so a page that came quickly was drawn twice and looked slower. It is for the links in a `TopBar`, and in anything with the class `waits`, which an application puts on its own navigation. Every link still shows the press itself.

## 0.29.3

### Fixed

- **What went wrong in a sheet stays where the sheet was closed and opened again just before.** A browser says that a dialog closed with a later frame. On a slow machine that came after the sheet was open again, and hid what it had just said. The words go as the sheet closes now.

## 0.29.2

### Fixed

- **The ensō of a pressed link is by its words where the link is as wide as its row.** It turned over the middle of the row, away from them. A link that centres its words at any width, as a tab bar's do, sets `--busy-at: 50%`.
- **A post that nothing answers leaves no uncaught error in the browser's console.** The page says it already.

## 0.29.1

### Fixed

- **A change is asked for once.** Where a connection failed, a button's post, a `Confirm`'s and a `Form`'s were sent again, up to ten times, as Datastar does by itself. If the server had made the change and only its answer was lost, it was made again: one press made two albums. The first failure is said at once now, in the words of `Flash::region().unreachable(…)`, and the button can be pressed again. A read is still tried again.
- **An askamastar action whose answer is lost says so**, in the same words. Its form is sent once as well, and raises no event where nothing answers, so the page said nothing.
- **What fails in a sheet or a question is said in it, whatever failed.** Only an error with words of its own was. The words of `Flash::region()` for the others, and for a server that nothing reaches, were behind the dimmed page.

## 0.29.0

### Added

- **A pressed link shows that its page is on its way.** `a[aria-busy="true"]`, which askamastar sets on the link that was pressed from 0.3.2 on, fades what the link holds and turns the ensō over the middle of it. Nothing moves in a bar, a tile or a row. On a slow line a press had no answer to be seen until the page had come.
- **A link shows that it is pressed**, by fading a little under the finger, where only a button did.
- **`Artwork::smaller(side, src)`** gives the browser a second, smaller file of the same picture, and **`Artwork::sizes(…)`** says how wide it is drawn, for the browser to fetch the one that is enough.

## 0.28.0

### Added

- **What an askamastar action answers is shown.** `Flash::region().failed(…)` says an error in the answer's own words, and what an action says that it did. A `Confirm`, and a `Sheet` with an action, closes by itself once the answer says where to go or what was done, and shows an error's words inside it, so an action behind either answers as any other does. A `Confirm` closes as well where the answer is a view for the page.
- **A page stays where nothing answers a link.** With `Flash::region().unreachable(words)`, an askamastar page says those words and is left as it was, with what plays or was typed on it, where the browser would show its own page for a server that is away.
- **`Sheet::error(id, words)`** says in a sheet why what it asked for failed, for a handler that answers with events, as `Confirm::error` does in the page's question.
- **`SelectionBar::inline()`** has the bar stay where it is written, such as beside a heading, for a page whose foot is something else's.
- **`Selection::deselect(label)`** is a button that unticks every row, as `select_all` is a box that ticks them.
- **`Transfer::still(words)`** says what a transfer waits for, where its rate is, while nothing moves and it is not done: "next file" between two files of a download.
- **`Field::busy(on)`** draws a field whose choices are still being found out as one that `loads`, and asks for nothing: for a live page, which sends it again once they are known.

### Changed

- **`wrap` writes its block where the component has it**, straight on to the page, rather than drawing it to a string first. A part of an askamastar page can be inside a `Card` or a `TopBar` and still be sent by itself. The filter answers with a `Wrapped`, which takes a component that is `Clone`, as all of the kit's are.
- **A `Disclosure` takes its summary from its block only where it is given none.** With words of its own, it writes the block as it is.
- **A `Time` carries no script.** Each had the whole of the page's localiser in it, 2.6 kB, so most of a list with a time in every row was that, and a row that changed was sent with it. `server_clock()` installs it once, as it does the transfers' mover. **Every page with a `Time` needs `<body{{ kit::server_clock() }}>`**, without which its times stay in UTC.
- **A `Transfer` says its bytes and how they move in two columns**, or one above the other where they do not fit, whatever they say. The rate does not move sideways as the bytes grow, and nothing beneath moves as the rate comes and goes. Each is in an element of its own within the line, so a stylesheet that names `.transfer > p > span` is to be looked at.
- **What "all" stands for in a `Selection` is said by an element of its own**, `<span id="…-all" data-kit-all>`. `total` and `all_have` were attributes of the form around the rows, so a live page that compares what it has with what it shows now was sent every row for one that came or went.

### Fixed

- **A button whose request is answered with the same button, disabled, stays disabled**, and one answered as busy stays busy. The signal of the one before, let go as the answer took its place, took both off again.
- **A `Notice` breaks a long name or path** where it has to, rather than running out of the page.
- **A `Sheet` that loads reads its body however early it is opened.** One that a button opened before Datastar had started, as on a slow connection, stayed empty until it was closed and opened again.

## 0.27.0

### Added

- **`stay` and `more`:** on `Link` and `Button`, and `stay` on `Tabs`, for a page whose links something else follows, such as askamastar: a tab that leaves the page where it is, and a list that goes on. They write `data-visit`.

### Changed

- **An address is anything that displays as one.** `post`, `get`, `href`, `loads` and the rest take `impl Display`, so a router's typed address passes as it is, with no `.to_string()`. An `Option` no longer does.

## 0.26.0

### Added

- **`Strip`:** a row of square tiles that scrolls sideways out to both edges of the page, with arrows in its heading for a pointer.
- **`Viewer` and `Slide`:** pictures whole over the page, one at a time, turned by a swipe, the arrow keys or its buttons, each with its credit under it. The kit's rules are for `dialog.viewer`, so they reach an application's own dialog of that class too.

## 0.25.1

### Fixed

- **"Select all" takes in rows that arrive later.** A row added to a `Selection` while "all" is ticked, by a list that goes on or a live update, is ticked too. It used to look left out while the form sent it.
- **A form sent by something other than the kit shows that it is busy.** The submit of a form with `aria-busy="true"` has the spinner, as a kit button's own request gives it.

## 0.25.0

### Added

- **`Stars`:** a score out of a few stars, in halves, drawn from the icon set and read out as the score.

## 0.24.2

### Fixed

- **Sheet buttons are one size.** A sheet's close button and a confirm's cancel and destructive yes are full size, level with the action beside them. A button is compact only where it is asked to be.

## 0.24.1

### Fixed

- **Wordmark examples.** The top bar examples and their tests use the spelling dïther.

## 0.24.0

### Added

- **`Wash`:** a picture's colours behind the page, drifting, drawn by the compositor. `wash::Field` (the `wash` feature) makes them on the server, and `Head::wash` loads the script that follows the page's pictures, dissolving from one to the next as the page scrolls.
- **Glyphs answer a press.** A glyph in a button or a link moves as its verb means once it is let go: a download drops, a share lifts, a bin squeezes thin, a rescan turns, an arrow steps the way it points. The motions are koan-kit's, in CSS alone, and stand still under reduced motion.

### Changed

- **A toggle's glyphs turn into each other** rather than swapping: play folds into pause, a heart fills, and a copy button's tick is drawn along its stroke.

### Upgrading

- A `.pressed` glyph an app writes beside another by hand is no longer hidden by the kit. Give the button `toggles`, or put the two in a `.swap`.

## 0.23.0

### Added

- **`Badge`:** a small fact set apart, such as a format or a length, in the accent where it is a match. `over` lays it on a picture, and `icon_only` is a glyph named for a screen reader.
- **`Choices`:** a scrolling list of rows to choose from, such as a picker's folders. Each is a button, a link or a `Check` drawn across the whole row, and keeps its case, since it names a thing. Apps restyled a quiet button into one, which lowercased the names.
- **`TopBar::bare`:** a bar with no wordmark.
- **`Slider::over`,** for a player's bar over a video: on a veil of the ground with a heavier track in the ink, so the track and how much has arrived read on a bright picture. **`Slider::stepless`** writes `step="any"`.
- **`Pairs::stacked`:** each label over its value, for labels that are sentences and values that want the whole width.
- **`Card::heading(level)`:** the title as a heading, 2 to 6, drawn the same at every level and in its own case.
- **`Card::edge(tone)`:** the mark along a card's edge in any tone, such as `Tone::Ok` for the one in use. `tone` still marks only the tones that want attention, so a list can pass each card's own.

- **`Card::within(label, href)`,** links before the title for a thing named by its path, and **`Card::new_tab`,** for a title that leads to another site.

### Changed

- **`Card::status` adds a status** rather than replacing the one given before, for a card that stands in more than one way.
- **A sheet's buttons are in its head, after the title,** in `Confirm` and in a `Sheet` with actions: cancel, compact, then the verb. The head stays in place, frosted, as the rest scrolls beneath it, so a question can be answered however long its detail is. Where the title would be squeezed the buttons take a line under it. A sheet that is still loading keeps the button that closes it in reach. Opening one focuses what its body marks `autofocus`, or its `close`, or its title, and never an action.
- **Fields stand on a weaker veil in the dark scheme,** 3.5% white and 5.5% under the pointer, from 7% and 11%: a placeholder on the page is at least 4.5:1 on either, where it was 4.3 and 3.8. In a panel it is still short of that, at about 4.1 and 3.8.
- **The frost is tinted with the ground as well as blurred:** by 45%, and by 75% under the top bar. Under a blur alone, a card passing beneath the bar in the dark scheme left the version's fine print at 2.9:1; it now stays above 4.5:1.

### Fixed

- **Long labels in `Pairs` no longer run off a phone's screen.** They wrap once they take half the width.
- **`.frost` on an element that is not positioned covered the window.** It now stays within its element.

### Upgrading

- A test that looks for a sheet's actions in a `<footer>` finds them in its `<header>`, in `.actions`. `dialog.sheet > footer` has no rules now: a page that writes a sheet by hand moves its buttons into the head, and gives the head the class `frost`.
- A cancel given to a sheet as an action can be its `close` instead, which is drawn compact and leads.
- An app that sets `--field` and `--field-hover` should check its placeholders against them.

## 0.22.0

The look is brought level with koan-kit's, so a page and a window of the same app are drawn to the same measures.

### Added

- **`Menu`:** rows of actions in a popover, opened by `Button::opens_menu(id)`, with headings, separators and the arrow keys. `manual` leaves its rows, its place and its opening to the page's own script.
- **`FilterField`:** the search glyph, what is typed and a mark that clears it, with no box; Escape empties it.
- **`Stepper`:** a number between two buttons that step it, each disabled at its end of the range.
- **`Slider`:** a range with the part done in the accent, the rest of what it moves through fainter past its `reach`, and a square thumb while it is in use.
- **`Pill`:** a glyph and a name, linked, for a thing with no picture worth drawing.
- **`Artwork`:** a square picture with the ensō behind it, which shows while the picture loads, where it failed and where there is none. `scripted` is one the page's script fills.
- **`Pairs::dense`:** labels and values in `fine`, for technical detail.
- **`.section-title`,** the heading of a section of a page, and `hr` as a divider.
- **`.frost`,** and `.frost.foot` for a bar along the window's foot: the blurred ground of a bar a page scrolls beneath, clear while nothing is under it. The top bar has it. It is the ground, opaque, where less transparency is asked for, and stands throughout in a browser without scroll timelines.
- **A palette for `prefers-contrast: more`:** text at 7:1 on the ground and on a panel, and hairlines of 2px. An app whose `--brand` falls short of that gives it a value there too.
- **Tokens:** `--selection` and `--on-selection`, `--field` and `--field-hover`, `--hairline`, the `ease-out` and `ease-in-out` curves, and `--duration-leave` and `--duration-normal`.

### Changed

- **A page's title is `title`,** at every width, where it was `display` away from a phone. `text-display font-thin` is for the one largest thing on a site, such as its name. An `h2` is extra light, and an `h3` is in `fine` and `ink`.
- **Fields have a ground and no outline,** a shade stronger under the pointer, with 12px at each side. A field's label is in `body`, 8px above it. A select's mark is the set's `chevron-up-down`.
- **A state shows at once and fades as it leaves,** over 130ms: buttons, links, fields, checks and tabs. Nothing fades under reduced motion.
- **The top bar has no rule under it,** and its row of tabs on a phone none over it.
- **Tabs lose the rule under their row.** The current one is in `ink` over a 1px accent underline, and they stand 18px apart.
- **An icon button lights its glyph** and has no ground under the pointer. Its target is 44px under a finger.
- **Sheets are padded 16px,** stand at most 80% of the window tall, and dim the page less. In `Confirm`, cancel is a compact bordered button, and a destructive yes is compact and outlined.
- **Panels are padded 16px,** the selection bar runs the full width under a rule along its top, a dense table's header is in `fine`, and an empty state's glyph is 28px.
- **`Transfer` says the time left roughly,** as `40 s`, `12 min` or `1 h 20 min`.
- **An expression given twice runs twice.** A `.datastar()` of a name already given, or one that a `Slider`, `Stepper`, `Menu` or `FilterField` writes itself, joins the other in one attribute, where the browser kept the first and dropped the second. Two that cannot be joined, such as two values for `show`, panic.
- **`control` text has a line height of 1.3.**

### Upgrading

- A page whose `h1` was sized by the app drops the override. Sections of a page headed by a plain `h2` take `class="section-title"`.
- A test that reads `Transfer`'s time left expects the new words.

## 0.21.0

### Added

- **`storybook::Book`, what the storybook's pages are drawn from:** pages in groups, components with their examples, and the source their contracts are read from. koan-kit's storybook is drawn from one too, so the two kits' references read alike. It is behind the `storybook` feature, and no app needs it.

### Changed

- **This storybook is at [kit.koan.rocks/web/](https://kit.koan.rocks/web/),** beside koan-kit's at `/gpui/`, and the first page leads to both. A component with a counterpart in the other kit links to it.

## 0.20.1

### Fixed

- **The getting-started page protects the routes it adds:** its handler's route goes under `require_datastar_on_post`, without which a form on another site could send the change with a signed-in person's cookies. An app set up from the page as 0.20.0 had it should add the layer.

## 0.20.0

### Added

- **`Release::notes`, for something released without a tag of its own:** the version under the wordmark leads to the address given, such as a changelog, where it otherwise names a tagged release.

### Changed

- **The storybook is a reference,** at [kit.koan.rocks](https://kit.koan.rocks), which replaces ui.koan.rocks: every page down its side in groups, a page for each kind of component with which to use when, and pages for starting an app, the colours, the type and the icons. `storybook::page` is now `storybook::pages`.
- **Every component states its contract** there: what it needs on the page, the requests it makes and what a handler answers, its constructors and props, and what it panics on. Signatures and their words are read from the source, and tests hold the rest to the markup.

## 0.19.0

### Added

- **`Head::grounds`, the browser's chrome in a site's own ground:** a site that overrides `--bg` gives its two values, so the chrome around the page matches it. It was always kōan's.

### Changed

- **Every control is drawn from the colour tokens.** The checkbox's tick and the select's chevron were images with kōan's colours written into them, so a site overriding `--bg` or `--muted` kept them. They now follow both tokens, and `--tick` and `--chevron` are gone. Under a forced palette (Windows' contrast themes) a select takes its native arrow and the tick the palette's text colour.

## 0.18.0

### Added

- **`DISK`, `DISK_SAVED` and `DISK_AWAY`, music saved to a device:** a floppy disk, outlined while a saved file is still to arrive, filled once it is there, and drawn in dashes while the server it comes from cannot be reached. The filled disk's shutter and label are cut out of it, so it reads at any size.

### Removed

- **`CLOUD_PINNED`:** its outline sat outside the filled cloud, so it drew as a plain filled cloud. `DISK_SAVED` takes its place.

## 0.17.0

### Added

- **`CLOUD_PINNED`, a download kept for good:** the filled cloud inside an outline, beside `CLOUD_KEPT`, for a file the person pinned rather than one fetched to play.

## 0.16.0

### Added

- **`Units` and `Transfer::units`, sizes in steps of 1000:** a transfer on a page whose other sizes count in 1000s writes its own in the same (`Units::Decimal`), and so does the mover, which reads the step from `data-base`. `Units::size` and `Units::rate` write a size in either; `size` and `rate` stay in 1024s. A size just short of the next unit is written in it (`1.0 MB`, not `1000.0 KB`), by the server and the mover alike.

### Changed

- **A moving transfer's meter never runs backwards:** a reading that lands behind where the mover had carried it holds the meter there until the rate catches it up, so readings as often as frames, as a page's script sets for an upload, move it only forward. A reading whose bytes went back, whose total changed or that stands still is drawn as it is, and so is one whose window has lapsed or that the meter had carried to the total, so a transfer never reads as more done than it is for longer than one reading's window.

## 0.15.0

### Added

- **`Transfer::words`, a transfer's line in the page's language:** the total, the rate and the time left as words with `{}` for the figure (`"of {}"`, `"{}/s"`, `"{} left"`), which the server writes and the mover writes again as it advances. Without them the line is English, as before. The figures stay the kit's.

## 0.14.1

### Fixed

- **A transfer's meter glides.** The mover redraws the meter every frame and the line of figures four times a second, a new reading's line at once. It drew both four times a second, so the meter moved in steps.

## 0.14.0

### Added

- **`Button::over`, a control laid over a picture or a video,** on a veil of the ground so it reads whatever is under it, and a glyph alone on a 48px target. With `bad`, its glyph or label is in the error colour on the same veil. Apps restyled a quiet button's ground and size to draw the arrows between pictures and a video's start.
- **`Input::inline`, `Input::heading` and `Textarea::inline`, a field edited in place:** the text it holds rather than a box, with a hairline under it while pointed at and the accent's while focused; a textarea grows with what it holds. `heading` is in the page heading's type, for a title. At the compact size, or in a compact container, it takes `meta` type and still draws no box. Apps restyled a field's padding and type to draw one.
- **`CopyField::grows`, a copy field that takes the room it is given:** it fills a column and narrows with it, or takes a row's spare width. A copy field was as wide as its value's field, which overflowed a column narrower than that.

### Changed

- **A transfer's line is drawn whole from its attributes,** the total and the rate with the bytes done and the time left, and its meter's maximum with its value, so a page's script can feed a transfer by setting `data-bytes`, `data-total`, `data-rate` and `data-at`, as for an upload the browser sends; a total set back to 0 returns the meter to waiting. Every part of the line is in the markup, empty while it has nothing to say.

### Fixed

- **Enter in a selection's box or radio sends nothing,** one outside it naming it with `form=` included. A browser submits a form on Enter in one through its first submit button, so it pressed whichever of the bar's actions came first, hidden or not.
- **A reload restores no ticks in a selection.** It is `autocomplete="off"`: a browser restoring a form's boxes ticked them behind the page's back, and an action sent them.
- **A transfer fed by script never shows more done than its total,** as the server's drawing never did.

## 0.13.0

### Added

- **`Card`, one thing on a panel of its own**: its title, how it stands, a line about it, and a mark on its edge when it wants a person. Apps wrote the same header by hand for each list, and drew their downloads differently.

## 0.12.0

### Added

- **`TopBar::release`, the version running under the wordmark**, linking to its release. A footer's is out of sight until the page is scrolled to its end.
- **Tabs in the top bar.** `Tabs` inside a `TopBar` take a row along its foot and stay in view with it. A row an app pinned itself sat at the top of the window, underneath the bar.

## 0.11.5

### Changed

- **Comments and the README name the mise tasks** (`mise run web:css`, `mise run icons`) in place of the just recipes koan no longer has. Nothing the kit draws or exports changed.

## 0.11.4

### Fixed

- **The top bar is padded 16px at every width,** as a page's navigation row is, so the wordmark and the bar's items line up with the tabs beneath them on a phone too. It was 22px below the `sm` breakpoint.

## 0.11.3

### Fixed

- **The top bar's padding matches the page's on wider screens.** It was twice the page's inline padding from the `sm` breakpoint, so the wordmark and the bar's items sat inside the content and tabs beneath them.

## 0.11.2

### Added

- **`Tabs::scrolls`, a row of tabs that scrolls sideways** rather than wrapping, for a page's navigation of more tabs than fit: never vertically, with no scrollbar drawn and the current tab's underline whole. Apps scrolled their own, and the underline's overlap made the row a pixel taller than its box, so it moved vertically when dragged.
- **`--control-height` and `--control-height-compact`, the height of every control** at the two sizes, the border included.

### Changed

- **Fields, selects and buttons share one height at each size**, 40px and 28px, and centre on the line, so any row of controls lines up. Each set its height from its own type and padding: a primary button stood taller than the select beside it, and a bordered one shorter than a field. A bordered or quiet button is now taller than it was, and a primary one shorter; a link keeps its line's height, and a button whose label wraps grows to hold it.

## 0.11.1

### Added

- **`kit::rate`, a rate in the words a transfer uses** (`1.3 MB/s`), beside `kit::size`.

### Changed

- **The transfers' mover is installed once per page, by `kit::server_clock()` on the `<body>`.** Each `Transfer` carried the whole script in its own `data-init`, so a region of twenty transfers sent some 30 KB of it with every patch; each now carries its reading and a call to start it. A page holding a transfer needs `server_clock()` on its `<body>`, without which transfers show the server's reading, still. `server_clock()` writes the installer as `data-init__kit`, leaving the body's own `data-init` free.

### Fixed

- **A transfer with an unknown total draws no bytes.** It wrote "0 B" beside the waiting meter, which read as a finished download of nothing, and a magnet's metadata as progress; the bytes are drawn once the total is known.

## 0.11.0

### Added

- **`Transfer`, bytes on their way that move between readings.** Given the bytes done, the total, the rate and when the reading was taken, it draws a meter and a line of bytes, rate and time left, and the page's one mover advances them from the rate four times a second. It stops at the total, at a rate of nought, and two report intervals after the reading arrived (`every` when the server reads less often than once a second), so a stalled transfer stops rather than running on. A reading is timed from when the page received it, so a reader whose clock is wrong still sees the right rate, and the same reading renders the same markup, so a stream that sends only what changed sends it only on a new reading. Apps drew this with scripts of their own.
- **`kit::size`, a size in the words a transfer uses:** steps of 1024, one decimal place.

## 0.10.1

### Added

- **`italic()`, a common prop on every component.** Its words, and what they hold, in italic: set apart from those around them without a louder tone, such as a tab whose results have gone stale, which apps drew with a class of their own.
- **`kit::server_clock()`, the server's clock for a page's `<body>`,** which counters are read against, learned once per page.
- **`SelectionBar::action_when` and `Selection::all_have`, for an action that applies to only some rows:** shown while a ticked row carries its tag (`data-kit-tags` on the box or its row), or while "all" is ticked and every match includes some.

### Fixed

- **A counter renders the same markup for the same instant.** `Time::elapsed` and `remaining` wrote the render time and a reading worked out from it, so every render of a region holding one differed and a stream that sends only what changed re-sent it each pass. A counter now carries only its instant, and the page's one timer reads it against the clock `server_clock` gives once per page. `as_of` gives the words it says before it starts and should be a stable value; without it they are the instant in UTC.
- **A selection counts only its own boxes.** One nested inside another, or a box naming it with `form=`, was counted by the wrong one, and "select all" ticked the inner rows. It now acts on its form's own elements and its own counts and bars.
- **A selection recounts after a morph.** A patch that reset a box without adding or removing one left the count, the bar and the validity stale, so an action could send rows no longer ticked. It recounts after every patch, and folds recounts into one a frame, looking only at changes that add or remove a box, so a long streamed list is not counted whole on every patch.

### Changed

- **`Tab::tone` takes an `Option<Tone>`,** so `None` is no tone, and `Tone::Wait` draws a tab muted as it draws a status, rather than standing for no tone.

## 0.10.0

### Added

- **`Time::elapsed` and `Time::remaining`, counters that step each second.** The time spent on a stage or left until a deadline, read against the server's clock (`data-now`, the render time unless `as_of` gives the reading's), so a reader whose clock is wrong still sees the right count. One timer steps every counter on the page and stops once none is moving.
- **`Selection`, `SelectionCount` and `SelectionBar`, for rows to tick and act on together.** A form whose `select_all` box, counts and bar of actions follow its boxes as they change and as rows arrive. The bar sticks to the window's foot, clear of a phone's home indicator, and shows only while anything is ticked; with `none`, a request sending the form with nothing ticked says so instead of sending.
- **`Field::clearable`, a box that sends a field as cleared** rather than left unchanged, as a batch edit's fields need: while it is ticked the field's other controls are disabled, so only the box is sent.
- **`submits()` on every control and on `Field`,** which sends its form when its value changes, as a filter's select or date does.
- **`Input::short` and `Field::short`, a number field as wide as a few digits,** such as a limit or a port.
- **`Tab::busy` and `Tab::tone`.** A tab whose page is still working shows the ensō and is busy to a screen reader; a tone draws its words as failed, needing attention or done.
- **`Wordmark`, the app's name as its mark outside the top bar,** for a page such as sign-in that has no bar. `.wordmark` is styled wherever it stands.
- **`TopBar::in_place` and `Wordmark::in_place`,** so the link home loads in place like the app's other links.
- **`scrolls_into_view()`, the attribute that brings a region into view as the server draws it,** such as a preview drawn in answer to a request lower on the page.
- **`Pairs::tight` and `rows tight`, for a dense listing.**

### Changed

- **`Time::millis` and `Time::seconds` take their instant by value or by reference,** as the kit's other props do, so a template holding `&&i64` from a loop or a field builds a time itself.
- **A textarea resizes vertically only,** since one dragged wider breaks the layout around it.
- **`Sheet::loads` gives up after a second attempt** when the server cannot be reached, rather than staying busy for the three minutes Datastar's retries take, and closes with the unreachable flash.

## 0.9.1

### Fixed

- **A `Time` keeps its localised reading when a stream sends its region again.** A morph keeps the `<time>` but sets its text back to the server's UTC reading and does not start it again, so every older row in a feed or log read in UTC. One localiser per page, installed by the first time to start, now watches the document and rewrites a time whose text or instant a morph changed. Relative times share its one minute timer and formatters made once, where each carried a timer of its own and built a formatter on every tick.
- **A sheet that loads hides its actions until its body arrives, and closes if the read fails.** `Sheet::loads` left the footer's actions live over the ensō, so a press, or Tab and Return, could act on a body not yet there, and a read answered with an error left the ensō turning. The actions are now hidden, out of Tab's reach as well, until `Sheet::fill` replaces the body; a read that fails or cannot be sent closes the sheet, and a `Flash::region().failed(…)` says that it did not work. Apps that hid the actions or closed the sheet themselves can stop.
- **The failure flash no longer fires for streams.** `Flash::region().failed(…)` and `unreachable(…)` heard every request, so a stream refused during a deploy or reconnecting as a phone woke said "That did not work" while the person had pressed nothing, and said it again at each reopening. A request from an element `reopen_on` marks now raises no flash; a 401 from one still goes to the sign-in page.

## 0.9.0

### Breaking

- **`Tone` has a fifth variant, `Neutral`,** so a `match` over it needs an arm for it.

### Added

- **`Time`, an instant in the reader's zone.** Drawn as a `<time>` with an ISO 8601 `datetime` and the UTC reading as its text, then rewritten by the browser in the reader's zone and language: date and time, `date`, `clock` (to the second, 24-hour, for a log line) or `relative` ("3 days ago"), which is worked out against the reader's clock and recomputed each minute. The server needs no knowledge of the reader's zone, and an app no expression of its own.
- **`List`, a bulleted list for values someone else chose.** Each value behind a square marker and wrapped anywhere, so a crafted value cannot pass as two and an unbroken one cannot run off the page; `strong` for the values the reader must not miss, `empty` for what it says when there are none.
- **`.prose`, for rendered Markdown:** headings, lists, quotes, code, rules and tables in the kit's scale.
- **`RepeatField`, a field of any number of one value.** Rows of one input sent under one name, which the kit adds, removes and fills from a paste holding several values (split on lines, or on spaces with `split_words`), with an optional button per row that reads the clipboard into it.
- **`CopyField::description`.** What the value is for and where to paste it, above the field, which it describes through `aria-describedby`.
- **`Status::neutral`, for a state that is settled but not verified,** drawn in the ink: neither `ok`, which would claim it works, nor `wait`, which reads as still checking.
- **`TopBar` and `Footer`, the frame of an app's pages.** The bar holds the wordmark leading home and the app's links and actions at the far end, stays at the top and clears a phone's notch; the footer clears its home indicator.
- **`Sheet::loads(url)`, a sheet whose body the server draws as it opens.** Each opening empties it, shows the ensō and fetches; the handler answers with `Sheet::fill(id, body)`, and an action done with it with `Sheet::dismiss(id)`, which closes it.

### Fixed

- **A flash no longer strips the region's failure handlers.** `Flash::region().failed(…).unreachable(…).sign_in(…)` listened on `#flash`, which every `Flash::ok` or `Flash::bad` answer replaces, so after the first flash a failed request, a lost connection or a 401 said nothing. The handlers now listen from `#flash-failures`, a hidden element beside the region that no flash touches; an app that redrew them on every flash can stop.

### Changed

- **Every sheet keeps above an on-screen keyboard by itself.** `Sheet` and `Confirm` publish `--keyboard-inset` from `visualViewport`, which the stylesheet already read, so an app no longer measures it.

## 0.8.1

### Fixed

- **`Navigation` is the one owner of the history.** An in-place `Link` or `Button` on a page with a `Navigation` hands its click to it rather than pushing an entry of its own, so Back after such a load no longer leaves one page's address over another's content. Nothing is pushed until an answer has set the followed signal to the address it drew, and only once the load has settled, so a load that fails leaves the address and the page as they were; a Back or Forward load that fails replaces its entry with the address the page shows. `Navigation` now always follows a signal, `url` unless `follows` names another, which every page placing it declares; the mode that pushed the link's address before the answer is gone.
- **A request's busy signal is named by the request alone:** method, URL, form, the `named` name and value, group and id. Rows posting one URL with `.named("id", row)` are busy apart, and a label that changes while the request runs (a count, a playing mark) keeps its signal. A `Form` is named by its method, action and id, since its fields are not known as its tag is drawn: forms posting one action row by row, told apart only by a hidden field, give each form an `id` (which `Form::field` builds on) or a `busy_key`.
- **An app's classes are escaped once.** `Button`, `Link`, `Navigation` and a bare `Check` escaped them twice, so `[&>svg]:size-4` reached the page as `[&amp;>svg]:size-4`.
- **A loop over `Vec<Markup>` hands each to a slot,** through `From<&&Markup>` for `Markup` and `Content`, as the README promises of every prop.
- **A loading field's skeleton is inert,** so a custom group's controls can be neither reached nor sent before its settled self arrives.
- **A QR code draws each row's runs as one rectangle,** about a fifth of the markup it drew per module.

## 0.8.0

### Breaking

- **Markup cannot be made from a string.** `Markup` and `Content` no longer convert from `askama_datastar::Html`, since `Html::trusted` makes one of any string. A view's markup reaches a slot as a component, a `wrap` block, or `kit::Markup::render(&template)`; several pieces collect into one. `Confirm::preview` takes the same. Every element the kit sends is drawn by one of its templates: `Confirm::error`, `Disclosure::fill` and `Spinner` were written by hand, and `Confirm::go` is now `askama_datastar::go`.
- **A request's busy signal is named by what the control is.** A button's, an in-place link's and a form's own signal is a hash of its method, URL, form, group, id and label rather than a per-thread serial, so the same fragment drawn twice is byte for byte the same, and a live stream redrawing a region while its request runs leaves the spinner turning. Two controls alike in all of these on one page share a signal, which a patch adding or removing either would clear mid-request; give each an `id`. A `Form` without a `busy_key` is named by its method, action and id.
- **`Link::in_place`'s reload on Back stands down** while the page has a `Navigation`, which loads the entry in place.

### Added

- **`Navigation`, for a page that loads in place.** Placed once in the shell, it loads every same-origin link inside an element marked `data-kit-in-place` in place on a plain click, with one listener for the page, so a grid of thousands of links carries no listener each. A modified or middle click, a `target`, a `download`, a `data-whole` link and a link to a fragment of the page are the browser's. Back and Forward load the entry in place rather than reloading, so a page holding a player keeps playing. `follows(signal)` keeps the address bar on the signal the answer sets, in place of `askama_datastar::history`.
- **`Tabs` and `Tab`.** A row of addresses over a hairline, the one shown marked `aria-current="page"`, each a link that can load in place, with a count and actions (pin, close) after it.
- **`Form::field` and `Field::scope`.** A field placed through its form builds its label's and note's ids on the form's id, so a form repeated per row needs an id on the form alone.
- **`Field::loads(url)`.** A field whose control the server takes a moment to fill stands as a skeleton holding the ensō, disabled, and fetches its settled self as the page starts.
- **A failed request is said over the page.** `Flash::region().failed(words)` raises an error flash when a request's answer is an error, whose body Datastar drops; `unreachable(words)` when Datastar has given up retrying; `sign_in(path)` sends a 401 to the sign-in page.
- **`Cover::with(key)`.** A region faded, inert and under the ensō while any request of a busy group runs, such as a folder listing being left.
- **`Link::to(href)`, a card.** A link holding the markup of a `wrap` block, such as a cover over a title, drawn in the text's colour; it loads in place like any link.
- **`Qr`.** A QR code drawn by the kit from the code's modules, so an app splices no SVG of its own.
- **A `Disclosure` with an id keeps its open state across a morph,** so a live stream sending it again leaves it as the reader left it.

### Changed

- **askama_datastar 0.3.2.**
- **`Disclosure::fill` escapes its id as a CSS identifier** in the selector it builds, so an id holding a quote, a comma or a space cannot retarget the patch.
- **The storybook's examples are templates,** each shown as the file that drew it.

## 0.7.0

- **askama_datastar 0.3.** The kit's markup is askama_datastar 0.3's `Html`, so an app on 0.3 hands its own rendered markup to the kit's slots with one `Html` type. 0.3 refuses a `reopen` address holding control or space characters, which a browser would strip into another host.

## 0.6.0

- **The loader is the ensō everywhere.** `Spinner` draws it alone, at the text's size, `large`, or `over` the middle of a region such as a buffering video, and with a `label` it is a status a screen reader announces. A busy status's mark is the ensō turning in its tone, a disclosure loading its body shows it before the placeholder, a link loading in place carries it, and a skeleton holds it rather than breathing. Under reduced motion it stands whole and still.
- **A compact size.** `.compact()` on `Input`, `Select`, `Textarea`, `Field`, `Combo`, `Button` and `CopyField`, or a `compact` class on any container, draws controls in `meta` type with tight padding, so a compact field, combo and button in one row are the same height. `controls` is a row of controls stretched to the tallest, so a bordered button beside a full-size field matches it.
- **A form with several actions.** `Button::post(url).sends(form_id)` makes a button that submits a form's fields to its own URL, busy by itself. It is that form's submit, so Enter presses the first one and the form's constraints are checked first.
- **A form that asks first.** `.sends(form_id).confirm(question, yes)` checks the form, then asks in the page's `Confirm`, whose yes posts the form's fields, so Enter and `required` keep working.
- **A busy group disables, and only the pressed button spins.** Buttons sharing a `busy_key` are all disabled while any of them runs, and only the one pressed shows the spinner. `Status::busy_with(key)` turns while the group runs.
- **Links that load in place.** `Link` draws a link in the page's look, and `.in_place()`, on it or on a `Button` with `href`, reads the page with `@get` on a plain click while a modified click, a middle click or a page without script follows the real `href`. The address follows it in a history entry of its own, and Back to such an entry reloads it. It is busy while it loads and ignores a second press, and a `busy_key` makes a set of links load one page at a time. `Link::current` marks the page shown.
- **Confirm.** `Confirm::go(path)` sends the browser elsewhere once an action has removed the page it was asked on. The button that asked hears `kit-confirmed` (`kit::CONFIRMED`) once its handler closes the sheet with `Confirm::close`. `Confirm::error` takes markup as well as words.
- **Flash.** `Flash::link(href, label)` puts a link after the words and `Flash::stays()` keeps an ok flash until it is dismissed. The page's own script raises one with a `kit-flash` event on `window` (`Flash::EVENT`), whose detail is set as text.
- **Choices.** `Check::bare()` draws the box alone, named by its label, with the common props on the `<input>`, so `form=` and Datastar attributes reach it. `Check::picture(src)`, `picture_icon(glyph)` and `detail(text)` make a row of a list to choose from. A `Check` or `Toggle` takes its words from a `wrap` block, which may hold a field.
- **Content.** A `Disclosure` wrapping a block that opens with its own `<summary>` takes that as its summary. `Pairs::optional` drops a row with no value, and `Pairs` takes rows a template builds with loops from a `wrap` block. `CopyField` takes a `name`, gives its input an id from its own, and has a glyph form, `icon_only`.
- **Fields.** `Field::custom` is a group named by its label and described by its note, for several controls a `<label>` cannot hold.
- **Buttons.** `Button::toggles(glyph, pressed)` shows a second glyph while pressed, such as play and pause, and says whether it is pressed to a screen reader. A compact `icon_only` button is as tall as a compact field.
- **Glyphs:** `pin`, `pin-filled`, `muted`, `full-screen`, `leave-full-screen` and `picture-in-picture`.

## 0.5.0

- **The kit's components, as a crate.** `koan-kit-web` on crates.io holds the kit's controls as askama components wired for Datastar, and carries the stylesheet, so one version in an app's `Cargo.lock` names both the markup and the rules that draw it. Fields link their notes to their controls, buttons are busy for exactly as long as their own request runs, sheets open through `commandfor` with no script, and a page's one `Confirm` asks before a change, or shows the server's preview of it. Every expression is the kit's own; text reaches only escaped attributes. A test fails on a class the components write that the stylesheet has no rule for. See the README.
- **The storybook is generated from the components,** each beside the call that drew it, so ui.koan.rocks shows the markup an app receives. `--serve` runs it live, with Datastar.
- **New classes:** `check` (a box leading its words, inline), `pairs` (labels and values), `empty` (where a list would be), `actions` (a row of buttons), `skip` (the skip link §8 asks for), `release` (a footer's release link), `icon`, and a sheet's `header`, `section` and `footer`.
- **The font's URL carries its hash,** `geist-mono.woff2?v=…`, so it can be cached for good and a new one is fetched again. An app serves it with the crate's `font::serve` beside its stylesheet rather than copying it out of the package.
- **The icon set is the kit's,** `koan_kit_web::icon`, compiled from the kōan apps' own SVGs.
- **The spinner is the ensō,** drawing itself as koan-kit's does: a 1.6 s turn, head then tail, the same on a busy button, `.spinner` and Confirm's preview, and standing whole under reduced motion. It is a CSS mask, so the CSP needs nothing beyond `img-src data:`.
- **The licence names the font:** `MIT AND OFL-1.1`.
- **Built on askama_datastar 0.2,** whose `SecurityHeaders`, `Csp`, `Asset` and `reopen` an app gets through the kit's re-export. An app's askama_datastar must be the kit's.

## 0.4.0

- **`qr` and `codes`,** from kōan's two-step sign-in: a QR code to scan off the screen, dark on white with its quiet zone in either scheme, and a set of one-time codes to keep, such as recovery codes, selected whole so they copy together. Each was drawn by hand wherever a page needed one.

## 0.3.0

- **Renamed `@radiosilence/koan-kit-web`,** the web counterpart of koan-kit, and moved into the koan repository beside its specification. Nothing in it changed from `@radiosilence/theme` 0.2.9: replace the package name in `package.json`, the stylesheet's `@import` and the `kit-check` path. ui.koan.rocks shows every control.

## 0.2.9

- **`combo`** joins a field to the button it feeds, such as a value and the action that uses it, so the pair reads as one control rather than two that happen to sit together.

## 0.2.8

- **`primary` is filled with the accent.** It marks the main action of a page, a card or a form, and an outline did not stand out among the bordered controls around it; mcp-gateway, slsk-mcp and mariastew had each filled it themselves. Actions repeated on every row of a long list stay bordered.

## 0.2.7

- **kit-check reads gradient stops only in class attributes.** In a code string, words such as `from-cookie` and `to-do` were taken for `from-*` and `to-*` classes.

## 0.2.6

- **A panel is a lighter ground, not an outline.** Hairline boxes on the page's own ground made a page of panels read as harsh; a panel is now `surface` with a clear border an app can tone. A code value or panel inside one drops back to `bg`.
- **`fill`**, a button filled with its tone rather than outlined: a quiet fill on the default button, the accent on `primary`, the error colour on `bad`.

## 0.2.5

- **A notice is prose.** It was a flex row, which split a sentence holding `<strong>` or a link into separate boxes; an action in it now follows the words on the same line.
- **kit-check reads class lists kept in code:** the hyphenated words of string literals in Rust and TypeScript, and `className = "…"` with spaces.

## 0.2.4

- **Labels and summaries keep their case.** They hold file names, titles and paths too often for the kit to lowercase them; a field's label is still lowercased, and an app writes its own words lowercase in the source.
- **A busy status is hollow under reduced motion,** so it still reads as unsettled when it cannot breathe.

## 0.2.3

- **A sheet clears the home indicator.** On a phone its bottom padding is at least `env(safe-area-inset-bottom)`; `--sheet-padding-bottom` sets it otherwise.
- **kit-check reads Tailwind sizes with a line-height modifier,** such as `text-xl/snug`, which compile to nothing like the bare sizes.
- **The README says the CSP needs `img-src data:`** for the checkbox's tick and the select's chevron.

## 0.2.2

- **A panel ending in a paragraph keeps even padding.** The paragraph's bottom margin had been added to the panel's padding.

## 0.2.1

- **An unchecked checkbox or radio is outlined again.** 0.2.0 drew it with no border, so it could not be seen.

## 0.2.0

- **The web kit.** Plain elements come out in the theme (the bordered button, the square field and toggle, the slider, the dialog, headings and focus), and classes give the rest: the button weights, `field`, `toggle`, `panel`, `notice`, `status`, `meter`, `busy`, `skeleton`, `code`, `rows`, `dense` tables, `disclosure`, `toast` and `sheet`. Taken from koan's web UI and the controls dither, mariastew and slsk-mcp had each written for themselves.
- **Tailwind's palette, radii, shadows, blurs and type sizes are removed.** `rounded-lg`, `shadow-xl`, `text-sm` and `bg-red-500` compile to nothing; use the theme's roles. Black and white stay, for QR codes.
- **`ok`**, a status colour that is the theme's mint in every app, whatever its accent.
- **`kit-check`**, which reports classes outside the look and inline styles, for an app's CI.
- **A storybook** of every control in every state, `mise run storybook`.
- **`tokens.css`**, the tokens alone, for a static site with markup of its own.

## 0.1.0

- **First release.** koan's tokens, type scale and Geist Mono, taken from `site/src/theme.css` in radiosilence/koan, with the `warn` colour slsk-mcp added and a light-mode value for it.
