# kōan for Android

A Compose app over the same engine as the Apple apps: `libkoan_ffi.so`, loaded through uniffi's Kotlin bindings (package `cc.blit.koan.ffi`). Gradle builds the core with cargo-ndk and generates the bindings before every build; neither is checked in. See ARCHITECTURE.md's Android section for the audio path.

```bash
mise run android:device          # build, install on the device adb sees, open
mise run android:lib arm64-v8a   # only the core and the bindings
mise run android:walk            # screenshot every page on an emulator
```

The tasks find the SDK (`mise-tasks/android/sdk`) at `ANDROID_HOME` when it holds one, else where Android Studio or Homebrew's `android-commandlinetools` install it; `local.properties` overrides them. mise provides the JDK and cargo-ndk.

The record accent and background wash weight sleeve colours by opacity so hidden pixels in transparent artwork cannot tint the page.

## Sideloading

`mise run android:apk` builds the release APK, minified and signed with this machine's debug key, and prints its path. Install it with `adb install -r <path>`, or copy it to the phone and open it there, allowing the file manager or browser to install apps when Android asks.

CI builds the same APK on every pull request and push to main that touches the app or the core, and attaches it to the run as `koan-android-<commit>`; download the artifact from the run's page and unzip it. CI signs with the release key in the `ANDROID_RELEASE_KEYSTORE` and `ANDROID_RELEASE_KEYSTORE_PASSWORD` secrets (kept in 1Password too), as do releases, so each build installs over the last. Gradle uses it when `KOAN_ANDROID_KEYSTORE` and `KOAN_ANDROID_KEYSTORE_PASSWORD` are set, and the debug key otherwise. `mise run setup:android-key` created it, once: it is in 1Password as "koan Android release keystore", and losing it means every installed copy has to be uninstalled to update. Android refuses an update signed with a different key, which is what a local build over a CI one is; uninstall first, which signs the app out and deletes its downloads.

The APK carries arm64-v8a only: phones, and emulators on Apple silicon.

## Unit tests

`./gradlew :app:testDebugUnitTest` runs the JVM tests, the Compose ones under Robolectric. Robolectric runs offline: Gradle resolves the Android framework jar for each SDK level the tests ask for (`robolectric-sdk*` in `gradle/libs.versions.toml`) and the test task points Robolectric at them, so nothing is downloaded while tests run, where a failed download used to fail CI. A test asking for a level with no jar there fails with "Unable to locate dependency"; add the level to the catalog and to `robolectricSdks` in `app/build.gradle.kts`, which gives each level a configuration of its own since one configuration would resolve the same module to a single version. A Robolectric upgrade changes the jars' versions too: they are in its `DefaultSdkProvider`.

## The walk

`mise run android:walk`: `WalkTest` (under `androidTest`) opens every page with UI Automator and screenshots it, once for each look and appearance, into `target/android-walk/<look>-<appearance>`. The task serves a generated library from a throwaway koan server, reaches it through `adb reverse`, and signs the app in by writing its configuration with `run-as`, so nothing on the machine's own koan is touched. It runs on an emulator only, because it clears the app's data: the one adb already sees, or an AVD booted headless with `-gpu host` (`koan-walk` unless named; create it once with `avdmanager create avd -n koan-walk -d pixel_9 -k "system-images;android-36.1;google_apis_playstore;arm64-v8a"`), since software rendering is too slow to judge the wash by.

## Layout

Under `app/src/main/kotlin/cc/blit/koan/`:

| Package | Owns |
|---|---|
| `KoanApp`, `MainActivity` | The process: config directory, the one engine, Coil's loader, the playback service connection |
| `engine/` | `EngineMirror`, the engine's state slices as `StateFlow`s; `PlayerModel`, the commands |
| `playback/` | The Media3 session, background playback, audio focus, routes |
| `art/` | Covers for Coil: `AsyncImage(model = Art.album(id), …)` |
| `ui/` | `AppShell` (sign-in, tabs, mini player, Now Playing over the tabs) and small shared pieces |
| `ui/navigation/` | `Tab`, `Navigator` and `LocalNavigator` |
| `ui/theme/` | The kōan theme (`docs/design/koan-theme.md`): tokens, type, the record accent, the roles pages draw with, `KoanIcon`, and `ThemeSheet`. The glyphs are compiled from the Swift apps' SVGs by `mise-tasks/icons`, and the launcher and notification icons drawn from the ensō by `scripts/launcher.py` |
| `ui/queue/`, `ui/library/`, `ui/search/`, `ui/settings/` | The four tabs |
| `ui/playlists/`, `ui/downloads/` | Pages the library opens |
| `ui/nowplaying/` | Now Playing and the mini player |

Each `ui/` package owns its routes, pages and view models, and exposes one `EntryProviderScope<NavKey>.…Entries()` function that `AppShell` calls; nothing else in the shell needs to change when a package grows.

State comes from `koanApp().mirror`, collected with `collectAsStateWithLifecycle()`. A listing is a `Listing` (`ui/Listing.kt`): read again when `mirror.library` moves, and held as a `Read`, so a page says when a read failed and offers to try again rather than showing an empty list. Engine calls that may fail quietly go through `attempt`, which keeps the failure but lets cancellation through; `runCatching` would swallow it. The playhead is an anchor rather than a ticking value: use `rememberPosition(playhead)` or `Playhead.positionAt()`. Commands go through `koanApp().player`, or `mirror.launch { … }` for engine calls `PlayerModel` lacks.

## Adding a page

1. In the package that owns it, declare a key: `@Serializable data class FooRoute(val id: Long, val nonce: String = nonce()) : NavKey`. The `nonce` lets the same page be open in two tabs.
2. Register it in that package's entries function: `entry<FooRoute> { key -> FooPage(key.id) }`.
3. Open it from anywhere with `LocalNavigator.current.push(FooRoute(id))`. A view model inside the entry is scoped to it: `viewModel { FooModel(koanApp().mirror, id) }`.

A new tab is a `Tab` object, its place in `Tab.all`, a label and an icon in `AppShell`, and an `entry<Tab.Foo>` in its package.

## Links and shared files

`koan.rocks/join/`, `koan.rocks/pair/` and `koan://join` open the app (`ui/settings/Links.kt`), as they open the iPhone app. The https filters are App Links with `autoVerify`; until `koan.rocks/.well-known/assetlinks.json` lists the release signing key's fingerprint, Android does not hand those links to the app, and only `koan://join` reaches it.

EQ and convolution files (`.txt`, `.wav`, `.zip`) shared to the app or opened with it are copied into the cache and go through the same import as Manage EQ's file picker (`DspModel`), questions included. Nothing is applied until a profile is chosen for an output, except an import started from a stage of the EQ page's chain, which goes into that device's chain once its role is answered.
