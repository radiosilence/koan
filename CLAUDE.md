# Project Rules

This file is loaded into every session, so it holds only what every session needs. A module is described in its own `//!` docs, never here; how the parts work together is in `ARCHITECTURE.md`; rules for one area go in the `CLAUDE.md` of its directory (`crates/koan-gui`, `crates/koan-server`, `apps/ios`, `koan-kit-web`).

## What is koan

Bit-perfect music player and OpenSubsonic-compatible server on one Rust core. Front ends: the GPUI app on macOS, Linux and iOS (the only desktop app), SwiftUI on tvOS, Compose on Android, a Ratatui TUI, and a server-rendered web UI.

| Crate | What |
|---|---|
| `koan-core` | Audio engine, player, database, indexer, organising, remote client, shared helpers. No UI |
| `koan-auth` | Accounts and signing in, MIT, used by other services (dïther). Nothing kōan-specific, no pages; depends on no koan crate |
| `koan-runtime` | `KoanEngine`, the facade every app drives. Plain Rust; embeds koan-server to share the device's library |
| `koan-ffi` | uniffi bindings over koan-runtime for Swift and Kotlin, and nothing else |
| `koan-gui` | The GPUI app, on koan-runtime and koan-kit |
| `koan-kit` | GPUI design system and storybook (`cargo run -p koan-kit`). Knows nothing of the engine |
| `koan-update` | The updater without its interface; links no GPUI |
| `koan-server` | GraphQL, Subsonic REST, MCP and the web UI, on koan-core, koan-auth and koan-kit-web |
| `koan-tui` | The TUI, on koan-core |
| `koan-cli` | The `koan` binary: clap, logging, signals, routing |
| `koan-kit-web/` | The web design system: askama components and stylesheet, released on its own version |

Also `apps/ios` (the tvOS app and the iOS wrapper), `apps/android` (its README has the layout), `site/` (koan.rocks), `tools/` (the bindings generator and koan-kit's reference generator) and `deploy/pulumi`.

- **Front ends hold no business logic and no SQL.** Logic lives in koan-core, and every query in `db/queries/`.
- **Something an app needs that `KoanEngine` lacks** goes into koan-core and koan-runtime, with its binding in koan-ffi: a remote record the compiler checks, and a one-line delegating method. Consider whether the other apps need it too.
- **Local UI links the engine in-process, never over GraphQL.** GraphQL is for clients that cannot link the core: the TUI's remote bridge, MCP, scripts.

## Invariants

- **The audio render callback never allocates or locks.** Atomics and the `rtrb` consumer only.
- **Bit-perfect:** no resampling; the device's rate follows the source, float32 throughout. With no DSP profile there is no DSP chain.
- **Threads:** front ends reach the player only by `PlayerCommand` over the bounded channel, and read `SharedPlayerState` back. The player thread sleeps until a command or a known event. The decode thread owns the decoder and feeds the ring buffer. Background work gets a named thread; parallel iteration uses rayon.
- **Nothing polls.** Work is woken by a signal, and an idle app costs nothing.
- **Queue operations use `QueueItemId`,** never indices. Entry status is derived, not stored; played is recorded when a track plays, never inferred from position. Shuffle is a play order beside the queue and never moves it.
- **The decode cursor is not the UI cursor:** the decoder reads ahead for gapless without moving the playlist's.
- **Tracks are derived from sources.** Each file and each server entry is a row of its own, and `sources::link` alone decides which track it is. Never write track identity columns outside `db/queries/sources.rs`.
- **Uids leave the database, row ids do not.** Row ids are reused once a row is deleted, so anything held under one is dropped on eviction.
- **Credits, record runs and shelves are core's** (`helpers/credits.rs`, `helpers/runs.rs`, `shelves.rs`). Clients draw the results and compare no names.
- **Remote bytes bound for disk go through `remote/download.rs`,** and every cover lookup through `cover_art`.
- **Front ends never enqueue downloads.** They add tracks to the player, and the download queue follows the playlist. `downloads::settle` is the only way a transfer's end is told.
- **Library reads go through `db/pool.rs`,** not a `Database::open` per query, which checks the schema and checkpoints the WAL each time.
- **One scan at a time:** every scan entry point takes the lane in `index/lane.rs`. An import of dropped files does not wait for it.
- **Background work nobody asked for waits on `quiet.rs`,** so that a backgrounded phone app runs none of it.
- **A device on the network that is not the account's gets playback and the queue only.** `LinkCommand::allowed_nearby` decides for each command; a new one stays closed unless it is meant for strangers.
- **Read-only playlists are never pushed to a server.**
- **Gate koan server features on the OpenSubsonic extension,** never on the server's name.
- **Config writes go through `Config::persist()`,** which routes each key: secrets, this machine's paths and volatile state to `config.local.toml`, taste to `config.toml`.
- **Format strings and tagging are sift's** (`sift-music`); change them there.

New to the code: read `player/state.rs`, `player/mod.rs`, `audio/buffer.rs`, `db/schema.rs`, then `db/queries/sources.rs`, all in koan-core.

## Git and merging

- Work in PRs; never push to main unless asked. PRs are squashed; merge main into a branch rather than rebasing. Commits are signed.
- Never push tags or run `cargo publish`; CI does both when a release PR merges.
- `Checks` is the only status the ruleset requires. Add a new CI job to `checks`' needs, never to the ruleset.

**Test on main.** A PR is for review and runs the basic checks on Linux alone; main runs the checks and builds a change can affect (macOS checks only where Linux cannot see it), and uploads an iOS build to internal TestFlight when the Apple apps change.

- Once a change is reviewed (`/code-review` with its findings fixed, or the user's go-ahead), squash-merge it with the admin bypass without waiting for the PR's CI: `gh api -X PUT repos/radiosilence/koan/pulls/N/merge -f merge_method=squash -f sha=<head>`. Mark a draft ready first (`gh api -X POST repos/radiosilence/koan/pulls/N/ccr/ready_for_review`). Then cancel the PR's run.
- PR CI is advice: read a failure it reports, but do not wait on it or re-run it.
- Watch main's run. If it goes red, fix forward with a PR merged the same way.

## Changelog

Every change adds a fragment, `changelog.d/unreleased/<section>/<pr>-<slug>.md`, holding one `- **Lead.** Detail.` entry. `CHANGELOG.md` is generated and never edited. Format: `changelog.d/README.md`.

## Releasing

Only when asked, from a main whose `ci-cd.yml` run is green, and once the user has tried main's TestFlight build when the apps changed. Check first that `docs/` still describes what the code does.

1. `mise run release patch|minor|major|X.Y.Z` bumps every version, writes the changelog and opens the release PR. Merging it is the release. It refuses while koan-kit-web has changed since its version last moved.
2. The macOS CLI, `Koan.dmg` and the Linux GUI packages attach as their builds finish. The release becomes `releases/latest` with `Koan.dmg`, since that is what the download links lead to. If a Mac part fails, re-run that run's failed jobs (`gh run rerun <run> --failed`), since a new run finds the release out and attaches nothing. A release that failed before publishing is retried with `gh workflow run ci-cd.yml` on main.
3. Deploy the server once `gh release view vX.Y.Z` succeeds: `gh workflow run update-apps.yml -R radiosilence/jaritanet`.
4. App Store: once the TestFlight builds have processed, `gh workflow run store.yml`.

## Docs

- A change in behaviour, a setting, a CLI flag or a supported platform updates the matching page of `docs/` in the same PR. koan.rocks is built from it; the page list is in `site/src/docs.rs`.
- A protocol change (`EXTENSIONS`, `remote/profile.rs`, a `/rest/koan*` route, `LinkCommand`, `LinkReport`, `PairMessage`, the nearby frames, the TXT entries) updates `docs/reference/protocol/` and the guide pages describing it, keeps the compatibility rules in `protocol.md`, and runs `mise run protocol-schema`.
- A change to koan-kit's public API or doc comments runs `mise run kit:reference`; a change to a component's look runs `mise run kit:specimens` on a Mac.

## Build and check

`mise tasks` lists every task and `mise run <task> --help` its arguments. Groups: `gui:`, `ios:`, `tv:`, `android:`, `web:`, `kit:`, `bindings:`, `setup:`.

```bash
mise run check            # tests against a canary config dir, clippy -D warnings, actionlint
mise run fmt              # cargo fmt and the askama templates
mise run gui:run          # the desktop app from source, against target/gui-config
mise run web:dev          # the server and its web UI, showing each change in the open page
mise run web:css          # compile the web UI's stylesheets (committed)
mise run ios:typecheck    # the iOS app's Swift (tv:typecheck for tvOS)
```

- Zero warnings: fix every compiler, clippy and lint warning. Run fmt after every change.
- A hook formats the tree on `git push` and blocks the push if that changed anything; commit the formatting and push again.
- `mise run setup:signing-cert`, once per Mac, keeps the dev bundle's permissions across rebuilds.

## Supervising

If you are told you are the foreman, supervisor, manager, boss or guvnor of the koan sessions, in any wording, read `.claude/supervising.md` before doing anything else.

## Roadmap

Work is tracked in GitHub issues; the GUI app's carry the `gpui` label. `.claude/plans/` holds research for unbuilt features; trust the code over it.
