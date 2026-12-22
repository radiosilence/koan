# koan-gui

The kōan desktop and iOS app. Modules are described in their own `//!` docs, the design in `ARCHITECTURE.md` ("koan-gui: the theme in GPUI") and `docs/design/`.

- **GPUI only through koan-kit.** Pages are written in `koan_kit::app` and built from `koan_kit::components`. Anything else is a named `koan_kit::raw` import with a comment giving the reason, counted against `theme-leaks.toml` by `mise run gui:theme-leaks`. No `gpui::` in source.
- **Pages declare content.** Sizes, colours, spacing and hand-drawn elements belong to the kit; what the kit lacks is added there, with `mise run kit:reference` run after. `docs/guide/koan-kit.md` is the guide to it.
- **Nothing blocks the main thread.** Engine futures are awaited from `cx.spawn`, CPU work runs on the background executor, and the main thread applies results and draws.
- **Motion belongs to the GPU.** Animate with keyframes and shaders (`Animated`, `Glide`) that present without drawing a frame. An idle window asks for no frames, and nothing polls.
- **The window's root is the wash and the content as two cached views**, so a drift frame redraws the wash alone.
- **State comes from `mirror.rs`**, one entity per engine slice. Every navigation rule lives in `navigator.rs`, every shortcut in `platform/actions.rs`.
- **Writes that change data show what they will change first.**
- **One touch shell** (`mobile.rs`): the layout follows the window's width (`Look::compact`), `Look::touch` what a finger needs, `handheld()` what the device can do.
- **A capability `KoanEngine` lacks** goes into koan-core and koan-runtime, with its binding in koan-ffi.
- **Links GPUI from the fork** radiosilence/gpui, branch `koan`, pinned by revision in the root `Cargo.toml` and in this crate's iOS dependency. A GPUI change is a commit there with its own test, written so that it can be proposed upstream.

## Checking a change

All of these run offscreen against a throwaway configuration, except `gui:present`, which opens windows on the screen. Never point an unreleased build at the real `~/.config/koan`.

- `mise run gui:walk`: every page to a PNG, with frame times.
- `mise run gui:smoke`, `gui:smoke-settings`: the real engine driven through the pages and through Settings.
- `mise run gui:present`, `gui:present-frames`: the display link and GPU time per frame.
- `mise run gui:library DIR [ALBUMS] [TRACKS]` generates a large library; `KOAN_CONFIG_DIR=DIR/config cargo bench -p koan-gui --bench album_grid` scrolls the grid over it.
- `examples/*_shot.rs` draw one surface each: the window, Settings, the setup guide, sheets, search.
