## ask before a change

`sheet::confirm` puts one question over the window: what will change, line by line, and the verb that does it. `destructive` draws the verb in the colour of trouble. Nothing runs until a person chooses it.

```rust
sheet::confirm(
    sheet::Confirm {
        title: "forget this server?".into(),
        verb: "forget".into(),
        destructive: true,
        lines: vec!["1,204 tracks leave the library.".into()],
        note: Some("Downloaded files stay.".into()),
    },
    window,
    cx,
    |cx| forget(cx),
);
```

## ask for a name, or say what failed

`sheet::name` asks for a name and shows what it will do with what is typed. `sheet::tell` says why something could not be done, and stays until it is put away.

## a sheet of the app's own

`sheet::present` puts a view over the window and `sheet::close` takes it away. The view draws itself with `sheet::panel` and a `sheet::body`, which is given the sheet's `head` (and `foot`) so that it scrolls beneath them. Focus stays inside while it is open and goes back to where it was after.

## what the window draws

The window's root draws both hosts after the page, the questions last. `sheet::presented` returns the app's own sheet, and `sheet::overlay` the questions. A sheet opened in a window that does not draw its host takes the keyboard and is never seen.

```rust
div()
    .size_full()
    .child(page)
    .children(sheet::presented(window, cx))
    .children(sheet::overlay(window, cx))
```
