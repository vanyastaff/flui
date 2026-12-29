[← Architecture](architecture.md) · [Back to README](../README.md) · [Testing →](testing.md)

# Crates Map

> **Scope.** This page describes the **current** workspace as it is built today. `flui-material` and `flui-cupertino` have landed; the tiers and the `flui` facade are decided in [ADR-0081](adr/ADR-0081-workspace-tiers-and-reach-facts.md) and [ADR-0088](adr/ADR-0088-official-packages-sdk-and-facade.md).

The FLUI workspace contains 25 crates under `crates/`, the official packages under `packages/` (`flui-material`, `flui-cupertino`, `flui-devtools`), and the `flui` facade, organized into the tier DAG. This page is the canonical inventory: what each crate does, which tier it sits in, and whether it is currently active.

> **Tier assignments here mirror the manifests, which are the authority.** Each crate and the facade declare `[package.metadata.flui] tier`, `tier-kind` and `order`; the root `Cargo.toml` names the tiers in `[workspace.metadata.flui] tiers`, bottom to top ([ADR-0081](adr/ADR-0081-workspace-tiers-and-reach-facts.md)). Every **normal** and build dependency between workspace packages points to a lower tier, or to a smaller `order` in the same tier, unless the dependent lists the edge in `edge-exceptions` with the ADR that removes it; and nothing with a tier depends on a `tier-kind = "tool"` package. Examples and tools declare only `tier-kind = "tool"`. Cargo itself rejects cycles. Dev-dependencies may point anywhere (tests use `flui-testing`) and Cargo permits cycles among them: `flui-view`, `flui-interaction`, `flui-scheduler`, `flui-widgets` and `flui-runtime` each form one with `flui-testing`, and `flui-rendering` one with `flui-objects`. The kind rule ([ADR-0081](adr/ADR-0081-workspace-tiers-and-reach-facts.md) §3, [ADR-0088](adr/ADR-0088-official-packages-sdk-and-facade.md) §2) reads dev edges too: a crate that is neither an official package nor an application names a `tier-kind = "official"` package in no dependency kind, and an official package's normal and build dependencies are `flui-sdk` and the contract crates (`flui-platform`, `flui-protocol`); each refused edge needs the dependent's `edge-exceptions` entry, like a tier refusal. Official packages that build on the SDK live under `packages/`, and a member there is official with no `edge-exceptions`. A crate can also narrow who depends on it in its `[package.metadata.flui]`: `allowed-dependents` for normal and build edges, which is how `flui-log` stays composition-only, how only the host links `flui-native`, and how only the host and the test driver link `flui-runtime` (their dev-dependents are not restricted), and `allowed-dev-dependents` for dev edges, which no manifest lists since the design systems moved to the kind rule. Examples and tools are applications and may depend on anything.

> **Reach.** The rule covers what each crate's resolved graph contains, not just its direct edges ([ADR-0081](adr/ADR-0081-workspace-tiers-and-reach-facts.md) §2): in every root build (the facade under each supported feature combination and each feature alone, every crate at its defaults and with all features), no crate reaches a package its tier forbids in the root `[workspace.metadata.flui.reach]`, or that its own `reach-forbid` adds. A crate that must reach one lists `reach-exceptions = [{ to = "<package>", exit = "ADR-NNNN", reason = "…" }]` (`grant` in place of `exit` for a standing permission): the entry excuses the paths that run through that crate.

> **No process-global state.** A crate keeps no `static` or `thread_local!` outside `#[cfg(test)]`, except immutable data, private `fetch_add`-only 64-bit ID counters, and state of a class [ADR-0097](adr/ADR-0097-no-process-global-state-gate.md) grants (a trampoline, a counter, immutable data, state the process has once, a diagnostic). A `static` an ADR is to remove is debt, listed in [`gaps.md`](gaps.md) with that ADR.

## Tiers

The root `Cargo.toml` lists the tier letters bottom to top in `[workspace.metadata.flui] tiers` and names them in `tier-names` (V values, C contracts, S substrate, R render machine, K spine and runtime, H hosts, pkg official packages and capability crates), and each manifest's `[package.metadata.flui]` gives its crate's `tier`, `tier-kind` and `order`. The tables below group the crates by tier.

The `edge-exceptions` in force are the facade's optional re-exports, `flui → flui-material`,
`flui → flui-cupertino` and `flui → flui-devtools`, each with its exit in
[ADR-0088](adr/ADR-0088-official-packages-sdk-and-facade.md). No official package lists one.

## Tier V — values

The value types have no crate of their own; each lives with its owner ([ADR-0098](adr/ADR-0098-owned-f64-geometry-values.md) §8): geometry in `flui_foundation::geometry`, paint, styling and typography values in `flui-painting`, constraints in `flui-rendering`, gesture details in `flui-interaction`, and platform values (`Brightness`, `Locale`, IME) in `flui-platform`.

| Crate | Purpose |
|-------|---------|
| `flui-foundation` | Framework primitives and the plain-`f64` geometry values in `geometry` (`Point`, `Offset`, `Size`, `Rect`, `RRect`, `Radius`, `EdgeInsets`, `Matrix4`, `Axis`, the device-grid `DevicePoint`/`DeviceSize`/`DeviceRect`, `DevicePixelRatio`, the snap and cover rounding functions and `canonical_bits`; [ADR-0098](adr/ADR-0098-owned-f64-geometry-values.md)); `ChangeNotifier` / `Listenable`, `Id` system, `Key`, the `observe` tree-observer seam (ADR-0040) + `RebuildReason`, the shared structured-field vocabulary in `diagnostics`, error helpers. There is no `BindingBase` — the ambient-singleton machinery it backed was retired workspace-wide. Emits `tracing` events; owns no subscriber. |
| `flui-macros` | Proc-macro crate for framework derives and generated boilerplate |

## Tier C — contracts

| Crate | Purpose |
|-------|---------|
| `flui-protocol` | The vocabulary shared with tests, devtools and agents ([ADR-0095](adr/ADR-0095-agent-protocol-schema-crate.md)): `SemanticsRole`/`SemanticsAction` (re-exported by `flui-semantics`) and the ADR-0080 wire `Role`/`ActionName`/`Checked` (used by `tools/desktop-mcp`); `serde`/`schemars` behind features, and the `testing` kit (`testing::ScriptedPipe`) behind `testing`. No workspace dependency. |
| `flui-platform` | Platform contracts with no OS code ([ADR-0082](adr/ADR-0082-platform-api-contract-crate.md)): the per-window contract `PlatformWindow`, the capability traits (`PlatformTextInput`, `PlatformHaptics`, the `transfer::data` transport), the clipboard's vocabulary, the display snapshot vocabulary (`DisplaySnapshot`, `DisplayId`, `RefreshPeriod`, ADR-0236) and the window and input vocabulary. It is grouped by area (ADR-0151 §2): `window`, `input`, `text`, `transfer`, `preferences`, `haptics`, `display`, `capability` and `notice`, beside `unsupported`, `system_chrome`, `storage`, `target_platform` and the services that are not an area. Each name has one path: the everyday names at the root (`flui_platform::WindowOptions`), the rest in an area's public module (`flui_platform::input::pointer`, `flui_platform::text::store`, `flui_platform::transfer::drag`, `flui_platform::window::os_options`). Names no OS, winit, AccessKit or tokio type and has no `unsafe`, so a crate or plugin that programs against a capability links none of the backends (tier C plus its own `reach-forbid` of `accesskit` and `tokio`). `Platform` and `HostWindow` (a `PlatformWindow` plus its AccessKit accessibility bridge) stay in `flui-native`, sealed, and it re-exports none of the contract's names: each has its one path here. |

## Tier S — substrate

These crates compose the rendering and platform substrate largely without knowing about each other. Interaction owns the owner-local text-input state and names the OS-facing capability through `flui-interaction → flui-platform` (tier C), not through the backends ([ADR-0037](adr/ADR-0037-presentation-ownership-domains.md), [ADR-0082](adr/ADR-0082-platform-api-contract-crate.md)).

| Crate | Purpose |
|-------|---------|
| `flui-log` | Composition-only cross-platform logging backend: desktop `fmt` (optionally hierarchical), Android logcat, Apple unified logging, browser console/performance timeline, behind an explicit subscriber-ownership policy. **No framework crate but `flui-app`, `flui-cli` and the facade may link it** (examples, being applications, may) — framework crates use `tracing` directly, and its manifest's `allowed-dependents` states that. |
| `flui-scheduler` | Frame scheduling, microtasks, task prioritization. Narrows to logical update phases, tickers, callback ordering, and owner-local post-frame behavior; presentation clocks and raster backpressure move to presentation/runtime ownership. |
| `flui-painting` | `Canvas` API, `DisplayList`, paint commands, text recording; owns the paint values (`paint`: `Paint`, `Path`, shaders, `BlendMode`, `Clip`, images), `styling` (`Color`, borders, `BoxDecoration`, gradients, shadows), `typography` (`TextStyle`, spans) and `Alignment`, `BoxFit`, `BoxShape`, `TextBaseline` |
| `flui-interaction` | Hit-testing, gestures, focus, pointer events, owner-local text input |
| `flui-semantics` | Accessibility tree (semantics nodes, focus, labels) |
| `flui-animation` | curves, tweens, controllers, implicit animations (re-enabled for the Core.1 transition widgets) |
| `flui-assets` | The decoded-image cache: byte-budgeted, shared image loads on the caller's lanes |

## Tier R — render machine

`flui-objects` sits above `flui-rendering` within this tier (orders 3 and 2) and strictly below `flui-view`: the real production graph is `flui-rendering ← flui-objects ← flui-view ← flui-widgets`. The `flui-objects → flui-rendering` edge is the order rule at work — the same tier points to the smaller `order` — not an exemption; the inverse (`flui-rendering → flui-objects`) is refused.

| Crate | Purpose |
|-------|---------|
| `flui-layer` | Layer composition tree (compositor input) |
| `flui-engine` | GPU pipeline (build → layout → paint → composite). Owns all `wgpu` state. |
| `flui-rendering` | `RenderObject`, `RenderBox<Arity>`, layout protocol, paint context |
| `flui-objects` | Concrete `RenderBox` / `RenderSliver` catalog. Wrapped by `flui-widgets`, and named directly by `flui-view` for framework machinery whose element and render halves cooperate (`RenderLayoutBuilder`, `RenderSliverList`, `RenderSliverGrid`) |

## Tier K — spine and runtime

| Crate | Purpose |
|-------|---------|
| `flui-view` | View + Element tree, `BuildContext`, view trait |
| `flui-widgets` | User-facing widget catalog (configuration objects over `flui-objects`); owns the `Localizations`/`Directionality`/`WidgetsLocalizations` ambient-theming and localization substrate |
| `flui-runtime` | The frame runtime of [ADR-0083](adr/ADR-0083-one-frame-transaction-in-flui-runtime.md): the UI runtime and the per-presentation machinery it drives, moved out of `flui-app` in steps (the ADR's `## Migration`). Holds the UI runtime core (`UiRuntime`, `PresentationState`, the presentation forest, lifecycle, frame-failure reporting, `RenderingBinding`), the held-input lane, the semantics host, the commit epoch, the performance-stats window, the frame sink seam (`FrameSink`, `SubmitVerdict`), the frame transaction every runner drives (`UiRuntime::pump`, `pump_background`), each UI runtime's `TextContext` over the app's font collection ([ADR-0416](adr/ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md)) and the execution services (ADR-0047); the dispatch layer (`OwnerHost`) is still to move. Internal (not an embedder API), except the execution host-injection seam (`HostExecutors` and its companions) and the frame-failure report types, which `flui-app` and the facade re-export and which carry the Stable promise (ADR-0089 §1); `flui-app` and the test driver `flui-testing` are its only allowed normal dependents (`allowed-dependents`), and its normal graph reaches no platform backend, windowing, GPU or engine crate, nor the widget catalog (`reach-forbid = ["flui-widgets"]`): the root scopes it installs come from `flui_view::environment`, and the catalog's keyboard bindings from the composition root's `flui_widgets::app_root`. A UI runtime reads its time from one `ClockSource`, so a test driver's manual clock drives its frame time, gesture deadlines and produce gate. |
| `flui-sdk` | The package-author surface of [ADR-0088](adr/ADR-0088-official-packages-sdk-and-facade.md): whole-module re-exports (`animation`, `foundation`, `geometry`, `view`, `widgets`) and curated `platform`/`interaction`/`painting`/`rendering` subsets at the facade's paths, plus the Evolving `pipeline` (render internals) and `hooks` (development hooks: the plugin ABI of `flui-hot-reload`'s dlopen path) modules; the same items as the facade's, never wrappers. Evolving, versioned `0.N` apart from the train. Its normal graph reaches no host, engine or GPU crate. `flui-material`, `flui-cupertino` and `flui-devtools` build on it alone. The FLUI derives resolve through it first, so a package on the SDK alone can use the view, inherited, animation and `Inspect` derives. The train guard it relies on is `flui-foundation`'s `links = "flui_train"`. |
| `flui-testing` | The workspace's **test-support** package, above the runtime and the widget catalog (ADR-0083 §4): `scenario::Tester`, the application test API the facade re-exports as `flui::testing::scenario`, finds, acts and expects through a window's development agent (ADR-0400; the `tester::Tester` it replaces, at `flui::testing`'s root, is deprecated until its users move); `HeadlessHost` hosts a `UiRuntime` over a headless window and sink and pumps its frame transaction on a virtual `ManualClock`; the widget harness (`widgets::lay_out`, `widgets::harness::mount`) runs every frame through it. Presentations at independent cadences are separate hosts. Virtual time, fake platform capabilities, deterministic replay, accessibility queries, the text-store kit and golden helpers belong here. Runtime and framework crates take *development* edges into it only, and `flui-widgets` forbids reaching it. |

## Tier pkg — official packages and capability crates

| Crate | Purpose |
|-------|---------|
| `flui-material` | The Material Design 3 widget catalog: `ThemeData`, `ColorScheme` and `TextTheme` published by `Theme`, the `MaterialApp` shell, and the M3 controls, bars, dialogs, fields, lists and tabs. An official package under `packages/flui-material`: its only FLUI dependency is `flui-sdk`, through which it implements `flui-widgets`' `InheritedTheme` trait |
| `flui-cupertino` | The iOS-style (Cupertino) widget catalog: `CupertinoColors` and `CupertinoDynamicColor`, `CupertinoThemeData` published by `CupertinoTheme`, the `CupertinoApp` shell with the parallax page slide, `CupertinoButton`, `CupertinoNavigationBar` with `CupertinoPageScaffold`, `CupertinoTabBar` with `CupertinoTabScaffold`, `CupertinoActivityIndicator` and `CupertinoPageControl`. An official package under `packages/flui-cupertino`: its only FLUI dependency is `flui-sdk`; independent sibling of `flui-material` (ADR-0028 — neither depends on the other) |
| `flui-devtools` | Profiler, timeline, inspector counters and the gesture inspector. It opens no endpoint: the driver agent is `flui-app`'s ([ADR-0239](adr/ADR-0239-every-debug-app-hosts-the-driver-agent.md)). An official package under `packages/flui-devtools`: its one FLUI dependency is `flui-sdk` (`foundation`'s ids for the capture and the timeline, `foundation::observe` for the inspector's ADR-0040 seam); its capture reads the framework's frame spans and frame telemetry through `tracing`. It holds the seam's end-to-end test and the observer-overhead bench |
| `flui-hot-reload` | Runtime half of hot reload: `DynLib`, the image hook that maps application code (ADR-0394) and the scene plugin's `HotReloadDriver` and ABI (dlopen). The dev-time watcher lives in `flui-cli` |
| `flui-system` | The first capability crate of [ADR-0154](adr/ADR-0154-capability-crates.md), reached as `flui::services::system` behind the facade's off-by-default `system` feature (`flui add system` enables it; `[package.metadata.flui.capability] plugin = "SystemPlugin"`): the `Launcher` from `flui_platform::launch` (open a URI or a file, reveal, trash; `ExternalUri` holds the scheme policy), file dialogs and the message box (`FileDialogs`, `MessageBoxes`, one dialog per window), `Share`, `Autostart`, `GlobalShortcuts`, the launcher entry (`TaskbarEntry`), the user's folders (`UserDirs`), the Windows `JumpList`, `Os` (what the system is), `Grants` (a pick reacquired after a restart), `Secrets` (a token or a password the system keeps encrypted) and `Notifications` (a press on one opens a link of the application), each registered by `SystemPlugin`. Which platform provides which service is in [gaps](gaps.md#the-os-shell-services-exist-on-windows-and-macos-and-partly-on-ios-linux-android-and-the-web); a service a platform lacks answers `Unsupported`, never a stand-in. The providers' rules and threads are in its [`ARCHITECTURE.md`](../crates/flui-system/ARCHITECTURE.md). Its `testing` kit scripts every service (`ScriptedSystem`) or runs the portal providers on a private bus (`PortalOnBus`). The kind rule: only the facade names a capability crate, through an optional normal dependency and a feature that enables exactly it (`system = ["dep:flui-system"]`); its normal dependencies are the contract crates and the SDK, and `[reach.kind.capability]` keeps the host, engine, winit, wgpu and tokio out of its reach. |

## Tier H — hosts

| Crate | Purpose |
|-------|---------|
| `flui-native` | The core host: native hosts (Win32, AppKit, UIKit, Android, the Web, Wayland, X11) and the headless host, with the host-facing `Platform` / `HostWindow` surface, laid out by feature (ADR-0151 §10: `hosts/`, `owner/`, `version/`, `storage/` and a directory per feature, each its model beside one file per platform); the contracts it implements, `PlatformWindow` among them, live in `flui-platform`. Sole home of OS-specific code. **Only `flui-app` may depend on it** (its manifest's `allowed-dependents`; examples and tools are exempt) — its accessibility bridge implements `PlatformAccessibility`, which lives in `flui-semantics` ([ADR-0082](adr/ADR-0082-platform-api-contract-crate.md) §2). `NativeExecutor` is the runtime its hosts run their IO on, lent by its creator (ADR-0327 §3); `Platform` has no executor (background work is [ADR-0272](adr/ADR-0272-widgets-run-background-work-through-a-capability.md)'s seam). |
| `flui-app` | App runner, root widget, application lifecycle. The **composition root**: runners, platform wiring and the raster host. The frame runtime is moving from it into `flui-runtime` ([ADR-0083](adr/ADR-0083-one-frame-transaction-in-flui-runtime.md), which supersedes ADR-0041's two-consumer gate): the UI runtime core has moved; the UI runtime dispatch layer and the loop-scoped `AppRuntime` are still here, and render the UI runtime through the raster host's window slots on every runner, the web's included (ADR-0305). Owns **no design tokens** ([ADR-0042](adr/ADR-0042-theming-ownership.md)); it names no reload tool, and reaches hot reload only through a `DevReloadHook` the application installs ([ADR-0311](adr/ADR-0311-development-reload-is-a-hook-the-application-installs.md)), and no devtools crate. It hosts the driver agent itself ([ADR-0239](adr/ADR-0239-every-debug-app-hosts-the-driver-agent.md)): a debug build, or one with the `driver` feature, serves its windows over a named pipe or Unix socket when the launch names one, with no application code; further `DevAgentHook`s an application installs run beside it. |
| `flui-driver` | Drives a running FLUI app for tests, people and agents ([ADR-0238](adr/ADR-0238-flui-driver-protocol.md), [ADR-0400](adr/ADR-0400-a-test-is-one-tester-over-a-connection-and-every-claim-has-one-instrument.md)): `Driver`, `Window`, `ElementLocator`, `Element` and the retrying `expect` locate by semantics, compose the gestures (`element.tap`, `element.type_text`, …) from the agent's methods, wait on the app's frame timeline and end in a `Report` with a `pass`, `fail` or `cannot_verify` verdict; the `headless` feature runs the same calls in process. ADR-0400 replaces that handle API and the feature: `Driver` becomes `Device`, the `flui_protocol::client::Connection` that `flui_testing::Tester` runs a scenario over, the agent answers gestures on the synthetic and semantic paths, and a headless run is `flui_testing::Headless` ([gaps](gaps.md#accepted-adr-sections-not-built-yet)). It also holds the captures, baselines and traces. It reaches the app's agent over a local socket (a launched or attached app) or a BiDi session, and delivers OS input through a `Lane` on a worker thread: never by default, announced, guarded by the lane's `ActivityGuard`, refused on a shared desktop without one, one session at a time on a host. Its lane on Windows (`lane::windows`) sends `SendInput` and synthetic touch and pen, reads the window through UI Automation against the app's own tree, captures it through Windows Graphics Capture, and runs a launched app in a kill-on-close job; its lane on macOS (`lane::macos`) posts Quartz events to the app's process, reads the window through the accessibility API against the app's own tree, and captures it through ScreenCaptureKit; on Unix a launched app leads a process group of its own, which ends with the session. Evolving, versioned `0.N` apart from the train. A client of the app, never linked into one: it reaches neither `flui-native` nor `flui-app` (`reach-forbid`), and only `flui-cli` takes a normal edge to it (`allowed-dependents`; applications, tools and dev-dependencies are not restricted). |
| `flui-cli` | The `flui` CLI: `create`/`run` (hot reload with hot-keys)/`build`/`doctor`/`devices`/`emulators`, one output policy (`--json`, `--quiet`, `--non-interactive`) and a documented exit-code table. The per-target build pipeline (Android/iOS/desktop/web) lives in its own `src/build/` module; names `flui-hot-reload` only as a path dev-dependency (the env-var contract test); no edge to `flui-devtools`. |
| `flui` | The root package / app-author facade. Feature-selective, nothing on by default: `material`, `cupertino`, `native` (the escape hatch `flui::native`, Evolving); `localizations` is empty and deprecated. A module whose feature is off is absent, not empty. Every supported combination is compiled in isolation by CI's `feature-matrix` job, so a combination cannot pass through workspace feature unification. |

## Examples and Tools

| Member | Status | Purpose |
|--------|--------|---------|
| `examples/desktop_scene` | Hot-reload-aware desktop scene plugin |
| `examples/web_demo` | Web/WASM platform demo (`cdylib`) |
| `examples/painting_demo` | Web/WASM `Canvas` painting demo through `CustomPaint` (`cdylib`) |
| `examples/gallery` | The widget gallery: a page of stories for each widget of the three catalogs, and the test that accounts for every name a catalog root exports ([ADR-0409](adr/ADR-0409-every-catalog-widget-has-a-gallery-page-held-by-the-gallerys-own-test.md)) |
| `examples/showcase` | The README's screens and hero, held as goldens, operated and filmed by its `showcase_it` suite (`--features golden`) |
| `tools/desktop-mcp` | MCP server that drives desktop apps from the outside (windows, screenshots, UI Automation, real input) for agent testing |
| `tools/flui-inspector` | The window `flui inspect` opens beside a running app: its trees joined to each other, its picture with what a click hits, the properties of a node, and its last frames with what led to each; or, with `--trace`, the steps of a recorded driver session with the window before and after each; built on the facade and `flui-driver` |
| `tools/test-desktop` | The program nextest starts each Windows test through, on a desktop of its own (ADR-0355) |
| `tools/red-checks` | Applies the break that a test's `Red-check:` diff names and runs the test, which must fail ([testing](testing.md#a-break-a-test-names)) |

## Build Order

The workspace builds bottom-up automatically. For manual incremental builds:

```bash
cargo build -p flui-foundation
cargo build -p flui-log
cargo build -p flui-native
# ... continue up the tiers
cargo build -p flui-app
```

## Adding a New Crate

A new crate is a topology change, so it starts with the contract, not the directory: a crate is a boundary, not a feature ([ADR-0081](adr/ADR-0081-workspace-tiers-and-reach-facts.md)). A crate created before its boundary is known freezes a guessed one, so the ADR that places it names what it owns and what its normal graph may not reach — `flui-runtime`, for example, was created by [ADR-0083](adr/ADR-0083-one-frame-transaction-in-flui-runtime.md), which justifies it by one production consumer plus the test driver that is to run the same frame (`flui-testing` takes that edge: its `HeadlessHost` drives the UI runtime's pump).

1. Decide its tier, kind and order from what it depends on: a dependency points to a lower tier, or to a smaller `order` in the same tier. The kind states what it promises ([ADR-0081](adr/ADR-0081-workspace-tiers-and-reach-facts.md) §3).
2. Add the directory under `crates/<flui-name>/` (an official package that builds on `flui-sdk` alone goes under `packages/<flui-name>/`, with `tier-kind = "official"` and no `edge-exceptions`) with a standard layout (`Cargo.toml`, `src/lib.rs`, `src/error.rs`). The manifest inherits the shared `[workspace.package]` keys and the workspace lints, and declares `[package.metadata.flui] tier`, `tier-kind` and `order` (unique in the tier) (plus `wasm = false`, with the reason beside it, if it cannot build for wasm32).
3. Add the path to `[workspace.members]` in the root `Cargo.toml`.
4. Read the manifest against the rules above: a tier, kind and order, an order no other crate of the tier has, dependencies that point down the tier order, the workspace keys and lints, and for a capability crate no build script without `links`. No program checks them before the first release ([ADR-0371](adr/ADR-0371-before-the-first-release-no-xtask-gate-holds-a-rule-about-the-sources.md)); the `checks` job in `ci.yml` does check that a crate with `autotests = false` compiles every top-level `tests/*.rs` file.
5. Update this page (`docs/crates.md`) and the tier diagram in [`architecture.md`](architecture.md), the human-readable graph. If agents need rules for it that the code does not show, add them to its area file under [`docs/agents/`](agents/) and its path to the matching `.claude/rules/` file.

## See Also

- Root `Cargo.toml` `[workspace.metadata.flui] tiers` — the tier names each crate's `[package.metadata.flui] tier` names, bottom to top
- [ADR-0081](adr/ADR-0081-workspace-tiers-and-reach-facts.md) — tiers, kinds and the tier rule
- [ADR-0041](adr/ADR-0041-workspace-topology-contract.md) — the superseded workspace topology contract whose `allowed-dependents` mechanism lives on
- [Architecture](architecture.md) — frame pipeline + tier DAG (current state)
- [Getting Started](getting-started.md) — build and run instructions
- [`AGENTS.md`](../AGENTS.md): the rules every contributor and agent follows
