# The desktop app

kōan's desktop app runs on macOS and Linux. It is drawn with GPUI and links the same engine the native apps do, so it plays bit-perfect through CoreAudio on a Mac and through ALSA, PipeWire or PulseAudio on Linux. Windows is waiting on the engine building there ([#1600](https://github.com/radiosilence/koan/issues/1600)).

## Installing

Each release carries a DMG for macOS 26 or later on Apple silicon, and an AppImage and a `.deb` for Linux on x86-64 and ARM64, which need glibc 2.35 or later (Ubuntu 22.04, Debian 12 and their successors). It draws on X11 or Wayland, whichever the session runs, through Vulkan. The `.deb` names the libraries it needs; the AppImage carries none of them and takes them from the system: libxkbcommon and its X11 part, libxcb, Wayland's client library, fontconfig and a Vulkan driver, which every desktop installation has (`libxkbcommon-x11-0 libxcb1 libwayland-client0 libfontconfig1 libvulkan1` on Debian and Ubuntu, for a minimal one). On a Mac it is `Koan.dmg`, and installs as `kōan.app`.

## Setting up

A first launch with nothing set up (no folders, no server, not sharing) opens a guide in a window of its own. It says what kōan is, then asks where the music is. Music on this computer goes on to adding its folders and whether to share them with your phone and other devices, which makes an account for them as Settings → Server does. Sharing adds a checklist for reaching this computer away from home through Tailscale: whether it is installed, whether it is running and signed in, and whether invites send phones through it. Where NetBird is connected and Tailscale is not running, the checklist is NetBird's, unless invites were set to go through Tailscale. A server goes on to signing in, or pasting an invite. Both end with playback and the keys worth learning first. What it sets is what Settings shows, and it can be left at any step.

It opens by itself only until it has been seen, which kōan records in the state directory (see below), so an install set up some other way never shows it. Settings → Library → Set Up kōan… and the kōan menu open it again.

Reset to Defaults…, beside it, puts kōan back as it was first opened: it stops sharing, signs out of the server (forgetting its library here, with the account's favourites, history and playlists on this device), forgets the tracks of every folder, and puts every setting back to its default, then opens the guide. The question lists which of those apply. `config.toml` is kept beside itself as `config.toml.bak` (`.bak.1` and on after that, never overwritten), less any password or key written into it by hand; `config.local.toml`, which holds passwords and keys, is emptied. Both are emptied in place, so a `config.toml` linked into a dotfiles repository stays a link, and the question says when it is one, since emptying it empties the file there. The output kōan is playing through, and whether it is muted, stay as they are until it next opens one, and kōan no longer opens at login. Your music files are never touched.

## Updates

Installed from the DMG or the Homebrew cask, or run as an AppImage, the app keeps itself up to date: it checks GitHub for a newer release at launch and once a day, downloads it, checks it against the digest GitHub publishes (and on a Mac against the Developer ID the running app is signed with), and installs it when kōan quits. Once one is downloaded, kōan asks whether to restart into it now; declined, it is installed at the next quit. Settings → General → Updates turns this off, checks now, and restarts into a downloaded version; kōan → Check for Updates… checks too. The first launch of a newer version says so at the foot of the sidebar, and if an update could not be put in place, the next launch says why.

"Get builds from main" there follows each change to kōan once its checks pass, ahead of the releases, the way TestFlight testers get the phone app. It is the same app in the same place; the version under the box says which build is running (`0.79.1-main.412` is a build from main). Turned off again, nothing is installed by itself: the build stays until a release is newer than it, and where it is ahead of the latest release the section offers **Go back to** that release.

A newer build may change the library's database in ways an older one cannot read. So as kōan quits to move from a release to a build from main, it keeps a copy of the library, and if it cannot, the build is not installed. Going back puts that copy in place only if that release cannot read the library as it is; otherwise the library stays as it is and nothing in it is lost. When the copy is put back, what changed in the library since (plays, favourites, playlists, scans) goes with the newer one, which is kept as `library-main.db` in the desktop app's own directory (`~/Library/Application Support/koan/default`, or `~/.local/state/koan/default` on Linux). Two things stop it, and leave the build from main running:

- Another kōan has the library open: the terminal UI, the command line or a server on this computer. Quit it first. If those are builds from main too, replace them with the release's before opening them again, since a newer one migrates the library as soon as it opens it.
- There is no copy, because the build from main was installed by hand, or by a version of kōan that kept none. The next release that passes the build updates it as usual.

On a Mac the app has to be moved to Applications (or any folder you can write to) in Finder first: a copy opened from the disk image or from where it was downloaded runs read-only (Gatekeeper's App Translocation), so it cannot replace itself, and Settings → General → Updates says to move it. A copy `apt` installed, or one in a folder kōan cannot write to, is only told that a new version is out, with a link to its release notes; the new `.deb`, or a copy of the app in a folder kōan can write to, updates it. The cask declares `auto_updates`, so `brew upgrade` leaves the app to update itself; where `/Applications` is not writable for you, the app cannot, and `brew upgrade --cask radiosilence/tap/koan-app` (or `brew upgrade --greedy`) updates it. Once the app has replaced itself, `brew list` and `brew info` still show the version the cask installed, as they do for every cask that updates itself, and `brew upgrade --greedy` reinstalls it at the latest. See [`[updates]`](../reference/configuration.md#updates).

If something else replaces the Mac app while it is open (`mise`, or a new copy dragged into Applications), macOS stops letting the running kōan onto the local network, so it can no longer control a network speaker, which plays on. kōan notices the replacement and offers a restart, which opens the new copy and goes back to the speaker and the place in the track. Declined, the restart stays in Settings → General → Updates, and in the output menu once macOS has cut kōan off. An update kōan had downloaded itself is dropped, since it may be older than what is now installed.

## Beside the other apps

The desktop app is this computer to the server and the network: named after it (`studio`), with the computer's device id, saved session and the devices it knows. The terminal UI on the same library is a device of its own, `studio (terminal)`, with a session of its own, so one can control the other. Only one desktop app runs per configuration directory: opening it again, or opening files with it, brings the running one to the front and hands it the files.

## Files from outside

Files and folders dropped on the queue are added to the library where they lie and appended to the queue; dropped on a playlist, they are added to it. Folders are walked, so dropping a rip queues the album. On Linux, files opened with the app from the file manager, and on both, files named on the command line (`koan-gui ~/Music/new/*.flac`), are queued the same way. Nothing is moved: [organize](file-organization.md) is what puts them under a library folder.

The same context menu has offline, which fetches a remote library's tracks onto this device now and keeps them until unofflined (eviction never takes an offlined track, and a track already cached to play is offlined where it is), unoffline, which leaves the files for eviction to take in its turn, and remove cached files, which asks first, deletes those copies and unofflines them; they stay on the server and are cached again when played. Each offers itself only where it applies. The queue's menu has them too, with organise. An offlined track's mark is a disk, solid once it is here, where a cached one's is a cloud. The Offlined page lists what you offlined, the Downloaded page what is on this device, and Settings → Storage draws the cache as a bar of offlined downloads, files cached to play and covers against the limit, with a key to the marks; it shows only once a server is set up. See [Cache management](../recipes/cache-management.md).

Organise… in the context menu of a track, a record, an artist or a pick opens a sheet over the window: a pattern from `[organize.patterns]` or one typed for this once, the library folder to move into, and whether cover art, cue sheets and logs go with the music. A pattern typed or changed can be saved under a name, which stores it in `config.toml`, where the terminal UI finds it too; the sheet says whether the name is new or replaces one before it saves. Every file is listed with where it would go, as the pattern is typed; once typing rests the plan is checked against the disk, so a destination already taken shows as blocked before anything moves. Organising asks once more with the counts. Nothing is ever overwritten.

Invite links and `koan.rocks/pair/` links opened with the app go to Settings: an invite asks first whether to sign in as its account on its server, saying what becomes of the account signed in now, and changes nothing until you say so (one for the account already signed in just says so); and a pairing link asks whether to sign that device in to this account. A pairing link for another server is refused with the reason.

## Media keys and now playing

The app shows what is playing in the system's controls, cover included, and takes their commands: Now Playing and the media keys on a Mac, MPRIS on Linux, so `playerctl` and the desktop's own media controls work. While it controls another device, the media keys control that device.

## The menu bar and the Dock

On macOS the everyday controls are in two menus outside the window, with the same things in both: the item kōan keeps in the menu bar while Settings → General → Keep running in the menu bar is on, and the menu of its Dock icon.

- **What is playing**, with its heart and links to share the track or the album. A link needs a server with a public address; without one they are greyed out, and the menu bar says why when the pointer rests on them.
- **Play and pause, next, previous, shuffle, repeat and the sleep timer.**
- **Output** lists what the music can play through, as the window's output menu does: the system default, this Mac's devices and the UPnP renderers on the network, with the volume under a renderer in use, and its EQ presets once there are any. While kōan controls another device these are that device's outputs.
- **Remotes** lists this Mac and your other devices. Choosing one controls it from here, and Move Music To takes the queue there.

The Dock's menu is drawn by macOS from names and ticks alone, so the details under each name are only in the menu bar, and the volume there is a slider where the Dock has steps of ten.

The menu bar icon is the ensō, filled as far round as the track has played, with bars in it while music plays and a pause sign while it is paused. It shows a tick or an exclamation mark for a few seconds when something chosen from the menu is done or fails with no kōan window in front, and the menu says what. The pointer over it gives the track and where it is playing. **Name the playing track in the menu bar** puts the title beside the icon; it is off at first, since macOS hides an item the menu bar has no room for.

## Keys

The same shortcuts on both, with `Ctrl` for `⌘` on Linux. Linux has no global menu bar, so the menus a Mac shows along the top of the screen open from the ⋯ button at the left of the toolbar instead, each item with its keys. See [Keybindings](../reference/keybindings.md#desktop-app), or press `?` in the app.

## Closing the window

On a Mac `⌘W` closes the window in front, as its close button does. Closing the last window quits kōan and stops the music, and the next launch brings the queue back where it was. With Settings → General → Keep running in the menu bar on, the music plays on instead: kōan leaves the Dock. Choose **Open kōan** in the menu bar to bring the player to the front and restore its Dock icon. Opening kōan from the Dock or Finder also brings the window back.

Closing the main window while another, such as Settings, is still open never quits. Window ▸ Open kōan brings it back.

## Configuration and the log

If the library cannot be opened (a database a newer kōan has upgraded, or another desktop app already running on the same configuration), the app says so in a window, with what to do about it, in the words every front end uses, and quits when it is closed.

The app reads the configuration every kōan front end does, `~/.config/koan/` (or `KOAN_CONFIG_DIR`), and writes its log to `koan.log` there, and to stderr when started from a terminal. `KOAN_LOG=debug` adds kōan's debug lines, such as how many covers are being fetched at once.

Settings → General → In the background keeps kōan running with its window closed, so your other devices can still see and control this computer: on macOS it moves from the Dock to the menu bar, whose item [has the everyday controls](#the-menu-bar-and-the-dock) and opens the window again; on Linux, opening kōan again brings the window back. Open at login asks the system to start kōan when you log in (Login Items on macOS, which may ask for approval in System Settings; an autostart entry on Linux). A computer cannot be woken from another device, so a kōan that has quit is out of reach until it is opened again.

What the app writes as it runs stays out of the configuration directory, which may be kept in a dotfiles repository: the window's place, the browsers' sorts go to the platform's state directory (`~/Library/Application Support/koan/` on macOS, `$XDG_STATE_HOME/koan/` on Linux), its locks to `$XDG_RUNTIME_DIR/koan/` on Linux, and the artwork and Now Playing's covers to the platform's cache. Each sits under a folder named for the configuration directory (`default` for your own), so a throwaway `KOAN_CONFIG_DIR` keeps them apart. `KOAN_PLACES_DIR` puts all of them in one directory instead (`state/`, `runtime/` and `cache/` inside it), which `mise run gui:run` and the examples point inside their throwaway configuration, so deleting it deletes them. Files an earlier version left in the configuration directory are moved there on the first launch.

## Running a build from source

```bash
dir=$(mktemp -d)
KOAN_CONFIG_DIR=$dir KOAN_PLACES_DIR=$dir/places cargo run --release -p koan-gui --features runtime-shaders
```

On a Mac, `runtime-shaders` has GPUI compile its Metal shaders when the app starts, so the Command Line Tools are enough to build it (`mise run gui:run` turns it on). Without it the shaders are compiled with the app, which needs Xcode's Metal toolchain; releases are built that way.

A build from `main` can move the library database to a newer schema than the released apps read, after which they refuse it; a throwaway `KOAN_CONFIG_DIR`, with `folders` in its `config.toml` pointed at some music, keeps your own library out of it.

## The window

While this device is set up for a server and cannot use it (its sign-in refused or missing, or the server out of reach), a line across the top of every page says so, with sign in where signing in would help. Offline by choice, signed out on purpose, no server at all, and sharing this device's own library show nothing.

The sidebar lists the queue, the library's sections and your playlists. ⌘S (Ctrl+S on Linux) hides or shows it. Back and forward move through the pages visited, as a browser does, from the toolbar, with ⌘[ and ⌘] (Ctrl on Linux), or with a mouse's back and forward buttons. The transport runs along the foot: the record playing, the controls over the seek slider, the format, the devices, sleep timer and output menus, and EQ, in the accent while one is in force. The output menu lists this computer's audio devices and the UPnP renderers on the network, which it searches for each time it opens, so a renderer switched on since appears within a couple of seconds; the renderer in use shows its volume. Each browser narrows its listing from the filter field in the toolbar. Pages scroll under the toolbar and the transport, their headings with them; the bars are clear while nothing is under them and frost as content passes beneath, or stay opaque with Reduce Transparency. The window opens where it was left.

A title too long for the transport, the phone's mini player or Now Playing scrolls slowly to its end and back after a pause, twice in the bar and for as long as Now Playing shows it, so it can be read whole; with Reduce Motion on it stays cut short with an ellipsis.

Every name that links to a record or an artist, in the queue, the transport, Now Playing and the library's rows, opens that record's or artist's context menu on a right click (a held finger on a touch screen). The playing track's title, and the transport's names away from a link, open the playing track's menu. A record's or an artist's page has ⋯ at the end of its header for the rest of its menu: what the header's own buttons do is left out of it.

The window follows the system's display settings as they change. With Increase Contrast on a Mac, or high contrast on GNOME, text and rules are drawn stronger, the record's colour is held to a contrast of 7:1, and picked rows are outlined. Reduce Transparency on a Mac takes away the colour wash behind the pages. Reduce Motion stops every animation. On GNOME the system's text scaling sets the starting text size, and Settings → Appearance → Text size scales it from there.

## The library

Albums, Artists and Tracks each hold a filter, a sort and Select in the toolbar; a record's page holds Select alone, and an artist's page Select and the choice of tiles or a list. Clicking a row marks it, double-clicking plays or opens it, and ⌘-click (Ctrl on Linux) or Shift-click starts picking, as Select does; while picking, clicks only tick rows and tiles, a double-click included, ⌘A ticks the whole page and a bar along the foot plays, queues, adds to a playlist, favourites or organises the pick. On iPad and iPhone a tap on a row plays it or opens it, on a record's or artist's page too, and Select is the only way to pick.

The album browser shows its records as tiles, or as a list with the sleeve beside each record's title, artist, and year and format (`2019 · FLAC`); the button beside its sort switches between them. An artist's page has the same button and keeps its headings in either view. The two share one choice, remembered across launches. A title too long for its tile is given whole in a tooltip. A long title or artist name in a list wraps onto as many lines as it needs, as a track's title and credits do on every page and in the queue, with the track's number, heart and length kept beside its first line.

A record's page ends with what has been written about it, under "about", where anything has: the opening of its Wikipedia article, or else what another of [metamuse](../reference/configuration.md#metamuse)'s sources says, with a link to the page it is from. It needs a metamuse service, set in Settings → Integrations; without one the pages are as they were. A record is found by its MusicBrainz ids, which Picard and sift write into the files, and without them by its artist and title where only one record matches both.

Under that come reviews: first those with a few words to quote, then those that are only a score, each with who wrote it and when. A score out of four or five is drawn in stars, and any other as it was printed. After them come any controversies written up. Each opens with a few and links every item to where it is from.

An artist's page opens with a picture of them across its top, where one is wide and large enough, with their name and the page's controls in its bottom left corner, and otherwise a photograph beside their name; the page takes its colours from it. The picture suits the appearance, a dark one in dark mode and a lighter one in light mode where they have both, and what is drawn on it is light or dark to be read on that picture. One that loads after the page fades in, and it dissolves into another when the appearance changes. With Reduce Transparency or Increase Contrast on, the name and controls stand under the picture. It ends with their biography, their pictures in a row that scrolls sideways, and any controversies. The row moves along by itself until the pointer is over it or it is scrolled, and stands still with Reduce Motion on. Its pictures are cut square; one opened, the one in the header included, fills the window as large as it fits and as sharp as its source has it, with who made it and under what licence. The left and right arrows, the controls at the window's edges or a sideways swipe go from one to the next; Escape, a click or a swipe down closes; "original" opens it where it was published.

Reviews, pictures and controversies come from metamuse. A kōan server asks about its whole library ahead of time, and the app keeps a copy of the answers, so a page has them as it opens, offline too. One the server has not reached yet is asked about when its page is opened, and fills in by itself. For music from anywhere else they are asked for as the page opens, and not kept. The pictures themselves are fetched from the sites that publish them.

The artist browser lists artists by name under a heading per initial, as a phone's contacts do, with names in scripts that have no capitals (Japanese, Chinese, Korean) under `#`; a search lists them by closest match and the Recently played filter by last played, until another order is chosen. Its sort menu also orders them flat by most records, most tracks or most recently added. The order chosen lasts until kōan quits, unlike the album and track sorts, which are remembered: each launch opens on the grouped list.

## The queue

The queue is grouped by record: a heading with the sleeve over each record's run, and a track standing alone with its own sleeve. The playing track is in the accent colour.

| Action | How |
|--------|-----|
| Play a track | Double-click it, or select it and press Return |
| Play or pause | Space, anywhere in the window |
| Select | Click; ⌘-click adds or removes a row, Shift-click selects a range. A heading selects its record |
| Move the selection | Up and Down; with Shift, extend it |
| Select everything | ⌘A |
| Remove | Delete or Backspace, or the context menu |
| Reorder | Drag rows; dragging a heading moves its record, and a selected row moves the whole selection. Held near the top or foot of the list, a drag scrolls it |
| Undo, redo | ⌘Z, ⇧⌘Z |
| Follow what's playing | The crosshair in the toolbar keeps the playing track in view as the queue plays and changes. It stops when you scroll the queue, jump to its top or end, press the crosshair again, or nothing is left under the cursor |

The heading says how many tracks the queue holds and how long they last; once it has scrolled away the toolbar says so instead, and while rows are selected, how many and how long those are. A playlist's page does the same.

The queue keeps its place and selection when you visit another page and come back.

A row's context menu acts on the rows under it, or the selection: play, remove, add to playlist, organise, the files on this device, go to album and a share link. A heading's acts on its whole record, and its share link names the record. A share link is made on your server and copied; only tracks the server holds go in it, and the notice says how many were left out.

Playlists in the sidebar are reordered by dragging them; dragged onto the queue's row, or into the queue, a playlist's tracks are queued. "new" beside the playlists heading makes an empty playlist, and tracks, records or artists dropped on the heading make one holding them, and anything held near the sidebar's top or foot scrolls it; "add to playlist" in any context menu offers a new playlist too, and the queue's ⋯ saves the queue as one. A playlist's context menu in the sidebar plays or shuffles it, and renames, exports or deletes it, asking first.

A playlist's page is laid out as the queue is, grouped by record or flat (the album toggle in the toolbar, remembered per playlist). Play and shuffle are in its header; the toolbar holds undo and redo, and under ⋯ play next, add to queue, shuffle the order, rename, export as M3U8 and delete. Rows are selected as in the queue and dragged to reorder, with the insertion line showing where they land; tracks, records and playlists dropped between rows are added there, and files dropped on the page are added at the end. Delete removes the selected rows. Removing, shuffling the order, renaming and deleting say what will change before they do it, and every edit but deleting can be undone. Smart playlists, playlists read from files in the library and playlists the server marks read-only say so in the header and take no edits.

## Syncing from the trackpad

Signed in to a server, scrolling a library listing past its top with two fingers on a Mac's trackpad and letting go syncs with it, fetching only what changed from a kōan server and walking the whole library from any other; the gap above the page shows how far to pull and then a spinner until the sync ends. A mouse wheel does not pull. The listings' ends give under the trackpad as a Mac's own lists do.

## Favourites, Recently played and Downloaded

Each of these shows the first few artists, records and tracks on it, artists as names, records as tiles and tracks as rows, with how many there are of each in all. A section's heading opens the whole listing of that kind on the shelf (favourite albums, artists played in the last month, tracks on this device) on a page of its own, which starts with what the preview showed and leaves the library's own browsers filtered as they were. Clicking a name opens the artist; ⌘-click (Ctrl on Linux) starts picking, after which clicks tick artists, records and tracks alike, Shift-click ticks a range and ⌘A ticks everything on the page. Dragging anything picked carries the whole pick to the queue or a playlist, and the context menu acts on it.

## History

History lists every play, most recent first, under a heading per day, with the time each started where a record's page puts the track number. A track played three times is three rows. Plays another client scrobbled to the server are marked. Rows play, queue and drag as the library's do; Delete forgets the selected plays and "remove from history" in the context menu forgets those under the pointer, and the toolbar's ⋯ clears everything. Each asks first, naming what goes; signed in to a kōan server, forgetting reaches every device on the account. The toolbar's filter narrows it as it does the browsers.

## Search

⌘K, `/`, ⇧⌘K (File → Find…, Ctrl on Linux) or a click in the sidebar's search field opens the search box over the window. It searches as you type and lists up to five tracks, five records and five artists, then "All results…"; in a small window the list scrolls between the query and the keys. Everything in it is done from the keyboard:

| Key | Does |
|---|---|
| Return | With nothing lit, or "All results…", every result on a page of its own, whose headings open each kind's whole listing; on a result, a record or an artist opens its page and a track opens its record's, so nothing that is playing is interrupted; the modified keys below play |
| ↑ ↓ | Light a result, or "All results…" after the last |
| ⌘Return | Play next |
| ⌥Return | Add to the queue |
| ⇧⌘Return | Replace the queue, asking first when it holds anything |
| Tab, ⇧Tab | Tick or untick the lit result; ⌘Return, ⌥Return and ⇧⌘Return then act on everything ticked |
| ⇧Return | Every result, from anywhere in the list |
| Escape | Clear the ticks, then empty the query, then close the box |

A click on a result does what Return does, and ⌘-click ticks it.

## Lyrics, track info and artwork

The toolbar's lyrics button, ⌘L (Ctrl+L on Linux) or `L` shows the playing track's lyrics beside the page. Synced lyrics follow the song with the line being sung larger and kept in view, and a click on a line seeks to it (the line under the pointer brightens); lyrics without timings are shown whole. They come from the file, a sidecar or LRCLIB, which the panel's head names. Drag the panel's left edge to widen or narrow it, as the sidebar's right edge does; a double click puts it back. The width is kept with the window's.

A track's context menu has Track Info, which lists what each of its sources says (the file's tags, the server's entry), its ReplayGain and the library's ids for it. A click on a record page's sleeve, or on the transport's cover, shows the cover as large as the window allows; a click anywhere or Escape closes it.

## Settings

⌘, (Ctrl+, on Linux), or kōan → Settings…, opens Settings in a window of its own; `koan-gui --settings` opens it at launch. Its tabs are General, Library, Server, Account, People, Playback, EQ, Devices, Integrations and Appearance, Account and People where a server you are signed in to offers them. The EQ tab is EQ itself, below, where profiles are made and chosen.

Integrations takes the address of a [metamuse](../reference/configuration.md#metamuse) service, and its key, for artists' biographies and photographs and what is written about records. Nobody else is asked, so without one there are none beyond those already held. The address is tried before it is saved. Signed in to a kōan server that keeps it (`koanMetamuse`), it is the server's setting, which only an admin changes, and every device uses it; otherwise it is this device's own.

Settings reads the configuration again when its window opens and whenever it comes to the front, so a change made in the terminal UI or the CLI shows rather than being overwritten. A change writes only the setting it changes. Anything that removes or replaces something (a folder's tracks, the library index, downloads, a key, an account, sharing) says what it will do and asks first. The line along the foot says what is under way, and then how it went.

Downloads, in the sidebar, lists what is being fetched from your server, then every track waiting its turn in the order it will be fetched, then what finished or failed, with the cache's size against its limit and what is still to come. A running download shows its rate, a bar and the time left; one that has stopped moving says it has stalled, and a failure keeps its reason. Retry fetches a failed track again; cancel stops one, and queue entries waiting on it are skipped until it is retried; remove deletes a downloaded copy, which downloads again when played. Clear finished forgets the settled rows and leaves the files; a cancelled download stays listed, since its row is how it is retried. While any are running, the sidebar's Downloads row counts them. Wherever a track's row says where its file is (the queue, the library, playlists), a download in progress fills a ring as it arrives.

## EQ

The transport's EQ button chooses the output's preset, or no EQ, and Edit… opens Settings on the EQ tab for it. The glyph is plain while the output plays untouched and takes the accent while an EQ is in force, whose name its tooltip gives. Playback → EQ… (⌥⌘E, Ctrl+Alt+E on Linux) opens Settings on the EQ tab, on the output in use; the device menu at its top picks another. It is the same EQ the other apps have, described in [Equalisation and convolution](dsp.md): the chain a device plays, its preset, the curve of the whole, and each profile's page with its bands. Drag a band's handle on the graph for its frequency and gain, with Option held (Alt on Linux) for its Q; a graphic curve is painted by dragging across the graph away from the handles. Files dropped on the EQ tab are imported into the device's filters.
