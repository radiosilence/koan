# koan-server

Modules are described in their own `//!` docs and in `ARCHITECTURE.md`; the web UI in `docs/design/web-ui.md`.

- `rusqlite` blocks: resolvers and handlers do database and HTTP work through the offload helpers (`with_db`, `blocking`), and parent to child edges go through dataloaders.
- The server-side player is a headless one; a user's devices are reached through `clients/` and `LinkCommand`.
- A change to the protocol updates `docs/reference/protocol/` (see the root `CLAUDE.md`).

## Assets

- **`styles/`**: Tailwind sources for `assets/ui.css` and `assets/share.css`, built on the kōan kit for web, imported from `koan-kit-web/` in the tree, the same kit koan-server renders components and icons from. The kit gives the element defaults and the controls (button weights, `field`, `panel`, `notice`, `status`, `meter`, `slider`, `menu`, `pill`, `artwork`, `sheet`, `qr`, `codes`); a look two apps need is added there, not here; the templates add layout utilities; these files hold only koan's own: the shell's layout variables, the track lists, the rules for classes the player's script toggles (`playing`, `missing`), and the few layouts several pages share (`tiles`, `hero`, `browse`). Quote every `class` attribute: Tailwind does not read an unquoted one. Run `mise run web:css` after changing either; the compiled files are committed because the crate embeds them, and its `kit-check` fails on classes outside the kit
- **`scripts/`**: TypeScript sources for the web UI's `ui.js` and `player.js` and the share page's `share.js`. `build.rs` strips their types with oxc into `OUT_DIR`, which the crate embeds, so nothing compiled is committed and `cargo build` needs no JavaScript toolchain; `mise run web:typecheck` typechecks them with `tsc`. Erasable syntax only: no enums, namespaces or parameter properties. ES modules: `ui.ts` and `share.ts` import the `Player` class from `koan/player`, which each page's import map names at the player's versioned URL, and the CSP allows the map by its hash (the web UI's `kit::ImportMap`, the share page's `share::ImportMap`). `koan.d.ts` declares only browser APIs TypeScript's DOM types lack. No type assertions: JSON from outside is parsed with Zod, imported as `zod/mini` through the import map from `assets/zod.js`, which `mise run web:zod` bundles from `../vendor/zod.ts` (only what the scripts use; tsconfig resolves `zod/mini` there too, so anything else fails the typecheck)
- **`templates/`**: askama templates for the web UI and share page: `frame.html` and `frame/` what every page has around it, one directory per page named as its file in `src/ui/routes/` is (`page.html`, and `-<part>.html` for what is sent alone), `parts/` what several pages draw. Everything is escaped: a view writes another as `{{ part }}`, never with `|safe`

## Web UI rules

The web UI is built on askamastar, as séanced is; `docs/design/web-ui.md` describes koan's. New code follows these rules, and code a change touches is brought to them:

- **An address is a struct** under `#[get]` or `#[post]`, beside the page or the handler that has it, and nothing else spells it. It is in the file of `src/ui/routes/` named for it, from which `sdo` writes the router (`mise run web:dev`, or `sdo routes`; never edit `routes.rs`). The folder says who may ask: `_signed-in/`, its `_shell/_admin/`, or `_outside/`.
- **A page is a file** named for its address, with a template directory of the same name. Its actions are handlers in the same file, or in files beside it whose names begin with `-`.
- **Reading blocks, drawing does not.** `Cx::read` and `Cx::act` run on the threads that may block and give back plain data; the view is drawn from it outside, where its address and the server's path are known.
- **Markup only from templates and koan-kit-web components.** Every view is a struct under `#[view]` with a file. Nothing builds markup with `format!`, calls `Html::trusted` or writes `|safe`, and there are no string-building helpers: a wrapper is a template, or a kit component with a slot.
- **Every control, status, notice, flash, empty state, disclosure and confirmation comes from the kit**, and templates add layout utilities only. What the kit lacks goes into the kit (#2365), not into a page.
- **Ids only on what is sent alone**: a part, a section that an action answers with, a row of a list. Controls repeated across a page that change together are found by a `data-` key.
- **Datastar expressions are constants.** A value that differs per row goes in an escaped `data-*` attribute that the expression reads through `el.dataset`.
- **What the player's script fills is left alone**: it says `data-ignore-morph`, and is the same on every page. What an action put on a live page and the server does not remember, such as a share link, is in an `askamastar::keep`, since a page whose connection was cut is sent whole if anything on it has changed. A script sets nothing on `<html>` or `<body>`, which goes with the next page.
- **What changes on its own is a `Part`** that follows a `live::Topic`, and drawing it starts no work. It is loaded without its page, so one only an admin may see asks `Cx::admin` in its own `load`. What writes rings its own signal and knows of no page; `live::tell` says what it was about.
- **An action redirects, goes `Back`, or answers with the section it changed**, and a failure is `cx::Failed`. What is shown once (a key, a code, an invite) is in the answer and in no address.
- **A page outside the shell is a handler's answer**, not a `Page`, so that none is put in the place of one.
- **The escaping guard**: a test requests every page (whole, in place and as a stream) with every field a person or a server controls filled with markup-shaped text, and checks the answers with `askama_datastar::escaping::Guard`. A new page or field joins it. On séanced a string-built helper once escaped every page in production, and this test is what catches that class of mistake.
