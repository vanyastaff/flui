[Back to README](../README.md) · [Architecture →](architecture.md)

# Getting Started

This page covers prerequisites, the first build, and how to run the bundled examples.

## Prerequisites

| Tool | Minimum version | Notes |
|------|-----------------|-------|
| Rust | 1.101 | MSRV floor in `workspace.package.rust-version`; development toolchain pinned separately in `rust-toolchain.toml`. `rustup` installs/selects it automatically on first `cargo` invocation. |
| Cargo | bundled with Rust | Workspace uses `resolver = "3"` (MSRV-aware) and edition 2024. |
| Git | any recent | Required to clone the repo. |
| Python | 3.10+ | Only for the font-fixture generator (`tools/decoy-face/generate.py`; the `font_assets` tests of `flui-painting` verify the committed bytes). Not required to build or run an application. |
| `cargo-ndk` | 3.x | Required only for Android targets. |
| `wasm-pack` | 0.13+ | Required only for `examples/web_demo` and `examples/painting_demo`. |
| Native toolchain | platform-specific | MSVC on Windows, Xcode CLT on macOS, NDK on Android. |

There is no repository task runner: the checks are the steps of the jobs in
`.github/workflows/ci.yml`.
The job that runs a check installs the tools it needs.

The GPU dependency version is defined by `wgpu` in `[workspace.dependencies]`
in `Cargo.toml`; consult that manifest when checking driver or backend requirements.

### MSRV policy

Pre-1.0, the MSRV tracks the latest stable release and is bumped within a
week of each new stable (Rust ships every 6 weeks); post-1.0 it follows N-2
(tolerates the two most recent stable releases behind current). A bump
touches `rust-toolchain.toml`, `Cargo.toml` (clippy reads the MSRV from it),
the `flui-cli` project templates, the README badge and `llms.txt` together —
the `checks` job in `.github/workflows/ci.yml` (step "The MSRV everywhere is the toolchain's") fails if any of them
drift from `rust-toolchain.toml`'s channel. Full procedure:
`rust-toolchain.toml`'s header comment.

## Clone and Try an Example

```bash
git clone https://github.com/vanyastaff/flui
cd flui
cargo run --locked --example counter
```

This builds the counter and its dependencies. Press **Increment** to change the
count, then close the window to exit. A full workspace build is useful for
framework contributors; it is not required to try an application. See
[`crates.md`](crates.md) for the crate map and `Cargo.toml` for workspace membership.

For contributors rebuilding the whole workspace:

```bash
cargo build --locked --workspace
```

## Create an Application

The `flui` CLI (`flui-cli` 0.1.0) is on crates.io; the framework crates are
not. A CLI installed with `cargo install flui-cli --locked` generates a
project that depends on the FLUI git tag matching the CLI's version (see
[`crates/flui-cli/README.md`](../crates/flui-cli/README.md)). To build against
this checkout instead, run these commands from the checkout root:

```bash
cargo install --path crates/flui-cli --locked
flui create my_app --local --path ../apps --no-check
cd ../apps/my_app
rustup override set 1.101.0
cargo check
flui doctor
flui run
```

`--no-check` defers the scaffold's compile check until the application's
toolchain is selected. Generated applications do not contain a
`rust-toolchain.toml`; a path dependency does not make Cargo inherit the source
checkout's toolchain. The directory override selects the checkout's pinned
Rust version for this application without changing your global default. Run
the commands one at a time and resolve a failed check before launching.

The generated application can live outside the FLUI repository. Bare `--local`
uses the current directory as its source checkout; from another directory, use
`--local=/path/to/flui`. Quote paths with spaces, for example
`--local="/path with spaces/flui"`. The source must remain available because
the generated `flui` dependency points to the checkout root by absolute path.
`flui` is the application's only framework dependency. Start UI code with
`use flui::prelude::*;`; Cargo dependency renames are supported by its derives.
The facade turns no design system on by default: to use `flui::material` or
`flui::cupertino`, add `features = ["material"]` (or `"cupertino"`) to the `flui`
dependency in the generated `Cargo.toml`.

### Choosing features

The `flui` facade turns **nothing on by default**: an application names the catalog it uses.
The base surface (the widget catalog, the View/Element layer, animation, and `run_app`) needs no
feature.

```toml
# The Material catalog.
flui = { path = "…", features = ["material"] }

# Cupertino only, no Material compiled.
flui = { path = "…", features = ["cupertino"] }

# Both catalogs.
flui = { path = "…", features = ["material", "cupertino"] }

# Catalog-free: still gets widgets, navigation, focus, and media information.
flui = { path = "…" }
```

| Feature | Default | Enables |
|---|---|---|
| `material` | off | `flui::material` and the Material half of `flui::prelude` |
| `cupertino` | off | `flui::cupertino` |
| `material-icons` | off | the Material Icons face, for an application that draws `"Material Icons"` with `Icon` and no `material` catalog (which brings it) |
| `cupertino-icons` | off | the Cupertino Icons face, for an application that draws `"CupertinoIcons"` with `Icon`; the `cupertino` catalog does not bring it |
| `localizations` | off | nothing: deprecated and empty; the global widgets localizations are in `flui::widgets` |
| `testing` | off | `flui::testing` for headless application tests; add it to the development dependency, as the counter template does |
| `draco` | off | reads the meshes of a `.glb` or a `.gltf` that Draco packed |
| `southeast-asian-words` | off | the dictionaries of Thai, Lao, Khmer and Burmese (1.0 MB): lines end between words, and a word can be selected |
| `chinese-japanese-words` | off | the dictionary of Chinese and Japanese (2.0 MB): a double tap selects a word in place of a character |
| `english-hyphenation` | off | the patterns `Hyphens::Auto` parts the words of English by (27 KB) |
| `hyphenation` | off | those of 48 languages, English among them (1.2 MB) |
| `serde` | off | serialization for supported geometry, painting, locale, layout, interaction, and animation values |
| `animation-diagnostics` | off | structured animation transition events and CPU spans through `tracing`; devtools `profiling` also enables them |
| `native` | off | `flui::native`, the escape hatch: `with_window` and what one operating system's windows offer beyond the window contract (`flui::native::windows`, `flui::native::macos`, Liquid Glass among it); Evolving, not Stable |

Native accessibility needs no feature: on Windows, macOS and Linux the AccessKit adapters hand
the semantics tree to Narrator, VoiceOver and Orca in every build.

A module whose feature is off is *absent*, not empty. Every supported combination is compiled in
isolation by CI's `feature-matrix` job, so a combination cannot pass only because a sibling crate
happened to enable a feature.

### Hot reload

`flui run` reloads the generated application on Linux, macOS and Windows with
its `State` kept, with nothing in the project for it ([hot reload](hot-reload.md)).

### More options

See the [CLI guide](../crates/flui-cli/README.md) for
template and build options. What each platform has and has not been run on is
tracked in [`platform-parity.md`](platform-parity.md); release requirements are in the
[release spec](plans/specs/release/requirements.md).

## Run an Example

The simplest entry point is the counter — one piece of state and a button,
the same shape `flui create`'s `counter` template generates (see the
[Hello World example in the README](../README.md#hello-flui) for the
source):

```bash
cargo run --locked --example counter
```

A window should open showing a count and an "Increment" button; press it to
watch the count go up. Close the window to terminate the process.

### Other bundled examples

| Example | Command | Purpose |
|---------|---------|---------|
| `counter` | `cargo run --example counter` | Minimal stateful app — one `Signal` and a `RawButton` that writes it (start here) |
| `scene_render` | `cargo run -p flui-hot-reload --features host-hook --example scene_render` | Desktop host of the `desktop_scene` plugin (hot-reloaded scene) |
| `desktop_scene` | `cargo build -p flui-desktop-scene` | Build the hot-reload scene library; this plugin is loaded by a host, not run as an executable |

### Web (WASM) examples

```bash
cd examples/web_demo
wasm-pack build --target web --out-dir pkg
```

Then serve `examples/web_demo/` with any static HTTP server and open its `index.html`. A project generated by `flui create` builds, serves and reloads itself with `flui run --device browser:chrome` (browser ids from `flui devices`).

### Android

An Android app is a project generated by `flui create`. From its directory, `flui build android` builds the APK and `flui run --device <id>` (ids from `flui devices`) installs and starts it; the toolchain it needs is in [`crates/flui-cli/README.md`](../crates/flui-cli/README.md).

## Verify the Toolchain

```bash
cargo check -p flui-foundation
cargo check -p flui-painting
cargo check -p flui-native
```

If any of these fail, the toolchain or environment is misconfigured before any framework-level issue is reachable.

## Logging

All FLUI code logs through `tracing`. Set `RUST_LOG` to control verbosity:

```bash
RUST_LOG=debug cargo run --example counter
RUST_LOG=flui_native=trace,flui_engine=info cargo test -p flui-native
```

To see whether your code gets to a line, and with what values, put a mark there:

```rust
flui::mark!(count, user.name); // count = 4, user.name = "Ann"
```

It prints in the terminal of `flui run`, in builds with debug assertions alone, at the level `INFO` of
the target `flui.mark`: a `RUST_LOG` of your own shows it with `flui.mark=info`. `flui run --trail`
prints without any mark which handlers ran, the signals they wrote and the views built again, each
with its file and line; `flui drive element tap …` has the same lines in its answer.

## Troubleshooting

| Symptom | Likely cause |
|---------|--------------|
| `error: package 'flui-X' not found` | Package names take a hyphen (`-p flui-assets`), crate paths an underscore (`flui_assets::`). [`crates.md`](crates.md) lists the packages. |
| `error[E0432]: unresolved import 'flui_rendering::…'` | The crate is not in the dependency graph. |
| `error: linking with 'link.exe'` on Windows | Install Visual Studio Build Tools 2022 (Desktop development with C++). |
| `wgpu` crashes or shows blank window | Update graphics drivers; `cargo update -p wgpu` to pick up any patch-level fixes. |
| Long build times | Use `cargo build --workspace` once, then incremental `cargo check -p <crate>`. `.cargo/config.toml` does not pin an alternate linker by default — the earlier macOS `lld` requirement was removed in favor of the default Apple linker, and the Linux `mold`/`clang` opt-in there is commented out because not every environment has `mold` installed. Uncomment it locally if you have `mold` and want faster links. |

## See Also

- [Architecture](architecture.md) — frame pipeline and crate DAG
- [Crates Map](crates.md) — per-tier crate inventory and status
- [Testing](testing.md) — running the test suite and benchmarks
