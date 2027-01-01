# Tests, benches and testing kits

For files under `tests/` and `benches/`, and for the kits. The two headings are the lists
[`AGENTS.md`](../../AGENTS.md) describes. The tiers, commands and conventions are in
[testing](../testing.md): take the shallowest tier that can fail for the reason you care about. To look for
a defect rather than hold one, start from [instruments](instruments.md).

## Current forms

| Need | Use | Not |
|------|-----|-----|
| A test of an application, a widget or a scenario that runs on every target | `flui_testing::scenario::Tester` (`flui::testing`) with its `find` and `matcher`s, acting through the window's agent (ADR-0400) | `lay_out` and `LaidOut`, whose finders and `pump_report` are deprecated; `flui_testing::host::HeadlessHost`, except for a contract below the widgets or several windows of one runtime; a frame loop over raw owners |
| A test of a whole application: its start, plugins, second window, links it is opened with, its quit | `flui_app::testing::AppRun` (`flui::testing::app::AppRun`) under `Tester::attach_any`, on a virtual clock | `flui_app::testing::HeadlessRun` turned by hand, except for the runner's own cases (a raster fault, a restart, the order of a teardown) |
| Input no verb of the tester aims | `scenario::gesture::Gesture` (`Pointer`, `Wheel`, `Trackpad`, `Keys`); `scenario::HeldPointer` for a contact held between two steps; `Tester::semantics_action` for an action asked of a node by name | coordinates computed by hand, a `PointerScript` or an `ActionSequence` built for a node, `connection_mut().call::<ElementPerformAction>`, root scopes (`MediaQuery`, `GestureArenaScope`, `FocusTreeRoot`) wrapped by the test |
| Read a render object in a widget test | its type, through `Tester::frame` (`Frame::only`, `render_all`, `geometry`, `read`); constraints other than the window's come from `flui_testing::fixture::Constrain` | `LaidOut::find_by_render_type` and its `try_` and `find_all_` forms |
| Test a render object alone | `flui_rendering::testing::RenderTester` with `RenderReads` (`only::<R>()`, `render_all`, `read`, `geometry`) for where it stands and `FrameRun::draw_list()` matched by `DrawOp` for what it drew; a property of every type is a contract in `crates/flui-objects/tests/harness/` (`frame_contracts.rs`, `predictions.rs`) over the rows of `configuration.rs` | a draw command matched by its printed line, a layer walker in the test, a row per type for what every type has |
| Count heap use, or hold a scenario's costs | `flui_foundation::testing::heap::CountingAllocator` as the target's `#[global_allocator]` and `HeapCounts` (`flui_testing::heap` re-exports both); `flui_testing::perf::Baselines` (ADR-0396); a frame's work is `Frame::report` after `Tester::pump`, or `Tester::measure` over the steps it runs | a `GlobalAlloc` or a counter of the test's own, a comparison of counts written by hand |
| Drive an `OwnerHost` | `flui_runtime::testing::ScriptedHost` and its `install`; what a closure finds wrong goes into the record with `mark`, since the owner contains its panic (ADR-0635) | an `OwnerEffects`, a `NativeInstall` or an `InstallReceipt` of the test's own, an `assert!` inside a frame that nothing reads afterwards |
| Submit a `UiRuntime`'s frames | `flui_runtime::testing::ScriptedSink`, its script and `with_*` closures | an `impl FrameSink` in a test |
| Read a `UiRuntime` where no public path does | `UiRuntime::probe` | a `*_for_test` method on the type |
| The platform a test runs as | `WindowSpec::platform`, `HeadlessWindow::with_platform` for a host case, or a `PlatformConvention` wrapper (ADR-0028) | the build host's platform |
| Keep a type on its thread | `static_assertions::assert_not_impl_any!(T: Send, Sync)` beside the type, which every pull request compiles | a trybuild case: its `.stderr` prints the path to each field that is not `Send`, so a new private field turns main's full lane red |
| Look for a failure nobody thought of | `flui_driver::Explore` ([testing](../testing.md#a-run-nobody-wrote)); what it finds is kept as the test `Found::to_test` writes | a loop over random points or keys, a seed kept for its failure |
| Show that random or explored cases came to the state in question | `flui_foundation::testing::goals::Goals`: a goal for each outcome the property tells apart, marked by what the case shows ([testing](../testing.md#where-random-cases-have-to-get)) | a counter and `assert!(n > 0)` at the end, a comment that the generator reaches it, no check at all |
| Run a test's body in a process of its own (it may abort, hang, or needs untouched process state) | `flui_foundation::testing::child::of_this_test()` with `case`, `rows`, `each` | `current_exe()` with the test's name as a string and exit code 0 as success: a name that matches nothing runs no test and passes |
| End a test early where the machine lacks an adapter, a display server, a program, a permission or a device | `flui_foundation::testing::capability::Capability` with `offered(found)`: outside GitHub Actions the test ends and says what is missing, there it fails unless the job names the thing in `FLUI_LACKS` ([testing](../testing.md#what-a-machine-may-lack)) | `eprintln!("skipped")` and `return`: nextest calls it a pass, and a job that lost its server stays green |
| Hold what two threads promise each other in whatever order they meet | `flui_foundation::testing::schedules::Schedules` over code that meets through `flui_foundation::sync` ([testing](../testing.md#the-order-threads-meet-in)); a hand-ordered case only for one named order | a thread started with a sleep or a barrier to hit a window, a hook in production code that holds one open |
| Hold a rule of pointer arithmetic for every size and order inside a bound | a Kani harness beside the code, `#[cfg(kani)] mod proofs` as in `flui-foundation/src/arena/allocator/proofs.rs`, seen to fail on a mistake it is for | a proof of code that Miri and a test already reach whole, a bound that no mistake can cross |
| Find the layer a test failed at | the failed step's capture, compared by `diff -r` or `FrameCapture::divergence` with one of a passing commit (`flui test --capture <filter>`); `Tester::recompute` where a retained result is in question ([testing](../testing.md#finding-the-layer-of-a-failure)) | a tree printed into the test, a bisect before the captures are compared |
| Hold a picture, or where the elements of a screen stand | `Settled::golden` and `Settled::expect_layout`; what a change moved is looked at and taken one by one with `flui test --review` ([testing](../testing.md#what-differs-waits-for-a-review)) | `--bless` over a whole suite for changes nobody looked at, a pixel or an offset compared by hand |
| Wait for what comes later in the application | `Tester::expect` on the virtual clock; an act and `Tester::semantics_action` wait for their element by themselves | a count of `pump`s that happens to be enough, a sleep, a loop that reads until it appears |
| Wait for what is outside the application: a file, a window system, a thread a library owns | `flui_foundation::testing::eventually(what, limit, condition)`; a thread of the test's own tells through a channel or a `CrossThreadCondvar`, a child process is `testing::child`'s; that nothing happened is read after a step by which it would have, as `run_until_idle` of queued lanes | a sleep, a loop of the test's own over a sleep; clippy refuses the sleep (ADR-0634) |
| Show that an update gives what a fresh build gives | the random models: a `Kind` of `flui-widgets/tests/random_trees.rs` for a widget or a way to build children, a `Shape` or an `Under` of `flui-engine/src/tests/random_scenes.rs` for a draw or an effect layer; a model of one widget wraps its count in `goals::cases`, so the nightly run draws more ([testing](../testing.md#a-deep-run-of-the-models)) | a hand-written pair of states for each edit thought of |

## Rules a reader holds

- **Every path reaches the assertion.** `let … else { return }` passes when the thing under test is
  missing, and a body stubbed to compile leaves the task open.
- **The regression test belongs to the crate that owns the fixed line** and reaches it with no layer
  above it mounted. Where nothing pinned what the application saw, a scenario of the widget is added
  beside it, not instead (ADR-0406 §6).
- **A behavioural scenario is a `#[test]`; cases that differ only in input data (or share one
  expensive display server) are rows of a table test.** A crate's integration tests are
  modules of one `tests/main.rs`, one module per topic; the targets that stay apart are listed in
  [testing](../testing.md#test-conventions).
- **Unit tests under `src/` belong in their own file (`mod tests;`) for new and touched modules,
  and cover private internals alone.** Public-API tests live under `tests/`. A crate with no
  private unit tests sets `[lib] test = false` so Cargo does not build its library a second time
  for tests; `crates/flui-cli/tests/lib_test_guard.rs` rejects `#[cfg(test)]` or `#[test]` under
  `src/` for any `[lib] test = false` crate.
- **Test support is named `testing`.** A `pump`, `advance` or `tick` written by hand and a `Mock*`,
  `Fake*`, `Scripted*`, `Recording*` or `Probe*` type live in a kit (ADR-0243).
- **A `Red-check:` is a diff of one file** under its sentence, which
  `cargo run -p red-checks -- <test>` tries ([testing](../testing.md#a-break-a-test-names)). A pull
  request that adds one in words fails.
- **A finding of the audit at a test's end is mended.** A test that breaks a rule on purpose says so with
  `Tester::expect_finding(rule, reason)`, which fails once the rule holds again.
- **A test's name states what holds** (`panic_in_the_bootstrap_is_contained`), in about 60 characters,
  without `test_`; one that needs an `and` for its second fact is two tests. Tests are cited by name in
  documents and ADRs: `rg` a name before renaming it.
- **A bench whose input holds a render owner names a batch below 4 095 inputs**
  (`BatchSize::NumIterations` or `PerIteration`): at most 4 095 owners live at once (ADR-0565 §3),
  and `SmallInput` keeps a tenth of a fast round alive. No CI job runs a bench, so the testing
  constructor's panic at its first run is what says so.
- **A readback distinguishes fixed from broken:** pick samples the bug changes. `flui-engine`'s
  goldens run at `--test-threads 1`.
- **A flaky test** usually touches process-global state (`flui-log`'s subscriber,
  `flui-foundation`'s key counters): lock that test module.
- On Windows nextest starts each test on a desktop nobody sees; `FLUI_TEST_VISIBLE_DESKTOP=1` is for
  the cases that need the foreground, the cursor or injected input.
