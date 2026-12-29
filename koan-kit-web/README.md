# koan-kit-web

The kōan kit for web: the look radiosilence's server-rendered pages are drawn in, as a stylesheet and as askama components wired for Datastar. It is to the web what `koan-kit` is to GPUI: the look and the markup live here, so an app cannot drift from either. The specification, with the reason for each rule, is [docs/design/koan-theme.md](../docs/design/koan-theme.md). Every component in every state is drawn at [kit.koan.rocks](https://kit.koan.rocks), each beside the call that drew it.

It ships as two packages at one version:

- **The `koan-kit-web` crate:** the components, carrying the stylesheet in its source.
- **The `@radiosilence/koan-kit-web` npm package:** the stylesheet alone, for a page with no Rust behind it.

## Use, from Rust

```toml
[dependencies]
koan-kit-web = "0.6"
```

The crate builds on `askama_datastar` and re-exports it, so an app's askama and askama_datastar are the kit's: `HtmlSafe` belongs to one askama release, and the components write the attribute syntax of the Datastar that crate serves.

### The stylesheet, from the crate

An app compiles its stylesheet from the kit in the crate's source, so the version in `Cargo.lock` names both the markup and the rules that draw it:

```just
# Compile the stylesheet with the kōan kit for web from koan-kit-web's source, the version Cargo.lock names, so the markup
# the components write and the rules that draw it come from one release.
css:
    #!/usr/bin/env bash
    set -euo pipefail
    manifest=$(cargo metadata --format-version 1 --locked | python3 -c 'import json, sys; print(next(p["manifest_path"] for p in json.load(sys.stdin)["packages"] if p["name"] == "koan-kit-web"))')
    ln -sfn "$(dirname "$manifest")" styles/kit
    tailwindcss --input styles/app.css --output assets/app.css --minify
    node styles/kit/kit-check.mjs templates src
```

```css
@import "tailwindcss" source(none);
@source "../templates";
@source "../src";
@import "./kit/theme.css";

/* The app's accent, in both schemes, each at least 4.5:1 on --surface. */
:root {
  --brand: #4fd6f0;
}

@media (prefers-color-scheme: light) {
  :root {
    --brand: #066f82;
  }
}
```

`styles/kit` is a symlink `mise run web:css` makes, so it is gitignored; the compiled stylesheet is committed, as §8 asks, so `cargo build` needs neither Node nor Tailwind. The components use the kit's own classes and no utilities, so the app's Tailwind needs to scan only the app's templates.

### Colours

Most apps override `--brand` alone, which keeps them recognisably one family. A site with an identity of its own overrides the neutrals too, after the import and in both schemes: `--bg`, `--surface`, `--rule`, `--hover`, `--ink`, `--strong` and `--muted`. Every control is drawn from them. Text in `--ink`, `--strong`, `--muted` and `--brand` should reach 4.5:1 on `--bg` and `--surface`. Under `prefers-contrast: more` the kit raises its palette to 7:1; a site that overrides a colour does so there too. `--ok`, `--warn` and `--bad` are the theme's statuses, the same in every app.

The browser's chrome takes its colour from the markup, so a site that overrides `--bg` gives `Head` the same two values: `kit::Head::new(css).grounds("#333333", "#ffffff")`.

### The page

askama resolves `{% extends %}` against the app's own templates, so an app keeps its base template and places the kit's parts in it:

```html
<!doctype html>
<html lang="en-GB">
<head>
  {{ kit::Head::new(self.css()).title(self.title()).datastar("/assets/datastar.js") }}
</head>
<body>
  {{ kit::SkipLink::new("skip to content", "main") }}
  <main id="main">{% block main %}{% endblock %}</main>
  <footer>{{ kit::Release::new("séanced", crate::VERSION, "https://github.com/radiosilence/seanced") }}</footer>
  {{ kit::Confirm::new("cancel") }}
  {{ kit::Flash::region() }}
</body>
</html>
```

Its view's module has `use koan_kit_web as kit;`. A title that comes from a block, so each page names itself, is the base template's own `<title>{% block title %}…{% endblock %}</title>` after `Head`, which writes none when it is given none. `Head` writes the charset, the viewport, both colour schemes with the browser's chrome in the kit's ground, the font's preload, the stylesheet, an import map and Datastar's script. The app routes the font beside its stylesheet, where the stylesheet asks for it:

```rust
.route("/assets/app.css", get(stylesheet))
.route("/assets/geist-mono.woff2", get(koan_kit_web::font::serve))
.route("/assets/datastar.js", get(askama_datastar::script::serve))
```

The Content Security Policy needs `img-src 'self' data:` for the checkbox's tick, `script-src 'self' 'unsafe-eval'` for Datastar, and an import map's `ImportMap::csp_source()` when the page has one.

## Components

A component is a value: built with its props, then rendered wherever askama renders a value, inline in a template or as a field of a view.

```html
{{ kit::Field::email("email", "email").required().hint("For sign-in only.").error(error) }}
{{ kit::Status::ok("connected") }}
{{ kit::Button::quiet("remove").bad().post(url).confirm("remove this album?", "remove") }}
{{ kit::icon::HEART.svg(15) }}
```

Every prop takes what a view holds, by value or by reference. askama hands a template's variables over by reference (`&String`, `&&String` from a loop, `&u64`, `&bool`, `&Option<String>`) and its literals and calls by value, and each prop converts from all of them, so a template never writes `*count` or `&name`. A prop that may be left out reads empty text as absent, so an `Option<String>` field passes as it is: `.error(error)`.

Text is escaped wherever it lands. Markup is a separate type, built from a component, a filter block's content or a rendered template (`kit::Markup::render(&view)`), and nothing converts a string into it, an `Html` included, so a person's text cannot be passed where markup goes.

| Component | What it draws |
|---|---|
| `Button` | Every action. Its weight is its constructor (`primary`, `bordered`, `standard`, `quiet`, `link`, `over` for a control laid over a picture); `bad`, `fill`, `icon`, `icon_only`, `toggles`, `compact`, `busy`, `disabled` qualify it; one action says what it does: `post`, `get`, `href`, `opens`, `closes`, `opens_menu`, `submit`; `sends` makes a request submit a form's fields, and `in_place` makes a link load its page in place |
| `Link` | A link in the page's look, which can load its page in place and mark the page shown |
| `Form` | A form's attributes for the app's own `<form>` (`post`, `get`, `plain`, `live`), and its submit |
| `Field` | A label, a control and a note under it, linked by `aria-describedby`: `text`, `password`, `email`, `url`, `number`, `select`, `textarea`, `custom`; `hint`, `error`, `warning`; `short` for a few digits, `submits` to send its form on change, `clearable` for a box that sends it as cleared |
| `Input`, `Select`, `Textarea` | The controls, alone or in a field; `inline` draws an input or a textarea as the text it holds, edited in place, and `heading` an input in the page heading's type |
| `Combo` | A control joined to the button it feeds |
| `Check`, `Toggle` | A box leading its words inline, alone (`bare`), or as a row of a list with a picture and a detail; a settings row with the box trailing. Each a checkbox or a radio |
| `FilterField` | What narrows a list as it is typed: the search glyph, the words and a mark that clears them, with no box |
| `Stepper`, `Slider` | A number between the buttons that step it; a value along a range, with how far what it moves through has arrived |
| `RepeatField` | Rows of one input, sent under one name, which the kit adds, removes and fills from a paste of several values |
| `Selection`, `SelectionCount`, `SelectionBar` | Rows to tick and act on together: a form whose select-all box, count and bar of actions (stuck to the window's foot while anything is ticked, an action for tagged rows only with `action_when`) follow its own boxes, and which refuses to send with none ticked |
| `Status`, `Meter`, `Spinner` | A state in a tone, in words (`neutral` for one settled but not verified); progress as a hairline, named for a screen reader; the ensō, for anything on its way |
| `Notice`, `Flash`, `Empty` | A message in place; one over the page; what stands where a list would be |
| `Toast`, `Toasts` | News of something the reader did not do, which goes by itself; where several stack, the page's `Flash` among them |
| `Drawer` | A panel along the trailing edge for what is waiting, opened by `Button::opens_drawer`, with the page beside it still in reach |
| `Sheet`, `Confirm` | A dialog opened through `commandfor`, kept above an on-screen keyboard, whose buttons stay in its head as the body scrolls beneath, and whose body can load as it opens; the page's one sheet for asking before a change |
| `Menu` | Actions in a popover, opened by `Button::opens_menu`, with headings and separators; `manual` for one the page's script fills and places |
| `Pill`, `Badge`, `Artwork` | A name in a collection, linked; a small fact set apart, or laid `over` a picture; a square picture over the ensō, which shows until it has loaded and where there is none; `smaller` and `sizes` give the browser a second file to take where that is enough |
| `Strip` | One row of square tiles, scrolled sideways out to both edges of the page, with arrows in its heading for a pointer |
| `Viewer`, `Slide` | Pictures whole over the page, one at a time, each with its credit under it; turned by a swipe, the arrow keys or its buttons |
| `Stars` | A score out of a few, in halves, read out as the score |
| `Choices` | A scrolling list of rows to choose from, each a button, a link or a ticked choice across the whole row, keeping its case |
| `Pairs`, `List`, `Disclosure`, `CopyField` | Labels and values, optional or from a template's loops, and `stacked` for long labels; values someone else chose, each behind a marker; a summary, words or markup, that opens or loads; a value to copy, with a word or a glyph and what it is for, and `grows` to take its row's or column's room |
| `Card` | One thing on a panel of its own, such as a download or a peer: its title, a status or a count at the far end, a line about it, and a mark along its edge when it wants a person or is the one in use; `heading` makes the title one of the page's headings |
| `Time` | An instant, drawn in UTC and rewritten in the reader's zone: a date, a time, a clock or how long ago; or a counter of the time spent since it or left until it, stepping each second against the server's clock |
| `Transfer`, `Units`, `size`, `rate` | Bytes on their way: a meter and a line of bytes done, rate and time left, moved from the rate between the server's readings and stopped at the total, at a rate of nought or two report intervals past the reading; timed from when the page received it, so the reader's clock does not matter. Its meter never runs back between readings while it moves. Moved by one script per page, which `server_clock()` on the `<body>` installs; a page's script can feed one too, by setting its `data-bytes`, `data-total`, `data-rate` and `data-at`. `size` and `rate` write sizes and rates in the same words, in steps of 1024; `Transfer::units(Units::Decimal)` and `Units::size` count in 1000s, for a page whose other sizes do |
| `Tabs`, `Tab` | A row of addresses, each with a count, actions, a tone and a busy state, its words cut short when long (`truncates`); wrapped, or scrolled sideways (`scrolls`) for a navigation of more tabs than fit, the current one in sight |
| `Head`, `ImportMap`, `SkipLink`, `TopBar`, `Wordmark`, `Footer`, `Release` | The page around the content; the wordmark alone for a page without the bar |
| `Wash` | The page's picture blurred to colour, drifting behind everything; see [the wash](#the-wash) |
| `scrolls_into_view()` | The attribute that brings a region the server draws into view as it arrives |
| `server_clock()` | What a page's `<body>` carries once: the script that puts its times in the reader's zone, the one that moves transfers, and the server's clock for counters |
| `icon::*` | The kōan icon set, `kit::icon::HEART.svg(15)`. In a button or a link a glyph answers the press with a motion that says what its verb does, and a toggle's two turn into each other (`motion.css`); neither needs script |

The common props, on every component: `id`, `class` for the app's own layout utilities, `italic` for words set apart without a louder tone, `data`, `attr`, and `datastar` for a Datastar attribute the kit does not write. Every component also has `html` and `patch`, so a handler answers with one: `events([kit::Flash::ok("Saved.").patch().into()])`.

Containers whose markup is one element and a class stay classes: `panel`, `rows` (`rows tight` for a dense listing), `dense`, `code`, `codes` (one-time codes to keep, selected whole), `qr` (a QR code's `<svg>`, dark on white in either scheme), `skeleton`, `prose` (Markdown rendered to HTML), `controls` (a row of controls as tall as the tallest) `compact` (every control inside at the compact size), `section-title` (the heading of a section of a page) and `frost` (the ground of a fixed or sticky bar the page scrolls under, tinted and blurred, `frost foot` along the window's foot; it stays within the bar whatever its position).

### The wash

`kit::Wash::new()`, once, straight inside `<body>`, draws a picture's colours behind the page. The server makes them: `wash::Field` (the crate's `wash` feature) reduces a picture's pixels, a thumbnail's being enough, to 768 bytes worth keeping beside the picture's other facts, and draws from those the small PNG the page shows, with the colours already held where the theme's text reads over them in each scheme. The compositor magnifies and drifts it, so it costs no layout or paint.

- **A page with one picture** needs no script: `Wash::new().picture(url, field.data_url(level))`.
- **A page whose picture changes** loads the kit's script, `Head::wash("/assets/wash.js")`, routed to `koan_kit_web::wash::serve`. `data-wash="<url>"` on an element names the wash of the page's picture, or of an open dialog's; `data-wash-item="<url>"` on each picture in a listing names its own, and the one a third of the way down the window leads as the page scrolls. Each address serves `Field::png`. Pictures dissolve into each other, and a change part-way through another carries on from what is on screen.
- **`Level`** is how much colour: `Record`, kōan's, for pages of text, or `Bright`, for an app whose pages are pictures. Draw the pictures for the level the `Wash` has. `Bright` moves `--muted`, `--brand`, `--ok`, `--bad` and `--warn` away from the ground where they would fall short over it; an app with an accent of its own gives it a value that reads there.

It stands still under reduced motion or with the `still` class, is fainter with more contrast asked for, and is gone with less transparency.

### The compact size

A form's fields are drawn large enough to type in on a phone. A control in a row or a toolbar, such as a filter above a list or a value beside the action that uses it, takes the compact size: `meta` type and tight padding. `.compact()` sets it on one control, and a `compact` class on any element sets it for every control inside, so an app never restyles a field by hand. Fields, selects and every button but a link are one height at each size, `--control-height` (40px) and `--control-height-compact` (28px) with the border, whatever type each sets, so any row of controls lines up; a button whose label wraps grows to hold it.

### Children

A component with a slot takes its content as a prop, or from the template that places it, through the `wrap` filter. askama renders the block, escaping its values as everywhere, and hands it over marked safe:

```html
{% filter kit::wrap(kit::Sheet::new("add", "add a download").close("close")) %}
  {% let form = kit::Form::post("/downloads") %}
  <form {{ form.attrs() }} class="grid gap-4">
    {{ kit::Field::url("link", "link").required() }}
    {{ form.submit(kit::Button::primary("add")) }}
  </form>
{% endfilter %}
```

`Sheet`, `Drawer`, `Toasts`, `Menu`, `TopBar`, `Disclosure`, `Notice`, `Empty`, `Pairs`, `List`, `Choices`, `Check`, `Toggle`, `Link` and `Field::custom` have a slot. A disclosure given no words has its summary from a block that opens with its own `<summary>`, and a pairs block holds `<dt>` and `<dd>` rows built with loops.

The block is written where the component has it, straight on to the page, so a part of an askamastar page can be inside one and still be sent by itself. Where a component has to look at its content first, the block is drawn before it: a `Sheet` for what takes the focus, a `List` or `Choices` for whether it is empty, and a `Disclosure` for its summary.

### Datastar

Every expression a component writes is the kit's own constant. A URL, a question or an id goes in a `data-*` attribute, escaped, and the expression reads it with `el.dataset`, so nothing a person typed reaches script (§8). Names an app gives, a signal to bind or an expression through `.datastar()`, are `&'static str`: by convention the program's own text.

- **Busy while its request runs.** A control that sends a request is busy, spinning and ignoring a press for exactly as long as its own request runs. It is `aria-disabled` and not `disabled`, so it keeps the focus of somebody who pressed it with a key. It is busy by a signal named by what the control is, so a fragment drawn twice is the same markup; two controls alike in every part are told apart by an `id`. Controls given one `busy_key` are a group: while any of their requests runs, all of them ignore a press and only the one pressed spins, and a `Status::busy_with` the same key turns.
- **A form something else sends.** A `<form>` with `aria-busy="true"` shows its submit as busy, or the one with the focus where several stand side by side. A framework that sends forms itself, as askamastar does, sets the attribute and needs nothing else from the kit.
- **Several actions on one form.** `Button::post(url).sends(form_id)` submits that form's fields to its own URL, busy by itself. It is the form's submit, so Enter presses the first, and the form is checked before anything goes.
- **A link something else follows.** askamastar sets `aria-busy="true"` on the link that was pressed until its page is there. In a `TopBar`, or in anything with the class `waits`, such a link fades with the ensō over it once that has taken a quarter of a second, without moving anything: over its middle, or over the start of its words where it is as wide as a row. A link that centres its words at any width, as a tab bar's do, sets `--busy-at: 50%`. Give `waits` to the main navigation, and to other links to what can be slow, such as a whole library. Any other link shows only that it is pressed, since a wait that is drawn and gone again makes a quick page look slower.
- **Links that load in place.** `.in_place()` on a `Link`, or on a `Button` with `href`, reads the page with `@get` on a plain click, busy while it loads, with the address and history following it; a modified or middle click, or a page without script, follows the real `href`.
- **Navigation in place.** `Navigation`, placed once in the shell, loads every link inside an element marked `data-kit-in-place` in place with one listener for the page, and Back and Forward with them, so a page holding a player keeps playing. `Tabs` are links that can load in place, each with a count and actions; `Link::to(href)` is a card holding a `wrap` block.
- **Requests that fail.** `Flash::region().failed(words).unreachable(words).sign_in(path)` says an error answer, whose body Datastar drops, and a lost connection over the page, and sends a 401 to the sign-in page. An askamastar page where nothing answers a link says the same words and stays as it is. Where askamastar passes on what the answer said, that is what is shown, and so is what an action says that it did.
- **Waits.** `Field::loads(url)` stands as a skeleton until its settled self arrives; `Cover::with(key)` fades a region and makes it inert while a busy group runs.
- **Forms.** A `Form` keeps its real `method` and `action`, so a submit made before Datastar loads stays off the query string; `require_datastar_on_post` refuses that submit, which is how it should fail. A form that must work without script, such as sign-in or consent, is `Form::plain`, posting to a route outside that layer which checks the request's origin itself. Fields placed with `form.field(…)` build their ids on the form's, so a form repeated per row needs an id on the form alone. On an askamastar page, write the action's own form instead, `<form{{ Save::at().form() }}>`, with the kit's fields and a `Button::submit` in it: askamastar keeps what is being typed only in a form that it knows for an action's.
- **Asking first.** `Button::confirm(question, yes)` and `Button::preview(url, question, yes)` ask in the page's one `Confirm`, so a list of a thousand rows carries no thousand dialogs. Opening it empties what it last held and disables yes until this button's question, or this button's preview, is in place; each opening cancels the last one's preview request, so a late answer cannot land under another question. A preview's handler answers `events(kit::Confirm::preview(plan))`. The sheet stays open while yes's request runs, busy, and the action's handler closes it with `kit::Confirm::close()`, so a failure is seen where it happened, through `kit::Confirm::error`, in words or markup. An askamastar action answers as it would any other form, and the sheet closes or shows why not by itself. So does a `Sheet` whose own action was pressed, which another handler answers with `Sheet::dismiss` or `Sheet::error`. Once closed that way, the button that asked hears `kit-confirmed`, for the page's own script. The form that the question sent is then reset, as a `Sheet`'s is, so the handler of a form that edits something and stays on the page draws it again with what was saved. A handler whose change removed the page answers `kit::Confirm::go("/")`. A button that `sends` a form asks once the form is valid, and yes posts its fields, so a form that asks first keeps Enter and `required`.
- **News.** Place `kit::Toasts::new()` once in the shell, with the `Flash` region in its block. A handler or a stream adds a `Toast` with `.show()`. A page that is drawn again as things change draws the toasts of the last few seconds itself: one that was dismissed is hidden rather than removed, so it stays so until the server takes it away. An open `Drawer` raises the region above itself; a `Flash` region that is not in one is under the drawer, which on a phone is out of sight.
- **Flashes from the page's script.** A `kit-flash` event on `window` raises one in the page's region, its detail the props a handler would give (`message`, `bad`, `href`, `link`, `stays`), set as text.
- **Signals named by the app** stay the program's own text: `.datastar()` and `.bind()` take `&'static str`, so a name built at run time, such as one per row, is written in the template by hand. A value that differs per row goes in a `data-*` attribute instead, read with `el.dataset`.

## Use, without Rust

```css
@import "tailwindcss" source(none);
@import "@radiosilence/koan-kit-web";
```

Plain elements come out in the theme, and the classes the components use give the rest: the button weights, `field`, `combo`, `check`, `toggle`, `panel`, `notice`, `status`, `meter`, `spinner`, `pairs`, `list`, `prose`, `empty`, `qr`, `codes`, `tabs` and `tab`, `card`, `cover`, `skeleton`, `sheet` and its parts, `copy`, `repeat`, `topbar`, `frost`, `menu`, `filter`, `stepper`, `pill`, `badge`, `choices`, `artwork`, `section-title`, `footer`, `actions`, `controls`, `compact`, `skip`. A static site with markup of its own imports `@radiosilence/koan-kit-web/tokens.css` for the tokens alone. The package is published to GitHub Packages, so installing it needs a token with `read:packages`.

Tailwind's palette, radii, shadows, blurs and type sizes are removed (the one blur is the kit's own `frost`): `rounded-lg`, `shadow-xl`, `text-sm` and `bg-red-500` compile to nothing. What that cannot reach, such as `rounded-full` and arbitrary values, kit-check reports.

## kit-check

```sh
node kit-check.mjs templates src
```

Reports classes outside the look in templates and in code that writes markup: rounded corners, shadows, rings, blur, gradients, Tailwind's palette and type sizes, arbitrary colours, and `style=` attributes, which the CSP blocks. A deliberate exception carries `kit: raw` and its reason on the line or the line above.

## The storybook

The pages under `storybook/` are generated from the components, so [kit.koan.rocks/web/](https://kit.koan.rocks/web/) shows the markup apps receive. Each component has every state, the call that draws it, its markup and its contract: the pieces of the shell it relies on, the requests it makes and what a handler answers, its constructors and props, and what it panics on.

```sh
cargo run -p koan-kit-web --example storybook --features storybook              # writes storybook/
mise run storybook                                                              # compiles its stylesheet
cargo run -p koan-kit-web --example storybook --features storybook -- --serve   # serves it live, with Datastar
```

Constructors, props and panics are read from the source and its doc comments, so a doc comment is the reference: write it for someone who has only the page. What a component relies on and asks for is stated in `src/storybook/stories.rs`, and the tests fail when its markup relies on something else, when it names a prop that does not exist, or when a component has no example.

The written pages are static, since a static site ships no Datastar; served, the same pages talk to stub handlers, so a busy button, a question, a preview and a live search can be tried. A test fails when a written page is stale, and another renders every component and fails on a class `kit.css` has no rule for.

`storybook::Book` is what the pages are drawn from. koan.rocks fills another with koan-kit's components (`site/src/kit.rs`), so a change to the templates changes both. `COUNTERPARTS` in `src/storybook/arrangement.rs` pairs the components the two kits share.

## Adding to the kit

A look an app needs and the kit lacks is added here, not in the app, once a second app needs it or it is a control the specification describes. A component that writes markup two apps repeat is added to the crate the same way. Each gets a place in the storybook in each of its states.

## Release

The crate and the npm package carry one version, in `Cargo.toml` and `package.json`, which a test and the workflow check. A push to main that changes it publishes both, from `.github/workflows/koan-kit-web.yml`. Its notes are its section of `CHANGELOG.md`; it is not tagged, since koan's own `v*` tags would collide. The kit is released on its own, not with koan; koan uses it from the tree, and its release refuses to go out while the kit has changed since its version last moved, since the published koan-server names the kit by version.

Until 0.2.9 it was `@radiosilence/theme`, in radiosilence/theme, which keeps its history.

## Licence

MIT (`LICENSE`), with Geist Mono under the SIL Open Font License (`OFL.txt`).
