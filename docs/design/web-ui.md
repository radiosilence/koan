# The web UI

koan-server's web UI (`crates/koan-server/src/ui.rs` and `src/ui/`) is a
server-rendered application on
[askamastar](https://github.com/radiosilence/askamastar): askama templates and
the components of [koan-kit-web](koan-theme.md), kept up to date in the page by
[Datastar](https://data-star.dev). askamastar's own documentation says how
addresses, pages, parts and actions work; this document is what kōan does with
them.

What kōan adds is a player. Music plays in the browser, from
`/ui/stream/{id}`, and the queue lives there too, kept in local storage. A
document that loaded whole would stop the music, so following a link or
answering a form puts what it leads to in the place of the page shown, and what
the player's script fills is left alone.

## Layout

```
src/ui.rs                  UiState, the gate, and what stands around the router
src/ui/cx.rs               what a page or an action is asked with, and how it reads the library
src/ui/frame.rs            what every page has around it: the nav, the transport bar
src/ui/routes/             what answers at each address, in the file named for it
src/ui/routes.rs           the router, which `sdo` writes from those files
src/ui/parts/              what several pages draw: track row, tile, credit, heart, toolbar, shelf
src/ui/live.rs             what changes on its own, and telling the pages that show it
src/ui/oauth.rs            the OAuth authorization server's protocol, no pages
src/ui/tests/              tests of the pages through the router
src/ui/fixture.rs          tests: a throwaway library, accounts and the router
src/ui/escaping.rs         tests: the escaping guard
src/ui/cost.rs             tests: what opening a page asks of the database
templates/frame.html, templates/frame/     the document and what is around a page
templates/_signed-in/, templates/_outside/ each page, in the folder named as its file is
templates/parts/                           the shared parts
scripts/ui.ts, scripts/player.ts           the player
scripts/passkey.ts                         passkeys and security keys
```

The files of `routes/` have TanStack Router's names, by askamastar's
convention. `$id` is a parameter. A file whose name begins with `-` is part of
the page whose folder it is in, as Account's API keys are
(`account/-keys.rs`). A folder whose name begins with `_` is in no address: its
own file has a `layer` that goes around every route in it, which is how who may
ask is decided.

| Folder | Who may ask, and what is added |
|---|---|
| `_signed-in/` | An account the gate lets in |
| `_signed-in/_shell/` | The same; not stored, and under the pages' policy |
| `_signed-in/_shell/_admin/` | An admin alone |
| `_outside/` | Anyone; a POST only from this site; not stored, and under the pages' policy |
| `_outside/_approvals/` | The same, and an account the gate lets in |

`sdo routes` lists every address with its file, and so with who may ask for it.
`mise run web:dev` rewrites the router as files change, and CI refuses one that
is not what the files say.

## Routes and addresses

An address is a struct under `#[get]` or `#[post]`, beside the page or the
handler that has it, and is written only by that struct's `at`. A route added in
`_admin/` is refused to everyone but an admin by where it is, and one in
`_signed-in/` to whoever is not signed in. A script formats no address: a track
row carries those of its audio, record and properties in `data-` attributes, and
the player reads them.

The player tells a track that did not come from one that cannot be played. Where
the server does not answer, as while it restarts, the player stays at the track
and the moment it had got to, says so in the transport bar, and goes on once the
server is back. A proxy may answer in the server's place meanwhile, so what the
player asks for is its own script. A track that the server has not got, or that
the browser cannot play, is passed over, and a queue that ends with such tracks
stays at the first of them.

A server can be at a path of its host, `https://host/koan`. The routes are put
there with askamastar's `under`, which writes the path in front of every
address. A proxy may pass the path on or take it off, and `base::edge` puts it
back on a request that lacks it. An app's server has no web UI, and keeps its
routes at the root.

## Pages

A page's `Cx` is the server and the account that the gate let in. `Cx::read`
reads the library on the threads that may block and answers with plain data;
the page is drawn from it afterwards, since only then is it known at which
address and under which path it is. What cannot be shown is a `Refusal` (not
found, or the library unavailable), drawn in the page's place with its status.

Pages extend `frame.html`. Three things in it are not the page's:

- The transport bar, the track menu and the wash behind the page say
  `data-ignore-morph`. The player's script fills them, and they are the same on
  every page.
- `#kept` holds a question being asked and what was last said, which only the
  browser knows.
- A class or an attribute that a script sets on `<html>` or `<body>` goes with
  the next page, so the scripts set none.

A list that can be thousands long, as Albums, Artists and a playlist are, is
whole on its page. It opens on the first 72, and the rest follows by itself in
pieces of 24 (askamastar's `rest`, `parts/pieces.rs`). A phone given five
thousand tiles at once lays them out for a second or more and hears no tap
meanwhile, so the pieces are put in between frames, and the browser passes over
those that are out of sight (`.in-pieces`). What it passes over needs a height
before it is laid out, and the stylesheet works out the right one from the width
of the list, for the place that somebody comes back to. The link to the whole
list carries a version, made of what the list is drawn from, by which an open
page learns that it has to ask again. Whatever else orders or narrows a list has
to be in its version, as the plays are, or in its address, as the seed of a
random order is. A list with a piece in it that is not a
multiple of its columns has a hole, so a grid of covers has 2, 3, 4, 6, 8 or 12.

What is drawn in a tile is drawn thousands of times, so it has no Datastar
attribute of its own: one listener for the page hears of every cover that
fails, and one of every heart that is pressed. Both are on the document. An
iPhone highlights the nearest element that hears a click, which has to be the
row that was tapped. A piece is kept while its page is left, so a cover that
failed in one is asked for again as it is put back, or once the connection is. A rule of a stylesheet that asks of any element whether it is the last
(`space-y`, `divide-y`, `last:`) has WebKit work out the style of the whole page
at every patch, so such a rule names its element.

A playlist that is played before all of it is there says where the rest of its
tracks are, for the player to queue all of it. The queue's own list is asked for
in parts by the script, which holds the queue. Tracks and History are in pages
instead. A cover comes in two files, and a phone is told of less width than it draws, so that it takes the
smaller (`parts/covers.rs`).

A live page whose connection was cut, as by a hidden tab, is sent whole if
anything on it has changed since. So what an action put on it and the server does
not remember is kept as well: the share link on an album's and an artist's page
is in `#shared`.

## The queue

The queue lives in the browser, but its rows come from the server, from the
same template as every other list's (`parts/track.html`). The queue page's list
names the queue it was drawn for (`data-drawn`). Whenever the player's queue
differs, the script raises `koan-queue` with the tracks' ids, and a form posts
them to `/queue/rows`, which answers with the list. A track gone from the
library draws no row, and the rest keep their places in the queue.

## What is live

A part of a page that changes on its own is an askamastar `Part`: it is read,
drawn and sent again without the page around it. It follows a `live::Topic`:
the scan, what the library counts, the covers kept, or what was gathered on one
artist or album. History follows one as a page, what its account has played, so
that a play shows as it is recorded. What writes those tells no page. It rings a
signal (the job registry's, the cover cache's, the gathered store's, the play
histories'), and `live::tell` says what each was about: no more than once a
second for the counts and what is gathered, and once in five for the covers,
whose directory is listed to say what it holds.

What was gathered is followed only until every source has answered. A page that
follows something is loaded again every minute as its stream connects, however
little there is to come.

A page that follows nothing has no stream. Hearts and playlists are drawn as
they were when the page was loaded: to follow them, every page that has a heart
would need a stream. Drawing a part starts no work: a scan is started by the
Rescan action, and a warm by the cover cache.

A part is loaded without its page, so one that only an admin may see asks that
in its own `load` (`Cx::admin`).

## Actions

An action answers with what a browser without scripts can follow as well: a
redirect, or `Back` to the page it was posted from, which is then drawn as it
is now. `said` adds a line for the kit's `Flash`. An action that fails answers
with `cx::Failed`, a status and words, which the `Flash` shows, or the
`Confirm` that asked for it.

What is shown once and may be in no address is the answer itself: a key or an
app password just made, recovery codes, an invite, the secret of an
authenticator app. The handler answers with the view of that section, which
takes the place of the one on the page. A form in such an answer keeps what was
typed, unless it posts something else than before, so the forms that make one
thing after another post what was made last beside it.

An action beside something shown once answers with what it changed and no more,
since `Back` would draw the page without it: deleting an account leaves an open
invite, and revoking a key leaves one just made. Where it is the account or the
key shown that goes, the answer has an empty element in its place.

## On a phone

The transport and the tabs are fixed at the foot of the screen. Safari's own bar
is under them: it shrinks as the page is scrolled and grows back when another
page opens. On an iPhone held upright the foot is therefore placed from the top
(`--foot` in `styles/ui.css`), above the bar at its full height, and does not
follow it down. Tabs that did would be pressed where Safari's reload button or
tab overview is a moment later. The cost is an empty strip under the tabs while
the bar is small: 40 points with Safari's compact tabs and about 100 with its
others. The page itself still scrolls, so that the bar shrinks, a pull refreshes
and going back finds the place it was left at.

`assets/koan.webmanifest` makes the whole interface one app when it is opened
from a Home Screen icon. Without it iOS takes the page the icon was made from to
be the app, and shows Safari's bars around every other.

No test here drives Safari. After a change to the foot, press each tab twice in
the same place on a scrolled page, on an iPhone or in the simulator, with each of
Safari's three tab layouts and from a Home Screen icon: the second press opens
the page again and never reaches Safari.

## Signing in

The gate is a layer. It accepts a valid access cookie, sends a browser without
one to resume its session, and refuses everything else with a 401. `ui.ts`
wraps `fetch`, so a request of the page's own that is refused so renews the
session and is asked again. A renewal the server refuses reloads the page into
the sign-in form. One that a server on its way back does not answer, or a proxy
answers for with an error of its own, fails the request and leaves the page as
it is: a reload then would put the proxy's error in its place, with no menu to
leave it by.

The pages outside the shell (sign-in, its second step, setup, pairing a device,
OAuth's consent) are documents that their handlers answer with, and not pages
of askamastar's: none is ever put in the place of a page, and their forms need
no script. The layer of `routes/_outside.rs` is around all that they post, and
refuses what no page of this site is known to have sent. A browser names the
sender in `Sec-Fetch-Site` or `Origin`; a request with neither is refused too,
where askamastar's own check lets it through.

## Markup

Every view is a struct under `#[view]` with a file under `templates/`. A view
writes another as `{{ part }}`, which is markup, and every other value is
escaped. Nothing builds markup with `format!`, nothing calls `Html::trusted`
outside the kit, and no template writes `|safe`. Every control, status, notice,
flash, empty state, disclosure, QR code and confirmation is a kit component;
templates add layout utilities only. The few layouts several pages share are
classes of kōan's own stylesheet (`tiles`, `hero`, `tracks`).

Datastar expressions are constants. A per-row value goes in an escaped `data-*`
attribute that the expression reads through `el.dataset`.

An `id` is on what is sent alone, a part, a section that an action answers
with, or a row of a list, and on nothing else. A repeated control that changes
everywhere at once, a heart, is found by its `data-fav` key.

## The escaping guard

`ui::escaping` fills every field a person or a remote server controls (tags,
playlist names, account and key names) with markup-shaped text and requests
every page whole, in place and as a stream, the answers of the actions that
draw what was typed, and the pages outside the shell, through the router,
signed in. `askama_datastar::escaping::Guard`, told the templates' and the
kit's element names, finds markup of the templates' own escaped, text escaped
twice, or text left as markup; the test also fails on an id written twice in
one answer. A new page or field that a person controls belongs in it.

## What a page costs

`ui::cost` counts the statements that opening Albums, an album and an artist
asks of the database, its stream included. A page is loaded once as it opens:
the stream goes on from what was loaded to show it.
