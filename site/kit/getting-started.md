## add the kit

koan-kit is not on crates.io. It comes from the kōan repository, with GPUI at the revision kōan's own `Cargo.toml` pins. The `gpui` dependency is there because GPUI's derive macros name it: everything a page uses comes through `koan_kit`.

```toml
[dependencies]
koan-kit = { git = "https://github.com/radiosilence/koan" }
gpui = { package = "gpui-koan", git = "https://github.com/radiosilence/gpui", rev = "<the rev in kōan's Cargo.toml>" }
```

## open a window

Every app has this shape: the theme and the icon set at startup, a window opened through the kit, and a view whose `render` puts containers and controls together. Nothing in it sets a size, a colour or a gap.

```rust
first-window
```

## run it

From a checkout of kōan, the first command opens the window above and the second the kit's own storybook, where every component can be used, with switches for the appearance, the accent, the text size, Reduce Motion and touch.

```sh
cargo run -p koan-kit --example first_window
cargo run -p koan-kit
```
