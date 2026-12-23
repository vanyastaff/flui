# AGENTS.md

What the code doesn't tell you about FLUI, an open-source declarative UI framework for Rust:
`View` → `Element` → `RenderObject` → `Layer`, with `Semantics` alongside, rendered by
`flui-engine` through `wgpu`. Pre-1.0: fix a bad shape rather than work around it.

## Design stance

- **Not a Flutter port.** It keeps declarative widgets, the View/Element/RenderObject split and
  constraints-down layout; the rest is idiomatic Rust chosen on its merits, and code that
  differs from Flutter is usually deliberate (ADR-0027). Other frameworks (Flutter, Compose,
  SwiftUI, egui, Xilem, GPUI, …) are a checklist of edge cases, read with `gh` or a shallow
  clone into the gitignored `.flutter/` / `.gpui/`. What crosses over is a behaviour, pinned by
  a behaviour test, and the defects their trackers record for it: code written from a reference
  repeats the reference's known bugs unless they were on the checklist.
- **The strongest design, not the most familiar.** A design or an ADR weighs at least one option
  beyond the conventional one, found in current work: the recent releases of the libraries it
  touches, the latest designs of other frameworks, papers and articles, each cited. It chooses on
  measured or reasoned merit (speed, memory, how it scales, the debt it leaves), and "the usual
  way" is not a driver. A safe default that newer work has surpassed is named as such. Rust is
  the lever: ownership, the type system, zero-cost abstractions and compile-time checks replace
  the runtime checks, conventions and historical workarounds another framework carries, and a
  design that ports such a workaround names the reason Rust cannot do better.
- **The agent sets the bar.** The owner describes the task; the agent writes its targets before
  the first design: the numbers a result has to meet (time per frame or per call, allocations,
  memory, the size it scales to, binary size) and the shape of the API an application author
  writes, each taken from FLUI's budgets and the best result another framework or library
  reports for the same work, with the measurement that will show it. The targets open the spec's
  `requirements.md` or, without a spec, the pull request body (as a `## Targets` table of target,
  bar and the test or assertion holding it), and a test or a perf scenario holds each number: in a
  code pull request every test or constant named there resolves at `HEAD` (`rg`), and its test
  asserts every variant, preset, byte size and zero-work count the row states. "Sorts the list" is
  a task; "sorts 10 000 rows in under 1 ms with no allocation" is its bar.
- **Rules are types:** the compiler first, a clippy lint next, then a tool CI already runs or a
  test of the owning crate (ADR-0303). Before the first release no program holds a rule none of
  those states: it is written down and read for before a merge (ADR-0371). An
  exception is `#[expect(lint, reason = "…")]` at the site. A mistake made twice gets its rung
  or, where none fits, its row in "Current forms": patching each instance leaves the next
  change to repeat it.
- **The frame path is synchronous:** no `async` in build/layout/paint, no lock on per-node state
  touched in `perform_layout`/`paint`, none in a public signature.
- **Layers, not micro-crates:** a feature inside a layer is a module; shared code moves down.

## Code for the next reader

The reader is a contributor who opens one file without the conversation that produced it. After
0.1.0 every public name is published API, and a rename is a breaking change.

- **A module is one concept behind a small surface**, its invariant held by a type (a newtype,
  an RAII guard, a typestate) so that the wrong call does not compile. A new concept gets a
  module beside the file it grew out of: a file several features edit is where parallel changes
  collide, long before it reaches the 3000 production lines a source file may have.
- **A name says what the thing is or does**, in the term its field already uses (the Rust API
  Guidelines, W3C, the platform SDKs), and a new one does not repeat its module path. `util`,
  `helpers`, `common`, `kit`, `Data`, `Info` and `Wrapper` name a bag, not a thing.
- **A comment says what the code cannot:** the invariant, the reason, the unit, the ADR. It
  describes the code as it stands, checked against it; the change that produced it belongs to
  the commit message.
- **Prose states the fact and stops**, in a document, a changelog line, a comment and a pull
  request body alike: the point in the first sentence, no opening that restates the question,
  no closing summary of what was just said, no long dash (U+2014) and none of the filler words
  `tools/prose-check.sh` lists. CI runs that script over the Markdown lines and whole-line Rust
  comments a pull request adds; the rest, a pull request body included, is read by its reviewers.
  A new kind of filler a review finds becomes a line of the list.
- **The language is the pinned toolchain's** (`rust-toolchain.toml`): what is stable comes from
  that release's notes, read rather than recalled.

## Recurring defects

Each has shipped more than once, and reviews keep finding them; the most frequent come first:

- a document that states what the code does not do: an ADR, a field doc, a comment or a
  changelog line written for one round of a change and left when the next round changed the
  code, or a count, citation or rule copied without being checked against the source;
- a regression test that passes with the fix reverted, or that never reaches the path it names;
  the test a review fix adds is the usual case;
- accepted work dropped when a hook is missing, replaced or panics, or an older wake clearing a
  newer obligation; and the reverse, a wake or deadline reported where nothing serves it, so a
  loop spins or a retry never ends;
- a replacement that leaves the replaced form alive: a better primitive, API or rule lands, the
  old one keeps its callers and the documents that teach it, and the next change copies the old
  one (panic containment, frame demand, navigation and crate ordering each have two or three live
  generations on `main`);
- a copy of state that misses its source: a mirror, cache or snapshot not refreshed on one
  operation or exit, one failed read that drops the whole snapshot, a cache key missing an input;
- state spread over several flags or records (a mark, a retry, a refusal, a base) whose rules
  disagree for some order of events: each review round finds the next order, and the cure is one
  owner for that state, not one more rule;
- a rule held by one host or caller instead of at the seam, or written twice so the copies
  disagree, headless included;
- untrusted input checked by a deny-list, after it is decoded or copied, or before the thing it
  names is opened; a queue, cache or walk without a bound;
- a check that covers only the forms its author wrote (the first refusal, one syntax, the
  obvious case), so a later or unusual form passes, or one that refuses a valid input;
- cleanup after a caught panic that loses captures or the first failure (`thread::panicking()`
  is false after a catch);
- identity compared by label instead of typed ID, stale generations, ID counters that wrap, a
  mark or failure attributed to the wrong frame, window or owner;
- workspace-wide changes that skip features, examples, shaders, tooling or a target the author
  did not build;
- user code (callbacks, wakers, observers, `Drop`) re-entering with guards or borrows still held;
- overflow or lost precision in intermediate arithmetic, non-finite geometry published.

## Current forms

Where a concept has more than one form on `main`, new code uses the form in the "Use" column.
The forms in the "Not" column are on their way out: copying one is a defect even where the
neighbouring code does it. A change that removes the last user of such a form deletes the form
and edits its row.

| Need | Use | Not |
|------|-----|-----|
| An owner changes its state, then runs code it does not own | `flui_foundation::panic::commit` / `commit_into` and `Outbox` (ADR-0287) | calling the listener, waker or `Drop` with the borrow or guard still held |
| Keep the first of several caught panics and resume it after cleanup | `FirstPanic`; a payload nobody resumes goes to `discard_payload` (ADR-0281); a delivery a seam lends (`RecoveryScope` through a notifier, `commit_into`) keeps `PanicRecovery` (ADR-0287 §3) | a crate-local first-failure fold, `PanicRecovery` as a local fold that lends its scope to no seam, retaining or `mem::forget`ting a payload |
| State only the owner thread touches | `Rc` with `Cell`/`RefCell`; a re-entry that finds it busy gets a typed outcome (ADR-0323 §1) | `Arc<Mutex<_>>`, atomics, `try_lock` as a re-entrancy detector, `Send + Sync` on a callback that never leaves the thread |
| State two threads share | `flui_foundation::sync::CrossThreadMutex` and `CrossThreadCondvar`, `CrossThreadReentrantMutex` where its holder may lock again, only for a crossing ADR-0323 §2 names; `lock()` returns the guard, and no lock poisons (ADR-0418); a read-write lock stays `parking_lot`'s `RwLock` until its `CrossThread*` form lands | a raw `parking_lot::Mutex`, `ReentrantMutex` or `Condvar` ([gaps](docs/gaps.md#crates-still-lock-with-raw-parking_lot-types)); `std::sync::Mutex`, `RwLock` or `Condvar`, a `lock().expect(…)` that fails every call after a contained panic, `unwrap_or_else(PoisonError::into_inner)` |
| A list of listeners | `Notifier<Arg>`, `ChangeNotifier`; a value shared through one `Rc` that tells its readers when it changes is a `flui_foundation::Hosted`, whose list lives in the value's allocation, and a record a render object reads at paint is a `flui_painting::PaintSource` (ADR-0423 §1); a listener's owned handle is a `Subscription` from its channel's `listen` or `subscribe` | a hand-rolled `Vec` of callbacks guarded by a `notifying: bool` |
| A hash table keyed by ids or fingerprints the process mints | `rustc_hash::FxHashMap`/`FxHashSet`; a per-frame set over tree ids is `flui_foundation::SlotSet`/`SlotIndex`; the workspace holds every crate to it (`disallowed_types` in `[workspace.lints]`, the list in `clippy.toml`) | std `HashMap`/`HashSet` with its SipHash seed; a table keyed by values an application or its content supplies (view-key hashes, authored sizes, font names and paths) keeps std with `#[expect(clippy::disallowed_types, reason = "…")]` |
| A new identity | `IdMint<I>` and `IdExhausted` (`flui_foundation::sequence`), its `AtomicIdMint` where two threads mint one id domain, or a generational key whose slot generations `GenSlots` carries (ADR-0313) | `wrapping_add`, a `pub` integer field, an ID derived from an OS handle or pointer |
| A state's signals and capability handles | created in `StatefulView::create_state(&self, ctx)`, so the state is born bound | an `Option` field that `init_state` fills with `Some(ctx.…)` |
| An element holds the view it was built from | the shared `Rc<V>` that `View::create_element(self: Rc<Self>)` receives; a `BoxedView` hands its `Rc` on, so an element never copies its view (ADR-0245) | a clone of the view kept beside the parent's `BoxedView`, a `Weak` back to the source to compare identity |
| An application's test or a scenario that runs on every target | `flui_testing::scenario::Tester` (`flui::testing::scenario`) with its `find` and `matcher`s, acting through the window's agent (ADR-0400); input no verb aims is a `scenario::gesture::Gesture` (`Pointer`, `Wheel`, `Trackpad`, `Keys`), a contact held between two steps a `scenario::HeldPointer`, and an action asked of a node by name `Tester::semantics_action` | `flui_testing::tester::Tester` and its `Locator`-returning `find` (deprecated); coordinates computed by hand, a `PointerScript` aimed at a node's bounds, root scopes (`MediaQuery`, `GestureArenaScope`, `FocusTreeRoot`) wrapped by the test; an `ActionSequence` a test builds by hand for a pointer, a wheel, a trackpad or keys, a held-contact helper of the test's own, `connection_mut().call::<ElementPerformAction>` |
| A widget navigates, opens a dialog or pops its page | `Router::<R>::of(ctx)` and `PageHandle::of(ctx)` resolved in `build`, the handle moved into the callback; a dialog or menu is a `PopupRoute` pushed with `PageHandle::push_popup` (ADR-0330) | a navigator handle: `Navigator`, `NavigatorHandle` and `WidgetsApp::navigator` left the public API (ADR-0330 §4), and inside `flui-widgets` only the navigator, the Router and the menus' popup placement reach `NavigatorHandle` |
| Read or write a local endpoint's pipe or socket without blocking | `flui_protocol::endpoint::PolledStream` | a hand-written empty-write probe, write chunk or `Ok(0)` mapping for a Windows named pipe; `set_recv_timeout` on a pipe, which has none |
| A test that drives an application's frames | `flui_testing::scenario::Tester` over `Headless`, whose frames are `UiRuntime::pump` on a manual clock; a host case `Tester` cannot reach yet uses `flui_testing::host::HeadlessHost`, which ADR-0400 makes private ([gaps](docs/gaps.md#accepted-adr-sections-not-built-yet)); presentations at independent cadences are separate hosts; a render object is read by its type through `Tester::frame` (`Frame::only`, `render_all`, `geometry`, `read`), and a view laid out under other constraints than the window's is written inside `flui_testing::fixture::Constrain` | a frame loop over raw owners (ADR-0083 §4 deleted `HeadlessBinding` and its `pump_frame`); `lay_out` and `LaidOut` for a new test, and `LaidOut::find_by_render_type` with its `try_` and `find_all_` forms, deprecated (ADR-0400) |
| A test of a render object alone reads where it stands or what it drew | `flui_rendering::testing::RenderReads` on a run of `RenderTester` (`only::<R>()`, `render_all`, `read`, `geometry`, the names of `flui_testing`'s `Frame`) and `FrameRun::draw_list()`, a typed `DrawList` matched by `DrawOp`; what holds of every type is a contract over the rows of `crates/flui-objects/tests/harness/configuration.rs` (`harness/frame_contracts.rs`, `harness/predictions.rs`) | a draw command matched by its printed line, a walker over the layer tree written in the test, a row per type for a property every type has |
| A test or bench counts what it asks of the heap, or a perf scenario holds its costs | `flui_foundation::testing::heap::CountingAllocator` as the target's `#[global_allocator]` and `HeapCounts` (`flui_testing::heap` re-exports both); a scenario's counts are held in its file by `flui_testing::perf::Baselines` (ADR-0396); a frame's work is `Frame::report` after `Tester::pump`, and `Tester::measure` measures the steps it runs | a `GlobalAlloc` of the test's own, a thread-local counter beside it, a hand-written comparison of a scenario's counts; `LaidOut::pump_report`, deprecated |
| The platform whose conventions a widget follows (chords, handles, menus, transitions) | `flui_view::environment::PlatformConvention::of`, installed by the runtime above every root; a test names its platform with `WindowSpec::platform` (`HeadlessWindow::with_platform` for a host case) or a `PlatformConvention` wrapper (ADR-0028) | `TargetPlatform::current()` outside the app runner, a theme's platform field, a `Default` that reads the build host |
| A platform's status, a version floor, an open gap | `crates/flui-native/platform-parity.toml` (rendered into `docs/platform-parity.md`), `platform-support.toml`, `docs/gaps.md` | a status line in an ADR, a spec or an `ARCHITECTURE.md`; a hand edit of `docs/platform-parity.md` |
| A custom painter draws text | `CustomPainter::paint(&self, ctx: &mut CustomPaintContext)` with `ctx.text()` and a `TextPainter` (the Flutter counterpart is `paint(Canvas, Size)` with a `TextPainter`; FLUI lends the text context per phase) | a `TextContextHandle` or font collection held by the painter; shaping outside the loan |
| An application shows text, a span tree included | `Text::new` or `Text::rich`, which read the ambient `DefaultTextStyle`, the `MediaQuery` sizing and bold text, a `SelectionArea` and `on_link`, and build a `RichText` (Flutter 3.50.1's `Text`/`RichText` split) | a `RichText` built by an application (its gallery page apart, ADR-0409 §2): it reads only `Directionality`, lays out at the authored sizes and neither selects nor opens links; `RichText::on_link`, removed |
| Find the layer a test failed at | the capture of the failed step under the root `flui test` names for the commit, compared with a run of a passing commit under `flui test --capture <filter>` by `diff -r` or `FrameCapture::divergence`; `Tester::recompute` where a retained result is in question (ADR-0406, [testing](docs/testing.md#finding-the-layer-of-a-failure)) | a tree printed into the test to look for the cause, a bisect over commits before the two captures are compared |
| Show that a change's tests pin its lines, and find what it left named or which expectations it moved | `tools/preflight.sh`: cargo-gamma in a worktree of its own, a search for each removed name, the list of edited expectations; its report under `## Preflight` ([testing](docs/testing.md#a-changes-own-lines)) | lines of the change broken by hand one at a time, a mutation run in the checkout the author edits, a search typed for one review in place of the report |

## Codebase map

`docs/crates.md` maps the crates, `packages/` and the facade (`src/`); each manifest's
`[package.metadata.flui]` gives tier, kind and order. Not visible from the layout:

- only `flui-app` depends on `flui-native`, and `windows::*`/`objc2::*` types stay in it
  (ADR-0082); `flui-runtime` has no host, platform or GPU edge (ADR-0083);
- official packages build on `flui-sdk` alone (ADR-0088); `flui-hot-reload` is one, which an
  application adds itself and the framework reaches only through `DevReloadHook`;
- a crate's invariants are in its `ARCHITECTURE.md` (in the crate's `docs/` for
  `flui-animation`, `flui-assets`, `flui-interaction`).

## Working here

Many agents work in parallel and across sessions, so state lives in the repository, not in a
conversation:

- A feature runs on its owner-approved spec in `docs/plans/specs/<feature>/` (`requirements.md`,
  `design.md`, `tasks.md`). `tasks.md` is where the next session resumes: its status line, the
  checked tasks and the validation evidence. Requirement and task IDs live only there. Once the
  feature is on `main`, its spec is deleted.
- A trap a read found that leaves the decision standing goes into its task in `tasks.md`, as
  "trap → the test or the commented line that will hold it". The task is checked only when every
  such line resolves at `HEAD` (`rg` finds the test, the comment stands at its line), so when the
  spec is deleted the trap lives on in a test or beside the code it guards.
- A decision that outlives the task goes into an ADR or the crate's `ARCHITECTURE.md`. Plans,
  roadmaps, research, reviews and session notes stay out of the public repository.
- **Build what is accepted before designing further.** `docs/gaps.md` lists the accepted ADR
  sections the code does not follow yet
  ([Accepted ADR sections not built yet](docs/gaps.md#accepted-adr-sections-not-built-yet)).
  A change to the render pipeline (`flui-layer`, `flui-rendering`, `flui-painting`,
  `flui-engine`) says in its body which it is: it closes an item of `docs/gaps.md`, fixes a
  defect, restructures code inside the accepted decisions and names the targets it holds
  ("The agent sets the bar"), or makes a decision and carries its ADR (a new one, or one that
  supersedes an outdated record and rewrites the documents that taught it in the same change).
  A change that needs a decision no accepted ADR makes does not land ahead of that ADR.
- **A replacement finishes in its own change.** A PR that brings a form to replace another (a
  primitive, an API, a rule, an ADR decision) moves every user of the old form and deletes it, or
  marks it `#[deprecated(note = "use …")]` and adds a `docs/gaps.md` entry for what is left.
  Every user includes the documents: the preflight lists each removed or renamed name still
  named across the repository, and the old rule is searched by its wording across `crates/`,
  `packages/`, `docs/`, each `ARCHITECTURE.md` and this file; correct them in the same PR.
- **A document states the current rule.** When a rule changes, the ADR, `ARCHITECTURE.md` or spec
  that states it is rewritten, not appended to: no "Amended" line over an unchanged body, no dated
  session entries, no progress diary. History is git's. A spec's `tasks.md` is a status table
  with its validation evidence, and the spec closes when its code and headless tests are on
  `main`; runs still owed on devices become rows of `crates/flui-native/platform-parity.toml`.
- **One source per fact.** A count, a status, a version, a crate list or a feature table lives in
  one place (a manifest, `platform-support.toml`, `docs/gaps.md`) and other documents link it.
  A PR that changes a fact someone copied fixes each copy.
- A consumer-visible change adds `changelog.d/<branch-slug>.md`
  (`### Added|Changed|Deprecated|Removed|Fixed|Security` and bullets, or the domain topic when
  the branch name carries a step or stage marker; [`changelog.d/README.md`](changelog.d/README.md)),
  so parallel PRs never edit `CHANGELOG.md`; test files likewise take one module per topic rather
  than a batch name. A platform-support change updates `crates/flui-native/platform-parity.toml`
  and restates `docs/platform-parity.md` from it (✅ only
  after a run on that platform) and `docs/gaps.md`.
- **One writer per file set.** A task is its own worktree, branch and PR, and two agents never
  edit the same files. Work is set aside in a WIP commit: every worktree shares one stash stack,
  and `git reset` or `checkout` in a checkout someone else may be using discards their work.
  Builds queue through heli, so a delegated worker runs the checks of the crates it touched, in
  the foreground and one at a time, and whoever coordinates runs the workspace-wide ones once.
- **A small fix waits for its batch.** A pull request takes the whole gate's runners whatever its
  size, so a fix under about 50 changed lines opens none of its own. It goes into the open pull
  request it belongs to, or becomes a GitHub issue with the label `batch` and its `area:` label:
  the file and line, what is wrong, the fix if known. The next pull request of that area takes the
  open ones with it and names each in its body as `Closes #N`; with no larger change under way, a
  batch goes out once five of them wait or the oldest is a day old. Alone goes only what others
  wait for: a red `main`, a security fix, a defect that stops another pull request.
- **A sweep starts with one.** A workspace-wide change is carried through one crate first, with
  its features, examples, shaders and tooling and its checks green, and then repeated across
  the rest.
- Commits are `area: what changed`. On a pull request `ci.yml` runs one fixed gate, `clippy`, `test`
  and `doc` on Linux (ADR-0484): main checks wasm32, type-checks the Windows, macOS, iOS and Android
  backends and runs the nested, compile-fail and feature-gated suites, the sizes and miri,
  and Windows, macOS, the iOS Simulator, an Android emulator, the Wayland compositors and the
  browsers run nightly on main (`nightly-platforms.yml`), never on a pull request. So a change to a
  native backend, a shader or a trybuild case is run locally before the PR, whose body names the
  lane the change still needs: the owner starts one on a branch (Actions, "Nightly platforms", "Run
  workflow", `lane`), an agent does not. A change that can move a size (the changes
  [testing](docs/testing.md) lists beside the `size` job) or that changes the steps of a job only
  main runs ("Before each push" item 14) is run on its branch with
  `gh workflow run CI --ref <branch>`. The perf scenarios run in `perf.yml` on request only, and a change
  that moves a perf count runs `gh workflow run Perf --ref <branch>`. A red
  `main` is fixed forward within the hour or reverted.
- No process markers (`Cycle N`, `PR #NNN review`, `Phase B`, slice labels) in code or docs.
  Archival roots are exempt (`docs/plans`). That root holds the live specs, and their task IDs
  are what a spec tracks.
- No Python, Perl or PowerShell scripts for edits.
- **This guide is the process.** A plugin, skill or hook that brings another one for this
  repository (roles, review steps, where a spec lives, which checks run and on what) yields to
  this file and the runtime's own file beside it (`CLAUDE.md`).

## Commands

Cargo runs through heli: `cargo heli <cargo arguments>`.

### Checking a change

Before a PR: `cargo fmt --all`, then heli's clippy (`--all-targets -- -D warnings`) and nextest
on the changed crates, and their dependents when a public API changed. A docs-only change needs
only the `checks` job's steps in `ci.yml`: typos, taplo, lychee and the MSRV, unmounted-tests, ADR-number and changelog shell steps. The generated files
are checked by `cargo heli nextest run` of the crates that own them.
`flui-native`'s suite runs only on Linux, so a Windows or macOS host change needs
`cargo heli nextest run -p flui-native` by hand.

- Each worktree keeps its own `target/`: a shared `CARGO_TARGET_DIR` links another worktree's
  sources.
- nextest skips doctests (`cargo test --doc`). GPU readbacks run one at a time off Linux and beside
  the other tests on it (`.config/nextest.toml`); the goldens stay at one test thread everywhere.
- On Windows nextest starts every test on a desktop of its own that nobody sees and no input
  reaches; `FLUI_TEST_VISIBLE_DESKTOP=1` starts them on yours, where the cases that need the
  foreground, the cursor or injected input run ([testing](docs/testing.md#the-windows-test-desktop)).
- A flaky test usually touches process-global state (`flui-log`'s subscriber,
  `flui-foundation`'s key counters): lock that test module.
- Pre-1.0 the MSRV tracks latest stable (`rust-toolchain.toml`).

## What the compiler and gates enforce

| Rule | Enforced by |
|------|-------------|
| Presentation capabilities (`rebuild_handle`, `focus_manager`, `text_input_handle`, `pipeline_owner`, …) and signals are acquired only in `create_state`/`init_state`/`did_change_dependencies` | `LifecycleContext`, which only those hooks receive (ADR-0078) |
| Signals are read in `build`, never written or created there | run-time guard in `flui-view::reactive` (ADR-0074) |
| **ID offset** — plain slab-backed IDs (`ViewId`, `LayerId`, `SemanticsId`) are 1-based `NonZeroUsize` (`slab_index + 1`); generational keys (`ElementId`, `RenderId`, `UiRuntimeId`) are minted with `new_gen(slab_index, generation)` and read with `.index()` | ID newtypes |
| Logical and device geometry don't mix (ADR-0098) | trybuild `crates/flui-painting/tests/compile_fail/` |
| A sliver's geometry is built by `SliverGeometry::new` or `with_extents` and the `with_*` builders, which derive `layout_extent`, `hit_test_extent` and `visible` from the paint extent; outside `flui-rendering` a struct literal does not compile | `#[non_exhaustive]` on `SliverGeometry` |
| No bare `unwrap()` in production: `expect("BUG: <invariant>")`, `thiserror` in libraries, `anyhow` in apps ([`docs/PANIC-POLICY.md`](docs/PANIC-POLICY.md)) | clippy |
| A public enum is `#[non_exhaustive]` unless its closure is a decision, stated by `#[expect(clippy::exhaustive_enums, reason = "…")]` on it | clippy `exhaustive_enums` (ADR-0329) |
| A caught panic payload nobody resumes goes to `discard_payload`; `mem::forget` is a deliberate leak with its reason at the call | clippy `mem_forget` |
| A lint exception says why it is right at its site: `#[expect(lint, reason = "…")]`, or `#[allow]` with its reason where the lint fires only under some configuration | clippy `allow_attributes_without_reason` (workspace lints) |
| `docs/platform-parity.md` is the render of `crates/flui-native/platform-parity.toml` (`FLUI_OVERWRITE=1` restates it), and a row of a position a host fills with `Absent` claims no support there | flui-native's `parity_document_matches_its_source` and `absent_positions_claim_no_support` (ADR-0303 §2) |
| Every name a catalog root exports (`flui::widgets`, `flui::material`, `flui::cupertino`) is shown by one gallery page, whose file uses it, or classified in `examples/gallery/coverage.toml`, where `support` holds no name the sources declare as a view; every page opens with no view panicked, runs each on-demand story and settles | the gallery's `shows!` under `#![deny(unused_imports)]`, and flui-gallery's `every_catalog_export_is_shown_or_classified` and `every_page_opens_at_its_route_and_settles` (ADR-0409) |
| Every `tests/*.rs` file of a crate that sets `autotests = false` is a test target or a module of one: a file that is neither never compiles | a step of CI's `checks` job (ADR-0383 §9) |
| No two records in `docs/adr/` share a number | a step of CI's `checks` job (ADR-0383 §9) |
| A line a change adds to Markdown or a Rust comment holds no long dash and no word of the prose stop-list, and an added, copied or renamed-into file path outside `docs/plans/` holds no process marker | `tools/prose-check.sh`, a step of CI's `checks` job |
| A value crosses a thread because the compiler proves it may: `send_wrapper`-style crates are banned | `deny.toml` (ADR-0323 §3) |
| User code runs through `flui_foundation::panic` (`commit`, `FirstPanic`, `catch`) and an OS entry through `os_entry`: `std::panic::catch_unwind` is a disallowed method, and a site that still catches by hand carries `#[expect(clippy::disallowed_methods, reason = "ADR-0287: …")]` on its statement or function (ADR-0303 §6) | clippy (`disallowed-methods`) |
| No lock poisons: a std `Mutex`, `RwLock` or `Condvar` guard is a disallowed method (ADR-0408) | clippy (`disallowed-methods`) |

### Rules a reader holds

No program checks these before the first release (ADR-0371, ADR-0375). The author follows them
and the readers of "Before a merge" look for a change that breaks one:

- Dependencies point down the tiers. A manifest's `[package.metadata.flui]` states the crate's
  `tier`, `order`, `reach-forbid` and `allowed-dependents`, and an exception names the ADR that
  removes it (ADR-0081).
- A crate's top-level modules import in one direction (ADR-0081 §5; ADR-0151 §10 for the core
  host), and a Rust source file has at most 3000 production lines.
- A relative link in markdown stays inside the repository: lychee follows `../` above the root,
  where the runner's checkout makes it resolve (ADR-0383 §4).
- `wasm-check` runs the wasm32 tests of each package whose dev-dependencies on wasm32 include
  `wasm-bindgen-test`, and of flui-native's `web_browser`, which it names, and fails a target that
  passes no assertion, except a lib target beside a `wasm32` target; its discovery and its count
  are shell no pull request runs, so a change to them keeps both rules (ADR-0383 §5).
- A derived view skips the rebuild of an equal view, by its `PartialEq` where it has one
  (ADR-0412) and else field by field through `ViewValue` (ADR-0448), so its `build` reads
  nothing but its fields, its state and what the framework tracks. A `PartialEq` that leaves a
  field out, or one over a cell the view shares (`Rc<RefCell<_>>`, `Rc<Cell<_>>`), and a
  `ViewValue` written by hand over such a cell, show stale content; such a view is marked
  `#[view(always_rebuild)]` or reads the value through a signal.
- No process-global state: a `static` or `thread_local!` outside tests is immutable data, a
  private ID counter, or granted by ADR-0097 (or ADR-0419 §3, for `OWNER_VALUES`); one an ADR is to remove is debt with its bullet in
  `docs/gaps.md`.
- A UI runtime path (the drain, a frame, an owner turn, input, settlement, a close, the
  runtime's drop) reaches the development agent only through `ui_runtime::agent_side::AgentSide`,
  and only `AgentWindowSource::dev_agent` names `UiRuntime::dev_agent_window`: a direct call
  links the agent into every release binary, and the `size` job sees it only past 2% (ADR-0402).
- Every OS entry into `flui-native` or a capability crate (an `extern` fn, an Objective-C or COM
  method, an AccessKit handler, a closure handed to the OS) is a constant or one call of
  `flui_foundation::panic::os_entry` (`owner::panic_boundary::os_entry` in `flui-native`), or of
  an adapter of its file that is (ADR-0151 §16).
- A capability crate, outside its tests and `testing` kit, names the window through the seam's
  `WindowRef`, never `PlatformWindow`, and names no contract item outside the seam: each such
  name widens the surface whose stability decides when the contract versions on its own
  (ADR-0153 item 5).
- No new `unsafe impl Send` or `Sync` (ADR-0323 §3), and a `Send` or `Sync` position in the
  facade's API is one of the seven kinds of value ADR-0323 §2 lets cross a thread.
- A Stable crate's public API names an upstream type only as ADR-0089 §2 allows, and the core
  host's public paths name no OS binding, on any target it builds a host for (ADR-0151 §8). A
  change to the facade's surface is read in the code diff: no snapshot lists it.
- A WGSL derivative (`dpdx`, `dpdy`, `fwidth`, an implicit-LOD `textureSample`) is taken in
  uniform control flow, before the first branch on a per-fragment value; a branch on a uniform
  value above one carries a `// wgsl-uniformity: uniform` comment saying why. Native naga
  accepts a shader that breaks this and Tint, in every browser, refuses it.
- Test support is named `testing`; a hand-written `pump`/`advance`/`tick` or a
  `Mock*`/`Fake*`/`Scripted*`/`Recording*`/`Probe*` type in test code lives in a kit (ADR-0243).
- A constructor that can fail is `try_new`, a context is bound as `ctx`, never `cx`, and a
  description type's builder method has the bare name, never `with_` (ADR-0325).
- A production `expect` or `panic!` names its invariant (`BUG: `) or its `try_` twin
  ([`docs/PANIC-POLICY.md`](docs/PANIC-POLICY.md)).
- In `flui-view`'s `element/`, a helper whose body names nothing of the view but its `TypeId`
  takes `CoreState` and the `TypeId`, not `&ElementCore<V, A>`, and a body that runs only after a
  hook panicked is `#[inline(never)]` and `#[cold]` behind `FirstPanic::is_held`: a generic one
  is compiled again for every view type, and the `size` job's `counter_element_bytes` sees it
  only past 2% (ADR-0405).
- In `examples/gallery/coverage.toml` a name under `support` is not a view and `pending` gains
  no name, and a gallery page's stories mount every name its `shows!` lists: the gallery's test
  accepts either list as an account of a name and cannot see what a change added, and the
  compiler holds only that the page's file uses the name (ADR-0409 §3).

## ADR Policy

ADRs (`docs/adr/`) record the cross-crate decisions the code follows, in the MADR shape
[`docs/adr/README.md`](docs/adr/README.md) gives: drivers, every option with its pros and cons,
the decision as a Rust shape, and how compliance is confirmed. A change of decision is a new ADR
with `Supersedes:`, and `Superseded-by:` on the old one; code that disagrees with an accepted ADR
is a defect in one of them. A reversal reaches, in the same PR, every record that still states the
old rule (other ADRs, specs, each `ARCHITECTURE.md`, `docs/`), and a `Proposed` ADR supersedes
nothing until it is accepted. When a topic has gathered several partial supersessions, the next
change to it writes one ADR that states the whole current rule and supersedes the chain.

## Extending FLUI

Adding a render object, widget, text-editing widget, platform capability, crate, official
package or a `material`/`cupertino` example: [`docs/extending.md`](docs/extending.md) has the
steps.

## Definition of Done

New behavior has a test that fails without it, written through the public API from `tests/`. In
`flui-native` the tests of a feature's model and of a platform file's pure part sit beside them as
`pub(crate)` modules and run on the Linux CI host; its `tests/` keeps the conformance table and the
recordings of native traces. Every concrete `RenderBox`/`RenderSliver` has a
`render_object_harness` row. Cases that differ only in input join an existing table test, and a
crate's integration tests are modules of one `tests/main.rs`. Tests are cited by name in docs
and ADRs: `rg` before renaming one. A test reaches its assertion on every path
(`let … else { return }` passes when the thing under test is missing), and a body stubbed so
that it compiles leaves the task open. The regression test of a fix is a test of the crate that
owns the fixed line and reaches it with no layer above it mounted; where no test pinned what the
application saw, a scenario of the widget is added beside it, not instead (ADR-0406 §6).

## Before each push

Run this over your own diff before every push, a review fix included. Each line is a question
with an answer you can point to in the code; the reviewers ask the same ones. Items 10, 13 and 14
are answered by a command: `tools/preflight.sh` (`--since <the head the review read>` for a fix)
prints their report, which goes under `## Preflight` in the pull request with the author's answer
under each line ([testing](docs/testing.md#a-changes-own-lines)).

1. **User code.** List every point where the diff runs code it does not own: a callback, a
   wake, a waker's `clone` or `drop`, the `Drop` of a replaced or captured value, `Into`,
   `Display`, a `tracing` event (a subscriber is user code). At each one, are borrows and locks
   released and the state committed?
2. **A panic at each of those points.** What state is left, which flag stays set, does the next
   operation still work, is the first failure kept when two points panic? A destructor that
   panics while the thread is already unwinding aborts, as in std (ADR-0281): no guard for it.
3. **Accepted work.** Every request, waker, obligation and hold the diff accepts is either
   delivered or refused with a typed error on every exit: success, panic, cancel, owner
   retirement, a full queue.
4. **Asynchronous answers.** An answer is matched to its request by a ticket or generation, not
   by "the current one". Check an answer that arrives late, after a write, or after focus or the
   owner moved.
5. **Identity.** A cache or coalescing key holds everything the result depends on (client, seat,
   document, version), compared by typed ID.
6. **Untrusted input.** Size checked before decoding or copying, how many copies of one payload
   live at once, every queue and cache bounded.
7. **Parity.** Policy (a limit, normalization, a version floor) lives at the seam. If a backend
   holds it, every backend has it, headless included.
8. **Mirrors.** A diff that syncs a second copy of state lists every field of the source and
   every operation that changes it: reorder, removal, hiding, reversed direction, the browser's
   own normalization.
9. **Arithmetic.** No overflow in intermediate values, no non-finite geometry published, units,
   clocks and 0- versus 1-based indexes match.
10. **The test fails without the change.** The changed lines of Rust are broken on purpose and
    some test must notice: the preflight runs cargo-gamma over the change's own lines, in a
    worktree of its own at the commit under review. A mutant that survives, or that no test
    reaches, is a line no test pins: add the test through the public API, or show from the code
    that the mutation changes nothing or the line is built only for another target. The run's
    worktree goes to the review as the workflow's `mutants`, and the report as its `preflight`.
    A fix of a regression is also taken out by hand (a WIP commit, then the fix reverted in the
    working tree) to see its new test fail.
11. **Repository rules.** A generic-return call names its target type, a new `pub` item has a
    production caller or a named follow-up, no requirement or task IDs in code, `docs/gaps.md`
    and `crates/flui-native/platform-parity.toml` updated with a platform change.
12. **A review finding fixes its class.** Apply items 1–3 to every similar point in the PR, not
    only the line the reviewer named.
13. **Replaced forms.** What does the diff replace or reverse? Name the old form and point to zero
    users left, or to the deprecation and its `docs/gaps.md` entry. The preflight lists each
    removed or renamed name a document or a comment still names; a rule changed in prose, a
    field and a variant are searched by their old wording. Does any new line use a form from the
    "Not" column of "Current forms"?
14. **Expectations.** What does the diff change of what the checks compare against: a changed
    `*.stderr`, `*.snap` or protocol schema, a raised perf baseline, fewer tests, a new
    `#[ignore]`, a new `deny.toml` or `typos.toml` value? For each, was the old expectation
    wrong, or is the code? An expectation moved to turn a check green is the defect the check was
    there to find. The preflight lists them, and `## Preflight` says why for each. A change to
    the steps of a job only main runs links a full-lane run of the head that merges
    (`gh workflow run CI --ref <branch>`).

## Before a merge

The author merges a pull request once CI is green, so the author's reading is the only one a
change is sure to get, and it is the one least able to find what is wrong: the list above is
answered by the reasoning that wrote the code. A pull request is merged or reported ready to merge
only after `tools/preflight.sh` and the independent readers below have read the committed `HEAD`
(and again with `--since` after their fixes); a pull request opened earlier opens as a draft or
marks `## Review` as `To follow.` while the read runs. Before the merge, readers that did not
write the change read it to break it, all at once, and a judge decides what the author must
answer:

- **Fresh contexts, one lens each.** Seven subagents or sessions that have seen none of the
  author's conversation read the change in parallel, each through one lens: *records*
  (documents, changelog, replaced forms, the expectations the diff edits, judged on the code),
  *tests* (does each fail without its fix), *obligations* (accepted work, wakes, orders of
  events, attribution), *unwinding* (user code, and a panic at each point and at two),
  *boundaries* (input, identity, arithmetic), *seams* (a rule held by one host, copies of state,
  the order of two steps, targets not built) and *rules* ("Rules a reader holds", "Code for the
  next reader", "Current forms", "Review guidelines", "Definition of Done"). Each gets the diff
  against the merge base and reads the reviewed head from git (`git show`, `git grep`), never a
  working tree the author may still be editing; not the plan, not the PR body, not the author's
  account of why the change is right. One reader
  that covers every kind finds a kind or two per round, so a chain of single reads finds in
  several rounds what the lenses find in one.
- **One job.** A reader assumes the change has a defect of its kinds and looks for the input,
  the order of events or the state that shows it, in the code around the diff as much as in the
  changed lines. It does not fix, does not build, and does not sum up what is good.
- **The preflight is evidence beside them.** Each mutant of item 10 that survived or that no test
  reached goes to the judge as a finding, when the run read the reviewed head (the workflow's
  `mutants`), and the records lens starts from the names and expectations the report lists (its
  `preflight`); the readers look for what a one-line mutation and a search by name cannot show.
- **A finding is a failure scenario**, in the form [`REVIEW.md`](REVIEW.md) asks for: the state,
  the operation, the wrong result, the `file:line`. A reader that finds none names the scenarios
  it tried.
- **A judge merges and verifies.** One more fresh context, on the model of the change's tier (the
  workflow's `tier`: `sonnet` for tests, documents and mechanical changes, `opus` for ordinary
  code, `fable` for public API, an ADR, unsafe code, concurrency or architecture; no reader runs
  above it either), merges the findings that share a cause, opens each cited line and follows its
  scenario, rejects only what a line or a test rules out, and ranks the rest by
  [`REVIEW.md`](REVIEW.md). In Claude Code the workflow `review-before-merge`
  ([`.claude/workflows/`](.claude/workflows/review-before-merge.js)) runs the readers and the
  judge; another runtime starts the same lenses as its own subagents.
- **The author answers each finding** the judge confirms or leaves unaccounted for, and every
  reader's finding when no judge could be started, under `## Review` in the PR body, below the
  line that names the head read: fixed, with its class (item 12), or refuted by the line or the
  test that shows the scenario cannot happen. That it is unlikely is not a refutation. A design
  read's finding fixed in the record changes the decision; one that leaves it standing but names
  a way the code can go wrong also becomes a trap of its task ("Working here"), since the read
  itself is not kept in the repository.
- **A fix is read again, by the lenses that found something.** A change pushed after the review
  gets its preflight again with `--since`, and the lenses whose findings the judge confirmed or
  left unaccounted for, starting from the fix: the workflow's `since`, set to the head the review
  read, and `lenses`, set to the `lenses_with_findings` that read returned. A fix pushed after the
  last read the author runs (a usage limit, a cap on rounds) is read by CodeRabbit: the author
  comments `@coderabbitai review` on the pull request and answers its findings under `## Review`.

The implementer does not review and the reviewer does not implement.

**A design is read before its code.** A pull request that adds or changes a decision (an ADR's
decision or options, a spec's `design.md`) gets the same step with the design lenses (the
workflow's `mode: "design"`), and one that also changes code gets the change read beside it: *alternatives* (options against the drivers, and the defects other
frameworks record for the same behaviour), *ownership* (one owner for each piece of state),
*orders* (how each answer finds what asked for it, and every failure and late arrival), *seams*
(where each policy lives, every host), *records* (the accepted ADRs it contradicts or supersedes)
and *confirmation* (the test or rung that holds each decision, and how the replaced form goes).
The defects a design allows cost the most rounds once they are code. Any other pull request the
`docs` lane takes skips the step; its body says so under `## Review`.

The step never holds a green pull request. A lens that cannot be started (the runtime refuses a
subagent, a usage limit) is named under `## Review` with its reason, the author reads the diff
through it once more from the diff alone, and the next read gives it the whole change (the
workflow's `unread`). When no reader can be started,
the author writes `Independent read unavailable: <reason>` there, reads the diff item by item
through "Before each push", writes the scenarios tried and what each showed, takes CodeRabbit's
review (`@coderabbitai review`) as the second reader, and merges.

## Where to read next

`docs/architecture.md` (the code as it is), `docs/adr/` (the decisions), `docs/testing.md` (test
tiers), `docs/platform-parity.md` and `docs/gaps.md`, [`CONTRIBUTING.md`](CONTRIBUTING.md).

## Review guidelines

Pull request reviewers (Codex, Claude Code Review, the readers and the judge of "Before a merge")
work from this section; [`REVIEW.md`](REVIEW.md) sets severity and scope for Claude Code Review.
Report defects with a concrete failure scenario, and code an experienced Rust developer would be
embarrassed by, with the better shape. What this repository keeps getting wrong:

- a new `pub` item that no production path reaches, unless the PR names the follow-up;
- an edited expectation (a snapshot, a trybuild `*.stderr`, a removed test, a raised baseline)
  the PR body does not justify by saying why the old one was wrong: a snapshot
  regenerated, a test removed or a baseline raised because the check was red;
- a stub in place of the behaviour: an empty body, a default return, a test that returns before
  its assertion;
- a concept added to a file that already holds several, a name that says nothing, a comment
  about the change instead of the code ("Code for the next reader");
- the "Recurring defects" above, checked at each failure point alone, two in competition, and
  the next operation after containment ([matrix](https://github.com/vanyastaff/flui/blob/083b0f75da003030e908d107825e9f4db4e54437/docs/research/signal-unwind-contract.ru.md));
- geometry from a stand-in value (ADR-0054), intrinsics, baselines or hit-testing left at
  defaults;
- a pixel claim whose readback samples don't distinguish fixed from broken; a `wgpu::Instance`
  created apart from its surface;
- a 2D draw path, SDF shader or image filter tested only under axis-aligned uniform scale, uniform
  corners or a 1D single-channel input: check non-axis-aligned and non-uniform-scale transforms
  against damage bounds, four independent elliptical/zero/negative corner radii, negative-lobe
  filter alpha clamping to `0.0..=1.0`, asymmetric 2D four-channel filter inputs, and a `const`
  `size_of` assertion on each modified `#[repr(C)]` GPU struct;
- state owned by the process instead of a UI runtime; event translation tested only
  synthetically;
- shapes transliterated from another framework (Dart-style names, setter/getter pairs);
- a `type` alias for values that are easy to confuse, where a newtype makes the mix-up a type
  error; a `new` returning `Result` or `Option` (that constructor is `try_new`);
- a generic-return call (`.into()`, `.parse()`, `collect()`) whose target type the reader has to
  infer: name it with a turbofish or a typed binding;
- `SAFETY:` comments that restate the operation instead of naming the invariant;
- workflow actions not pinned to a full SHA, cargo without `--locked`, caches saved off `main`;
- an exemption (`deny.toml` skip, `typos.toml` word, `#[expect]`) without its reason;
- a second way to do something that already has one, with the first left undeprecated, or a new
  use of a form from the "Not" column of "Current forms";
- a document that records a change by appending to a record instead of rewriting its rule, or a
  reversal that leaves other records teaching the old rule.

Not a finding: a native or GPU path not yet run on its platform. On a PR `ci.yml` runs Linux only;
the PR body names the platforms the change still needs a run on, and the owner runs them from a
device list.
