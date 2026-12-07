### Added

- `flui_protocol::client::Connection`, the one surface a test drives a window through: a typed
  `call` of a window method, `wait`, `perform`, `now` (a `ClockReading`) and `finish`, failing
  with `CallError`, whose `Unanswered { may_have_run, released }` says whether the call may have
  run and whether the agent released its input. A connection drives one window: a call whose
  parameters name no window is sent to it, one naming another is refused `invalid_argument`. A
  read runs no frame; an act or a wait may run frames and move the clock.
  `flui_driver::Driver` implements it over the window that had content when it was first used;
  once that window closes every operation answers `gone`, and the end counts a closed window as
  holding no input.
- `flui_protocol::report`: `Report`, `Check`, `Outcome`, `VERDICT_LINE` and `verdict_exit_code`,
  with `CheckFailure` for any error a check's attempt fails with, `Report::run`, `UnpassedCheck`
  (a check that failed or could not be made) and the report's JSON form as its `Serialize`.
- `flui_protocol::input::plan`, an action sequence planned into timed input (`TimedInput`), which
  the driver's OS lane and the app's agent play.
- `ActionSequence::plays_within`: a sequence's span and a frame (`input::STEP`) for each tick,
  what an injection's reply is bounded by past the agent's own timeout.
- `GestureOptions::named_timeout_ms`, an act's named timeout bounded at a day.
- `flui_driver::Awaited` on `Error::Timeout`: whether the app's agent or a tool on the host did
  not answer. Only the agent's becomes `CallError::Unanswered`; a hung host tool is
  `CallError::Failed` with its message.
- `Launch::frame_period`: how far each frame moves a headless app's virtual clock, 16 ms unless
  named, so a test can stand for a window that presents more slowly.
- `ScriptedLane::hanging_sends`, a scripted lane whose every send times out.
- Protocol 0.32: `Locator::root`; `Expectation::Visible` and `Expectation::Description`; an
  `UnsettledCause` names its `window`, `owner`, `site` and what clears it (`ClearedBy`, a required
  field), with the reasons `ticker`, `background`, `owed_turn`, `window_observation`,
  `frame_request`, `scenario_step`, `surface_frame` and `platform_reply`; a `WaitOutcome` says how
  it ended (`end`: `WaitEnd::{Satisfied, Unsatisfied, Idle}`) and carries its `scope`
  (`SettleScope`); a `Placement` names its `platform` and
  `safe_area`; the `virtual` pointer device, which an agent's hello lists among the
  `capabilities.pointers` its injection delivers; `AuditRule::TextContrast`;
  `LogicalRect::approx_eq`; the method `element.scroll_until`.
- `Driver::run_scenario(&mut report, name, scenario)`.
- `flui_testing::scenario` (`flui::testing::scenario`): `Tester<C>` over the
  in-process `Headless` connection (ADR-0400). Its finders are `Find<One>` and `Find<Many>`, so a
  gesture aimed at many elements does not compile. Its matchers are data that `Tester::expect`
  waits on. A read runs no frame, and an act ends with an owner turn that drains what its frames
  queued. Each verb has a `try_` twin returning a `TestError` with its `Diagnosis`. The end of a
  test (`finish`, `try_finish`, or `Drop`, which only reports) settles, failing when the window is
  still busy at the limit and naming each cause still listed, audits unnamed elements,
  unmounts the root, releases held input and checks the `DropLedger` and that no timer, ticker or
  background work was left behind. It skips those checks, and says why, while a failure is on its
  way to the caller.
- Constructors for the gesture parameters of `flui-protocol` (`LongPressParams::new`,
  `DragParams::new`, `SwipeParams::new`, `ScrollIntoViewParams::new`, `TypeTextParams::new`,
  `PressKeysParams::new`).
- **Typed frame reads in process** (`flui-testing`, `flui::testing::frame`; ADR-0400 §4):
  `Tester::frame` on a `Tester<Headless<_>>` lends a `Frame`, whose reads copy owned values out of
  the frame the window presented last: `only::<R>` and `render_all::<R>` for the render objects of
  a type (`RenderGeometry`: size, sliver geometry, offset and the transform into the window),
  `geometry::<R>`, `read::<R, T>` and `draw_commands` at the element a `Find` names, `draw_list`,
  `layers` (`LayerOutline`) and `report`, the `FrameReport` of the tester's last move of its
  clock (`pump`, `pump_for`, `freeze_at`), and `element_count` and `render_object_count`, every
  element and render object of the window, the ones above the mounted view included, as Flutter's
  `tester.allElements` and `tester.allRenderObjects` count them. A scenario over a generic
  `Connection` that calls `frame` does not compile. A read of one render object fails with
  `TestError::RenderObjectCount` when it finds another number, and a read at an element no render
  object forms with `TestError::NoRenderObject`.
- **Gestures** (`flui-testing`, `flui::testing::scenario::gesture`; ADR-0400 §2): `Gesture`,
  `Pointer` and `Keys` build the protocol's `ActionSequence` for several pointers, keys and text,
  with a press held for a stated time (`Pointer::hold`); `try_build` refuses a press the gesture
  leaves down or a release it did not press (`GestureError`). `Tester::perform` and
  `try_perform` send it through the window's input lease. `gesture::tap_at(point)` is the
  sequence of one touch tap at a point no element names, Flutter's `WidgetTester.tapAt`:
  `t.perform(&tap_at(point))`.
- **A tester with no agent** (`flui-testing`; ADR-0400 §1): `Tester::mount_unobserved` mounts a
  view on a `Headless<Unobserved>` target, which attaches no development agent; it pumps on
  the virtual clock, settles (`settle`, `freeze_at`) on the host's own list of causes, reads its
  frame, performs a `Gesture` as built (`Tester::perform`, `try_perform`) as host input on its
  clock, and ends by settling, unmounting and checking what was left behind. With no input lease
  to keep it, a gesture that ends holding a key or a pointer is refused (`TestError::Agent`,
  `invalid_argument`) and nothing of it plays; each gesture starts with nothing held, so a pointer
  that goes down before a move of its own in a sequence built by hand is refused too.
  `Tester::measure` measures the steps it runs with
  `flui_testing::perf::measure`, and counts each frame's work as the widget harness's `pump_report`
  does, none of the tester's own steps: its journal and frame reports allocate nothing inside the
  window. It returns a `Cost`, which the facade exports as `flui::testing::Cost`.
- `flui_runtime::input_lowering`: `host_input(sequence, start)` lowers an `ActionSequence` into
  `TimedHostInput` rows of `HostInput` with the lowering the development agent's injection plays:
  each input as `HostInput::Platform` at its instant, a `HostInput::Frame` at the end of each
  tick, the agent's pointer ids and device. It fails with `LoweringError`, which refuses what the
  agent refuses and a sequence that ends holding input; `LoweringError::into_error` gives the
  error object the agent answers it with.
- `flui_testing::scenario::WindowSpec` (`flui::testing::scenario::WindowSpec`), the window a
  scenario fixes (ADR-0400 §1): a logical size (`WindowSpec::new(width, height)`), a scale factor
  (`scale`), a platform convention (`platform`) and a safe area (`safe_area`, or `try_safe_area`
  for edges that may not be one). `WindowSpec::default()` is 800 by 600 at scale 1; `phone()` is
  the iPhone 15's 393 by 852 at 3 and `desktop()` the MacBook Air (M1, 2020)'s default 1440 by
  900 at 2, neither with a platform convention or a safe area. A headless tester opens its window
  at the spec's scale, and the application reads the safe area as its `MediaQuery`'s view padding.
- `flui_testing::fixture::Constrain` (`flui::testing::fixture`), a view a test writes around what
  it lays out so its child gets the box constraints it names (`Constrain::tight(size)`,
  `Constrain::loose(size)`, `Constrain::new(constraints)`), even past the window's.
- `BuildOwner::last_frame_build_report_into` (`flui-view`) writes the last frame's
  `FrameBuildReport` over a caller's report, reusing its storage, so a harness that reads every
  frame asks nothing of the heap for it.
- `HeadlessWindow::with_scale_factor` opens a headless window at a scale factor, its surface at
  the logical size at that scale.
- `flui_testing::scenarios!` (`flui::testing::scenarios!`; ADR-0400 §1) lists a crate's scenarios
  for every target once: `scenarios! { root: counter, window: WindowSpec::phone(), [increments,
  …] }`, each scenario a `fn name<C: Connection>(t: &mut Tester<C>)`. It writes a headless
  `#[test]` of each, `headless::<scenario>`, over `Tester::mount_in(counter(),
  TestWindow::new(window))` with the attributes written before the name, and `pub fn each<C:
  Connection>`, which visits the scenarios by name, in order, over any connection.
  `flui_testing::scenario::Connection` re-exports the protocol's `Connection`, so a facade user
  can write the bound.
- `Tester::replace_root` (`flui-testing`, `flui::testing::scenario`; ADR-0400 §4) on a
  `Tester<Headless<_>>`, with or without an agent, replaces the view the test mounted and
  presents the next frame, which `Frame::report` reads, as Flutter's `WidgetTester.pumpWidget`
  does: a view of the mounted type and key updates in place and keeps its state, any other
  replaces the tree and disposes the old state. A scenario over a generic `Connection` cannot
  call it, as a device cannot replace a running application's root.
- `Tester::platform` (`flui-testing`, `flui::testing::scenario`; ADR-0400 §4) on a
  `Tester<Headless<_>>`, with or without an agent, lends a `TestPlatform` that writes what the
  window's platform reports, as Flutter's `tester.platformDispatcher` test values do:
  `set_system_preferences`, `set_motion` (the application's `MotionOverride`),
  `set_window_focused` and `set_window_visible`. Each write is a step of the tester's journal and
  runs no frame: a lifecycle listener hears it at once, and the next `pump` builds what it
  changed. A scenario over a generic `Connection` cannot call it, as a device's operating system
  owns these values.
- Protocol 0.37: `Node::level`, a heading's outline level (1 for the topmost), which the app's
  agent reads from the node's semantics, and the UI Automation and AT-SPI lanes of `flui-driver`
  from the OS (`HeadingLevel`, or UI Automation's `Level` on a heading; the `level` attribute);
  the action `ActionName::ShowContextMenu` (`show_context_menu`), which the app's agent lists on
  a node that offers a context menu, a long press among them, and performs through
  `semantics.act`.
- `flui_view::testing::Recorder<V>` (`flui-view`, behind `testing`): a stateful view that builds
  `V` as its only child and records its element's lifecycle calls (`Record`: state created,
  dependencies changed, view updated, built, deactivated, activated, disposed) into a
  `Recording` the test keeps, and runs the test's `on_create_state`, `on_dependencies_changed`
  and `on_build` hooks with each call's context. A test reads a `BuildContext` inside a build
  through it instead of a hand-written probe view.
- `FrameRun::paint` and `flui_rendering::testing::FramePaint` (`flui-rendering`, behind
  `testing`): what a render-object frame painted, `opacities()` (every opacity layer's alpha in
  pre-order) and `pictures()` (how many picture layers); `flui_layer::testing::inspect::opacity_alphas`
  and `picture_count`, the walkers it reads through.
- `flui_testing::scenario::tree` (`flui::testing::scenario::tree`): `children_of(tree, id)`, the
  children of one node of a semantics tree `Tester::snapshot` returned (`None` when no node is
  `id`), and `nodes_below_window(tree)`, every node below the window's root in tree order, each
  before its children. A located `Node` carries no children, so a test that says what a node
  holds, or that a view forms exactly the nodes it names, reads the snapshot through these.
- `Settled::is_ticking` (`flui-testing`, `flui::testing::scenario`): whether a ticker runs at the
  frame held, a cause of `UnsettledReason::Ticker` among `running`. A running animation
  controller in a shown window with frames on reads true; one stopped while it stays registered
  with the window reads false, as does a running one in a hidden window or under a paused motion
  clock, as neither names a cause. `t.freeze_at(Duration::ZERO).is_ticking()` reads it at the current
  instant and runs no frame.
- `WidgetsLocalizations::delete_button_tooltip` (`flui-widgets`), a required method: the
  tooltip and accessible name of a button that deletes the item it sits in, "Delete" in
  `DefaultWidgetsLocalizations` (Flutter 3.50.1's `MaterialLocalizations.deleteButtonTooltip`).
  An implementor of the trait adds it.
- `WidgetsLocalizations::select_row_label(row)` (`flui-widgets`), a required method: the name of
  the checkbox that selects data row `row` (1-based) of a table, "Select row 2" in
  `DefaultWidgetsLocalizations`. Flutter 3.50.1 has no such string. An implementor of the trait
  adds it.
- `SemanticsRegion::hit_rects` (`flui-semantics`), and the `hit_rects` a region node is built
  with: where a pointer reaches a region when that is less than its rect. That is the glyph boxes
  of a link that wraps, one per line, or none for a run with no glyphs, which no pointer reaches.
  A paragraph's link and text regions fill them. The agent's actionability check reads them,
  and nothing is published. (`BREAKING` for code that builds a `SemanticsRegion` with a struct
  literal: name the field, `None` for a region reached anywhere in its rect, or start from
  `SemanticsRegion::new`.)

### Changed

- `WidgetsLocalizations` gains the required method `delete_button_tooltip` (`BREAKING` for an
  implementor outside the framework, which adds it; `DefaultWidgetsLocalizations` returns
  "Delete").
- Protocol 0.32 is breaking (`BREAKING`: `UnsettledCause.cleared_by` and `WaitOutcome.end` are
  required, `WaitOutcome.satisfied` is removed): an app speaking 0.32 refuses older clients, an
  older `flui-driver` or CLI among them, with `version`.
- Protocol 0.37 is additive: an older client reads its replies, dropping `level` and the
  `show_context_menu` action.
- The app's agent reports `Node::selected` on any node whose semantics carry a selected state,
  whatever its role, as Flutter's `SemanticsFlag.isSelected` has no role; before, only on a node
  UI Automation offers as `SelectionItem`. `normalized_outline` keeps a selection only on those
  roles (radio button, tab, list item, tree item, grid cell), which UI Automation reads, so the
  in-process and OS outlines of one state stay equal.
- Every gesture method (`element.tap`, `element.drag_to`, … `element.type_text`) is a window
  method of the agent's in the method table. A gesture an agent lists in its hello goes to that
  agent, unless the call or the session asks for the `os` path; the driver composes the others,
  from the agent's methods and, on the `os` path, its lane.
- A composed gesture's act timeout is bounded at a day, as the window's hold is.
- An injection's reply is bounded by `ActionSequence::plays_within`, a frame a tick on top of
  its span, so a long run of ticks that name no duration is no longer answered `timeout` while it
  plays.
- `Driver::capabilities().pointers` lists what the agent's hello says its injection delivers;
  for an agent older than 0.32, which lists none, a mouse, a touch contact and a pen.
- `Addressed` has a required `address(window)`, which names a window where the parameters name
  none.
- The driver's OS lane plays `input::plan` and refuses, before any event, what the plan refuses:
  more than 32 sources, more than 4096 ticks, two sources of one name, a point more than 1e9
  logical pixels from the origin or not finite, a pressure outside `0..=1`, a delta or angle not
  finite, a pinch's scale not finite or not above zero, and a sequence that plays longer than ten
  minutes, a step for each move that names no duration included. It now also refuses a scroll by
  lines (`os_line_scroll`), which no lane can size, and a virtual pointer. These refusals, and
  the refusal of a pointer's cancel and a trackpad gesture, come before the desktop is locked or
  the window located.
- `UnsettledCause::new(reason)` is `UnsettledCause::new(reason, cleared_by)`, and
  `UnsettledCause` is no longer `Copy`.
- `Error::Timeout` carries `awaited`.
- A trace replays only against the protocol it was recorded at: `trace::replay` refuses another
  with `Error::Version` before any command.
- `window.placement` answers the window's platform convention and its safe area.
- An act of the development agent leaves a key its input lease held as the act started as it
  was: a chord naming it sends no second press and no release. `flui_testing::tester::Tester`'s
  `press_keys` is now that act, and the tester keeps no record of held keys of its own.
- The book's tutorial chapters, the testing cookbook page and the `Tester` row of the Flutter
  mapping teach `flui::testing::scenario::Tester`: `find` builds a `Find` that names one element,
  and `t.expect(&find, exists())` takes a matcher.
- A project `flui create` makes from the counter template lists its scenarios with
  `flui::testing::scenarios!`: `counter_increments` and `counter_content_is_centred` are
  functions over any `Connection`, run as the headless tests `tests::headless::<scenario>` in a
  480 by 320 window, and `each_app_owns_its_state`, which mounts two testers, stays a `#[test]`.
- `TestWindow::new(width, height)` is `TestWindow::new(spec)`, a window built to a `WindowSpec`:
  `TestWindow::new(WindowSpec::new(480, 320))`. The deprecated `flui_testing::tester::Tester`
  builds its window from the spec too.
- `SemanticsNode::with_region_id(id)` (`flui-semantics`) is `with_region(id, host, hit_rects)`:
  a region node names the render object that authored it and where a pointer reaches it
  (`BREAKING` for code that builds a semantics tree by hand).
- `SemanticsNode::set_rect` (`flui-semantics`) also sets the node's reveal rect, which
  `set_reveal_rect` called after it replaces. Before, a reveal rect set first survived a later
  `set_rect`. A hand-built node that sets both sets its rect first.

### Deprecated

- `flui_testing::tester::{Tester, Expectation, TestError}` and the `Locator`-returning functions
  of `flui_testing::find`, also re-exported at `flui::testing`'s root: use
  `flui_testing::scenario`.
- `LaidOut::find_by_render_type`, `try_find_by_render_type` and `find_all_by_render_type`, which
  select render objects by their type's name: use `Tester::frame` and `Frame::only::<R>`,
  `Frame::render_all::<R>` or `Frame::geometry::<R>` (`flui_testing::frame`).
- `LaidOut::pump_report`: use `Frame::report` after `Tester::pump`, or `Tester::measure` for the
  steps it runs, which count each frame as it does.

### Removed

- `WaitOutcome::satisfied`: a wait's answer says how it ended in `end` (`WaitEnd`).
- `flui_driver::report` and the driver's re-exports of `Report`, `Check`, `Outcome` and
  `Verdict`: they are `flui_protocol::report` and `flui_protocol::verdict::Verdict`.
- `flui_driver::steps::{STEP, MAX_STEPS}`: they are `flui_protocol::input::{STEP, MAX_STEPS}`.
- `Report::to_json` (serialize the report) and `Report::run_scenario` (use
  `Driver::run_scenario`).
- `TestWindow::platform`: name the platform in the window's spec (`WindowSpec::platform`).
- `LaidOut::element_node_count`: count a window's elements with `Frame::element_count`.
- `ElementBuildContext` with its builder `ElementBuildContextBuilder` (`flui-view`), the context
  a test built for a mounted element outside `BuildOwner::build_scope`: it recorded dependencies
  the production context never records, and through its `tree` and `build_owner` build code held
  the element tree's and the build owner's shared handles, so it could keep one's guard across a
  call that takes the other. Read the context inside a build, with
  `flui_view::testing::Recorder` and its `on_build` hook.
- `FrameRun::opacity_alpha` and `FrameRun::has_picture_layer`: use `FrameRun::paint` and its
  `opacities` and `pictures`; `flui_layer::testing::inspect::first_opacity_alpha` and
  `has_picture_layer` (and their `flui_rendering::testing::inspect` re-exports): use
  `opacity_alphas` and `picture_count`.

### Fixed

- `Scrollbar` repaints when the ambient text direction changes, so its thumb moves to the other
  edge even when nothing rebuilds the bar's own view.

- A screen reader can activate a `CupertinoTabBar` item: the item row is a tab list and each item
  a tab carrying its selection, whose activation (AccessKit's click, sent for UI Automation's
  `Select`) runs `on_tap`. Before, an item had a selected state and no role, and AccessKit offers
  no action on such a node, so no assistive technology and no `semantics.act` could tap it.
- A material chip's delete button has a name: the localized tooltip text,
  `WidgetsLocalizations::delete_button_tooltip` of the ambient `Localizations` ("Delete" in
  English), as Flutter 3.50.1 names it by `MaterialLocalizations.deleteButtonTooltip`. Before,
  every `Chip` and `FilterChip` with `on_deleted` had an unnamed button no reader could announce.
- A material `BackButton` has a name: the ambient `WidgetsLocalizations::back_button_label`
  ("Back" in English), the string Flutter 3.50.1's `BackButton` shows as its tooltip
  (`MaterialLocalizations.backButtonTooltip`). Before, every app bar that implied a back button
  showed a reader an unnamed button.
- A `DataTable`'s checkboxes have names, where Flutter 3.50.1 leaves them unnamed: the heading's
  is the ambient `select_all_button_label` ("Select all"), each data row's is
  `select_row_label` with its place below the heading ("Select row 1").
- An agent's tap, click or long press on a link of a paragraph reaches it, through the input
  injection and the semantic path alike. That includes a link after wrapped text, a link that wraps
  itself, and a link beside a textless span's label, which no pointer reaches. A link a window shows
  only between its lines is not visible, since no pointer reaches it there.
  The actionability check maps the render object a hit-test reaches to the region it
  authored under the point, on the region's glyph boxes, in front of its own node, and a pointer
  aimed at a link that wraps lands on its first glyph box. Before, a paragraph's link regions were
  never the node a pointer reached, so `Tester::tap` on a link and every gesture of
  `semantics.act` at one failed with "the hit-test reaches - window".
