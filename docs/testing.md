[← Crates Map](crates.md) · [Back to README](../README.md) · [Contributing →](../CONTRIBUTING.md)

# Testing

This page documents the test, lint, format, and benchmark commands enforced for FLUI. All gates listed here must pass before a change is merged.

## Application tests through the facade

An application can use the framework's test support without depending on its
implementation crates. Add `features = ["testing"]` to the `flui` entry in
`[dev-dependencies]`, using the same source/version as the normal dependency.
Write the test with `flui::testing::scenario::{Tester, find, matcher}` (ADR-0400):
`Tester::mount` mounts the view as `run_app` does, `find` builds the `Find`s over the `Locator`s
the driver and an agent use (`Find<One>` for a verb aimed at one element, `Find<Many>` for a
count), a read is a turn that runs no frame, an act goes through the window's own input path and
ends with an owner turn, and `Tester::expect(&find, matcher)` waits on the virtual clock until the
matcher holds. The end of the test (`finish`, or `Drop`) settles, audits, holds what a screen reader
was told to the render tree, unmounts and checks that
nothing was left behind, unless a failure is already on its way to the caller. In process,
`Tester::frame` reads the frame through types (`flui::testing::frame`: a render object's geometry
or a field it copies out at an element, the element's draw commands, the layer outline), which a
scenario over another connection does not compile with; `Tester::perform` plays a
`scenario::gesture::Gesture` (several pointers, keys, a press held for a stated time, a `Wheel`
that names each scroll's precision and phase, a `Trackpad`'s pinch, rotation and pan;
`gesture::tap_at` is a tap at a point no element names) on the window's own input path,
through the agent, whose driver lease keeps what the gesture leaves held for the next step, and a
`scenario::HeldPointer` holds one contact across steps (`press`, `move_to`, `sweep`, `flick`,
`release`, `cancel`) for an assertion between a press and its release; and
`Tester::mount_unobserved` mounts with no agent, for a perf scenario that `Tester::measure`s its
frames, where `perform` plays the gesture as host input and refuses one
that ends holding a key, a pointer or a scroll or trackpad gesture under way, since a host with
no agent keeps nothing between gestures; the agent's device carries one scroll or trackpad
gesture at a time (ADR-0410).
`Tester::semantics_action` and
`Tester::set_value` ask an element for an action by name, as assistive technology does, with no
pointer and no key, and `Tester::audit` (`Settled::audit` on a settled frame) judges the frame
shown by the rules of `audit.screen` it names: a finding, or a rule that did not run, fails it.
`Tester::audit_text_scale(&[1.5, 2.0])` lays the window out at each scale and judges it there, each defect told once with the
smallest scale that shows it, or with none where a smaller one was not judged whole, and `Tester::emulate` shows the window as for a user with larger text, a dark
appearance, less motion or high contrast (ADR-0605).
`Tester::mount_in` takes a
`TestWindow` built to a `scenario::WindowSpec` (size, scale, platform convention, safe area;
`WindowSpec::phone()` and `desktop()` are documented screens), and a view laid out under other
constraints than the window's is written inside a `flui::testing::fixture::Constrain`. A
scenario meant for every target is a function generic over `scenario::Connection`, and
`flui::testing::scenarios! { root: counter, window: WindowSpec::phone(), [increments] }` lists
such scenarios once: a headless `#[test]` of each, named after it, and an `each` that visits them
over another connection, a running application's among them:
`Tester::attach(connection, spec)` drives the window a `flui_driver::Driver` holds and refuses one
that is not the spec's (`TestError::WindowMismatch`), and its `finish` checks what that connection
can check, on a device the release of held input alone. `flui-driver`'s own list
(`crates/flui-driver/tests/device.rs`) runs headless, in the app's window and through the X server.
The
`flui::testing::{Tester, find}` at the module's root are the tester this replaces, deprecated
until their users move ([gaps](gaps.md#accepted-adr-sections-not-built-yet)).
`flui::testing::rendering::{RenderTester,
BoxQueryRun}` tests a render object of one's own. The framework's own harnesses
(`flui_testing::widgets::lay_out`, `HeadlessHost`, gesture replay and the
accessibility reader) stay in `flui-testing` and out of the facade.

The `testing` feature is off by default. Independent consumer tests check that
ordinary dependency graphs do not include the headless test driver. The tier
map below describes implementation ownership for framework contributors.

## Map of the testing layer

FLUI's test support is a stack, not one harness. Each tier drives the machine at
one depth; pick the **shallowest tier that can fail for the reason you care
about** — a layout bug found by a `RenderTester` test names the render object,
the same bug found by a whole-demo snapshot names a demo.

| Tier | Drives | Entry point | Enabled by |
|------|--------|-------------|------------|
| Inspection | Typed self-description of any node | `flui_foundation::inspect::{Inspect, SnapshotNode}` | always |
| Waker | A `Waker` that counts its wakes, runs an action, drops its captures when it retires, or panics | `flui_foundation::testing::{CountingWaker, panicking_waker}` | `flui-foundation/testing` |
| Wait | A condition asked until it has a value, with growing pauses and a limit, for what is outside the application | `flui_foundation::testing::{eventually, try_eventually}` | `flui-foundation/testing` |
| Local endpoint | A pipe that answers each read and write from a script, recording what the writes took | `flui_protocol::testing::{ScriptedPipe, PipeAnswer}` | `flui-protocol/testing` |
| Painting | A `DisplayList`, no canvas boilerplate | `flui_painting::testing::{record, command_count, bounds}` | `flui-painting/testing` |
| Layer | Structural walkers over a `LayerTree` (built with `push_child`, or a scene's `SceneVersion::flatten`) | `flui_layer::testing::inspect` | `flui-layer/testing` |
| Render object | A real `PipelineOwner` — layout, paint, hit-test, intrinsics | `flui_rendering::testing::{RenderTester, Probe}` | `flui-rendering/testing` |
| **Frame** | A **whole headless frame** on a virtual clock: build → layout → paint → composite, gestures, animation, async tasks | `flui_testing::host::HeadlessHost` | dev-dependency |
| Runtime | A `UiRuntime`'s own frame transaction, multi-presentation routing and failure containment, submitting to a scripted sink | `flui_runtime::ui_runtime::UiRuntime::for_test` with `flui_runtime::testing::ScriptedSink` and the window double `flui_platform::testing::MockWindow`; what no public path answers, `UiRuntime::probe` (the UI runtime tests live in `crates/flui-runtime/src/ui_runtime/`) | `flui-runtime/testing` |
| Owner | The order of accepted work, and what the owner asks of its host: frames, closes, the end of a turn, the installation of a window | `flui_runtime::owner::OwnerHost` with `flui_runtime::testing::ScriptedHost`, which records each call and runs the closure given for it; a window is installed with `ScriptedHost::install`. No test writes its own `OwnerEffects` (ADR-0635) | `flui-runtime/testing` |
| **Widget** | A mounted widget tree read by render-object type, with input aimed through the window's agent, every frame the UI runtime's own `UiRuntime::pump` on a manual clock | `flui_testing::scenario::Tester` (`flui::testing::scenario`); `flui_testing::widgets::{lay_out, LaidOut}` and `flui_testing::host::HeadlessHost` only for a case the tester cannot reach yet ([gaps](gaps.md#accepted-adr-sections-not-built-yet)) | dev-dependency |
| **Application** | A whole `Application` with its plugins, windows, links and end, through the desktop runner on the headless platform and a virtual clock | `flui_app::testing::AppRun` (`flui::testing::app::AppRun`) under `scenario::Tester::attach_any` | `flui-app/testing` |
| Seam records | A frame as the record of each seam, the seam two frames part at, and the frame a reassemble computes whole compared with the settled one (ADR-0406) | `flui_testing::frame::{FrameCapture, Seam}` (`write` and `try_read` for a directory), `Tester::recompute`; a stale view or render object to plant: `flui_view::testing::stale`, `flui_rendering::testing::stale` | dev-dependency |
| Accessibility | The assembled semantics tree, queried by role | `flui_testing::a11y::{A11yTree, A11yQuery}` | dev-dependency |
| Gesture replay | A scripted gesture replayed with its timing | `flui_testing::replay::PointerScript` | dev-dependency |
| Log capture | The `tracing` events a frame emitted | `flui_log::testing::capture` (`flui_testing::log_capture` re-exports it for the crates whose edges go through the testing kit) | dev-dependency (`flui-log`'s `testing` feature, which `flui-testing` turns on) |
| GPU readback | Real pixels off a local device (adapter required) | `flui-engine`'s readback suite | `flui-engine/testing` |
| Presented frame | What a window shows after the engine presents to it, read back from an X server the test starts (Linux; needs `Xvfb` and an adapter) | `flui-engine`'s `window_present::`, on `flui_platform::testing::xvfb` | `flui-engine/testing` |
| Golden | A frame of each render domain, or a frame a `Tester` holds, compared exactly with its reference on the adapter `goldens.toml` names, and on another held to look alike where that file says how ([Engine goldens](#engine-goldens)) | `flui_painting::pixels::{GoldenStore, GoldenRun}`; `flui-engine`'s `golden` target; `Settled::golden` (`flui::testing::golden`) | `flui-painting/pixels`, `flui-engine/testing`; the facade's `golden` |

Two structural rules hold across the stack:

- **Test-only APIs live in the kit of their layer** (ADR-0243, ADR-0400 §8). From the frame layer
  up that kit is `flui-testing`: it sits above the frame runtime and the widget catalog, so
  the widget harness lives there too and drives the product frame
  transaction: `scenario::Tester::mount` mounts its tree in the headless host, whose frames are
  `UiRuntime::pump` (ADR-0083 §4). A new test is written on `scenario::Tester`. ADR-0400 §1
  replaces `lay_out`, `LaidOut`, `Harness` and a public `HeadlessHost` with it: they carry no
  `#[deprecated]` yet, since the tester cannot reach every case they do, and a test stays on
  them only for such a case, which [gaps](gaps.md#accepted-adr-sections-not-built-yet) lists
  (`LaidOut`'s render-type finders and `pump_report`, and the older `tester::Tester`, are
  deprecated).
  A crate below it exposes its own kit behind a
  feature named `testing`, never `test-support` or `test-utils`.
- **A test's frames are the UI runtime's.** A tree mounts through `Tester::mount` (or, for a case
  the tester cannot reach yet, `HeadlessHost::attach` or `lay_out`, which wraps it), and its first frame, the mount included, is `UiRuntime::pump`:
  the same layout↔build fixpoint and lazy-sliver service pass every later frame runs. Frame
  loops hand-rolled over raw owners drifted once, silently: one
  bootstrapped with a bare `PipelineOwner::run_frame` and captured every `SliverAppBar`
  delegate child unbuilt. Presentations at independent cadences are separate hosts, each on
  its own manual clock.

### wasm32: compiled everywhere, executed in one place

Of the wasm32 commands in the CI list below, only `cargo test` runs anything. That distinction is
the whole content of the tier: `cargo check` and `cargo clippy` prove the code type-checks, and
`wasm-check`'s `cargo build` of the two web demos proves rust-lld resolves the cdylibs (since Rust
1.96 an undefined symbol fails that link instead of becoming an import), and its node step reads
the demos' import modules after `wasm-bindgen` processes them (ADR-0383 §5). None of them
execute a single instruction.

It is not an academic gap. Swap `web_time::Instant` for `std::time::Instant` in
`crates/flui-foundation/src/clock.rs` — the substitution that module's own comment justifies as
*"the std one panics there"* — and every compile-only step stays green while the code panics
`time not implemented on this platform` the moment it runs. That was the state of the workspace
until issue #985.

The `wasm-check` job's test step discovers the participating crates — those whose dev-dependencies
on wasm32 include `wasm-bindgen-test`, as cargo's resolver reports them (`cargo metadata
--filter-platform wasm32-unknown-unknown`) rather than grepped out of the manifests — and runs
`cargo test --target wasm32-unknown-unknown` on each, which hosts their tests through the
`wasm-bindgen-test-runner` that `.cargo/config.toml` names: on node, or in the job's headless
Chrome for a crate whose tests are `run_in_browser` (flui-system's lib test). It runs **both**
target kinds, because which one
is possible depends on visibility: an integration test (`tests/wasm32.rs`) sees only the public
API, while a `pub(crate)` seam is reachable *only* from a lib test. Two things about it are deliberate:

- **What belongs in that file** is behaviour that *differs* on wasm32, or a native-target
  substitution whose whole purpose is keeping wasm32 working. A test that would pass identically on
  native costs a wasm build and proves nothing extra.
- **The assertion count is checked, not trusted.** A runner that finds no tests exits 0 and prints
  `0 passed`, which is indistinguishable from a passing suite, so the step fails when the count is
  zero.

Three versions must agree or the runner refuses to start: the locked `wasm-bindgen`,
`wasm-bindgen-test` (pinned exactly in flui-foundation: an unpinned `"0.3"` resolves to its newest release
and would bump the workspace lock as a side effect of adding a dev-dependency), and
`wasm-bindgen-cli`, whose version is the one `wasm-bindgen` the lock resolves: the step reads it
from `cargo metadata`, and the step fails
on a lock with two. Locally, the step's loop is one line per test target:
`cargo test -p flui-foundation --locked --target wasm32-unknown-unknown --test wasm32`.

Discovery rather than a crate list is deliberate: a list is how the next crate to add wasm tests
gets silently never run — the same defect one level up. Its guards exist for that reason and each
covers a distinct way this goes inert while looking like success: a query matching nothing never runs
the loop body; a runner finding no tests still exits 0 printing `0 passed`; and an aggregate count
lets *exactly the target someone just added* be the silent one, so the non-zero check is **per
target**. The one exception is a crate's lib target beside its `wasm32` target: when the wasm
tests live in `tests/wasm32.rs`, the lib target legitimately holds none.

**A `#[test]` function does not run on wasm32.** It compiles, and `wasm-bindgen-test-runner` reports
`no tests to run!`, because only `#[wasm_bindgen_test]` registers with the harness. That attribute is
therefore the opt-in: adding a wasm dev-dependency to a crate does not drag its whole native suite
onto wasm.

`ExecutionServices`' `Backend::Sequential` branch — compute inline at the spawn site, IO through
`spawn_local` — is now executed, from `crates/flui-runtime/src/execution.rs`'s
`wasm_sequential_backend_tests`. It stays a **lib** test: it pins the private `Backend::Sequential`
next to its definition, the `default_pools_started` probe it reads exists only under `cfg(test)` or
the `testing` feature, and the one execution API an embedder reaches through `flui-app`
(`DeterministicExecutors`) is a target-independent FIFO that would pass identically on native.

`flui-native`'s web backend needs a DOM, which node does not have: the test step runs its lib and
`wasm32` targets on node, and its `web_browser` target, which no discovery selects, is a row the
same step names, run in headless Chrome through `wasm-bindgen-test-runner` with a ChromeDriver
matching the installed Chrome. Locally:
`CHROMEDRIVER=<path> cargo test -p flui-native --target wasm32-unknown-unknown --test web_browser --locked`,
or `GECKODRIVER=<path>` for Firefox and `SAFARIDRIVER=/usr/bin/safaridriver` for Safari, after
`sudo safaridriver --enable` (one variable at a time). Every night the suite runs in the three. A
browser without `EditContext`, Firefox and Safari today, runs the text cases against the textarea
the host falls back to.

## Quality Gates

No single command mirrors CI. Before a PR a contributor runs the checks of
AGENTS.md, "Checking a change", on the crates the change touched; for any
other job, the commands of its job in `.github/workflows/ci.yml` are the
authority ([CI jobs and their local commands](#ci-jobs-and-their-local-commands)).
The local form of those checks:

```bash
cargo fmt --all --check; typos; taplo fmt --check   # formatting, spelling, TOML: the first steps of CI's checks job
                                          # then the job's lychee line: markdown links into the checkout, offline
cargo nextest run -p flui-platform -p flui-testing -p flui-material -p flui-cli -p flui-painting -p flui-native -p flui-system   # the generated files (key and recording vocabularies, Material icon constants, platform floors, font assets, Android dex digests) against their sources; FLUI_BLESS=1 rewrites what a generator wrote (not the font or dex checks, which compare)
```

### The reload-lifecycle fixture

The reload-lifecycle tests (`examples/hot_reload_lifecycle_fixture`) load a real
plugin image: the fixture's cdylib, from Cargo's artifact directory on the
runner's dynamic-library search path. Cargo puts it there only for a build that
names the library; built as the tests' dependency, it stays in the build
directory, at a path of Cargo's own, which the tests do not infer.

nextest's setup script `build-hot-reload-fixture` (`.config/nextest.toml`) runs
`cargo build -p flui-hot-reload-lifecycle-fixture --lib` before those tests, on
every host. Nothing tells a setup script the run's profile, target or target
directory (`NEXTEST_PROFILE` is nextest's own profile), so it builds the dev
profile, for the host target, into the target directory Cargo resolves without
`--target-dir`: `target/`, or `CARGO_TARGET_DIR`, which the script inherits. It
passes no `--locked`: by the time it runs, the run's own build has held the
lockfile to `--locked` or resolved it without, and the script builds against
that lockfile either way.

Any other run builds the fixture first, by hand, with the run's flags:
`cargo build -p flui-hot-reload-lifecycle-fixture --lib --locked`, adding
`--release`, `--target <triple>` or `--target-dir <dir>` as the run has them,
and `--profile <name>` for nextest's `--cargo-profile <name>`. That holds for
every run under `cargo test` too. Otherwise the tests find no fixture, or load
one an earlier build left in that directory and test that build's code. The
tests do not check the image's age: the test binary is relinked by a change to
the test alone, which leaves an up-to-date fixture older than it, so a fixture
older than the test binary is not a stale one.

The `checks` job's test-reachability step takes each test target's root file from Cargo
metadata (an implicit path included) and reads its `mod` and `#[path]` lines with a shell
pattern, not a parse: a `mod` line inside a comment or a string can mount a test file there.
It checks direct mounts, not macro expansion or conditional module graphs.

typos, taplo and lychee are binaries of their own; CI's `checks` job installs them. The job's lychee line
is written for a Linux shell: on Windows its remap needs the checkout as
`file:///D:/…` (`pwd -W` in Git Bash), or a correct link to this repository's
`main` on GitHub fails. The flui-native step
of the `test` job needs `xvfb-run` on Linux (`apt install xvfb`). On Windows
flui-native's suite runs without it, on the run's own desktop
([The Windows test desktop](#the-windows-test-desktop)), and on macOS with
`FLUI_HEADLESS=1`, as `nightly-platforms.yml` runs both. Its `x11_window` harness, the
native X11 host's window conformance, starts an Xvfb and an openbox of its own
and needs `openbox` too (`apt install openbox`). On Linux the native Wayland
host's tests (`wayland_window::`) run in a step of their own against the
compositor `WAYLAND_DISPLAY` names, and end early without one; CI starts a
headless Weston (`weston --backend=headless --socket=…`). The
`wayland_input` harness, the Wayland host's input from a real seat, starts an
Xvfb and a Weston on its X11 backend of its own and drives them through XTest;
it ends early without `Xvfb` or `weston` ([what a machine may lack](#what-a-machine-may-lack)).
Which compositor runs which Wayland case is in
[its own section](#which-compositor-runs-which-wayland-case). On Windows the Win32 window
tests, the contract's, flui-native's OLE drag table and its library's frame tests share the run's desktop,
which window is active on it and which one covers another, and on
macOS the AppKit window cases share the desktop's foreground and its Spaces: each set runs one
at a time (test group `desktop-foreground`).

`flui_foundation::inspect::Untyped::new`, the untyped escape hatch that describes a field by its
`Debug` text, is deprecated: each site outside a derive carries
`#[expect(deprecated, reason = "…")]`, and a field of a `#[derive(Inspect)]` type opts in with
`#[inspect(debug)]` (ADR-0303 §7). A site that gains a typed value drops its call, and the
compiler reports the expectation left behind.

`std::panic::catch_unwind` is a disallowed method in `clippy.toml` (ADR-0303 §6): user code runs
through `flui_foundation::panic` (`commit`, `FirstPanic`, `catch`, ADR-0287) and an OS entry through
`flui_foundation::panic::os_entry`. A production site that still catches by hand carries
`#[expect(clippy::disallowed_methods, reason = "ADR-0287: …")]` on its `let` or expression
statement, or on its function, never on a file or module; the primitives carry one that names them
as the boundary. Test code holds the same rule, and no crate or test root allows the list as a whole
(ADR-0634 §3). A site that moves to a primitive drops its call, and the compiler reports the
expectation left behind. `std::thread::sleep` is refused the same
way: wait for the event, or say on the statement why nothing tells of it (ADR-0634 §2).

Nothing in the repository schedules builds. On a host shared by several agents and
checkouts, [heli](https://github.com/vanyastaff/heli) does: every cargo, the
ones a script spawns included, inherits its pool through `CARGO_MAKEFLAGS` and
draws its jobs from it, and `cargo heli …` shares identical requests and
remembers passed ones (AGENTS.md, "Checking a change"). Keep separate target
and build directories per checkout: scheduling does not remove Cargo's own
directory locks, and a shared target directory links another checkout's code.

**Adding a new gate** means a step in a job of `.github/workflows/ci.yml`
that calls the tool directly, so a contributor runs the same line. A check
added as a step of the `checks` job runs in CI at once, since
that job runs it. A command with no CI step only runs when someone remembers to
run it by hand.

### What a machine may lack

A test that needs a graphics adapter, a display server, a program, a library, a permission or a device
asks `flui_foundation::testing::capability::Capability`, whose variants say what each one is. On a
developer's machine without it the test ends and prints `skipped: no x11` with the reason. On GitHub
Actions the same test fails, so a job that lost its server does not stay green. A job or a step that
has no such thing says so in `FLUI_LACKS`, a list of names separated by commas
(`FLUI_LACKS: gpu, Xvfb`); a capability it names and the machine has is used all the same, and a name
the module does not know fails the test that asks. To see what CI would say of a machine, run the
test with `GITHUB_ACTIONS=true`. One variable stays apart: `FLUI_REQUIRE_GOLDENS` says that the
adapter is the one that judges the pictures ([Engine goldens](#engine-goldens)).

### Which compositor runs which Wayland case

The native Wayland host's window cases (`wayland_window::`) run against the
compositor `WAYLAND_DISPLAY` names. Every night `nightly-platforms.yml` runs them, and the
counter scenario, on Weston, sway, Mutter and KWin, each headless, and on Mutter the scenario that
reloads an edited counter; a pull request runs them
on Weston, and the `optional` ones on sway. No one compositor runs them all:

| Cases | In CI | Why there |
|-------|-------|-----------|
| `wayland_window::` outside `optional` | headless Weston, in the `test` job's Wayland step; nightly on the four, less `a_window_maximized_before_fullscreen_returns_to_normal` on sway | The case left out is about a maximized window, and sway tiles: it carries out no maximize, says so from 1.11 through `wm_capabilities`, and at 1.9, which offers `xdg_wm_base` 2 without them, fails the conformance kit's maximize as well. |
| `wayland_window::optional::` | headless Weston, where each says what it skipped, then a headless sway, in the `test` job's last flui-native step; nightly on the four, each naming what its compositor lacks | Their subjects are what a compositor may not offer: `xdg-decoration`, `wp_fractional_scale_v1`, `xdg-foreign`, `xdg-activation`, `zwlr_foreign_toplevel_manager_v1` (a window's app id read back), a seat. Weston lacks all six, Mutter the first and the fifth, KWin the fifth. |
| `a_window_moved_to_another_output_names_its_display` | none: a case of `optional`, it says under both runs that it skipped | It needs two outputs and a compositor that returns a window to the output it left: Weston on its X11 backend with `--output-count=2`. Sway leaves a window on the output it went fullscreen on. |
| `wayland_scripted::` | the compositor of the case's own, in the `test` job's Xvfb suite | What no installed compositor does on demand: `configure_bounds`, a seat older than `repeat_info`, a scale change while the host runs, a strict buffer-scale rule on cursors, a screen that says when it refreshed, frame callbacks never answered, an output removed with no `leave`, a configure storm, a connection closed mid-request, a touchpad swipe and hold on a gestures global of a chosen version. |

The `wayland_scripted` harness and `flui-app`'s
`native_linux::an_app_whose_window_is_never_drawn_still_quits` need no
compositor installed: each case starts `flui-native`'s
`testing::wayland_compositor::ScriptedCompositor`, a compositor on
`wayland-server`'s pure-Rust backend at a socket of its own, which offers the
globals and versions an `Offer` names and plays typed `Step`s, and connects
the host to that socket (`WaylandPlatform::try_new_at`, or `WAYLAND_DISPLAY`
naming its path for a child process). What the compositor heard from the
host (`Heard`) is the readback. They load libwayland-client and libxkbcommon
as the host does; the application case draws through Vulkan (lavapipe in CI).

A case of `optional` that meets a compositor without its subject says in its
output what it skipped and what it checked instead, and both Wayland runs
show each case's output at their end. Each subject is a capability (`wayland-seat`,
`wayland-xdg-activation` and the others that begin with `wayland-`), so a case that finds missing
what its step does not name in `FLUI_LACKS` fails. What no CI compositor runs
is in [gaps](gaps.md#native-linux-host-wayland-and-x11).

The `test` job starts the sway in its step's shell. To run the cases locally,
start one the same way: a configuration of two lines (`output * scale 1.5`, which makes a
surface's preferred scale a fraction, and
`for_window [title="a floating frame"] floating enable`, the window whose
request for its own frame sway honours), under
`WLR_BACKENDS=headless WLR_RENDERER=pixman`, with `WAYLAND_DISPLAY` naming
its socket for `cargo nextest run`. An output scaled past the largest scale a buffer is
drawn at (`output * scale 20`) runs
`a_window_draws_at_the_compositors_fractional_scale` on a hostile scale: the
window draws at the largest.

### The Windows test desktop

On Windows, nextest starts every test on a desktop of its own (ADR-0355): `.config/nextest.toml`
runs each test process through `test-desktop` (`tools/test-desktop/src/main.rs`), which a
setup script builds first, always into the workspace root's `target/`. The desktop is
`flui-test-<run id>` in the user's window station, one per nextest run, shared by that run's tests
and gone once nothing holds it: every test of the run has exited, crashed or not, and so has every
process a test started. A process a test leaves behind keeps the desktop and runs on it unseen;
Task Manager's Details tab lists it under the test binary's name, and ending it frees the desktop.
A window there is never shown and no mouse or keyboard reaches it, while activation, focus,
messages, hooks, DPI, the monitors, DWM, DXGI presentation, OLE's drop targets and the text
services work as on the user's desktop. No window there is in the foreground, and
`SetForegroundWindow` is refused though nobody holds it, so a case about a granted foreground runs
on the input desktop (`windows_foreground::`). The system moves
the activation among a process's shown windows when one of them enters a modal loop, so a case
that counts what ran during an idle modal loop runs in a process with no other shown window
(`windows_window_commands::native_idle_modal_loops`). A window the activation moves to goes
above the others of its band, a topmost one above a window raised topmost after it, so a case
that asks which window is under a point (`WindowFromPoint`, OLE's `DoDragDrop` loop) hides the
windows the cases before it opened: a dropped platform leaves its windows open
(`no_case_leaves_a_window_shown` in `drag::windows::tests`). This holds for `cargo heli nextest run`,
and `cargo nextest run`; plain `cargo test` starts its tests on the caller's desktop.
`windows_test_desktop::nextest_starts_a_test_on_the_runs_own_desktop` fails when a test nextest
starts is not there. The live tests of `flui-driver`'s Windows lane (`windows_desktop::`), which
open windows and may send input, do not take plain `cargo test`'s start on the caller's desktop:
their setup (`private_desktop::require`) fails a test whose desktop is not the run's own
`flui-test-<run id>` (the name the wrapper gives it; `Default`, a locked workstation's included, is
refused) unless `FLUI_TEST_VISIBLE_DESKTOP=1` is set, so `cargo test` and cargo-gamma stop before
the first window. cargo-gamma runs libtest, where those tests would panic and redden its
baseline, so `gamma.toml`'s `cargo-test-args` skips them (`--skip windows_desktop::`).

`FLUI_TEST_VISIBLE_DESKTOP=1` starts the tests on the caller's desktop instead, to watch them.

The foreground, the cursor and injected input (`SendInput`, a synthetic pointer device) belong to
the desktop that takes the user's input. A case that needs them checks
(`input_desktop_for` in `crates/flui-native/tests/main.rs`), and elsewhere ends as a test without the
capability `input-desktop` does ([what a machine may lack](#what-a-machine-may-lack)):

| Case | Needs |
|------|-------|
| `windows_foreground::an_activation_takes_the_foreground_only_when_it_is_handed_over`, `windows_foreground::a_minimized_window_comes_out_once_the_foreground_is_handed_over`, `windows_foreground::a_window_asks_for_attention_from_behind_alone` | the foreground lock between two processes, the shell's flash notice, `SendInput` |
| the contract rows in `NEED_THE_INPUT_DESKTOP` (`crates/flui-native/tests/contract.rs`) | a window brought to the foreground, then injected touch, pen, mouse or wheel input and the cursor |
| `a_drag_into_a_window_of_this_process_drops_through_the_loop`, a row of `drag::windows::tests::ole_drag_and_drop_on_real_windows` | the window OLE's `DoDragDrop` loop finds under the pointer: off the input desktop on Windows Server 2025 the loop enters no window under the posted move's position; on its input desktop the drop went through, the system pointer untouched, and on Windows 11 build 26300 it goes through on either desktop |
| `windows_native_views::win32_a_visual_sets_the_cursor` | the cursor, whose place the system tells to no other desktop (`GetCursorPos`) |

They run with `FLUI_TEST_VISIBLE_DESKTOP=1`, and every night on the Windows runner, which has no
user (`nightly-platforms.yml`), where the step names nothing it lacks. A test that reads the cursor only to have a position is handed one
instead, as the touchpad tests are (`TestCursor`).

`flui-driver`'s `windows_desktop::` runs there under the same variable: its lane sends nothing
from any other desktop, where a run through it is `cannot_verify` and only the reads through UI
Automation pass.

The clipboard belongs to the window station, which the test desktop shares with the user: the
clipboard tests (test group `system-clipboard`) write the user's clipboard, and a copy made while
one runs can fail it. A window station of the run's own is not possible without administrator
rights (ADR-0355 §3).

Probes, which drive the real desktop on purpose, stay on the user's desktop and are run by hand:

| Probe | What it does |
|-------|--------------|
| `text::windows::tsf::probe::text_services_probe` (flui-native, `#[ignore]`) | types into a real window through `SendInput` and a Japanese input method |

What a form of them that runs unattended would be is in
[gaps](gaps.md#desktop-probes-drive-the-desktop-the-user-works-on).

### The AppKit cases that need the front

On macOS, `appkit_window`'s `an_activation_from_behind_follows_the_systems_answer` needs a second
regular application to take the front from the run's: the binary started again as one, on macOS 14
or later. Where none can, the case ends as a test without the capability `appkit-front` does, with the
application in front as the reason; the nightly macOS runner runs it in a step that names nothing it
lacks ("AppKit cases that need the front" in `nightly-platforms.yml`). Whether an
application asked to come forward from behind does so is the system's choice, which changes from run
to run, so the case checks what goes with either answer and prints the answer it got; the nightly
step keeps that output. Every `appkit_window` case orders windows on the desktop the person works
on.

### What the `test` job runs

One scope for the whole suite:
`--workspace --exclude flui-native --lib --bins --tests
--features flui/material,flui/cupertino,flui/native,flui/serde,flui/golden`, run as the stages
below. Text-size tests measure on Parley because the default build does
(ADR-0416 §1); no feature selects another measurement.
Three choices in it:

- **Unoptimized, but for a few crates.** The job compiles every crate of the workspace on each run, so
  it builds them at opt-level 0, and the random models then run several times longer than they build.
  `.cargo/ci-tests.toml` names the crates they spend their time in, and `workspace-2`, which runs most of
  the models, builds those at 1. A table also optimizes the crate's own test binaries, which cost more to
  build than they save, so `workspace-1`, which has them, does not read it. It is a file of its own because a package's table beats `CARGO_PROFILE_DEV_OPT_LEVEL`: in `Cargo.toml` it would also
  reach `tools/red-checks` and the counts of `perf/baseline`, which ask for 0. A local run of that
  part's build passes it: `CARGO_PROFILE_DEV_OPT_LEVEL=0 cargo nextest run --config .cargo/ci-tests.toml …`.

- **One feature slice.** The facade turns no catalog on by default, so both
  (`material`, `cupertino`) are named and join the workspace run through
  feature unification, with `serde`, which the acceptance application's perf
  scenarios (`tests/perf.rs`) need for its session document; through the
  same unification it turns on the `serde` feature of every crate the facade
  forwards it to, so their serde tests run here too. The alternative, a second `cargo nextest run -p flui --features ...`, resolves
  features for `flui`'s own graph, without the dev-dependency features other
  members switch on (`testing` and friends), so every crate the two runs share
  was built twice under different hashes. No test is lost: the root crate has
  no `cfg(not(feature = ...))` code, so the no-feature facade's tests are a
  subset of these, and CI's `feature-matrix` job lints that build.
- **Examples are not linked.** `cargo nextest run` with no target flags builds
  every example of every package it tests: about 60 binaries, each linking the
  whole render stack, on every run. `--lib --bins --tests` selects exactly the
  targets that have tests. Examples still **compile** in the `clippy` job
  (`cargo clippy --workspace --all-targets`), so a type error in one still
  fails it. What the nextest run leaves unchecked is only a *link* failure
  specific to an example; the `test` job's
  `cargo build --workspace --exclude flui-native --all-targets` step in the full lane
  catches it.

Measured against the previous two-slice scope (2026-09-22, M1/8 GB,
`CARGO_BUILD_JOBS=6`, shared target, after an edit to the bottom value-types
crate of that workspace so every crate above it rebuilds): `--no-run` 437.1 s + 107.7 s = 544.8 s before,
326.1 s after; `debug/examples` 1.7 GB with 125 linked example binaries
before, empty after. Test names: 9754 + 58 runs = 9769 distinct tests before
(43 ran twice), 9769 after, none lost. This was measured on a target
directory shared between worktrees, before the per-checkout rule below; the
timings are indicative, and CI on the change is the authority for the test
set.

### Nested-cargo tests

The nested tests dominate the suite's wall-clock: tests that run a `cargo` or
`rustc` of their own. Two nextest test groups hold them: `trybuild`, the
`compile_fail` suites (`flui-engine`, `flui-rendering`, `flui-painting`,
`flui-view`'s `trybuild_ui`, `flui-widgets`' `routable_ui`), whose compiler
output does not depend on the host; and `nested-cargo`, the `flui-cli`
template tests (`cli_create::generated_*`) and every `facade_consumer::` test of `flui::facade_it`,
which build a project with its own feature graph on the host, and the scenarios of
`flui test --coverage` that count (`cli_test_coverage::counted_*`) and of `flui build --pgo` that
build (`cli_build_pgo::trained_*`), which need the pinned
toolchain's `llvm-tools` component (`rustup component add llvm-tools`). Locally,
with their build caches cold, most take one to five minutes; the rest are
quick. `.config/nextest.toml` names each group with one filter;
`cargo nextest show-config test-groups` lists the members. Selecting by group needs nextest 0.9.133 or newer (the
config's `nextest-version` enforces it).

The configuration also recommends nextest 0.9.145 or newer. That release fixes
[capture-pipe inheritance on Unix, notably Apple platforms](https://github.com/nextest-rs/nextest/releases/tag/cargo-nextest-0.9.145),
which could falsely report leaked handles when tests spawn concurrently. A runner
below the recommended version warns and still runs; below the required version
it refuses. Check the installed runner with `cargo nextest show-config version`
before diagnosing an intermittent leak. This command returns advisory exit code
10 below the recommendation, whereas ordinary test runs only warn.

- The `test` job runs the workspace scope as two parts, split by test target: `workspace-2` runs the
  targets `UPPER_TESTS` names in ci.yml, over the optimized crates of
  [`.cargo/ci-tests.toml`](../.cargo/ci-tests.toml), and `workspace-1` every other one with the unit
  tests, a new target among them. Each part builds only its own, with
  `-E 'not (group(nested-cargo) | group(trybuild) | binary(perf))'`, and in the wide lane also
  without the driver's `x11_desktop::`, `orca::` and `input_methods::` cases, which the full lane runs.
  `workspace-1` leaves the engine's unit tests, its warm-path binary, its thin-shape coverage and
  the goldens to its own GPU steps; the perf binaries run in
  `perf.yml`, every night over main and on request; `test-nested` runs
  `-p flui -p flui-cli` with `-E 'group(nested-cargo)'` and `test-trybuild`
  runs `-E 'group(trybuild)'` (ci.yml has the full lines). The full lane drops nothing: the three
  filtersets and `binary(perf)` are the whole suite; the wide lane also leaves out those three and
  keeps a smoke subset of the GPU readbacks and goldens (`GPU_WIDE`, `GOLDENS_WIDE`). A
  local run
  that wants the quick loop passes the first filterset alone; one that wants
  the nested tests passes `-E 'group(nested-cargo)'`, or
  `-E 'group(nested-cargo) | group(trybuild)'` for both.
- **Each part of `test` stays within 20 minutes on a pull request**, judged by the median of the
  last 20 pull-request runs rather than one run, since hosted runners differ up to twofold in speed.
  When a part's 20-run median crosses 20 minutes, suites leave pull requests for `main`'s four-hour
  full lane in this order:
  1. GPU readbacks and large golden sheets (`GPU_SUITES` and `GOLDENS` outside `GPU_WIDE` and
     `GOLDENS_WIDE`), applied to `workspace-1` once its 20-run median reached 22 min 51 s;
  2. selecting tests by affected crates: across 120 commits of `main` only 14 missed all five
     heaviest crates, so it does not pay off yet and its share is measured again if a part crosses
     20 minutes after step 1.
  A test that runs in the four-hour full lane rather than on pull requests stays under the one-hour
  rule: a red full lane on `main` is fixed forward within the hour or reverted (`AGENTS.md`).
- `test-trybuild` splits its group into three shards (`facade`, `core`,
  `view`), each naming its test binaries in the job's matrix. The shards'
  binaries together are the `trybuild` group's filter in
  `.config/nextest.toml`, so a suite added to that filter goes into one
  shard's `targets` and `binaries` in ci.yml.
- Without trybuild, for example on a native Windows run:
  `-E 'not group(trybuild)'`.

Platform compiler diagnostics need no display or event loop. Exact diagnostics
require the pinned toolchain's `rust-src` component
(`rustup component add rust-src`), because exact snapshots include standard-library
declarations. CI installs it in the diagnostic test job.
The nested and trybuild stages run `flui-native`'s `compiler_guards` target separately on
every host; the native platform leg excludes that group.

To narrow either stage, combine with `&` inside the single `-E`:
`-E 'not group(trybuild) & package(flui-view)'`. A second `-E` is ORed
with the first, not intersected: `-E 'not group(trybuild)' -E
'package(flui-view)'` runs everything outside the group *and* flui-view's
`trybuild_ui` test inside it. `group()` works only on the command line (a
profile's `default-filter` rejects it), which is why the stages are filtersets
rather than profiles.

Measured on the workspace invocation (2026-09-22, M1/8 GB, `CARGO_BUILD_JOBS=6`,
wall-clock including the build):

| Nested-build caches | One invocation (before) | Two stages |
|---|---|---|
| warm, nothing changed | 191.2 s | 101.6 + 13.7 = 115.3 s |
| after an edit to the bottom value-types crate (registry deps warm) | 576.9 s | 406.5 + 87.2 = 493.7 s |
| cold (caches deleted) | 527.7 s | 101.6 + 563.1 = 664.7 s |

Only the fully cold case is slower: the quick tests no longer hide behind the
nested builds. That happens once per cache wipe: the caches live in the
target directory, not in the checkout (below). The group runs in parallel: serializing it was
slower cold (713.6 s vs 563.1 s) and warm (25.9 s vs 13.7 s).

Where their builds go: each nested build needs a target directory other than
the outer one, because under `cargo test` the outer Cargo holds its build lock
for the whole run. The template and facade-consumer builds use
`cli-template-check/` and `facade-consumer-check/` under the workspace target
directory as Cargo resolves it (`cargo metadata`'s `target_directory`), so a
`CARGO_TARGET_DIR` is honored. Each of their builds also names `build/` inside its
cache as Cargo's build directory (`CARGO_BUILD_BUILD_DIR`, pinned by
`a_nested_build_keeps_its_intermediates_in_the_shared_cache`), so a user-wide
`build.build-dir` with `{workspace-path-hash}` does not give every temporary project
cold intermediates of its own. trybuild keeps its own `tests/trybuild/` there, since
it builds with a different `--cfg` and would thrash a shared cache. It sets no build
directory, so the `build-dir` setting decides where its intermediates go: with
`{workspace-path-hash}`, its project at the same `tests/trybuild/<crate>/` on every run hashes
to one directory per crate that every run reuses; with a literal `CARGO_BUILD_BUILD_DIR`, it
shares the outer build's directory, where its different `--cfg` brings back that thrash. Nothing
prunes these three directories: they grow with every FLUI version and feature
set built through them (1.5-3 GB each is normal). Delete them by hand while no test runs:
`target/cli-template-check/`, `target/facade-consumer-check/` and `target/tests/trybuild/`;
`cargo sweep --installed .`
then `cargo sweep --maxsize 12GB .` bounds the main target directory (oldest
artifacts first).

**One target directory per checkout; never share one between worktrees.**
Pointing several worktrees at one `CARGO_TARGET_DIR` looks like a cache and is
not sound. Cargo records a workspace crate's sources in its fingerprint
relative to the package, so the same unit (crate + features + profile) built
in two worktrees gets the same artifact name and the same fingerprint. When
worktree A rebuilds that unit later than B from different sources, B's next
build compares its own files' mtimes with A's newer artifact, finds it fresh,
and links A's code. On 2026-09-22 this compiled `flui-view` against a
`flui-foundation` without `RebuildReason::COUNT` although the checkout's own
source defines it, reproducibly, while `-p flui-view` alone (another feature
set, another unit) built fine. A green run can come from someone else's
source just as easily. trybuild adds a second failure: it writes each suite's
project to `<target>/tests/trybuild/<crate>/`, so two checkouts running the
same suite at once overwrite each other's project.

So:
- each worktree builds into its own `target/` (leave `CARGO_TARGET_DIR` unset,
  or point it inside the worktree);
- local compilation before a PR is optional; the proof is CI, which builds
  from scratch;
- a worktree's `target/` is deleted with the worktree once its branch merges.

### Bounding disk use of agent worktrees

A worktree's `target/` reaches 30-60 GB after a workspace build and the full
suite. A Claude Code subagent started with worktree isolation gets a checkout
of its own under `.claude/worktrees/`, so a session that fans out agents
multiplies that. To keep it bounded:

- **An agent that only reads needs no worktree.** Searching, answering a
  question or reviewing a PR (`gh pr diff`) runs in an existing checkout;
  isolation is for agents that edit.
- **A writing agent builds only what it touched:** `cargo check -p <crate>`
  and `cargo nextest run -p <crate>` while iterating, then the pre-PR checks
  once (AGENTS.md, "Checking a change"). A `--workspace` build or the
  workspace nextest run is most of a short-lived worktree's disk.
- **`CARGO_INCREMENTAL=0` in a short-lived worktree.** Incremental caches are
  over half of a used debug directory (9.30 GB against 4.06 GB without them); they pay off only
  across many edits to one crate, which a one-PR agent rarely makes.
- **Delete a worktree's `target/` once its branch is pushed.** From then on CI
  is the proof; a review fix rebuilds in minutes, while keeping the directory
  costs tens of GB until the merge.
- **After the merge, `git worktree remove <path>` and `git branch -d <branch>`.** Claude Code and
  the desktop app make their own worktrees under `.claude/worktrees/`; remove each with its
  `target/` once merged. A worktree Claude Code locked while an agent ran, or a lock left by a
  process that died, stays until `git worktree unlock`.
- **The main checkout:** delete the nested-test caches by hand (`target/cli-template-check/`, `target/facade-consumer-check/`, `target/tests/trybuild/`), then `cargo sweep --installed .` and `cargo sweep --maxsize 12GB .`
  bound the rest ([Nested-cargo tests](#nested-cargo-tests)).

## Build

```bash
cargo build --workspace              # full workspace build
cargo build --release --workspace    # optimized build (LTO enabled in release profile)
cargo check -p <crate>               # incremental type check for a single crate
cargo clean                          # wipe target/ before a fresh build
```

A bare `cargo build` at the root builds only the `flui` facade; pass `--workspace` for everything. Use `cargo ndk` for Android targets (see [Getting Started](getting-started.md)).

### Local machine mode (shared, memory-limited)

On a shared, memory-constrained dev machine — several agent worktrees off the same checkout —
run every build under heli's pool (AGENTS.md, "Checking a change"): it sizes the jobs of all of
them together to the machine and holds slots back while memory runs low. Each worktree still builds into its own `target/`
("One target directory per checkout", under [Nested-cargo tests](#nested-cargo-tests)); memory is bounded by the pool,
never by sharing a target directory, and disk by the
[agent-worktree rules](#bounding-disk-use-of-agent-worktrees). A docs-only change never needs a
workspace build: typos, the `checks` job's lychee line and shell steps are the full local gate for it,
so a docs worktree stays green without a multi-GB `target/` or a wait for the workspace builds.

## Test Commands

### Workspace-wide

```bash
cargo test --workspace                            # all tests, all crates
cargo test --workspace --no-fail-fast             # keep going after failures
cargo test --workspace --release                  # run tests against the release profile
```

### Per crate

```bash
cargo test -p flui-foundation
cargo test -p flui-painting
cargo test -p flui-native
```

### A single test or filter

```bash
cargo test -p flui-foundation indexed_slot                 # filter by name
cargo test -p flui-foundation indexed_slot -- --nocapture  # surface stdout/println from tests
cargo test -p flui-foundation -- --test-threads=1          # serialize tests (debugging)
```

### With logging

All FLUI code logs through `tracing`. To see `debug!` traces during a test:

```bash
RUST_LOG=debug cargo test -p flui-native
RUST_LOG=flui_engine=trace cargo test -p flui-engine
```

## Coverage Targets

The constitution sets minimum coverage thresholds per crate category:

| Category | Minimum | Examples |
|----------|---------|----------|
| Core | 80 % | `flui-foundation`, `flui-painting`, `flui-rendering`, `flui-view` |
| Platform | 70 % | `flui-native` |
| Widget | 85 % | (future widget crates) |

Generate a coverage report with [`cargo-llvm-cov`](https://crates.io/crates/cargo-llvm-cov),
the only coverage tool this workspace uses:

```bash
cargo install cargo-llvm-cov
cargo llvm-cov --workspace --html    # report: target/llvm-cov/html/index.html
```

These thresholds are a target, not a gate: no CI job enforces them today.

## Mutation Testing

Coverage says a line ran; a mutation run says whether a test would notice it
being wrong. [`cargo-gamma`](https://crates.io/crates/cargo-gamma) rewrites
operators, conditions, constants and function bodies, and reports each mutant
a test kills, one that survives, and one no test reaches. It compiles every
mutant into one instrumented build and switches them on at run time, so a run
over a whole crate takes minutes rather than a rebuild per mutant.
`gamma.toml` at the workspace root holds the shared settings (the timeout
floor, and skipping the nested-cargo tests).

```bash
tools/cloud-setup.sh            # the pinned cargo-gamma, with the other tools the checks run
cargo gamma run -p flui-painting --file crates/flui-painting/src/styling/color.rs
cargo gamma run -p flui-foundation # a whole crate
# Let another crate's tests judge the mutants too (a crate that depends on it). Naming one
# replaces the default judges, the mutated crate's own tests, so that crate is named as well:
cargo gamma run -p flui-foundation --test-package flui-foundation --test-package flui-painting
```

The report is in `target/cargo-gamma/` (`gamma-report.html` to browse,
`gamma-report.json` to diff two runs). Use it when a change rewrites or
deletes tests: run it before and after on the files the tests cover, and
every mutant the old tests killed should still be killed. A survivor is
either a missing assertion or an equivalent mutant (one no input can tell
apart, like `<` vs `<=` at a boundary both branches agree on); say which in
the change. `const fn` bodies are not mutated.

These runs are not a CI gate.

## A break a test names

A mutation run tries every small change of a file. A test can also name the one break it was
written against, as a diff in its comment, and a machine tries that one:

```rust
/// A kept image in memory is charged its pixels and the encoded bytes its key keeps alive.
///
/// Red-check: charge only the pixels.
/// ```diff
/// src/image_cache/loads.rs
/// -        SourceKey::Memory(encoded) => encoded.bytes().len(),
/// +        SourceKey::Memory(_) => 0,
/// ```
#[test]
fn an_image_in_memory_is_charged_its_encoded_bytes() {
```

The first line is the file, from the root of the test's package; a leading `/` counts from the root
of the repository, for code of a crate under the test's. The lines without a sign and those
with `-` stand exactly once in it, whatever their indentation; a line around them tells two like
places apart. A line `@@` starts another place of the same file, broken together with the first: two
guards that give one answer fall only together. A comment may hold several diffs, each tried alone.
The diff of a test that only one system builds says which as it opens, ` ```diff windows ` (or `macos`,
`linux`): a run elsewhere passes it over, and `weekly.yml` tries it there with `--of-this-system`.
The function under the comment is a test, a case that a test of the package runs from its table, or
one that a test binary with a `main` of its own runs under the name of the function.
A `Red-check:` in words alone is refused. A break that no single file holds, or that only a real
graphics card shows, is told without the word.

```bash
cargo run -p red-checks                      # each break; fails when a test does not notice its own
cargo run -p red-checks -- flui-assets       # those whose package, file or function has this, or one of several, in its name
cargo run -p red-checks -- --list            # name them and run none
cargo run -p red-checks -- --part 2/3        # the second third of them
cargo run -p red-checks -- --since main      # those the branch wrote or changed since it left main
```

`tools/preflight.sh` runs the last one: a diff nobody has tried is a claim like the words were.

The breaks are applied in a worktree under `target/red-checks`, with a build directory of its own
that stays for the next run, so the checkout is never broken. It holds the uncommitted changes of
tracked files too.

The breaks of a package are built once: where a break stays inside the bodies of functions, the
broken body stands beside the one that is there, and the environment variable `RED_CHECK` of a run says
which is on. A test then costs its own time and a second of cargo-nextest's. The others are applied one
at a time, each with a build of its own of about twenty seconds: a break of a shader, of a constant or a type,
of a `const fn`, of a function that returns an `impl Trait` and of a macro crate, one that does not compile
beside the others, and one that went unnoticed, which is judged once more alone before it is told.

The `red-checks` jobs of `weekly.yml` share them all. A pull request runs `every_break_still_finds_its_code_and_its_test`
alone, which builds nothing: code that moved away from a break fails it, and the same change writes
what breaks the test now.

### A change's own lines

Before the review of a change, and again before the review of each fix, `tools/preflight.sh`
answers the three questions of AGENTS.md "Before each push" a command answers better than the
change's author (items 10, 13 and 14). It refuses a dirty checkout unless `--allow-dirty` is
passed so the report matches `HEAD`, reads the commit rather than the working tree, prints
Markdown for the pull request's `## Preflight` section, writes the same report to
`../preflight-<head>.md` beside the checkout (`../preflight-<head>-since-<commit>.md` for a fix),
and decides nothing. A run that stops early ends the file with a line saying the report is
incomplete.

```bash
tools/preflight.sh                                  # against the merge base with origin/main
tools/preflight.sh --test-package flui-widgets      # flui-widgets' tests judge the mutants too
tools/preflight.sh --since <the head the review read>   # a fix: names and expectations since then
```

- **Removed or renamed, still named.** Each Rust item (a `fn`, a type, a trait, a `const`, a
  `static`, a `mod`, a macro), Cargo feature or crate the diff takes away, with each line of a
  Markdown file other than `CHANGELOG.md`, or of a Rust comment, that still names it; for a file,
  each line of any file but `CHANGELOG.md` that names its path. An item the head still declares
  elsewhere (another type's `new`, a function moved to another file) is not listed. A struct
  field, an enum variant and a rule changed in prose are not found by name: their old wording is
  searched by hand.
- **Expectations.** Each edited or deleted snapshot, `*.stderr`, protocol schema under
  `crates/flui-protocol/tests/schema/`, file under `perf/baseline/`, `perf/size.toml`,
  `deny.toml`, `typos.toml` and `.github/zizmor.yml`, each new `#[ignore]`, and each changed file
  that holds fewer tests than before. An expectation added for new behaviour is not listed. The
  author writes under each why the old expectation was wrong.
- **Mutants.** cargo-gamma mutates the lines the whole change adds or changes under a `src/` and
  runs the tests that reach them. The section lists each mutant that survived and each that no
  test reached; the author answers each as a missing test, which the change then adds through the
  public API, as an equivalent mutant (one no input tells apart, like `<` against `<=` at a
  boundary both branches agree on), or as a line built only for another target.
- **Breaks the tests name.** Each `Red-check:` diff the change wrote or edited is
  [applied](#a-break-a-test-names), and the section lists those a test does not notice or that do
  not build. `--no-breaks` counts them and tries none, for a change whose breaks were all run
  already; its author says so.
- **Review record.** Three lines the author fills in once the review ends, the read of each fix
  included: the readers (the lenses and judge of `review-before-merge`, another reader, or the
  author alone), the rounds, and the output tokens the reads cost as the workflow prints them, or
  "not counted". With them a later measure of the reviews (#3456) can tell a change with fewer
  findings from a change that was read less.

The mutation run gets a worktree of its own, `../mutants-<head>`, checked out detached at the
head, so nothing edits its sources while it runs and the worktree itself says which commit its
report belongs to. Its `change.diff` is the change's diff over `src/` from the merge base, also
under `--since`: that is the diff the review checks the report against. `--since` refuses a branch
that took main's commits after the read, whose diff would hold main's own edits. The crates that
own the changed lines always judge the mutants with their tests, and each `--test-package` adds a
crate whose tests join them: cargo-gamma's own `--test-package` replaces the mutated crate's tests
rather than adding to them, so the script names the owners itself. The diff names
only files under a `src/`: cargo-gamma mutates the sources of library and binary targets and
refuses a diff that names any other Rust file (a test, a bench, an example, a build script) rather
than report a score for part of the change. It mutates the lines it has a mutator for, so a
`const fn` body or a type definition produces no mutant, and an empty report is not a proof that
every line is pinned. It leaves out a module behind a `cfg` a build script sets, which rustc cannot
name to it, so the script sets those the workspace has (`x11_host`, `driver_agent`) in `RUSTFLAGS`;
a run by hand sets them too. `gamma.toml` skips the tests that run rustc or cargo themselves (the
trybuild suites, the generated projects and `flui run`'s builds of a small application), which would
otherwise cost a full compile for every mutant.

The worktree goes to the review workflow as `mutants` and the report file as `preflight`. The
workflow uses the run only when the worktree is checked out at the reviewed head with nothing in
it but `change.diff`, the report in its `target/cargo-gamma/` was written after that diff, the diff
is the reviewed head's over the same paths, and the run judged at least one mutant. Each mutant
that survived, and each that no test reached, goes to the review's judge, who confirms it as a
missing test or rejects it as an equivalent mutant or a line built only for another target; one
the tests timed out or ran out of memory on is listed for the author. The records reader starts
from the report's removed names and expectations. The worktree is removed after the merge like
any other. The workflow's own branches are checked by
`node .claude/workflows/review-before-merge.test.mjs`.

## Fuzzing

Code that parses bytes nobody vouches for has two tests of the same
property. A property test draws the bytes at random wherever its crate's
tests run. A fuzz target hands the same bytes to libFuzzer, which keeps each
input that reached new code and mutates it, so it gets past a header check
or a method name that random bytes almost never satisfy. The property is one
function, which both call: under the crate's `tests/support/` when the entry
is public, and beside the parser when the entry is the crate's own, as
flui-native's are. There the crate's `testing` feature exports each property
for its target (`flui_native::testing::foreign_bytes`). Each of them builds
on Linux, where the fuzz build runs: the Windows drag's pure part is built on
every target with that feature, as its property test runs on every host.

| Target | Entry | Property |
|--------|-------|----------|
| `image_decode` | `Image::decode` and `Image::decode_at` at half the source (flui-painting) | an image within `MAX_DECODED_IMAGE_BYTES` or a typed error, and no block the decode or its reduction asks for larger than that limit |
| `agent_wire` | a development agent's `Session::receive` (flui-runtime) | whole lines of the protocol; a line that names a request names one sent and not yet answered; never more lines written than received, events aside; nothing to a client whose first line is not a hello with the token |
| `xim_wire` | the X11 input method client's `Message::decode` and its COMPOUND_TEXT reader (flui-native) | a message or a typed refusal, and text or none, with no panic |
| `clipboard_text` | the Linux hosts' `TextForm::decode` of a selection's text (flui-native) | in every form, exactly the length `decoded_len` measured before decoding, the figure an oversized text is refused by |
| `drag_offer` | the X11 and Wayland drags' `Kind::payload` (flui-native) | in every kind a drag's types offer, a payload of exactly the length `decoded_len` measured before making it |
| `ole_drag` | the Windows drag's `decode` of each clipboard format and its identity reader, the pure part built on Linux too (flui-native) | a payload no larger than its bytes make, or `TransferError::Decode` |
| `wayland_arrays` | the Wayland host's `ToplevelStates::decode` and `WmCapabilities::decode` (flui-native) | the whole values the array holds: a trailing partial value ignored, an unknown one skipped |

A bound the parsed value cannot show, such as a decoder's working memory,
is held by the property from the entry's own constant: both binaries of
`image_decode` install the property's global allocator, which keeps the
largest block each thread asked for. The block is bounded, not the sum of
the blocks live at once, as `MAX_DECODED_IMAGE_BYTES` states. The wire
property is checked as the session writes, against what the client had sent
by then; its run also caps a single allocation at 64 MiB, which a
conversation of 2 KiB comes nowhere near, and so do the native hosts'
parsers, which make at most a few times the 4 KiB they read.

A target is an example of the crate it tests, `crates/<crate>/fuzz/<name>.rs`,
so it builds from the workspace's lockfile, with the versions an application
ships. `.cargo/fuzz.toml` holds what a fuzz build adds: `--cfg fuzzing`,
coverage counters and AddressSanitizer, for x86_64 Linux. The manifest names
`libfuzzer-sys` under `cfg(fuzzing)`, so no other build compiles it. That
flag reaches every crate of the build, and `png` and `fdeflate` skip their
checksums under it, so that a mutated image gets past its CRC to the decoder
behind it. Each target's package, seeds, longest input and limits are its row
in `fuzz.yml`'s matrix; the run and the replay below take them from there:

```bash
# a run: <package>, <seeds>, <max_len> and <limits> are the target's row
mkdir -p target/fuzz/<target>/corpus target/fuzz/<target>/findings
cargo +nightly --config .cargo/fuzz.toml run --locked --target x86_64-unknown-linux-gnu \
  -p <package> --example fuzz_<target> -- \
  target/fuzz/<target>/corpus <seeds> \
  -artifact_prefix=target/fuzz/<target>/findings/ -max_total_time=60 \
  -max_len=<max_len> <limits>
# a replay: the finding's file in place of the corpus and seeds, with the row's limits
cargo +nightly --config .cargo/fuzz.toml run --locked --target x86_64-unknown-linux-gnu \
  -p <package> --example fuzz_<target> -- target/fuzz/<target>/findings/crash-<hash> <limits>
```

It needs the nightly toolchain on x86_64 Linux; on another host cargo fails
to build the sanitizer target. A `RUSTFLAGS` or `CARGO_ENCODED_RUSTFLAGS` in
the environment replaces the file's flags, and any `target.<triple>` or
`target.<cfg>` rustflags another config file sets (your `~/.cargo/config.toml`,
a linker flag), or `CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS`, is
joined to them, so a replay leaves them out; `cargo +nightly -Zunstable-options
--config .cargo/fuzz.toml config get target` shows what it builds with. The night's nightly is in its log: the toolchain step prints `rustc
+nightly --version --verbose` with its commit hash. rustup's
`nightly-<date>` is the date it was published, usually the day after that
commit date, so a finding that depends on codegen replays with the
`nightly-<date>` whose `rustc --version` names the same hash. libFuzzer keeps
the inputs that reached new code in the corpus
directory and writes the input that ended a run to `findings/`, named by what
it did (`crash-`, `timeout-`, `oom-`, `leak-`). It reads a directory as a
corpus and fuzzes it without end, so a replay names a file. The example built
without the file reads the files named on its command line with the shipped
decoders and no sanitizer: it shows what an application does with an input,
and it refuses a PNG whose checksum the fuzzer never repaired, so it does not
stand in for the replay.

`fuzz.yml` runs each target as a job of its own for ten minutes every night
against main, carries the corpus from one night to the next, uploads what a
failing run found as `fuzz-findings-<target>` and keeps the "Fuzzing failed
on main" issue open while a run is red. No pull request runs it (ADR-0376): a change to a target,
its seeds or what it is built from runs the workflow on its branch (`gh
workflow run Fuzz --ref <branch>`) at the head that merges, and the night's
run sees every other change.

A finding is fixed with a named case in the owning crate's tests that holds
the input (as `a_header_past_the_limit_is_refused_before_decoding` holds its
header), not with the raw file; a PNG's case restates the checksums the
fuzzer left wrong, or the test's decoder refuses it before the defect. A new
parser of foreign bytes adds its target as an example of its crate, its seeds
under `crates/<crate>/fuzz/seeds/<target>/` and a row of `fuzz.yml`'s
matrix.

## Benchmarks

A `criterion` bench answers a question about wall time on a quiet machine, and its file's header
names that question (ADR-0396 §6). It is not a regression gate: a cost a change must not raise is a
counted `perf_*` scenario, held by its file (see "Phase counters and the perf baseline" below),
and a bench whose question such a scenario answers becomes that scenario. A bench whose question
was a decision now made, such as one design against another, leaves the tree with the decision,
and its numbers stay in the pull request that made it, unless an accepted ADR keeps it to see that
the decision still holds (`signals_rebuilds`, `virtualizer`).

A bench whose input holds a render owner names a batch below 4 095 inputs
(`BatchSize::NumIterations` or `BatchSize::PerIteration`): a process holds at most 4 095 render
owners at once (ADR-0565 §3), and `BatchSize::SmallInput` keeps a tenth of a round alive, 6 554
inputs for a fast bench. No CI job runs a bench; `PipelineOwner::new` panics at its first run with
the bound and the batch sizes that respect it.

Results are written under `target/criterion/` as HTML reports.

`cargo bench -p flui-widgets --bench signals_rebuilds -- --noplot`
(`crates/flui-widgets/benches/signals_rebuilds.rs`) reruns the comparison behind ADR-0074's go/no-go: `setState` against UI runtime-scoped signals on
the same widget tree, printing a table of elements rebuilt per `RebuildReason` and
layout roots per frame before the criterion timings. The counts come from two telemetry
accessors any test can use: `BuildOwner::last_frame_build_report()` (what the last
`build_scope` rebuilt, split by cause — read it after a pump, before the next one) and
`PipelineOwner::layout_roots_total()` (monotonic; a frame's figure is the difference
across it, because `run_layout` runs several times per frame).

CI builds every bench and lints it (`clippy` type-checks them on every pull request, and the `test`
job's `cargo build --all-targets` step links them in the full lane), so a bench always compiles; no job
runs one, since shared runners are too noisy to compare timings on. A comparison is local, one target at a time:
`cargo bench -p <crate> --bench <target> [--features <its required features>] -- --save-baseline before`
on the base commit, then the same with `--save-baseline after` on the change, and
`critcmp before after` (`cargo binstall critcmp`). Criterion also prints its own change estimate
against the last run of the same bench.

### Phase counters and the perf baseline

Timings are noisy; counts are not. `PipelineOwner::counters()` reports what the
pipeline did per phase — layout passes and roots, nodes laid out and painted,
layers produced and grafted from retained boundaries, semantics nodes
published, frames produced — as monotonic totals (a frame's work is the
difference across it; see `crates/flui-rendering/ARCHITECTURE.md`, "Phase
counters"). A `FrameReport` is the difference of every running total of the
window, read on both sides of what it reports: the pipeline's counters,
`BuildOwner::build_totals()` (elements built in each build pass, builds run per
cause, elements mounted and unmounted), the test-only probes of the pipeline
and the text context (`PipelineOwner::probes()`: render objects created, render
nodes hit-tested and watched leaders read; the text context's paragraphs shaped) and the
retained scene's totals (the damage is the last patch's). `Frame::report` is that
difference across the frames of the tester's last move of its clock
(`Tester::pump`, `pump_for`, `freeze_at`) or its last `replace_root`.
`Tester::measure` returns a `Measured`: its `cost()` (what the steps asked of the
heap, and the window a hold counts instructions in) and its `report()`, the
difference across the whole window, so every frame a step ran (an action's, an
`expect`'s, a settle's) and the hit test of input delivered outside any frame
count there and not in `Frame::report`
(`a_measured_window_reports_the_frames_and_hit_tests_of_its_steps`).
`crates/flui-view/tests/perf.rs` reads its frames that way; the scenarios
of `crates/flui-widgets/tests/perf.rs` still count with the deprecated
`LaidOut::pump_report`, which counts a frame alike
(`measure_unobserved_matches_pump_report`).

A window with a renderer (`TestWindow::drawn_by`) adds a section: what the renderer did over the same
frames, the counts `Present::present` returned. `FrameReport::counters` lists them after the frame's
own, so a scenario hands both to its hold in one call, and a failed hold names the moved ones under
`raster (RasterCounters)`. A window with no renderer lists no raster key, and no list holds a timing,
a level of the engine's memory or a count of content refused or drawn by a fallback.
`Tester::measure` reports no raster section: its cost would count the renderer's heap with the frame's.

`crates/flui-widgets/tests/perf.rs` drives a fixed app — a label over a lazy
10 000-row list — through a one-screen scroll (measured once as the first after
mount on the binding, and once after earlier scrolls through the UI runtime,
where it must build every newly visible row, two consecutive scrolls must cost
the same within a slack, and the frame after a scroll must cost what an idle
one does; the two rows run on different drivers and are not compared) and a
full reassemble, a `SlideTransition` tick over a painted panel, and a label
change over an eager column of 500 and of 5 000 buttons, and asserts budgets
on those reports. Each
record also carries what the measured frames asked of the heap on the test
thread, counted by the target's `#[global_allocator]`: `allocations` (a
`realloc` included), `reallocations` (buffers that outgrew their capacity) and
`allocated_bytes`.

`crates/flui-rendering/tests/perf.rs` holds the pipeline alone, with no views,
text or window: a bare `PipelineOwner` whose frames apply to a `SceneHost`,
over a root of rows that are repaint boundaries, each over one leaf, and
semantics boundaries in the scenario that turns semantics on. It changes one
leaf's size, color or label on 500 and on 5 000 rows
(`perf_scaling_` scenarios, which also assert that the pipeline's counters are
equal on both trees), and holds what inserting 1 000 rows and their first frame
cost.

`crates/flui-view/tests/perf.rs` holds the element tree through a `Tester` with
no agent, over a column of stateful rows whose leaves a rebuild leaves alone,
so layout and paint stay out of a change's cost. It rebuilds one row, and
changes an inherited value that 10 rows depend on, on 500 and on 5 000 rows
(`perf_scaling_` scenarios, which also assert that the last frame's counters
are equal on both trees), and holds what replacing a leaf with 1 000 rows
costs.

`crates/flui-engine/tests/perf.rs` holds the GPU work of a warm 2D frame drawn
by a `FramePainter` on the test device, without the `Tester`:
`path_free_frame`, a frame of rects, text, an image, layers and a filter, and
`path_heavy_frame`, the same with 450 paths, strokes and dashes. Each file holds
the frame's `GpuWork` counts (render passes, draws, texture copies, texture
creations, the passes drawn at four samples and the passes downgraded to one),
so a path that opens a pass of its own, or a frame without one that draws at
four samples, moves a count
([ADR-0454](adr/ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md)).

Its module `window_frames` holds what the renderer of a window (`flui_engine::testing::WindowRenderers`)
does for a scene of 1 000 chunks, by the raster keys of a frame's report
(`flui_testing::raster_counters`): the first frame, which records every chunk; one chunk recoloured,
which is all its frame records; a panel recoloured under five rows of cells, which are replayed from
what the renderer kept; and a list scrolled by its window's height, which records the rows that came
into view.

`tests/perf.rs`, the facade's own target, holds a whole application: the
acceptance application of `tests/fixtures/acceptance_app/`, mounted through a
`Tester` with no agent in the window its own rows use, over fresh storage. It
holds its start, from replacing an empty root to the settled Home screen with
its list, by the elements and render objects it settles in, and a frame of the
settled application, which builds, lays out and paints nothing. Then it holds
the steps a user takes from Home, each run until the application settles:
open a note, type into its title, push and pop Settings, toggle compact rows,
and drag the notes list by most of a screen with no fling. A tester with no
agent resolves no locator, so a step aims at the render object it picks with
`Frame::read_all`: the paragraph that shows a label, the one text field.

With `FLUI_PERF_BASELINE` set, each scenario holds every count to its file
under its target's `perf/baseline/` before it asserts its budget, through the
one holder every perf target uses, `flui_testing::perf::Baselines`
([ADR-0396](adr/ADR-0396-a-perf-scenario-is-one-workload-every-instrument-measures-and-its-costs-are-a-file-beside-it.md) §2).
The `perf` targets of flui-engine, flui-rendering, flui-view, flui-widgets, flui-material, flui-cupertino and the facade hold
their files this way:

```bash
cargo nextest run -p flui-widgets --test perf                          # the budget assertions alone
FLUI_PERF_BASELINE=check CARGO_PROFILE_DEV_OPT_LEVEL=0 cargo nextest run --locked --workspace --exclude flui-native --features flui/material,flui/cupertino,flui/native,flui/serde --test perf   # and every count against its file
FLUI_PERF_BASELINE=bless CARGO_PROFILE_DEV_OPT_LEVEL=0 cargo nextest run --locked --no-fail-fast --workspace --exclude flui-native --features flui/material,flui/cupertino,flui/native,flui/serde --test perf   # rewrite the file of each scenario that passed
```

The comparison is exact, and how a difference counts depends on the counter.
A work counter (elements rebuilt, nodes laid out or painted, layers, frames) has
to match its baseline: a rise is a regression, and a fall is work that went
missing until a bless records it as meant, in the PR that changed it. A cost
counter (a name with `alloc` or `bytes` in it) only has to stay at or under its
baseline: a fall passes, so a PR that makes a scenario cheaper does not touch
the baseline. After it merges, a bless on a fresh `main`, committed alone,
ratchets the files down, and any thread may do it; from then on a rise back to
the old value fails. A counter on one side only fails. A bless writes a
scenario's file only when its body runs to its end, so a broken budget blesses
nothing; a panic while the runtime the body mounted drops comes after the write.
Each scenario has its own file, so changes to different scenarios never
conflict, and each target's `every_baseline_file_is_a_scenario` fails on a file
whose name is not in its list of scenarios. With a mode set and `FLUI_PERF_OUT`
naming a directory, each scenario writes its counts there; `perf.yml`'s `perf-counts` job runs
the perf binaries with `check` and then fails on a baseline file no scenario
wrote a record for, and prints each record that moved, which is where a cost
that fell shows. A check also writes `<scenario>.check` there: the differences it fails on, and an
empty file when it passes. No pull request and no push to `main` runs the job: it runs over main
every night and on request (`gh workflow run Perf --ref <branch>`,
[ADR-0572](adr/ADR-0572-the-perf-baselines-are-held-over-main-every-night-and-a-miss-names-its-commit.md)).
A miss over main keeps the issue "Perf counts moved on main" open, with each scenario's
differences, the largest first, and for the counts the first commit at which it misses.
`tools/perf-culprit.sh` finds that commit: it runs the check at commits after the one that last
wrote the scenario's file, or after the last run that passed where that is later, halving the
range on what the `.check` files say, and the same search runs locally:
```bash
PERF_CULPRIT_RUN='FLUI_PERF_BASELINE=check CARGO_PROFILE_DEV_OPT_LEVEL=0 cargo nextest run --locked --no-fail-fast --workspace --exclude flui-native --features flui/material,flui/cupertino,flui/native,flui/serde --test perf' \
  tools/perf-culprit.sh <a commit that held> <one that misses> <scenario>...
```

The files are blessed at opt-level 0 with the
features of the command `flui_testing::perf::BLESS_COMMAND` names, which are `perf.yml`'s and the
`test` job's without `flui/golden`: other features change what a frame builds, and the optimizer
can remove an allocation, so a run with either differs. A
count is a function of the tree and
the change, so it must not depend on a random seed: a per-frame table keyed by
ids is slot-indexed (`flui_foundation::SlotIndex`, `SlotSet`) or hashed with a
fixed hasher, never `std`'s `RandomState`, whose tombstones decide when a table
reallocates.

A scenario measures its frames inside `flui_testing::perf::measure`, which
returns their result and their `Cost`, and holds that cost with
`Baselines::hold_measured`. With `FLUI_PERF_INSTRUCTIONS=callgrind` set, each
such hold also counts the window's instructions: it runs its own test again
under `valgrind --tool=callgrind`, collecting only inside that one window, and
holds the count to the file's `instructions` line, which may rise 3% and pass
([ADR-0396](adr/ADR-0396-a-perf-scenario-is-one-workload-every-instrument-measures-and-its-costs-are-a-file-beside-it.md) §3).
A missing valgrind fails the hold. The `perf-gates` job of `perf.yml` runs the perf
targets that way, in release, every night and on request; it owns the `instructions` lines
and `perf-counts` owns the rest, at opt-level 0, and each run writes the
other's lines back unchanged. Release and opt-level 0 do different work for the
same frame, so no line is compared across the two. Instructions are blessed on
the runner alone, since callgrind's counts follow the host's valgrind and
processor: on a miss `perf-gates` blesses them, prints the diff, and uploads the
files as its `perf-instructions` artifact. A pull request whose change raises a
window's cost runs `gh workflow run Perf --ref <branch>` and commits the
artifact's files, so the next run of `perf-gates` stays green.

One window has no `instructions` line: the dashboard's messages resized at
3 000 cards (`perf_dashboard_messages_resize_with_3000_messages`), which
`perf-gates` leaves out by name. Under callgrind it alone held the job's
step for about eight minutes, and its windows at 300 and 1 000 cards keep
their lines; its work and heap lines are checked by `perf-counts` like any
other. A local run under callgrind passes the same `-E` filter as the job.

A `perf_scaling_` scenario runs one change on a small and a large tree and
holds both with `Baselines::hold_scaling`, which takes each tree's work
counters with its window's cost, holds them in its file, and asserts equal work
counters and equal heap counts on both and, when instructions are counted,
fails when the large tree costs more than 5% over the small one: a hit test
that walks every row is caught by its counter, and a frame that clears a table
the mount grew or walks the whole tree for what a few nodes report is caught by
its cost, while every counter of its work stays put.

Frame time is a trend, never a gate
([ADR-0396](adr/ADR-0396-a-perf-scenario-is-one-workload-every-instrument-measures-and-its-costs-are-a-file-beside-it.md) §4).
The nightly desktop legs drive the acceptance application through `flui mcp`
and run two app-level scenarios, `app_settings_open` and `app_settings_close`,
inside a `flui perf record` span each, named as its baseline file;
`flui perf trend` then warns when a
scenario's 90th-percentile frame time passes the 95th percentile of its last 30
nightly runs on that platform, read from the runs' `frame-times-<platform>`
artifacts. To measure a screen by hand, run the app with `flui run --agent`
and `flui perf record frame-times.jsonl --scenario <name>` beside it, act, and
press Enter.

The perf targets of flui-widgets and flui-material also hold the heap level:
`flui_testing::heap::assert_rounds_plateau`
runs a round (mount an application, drive it, drop it) again and again and
fails when the test thread's live bytes keep growing. An owner thread holds
its state in `Rc` (ADR-0323 §1), so a cycle through an element, a state, a
listener or a signal frees nothing and no tool reports it; each round would
leave one more tree behind. The counters are per thread, so the assertion is
for a round that works on the test thread: a block freed on another thread
than the one that allocated it reads as growth on one and as a fall on the
other. A round that allocates nothing on the test thread is refused.
`an_app_mounted_driven_and_dropped_again_and_again_holds_no_more_heap`
(flui-widgets) runs eager rows under signals, a scrolled lazy list, presses
through the agent, a transition stepped by hand, an implicit animation the
host's frames run to its end and the same animation dropped in flight;
`a_material_app_navigated_and_dropped_again_and_again_holds_no_more_heap`
(flui-material) pushes a page for a result, opens a dialog over it and pops
both, then drops the application in the middle of the push, with the result
still awaited, and with the dialog open. A round that drops its application
in the middle of an
animation asserts first that it is there: the fade, that the host still has
its run to drive; the push waits until the page going out and the page coming in
are both on screen. A widget
family that keeps state of a new kind (a controller, an overlay, a route)
adds its rounds there, one settled and one dropped in flight. A leak a round
finds and its change does not fix is held by a `#[should_panic]` test of its
own, named in [`gaps.md`](gaps.md).

The counts above say how much a scenario asks of the heap; where it asks is
read from a profiled run of the same scenarios. Built with flui-testing's
`dhat` feature, each measured window of the facade's `perf` target records the
stack of every allocation through `flui_testing::heap::sites::SiteProfiler`
and prints, after the scenario's name, the twenty lines of FLUI code that
allocated most in it (the first frame below the allocator, the standard
library and dependencies), then the twenty that still hold most bytes when the
window ends, which is where a scenario's `live_bytes` stays:

```bash
cargo nextest run -p flui --features material,serde,flui-testing/dhat --test perf --no-capture -E 'test(perf_settings_closes_to_home)'
```

The whole profile lands in `target/dhat/<scenario>.json`, which DHAT's viewer
(`dh_view.html`, from Valgrind or online) opens for whole stacks and lifetimes.
A profiled run is many times slower; its counts equal those of a run without
the feature. Which phase a cost belongs to is the frame report's
(`Frame::report`) and, under callgrind, the measured window's
(`--toggle-collect` on `flui_perf_collected_window`, as `perf-gates` runs it).

FLUI installs no global allocator: an application keeps the system's unless it names
another. Measured on whole-application scenarios (Linux x86_64, glibc 2.39, callgrind over the measured
steps, 2026-11), mimalloc 0.1.52 costs 2.6% fewer instructions than glibc's malloc in
an edit of a page of wrapped text, 10.7% fewer in a screen-a-frame scroll of a long list and 1.2% fewer
in the start of the text page: the gain
follows how much a step allocates, which the counts above keep pushing down. An application
that wants it adds `mimalloc` to its own dependencies and two lines to its binary crate,

```rust,ignore
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;
```

and accepts a C build step on every target it ships; mimalloc does not build for wasm32.

`perf/size.toml` holds what an application costs before it does anything, and
two CI jobs hold it on Linux x86_64. The `deps` job, on every PR, counts the
packages of the facade's default graph on Linux, Windows, macOS, Android and
wasm32 (`cargo tree -p flui`, normal edges, each name and version once). A
count is a function of `Cargo.lock` and the manifests, so it has to equal its
line: a change that adds a package to an application's default graph raises
that line in the same PR and says why, and one that removes a package lowers
it. The
full lane's `size` job (ADR-0375) builds projects `flui create --local`
generates in release, as `flui build --release` builds them: the release
profile the templates write and the facade's `release-max-level-info`
(ADR-0398), without the rewrites of the build machine's source paths that
`flui build --release` adds with `trim-paths`: a counter,
for the host and for wasm32. Beside them it sums the counter's
element code (`counter_element_bytes`: every symbol under `flui_view::element::`, the methods
`Element<V, A, B>` compiles once per view type and the helpers compiled once, read with `nm`
from the same build linked again unstripped), so a change that moves
view-independent element code back into every view type fails there (ADR-0405). A binary grows with every
change to the code it links, so a size fails only past 2% over its line, and
warns past 2% under it so the line follows a fall; the job's summary lists
each size beside its line, and a line is moved by hand from it, with the
reason in the PR. The summary also lists the counter's machine code by crate beside what it was when
the line was set (`[size.counter_code]`), so that a rise names the crate it came from; the two move
together, and no crate has a limit of its own. The job also fails when the counter, which draws no 3D
scene, mesh gradient, vertex mesh or sprite atlas, holds a function that draws one (ADR-0594).
A change that can move a size runs the `full` lane on its
branch (`gh workflow run CI --ref <branch>`) before it merges: a manifest,
`Cargo.lock`, the toolchain or the `flui create` templates. The checkout's `.cargo/` is not among them: the projects are
generated outside the checkout, so it does not apply to their builds. Other
code moves a size too, inside the 2%, which is what the tolerance is for.

## Linting

`cargo clippy` is the canonical lint command. The constitution requires `clippy::all` and `clippy::pedantic` at warn level workspace-wide.

```bash
cargo clippy --workspace --all-targets -- -D warnings
cargo deny --workspace --locked check bans licenses sources   # cargo-deny over every member; unused deps are the build's cargo::unused_dependencies
cargo clippy -p flui-engine --all-targets -- -D warnings
cargo clippy --workspace --fix --allow-dirty       # auto-fix where Clippy can
```

## Formatting

`rustfmt.toml` is authoritative. Edition 2024, `max_width = 100`, `fn_params_layout = "Tall"`, `use_try_shorthand = true`, `use_field_init_shorthand = true`, `force_explicit_abi = true`.

```bash
cargo fmt --all                       # format the entire workspace
cargo fmt --all -- --check            # CI gate: fail if anything is unformatted
cargo fmt -p flui-engine              # format a single crate
```

## Documentation Build

```bash
cargo doc --workspace --no-deps                       # build rustdoc for FLUI crates only
cargo doc --workspace --no-deps --open                # open in browser
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps  # treat doc warnings as errors
```

The constitution requires `///` doc comments on every public item and `//!` overview at every crate root.

## Test Conventions

- **Unit tests** live in the same file under `#[cfg(test)] mod tests { ... }`.
  `flui-widgets` unit tests must not use the headless harness: `flui-testing` depends on
  `flui-widgets`, so a unit test under `src/` links a second copy of the library. It still
  compiles, but the catalog's inherited views the harness installs (the focus parent
  `app_root` publishes, the themes) are the other copy's types, so the test's own lookups of
  them read `None`. Nothing but review catches it; a test that mounts a tree lives in `crates/flui-widgets/tests/` (ADR-0083 §4).
- **Integration tests** live in `tests/` per crate. Cross-crate pipelines are tested in `flui-engine`.
  A crate's root `tests/*.rs` files compile as modules of **one** integration-test
  binary (`tests/main.rs` with `#[path]` module declarations, `autotests = false`
  plus a `[[test]]` in `Cargo.toml`, named after the crate without its `flui-`
  prefix: `widgets_it`, `scheduler_it`, `app_it`, …; `flui_testing_it` is the one
  pre-existing exception), because every
  auto-discovered per-file target links the whole dependency stack again. A test
  that *writes* process-global state — a `#[global_allocator]`, the global
  `tracing` subscriber slot or callsite-interest cache, an environment variable —
  keeps its own `[[test]]`
  target, with the reason in a comment beside it; so do `harness = false`,
  trybuild/`compile_fail`, and feature-gated targets that CI runs by name.
  `flui-log` is the deliberate exception: each of its files owns one scenario
  that installs the global subscriber, so each stays a binary of its own.
  A crate whose suites share a `tests/common/` helper module (`flui-material`, `flui-cupertino`)
  declares it once, as `mod common;` in `tests/main.rs`, and each suite imports it
  with `use crate::common;`: a `mod common;` inside every `#[path]`-loaded suite
  would load the same file once per suite, which `clippy::duplicate_mod` rejects.
- **A behavioural scenario is its own `#[test]`.** Each scenario with distinct setup or
  assertions is a named `#[test]` function in its topic module, so nextest runs, filters,
  times and bounds it in a process of its own. A table holds rows that differ only in input
  data, or native cases that share one expensive display server.
- **A compile-time guard is a trybuild case.** A code that must not compile (a privacy or
  sealing guard, a missing auto trait, a borrow the API refuses) is a file under the crate's
  `tests/ui/` with the exact `.stderr` trybuild compares, run by its `compiler_guards` target in
  the `trybuild` test group. A `compile_fail` doctest passes on any error, a typo or a moved path
  included: stable rustdoc does not check the code after `compile_fail,` (issue #1269), so a step
  of CI's `checks` job refuses one outside `tests/`. Where a trybuild case cannot run (a file
  Linux does not compile), the doctest stays beside a twin that compiles and differs only in the
  refused line, and the step names the file.
- **Property-based tests** use [`proptest`](https://docs.rs/proptest) for layout algorithms and geometric operations.
  Each says [where its cases have to get](#where-random-cases-have-to-get).
  A strategy for a type of a crate is in its kit: `flui_rendering::testing::strategy` draws box constraints,
  behind the feature `strategy`, so the kit alone links no `proptest`.
- **No mocking frameworks.** Use trait-based test doubles. The headless host is the canonical test surface for platform-dependent code; its type (`HeadlessPlatform`), its window, its doubles (`FakeTextInput`, `FakeAccessibility`) and its `Headless*` controls are named at `flui_native::testing`, which `flui-native`'s `scripted` feature compiles and a crate whose tests drive it turns on in its dev-dependency.
- **One window double.** A test that needs a window and not a host builds `flui_platform::testing::MockWindow` (the kit does not re-export it): standalone or over a host's window, with builders for what the test sets, recordings for what it reads back, an observer for code it runs at each call, and values it keeps that drop with the window. No test implements `PlatformWindow` itself; a test that needs something the double lacks adds a builder to it.

## Test Harnesses (`testing` feature)

The rendering stack ships opt-in test harnesses (off by default so they never
land in normal/release builds). Each crate enables `testing` for its own
tests/benches/examples via a self dev-dependency; downstream crates opt in with
`features = ["testing"]`.

**Per-crate guides (API reference + examples):**

| Crate | Doc | Entry point |
|-------|-----|-------------|
| `flui-rendering` | [crates/flui-rendering/docs/TESTING.md](../crates/flui-rendering/docs/TESTING.md) | `RenderTester`, `Probe`, `box_node` / `sliver_node`, multi-frame `FrameRun` |
| `flui-layer` | [crates/flui-layer/README.md](../crates/flui-layer/README.md) | `SceneBuilder`, `inspect::structure` / `clip_rects` / `first_picture_bounds` |
| `flui-painting` | [crates/flui-painting/src/testing.rs](../crates/flui-painting/src/testing.rs) | `record`, `command_count`, `bounds` |
| `flui-foundation` | [crates/flui-foundation/docs/TESTING.md](../crates/flui-foundation/docs/TESTING.md) | `inspect::{Inspect, SnapshotNode}` for structured assertions (no `testing` module) |
| `flui-testing` | [crates/flui-testing/README.md](../crates/flui-testing/README.md) | `HeadlessHost` (`pump`, `run_script`), `replay::PointerScript`, `a11y::A11yQuery` — a **dev-dependency**, not a `testing` feature |
| `flui-testing` (widgets) | [crates/flui-testing/ARCHITECTURE.md](../crates/flui-testing/ARCHITECTURE.md) | `scenario::Tester` for a new widget test; `widgets::{lay_out, LaidOut, settle_lazy}` and `widgets::harness::{mount, mount_with_ime}` for the `flui-widgets` cases the tester cannot reach yet |

| Crate | What it gives you |
|-------|-------------------|
| `flui-painting` | Builds a `DisplayList` without `Canvas::new()` / `finish()` boilerplate. |
| `flui-layer` | Declarative `LayerTree` builder and layer walkers reused by `flui-rendering`. |
| `flui-rendering` | Real `PipelineOwner` trees (Box + Sliver), layout/frame depths, animation helpers. |
| `flui-testing` | A whole headless frame on a virtual clock: gesture deadlines, animation ticks, async tasks, build/layout/paint/composite, semantics, scripted gesture replay. |
| `flui-widgets` | A mounted widget tree: geometry probes, synthetic pointer/scroll input with per-contact identity, root swap, lazy-sliver settling. |
| `flui-foundation` | The `inspect` substrate: `Inspect`, `SnapshotNode::{get, fact_as, find_by_kind}`, `render`. |

Render-tree snapshots are backed by `flui_foundation::inspect::Inspect`: every
node self-describes its own **user-config** fields (a `RenderFlex`'s
`main_axis_alignment`, a `RenderPadding`'s `padding`) as typed values, while
`PipelineOwner` adds committed **runtime** facts (`offset`, `size`, sliver
`geometry`) when building the tree. Field names use **snake_case** (Rust idiom,
not Dart camelCase). Prefer a typed `Value` or `#[derive(Inspect)]` over
`Value::Debug`, which is counted as untyped in `SnapshotNode::debug_fields`.

Structured assertions should read the typed snapshot, `Probe::render_snapshot()`
or `Probe::node_snapshot(id)`, by type: `node.get::<f64>("width")`,
`node.fact_as::<Size>("size")`, `tree.find_by_kind("RenderFlex")`, instead of
substring-matching `Probe::dump()`. In a widget test, `Tester::frame` reads a render
object by its type (`Frame::only`, `read`, `geometry`), and `Tester::inspect_widget_tree`
and `inspect_render_tree` answer a whole tree as an agent reads it, each render object with
its fields and where the window shows it (`InspectNode::shown`). The tester has no read of
one node's typed fields, so a test that needs those uses `LaidOut::render_node(id)`.
A `Probe::dump()` is what a failing assertion should print to show *why*.

```bash
cargo test -p flui-objects --test render_object_harness
```

### Render-object harness catalog

`crates/flui-objects/tests/render_object_harness.rs` is the CI-facing
catalog: every concrete `RenderBox` / `RenderSliver` type is mounted
through `RenderTester`, laid out (or painted when hit-test / layer
structure matters), and asserted via `Probe` + structured diagnostics
queries. The file header lists a per-type coverage map, which
`coverage_map_lists_every_render_object_type` holds to `RENDER_OBJECT_TYPES`, the
[manifest of the exported render types](../crates/flui-objects/tests/render_object_harness.rs);
`catalog_covers_every_render_object_name` fails CI if any type is not named, as a
whole identifier in code (a comment does not count, a string does), in a row (a
column-0 `fn harness_*` under any visibility, with no attribute over it but `#[test]` and no
block comment opened above it) of that file or of a family file under
`tests/harness/` that its `FAMILY_FILES` lists and that it mounts. The guard reads
text, and those files keep to its limits: a row or mount line written at column 0
inside a multi-line string literal is indistinguishable from code, so literal guard
input is written on one line with `\n` escapes; and strings are not told apart
from code, so no string in a code line holds a `/*` its line does not close (it is
spelled through `BLOCK_COMMENT_OPENER`), and none holds `//` followed later on its
line by a block comment. `family_files_are_mounted_and_listed` fails CI if those three
disagree; and `render_object_types_match_exports` fails CI if
the catalog and this crate's `pub use` exports diverge. Add a harness test
when landing a new render object so layout, hit-test, and config/runtime
diagnostics stay pinned without visual inspection.

What holds of every type is asked once, of each row of the table in
`tests/harness/configuration.rs` (one tree per type, which
`a_layout_leaves_the_configuration_as_it_was` holds to `RENDER_OBJECT_TYPES`), not in a row per
type. `tests/harness/predictions.rs` holds each box to its intrinsics, dry layout and dry
baseline. `tests/harness/frame_contracts.rs` holds each type's frame under two constraints: the
geometry and the draw commands are finite and the frame after it is idle
(`every_frame_is_finite_and_the_next_one_is_idle`), a layout depends on its constraints alone
(`a_layout_depends_on_its_constraints_and_not_on_the_layouts_before_it`), and a hit names only
boxes under the point (`a_hit_names_only_boxes_under_the_point`). The predictions, the finite and idle
frame and the layout by its constraints alone are asked again of each row under 256 constraints drawn at
random (`any_constraints::each_row`), which names the smallest that break them; of a type that keeps a place,
a scrolled viewport for one, the last asks the sizes alone. A type a contract cannot hold of
is listed beside it with the reason. A new type's row in the table gives it all of them, and its
hand-written rows hold what the type alone does.

Parent metadata that widgets normally write before layout (stack
positioning, flex factors, future animation parent slots) can be expressed
in harness trees via [`ParentDataSeed`](../crates/flui-rendering/src/testing/parent_data.rs)
on [`TreeNode::with_parent_data_seed`](../crates/flui-rendering/src/testing/tree.rs).
The harness installs each seed on its node at mount, through the same
`PipelineOwner::update_parent_data` a view writes with, so the parent reads it as it reads a
view's and the configuration record describes it.

### Multi-frame and animation testing

After `.run_frame()`, [`FrameRun`](../crates/flui-rendering/src/testing/harness.rs)
supports deterministic multi-frame scenarios (no wall clock):

| Method | Use when |
|--------|----------|
| `update` + `pump` | Layout changed (padding, size, sliver extent) |
| `update_paint` + `pump` | Paint-only change (color, opacity) |
| `advance_layout` / `advance_paint` | Shorthand: mutate + one frame |
| `simulate(ticks, \|t, run\| …)` | Tick loop: mutate in closure, auto-pump each step |
| `pump_frames(n)` | Skip `n` frames (idle frames produce no layer tree) |
| `pump_idle_frames(n)` | Strict: panic if any skipped frame paints or stays dirty |

Pair with `AnimationController::tick_at(t)` inside `simulate` for
production-faithful animation tests. Assert per frame via `Probe` (`offset`,
`box_geometry`, `picture_bounds`, `property`) and what the frame painted
(`FrameRun::paint`: `opacities`, `pictures`). See
`crates/flui-rendering/tests/animation_pipeline.rs`.

## Headless frames and widget trees

A widget test mounts its tree on `flui_testing::scenario::Tester`
([Application tests through the facade](#application-tests-through-the-facade)): `Tester::mount`
attaches it to a headless host under the UI runtime's own root scopes, as `run_app` does, every
frame, the mount included, is `UiRuntime::pump` on a virtual `ManualClock`, and `Tester::frame`
reads render objects by their type.

`flui_testing::host::HeadlessHost` is the frame tier under it: a non-singleton, sleep-free host
whose `pump(dt)` runs the same frame transaction a platform runner drives. A test reaches it
directly only for a host case the tester cannot reach yet, since ADR-0400 makes it private
([gaps](gaps.md#accepted-adr-sections-not-built-yet)).

```rust,ignore
let mut host = HeadlessHost::new(HeadlessWindow::new(800, 600));
host.attach(&root)?;
let _ = host.pump(Duration::from_millis(16));
```

`flui_testing::widgets::lay_out` and its `LaidOut` are the widget harness the tester replaces
(ADR-0400 §1): it mounts the tree in a `HeadlessHost` and adds geometry probes, shared by
`flui-widgets` (through its `tests/common/mod.rs` re-export) and `flui-testing`'s own tests.
A new test does not use it; an existing one stays on it only for a read or a verb
the tester lacks, which the gaps entry lists. Two behaviours of the harness to know before
writing an assertion on it:

- **Lazy children build after paint**, not during layout, so a
  triggering change (initial mount, a root swap, a scroll) needs two ticks to
  settle. Use `settle_lazy`.
- **A contact's route is captured on its Down** and reused for that contact's
  remaining events, so a harness hit-test hook fires once per contact, not once
  per event. Give each contact its own `PointerId`.

### Motion a person would notice

`flui_testing::motion` records what the window shows each frame and fails on motion a person
would notice: something that pops in or out, jumps, snaps its opacity, flickers, overshoots,
never settles, or keeps the window asking for frames after it ends
([ADR-0321](adr/ADR-0321-a-motion-gate-reads-what-the-window-shows-each-frame.md)). Drive the
change through a `MotionRun` over a `LaidOut` (the tester records no motion yet, so a motion test
is one of the cases that stays on the harness, as the gaps entry lists), then gate the recording:

```rust,ignore
let mut run = MotionRun::new(&mut laid);
run.act(|laid| laid.pump_widget(tree(true)));
run.play(Duration::from_secs(1), Duration::from_millis(16));
assert_smooth(&run.finish(), &[
    Allow::new(Rule::Jump, "RenderPadding", "the inset changes at once by design"),
]);
```

An `Allow` row names a part of a node's locator and a reason; a row that matches nothing fails
the gate, so the list shrinks as the motion it excused is fixed. The thresholds are
`MotionConfig`. Examples of every rule: `crates/flui-testing/tests/motion_gate.rs`.

### Scripted gestures

`flui_testing::replay` scripts a gesture as data with explicit virtual-time
offsets and replays it by advancing the clock — so the timing that decides a
deadline-driven recognizer's verdict is part of the script, not of how the test
process happened to be scheduled.

```rust,ignore
laid.replay(&PointerScript::long_press(at, Duration::from_millis(600)));
host.run_script(&PointerScript::fling(from, to));
```

Presets: `tap`, `double_tap`, `long_press`, `drag`, `fling`, `swipe`, `pinch`.
Anything else is built per device — `TouchScript`, `MouseScript`, `PenScript`,
`TrackpadScript`, `VirtualScript` — whose `build()` refuses a contact that went
down and never came up. A `frame()` step is a frame, so a script states which
events share one. `HeadlessHost::run_script` delivers a script to a UI runtime,
`HeadlessHost::find_center` finds its target by semantics role and label, and
`HeadlessHost::pump_until_settled` runs frames until the host's list of what keeps the
application from being idle (`HeadlessHost::unsettled`, ADR-0400 §3) names no cause, bounded by a
frame limit; `time_to_next_frame` is that list's wake, and the agent's `wait.settled` is answered
from the same list.

### Input recordings

`flui_testing::recording` records the `HostInput` a runtime applies, with the
arena decisions it made and the preference revisions in between, as JSON Lines
(ADR-0215). Text is redacted unless the header asks for `Privacy::KeepText`.
`ReplayableRecording::read` checks a whole recording, through its `End` row,
before `HeadlessHost::replay` applies any of it, and the replay returns the
decisions to compare with the recorded ones:

```rust,ignore
let writer = RecordingWriter::try_new(Vec::new(), &host.recording_header(Privacy::Redact))?;
let recording = record(host.input_taps(), writer)?;
// ...drive the host...
let bytes = recording.finish()?;
let replayable = ReplayableRecording::read(RecordingReader::try_new(&bytes[..])?)?;
assert_eq!(fresh_host.replay(&replayable), replayable.decisions());
```

A variant added to the recorded vocabulary fails the `recording_vocabulary_table` test until
`FLUI_BLESS=1 cargo nextest run -p flui-testing --test flui_testing_it -E 'test(recording_vocabulary_table)'`
regenerates the variant table, and then `every_vocabulary_variant_round_trips_through_the_recording_dto` until the
wire form mirrors it.

### A run nobody wrote

`flui_driver::Explore` taps, types, swipes, presses keys and does the commands it finds in an application until
something goes wrong: a panic the application contained, a process that ended or stopped answering, input
left held, a control that offers a press and takes none, or a condition the test names. It answers the
fewest steps it found that make it go wrong again, taken from a fresh start:

```rust,ignore
let explored = Explore::new(|| Driver::launch(Launch::headless(app)))
    .steps(500)
    .holds("the total is the sum of the rows", |window| total_is_the_sum(window))
    .run()?;
explored.assert_clean();
```

`Explore::holds_throughout` takes a condition on how the application changes in a run, made anew for each
start: a total that never goes down.
`Explore::avoid` names what no step may reach, a button that signs out or a link out of the application, and
`Explore::stay_within` the screens it stays on.

An operation that takes arguments (`#[argument]` of an `Intent`, ADR-0526) is tried at the ends of each, between them and with a text that
is not ASCII, with nothing written for it.

`Exploration::places` is the application's code that ran. What is not in it no step reached, but for what
ran in the step the application ended with, which tells nothing any more.
`Exploration::silent` lists the controls that did nothing at all, and `Exploration::refused` the operations the application refused
with all the values they were given. A failure becomes a test of its own by
`Found::to_test`, or by its steps kept as JSON and given to `Explore::replay`. The steps are what
reproduces it: the same seed takes the same steps only while the application stays as it is.

`flui drive explore` does the same to the application of a project from the command line, with no test written
([Finding what nobody tried](../crates/flui-cli/README.md#finding-what-nobody-tried)).

`Explore::audits` holds every screen the search comes by to the rules of `audit.screen` and tells each kind of
defect once in `Exploration::defects`, with its element and the shortest way there. A defect is no failure of the
application: it ends no search and `assert_clean` does not see it.
`Explore::at_larger_text` has each different screen audited once more with its text at another size, as a person
has it who set that in the system, by the rules a layout breaks as its text grows (`AuditRule::LAYOUT`). The step
that sets the size stands in the way to such a defect, and in that to a panic it causes, so the way is replayed
and shortened, and a test written of it, as of any other step. The search goes on with the text as it was.
`flui check`, `flui drive explore` and `app_explore` ask for twice the size.

`Explore::see_each_step` shows a caller the app as each run opens it and after every step the run goes
on from, with the step's number, its window and whether the app was waited for, for what it measures
there: `flui check` asks the app after each such step what it cost. It shows the app once more where the search
audited it, so that what the audit cost is no step's
([Checking an app in one run](../crates/flui-cli/README.md#checking-an-app-in-one-run)).

`Explore::repeating_for` looks for memory that stays: after the search it goes each way that led back
to the same screen again and again and reads the app's heap after each round (`app.memory`).
`Exploration::repeated` says of each whether the heap came to rest or grew by about the same each time.
The app has to count its heap, which it does with the `heap-count` feature of `flui`; where it does not,
`Exploration::unread_heap` says why. An app in the test's own process shares its heap with the test, so
this is for one in a process of its own.

### The order threads meet in

`flui_foundation::testing::schedules::Schedules` runs a scenario of several threads many times, and
in each run they meet in another order. The threads take turns: one executes at a time, and before
each operation of `flui_foundation::sync` (a lock, a condition variable, an atomic, a started or
joined thread, a `crossing()`) a seeded choice says which goes on. A failure names its seed:

```text
the threads met in an order that fails (`Schedules::only(22)`): no thread can go on:
`scenario` waits for a notification, `flui-raster` ended
```

`Schedules::only(22)` in place of `Schedules::new(400)` runs that order again.

- No time passes in a run. A wait with a timeout ends by its notification alone, so a lost wake-up
  that the timeout hides in the application fails here. A deadline of zero is over at once, which is
  how a scenario gives up on a thread at an arbitrary moment.
- A thread that blocks on something else (a channel's `recv`, a sleep) stops the run, which fails
  after a minute. A channel's `try_send` and `try_recv` are fine beside a `crossing()`.
- A panic of a started thread fails the run, unless the scenario joins the thread and so has it in
  hand.
- It samples the orders and proves nothing about the others, and it does not see an atomic whose
  `Ordering` is too weak. `Explored::orders` says how many orders differed: assert it, since a
  scenario whose threads never meet passes too.
- Break the rule the test holds and see it fail before you trust it: a scenario that never reaches
  the state in question passes as well. Then run it once with some ten thousand orders.

The raster executor against its owner is explored in `crates/flui-engine/tests/raster_schedules.rs`.
Beside the named races, `crates/flui-engine/tests/raster_model.rs` sends the executor random commands and
checks what its owner reads against a model of the promise. The owner cannot see the thread's steps, so the
model keeps every state the thread may be in, lets each of them step, and drops those a reading contradicts;
a run fails when none is left. `proptest` cuts the commands down to the few that matter.

`crates/flui-widgets/tests/editing_model.rs` does the same for the public calls of a text field's
`TextEditingController`, which leaves out what only a mounted field's text store and keys write: any
edits, moves, undos and redos in any order beside a plain model of what its documentation promises, compared
after every step. The model holds a whole copy of the field on either side of each step, so it shares no
shortcut with the controller. A failure prints the shortest list of steps `proptest` found, and what it
found becomes a row of `editable_text_history`, not a kept seed. A new method of the controller is a `Step`
of the model.

`crates/flui-widgets/tests/router_model.rs` holds a mounted `Router` to a list of entries. Navigations
through the Router's handle, a run's, a page's and the system's Back come with frames between them or none,
so that an edit meets a transition the one before it started. The stack and what a call answered are
compared after each, and at rest the pages and the popups that are mounted: a page kept is the one that was
there. A guard refuses and redirects by rules that change between the steps, and `recheck` asks it again. Pages
hold the stack by a blocker, and what each was told it blocked is compared after every step. A
new edit of `RouterHandle` is an `Edit` of the model, and a new rule of what stays is a rule of its
`Model`.

`crates/flui-widgets/tests/branches_model.rs` does it for the tabs of a `#[nest("/", branches)]` shown by
`Branches`: which stack a tab keeps, which `go`, push or replacement brings it back or replaces it, and that
a page kept out of sight is the one that was mounted, with no other left beside it.

`crates/flui-widgets/tests/list_model.rs` does it for a mounted lazy list: one that measures its rows, one told their
heights, two of them in one scroll view, one of even rows and a grid of one column, with sticky headers where the list
has them, and reversed. The rows have their
own heights and keys. Scrolls, rows put in, taken out, moved and resized, and a viewport that changes come one
a frame. At rest the offset lies in its range, the rows in sight follow one another with no gap and reach the
ends, a scroll moved them by what was asked, a header stood at the top until its section ended, and a row that stayed
in sight kept its state.

`crates/flui-widgets/tests/gesture_model.rs` holds three `GestureDetector`s, one in another, to what their
callbacks promise. Two fingers and a mouse press, move, lift and are cancelled, with waits between them, while
the slots of the detectors change and the detectors leave the tree and come back. Whatever a detector says
began it says ended before the screen is still again, and a cleared slot is told nothing more. On the still
screen a plain gesture (a tap, two quick ones, a hold, a stroke along an axis, a tap of two fingers, a pinch) is
taken by the one detector the model names, but for a tap of two fingers over a double tap or a scale and a pinch
over a drag, whose taker it leaves open. A new slot of the detector is a field of the model's `Slots`.

`crates/flui-widgets/tests/field_model.rs` holds a mounted `EditableText` to a document that an input method, the
keyboard, the application and the focus edit in turn. After each step the text store answers the model's text,
selection and composition. The input method's copy, kept from its own edits and from what the observer is told, is
that document, and the text the owner got from `on_changed` is the committed one. Of the breaks the input method
writes the field takes what its lines allow, and keeps every break of the application that no write covered. At the
end every step is undone and made again. A new edit of `TextStoreEdit` is an `Edit` of the model.

`crates/flui-interaction/tests/focus_model.rs` holds a `FocusManager` to who has the focus, over random trees of nodes
and scopes. Nodes come, go and move, stop taking the focus and take it again; requests, Tab either way and scopes
entered move it. The manager's listener hears a chain of moves that ends where the focus is, and what a node's
listener last read of it is still so. A new way to move the focus is a `Step` of the model.

`crates/flui-widgets/tests/drag_model.rs` holds two `Draggable` cards over three `DropTarget`s, one inside another, to
who takes what. Two fingers and a mouse carry the cards, a cut or a copy waits for a paste beside them, and cards and
targets come, go and change what they take. After each step it compares the starts, drops and ends that were told, what
each target shows and where the feedbacks are. A new way to end a drag is a `Step` of the model.

`crates/flui-widgets/tests/reorder_model.rs` holds a `ReorderableList` down, along and from right to left, and a
`ReorderableGrid`, to one rule: the gap opens at the place where its middle is nearest the finger, whatever the drag passed
before. Three pointers drag while the rows are still on their way, and commands and the application move
rows too. At rest the rows stand in the model's order, and at every step the application was asked for the model's
moves and no row's state was made twice.

`crates/flui-widgets/tests/selection_model.rs` holds the selection of a `SelectionArea` to two ends, each a text and a
byte. A mouse, the keys of Linux and macOS and a controller move them over texts of both directions, while the
application rewords the texts, moves them, puts them in and takes them out. After each step the ends, the copy and what the
listener was told are the model's, and at rest each text highlights its part of the copy.

`crates/flui-widgets/tests/pages_model.rs` holds a `PageView` to one page. Turns, jumps, keys, drags and flings of its
controller and its user follow one another before the last is over, while the application gives it another length, none at
all, another controller and, while it has room, another number of pages. At rest the frame shows the model's page at its place, and the
controller, the label and the listener name it.

`crates/flui-material/tests/tabs_model.rs` holds a `TabBar`, its `TabBarView` and their controller to one selected tab.
Taps, the controller, keys, drags, flings and a finger that catches the pages follow one another before the pages rest,
while the tabs change in number and the pages leave, come back or lose their room. At rest the controller, the position, the
indicator, the page in sight and the listener name the model's tab.

### A deep run of the models

A pull request draws a model's usual cases: 256 for the gestures, the drags, the reorderable list, the pager and the tabs of Material, 512 for the lazy list, the field and the selection, 1 024 for the Router and the tabs, 4 096 for the text
controller and the focus tree, 3 000 for the composition ledger (`crates/flui-interaction/tests/composition_ledger.rs`). The
`models` job of `fuzz.yml` draws 64 times as many every night against main, and a red run keeps the "Fuzzing
failed on main" issue open. `FLUI_CASES_TIMES` is that factor, read by
`flui_foundation::testing::goals::cases`, which wraps the usual count in the property's configuration:

```bash
FLUI_CASES_TIMES=64 cargo test --locked -p flui-widgets --test widgets_it -- --exact \
  router_model::a_router_does_what_the_model_of_its_stack_says
```

A model of a mounted tree is not a target of [Fuzzing](#fuzzing): under coverage counters and the sanitizer
the Router's ran 1 to 2 cases a second (measured 2026-12-30), against some 180 as a plain property. A new
model of a widget wraps its count in `cases` and joins the job's list, and the count of models beside it. The raster
executor's model keeps its count: its cases start threads, and `raster_schedules.rs` explores their orders.

### Where random cases have to get

A property holds of every case that never gets near the state in question, so a test over random or
explored cases can pass and check nothing. `flui_foundation::testing::goals::Goals` holds the states
the cases have to come to, and fails the test at its end for each one they missed:

```text
the cases of the test at crates/flui-view/tests/persist.rs:545:17 passed without what they are for:
- a document loaded: 0 of 1
- the codec panicked: 0 of 1
```

- Give a goal to each outcome the assertions tell apart: each arm of a `match` on a result, each side
  of an "accepted or refused", each order of two threads the scenario is about.
- Mark it by what the case shows (a status, a value returned), not by what the generator drew.
- `proptest!` draws other cases in each run, so a goal met by one case in a hundred fails a run now
  and then. Ask for `u64::MAX` times once to read the counts, and steer the generator until each goal
  is met some twenty times in the default run.
- The `Goals` outlives the cases, so the test is a function of its own with the closure form
  `proptest!(|(case in cases())| { … })` inside. One order under `Schedules::only` may miss goals the
  whole sample meets; its own failure is reported first.
- A missed goal is a generator to steer, or a state that cannot be: then the goal goes, and the
  assertion that waited for it too.

### Random widget trees

`crates/flui-widgets/tests/random_trees.rs` edits a random tree of nineteen kinds of widgets for ten
frames and mounts the same tree afresh beside it after each. The two windows must be the same at
every seam of a frame, from the views built to the commands drawn, and an item keeps its state while
it stands at its place or goes elsewhere by a `GlobalKey`. A failure prints the seed, the edits and the
tree, and is run again by its seed:

```bash
FLUI_RANDOM_TREES=260..261 cargo nextest run -p flui-widgets --all-features -E 'test(a_tree_under_edits)'
```

A pull request runs sixty trees, in about two seconds; `weekly.yml` runs 20,000 that no run has seen. What
one of them finds is kept as a test of the crate that owns the line, without widgets where it can be, and
not as a seed: the model grows, and the seed becomes another tree. A new widget, or a new way a widget
builds its children, is a `Kind` of the model.

### Random scenes

`crates/flui-engine/src/tests/random_scenes.rs` edits a random page of shapes, clips, maps, filters and
repaint boundaries, one edit a frame. A window that kept every frame before, with its retained image,
its recordings and its atlases, must show the pixels of a window that never saw the page until then. A
failure is cut down before it is printed: to the frames that matter, and in them to the items that do. A
case is run again by its seed:

```bash
FLUI_RANDOM_SCENES=371..372 cargo nextest run -p flui-engine --features testing,vulkan --lib -E 'test(a_page_under_edits)'
```

A pull request runs forty pages, in about six seconds; `weekly.yml` runs 20,000 that no run has seen. A
channel may be four levels apart, and two pixels further, where an edge goes right through the point a
pixel is told by. A new draw or effect layer is a `Shape` or an `Under` of the model.

### Accessibility

`t.platform().accessibility_tree()` (`HeadlessHost::enable_semantics` then `published_a11y_tree` on a
bare host) gives an `A11yTree` of AccessKit nodes, as the window handed it to the platform's adapter,
so a test and a screen reader cannot disagree. Query by role or label rather than by node index.
`t.platform().accessibility_action(request)` asks one of its nodes for an action, a custom one
included, and answers what came of it; `resolve_accessibility_action` and `run_accessibility_action`
put time between the two. `move_assistive_focus` moves the reader's cursor. A test of what a user
does finds its element with `Tester::read` and acts with `Tester::semantics_action`: the tree is for
what a `Node` has no word for (a live region, a placeholder, an invalid state, a custom action).

Real screen readers read an app in `crates/flui-driver/tests/`: the scenario app's form is filled
in by ear (`spoken::fill_in_the_form`), the same steps with Orca and with NVDA. Nobody listens:
each reader runs without a voice and writes what it says to its log, where `Ear::hears` waits for
the words of a step. A step names the application's own words and the few every reader shares
("blank", "selected"), not a role's name, which changes between versions; what a reader has a word
of its own for is in its `Words`.

- `orca::a_form_is_filled_in_by_ear` runs on an Xvfb, a session bus and an AT-SPI bus of its own,
  with keys through XTEST. It needs the `orca` package (the capability `orca`), and starts no second
  Orca beside one the user already runs. The full lane's `test` job runs it.
- `nvda::a_form_is_filled_in_by_ear` runs on the desktop that takes the user's input
  (`FLUI_TEST_VISIBLE_DESKTOP=1`), with NVDA started from the portable copy whose `nvda.exe`
  `FLUI_NVDA` names, on settings of the test's own; without it the machine lacks `nvda`. A second
  NVDA ends the first, so the test fails where the user already runs one. The nightly `nvda` job
  makes the copy from the release it names and runs the test five times over. From the second run on,
  the window opens behind the runner's console, since Windows lets no program take the front for a
  while after input; the test brings it forward with a press on its title, as a person would.
- `cli_live_talkback::the_counter_is_used_by_ear_through_talkback`, in `crates/flui-cli/tests/`,
  uses the counter `flui create` makes on an Android emulator: TalkBack is found to say the count
  and the button, presses it, and says the new count. The keys come from a keyboard the test plugs
  in through `uinput`, since TalkBack never sees one that `adb shell input` sends, and what is said
  is read from TalkBack's own log. It allows TalkBack to send notifications, which a first start
  otherwise asks for over the app, and brings the app back in front before each key. It writes
  TalkBack's settings as root, so
  `FLUI_CLI_TALKBACK_EMULATOR` names an emulator nobody uses, of an image with TalkBack
  (`google_apis`). The nightly `android` job runs it.

### Text fields and IME

`flui_testing::text_store_kit` is the conformance kit for any widget that
implements `flui_platform::text::store::TextStore` (ADR-0090): write a
`TextStoreFixture` for it and call `text_store_kit::assert_conforms(&mut fixture,
KIT_VERSION)`. The kit holds frame transactions itself, through the
`CommitGate` it installs with `TextStore::set_commit_gate`; the fixture only
supplies the commit anchor (`pump`). `InMemoryFixture` is the worked example, and
`crates/flui-widgets/tests/text_store_kit.rs` runs the built-in `EditableText`
through it.

The real IBus and Fcitx5 write Chinese into the scenario app in
`crates/flui-driver/tests/input_methods.rs` (`input_methods::chinese_is_written_through_ibus`,
`input_methods::chinese_is_written_through_fcitx5`): each with its Pinyin engine and a home of its
own, on an Xvfb and a session bus of the test's own, typed by keys through XTEST as fast as they
go. A row names the field's value after its keys, and types "nihao" where the engine has to
choose, since both offer 你好 first. The cases need `ibus` with `ibus-libpinyin`, and `fcitx5` with
`fcitx5-pinyin`, the capabilities `ibus-daemon` and `fcitx5`. The full
lane's `test` job runs them. The stand-in IBus of `text::linux::x11::bus_tests` holds the rest: what a
daemon does late, twice, too much of or not at all.

On Windows, `microsoft_ime::japanese_is_written_through_microsoft_ime` does the same through
Microsoft IME, with 東京 as the word whose first candidate is known. It runs on the desktop that
takes the user's input (`FLUI_TEST_VISIBLE_DESKTOP=1`), and only where `FLUI_MICROSOFT_IME` says
that Japanese is the user's first language, since it changes no setting of the person's; the
nightly `nvda` job makes it so on its runner.

What each input method did to the fields comes back in the run's trace, as the app's native
journal, and is replayed at the end of the case (`input_method_recording`): every lock of every
field's store answers as it did in the app. `FLUI_NATIVE_RECORDING_BLESS` writes that journal to
`x11_ibus_pinyin.jsonl` and `x11_fcitx5_pinyin.jsonl` of
[the native recordings](#native-recording-goldens), which `flui-native`'s suite replays on the
headless host of any system, or to `win32_microsoft_ime_japanese.jsonl`, which the nightly `nvda`
job prints.

### Asserting on what was logged

Some contracts are only observable as a diagnostic — a misconfiguration
reported once rather than every frame, the text of a caught panic that
`RenderError` does not carry. Capture those with
`flui_log::testing::capture`:

```rust,ignore
let (laid, log) = capture(|| harness::pump_widget(root, harness::screen()));
assert!(!log.is_empty(), "vacuous-pass guard: the frame must have logged something");
assert_eq!(log.count_containing("unbounded main axis declares"), 1, "{log}");
```

**Do not hand-roll this with `tracing::subscriber::with_default`.** `tracing`
computes a callsite's interest once, on whichever thread reaches it first, and
caches it process-globally, so a thread-local subscriber silently loses every
event from a callsite another test reached first. This suite carried two
hand-rolled copies of that technique, both documenting the caveat and neither
able to fix it: one failed 4 times in 25 runs of the `parity` binary while
passing 60/60 in isolation, and the other serialised its tests behind a mutex
that could not help, because the poisoner is every other test in the binary,
not the one it was serialised against.

`capture` fixes it at the cause, one level below the subscriber: it registers
two permissive sentinel dispatchers — never anyone's default, so they receive no
events — which makes `tracing`'s interest cache unable to resolve any callsite
to `never`, whichever thread reaches it first. With the cache disarmed it can
then install its own subscriber the ordinary composable way, thread-locally for
one closure. So it never takes the process-global default slot: a binary keeps
its own logging subscriber, events outside a capture still reach it, and
concurrent captures on different threads neither block nor see each other.
A crate whose capture helper is too specialised to replace keeps it, and calls
`flui_log::testing::disarm_interest_cache` first — that is public for exactly this.
`flui-view`, `flui-interaction` and `flui-app` do, through a
**dev-dependency cycle**: `flui-testing` depends on them normally, and cargo
permits the reverse edge for dev-dependencies precisely so a lower crate can
use the test support built on it. `flui-devtools` does too, through a plain
dev-dependency, since it sits above `flui-testing`.

Two crates deliberately do not, because they have nothing to poison — their
capture tests share no callsite with anything else in their binary, each
emitting at its own source line inside its own helper. `flui-log` depends on
nothing in the workspace but `flui-foundation`, which is emission-only and may not construct a subscriber,
which is why the capture primitive's home is the subscriber's crate:
`flui_log::testing` builds a capture subscriber, so it lives in the crate
whose composition decision a subscriber is, not at the DAG's bottom.

## Finding the layer of a failure

A test fails at one layer and the defect may sit in another. ADR-0406 gives each case its
instrument, and the order below reads them from the cheapest run to the dearest.

**A scenario that fails headless.** `flui test` names a capture root for the commit it runs:
`<target>/flui-captures/<revision>`, where the revision is the commit's abbreviated hash, with
`-dirty` when tracked files differ from it, or `worktree` outside a git work tree. A root the caller
set in `FLUI_TEST_CAPTURE` is kept. A step that raises writes the capture of its frame under the
root, and its diagnosis names the directory (`StepCapture`).

1. Where the test calls `Tester::recompute`, a retained result that a reassemble computes
   differently fails there, named by its seam and node (`TestError::Stale`), with both captures
   written. No second run is needed.
   With `FLUI_TEST_RECOMPUTE=1` the end of every headless test does it, and fails its `recompute` check.
   `weekly.yml` runs the three widget suites that way. A test whose tree parts from its recomputation by what
   the test does on purpose (a build that panics once, a focus node made at each build) says so with
   `common::is_not_for_recomputation`.
2. Otherwise run the test again on a commit where it passes, with every step captured, and compare
   the two roots:

   ```sh
   flui test --capture my_failing_test      # on the passing commit
   flui test my_failing_test                # on the failing commit
   diff -r target/flui-captures/<passing> target/flui-captures/<failing>
   ```

   `--capture` needs a filter: a capture of a tree of 5 000 render objects takes 65–80 ms, so a
   whole suite is not captured step by step. The first seam that differs while every seam it
   reads is equal is the layer (`FrameCapture::divergence` reads the same rule from two
   directories through `FrameCapture::try_read`).
3. A value that was never right has no passing commit. Its capture is read against the test's
   expectation, from `Build` down.

**An app that runs and looks wrong.** `flui inspect` beside `flui run --agent` shows which widget
drew a place, which render object laid it out, the layer it is painted in and what each says about
itself. Under them it shows the last frames as bars, those that took longer than the display shows a
frame marked. A click on one, or the arrow keys, tells what its build, layout and paint took and what
led to it: the input, what came of the gestures, and the app's code that ran, by file and line. The
bars stand still under the pointer and while `Live` is off.

**A session that failed, here or in CI.** `flui inspect --trace DIR` opens the trace it left at the step
that failed: the window before the step and after it, what the step changed, and all the steps before it
to go back through. It needs neither the app nor the machine it ran on. `flui drive trace show DIR` prints
the same.

The inspector is drawn by FLUI, so a defect of FLUI can break it as well. These read the same with
none of FLUI's drawing:

| In the inspector | Without it |
|------------------|------------|
| The semantics tree | `flui drive window snapshot` |
| The widget, render and layer trees, and the properties of a node | `flui drive inspect widget-tree`, `render-tree`, `layer-tree`, with `--json` for the properties |
| Where an element stands: how far its content is off the centre, the gaps to its neighbours, and which padding, alignment or spacing did it | `flui drive layout explain`, `Tester::explain` and `Tester::explain_against` in a test; `Tester::expect_centred` and `Tester::expect_even_gaps` fail with it |
| What moved on a screen since a file was written, equal changes as one line | `t.settle().expect_layout("tests/layouts/name.jsonl")`; `flui test --review` or `FLUI_BLESS=1` writes the file |
| The picture | `flui drive window screenshot -o shot.png` |
| The code that led to a frame | `flui drive app trail` after the act, or an act's own answer, which holds it |
| A click on the picture | `shown` of the render tree's nodes: of those whose `visible` holds the point, with nothing below them in the tree whose `visible` does, the one of the greatest `order` |

**A frame whose scene is right and whose pixels are not.** The engine computes a frame in two
steps around the Command IR, and keeps recordings and an image between frames (ADR-0406 §5):

| What is seen | Where the defect is |
|--------------|---------------------|
| `recompute` parts at `Pixels` alone | what the engine kept: a recording replayed after its content changed, or damage that left a changed pixel |
| Two captures: `Scene` equal, `Raster` different | the recording: a layer's or a command's dispatch, batching, the lowering of a clip or an effect |
| Two captures: `Raster` equal, `Pixels` different, and `recompute` holds in both | the replay or a shader; across two adapters, the adapter. The full lane runs the readbacks on GL as well as Vulkan |
| A frame's raster counts (`FrameReport::raster`) moved and its other counts did not | the engine's work for a frame; its pipelines built and recordings evicted are the context's work since the previous report |

A capture holds `Pixels` at a window mounted with a renderer (`TestWindow::drawn_by`), a line a row
of device pixels, so two images part at the topmost row that differs. Beside it stands `Raster`, what a
renderer opened for the capture recorded to draw the scene whole: a line a draw with its place, colour
and clip, so a wrong clip or colour is read there before it is looked for in a shader. The engine draws the window
with `flui::testing::golden::window_renderer` (the facade's `golden` feature), on the machine's
software adapter where it has one:

```rust,ignore
let window = TestWindow::new(spec).drawn_by(golden::window_renderer()?);
let mut t = Tester::mount_in(view, window);
t.recompute(); // the image kept against the scene drawn whole
```

Three things differ from an application's window. Every fill the tiles take is drawn by them,
where a window otherwise keeps the route its last whole frame chose (ADR-0515), so the edges of its
fills would depend on its history; a path drawn from triangles all the same (`Paint::shares_edges`)
keeps the mesh of its first scale over a sixteenth of an octave, so `recompute` may part at its
edges while it is scaled. A frame the engine drew around a panic is refused. Motion tracks are drawn
at rest. Not covered: what only a surface has (acquiring, the copy, the present), the stripes of
text on a display with subpixels, headroom, and the colour an opaque surface puts under a
transparent scene.

A crate below the facade opens the renderers with `flui_engine::testing::WindowRenderers`.

**A failure on a device that the headless host does not show.** The device's input recording
(ADR-0215) is replayed on the headless host, and the device's outline is the one its agent answers
once the window has settled after the recording's last row:

| The replay | Where the defect is |
|------------|---------------------|
| is refused (`RecordingError::NonReplayable`: the recording redacted the text it would type) | not found yet: record the session again with `Privacy::KeepText` |
| fails the same way | above the host, and the steps above name it; or in the rows, where the native recording of the same session shows a row its platform events do not warrant: the backend's translation |
| passes, and the device's outline differs from the replay's | host state the recording's header does not restore |
| passes, and the outline is the replay's | below the scene on that device: its surface, its adapter or the engine's backend there |

A translation defect is pinned in `flui-native` as a native recording golden or a row of
`run_backend_conformance`. Any other defect is pinned by a test of the crate that owns the fixed
line, with no layer above it mounted, from the records of the seams that layer reads (ADR-0406 §6).

## Agent workflow

`tests/agent_workflow.rs` (a module of the facade's `facade_it` binary) is the acceptance test for the agent workflow: evidence that an agent
(or a human, working the same way) can discover the public API, build a UI, inspect it two ways,
drive an interaction through it, and assert the result, using only `flui::…`, the surface a
consumer of the published crate has. It is `flui`'s own `tests/`, not `flui-testing`'s, for that
reason. Every step runs on `flui::testing::scenario::Tester`; the render-tree reads of steps 2
and 5, in its `render_tree` module, are `Tester::frame`'s typed reads, which exist in process
only; over a connection the agent's `inspect.render_tree` lists the same tree.

The tree is a Material counter (`Center` → `Column` → prompt `Text` / count `Text` /
`ElevatedButton`, a `Signal` created in `create_state`), the CLI `counter` template's shape with
Material in place of its `RawButton`.

| Step | What it does | API |
|------|--------------|-----|
| 1. Mount | Mount the tree as `run_app` does | `scenario::Tester::mount` |
| 2. Inspect structure | Read the render tree, check a known node is there | `Tester::frame` and `Frame::render_all::<Mounted<RenderPhysicalModel>>`, the agent's `inspect.render_tree` |
| 3. Inspect semantics | Find the button by role and label | `Tester::read(&find::button("Increment"))` |
| 4. Drive | Tap it through the window's input path, after the actionability checks | `Tester::tap` |
| 5. Assert | The shown count advanced | `Tester::expect(&find::text("1"), exists())`, and the text each `RenderParagraph` lays out through `Frame::read` |

Steps 1, 3 and 4 are the driver's own path: `Tester` asks the window's development agent
(`element.locate`, `element.actionability`, `input.inject` through the driver lease), so a
scenario written against it runs unchanged where the driver supplies the target. The tree carries
no explicit `Semantics` node: `RenderParagraph` publishes its text as a label, and every button
`ButtonStyleButtonCore` composes is one container node of the button role, enabled when it has
`on_pressed`, which its `InkWell`'s interactive node carries (ADR-0322 §1;
`crates/flui-objects/ARCHITECTURE.md`, "Semantics mapping").

## Determinism

Text is measured and painted on the UI runtime's `FontCollection`. A test bootstrap
builds it with `FontCollection::new()`, which holds only the bundled faces and
those registered on it, so measured geometry and painted glyphs do not depend
on the host; carets and selection read the same layout. Only the app's
collection is fed from the host's fonts (`HostFonts::scan`), on a thread of its
own. A run of `flui_app::testing::HeadlessRun` builds that one and leaves the
feed out. Runs on one thread share it, so a face one run registers is there for
the next: a test whose text depends on a face being absent runs on a thread of
its own. A test that wants a host's faces builds its own collection with
`FontCollection::with_host_fonts(&HostFonts::scan())` and accepts that its
geometry depends on the machine.

## Native recording goldens

Each injected native session runs in its own process as a child row of `flui-native`'s
native window contract, built with `native-capture` (a debug build), and its
registry journal must replay through the shared decoder to exactly what the
window delivered (ADR-0215 §4 and §8). Each run is held against its golden in
`crates/flui-native/tests/native_recording/` by shape: the replayed events
with times left out and positions in device pixels, since the OS stamps every
run anew. `FLUI_NATIVE_RECORDING_DIR` also writes the fresh recordings to a
directory to diff the rows themselves; `FLUI_NATIVE_RECORDING_BLESS` writes them
over the goldens instead. One session by hand:

```bash
FLUI_NATIVE_WINDOW_CONTRACT_CHILD=a_captured_native_mouse_session_replays_to_what_it_delivered \
  cargo test -p flui-native --test platform_it --features native-capture -- --exact contract::test_window_lifecycle_contract --nocapture
```

`native_recording_contracts` replays every golden through the shared decoders
on every host, so Linux CI checks the Win32 translation without Windows. A
session whose window loses the foreground, or whose cursor another input
moves, prints `CANNOT_VERIFY` and records nothing. A precision touchpad has no
injector: its DirectManipulation viewport calls are journaled, but the golden
that certifies them has to come from a `native-capture` run on that hardware,
and keyboard and OLE drag-and-drop input have no native recording rows yet.
On an Android device, the case
`pulled_device_recordings_replay_to_what_they_delivered` of `native_recording::native_recording_contracts`
requires each recording pulled into `FLUI_DEVICE_RECORDING_DIR` to replay to
the delivered events exactly and holds it against its golden by event grammar,
since the device resamples moves by its frame timing.

## Engine goldens

`flui-engine`'s `golden` target draws one frame per render domain through the public API
(`Canvas`, `SceneBuilder`, `HeadlessRenderer`) and holds it exactly against its reference in
`crates/flui-engine/tests/goldens/` (ADR-0400 §6): SDF cards with four independent elliptical
corners and a rotated card under non-uniform scale (`sdf_cards`), every blend mode in one grid
(`blend_modes`), a backdrop blur under a rounded clip (`backdrop_blur`),
distance-field text under a rotation beside atlas text (`text_msdf`), a `COLRv1` gradient glyph
from `flui_painting::testing::colrv1_gradient_font` (`text_colrv1`), and a lit PBR scene with
shadows and a translucent cube composited by weighted blended order-independent transparency
at 4x MSAA (`scene3d_pbr_wboit`). A paint claim is an assertion over the draw list or a
readback oracle first; a golden catches a change of any pixel those leave unread.

The same target holds a sheet for each primitive (`tests/golden/matrix.rs`, `matrix_<primitive>`):
rectangles of three corner kinds, circles, ovals, arcs, rings, paths, lines with points, meshes,
images, text and shadows. A row of a sheet is one attribute of the paint. Its sixteen cells are
the four clips (none, a rectangle, a rounded one, a path) under the four transforms (moved by
parts of a pixel, stretched, turned, sheared), as Flutter's `CanvasCompareTester` crosses them,
and each cell has to hold something drawn. A sheet that moves names the primitive whose draw
changed. A new attribute of `Paint` or a new kind of draw is a row or a sheet there.

An application's test holds a frame the same way. `Tester::settle` or `Tester::freeze_at` gives
a `Settled`, and `Settled::golden(&goldens, name)` draws that frame's layer tree with the same
`HeadlessRenderer`, at the window's size in device pixels and at the instant the frame is held at, and holds it against
`tests/goldens/<name>.png` of the crate under test. `flui::testing::golden::goldens!()` (the
facade's `golden` feature) opens that directory with the engine's renderer, or with none on a
host without a usable GPU. The kit cannot name the engine, so the renderer reaches it through
`flui_layer::testing::Rasterize`, which `flui-engine`'s `testing` feature implements; a crate
below the facade passes its dev-dependency's `HeadlessRenderer` to `Goldens::new`.
`Settled::screenshot` draws the same frame for a page or a document and compares nothing, with
the renderer `Goldens::renderer` gives. A golden's name and the held frame are checked before the
renderer, so a host without a GPU refuses what one with a GPU refuses, and a failure is the
step's `TestError::Golden` with its capture, as every verb of the tester raises. The
facade's own cases are its `golden` target (`tests/golden.rs`, `a_held_frame_holds_its_golden`).

The same target holds the look of the Material and the Cupertino catalog (`tests/material_sheets.rs`,
`tests/cupertino_sheets.rs`, held by `tests/sheet.rs`): a sheet for each family of controls, in the light
and the dark theme, with a hovered, a focused, a disabled and a failed form beside the plain ones. A
change of a default moves its sheet, and a new component joins the sheet of its family.
`FLUI_SHEETS=<dir>` writes every sheet there on any adapter, to look at.

An author runs them by `flui test` and sets no variable:

```sh
flui test --bless     # takes the pictures and layouts that are missing or differ, and prints them
flui test             # verifies them; on a machine without the named adapter it says which it did not verify
flui test --review    # shows each one the last runs found to differ, and takes or refuses it alone
flui test --goldens   # as `flui test`, and an unverified picture fails the run: CI
```

The first bless writes `tests/goldens/goldens.toml` with the adapter it drew on. It takes one that
draws in software where the machine has one (lavapipe on Linux, WARP on Windows), because its
frames do not depend on a graphics card, and a later run picks the adapter the record names among
those the machine has. `flui test` fixes lavapipe's thread count and vector width, which are part
of its name. The summary comes from the file `FLUI_GOLDENS_LOG` names, a line per held frame or layout.

The screens of `examples/showcase` are goldens of its `showcase_it` suite (feature `golden`), so a
change that moves one blesses its picture in the same pull request. `FLUI_SHOWCASE_SHOTS=<dir>`
writes each screen there on any adapter, to look at a change before the golden is taken. The
README shows `examples/showcase/hero.webp`, a film of the hero in use, and the hero's golden to a
reader who asks for less motion. No check compares the film, so the same change shoots it again:

```sh
mkdir -p target/film && FLUI_SHOWCASE_FILM=$PWD/target/film cargo test -p flui-showcase --features golden --test showcase_it --locked -- film
ffmpeg -y -framerate 30 -i target/film/%04d.png -c:v libwebp_anim -q:v 92 -compression_level 5 -loop 0 examples/showcase/hero.webp
```

`goldens.toml` names the canonical adapter: lavapipe's adapter name (its LLVM version and
vector width), its driver info (the Mesa and LLVM versions), the backend and the rasteriser
thread count, with the per-channel tolerance measured for it. The store and the metric are
`flui_painting::pixels` (`GoldenStore`, `compare_rgba8`, feature `pixels`), and `GoldenRun`
reads the run's variables below for every holder. A frame drawn on any other adapter is by default
`CannotVerify`: the test skips and prints why, and fails when `FLUI_REQUIRE_GOLDENS` is set.

A `goldens.toml` with a `[likeness]` table, as the engine's is, holds such a frame too, to look alike
([ADR-0598](adr/ADR-0598-a-golden-drawn-on-another-adapter-is-held-to-look-alike-by-two-measures-an-edge-does-not-move.md)).
`beyond` is the most a channel may lie outside the range the other image has in that pixel and the eight
around it, and `drift` the most a channel may differ on average over any square of sixteen pixels. A few pixels of
an edge that fall to its other side move neither by much; a lost line moves the first, and a shift, a
fade or an edge that lost its smoothness the second. So a card's own defect fails the test on the machine that has the card,
and the nightly run holds the engine's goldens on Metal and Direct3D 12. Such a frame still verifies
nothing: under `FLUI_REQUIRE_GOLDENS` it is `CannotVerify` as before, and it is never blessed.

```sh
LP_NUM_THREADS=1 LP_NATIVE_VECTOR_WIDTH=256 WGPU_BACKEND=vulkan FLUI_REQUIRE_GOLDENS=1 cargo nextest run -p flui-engine --features testing --test golden --locked --no-fail-fast --test-threads 1   # verify, as the test job's "Goldens on lavapipe" step does
LP_NUM_THREADS=1 LP_NATIVE_VECTOR_WIDTH=256 WGPU_BACKEND=vulkan FLUI_BLESS=1 cargo nextest run -p flui-engine --features testing --test golden --locked --no-fail-fast --test-threads 1   # rewrite the references that changed, on the named adapter only
LP_NUM_THREADS=1 LP_NATIVE_VECTOR_WIDTH=256 WGPU_BACKEND=vulkan FLUI_REQUIRE_GOLDENS=1 cargo nextest run -p flui --features golden,material,cupertino --test golden --locked --no-fail-fast --test-threads 1   # the facade's, in the same step
LP_NUM_THREADS=1 LP_NATIVE_VECTOR_WIDTH=256 WGPU_BACKEND=vulkan FLUI_REQUIRE_GOLDENS=1 cargo nextest run -p flui-showcase --features golden --test showcase_it --locked --no-fail-fast --test-threads 1   # the README's pictures, in the same step
```

A frame that differs writes `<name>.actual.png`, `<name>.expected.png` and `<name>.diff.png`
(differing pixels magenta over the reference's dimmed luma) into `FLUI_READBACK_DUMP_DIR`, or
`target/tmp/goldens` when it is unset. A frame that cannot be verified writes its actual and
prints the `[adapter]` lines of the adapter it ran on. The `test` job's `workspace-1` part runs
`GOLDENS_WIDE` on pull requests and all three golden targets (`GOLDENS`) in the full lane with
`FLUI_REQUIRE_GOLDENS`, and uploads the directory in the
`readback-frames-workspace-1` artifact when a step fails; CI never sets `FLUI_BLESS`. A bless
writes a reference only for a test that reached its hold, and leaves a reference equal to the
frame byte for byte untouched.

A Linux machine without that rasteriser takes the references itself in a root of the CI image's
release: `debootstrap` Ubuntu 26.04 with its updates, `mesa-vulkan-drivers` in it at the version
`driver_info` names, then the built target run through `chroot` with the variables above and the crate's
`tests/goldens` at the path the build knew. An existing golden that passes there under
`FLUI_REQUIRE_GOLDENS` says that the adapter is the named one.

A rendering change that moves a golden blesses it in the same pull request, and the body says
which image moved and why. When the CI image moves the rasteriser, every pull request fails as
`CannotVerify` on `GOLDENS_WIDE` until one pull request that changes nothing else runs the full
lane on its branch (`gh workflow run CI --ref <branch>`), replaces `[adapter]` in every
`goldens.toml` (the engine's, the facade's and the showcase's name one adapter) with the
lines the failed run printed and takes the artifact's `<name>.actual.png` candidates as the
references, renamed `<name>.png`.

### What differs waits for a review

A hold that differs leaves the bytes a bless would write, with what it was held to and the numbers, in the store
`target/flui-pending` ([ADR-0610](adr/ADR-0610-what-a-test-run-would-change-waits-in-one-store-and-is-taken-as-it-was-seen.md)).
`flui test` ends with `2 changes wait: flui test --review`, and that command, which runs no test, asks of each:

- **accept** writes those bytes over the reference: what was shown, and not what another run would draw. The
  first golden of a crate is still taken by `flui test --bless`, which writes `goldens.toml`;
- **refuse** drops them, **skip** leaves them, **quit** leaves the rest;
- a change whose reference or `goldens.toml` is no longer as the test read it is not taken: run the test
  again. A test that passes again takes its change away by itself;
- two tests of one file that disagree are two changes, and taking one makes the other out of date.

Under `CI`, without a terminal, with `--non-interactive` or `--json`, the same is listed, nothing is taken, and
the command exits 1 while something waits. A run drops no change because it did not come to its test: the review
says who holds each and how old it is, and one whose test is gone is refused. A frame drawn off the named adapter leaves
nothing, as a bless takes nothing there.

`p` writes what waits as a page in the directory of the store and asks again; `flui test --review --page FILE` writes it to a file
first. It is one HTML file with the pictures before, after and marked, the lines of a layout and the numbers, that
runs no script and loads nothing. `flui drive references list`, `show`, `accept` and `refuse` are the same store for a
script, and `references_list` and `references_show` of `flui mcp --caps pixels` for a model, which takes a change only
under `--allow references`. Nothing is taken where `CI` is set, whichever of them asks.

A capture of a running application waits there as a golden does. `flui-driver`'s `Window::expect_baseline`, with the
feature `testing`, holds a stable capture to `<directory>/<name>/<source>-<backend>-<os>.png`: `flui test --bless`
writes the baselines that are missing or have other pixels, and without it one that differs, or is missing for this
source, backend and system, fails its test, writes nothing into the repository and waits for the review.

A golden that this machine cannot verify does not fail its test without `--goldens`, so the report says of which test
it is: `unverified` of `test.case`, and in the file of `--junit` the property `flui.unverified` of the test's case.

`cargo nextest run` and an editor leave their changes in the same store once the project names it in
`.cargo/config.toml`; without the variable nothing waits:

```toml
[env]
FLUI_PENDING_REFERENCES = { value = "<your target directory>/flui-pending", relative = true }
```

A test that makes a difference on purpose, by `try_golden` or `try_expect_layout`, leaves it to be taken as
any other does, and the review names the test. Give such a hold a reference in a temporary directory: what is
outside the workspace, or in cargo's directory, is counted and not shown, and once its directory is gone it goes
a day after it was left.


## CI Expectations

CI runs the same local gates plus repository-wide source checks. Every job is
gated on the fast `checks` job and aggregates into the single required `ci`
check; all cargo commands run `--locked`; actions are SHA-pinned and the
workflow files themselves are linted:

```bash
cargo fmt --all --check                                       # checks job, each step running even after one fails:
typos                                                         # spelling
RUST_LOG=warn taplo fmt --check                               # TOML formatting
                                                              # lychee over the markdown, offline: the job's command line
                                                              # the shell steps: changelog fragments, the MSRV equals the toolchain, every tests/*.rs of an `autotests = false` crate compiles, no two ADRs share a number
actionlint                                                    # workflow semantics
zizmor .                                                      # workflow security audit
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo hack clippy -p <crate> --locked --each-feature --keep-going -- -D warnings                  # feature-matrix job's per-feature pass (CI: --workspace --partition k/14), then again with --tests --benches --examples
cargo clippy -p flui --locked --all-targets --no-default-features --features material -- -D warnings  # same job: one facade combination; ci.yml lists them all
cargo check --workspace --locked --target wasm32-unknown-unknown --exclude <each wasm = false package>   # wasm-check job; the job reads the excludes from cargo metadata
cargo clippy --workspace --lib --bins --locked --target wasm32-unknown-unknown --exclude ... -- -D warnings  # same job: the only lint pass over the wasm32-only web backend
cargo clippy -p flui-native --all-targets --locked --target wasm32-unknown-unknown -- -D warnings  # same job: flui-native's wasm32-only test targets
cargo check -p flui-hot-reload --locked --target wasm32-unknown-unknown --all-features             # same job
cargo clippy -p flui --test wasm_consumer --locked --target wasm32-unknown-unknown -- -D warnings   # same job: an application on wasm32 (ADR-0086)
cargo build -p flui-web-demo -p flui-painting-demo --locked --target wasm32-unknown-unknown       # same job: links the demos; the job then runs wasm-bindgen over each and lists its import modules with node
cargo test -p flui-foundation --locked --target wasm32-unknown-unknown --lib --test wasm32         # same job: one crate's line of the step that EXECUTES wasm (each target on its own, flui-native's `web_browser` among them)
cargo clippy --workspace --all-targets --locked --target aarch64-linux-android -- -D warnings  # cross-typecheck job, for each shipped native triple (type-check only: no link, no tests)
cargo clippy --workspace --all-targets --all-features --locked --target aarch64-linux-android -- -D warnings  # same job: every feature; off Windows the Windows leg is `cargo xwin clippy`
cargo clippy --workspace --lib --bins --locked --target aarch64-linux-android -- -D warnings  # same job: what an application builds, default features; the `clippy` job runs it for Linux in the full lane
cargo deny --workspace --locked check bans licenses sources   # deps job: cargo-deny bans / licenses / sources
cargo deny --workspace --locked check advisories              # same job: RustSec advisories, blocking on main, reported on a pull request; advisories.yml runs it daily on main
cargo nextest run --workspace --exclude flui-native --locked --no-fail-fast --lib --bins --tests --features flui/material,flui/cupertino,flui/native,flui/serde,flui/golden -E 'not (group(nested-cargo) | group(trybuild) | binary(perf) | binary_id(flui-engine) | binary_id(flui-engine::painter_warm_path_allocation) | binary_id(flui-engine::golden) | binary_id(flui::golden) | (binary_id(flui-engine::engine_it) & test(/^thin_shape_coverage::/)))'   # test job: both `workspace-*` parts at once, which split its targets; ci.yml has its flui-native, Wayland, GPU and link steps
cargo nextest run -p flui -p flui-cli --locked --no-fail-fast --lib --bins --tests --features flui/material,flui/cupertino,flui/native,flui/serde -E 'group(nested-cargo)'   # test-nested: generated projects and facade consumers
cargo test --workspace --locked --doc --no-fail-fast --features flui/testing,flui/material,flui/cupertino
cargo kani -p flui-foundation                                 # weekly.yml: the proofs of the frame arena, two minutes; `cargo install --locked --version 0.69.0 kani-verifier && cargo kani setup` once
cargo +nightly miri test -p flui-foundation --lib             # miri job: every unit test of the
cargo +nightly miri test -p flui-log --lib                    # two base crates, and the render-node
cargo +nightly miri test -p flui-rendering --lib storage::    # arena; ci.yml's `miri` job lists the rest
cargo +nightly miri test -p flui-rendering --lib pipeline::owner  # miri job; NARROW — every
                                                              # unit test under that module, including PipelineCell
                                                              # checkout, an owner-local run_frame traversal, a
                                                              # reentrant-layout walk, and owner tests driving
                                                              # layout_dirty_root through the node entries of
                                                              # layout_subtree_borrowed_impl. Deeper sliver walks
                                                              # and intrinsics queries are not interpreted.
```

### CI jobs and their local commands

Each CI run takes one of four lanes. The `plan` job picks it with a shell step
(ADR-0376, ADR-0493), and every lane runs `checks`, `plan` and the `ci` job:

| Lane | When | Adds |
|---|---|---|
| `docs` | a pull request every changed file of which is documentation (a root `*.md` or licence text, `docs/` but `gaps.md`, `platform-parity.md` and `version-map.md`, `changelog.d/`, a crate's `ARCHITECTURE.md` or `docs/ARCHITECTURE.md`, `CHANGELOG.md` or licence text, the issue templates, `CODEOWNERS`; a licence text is `LICENSE`, `LICENSE-APACHE`, `LICENSE-MIT` or `NOTICE`; a rename counts both its paths; `book/` is code, since the facade's unit tests check its chapters) | nothing |
| `wide` | every other pull request, and a push to `main` | `deps`, `clippy`, `test` and `doc` over the whole workspace on Linux |
| `none` | a scheduled run over a commit a full lane has already passed over | nothing |
| `full` | `main` every four hours, the merge queue, a manual `workflow_dispatch` run | `wide` plus `feature-matrix`, `doc-test`, `test-nested`, `test-features`, `wasm-check`, `cross-typecheck`, `test-trybuild`, `size`, `miri` and `test-without-agent`; in `clippy` and `test` it also turns on the per-feature flui-native lint, the GPU readbacks on GL and the all-targets build |

- **Wide lane**: every pull request that is not documentation alone, and every merge into main, runs
  `deps`, `clippy`, `test` and `doc`, in parallel, over the whole workspace, and
  compiles for no other target (ADR-0375, ADR-0484). `clippy`, `test` and `doc` start once
  `plan` has picked the lane, beside `checks`. `deps`' advisories only report
  on a pull request and block on main, because a new RustSec entry can fail a
  commit that passed the day before (ADR-0376).

  Before a PR, check the crates you changed one command at a time
  (AGENTS.md, "Checking a change"), and their dependents' clippy when you
  changed a public API. CI runs the rest: the dependents' tests on the pull
  request, and the feature matrix, wasm32, cross-typecheck,
  doctests, trybuild, the sizes and miri in the full lane. On a pull request
  `flui-native`'s suite runs only on Linux and no other backend is compiled;
  the full lane type-checks the Windows, macOS, iOS and Android backends and the
  nightly platform runs reach them after the merge, so a change to one of
  them needs the `cross-typecheck` job's three `cargo clippy` lines for its
  triple by hand before it, or a run of the job on the branch
  (`gh workflow run CI --ref <branch>`), and a Windows or macOS backend change
  `cargo nextest run -p flui-native` on that host.
- **Full lane**: main every four hours, the merge queue and manual runs add the
  remaining Linux checks (ADR-0493). The scheduled run takes the lane `none` when the last full
  lane over main's commit passed; a red one is run again on the next schedule.
  Labels do not change the lane.

  A red run of a merge opens (or comments on) the "CI is red on main" issue, a
  red full lane over it "The full lane is red on main"; each links what was merged
  since the green one before it. The next green one closes it; a green full lane over
  main's head closes both, and a run that took `none` closes neither. The rule is fix
  forward within the hour, or revert.


**Only `full` checks these**, so a pull request can merge green and still
turn main red: the per-feature matrix (`feature-matrix`), miri and the
doctests (`doc-test`) — over 171 runs
of 2026-09-26..30 none of them failed where `clippy` and `test` passed, so
they run on the schedule and a break is fixed forward. The same holds for
the rest of the full lane (the table above; ADR-0370 and ADR-0375 have the
measurements): of those, `wasm-check` and `cross-typecheck` are the ones
that fail alone, so a change to the web or a native backend is the one to
check by hand before its pull request. Native application
Windows/macOS and GPU runtime checks are local commands; no labels enable
them in CI. `tools/test-desktop` and flui-system's Win32 providers are Windows-only, and their tests run in the Windows leg of
`nightly-platforms.yml`. Native cache-key,
host-lock and platform driver regressions are not covered per pull request, and this
does not replace application or device runtime validation.

The `ci` job is the one required check: it fails when a job it needs failed or
was cancelled, when a job the lane runs skipped, and when an event takes another lane than the
table's.

Locally, the pre-PR checks are the few commands in AGENTS.md's "Checking a change". No command
mirrors the whole of CI, and CI is the proof: a contributor runs the commands of the job they
need, which `.github/workflows/ci.yml` holds; the job that runs a check installs what it
needs. One row per job:

| CI job | Local command | Difference, or why CI-only |
|---|---|---|
| `checks` | `cargo fmt --all --check`, `typos`, `taplo fmt --check`, the lychee line, the steps "Changelog fragments", "The MSRV everywhere is the toolchain's", "Every tests/*.rs of an autotests = false crate compiles" and "No two ADRs share a number", `actionlint`, `tools/main-runs.test.sh`, `tools/pull-request-runs.test.sh`, `tools/nightly-tests.test.sh`, `tools/pull-request-runs.sh --check` (what a pull request starts against its closed list, [tooling](agents/tooling.md#before-the-change)), `zizmor .` | each step runs even when one before it failed; CI installs every tool, so none is skipped |
| `plan` | — | CI only: a shell step over the pull request's changed files decides the lane |
| `clippy` | `cargo clippy --workspace --all-targets --locked --features flui-engine/testing,flui-engine/tracy -- -D warnings`, then, in the full lane only, `cargo clippy --workspace --lib --bins --locked -- -D warnings` (what an application builds) and `cargo clippy -p flui-native --locked --no-default-features [--features x11\|wayland\|testing] [--all-targets] -- -D warnings` | the last lints flui-native with default features off, once each for none, `x11`, `wayland` and `testing`, with and without `--all-targets`; from a Windows or macOS checkout add `--target x86_64-unknown-linux-gnu` |
| `test` | the workspace nextest run above (the job is three parts: `workspace-2` runs the test targets of `UPPER_TESTS` with `--config .cargo/ci-tests.toml`, `workspace-1` the rest and then the GPU steps, and `native` runs flui-native; the wide lane leaves out the driver's `x11_desktop::`, `orca::` and `input_methods::` cases and runs `GPU_WIDE` and `GOLDENS_WIDE` in place of `GPU_SUITES \| GPU_VULKAN_ONLY` and `GOLDENS`); `WAYLAND_DISPLAY='' FLUI_HEADLESS=1 xvfb-run -a -s '-screen 0 1280x1024x24 -noreset' cargo nextest run -p flui-native --locked --all-features --no-fail-fast -E 'not (group(trybuild) \| test(/^wayland_window::/))'`; the same without `xvfb-run` and with `-E 'test(/^wayland_window::/)'` against a Weston (`FLUI_LACKS` naming what Weston lacks); `-E 'test(/^wayland_window::optional::/)'` with `--test-threads 1` under a headless sway (`FLUI_LACKS` naming what sway lacks); with `WGPU_BACKEND=vulkan` (`GPU_WIDE` in the wide lane, the full set in the full lane), then `gl` (full lane only), `cargo nextest run -p flui-engine --features testing --lib --test painter_warm_path_allocation --locked --no-fail-fast`, `cargo nextest run -p flui-engine --features testing --test engine_it -E 'test(/^window_present::/)' --locked --no-fail-fast`, the same with `-E 'test(/^thin_shape_coverage::/)'` (Vulkan only) and `cargo nextest run -p flui --no-default-features --run-ignored all --test facade_it -E 'test(/^(composited_layer_update_readback::\|focus_ring_readback::\|image_paint_readback::\|sliver_clip_readback::sliver_clip_readbacks$)/)' --locked --no-fail-fast`; then the goldens with `LP_NUM_THREADS=1`, `LP_NATIVE_VECTOR_WIDTH=256`, `WGPU_BACKEND=vulkan` and `FLUI_REQUIRE_GOLDENS=1` on `workspace-1` (`GOLDENS_WIDE` in the wide lane, `GOLDENS` in the full lane), `cargo nextest run -p flui-engine --features testing --test golden --locked --no-fail-fast --test-threads 1` and `cargo nextest run -p flui --features golden --test golden --locked --no-fail-fast --test-threads 1` ([Engine goldens](#engine-goldens)); then `cargo build --workspace --exclude flui-native --all-targets --locked --features flui/material,flui/cupertino,flui/native,flui/serde,flui/golden` (full lane only) | the GPU steps render on Mesa's lavapipe and llvmpipe, which the job installs, and select their tests from the workspace run's packages and features, so they build nothing (a line of one package here resolves its dependencies with other features); the all-targets build uses the test scope's packages and features, so it links the examples and benches without rebuilding the rest (a target whose `required-features` it leaves off is compiled by `feature-matrix`, not linked) (the facade's default feature set is linted by `feature-matrix`, not built here); the flui-native legs need `xvfb-run`, Weston and sway (Linux) |
| `test-nested` | the nested-cargo nextest line above | generated projects and facade consumers, beside `test` and `test-trybuild`; full lane only |
| `test-trybuild` | `cargo nextest run --workspace --exclude flui-native --locked --no-fail-fast --features flui/material,flui/cupertino,flui/native -E 'group(trybuild)'`, then `cargo nextest run -p flui-native --test compiler_guards --locked --no-fail-fast` | compile-fail suites in three shards (`facade`, `core`, `view`) on three runners, because every trybuild project builds under Cargo's lock on `target/tests/trybuild` and suites on one runner wait for each other; a shard adds its `--test` list and its binaries' `binary_id` filter from the job's matrix, so it builds only its own test targets with the whole run's features; locally the command above runs every suite |
| `test-features` | the job's `cargo nextest run` lines | — |
| `doc` | `RUSTDOCFLAGS=-D warnings cargo doc --workspace --no-deps --locked --document-private-items --keep-going --features <every package's testing feature>` | the job reads the feature list from `cargo metadata`; its step shows how |
| `perf-counts` | `FLUI_PERF_BASELINE=check CARGO_PROFILE_DEV_OPT_LEVEL=0 cargo nextest run` over the `perf` binaries with the features of `BLESS_COMMAND` (the `test` job's without `flui/golden`), then a check that every baseline file got a record | `perf.yml`, over main every night and on request (`gh workflow run Perf --ref <branch>`, ADR-0572); no pull request or push to `main` runs it, and a miss over main is followed by `tools/perf-culprit.sh`, which names the commit; the engine's scenarios count the GPU work of a frame on lavapipe, which the job installs |
| `perf-gates` | the job's `cargo nextest run --release --test perf` under `FLUI_PERF_INSTRUCTIONS=callgrind`, over every `perf` target but the 3 000-card messages resize, which holds the `instructions` lines | `perf.yml`, over main every night and on request; needs valgrind (Linux); the other lines of the files are `perf-counts'` |
| `size` | the job's step: `flui create --local` once, two `cargo build --release` runs (Linux and wasm32) with the facade's release ceiling (the build `flui build --release` makes, less its rewrites of the build machine's source paths) and their binaries' bytes, and the counter's element code bytes from `nm` of the same build linked again unstripped, against `perf/size.toml` | full lane only, CI only: two cold release builds and one more fat-LTO link on Linux x86_64, the baseline's host |
| `deps` | `cargo deny --workspace --locked check bans licenses sources`, `cargo deny --workspace --locked check advisories`, then for each triple `cargo tree --locked --quiet --edges normal --prefix none --package flui --target <triple> \| awk 'NF >= 2 { print $1, $2 }' \| LC_ALL=C sort -u \| wc -l` against `perf/size.toml` | an unused or misplaced dependency is not this job's: cargo's `unused_dependencies` lint fails every build under `CARGO_BUILD_WARNINGS=deny`; every lane but `docs` runs it; the advisories step blocks on main and only reports on a pull request, because a new RustSec entry can fail a commit that passed the day before; `advisories.yml` runs the same step against main every day |
| `doc-test` | `cargo test --workspace --locked --doc --no-fail-fast --features flui/testing,flui/material,flui/cupertino` | none |
| `miri` | the `cargo +nightly miri test -p …` lines above | nightly + miri; ci.yml lists every one |
| `feature-matrix` | `cargo hack clippy --workspace --partition k/14 --locked --each-feature --keep-going -- -D warnings`, then with `--tests --benches --examples`; the `combinations` leg runs `cargo clippy -p flui --locked --all-targets <combination> -- -D warnings` for each combination ci.yml lists | locally, `-p <crate>` in place of `--workspace --partition k/14` lints the crates a change touched |
| `wasm-check` | the job's `cargo check` and `cargo clippy` lines for wasm32, its `cargo build` of the two web demos, `wasm-bindgen` over each and node's list of their import modules, then `cargo test --target wasm32-unknown-unknown` for each crate with a wasm32 `wasm-bindgen-test` dev-dependency | the tests need the `wasm-bindgen-cli` version `Cargo.lock` pins, and a crate whose tests are `run_in_browser` a ChromeDriver (`CHROMEDRIVER=<path>`) |
| `cross-typecheck` | `cargo clippy --workspace --all-targets --locked --target <triple> -- -D warnings`, then the same command with `--all-features`, then `cargo clippy --workspace --lib --bins --locked --target <triple> -- -D warnings`, for each of `x86_64-pc-windows-msvc`, `aarch64-apple-darwin`, `x86_64-apple-darwin`, `aarch64-linux-android`, `armv7-linux-androideabi` and `aarch64-apple-ios` | needs Rust target standard libraries and native C tools; see below |
| `ci` | — | CI only: the single check a ruleset would require; a shell step over the needed jobs' results |
| `notify-main-red` | none | CI only: opens or updates the "CI is red on main" issue after a red run of a merge, "The full lane is red on main" after a red full lane over it. A green run closes the issue of its kind, a green full lane over main's head both (`tools/main-runs.sh`; `.github/actions/tracking-issue`, which the scheduled workflows share) |

The other workflows (`weekly.yml`, `release.yml`, `docs.yml`, `fuzz.yml`,
`nightly-platforms.yml`, `store-packages.yml`) are scheduled, manual or event-driven, not per-PR gates. Release workflows build platform artifacts;
they do not run native validation jobs. The native runtime suites run every
night on main in `nightly-platforms.yml` (below) and locally through
the `desktop` job's commands of that workflow; no pull request waits for them.
The GPU readback suites run in `test` on Mesa's software rasterizers: `GPU_WIDE` on Vulkan in the
wide lane, the full `GPU_SUITES | GPU_VULKAN_ONLY` on Vulkan and `GPU_SUITES` on GL in the full
lane, and locally on the host's adapter with the `test` row's `cargo nextest run` lines. The
goldens run once, on Vulkan, after the Vulkan readbacks (`GOLDENS_WIDE` in the wide lane, `GOLDENS`
in the full lane; [Engine goldens](#engine-goldens)); a failed GPU step uploads the
frames the readback helpers kept and the golden images as the `readback-frames-<part>` artifact.
Write a test that only counts the pipelines built, or follows the order of builds, on wgpu's no-op
backend (`Backends::NOOP`), which compiles nothing: lavapipe takes about 16 ms for each pipeline
and caches none of it, and a format's key space holds more than a hundred.

A scheduled `weekly.yml` workflow (Mondays, or manually via
`workflow_dispatch`) builds and tests against a fresh `cargo update`, which
moves every dependency to its newest compatible version at least 3 days old
(`.cargo/config.toml`): early warning for upstream semver breakage. It also runs clippy over the
workspace in the release profile, which no pull request compiles, builds a created project for the
desktop, tries [the breaks that tests name](#a-break-a-test-names), holds the end of every widget test to its
recomputation, proves the frame arena with Kani, and checks the workspace on
nightly. It is not a merge gate: a red run on main keeps the
"Weekly run is red" issue open until a green one, the nightly check apart, which is advisory. New RustSec
advisories have a daily workflow of their own, `advisories.yml`: it runs the
`deps` job's advisories step against main and keeps the "RustSec advisory on
main" issue open while a finding stands. `fuzz.yml` runs the fuzz targets and [the models](#a-deep-run-of-the-models) every
night ([Fuzzing](#fuzzing)).

A change cannot be merged if any of these fail. If you encounter a flaky test, file a fix issue rather than retrying CI.

### Before the merge

A pull request's CI answers for main as it was when the run began. Among 267 merges of 27 to 29
December 2026 the median one landed 23 minutes later, and main had moved under 233 of them. A second
run before each merge would cost those minutes again and start the same race, so the author asks the
crates of the change instead, on their own machine, right before the merge:

```bash
tools/merge-check.sh
```

It merges `origin/main` into a detached `HEAD`, leaves the branch where it was, and runs:

- the ADR numbers and [the breaks that tests name](#a-break-a-test-names), over the whole tree;
- every target of the changed packages, then their libraries and binaries without the features the
  dev-dependencies turn on, on Linux and for the web;
- for a change to `flui-native`, the crate with no feature, for Windows with its tests, and for macOS
  and Android.

It takes 2 to 8 minutes on four cores. A failure is fixed on the branch with main merged in, and that
push runs the pull request's CI again. It does not ask what costs more than that, which stays the full
lane's: iOS, the doctests, trybuild, the size gate, the GL readbacks and the wasm32 tests. A change to
an item a doctest calls runs `cargo test --doc -p <crate>` for the crates that document it.

### Runtime and native compilation coverage

Pull-request CI validates at run time on Linux only, and
plan does not read PR labels. The other
environments run every night on main, on GitHub's hosted runners, in
`nightly-platforms.yml`: on `windows-latest` and `macos-latest`,
`cargo nextest run -p flui-native` (Win32, AppKit; default features, then all) and the test of
the reader of an image's code ranges
(`cargo nextest run -p flui-hot-reload --lib -E 'test(/code_range/)'`), and in jobs of their
own the GPU readbacks on Metal and on Direct3D 12. A hosted Windows runner has no GPU, so WARP
draws the latter under nextest's `warp` profile, which runs them beside each other and gives each
its time; a Windows machine without a GPU does the same by hand
(`cargo nextest run --profile warp`). The native Wayland host's
window cases run there on four compositors
([Which compositor runs which Wayland case](#which-compositor-runs-which-wayland-case)) and
`flui-native`'s `web_browser` suite in Chrome, Firefox and Safari. On the two desktop systems, on
X11 under Xvfb, on each of the compositors, in Chrome and Firefox, on a
booted iOS Simulator and on an x86_64 Android emulator under KVM, the counter
scenario `an_agent_presses_the_counter_on_a_live_device` (`flui-cli`'s
`tests/cli_live_agent.rs`), which `FLUI_CLI_LIVE_DEVICE` points at a device.
`flui-driver` sends the systems' own input there too: `windows_desktop::` in the `nvda` job, whose
runner has no user and so takes injected input, and `macos_desktop::` on the Mac of the `desktop`
job. A hosted Mac grants what a step starts Accessibility, Input Monitoring and Screen Recording; on a Mac
without one of them a run that needs it names the permission and lacks `macos-permissions`.
`x11_desktop::` runs in the full lane's `test` job.
Its Chrome lane, `chrome_browser::`, runs in a real Chrome in three of the jobs: all of it in `web`, on
a page built from `examples/scenario_page.rs`, and all but that page's scenario in `nvda` and on the Mac
of `desktop`. By hand the page is `flui build web --example scenario_page --output <directory>`, and
`FLUI_WEB_INPUT_BUNDLE` names the directory.
No pull request starts the workflow: its hosted Macs and Windows machines are few, and
every open pull request waits for the same ones. The owner starts a lane on a branch where a
change needs it before the merge: Actions, "Nightly platforms", "Run workflow", with `lane` a job
of the workflow or `all`. It saves no cache, so ci.yml's entries keep the repository's 10 GB,
and a red run on main keeps the "Nightly platforms are red on main" issue
open. A parity row names the test that holds it on each system in its `nightly` table
(`crates/flui-native/platform-parity.toml`), and the document marks the cell with ᴺ. In the
sections of the application's life, windows, input and the clipboard a cell without such a test
says why in the row's `unheld` table: `parity_document_matches_its_source` refuses one that says
neither, and `every_nightly_test_is_one_test_of_the_sources` a name that is not one test's.
Interactive checks no runner can make (a real IME, a pen, two monitors, a
store) remain local runs on a device.

The packages `flui build` makes for a store are installed and started by `store-packages.yml`, every
Monday on main and by hand (`gh workflow run "Store packages" --ref <branch>`), once before a change
to its scenario or to the code that writes a package merges. No pull request starts it. Its `app-bundle` job builds a signed release bundle of the counter, has `bundletool` validate it and
install the APKs Google Play would serve an x86_64 emulator with 16 KB pages, and presses Increment
there (`a_release_bundle_runs_on_a_device_with_16_kb_pages` in `tests/cli_live_package.rs` of
`flui-cli`, which `FLUI_CLI_LIVE_BUNDLE` points at a device and `BUNDLETOOL_JAR` at Google's tool). Its
`ios-archive` job builds an unsigned `.ipa` of the counter on a Mac and reads back with Apple's tools
what App Store Connect checks first (`an_ios_release_is_archived_with_what_app_store_connect_reads`,
under `FLUI_CLI_LIVE_IPA=1`). Its `linux-packages` job builds an AppImage and a Flatpak of the
counter, starts the first as a file and the second from `flatpak install`, and presses Increment in
both by the keyboard, on an Xvfb with openbox
(`a_linux_release_runs_as_an_appimage_and_as_a_flatpak`, under `FLUI_CLI_LIVE_LINUX=1`). Its `msix`
job signs an MSIX package of the counter with a certificate it makes and trusts, installs it, starts
it from its Start entry and presses Increment by UI Automation
(`a_windows_release_installs_from_its_package`, under `FLUI_CLI_LIVE_MSIX=1` and
`FLUI_TEST_VISIBLE_DESKTOP=1`, since Windows starts a packaged application on the user's desktop; it
needs an administrator, for the certificate). A red run on
main keeps the "Store packages are red on main" issue open.

`WGPU_BACKEND=vulkan|gl|metal|dx12`
is read by every engine test instance; `test` runs it
with `vulkan` (lavapipe) and `gl` (llvmpipe through EGL), the Linux renderer's
preferred backend and its fallback (ADR-0244 §1). Native compilation uses Linux
cross tools for Windows and Android, and macOS runners with Xcode's genuine
SDKs for macOS and iOS. These pull-request legs run clippy, not native tests or applications;
the nightly runs above run them.

The two nested jobs keep their own cache entries, saved on main
beside `test`'s: their builds live in nested target directories
(`target/tests/trybuild`, `target/cli-template-check`,
`target/facade-consumer-check`) that the `test` job never fills, and
rust-cache keeps their dependency artifacts. `weekly.yml` saves no cache: an
entry unused for seven days is dropped before the next weekly run would
restore it.

`cross-typecheck` lints every workspace package with `--all-targets`, its
tests, examples and benches included, for each shipped native triple (the x86
and x86_64 Android ABIs through armv7 and aarch64, whose `cfg`s they share):
once with default features, as the `clippy` job does on Linux, then with
`--all-features`, which reaches the `testing` code and the targets behind
`required-features` (plain `--all-targets` skips those silently). Both runs
are needed: all-features alone hides a disabled-feature branch. Neither is an
application's build, since `--all-targets` turns on the features a crate's
dev-dependency on itself names, so a third run lints `--lib --bins` with
default features, and the `clippy` job does the same for Linux in the full lane. This is not an
exhaustive optional-feature matrix: a configuration with some optional
features on and others off is the `feature-matrix` job's, on Linux only.

On a Windows host, Windows checks use the installed MSVC tools. Other hosts
use `cargo xwin clippy` (CI pins cargo-xwin 0.23.1) with clang/LLVM and its
MSVC SDK/CRT provisioning. On a macOS host, Apple checks use Xcode. Off macOS,
`cargo-zigbuild clippy` (the binary's own subcommand; `doctor full` names the
cargo-zigbuild and Zig versions) supplies Darwin libc headers for a
default-feature macOS run, which CI does not run that way. iOS needs a
genuine Apple SDK: generic Darwin libc headers are insufficient for native
logging dependencies. Android needs the NDK's target compiler and archiver,
for example `CC_aarch64_linux_android` set to its clang wrapper for the Android floor in `platform-support.toml` and
`AR_aarch64_linux_android` to `llvm-ar`. CI uses its bundled NDK.
`doctor full` checks that the selected Android compiler can parse the NDK's
API-level header for that floor or later and that the archiver runs. A
host compiler's successful version output alone does not establish NDK support.

The macOS `flui-log/apple-unified-logging` configuration also needs genuine
Apple SDK logging headers. All-features Apple checks therefore use Xcode SDK
hosts in CI; generic Zig libc headers do not validate this configuration, so
an all-features macOS run off macOS is no evidence for it.

A local run with default features is no evidence for the optional native
paths: those need the `--all-features` run, or CI.

## See Also

- [Getting Started](getting-started.md) — toolchain setup and first build
- [Contributing](../CONTRIBUTING.md) — planning a change, git hygiene, bug reports
- [`AGENTS.md`](../AGENTS.md) and [tests.md](agents/tests.md): what a change is checked with, and the forms its tests use
