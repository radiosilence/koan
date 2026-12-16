## add the crate

It re-exports the `askama_datastar` it was built with, which carries Datastar itself. Use that one, so the attributes the components write and the script that reads them come from one release.

```sh
cargo add koan-kit-web
```

## compile the stylesheet

The kit is a Tailwind v4 theme in the crate's source. Link `styles/kit` to the crate, so the version in `Cargo.lock` names both the markup and the rules that draw it, and import it into the app's own stylesheet. The components use the kit's classes alone, so Tailwind has only the app's templates to read.

```sh
ln -sfn "$(dirname "$(cargo metadata --format-version 1 | jq -r '.packages[] | select(.name == "koan-kit-web").manifest_path')")" styles/kit
tailwindcss --input styles/app.css --output assets/app.css --minify
```

```css
@import "tailwindcss" source(none);
@source "../templates";
@import "./kit/theme.css";

:root {
  --brand: #4fd6f0;
}

@media (prefers-color-scheme: light) {
  :root {
    --brand: #066f82;
  }
}
```

An app sets `--brand` in both schemes, at 4.5:1 or more on `--surface`. The colours it can set are on the colour page.

## write the shell

The layout every page extends holds, once, the pieces the components rely on. The contracts page says what each is for, and what stops working without it.

```shell
```

## serve the assets

The stylesheet asks for the font beside it.

```rust
# use axum::{Router, routing::get};
# async fn stylesheet() -> &'static str { "" }
use koan_kit_web::{askama_datastar, font};

# let _: Router =
Router::new()
    .route("/assets/app.css", get(stylesheet))
    .route("/assets/geist-mono.woff2", get(font::serve))
    .route("/assets/datastar.js", get(askama_datastar::script::serve))
# ;
```

The content security policy needs `script-src 'self' 'unsafe-eval'` for Datastar, and `img-src 'self' data:`.

## draw a component

A component is a value, built with its props and placed in a template. The module the view's struct is in has `use koan_kit_web as kit;`.

```html
<div id="account">
  {{ kit::Status::ok("connected") }}
  {{ kit::Button::bordered("disconnect").bad().post("/account/disconnect").confirm("disconnect this account?", "disconnect") }}
</div>
```

Props take what the view holds, by value or by reference, and an `Option` that is `None` is left out.

## answer it

The button asks first, then sends its `POST`, busy for as long as that runs. The handler makes the change, closes the question and says so. A component becomes a patch with `patch`.

```rust
use axum::response::Response;
use koan_kit_web as kit;
use koan_kit_web::askama_datastar::events;

async fn disconnect() -> Response {
    events([
        kit::Flash::ok("Disconnected.").patch().into(),
        kit::Confirm::close().into(),
    ])
}
```

Every route that takes a change goes under `require_datastar_on_post`. It refuses a `POST` without Datastar's request header, which a form on another site cannot set, so no other site can send one with a signed-in person's cookies.

```rust
# use axum::{Router, middleware::from_fn, routing::post};
# async fn disconnect() {}
use koan_kit_web::askama_datastar::require_datastar_on_post;

# let _: Router =
Router::new()
    .route("/account/disconnect", post(disconnect))
    .layer(from_fn(require_datastar_on_post))
# ;
```

A form that has to work without script, such as sign-in, is `Form::plain`. Its route stays outside that layer and checks the request's origin itself.

What each component sends, and what to answer, is in its contract.

## run the storybook

These pages are static, so a button that asks a server has none to ask. From `koan-kit-web/` in a checkout of kōan, the same pages run with Datastar and handlers that answer.

```sh
mise run storybook
cargo run -p koan-kit-web --example storybook --features storybook -- --serve
```
