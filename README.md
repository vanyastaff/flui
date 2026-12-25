<p align="center">
  <img src="assets/brand/flui-icon.svg" width="112" height="112" alt="FLUI icon: four stacked layers, from a dashed outline to a finished interface">
</p>

<h1 align="center">FLUI</h1>

<p align="center">
  <strong>Declarative UI for Rust.</strong> Flutter's widget model, native hosts on every
  platform, one GPU renderer, and tests and AI agents built in.
</p>

<p align="center">
  <a href="https://github.com/vanyastaff/flui/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/vanyastaff/flui/actions/workflows/ci.yml/badge.svg?branch=main&event=schedule"></a>
  <img alt="Status: pre-release" src="https://img.shields.io/badge/status-pre--release-bf8700.svg">
  <a href="#minimum-supported-rust-version"><img alt="MSRV 1.100" src="https://img.shields.io/badge/MSRV-1.100-e16f24.svg"></a>
  <a href="#license"><img alt="License: MIT OR Apache-2.0" src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-0969da.svg"></a>
  <a href="https://vanyastaff.github.io/flui/"><img alt="Book" src="https://img.shields.io/badge/book-read-6e7781.svg"></a>
</p>

<p align="center">
  <a href="https://vanyastaff.github.io/flui/">Book</a> ·
  <a href="examples/README.md">Examples</a> ·
  <a href="examples/README.md#gallery">Widget gallery</a> ·
  <a href="#platforms">Platforms</a> ·
  <a href="#roadmap">Roadmap</a> ·
  <a href="docs/architecture.md">Architecture</a> ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

<p align="center">
  <img alt="Pulse, a dark fitness dashboard built with FLUI: activity rings, a week of steps and a table of workouts" src="examples/showcase/tests/goldens/pulse.png" width="68%">
  <img alt="Home, a Cupertino smart-home remote built with FLUI, with a lit 3D speaker and lamp" src="examples/showcase/tests/goldens/home.png" width="25%">
</p>

<p align="center"><sub>
  Every pixel above is a FLUI frame: screens of
  <a href="examples/showcase"><code>examples/showcase</code></a>, drawn by the engine's
  headless renderer and held as goldens by CI, so the pictures are what the current code draws.
</sub></p>

> [!WARNING]
> FLUI is pre-release. The framework crates are not on crates.io yet, APIs change between
> commits, and mobile and Web are early ([Status](#status)). Try it, build prototypes and
> file issues; don't ship a product on it yet.

## Hello, FLUI

A piece of state and a button that updates it, the shape `flui create`'s `counter` template
generates. The count is a `Signal`, read in `build` and written by the button's press:

```rust
// examples/counter.rs
use flui::prelude::*;
use flui::widgets::SafeArea;

#[derive(Clone, StatefulView)]
struct CounterView;

struct CounterState {
    count: Signal<usize>,
}

impl StatefulView for CounterView {
    type State = CounterState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        CounterState {
            count: ctx.signal(0),
        }
    }
}

impl ViewState<CounterView> for CounterState {
    fn build(&self, _view: &CounterView, ctx: &dyn BuildContext) -> impl IntoView {
        let count = self.count;

        SafeArea::new(
            Center::new().child(
                Column::new((
                    Text::new("You have pushed the button this many times:"),
                    SizedBox::height(16.0),
                    Text::new(count.get(ctx).to_string()),
                    SizedBox::height(16.0),
                    RawButton::new(Text::new("Increment"))
                        .on_pressed(move |ctx| count.update(ctx, |n| *n += 1)),
                ))
                .main_axis_alignment(MainAxisAlignment::Center),
            ),
        )
    }
}

fn main() -> Result<(), LaunchError> {
    run_app(CounterView)
}
```

This is [`examples/counter.rs`](examples/counter.rs) without its module comment. You need Rust 1.100
(`rust-toolchain.toml` selects it) and a GPU driver for Vulkan, Metal or D3D12:

```bash
git clone https://github.com/vanyastaff/flui && cd flui
cargo run --locked --example counter                     # the counter
cargo run --locked -p flui-gallery                       # every widget, page by page
cargo run --locked -p flui-showcase -- pulse             # the screens above: pulse, trips, home
```

Your own application starts from the CLI:

```bash
cargo install flui-cli --locked
flui create my_app && cd my_app
flui run            # hot reload: edit, save, and the window keeps its state
```

[`docs/getting-started.md`](docs/getting-started.md) covers building against a checkout, the
`flui` features (`material`, `cupertino`, `testing`, …), the Web and Android targets and
troubleshooting.

## Why FLUI

- **Widgets you already know.** Structs with `build`, stateful views, keys, constraints down and
  sizes up: the Flutter model, written in Rust, with the `material` and `cupertino` catalogs.
- **Native on every platform.** Win32, AppKit, Wayland, X11, UIKit, Android and the browser,
  each a host of FLUI's own. No winit, no webview, no VM.
- **One renderer.** `wgpu` on D3D12, Metal, Vulkan, GLES and WebGPU, text shaped with Parley,
  3D scenes in the same frame, and a surface rebuilt after a GPU device loss.
- **Hot reload that keeps state.** `flui run` reloads an edit and keeps the state of every
  widget whose shape the edit left alone.
- **Tests and agents built in.** `flui::testing` drives a real application headless by text and
  role, holds frames as goldens, and `flui mcp` lets an AI agent see and use a running app.
- **Accessible.** The semantics tree is built beside the render tree and reaches Narrator,
  VoiceOver and Orca through AccessKit.

## Status

| Area | State | What you can use today | What is missing |
|---|---|---|---|
| Framework core | 🟢 Works | The whole pipeline (build, layout, paint, compositing, hit testing, semantics) runs end to end and is tested headless on every pull request | Items in [`docs/gaps.md`](docs/gaps.md) |
| Widgets | 🟢 Works | `flui::widgets` (layout, text, scrolling and slivers, input, navigation, animation) and the `material` and `cupertino` catalogs, each widget on a [gallery](examples/README.md#gallery) page | Widgets without a page are listed in [`coverage.toml`](examples/gallery/coverage.toml) |
| Desktop | 🟡 Beta | Windows (Win32), macOS (AppKit), Linux (Wayland and X11): input, text input, accessibility, hot reload | Many rows have not run on a device yet ([platform status](docs/platform-parity.md)) |
| Mobile and Web | 🟠 Early | iOS, Android and Web (WebGPU, or WebGL2 by feature) build and draw | [Text input](docs/gaps.md#no-text-input-on-mobile-and-the-web) and [accessibility](docs/gaps.md#no-accessibility-on-mobile-and-the-web) |
| Testing and agents | 🟢 Works | `flui::testing` (headless application tests, goldens, a manual clock), `flui run --agent` with `flui mcp` | |
| Tooling | 🟡 Beta | The `flui` CLI: `create`, `run` with hot reload, `build`, `test`, `doctor`, `devices` | Packaging and signing gaps in [`docs/gaps.md`](docs/gaps.md) |
| Distribution | 🟠 Early | `flui-cli` on crates.io (`cargo install flui-cli --locked`) | The framework crates: use a checkout or the `v0.1.0` git tag |

[`CHANGELOG.md`](CHANGELOG.md) lists what changed since the tag.

## Platforms

Every environment has a native host of FLUI's own. None is a *ready platform* yet: that needs
every core row implemented and run on the environment.

| Environment | Host | Graphics |
|---|---|---|
| Windows | Win32 | D3D12 |
| macOS | AppKit | Metal |
| Linux | Wayland and X11 | Vulkan, GLES as the fallback |
| iOS | UIKit | Metal |
| Android | NDK activity | Vulkan, GLES as the fallback |
| Web | wasm32 canvas | WebGPU, WebGL2 with the `webgl2` feature |
| Headless | a test double for tests and CI | the same renderer on a software adapter for goldens |

The lowest OS version of each is in the [version map](docs/version-map.md). What each
environment has and how far it has run is marked row by row in
[`docs/platform-parity.md`](docs/platform-parity.md#summary), and the open holes, ranked, are in
[`docs/gaps.md`](docs/gaps.md). Windows, macOS, the iOS Simulator and an Android emulator run
every night on hosted runners ([`nightly-platforms.yml`](.github/workflows/nightly-platforms.yml)).

## How it works

```mermaid
flowchart LR
    V["View<br/>immutable widget<br/>configuration"] --> E["Element<br/>lifecycle, state,<br/>reconciliation"]
    E --> R["RenderObject<br/>layout, paint,<br/>hit testing"]
    R --> L["Layer<br/>compositing tree"]
    L --> G["flui-engine<br/>wgpu"]
    R --> S["Semantics<br/>accessibility tree"]
    S --> A["AccessKit<br/>screen readers"]
```

- **Views** are plain Rust structs with a `build` method. A `StatefulView` keeps a `State` whose
  `Signal`s rebuild only the widgets that read them.
- **Elements** keep the tree alive across rebuilds and match new views to old ones by type and
  key.
- **Render objects** lay out by the box and sliver protocols: constraints go down, sizes come up,
  in one pass, with intrinsic sizes, baselines and relayout boundaries. A render object's child
  count is part of its type, so a mismatch does not compile.
- **Layers** are composited by `flui-engine` into `wgpu` draws; text is shaped with Parley.
- **Semantics** are built beside the render tree and reach the screen reader through AccessKit.

The crates form tiers that depend only downward: foundation, platform contracts, the render
core, the framework and the application layer. Official packages (`flui-material`,
`flui-cupertino`, `flui-devtools`, `flui-hot-reload`) build on `flui-sdk` alone, as a
third-party package would, and an application depends on the `flui` facade only. `unsafe` sits
at the FFI and ABI boundaries, most of it in `flui-native`
([where it is](docs/architecture.md#confinement-of-unsafe)).

More: [`docs/architecture.md`](docs/architecture.md) (the pipeline as built),
[`docs/crates.md`](docs/crates.md) (every crate and its tier) and [`docs/adr/`](docs/adr/) (the
decision behind each part).

## Roadmap

| Now | Next: the first release on crates.io | Later |
|---|---|---|
| Open issues under the [tracking epic #3461](https://github.com/vanyastaff/flui/issues/3461): render pipeline, widgets and navigation, platforms and input, tooling and agents, architecture debt, testing and performance | Ships when its readiness gates pass: the render pipeline, the cost of a control, the public API contract, the testing API for application authors and the crate names. No date before the last gate ([release requirements](docs/plans/specs/release/requirements.md), in Russian) | The platform holes, ranked in [`docs/gaps.md`](docs/gaps.md) |

## FAQ

<details>
<summary><strong>Is it ready for production?</strong></summary>

No. Public APIs change between commits, and a change that breaks them is made when it gives a
better shape. The framework crates are not published yet; [Status](#status) says what works
today and [Roadmap](#roadmap) what the first release needs.

</details>

<details>
<summary><strong>How is FLUI different from Flutter, Iced, Slint, Dioxus and egui?</strong></summary>

From Flutter it keeps the widget model (views, elements, render objects, constraints down and
sizes up) and drops the second runtime: an application is one Rust binary with no Dart VM, and
bridges such as flutter_rust_bridge are not needed. Iced follows the Elm architecture, Slint
describes the interface in its own markup language, Dioxus renders a React-style component tree
to a webview or its own renderer, and egui redraws an immediate-mode interface every frame. FLUI
is retained and widget-based, lays out with box and sliver protocols rather than CSS flexbox,
and draws everything itself through `wgpu`.

</details>

<details>
<summary><strong>Why its own platform hosts instead of winit?</strong></summary>

Text input, accessibility, multiple windows, the safe area and platform conventions need more
of each operating system than a cross-platform window crate exposes, and each needs a seam the
framework controls to test it headless. The hosts live in `flui-native`, behind the contracts
in `flui-platform` ([ADR-0082](docs/adr/ADR-0082-platform-api-contract-crate.md)).

</details>

<details>
<summary><strong>Who writes the code, and how is it reviewed?</strong></summary>

Much of it is written by AI agents under the rules in [`AGENTS.md`](AGENTS.md): every change
carries its tests, a mutation run over its own lines, and an independent review whose findings
the author answers in the pull request before it merges. People follow the same rules.

</details>

## Documentation

| Where | What |
|---|---|
| [The book](https://vanyastaff.github.io/flui/) | Installation, a tutorial that builds a notes app, concepts, recipes, the Flutter-to-FLUI mapping |
| [Getting started](docs/getting-started.md) | Prerequisites, examples, creating an application, features, Web and Android |
| [Architecture](docs/architecture.md) and [crates](docs/crates.md) | The pipeline and the crate tiers as they are on `main` |
| [Testing](docs/testing.md) | Test tiers, headless application tests, goldens, performance scenarios |
| [Hot reload](docs/hot-reload.md) | What `flui run` reloads and what restarts |
| [Platform status](docs/platform-parity.md) and [gaps](docs/gaps.md) | What each environment has, what has run, what is missing |
| [ADRs](docs/adr/) | Every cross-crate design decision, with the options it weighed |
| `cargo doc -p flui --no-deps --open` | API reference for your checkout (no docs.rs page before the crates are published) |

## Getting help

- **Questions, bugs and ideas:** [open an issue](https://github.com/vanyastaff/flui/issues/new/choose).
  The bug template asks for the steps, the FLUI commit and the environment (OS, Rust version, GPU).
- **Security problems:** report them privately through a
  [security advisory](https://github.com/vanyastaff/flui/security/advisories/new)
  ([`SECURITY.md`](SECURITY.md)).
- **Support policy:** before the first release only `main` is supported; a fix lands there and
  is not backported to the `v0.1.0` tag.

## Minimum Supported Rust Version

The MSRV is **Rust 1.100**, the `rust-version` of the workspace manifest. Before 1.0 it tracks
the latest stable release and moves within a week of each new one; after 1.0 it follows N-2
([MSRV policy](docs/getting-started.md#msrv-policy)).

## Contributing

Read [`CONTRIBUTING.md`](CONTRIBUTING.md) and the [Code of Conduct](CODE_OF_CONDUCT.md).
Issues labelled
[`good first issue`](https://github.com/vanyastaff/flui/issues?q=is%3Aissue+is%3Aopen+label%3A%22good+first+issue%22)
are a place to start.

## License

Licensed under either the [MIT License](LICENSE) or the [Apache License, Version 2.0](LICENSE-APACHE)
at your option. The workspace `Cargo.toml` declares `MIT OR Apache-2.0`.

## Acknowledgments

FLUI is inspired by [Flutter](https://flutter.dev)'s declarative widget composition; structure and mechanisms are designed for Rust. Test files adapted from `packages/flutter/test` name the Flutter test they follow. Flutter is Copyright 2014 The Flutter Authors, BSD-3-Clause; see [`NOTICE`](NOTICE) for the attribution that ships with the affected crates. Flutter is a trademark of Google LLC; FLUI is not affiliated with or endorsed by Google.

[GPUI](https://www.gpui.rs/) (Zed Industries, Apache-2.0) is consulted as a design reference for the platform layer; nothing is copied from it.
