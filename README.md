<img src="assets/brand/flui-icon.svg" width="112" height="112" alt="FLUI icon: four stacked layers, from a dashed outline to a finished interface">

# FLUI

[![CI](https://github.com/vanyastaff/flui/actions/workflows/ci.yml/badge.svg?branch=main&event=schedule)](https://github.com/vanyastaff/flui/actions/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](README.md#license)
[![MSRV: 1.100](https://img.shields.io/badge/MSRV-1.100-orange.svg)](README.md#minimum-supported-rust-version)

> A declarative UI framework for Rust: widgets in the style of Flutter, native platform hosts,
> one GPU renderer (`wgpu`) on every target, and tooling for tests and AI agents built in.

You write an application as a tree of widgets (`View`s) that build other widgets. FLUI keeps
the retained trees behind them, lays them out with constraints, paints them through `wgpu` and
hands the accessibility tree to the operating system. It is pure Rust: `cargo build` is the
whole build, and there is no VM or second SDK in the binary.

**Contents:** [Status](#status) · [Platforms](#platforms) · [How it works](#how-it-works) ·
[Try it](#try-it) · [Hello World](#hello-world) · [Roadmap](#roadmap) ·
[Documentation](#documentation) · [Getting help](#getting-help) · [Contributing](#contributing)

## Status

**Pre-release (0.x).** FLUI is in active development and is not yet ready for production
applications. Public APIs change between commits, and a change that breaks them is made when it
gives a better shape. The first release to crates.io is the next milestone ([Roadmap](#roadmap)).

| Area | What you can use today | What is missing |
|---|---|---|
| Framework core | The whole pipeline (build, layout, paint, compositing, hit testing, semantics) runs end to end and is tested headless on every pull request | Items listed in [`docs/gaps.md`](docs/gaps.md) |
| Widgets | `flui::widgets` (layout, text, scrolling and slivers, input, navigation, animation), the `material` and `cupertino` catalogs; the [gallery](examples/README.md#gallery) shows each widget | Widgets without a gallery page are listed in [`examples/gallery/coverage.toml`](examples/gallery/coverage.toml) |
| Desktop | Native hosts for Windows (Win32), macOS (AppKit) and Linux (Wayland and X11), with input, text input, accessibility and hot reload | Many rows have not run on a real device yet ([platform status](docs/platform-parity.md)) |
| Mobile and Web | iOS, Android and Web (WebGPU, or WebGL2 by feature) build and draw | [No text input](docs/gaps.md#no-text-input-on-mobile-and-the-web) and [no accessibility](docs/gaps.md#no-accessibility-on-mobile-and-the-web) yet |
| Testing | `flui::testing`: headless application tests that find widgets by text, role or identifier and act on them, with a manual clock | |
| Tooling | The `flui` CLI: `create`, `run` with hot reload, `build`, `test`, `doctor`, `devices`; `flui run --agent` with `flui mcp` lets an AI agent read and drive a running app | Packaging and signing gaps in [`docs/gaps.md`](docs/gaps.md) |
| Distribution | `flui-cli` is on crates.io (`cargo install flui-cli --locked`) | The framework crates are not published: use a checkout or the `v0.1.0` git tag |

[`CHANGELOG.md`](CHANGELOG.md) lists what changed since the tag.

## Platforms

Every environment has a native host of FLUI's own (no winit). None is a *ready platform* yet:
that needs every core row implemented and run on the environment.

| Environment | Host | Graphics |
|---|---|---|
| Windows | Win32 | D3D12 |
| macOS | AppKit | Metal |
| Linux | Wayland and X11 | Vulkan, GLES as the fallback |
| iOS | UIKit | Metal |
| Android | NDK activity | Vulkan, GLES as the fallback |
| Web | wasm32 canvas | WebGPU, WebGL2 with the `webgl2` feature |
| Headless | test double for tests and CI | |

The lowest OS version of each is in the [version map](docs/version-map.md). What each environment has and how far it has been run is marked row by row in
[`docs/platform-parity.md`](docs/platform-parity.md#summary); the open holes, ranked, are in
[`docs/gaps.md`](docs/gaps.md). Windows, macOS, the iOS Simulator and an Android emulator run
every night on hosted runners
([`nightly-platforms.yml`](.github/workflows/nightly-platforms.yml)).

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

- **Views** are plain Rust structs with a `build` method, the authoring form of Flutter.
  A `StatefulView` keeps a `State` whose `Signal`s rebuild only the widgets that read them.
- **Elements** keep the tree alive across rebuilds and match new views to old ones by type and
  key.
- **Render objects** lay out by the box and sliver protocols: constraints go down, sizes come up,
  in one pass, with intrinsic sizes, baselines and relayout boundaries. A render object's child
  count (`Leaf`, `Single`, `Optional`, `Variable`) is part of its type, so a mismatch does not
  compile.
- **Layers** are composited by `flui-engine` into `wgpu` draws. Text is shaped with Parley. The
  renderer rebuilds its surface after a GPU device loss, and a fully hidden window stops
  submitting GPU work while it still takes input.
- **Semantics** are built beside the render tree and reach Narrator, VoiceOver and Orca through
  AccessKit.
- **Closing** the last window on a desktop or mobile host writes the values the application
  still owes within a fixed budget before the process exits. A Web page gets no close it can
  hold, so there only what was saved while the page ran survives.

The crates form tiers that depend only downward: foundation, platform contracts, the render
core, the framework, and the application layer. Official packages (`flui-material`,
`flui-cupertino`, `flui-devtools`, `flui-hot-reload`) build on `flui-sdk` alone, as a
third-party package would. An application depends on the `flui` facade crate only. `unsafe`
sits at the FFI and ABI boundaries, most of it in `flui-native`
([where it is](docs/architecture.md#confinement-of-unsafe)).

Why this shape:

- **Box and sliver layout, not CSS.** Most Rust GUI stacks lay out with Taffy (flexbox and
  grid). FLUI's constraint protocols give pinned, floating and overlapping scrolling, intrinsic
  sizes and relayout boundaries, the model Jetpack Compose also converged on.
- **Pure Rust, one toolchain.** Bridges such as flutter_rust_bridge put Rust logic inside a
  Flutter app with the Dart VM beside it. FLUI keeps the widget model and drops the second
  runtime.
- **Testing and agents are part of the framework.** Headless tests drive a real application
  through its semantics tree, and the same tree is what `flui mcp` gives an AI agent.

More: [`docs/architecture.md`](docs/architecture.md) (the pipeline as built),
[`docs/crates.md`](docs/crates.md) (every crate and its tier), and
[`docs/adr/`](docs/adr/) (the decision behind each part).

## Try it

You need Rust 1.100 (`rust-toolchain.toml` selects it) and a GPU driver for Vulkan, Metal or
D3D12.

```bash
git clone https://github.com/vanyastaff/flui
cd flui
cargo run --locked --example counter          # the Hello World below
cargo run --locked -p flui-gallery            # every widget, page by page
cargo run --locked --example notes --features material,images   # the tutorial's app
```

To start an application of your own, install the CLI and create a project:

```bash
cargo install flui-cli --locked
flui create my_app
cd my_app
flui run            # hot reload: edit, save, and the window keeps its state
```

[`docs/getting-started.md`](docs/getting-started.md) covers building against a checkout,
choosing the `flui` features (`material`, `cupertino`, `testing`, …), the Web and Android targets
and troubleshooting. [`examples/README.md`](examples/README.md) lists every example.

## Hello World

A piece of state and a button that updates it, the same `CounterView`/`CounterState` shape that
`flui create`'s `counter` template generates. The count is a `Signal`, read in `build` and
written by the button's press through the `ctx` its callback receives:

```rust
//! examples/counter.rs (excerpt)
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

## Roadmap

The next milestone is the **first release on crates.io**. It ships when its readiness gates
pass (render pipeline, the cost of a control, the public API contract, the testing API for
application authors, and the crate names); there is no date before the last gate. The gates
and the user workflow the release must support are in the
[release requirements](docs/plans/specs/release/requirements.md) (written in Russian).

All open work is tracked as GitHub issues under the
[tracking epic #3461](https://github.com/vanyastaff/flui/issues/3461), grouped by area: render
pipeline, widgets and navigation, platforms and input, tooling and agents, architecture debt,
testing and performance. Platform holes are ranked in [`docs/gaps.md`](docs/gaps.md).

## Documentation

| Where | What |
|---|---|
| [The book](https://vanyastaff.github.io/flui/) | Installation, a tutorial that builds a notes app, concepts, recipes, the Flutter-to-FLUI mapping |
| [Getting started](docs/getting-started.md) | Prerequisites, examples, creating an application, features, Web and Android |
| [Architecture](docs/architecture.md) and [crates](docs/crates.md) | The pipeline and the crate tiers as they are on `main` |
| [Testing](docs/testing.md) | Test tiers, headless application tests, performance scenarios |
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
are a place to start. Much of the work here is done by AI agents under the rules in
[`AGENTS.md`](AGENTS.md); people follow the same rules and review process.

## License

Licensed under either the [MIT License](LICENSE) or the [Apache License, Version 2.0](LICENSE-APACHE) at your option. The workspace `Cargo.toml` declares `MIT OR Apache-2.0`.

## Acknowledgments

FLUI is inspired by [Flutter](https://flutter.dev)'s declarative widget composition; structure and mechanisms are designed for Rust. Test files adapted from `packages/flutter/test` name the Flutter test they follow. Flutter is Copyright 2014 The Flutter Authors, BSD-3-Clause; see [`NOTICE`](NOTICE) for the attribution that ships with the affected crates. Flutter is a trademark of Google LLC; FLUI is not affiliated with or endorsed by Google.

[GPUI](https://www.gpui.rs/) (Zed Industries, Apache-2.0) is consulted as a design reference for the platform layer; nothing is copied from it.
