[← Getting Started](getting-started.md) · [Back to README](../README.md) · [Crates →](crates.md)

# Architecture

FLUI combines two patterns: a **Layered Modular Workspace** (workspace structure) and a **tree pipeline** (runtime data flow: View → Element → RenderObject → Layer, with Semantics alongside). The first tells you *what may depend on what*; the second tells you *how a frame is built, laid out, and painted*.

The decision behind each part is an ADR in [`adr/`](adr/), and each crate's `ARCHITECTURE.md` holds its invariants. This page is the high-level orientation.

Input observation belongs to the resolved presentation. Before Keyboard or IME
dispatch, the runtime delivers that presentation's frozen measured pointer
prefix without advancing a frame or ending contacts; reentrant newer motion
stays pending and the first failure remains authoritative across the accepted
input round ([ADR-0163](adr/ADR-0163-presentation-owned-pointer-resampling.md)).
Keyboard keeps its admitted active presentation through callback focus changes;
layout and paint retain their ordinary frame transaction.

This page describes the architecture as it is. The decisions that set the target (ADR-0081 to ADR-0098) are in [`adr/`](adr/); some of those ADRs are accepted in part and the rest are Proposed, and each ADR's `Status` line says which.

## Layered Modular Workspace

The crates under `crates/` and the `flui` facade form a strict directed acyclic graph (DAG). Dependencies flow downward only; circular dependencies are forbidden. Each crate exposes its public API exclusively through `lib.rs` (and an optional `prelude` module). Internal modules default to `pub(crate)`.

Each crate's manifest declares a tier, its kind and its order (`[package.metadata.flui] tier`, `tier-kind`, `order`); the root `[workspace.metadata.flui] tiers` names the tiers bottom to top. The diagram below is read from those manifests, grouped by tier, with each crate's `order` in brackets:

```
tier pkg ── flui-material [1], flui-cupertino [2], flui-devtools [3],
        │    flui-hot-reload [4], flui-system [5], flui-webview [6],
        │    flui-video [7]
        │    (official packages on the SDK: material, cupertino,
        │     devtools; flui-system, flui-webview and flui-video
        │     are the capability crates)
        │
tier H  ── flui-native [1], flui-app [2], flui-driver [3], flui-cli [4],
        │    flui [5], flui-embed [6]
        │    (flui-native = the core host; only flui-app depends on it;
        │     flui-driver = the driver's client, never linked into an
        │     app: it reaches neither flui-native nor flui-app;
        │     flui-embed = the host of an application's own loop: it
        │     reaches neither of the two either;
        │     flui = the facade, the root package)
        │
tier K  ── flui-view [1], flui-widgets [3], flui-runtime [4],
        │    flui-sdk [5], flui-testing [6]
        │    (flui-view = View/Element, BuildContext, reconciliation,
        │     signals; flui-testing = the test driver, dev edges only)
        │
tier R  ── flui-layer [1], flui-rendering [2], flui-objects [3],
        │    flui-engine [4]
        │    (objects → rendering, never the reverse;
        │     flui-engine = the one wgpu grant)
        │
tier S  ── flui-log [1], flui-scheduler [2], flui-painting [3],
        │    flui-interaction [4], flui-semantics [5],
        │    flui-animation [6], flui-assets [7]
        │    (flui-log = the subscriber backend; flui-app depends on
        │     it, and its allowed-dependents also admit flui-cli and
        │     the facade)
        │
tier C  ── flui-platform [1], flui-protocol [2]
        │    (flui-platform = platform contracts, no OS code;
        │     interaction → platform, platform → platform-api;
        │     flui-protocol = semantics and agent-protocol vocabulary,
        │     semantics → protocol)
        │
tier V  ── flui-macros [3], flui-foundation [4]
             (the foundation's `geometry` holds the plain-f64
              value types; no value-types crate, ADR-0098)
```

**The manifests state the rule.** Each crate declares its tier, kind and order in its manifest, and every **normal** and build Cargo edge follows them: a dependency points to a lower tier, or to a smaller `order` in the same tier, unless the dependent lists the edge in `edge-exceptions` with the ADR that removes it, and nothing with a tier depends on a `tier-kind = "tool"` package. Cargo rejects cycles itself. No program checks the rest before the first release: a change is read against it ([ADR-0371](adr/ADR-0371-before-the-first-release-no-xtask-gate-holds-a-rule-about-the-sources.md)). See [ADR-0081](adr/ADR-0081-workspace-tiers-and-reach-facts.md). Dev-dependencies may point anywhere — a test fixture is not an architectural claim — except where the kind rule reads them ([ADR-0081](adr/ADR-0081-workspace-tiers-and-reach-facts.md) §3, [ADR-0088](adr/ADR-0088-official-packages-sdk-and-facade.md) §2): only applications name an official package (`tier-kind = "official"`: `flui-material`, `flui-cupertino`, `flui-devtools`, `flui-hot-reload`), in any dependency kind; any other crate that does lists the edge in its `edge-exceptions` (today only the facade), and one official package names another only through such an entry, so the two design systems name each other in no kind ([ADR-0028](adr/ADR-0028-design-system-decoupling-contract.md)).

Note on value types: there is no value-types crate. Geometry (`Point`, `Offset`, `Size`, `Rect`, `Matrix4`, the device-grid types, `DevicePixelRatio`) lives in `flui_foundation::geometry`, a leaf crate with no internal-crate runtime deps; paint, styling and typography values in `flui-painting`; constraints in `flui-rendering`; gesture details in `flui-interaction`; and platform values in `flui-platform`. Logical lengths are plain `f64`, with no unit wrapper ([ADR-0098](adr/ADR-0098-owned-f64-geometry-values.md)).

See [`crates.md`](crates.md) for the full inventory and current status of each crate.

### Why this structure?

- **An upward edge builds.** Cargo rejects a dependency *cycle* at build time, but an upward edge that does not close a cycle (`flui-rendering → flui-devtools`, say) builds fine, so a new dependency is compared with each manifest's declared tier and order when the change is read.
- **Public API discipline scales.** A consumer cannot reach into another crate's internals because they are `pub(crate)`. Reviewers reject changes that expose internals "just to make it compile" — that is the signal an abstraction is wrong.
- **Backends slot in via traits.** `Platform`, `RenderBox`, and similar are extension points. Implementations live in dedicated crates, not in widget code.

## Tree Pipeline

Every frame, data flows through the trees in a fixed order (the Semantics tree is built alongside, from the render tree):

```
View Tree        ──build──▶   Element Tree   ──layout──▶   Render Tree   ──paint──▶  Layer Tree  ──submit──▶  GPU
(immutable)                   (mutable state)              (RenderBox)                (composition)            (wgpu)
```

| Phase | Owner | Input | Output | Constraint |
|-------|-------|-------|--------|------------|
| Build | `BuildOwner` | dirty `View` nodes | reconciled `Element` tree | `View::build()` is pure — no I/O, no external mutation |
| Layout | `FramePass<Layout>` | `Constraints` | `Size` per `RenderBox` | Single-pass O(n) where possible (constraints down, sizes up) |
| Paint | `FramePass<PaintPhase>` | `RenderBox` tree | `DisplayList` → layers | Recording is in `flui-painting`; GPU submission in `flui-engine` |

The pipeline is **on-demand**. The platform event loop blocks until something arrives or the deadline the application asked for passes, and a frame runs only when something asks for one: a dirty tree (`mark_needs_layout`, `mark_needs_paint`), or work that waits for a frame (a running animation, a woken async task, an `end_of_frame` waiter), which asks the scheduler for a frame even when no tree is dirty. A render loop that polls every frame is not an accepted design.

### Threading & ownership model

One owner thread hosts every UI runtime ([ADR-0266](adr/ADR-0266-one-owner-thread-ui-runtimes-isolate.md)). A `UiRuntime` is a unit of isolation, not of parallelism: an `!Send + !Sync` single-writer owner of its state, keys and scheduling, run in turn with the others. A value stays on the owner thread unless its signature names what crosses ([ADR-0323](adr/ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)). What crosses a thread is the bounded typed mailboxes committed at Idle and the owned `SceneSnapshot` handed to the raster executor, one per `GpuContext` ([ADR-0091](adr/ADR-0091-one-owner-thread-isolated-realms-raster-thread.md), [ADR-0305](adr/ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md)); decode, shaping, IO and raster run in parallel outside the UI transaction. The ownership levels are [ADR-0027](adr/ADR-0027-owner-affine-ui-realms.md)'s, and the owner-local surface and its `Send` gates are [ADR-0136](adr/ADR-0136-owner-local-ui-surfaces.md)'s.

## Type-Safe Children: the Arity System

A `RenderBox` declares its child count as an associated type, `type Arity`, drawn from the sealed `flui_foundation::Arity` markers; the layout context it receives, `BoxLayoutContext<'_, A, PD>`, is typed by that arity.

| Arity | Children | Used by (for example) |
|-------|----------|---------|
| `Leaf` | 0 | `RenderImage`, `RenderColoredBox` |
| `Optional` | 0 or 1 | — |
| `Single` (`Exact<1>`) | exactly 1 | `RenderCustomSingleChildLayoutBox` |
| `Exact<N>`, `AtLeast<N>`, `Range<MIN, MAX>` | a fixed count, a minimum, a range | — |
| `Variable` | 0..n | `RenderFlex`, `RenderFlow`, `RenderListBody` |

```rust
impl RenderBox for RenderCustomSingleChildLayoutBox {
    type Arity = Single;
    type ParentData = BoxParentData;

    fn perform_layout(&mut self, ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>) -> RenderResult<Size> {
        // ...
    }
}
```

A box of one child, or of several that it lays out in their order, is moving to a second form, which has no arity and no `perform_layout`: a struct of what it is configured with, whose `Render::Children` names the kind of children and whose one `BoxLayout::layout` body lays the children out and answers every question about the size ([ADR-0521](adr/ADR-0521-a-render-object-writes-its-layout-once-and-a-question-about-its-size-runs-the-same-body.md)). `RenderPadding`, `RenderAlign` and, over two children, `RenderMask` are written so.

## ID Offset Pattern

Slab-based storage uses 0-based indices internally. Every public ID has a niche (a `NonZero*` payload), so `Option<Id>` costs no extra space, but only the plain slab-backed IDs are the slot plus one. There are three shapes:

- **Plain IDs** (`flui_foundation::id`) wrap a `NonZeroUsize` and address slab storage (`ViewId`, `LayerId`, `SemanticsId`): the slot plus one, so insert `slab_index + 1`, look up `id.get() - 1`.
- **Minted IDs** (`flui_foundation::sequence`) have no slot behind them (`ListenerId`, `FrameCallbackId`, `PressId`, `InputSequenceId`): an opaque `NonZeroU64`, 64-bit on every target, whose only constructor is the `IdMint` family (`IdMint` owner-local, `AtomicIdMint` where two threads mint one domain). No value is built from a number, an id is never issued twice, and an exhausted mint refuses, typed (`IdExhausted`), forever.
- **Generational IDs** (`flui_foundation::id`: `ElementId`, `RenderId`, `UiRuntimeId`, …) pack the slab index with a non-zero value the owning tree steps at each release, in a `NonZeroU64` whose top bit is reserved for a domain tag (a synthetic semantics identity sets it; ADR-0320), so an id held across a slot's reuse fails the check instead of addressing the new occupant. A plain key holds a 31-bit `Generation` above a 32-bit slot. A `RenderId` is sealed (ADR-0565): a 12-bit seal its owner leased, a 25-bit `Count` and a 26-bit slot, so an id of one owner resolves in no other; outside its owner it is named by its `SlotName`. They have no `get()`; the owning tree's accessors use `.index()` (0-based). A slot never returns to circulation under a value an id has carried: `RenderTree` and the signal arena retire a slot whose generations or counts are exhausted, and `ElementTree` refuses that removal with a panic before any teardown.

```rust
let slab_index = self.nodes.insert(node);
let id = ViewId::new(slab_index + 1);
self.nodes.get(id.get() - 1);
```

## Platform Abstraction

`flui-native`, the core host, exposes one `Platform` trait over its native and headless hosts:

```rust
// Sealed: `HostPlatform<H>` over a host's table is its one implementation. It stays on its
// owner thread (ADR-0327); another thread reaches it through its `PlatformProxy`.
pub trait Platform: sealed::Sealed + 'static {
    // Lifecycle
    // The handler hears and answers what the platform has for the application:
    // its bootstrap, the quit, a reopen, a session end, a notice, the exit
    // policy and the wake deadline.
    fn run(self: Box<Self>, handler: Rc<dyn AppHandler>) -> Result<(), PlatformError>;
    fn quit(&self);

    // Windows + displays
    // The handler hears everything the window delivers, from its first event on.
    fn open_window(
        &self,
        options: WindowOptions,
        handler: Rc<dyn WindowHandler>,
    ) -> Result<Rc<dyn HostWindow>, OpenWindowError>;
    fn display_snapshot(&self) -> Result<DisplaySnapshot, PlatformError>;

    // Input
    fn clipboard(&self) -> Rc<dyn NativeClipboard>; // a read answers through a Resolver (ADR-0152)

    // Metadata
    fn name(&self) -> &'static str;
    // ... plus file pickers, app activation, exit re-evaluation, preferences and data dirs
}

// AppHandler, the core host's trait, implemented by flui-app and by code that drives a host directly: ready(OwnerPlatform),
// quit_requested, quit_asked (a QuitAnswer), reopen, session_end, host_notice, exit_policy (an ExitAnswer), wake_deadline (ADR-0254 §4).
let platform = current_platform()?; // Result<Box<dyn Platform>, PlatformError>
```

Each host is a table (`flui_native::host::Host`: one type per position of the closed list, `Absent<F>` where a platform has none), and `HostPlatform<H>` is the one implementation of `Platform` over it (ADR-0151 §10). The crate is laid out by feature: `hosts/` (the tables), `owner/` (the owner thread and each platform's loop), `version/` (the OS version floors and the gates above them, ADR-0244), `storage/`, and one directory per feature of the closed list (`window`, `input`, `text`, `display`, `clipboard`, `drag`, `accessibility`, `haptics`, `preferences`, `lifecycle`), each its model beside one file per platform; ADR-0151 §10 says which of them may name which. Hosts: `WindowsPlatform` (Win32), `MacOSPlatform` (AppKit), `WebPlatform`, the Android host (started over the Activity by `android_platform(app)`), `IOSPlatform` (UIKit), `HeadlessPlatform` (CI / tests), `WaylandPlatform` and `X11Platform` (the `wayland` and `x11` features, both in `desktop`), between which `current_platform()` picks on Linux by the session (ADR-0151 section 11). The two Linux hosts share the Linux files of their features: the displays (`crates/flui-native/src/display/linux/`), the login-manager and memory-pressure notices (`lifecycle/linux.rs`), the Settings portal (`preferences/linux.rs`) and AT-SPI (`accessibility/linux.rs`). The platform backends' types (`windows::*`, `objc2::*`/`objc2-app-kit::*`/`objc2-ui-kit::*`, `wayland_client::*`, `x11rb::*`) stay inside this crate: no public path names one (ADR-0151 §8, on every host target), a raw handle leaves through `raw-window-handle`, and an OS's extras are extensions of `HostWindow`. Two narrow Windows FFI sites live elsewhere: `flui-hot-reload`'s library loading (`LoadLibraryW`/`GetProcAddress`, `src/dynlib.rs`) and `flui-cli`'s handle-inheritance and private session-file calls (`SetHandleInformation` in `src/proc.rs`, process-token SID lookup and `CreateFileW` DACL staging in `src/agent/`). The current user's SID that `flui-app`'s driver agent puts in its pipe's security descriptor comes from `flui_native::current_user_sid` (`src/process.rs`). The Apple backends both use the `objc2` binding family: macOS/AppKit and iOS/UIKit alike; the older `cocoa`/`objc` crates this backend used are gone (ADR-0071).

Text shaping is **not** a `Platform` method: a platform text-system binding (`PlatformTextSystem`) is deliberately absent. `flui-painting` shapes text with Parley over a per-UI runtime `TextContext`: `TextPainter` measures a paragraph, paints the runs of the same layout and answers carets and selection from it ([ADR-0416](adr/ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md)); `flui-engine` rasterizes the runs' glyphs through `flui-painting`'s `FontRasterizer` into its own glyph atlas.

## Confinement of `unsafe`

The workspace sets `unsafe_code = "warn"`: outside the OS bindings each use carries an `#[expect]` with its reason, and every block a `// SAFETY:` comment with the invariant it relies on. A crate whose shipped code needs none says so to the compiler, with `#![forbid(unsafe_code)]`, or with `deny` where a `flui-view` macro writes the adopter entry of a development build. Those are the widget catalog, the design systems, painting, the platform contract, the runtime and every other crate not named here. `flui-app` only passes on the promises of the pipeline cache and of a loaded scene, and `flui-macros` writes the entry points of the libraries below. An application needs none either, unless it lends the engine memory of its own.

What the rest takes on trust, and who checks it:

| Where | What it trusts | Checked by |
|-------|----------------|------------|
| Memory FLUI manages itself: the frame arena (`flui-foundation`, `arena/`), the slots of the render tree (`flui-rendering`, `storage/node_slab.rs`) and the guard of an OS callback (`flui-foundation`, `panic/os_boundary.rs`) | the rules in each module's own comment | Miri, in the full lane; the arena's allocator also by Kani, once a week, for every order of the calls its harnesses bound |
| OS calls: `flui-native`, `flui-system`, the lanes of `flui-driver`, `flui-cli` on Windows, the Android log of `flui-log` | the signatures in `windows`, `objc2`, `jni` and `libc`, and what each system's documentation says of the call: who owns a handle, which thread may ask, how long a pointer lives | the compiler, for the types; for the rest a run on that system, in `nightly-platforms.yml` or on a device |
| Compiled pipelines read back from the application's storage (`flui-engine`, `pipelines/store.rs`) | that the engine wrote them: the driver reads the bytes unchecked. The envelope's digest finds a damaged value and not a forged one, so whoever can write to the application's data directory is trusted | tests over damaged envelopes; the storage an application is handed refuses the name |
| Pictures lent to the engine: DMA-BUF and `AHardwareBuffer` (`flui-layer`, `external_surface.rs`; `flui-engine`, `resources/external_textures/`) | the application: the address is live and the layout is the exporter's. The constructors are `unsafe fn`, so the caller signs for it | nobody inside FLUI |
| What `wgpu` does not wrap: swap chains and composition surfaces, shader bytecode, the system's shader compiler (the engine's own list is in its [`ARCHITECTURE.md`](../crates/flui-engine/ARCHITECTURE.md)) | a borrowed handle is not kept past its owner, and Direct3D returns what it documents | a read of the code, and a run on Windows |
| Uniforms of the shaders (`flui-engine`, the `wgsl_bindgen` output) | `Pod` and `Zeroable` for each generated struct | the generated assertions of every offset and size, at compile time |
| Code loaded into a running application (`flui-hot-reload`, `dev_reload/` of `flui-view`) | a library built by the same compiler from the same sources. Equal tokens do not prove that: they compare the compiler, the crate's version and the size of a `Scene` | the token, before the first call of a plugin. Development builds only |
| Counting the heap (`flui-foundation`, `testing/heap.rs`) | the system allocator it forwards to | the tests that use it. Never in a shipped build |

The second row is the largest and the least checked: no tool reads an operating system's documentation. So a change there names the system it was run on.

## Logging and Errors

- **Logging:** `tracing` only — never `println!`, `eprintln!`, or `dbg!`. Use `#[tracing::instrument]` on hot paths and lifecycle methods.
- **Errors:** library crates use `thiserror` and expose typed enums. Application / CLI / build glue may use `anyhow::Error`. `anyhow` MUST NOT cross a library crate boundary.

## Reference Sources

FLUI is designed against two external codebases for read-only architectural reference:

- Flutter framework source (the declarative widget composition FLUI takes its inspiration from).
- GPUI Rust UI library (platform abstraction, callback registries, type erasure patterns).

The Flutter and GPUI sources are read on GitHub (`gh`); a maintainer may keep shallow clones in the gitignored `.flutter/` and `.gpui/`, but nothing requires them. Both are studied, never copied; patterns are designed as FLUI idioms (Arity, no nullability, strict layered DAG).

## Hot Reload (Dev-Time)

Hot-reload is split into two layers so build tooling and runtime hosts stay decoupled:

1. **Build orchestration** — `flui run` watches the sources with the CLI's own debounced watcher (`SourceWatcher`, crate-private in `crates/flui-cli/src/watch.rs`) and triggers `cargo build`; the app being reloaded never watches files.
2. **Artifact reload** — `HotReloadDriver` polls the plugin `.so`/`.dll` mtime and reloads via `dlopen` without restarting the host.

See [Hot Reload](hot-reload.md) for workflows and integration examples.

## See Also

- [Hot Reload](hot-reload.md) — two-layer dev model, plugin workflows
- [ADRs](adr/) — the cross-crate decisions the code follows
- [`AGENTS.md`](../AGENTS.md) — the current cross-tool rules
- [Crates Map](crates.md) — per-tier crate inventory
- [Contributing](../CONTRIBUTING.md) — workflow and conventions
