# flui-testing Architecture

The workspace's test support, placed above the frame runtime and the widget
catalog (tier K, `order = 6`) so its driver can run the product frame
transaction ([ADR-0083](../../docs/adr/ADR-0083-one-frame-transaction-in-flui-runtime.md) §4).
Its frame driver is `HeadlessHost`, which pumps a
`flui_runtime::ui_runtime::UiRuntime` on a manual clock.

## Invariants

- **Adopted widget clocks have one runtime parent.** Re-adopting the same registry
  is a no-op. A foreign, closed or otherwise refused replacement returns its typed
  admission error and keeps the current driver; outgoing registry custody drops
  after releasing the adoption borrow. The public
  `widget_registry_adoption_preserves_its_driver_on_refusal` observes old and new
  run completion across refusal and corrected adoption (ADR-0191).

- **Application motion preference uses the runtime's publication path.**
  `HeadlessHost::set_motion_override`, the widget harness's matching method and
  the scenario tester's `TestPlatform::set_motion`
  call `UiRuntime::set_motion_override` inside the owner entry. The runtime
  updates presentation clocks and inherited data; the harness owns no second
  policy resolver. Material's `press_highlight_lasts_its_delay_under_reduced_motion`
  and `snack_bar_keeps_its_display_duration_under_reduced_motion` drive real
  mounted timers through this entry and observe both retained duration and expiry.

- **A harness frame is `UiRuntime::pump`.** `host::HeadlessHost::pump` is the
  only way the widget harness (`widgets::lay_out`, `widgets::harness::mount`)
  draws a frame, the mount included: apply commands, begin frame, the
  pipeline, end frame and the text-store commit anchor all run inside the
  UI runtime's transaction. Nothing here re-implements a phase; the tests in
  `tests/runtime_driver.rs` fail against a harness that drives the pipeline
  itself (the root `MediaQuery`, the commit gate, the owner inbox, the
  window's cursor).
- **A headless close is a runner's close.** `HeadlessHost` keeps no window
  apart: a window another one outlives closes through
  `UiRuntime::close_presentation_entered`, which removes it and moves the OS
  focus to a survivor, and the last window stops its presentation and drops
  the UI runtime, as the owner retires a runtime whose last presentation
  closed, so what the runtime held to answer ends as `OwnerRetired`. The host
  keeps the primary window's double readable after it closed; a pump of a
  retired host moves time, the scenario, the writes and the background lanes
  only. `closing_the_focused_window_moves_the_focus_to_a_survivor` and the
  last-window row of `a_read_pending_when_its_runtime_drops_ends_as_owner_retired`
  pin both. The widget harness closes through the same path.
- **A window opened through `Windows` is a window of the host.** The host
  installs one `WindowTable` (ADR-0446) and hands its capability to every
  window it installs, the primary included; `src/host/windows.rs` maps the
  table's calls and keeps no rule of its own. An open waits for the next
  turn's lifecycle settle (`serve_window_requests`), which installs the
  window, with the size of its `NewWindow` and the primary window's platform,
  as another presentation of the host's one UI runtime, not a runtime of its
  own as a runner opens it; the table hears `installed` after the first frame
  that mounted the root, or `Failed(Panicked)` when that frame recovered a
  panic of the root or caught a render object's paint panic (`MountWatch`,
  ADR-0478 §5). A drop's ask joins the queue a widget's
  own close request takes (`CloseReason::Owner`), `close_now` closes past the
  guards, every close of a window reaches `WindowTable::closed`, and a quit
  fails the opens still waiting, and a window still mounting, as `Quitting`
  (closing that window) and refuses new ones with it; an open pending when
  the last window closes fails as `LoopGone`.
  `HeadlessHost::window_at` turns an `OpenWindow`'s address into the window's
  id. `opened_windows` (in `tests/main.rs`) pins each of these.
- **A turn runs a runner's owner-turn steps, not copies of them.** The host
  registers every window with a `flui_runtime::owner_turn::CloseRequestRouter`
  (its close guard, and the application's `CloseRequestHandler` a
  `HeadlessWindow` or `TestWindow` carries where the platform asks before a
  window closes), keeps a quit in a `QuitRequest` and answers a session end
  through a `SessionEnd`, the types a runner's turn uses; the closes the
  window's platform lets the application refuse are `close_vetoes`'. A close a
  widget asks for through its window's handle is queued and carried out at the
  next turn after the router is asked for the reason its asker names
  (`CloseReason::Owner` for `request_close`, `CloseReason::User` for
  `request_user_close`, as a runner's window queue asks); what the guards let through is routed by `settled_steps` and
  carried out contained, the first panic resumed after the rest; a quit asks
  every window through a `QuitConsultation`, which cancels a quit whose
  consultation panicked, and the turn resumes that panic contained like its
  other steps. A close guard that signalled since the last settle (a hold
  released inside a turn) owes the host a turn, so `time_to_next_frame` and
  `pump_until_settled` carry out what it lets through. The session end's
  budget runs on the host's manual clock (`SessionEndHost::clock`), so a slow
  test spends none of it; the vetoes and the session end follow the window
  system the window plays (its platform's, or a browser's page with
  `HeadlessWindow::in_browser`), whatever the build target
  (`a_window_playing_the_browser_ends_its_session_as_a_page`). What the host
  supplies is what a step does to
  its own state (`HeadlessSessionEnd` in `src/host/turn.rs`): the notice
  reaches its one runtime, `Detached` goes through
  `UiRuntime::update_host_lifecycle`, the flush runs the queued writes without
  waiting for a held one, teardown closes every window, a phone's background
  hold lasts until the queued writes end, and a contained panic is raised
  after the session end instead of logged. The rules of
  `close_conformance` (`a_close_handler_is_asked_after_the_guard_and_first_at_a_session_end`,
  `a_session_end_query_reaches_the_subscribers_and_their_block_holds_it`,
  `a_quit_asks_the_handler_for_every_window_and_waits_for_each_record`) and the table
  `a_session_end_writes_before_the_runtime_is_torn_down` fail against the
  guard-only copies this host kept before. A quit the host commits closes
  every window and then writes, as a runner's loop exit tears its runtimes
  down before its flush. A closed window hears no input or fact, and its
  handle answers `Closed`.
- **The built-ins are a runner's built-ins.** Without a registry of the test's
  own, the host composes its registry as a runner does
  (`flui_runtime::capability::BuiltIns::compose`), with scripted providers in
  the window system the primary window plays and the test build's features:
  the clipboard and background lanes, the storage (refused as not registered
  without one), the primary selection only on Linux and never in a page
  (`HeadlessWindow::in_browser`, which a secondary window may not contradict:
  `WindowSystemMismatch`), scripted HTTP only with this crate's
  `http` feature (the facade's `http` forwards it), each UI runtime's image
  cache only with its `images` feature (the facade's `images` forwards it,
  ADR-0387), and the application's
  overrides and plugins a `TestWindow` carries, in the runner's tiers
  (`a_runtime_without_a_primary_selection_answers_not_registered`,
  `a_plugin_the_test_registers_answers_and_an_override_replaces_it`). The
  native-window capability names a type of `flui-app`, above this crate,
  which registers it as a host-specific built-in: a test of a widget that
  reaches `flui::native` runs on `flui_app::testing`.
- **A test answers for the Activity.** `HeadlessWindow::with_activity` and
  `TestWindow::activity` offer the providers a `ScriptedActivity`, which keeps
  the Android host's rules for a request (its bound, its cancellation, an answer
  that outlives the Activity) while the test gives the answers; without one a
  provider refuses, as on every other platform
  (`an_answer_reaches_the_service_at_the_next_turn`,
  `an_answer_that_outlives_its_activity_reaches_the_next_run`).
- **Both hosts keep one table of close rules.** `close_conformance` holds what
  a close, a quit and a session end do to an application whatever host runs it,
  and `the_headless_host_keeps_the_close_rules` here and
  `the_runner_keeps_the_close_rules` in `flui-app` run each rule. What only one
  host can show (its clock, the window system a window plays) stays in that
  host's own tests.
- **A phone's trip is delivered in a phone's order.** The deprecated
  `tester::Tester::background` (the scenario tester has no phone trip yet;
  [gaps](../../docs/gaps.md#accepted-adr-sections-not-built-yet))
  reports focus lost, execution suspended, hidden, then the session's
  `Ending` (the session-ended notice, then the documents' write) with the
  window kept open, as Android's `onPause`/`onStop` and a UIKit scene entering
  the background do (ADR-0350 §2); `Tester::foreground` reports shown, running,
  focused. Only a window that names Android or iOS takes the trip, once
  before each return, so a test reaches no state a phone does not
  (`TestError::NotAPhone`, `InBackground`, `InForeground`); the session end's
  answer comes back to the test. `HeadlessHost::set_window_execution`,
  `notify` and `leave_unshown` are the single entries for execution, system
  notices and a surface that shows nothing. A runner contains and logs a
  panicking session-end subscriber; the host contains it the same way, so
  every step still runs, and then raises it, as it raises a dropped frame.
- **A scale change has one runtime entry.** A window's opening scale is no change: the
  runtime and the surface are built at it. `HeadlessHost::set_scale_factor`
  updates its native-window stand-in and surface dimensions through
  `UiRuntime::apply_window_observation` with a `Metrics` observation, the
  runner's path, so a recording holds the change as a row
  (`a_scale_change_mid_recording_replays_to_the_same_decisions`). The runtime
  owns render/semantics and inherited-data publication; the driver cannot
  mutate its internal source. `a_secondary_window_publishes_its_own_media_query`,
  `rescaling_a_secondary_window_updates_only_its_semantics_bounds` and
  `rescaling_the_primary_window_updates_only_its_semantics_bounds` in
  `tests/window_scale_factor.rs` pin this path.
- **One `ManualClock` drives the UI runtime.** The UI runtime takes it as its
  `ClockSource`, so the frame-time origin, the gesture arena's deadlines and
  each presentation's `FrameClock` read it, and the pump reads a clone of it
  as the frame's timestamp. Time moves only when a caller advances it:
  `HeadlessHost::pump(dt)` before the frame, or a pointer helper's sample
  interval.
- **A contained failure is raised after the pump, and the first one wins.**
  The UI runtime contains a segment panic or pipeline error as a dropped frame
  (ADR-0048) and reports it to the handler `HeadlessHost` installs, with
  text retained verbatim. `pump` raises the first report once the pump has
  returned; when a later panic unwinds out of the same pump, the report is
  raised and the later payload, logged at error level, goes to
  `discard_payload` (ADR-0281 §2). A lifecycle panic the tree recovered from (an
  `ErrorView`) is not raised: its frame completed. A report the UI runtime makes
  between pumps is raised by the next pump before it frames, not erased.
  A render object's paint panic presents its frame with the object's box
  filled (ADR-0478), so the host keeps its report, at most
  `PAINT_PANIC_REPORT_BOUND` of them with a count of the rest, and the next
  `pump` raises the first before it frames unless the test took them with
  `HeadlessHost::take_paint_panics`; the scenario `Tester` raises it at its
  next verb or its end, and `Tester::take_paint_panics` takes them.
  A removed view or render object whose destructor panics once the frame is out
  (ADR-0541 §4) is kept, at most sixteen of them, raised and taken the same way, by
  `take_destructor_panics` of each.
  After any raise, including a pump that unwound past its commit anchor, the
  next pump frames and runs the grants the unwound one queued. Pinned by
  `tests/headless_host.rs`, `host::tests` and the failure tests in
  `tests/runtime_driver.rs`.
- **Presentation completion requires coherent geometry.** A scoped callback
  accepted through `HeadlessHost::post_frame_handle` waits across a failed frame,
  runs after repair and remains consumed if that callback itself unwinds.
  `an_incomplete_frame_retains_callbacks_until_repair_and_recovers_after_their_unwind`
  pins all three boundaries. The scheduler's unscoped host-frame lane remains
  deliverable during a presentation failure; the invocation count in
  `a_contained_frame_failure_stays_authoritative_over_a_later_post_frame_panic`
  proves its unwind competes with the contained failure in the same pump.
- **The UI runtime root is attached once.** The widget harness attaches one
  harness root that builds whatever tree its slot holds; a root swap
  replaces the slot and rebuilds that root, so the UI runtime's root scopes stay
  mounted and a root of the same type updates in place.
- **Input travels the UI runtime's input path.** Pointer events go through
  `UiRuntime::handle_input_addressed` inside the UI runtime's entry; the moves it
  queues are flushed before the helper returns, so a synthetic move is
  observable at once. IME events go the same way, into the presentation's
  own text-input owner.
- **Every frame is a UI runtime's.** `HeadlessHost::pump` is the one frame
  driver: it advances the host's manual clock and runs `UiRuntime::pump`.
  Presentations at independent cadences are separate hosts, each on its own
  clock (ADR-0083 `## Migration`, move 6b);
  `two_presentations_at_independent_scripted_cadences_tick_and_advance_independently` pins
  that pumping one leaves the other's animation where it was.
- **Only `log_capture` crosses the dev cycles.** `flui-widgets` and
  `flui-runtime` name this crate on dev edges while it depends on both, so
  their unit-test builds compile a second copy of themselves. Their unit
  tests use only `log_capture`, which names no type of either crate. The
  compiler does not refuse more: a `flui-widgets` unit test could hand
  `widgets::lay_out` a view (the `View` trait lives in `flui-view`, of which
  there is one copy), and its lookups of the catalog's own inherited views
  (the focus parents `Focus` and `app_root` publish) would then silently miss
  the ones the host installed from the other copy. Review keeps harness tests
  in `tests/`.
- **The UI runtime stays behind its host.** `HeadlessHost::UI runtime` and
  `HeadlessHost::enter` are crate-private, and `LaidOut` and `Harness` hand
  out narrow accessors (the window's cursor, the accessibility action
  listener, the post-frame handle, the scheduler) rather than the UI runtime:
  `flui-runtime` is not an embedder API, and a public path to `UiRuntime` here
  would open the UI runtime's frame entry points (ADR-0083 §2) to every crate
  that tests with this one.
- **An application's test goes through the agent.** `tester::Tester` (`src/tester.rs`,
  deprecated for `scenario::Tester` below)
  holds a `HeadlessHost`, its window's `AgentWindow` and its driver `WindowLease`, and
  nothing else: it finds with `element.locate`, checks with
  `element.actionability` and delivers input with `input.inject`, so it
  hit-tests and walks no tree itself and proves what the driver would. The
  one exception is `Tester::draw_commands`, which reads the scene the
  headless host received, because the agent's protocol carries no drawing;
  it locates through the agent and selects the picture layers whose render
  object `inspect.render_tree` lists under the element. A node an inspection cut
  is inspected a level deep and each child it did not list read from there,
  and the read starts again when a frame submits a scene between those
  reads, unless two in a row find the same render objects. It refuses a
  render object with more children than one inspection lists rather than
  return part of its drawing
  (`draw_commands_read_one_element_and_none_of_its_sibling`,
  `draw_commands_read_a_subtree_past_one_inspection_whole`,
  `draw_commands_refuse_a_render_object_with_more_children_than_one_inspection`).
  Each read first runs the frames due now at zero duration, so its answer comes
  from the tree that work committed. An expectation pumps a frame only while
  `time_to_next_frame` is zero (a scheduled frame or pending work); with
  nothing due now the application is idle and the expectation fails at once,
  so a timer of the application, however close, never elapses inside an
  expectation. Tests: `an_expectation_does_not_fire_a_timer_due_within_a_frame`,
  `an_expectation_does_not_pass_on_the_tree_a_ready_completion_replaced`.
  `flui::testing` re-exports `scenario`, the deprecated `Tester` and
  `find`, the protocol's locator and node types and `rendering`, and none of
  this crate's other harnesses.
- **A test is one `Tester` over a connection.** `scenario::Tester<C>`
  (`src/scenario/`, ADR-0400) holds no host: each verb aimed through the agent is a protocol
  method sent through `Connection::call`, and the connection sets the depth.
  `Headless` (`Headless<Observed>`) is the in-process connection: a `HeadlessHost` with its agent,
  the window's `AgentWindow` and its driver `WindowLease`. A call is answered by an
  owner turn (`HeadlessHost::owner_turn`, `UiRuntime::drain_owner_inbox` and
  no frame) or, when that turn did not answer it, by
  `HeadlessHost::run_until_answered` on the virtual clock and one more owner
  turn, which drains what those frames queued, so a read runs no frame and a
  failure an act causes is the act's
  (`a_read_leaves_the_frame_number_unchanged`). `Find<One>` and `Find<Many>`
  are the protocol's `Locator` with its quantity in the type: a gesture takes
  a `Find<One>` (`scenario_ui`'s `tap_on_many`), and a matcher on a strict
  `Find<One>` lowers to `All([Matches { Count(1) }, Matches { .. }])`, because
  the agent's `Matches` holds when at least one match meets it. Held input is
  the lease's: an act naming a key the lease held as it started neither
  presses nor releases it
  (`a_chord_after_a_gesture_that_left_a_key_down_sends_no_second_press`).
- **A test's end has one owner.** The tester's report, an `Rc` the tester,
  its live `TestError`s and the guards of its running verbs share, holds the
  first failure, the soft failures, whether a call with no answer may have
  run and how many returned errors are alive. `finish` and `Drop` run
  `Connection::finish` with `EndChecks::default()` (settle, audit `EndChecks::RULES`,
  hold the published semantics to a walk of the render tree,
  unmount the root, release the lease, run turns, the `DropLedger`, the list
  of causes left behind, the nodes left in the window's element, render and
  semantics trees and the nodes its pipeline left in its retained scene, the
  last two unread while no frame runs) only when the report
  is not poisoned and the thread
  is not unwinding, and `Drop` only when no returned error is alive: an error
  alive as the tester drops may be travelling to the caller through `?`, and
  a test that calls `finish` says it is done. Otherwise the end checks nothing,
  says why, and releases: through `Connection::finish` with
  `EndChecks::none()`, or on an unwinding thread through the host's own drop.
  `Drop` writes what it found as `tracing` events and to stderr and raises
  nothing; `finish_unchecked` writes the soft failures left unraised the same
  way. A panic of the application's code as the root unmounts (a `Drop` of
  its state) is held while the lease is still released and its turns run;
  the checks after it are not made, what the checks before it found is
  written, and the panic is resumed as the test's failure. A window the
  application closed itself has no agent to answer and no tree to audit: its
  end settles on the host's own list of causes, skips the audit and finds its
  trees empty, so such a test ends with `finish`. Tests:
  `a_caught_panic_then_drop_skips_the_end_checks`,
  `an_error_through_the_question_mark_then_drop_skips_the_end_checks`,
  `an_expected_error_dropped_before_a_leaked_ticker_reports_the_ticker`,
  `a_test_that_ends_holding_a_key_passes_its_end_checks`,
  `a_kept_error_skips_the_end_checks_only_when_the_tester_drops`,
  `finish_unchecked_writes_a_soft_failure_left_unraised`,
  `a_panic_as_the_root_unmounts_still_releases_and_keeps_the_audit`,
  `a_pump_after_the_last_window_closed_runs_no_frame_and_reports_none`,
  `a_test_whose_window_the_application_closed_ends_clean_while_another_stays_open`,
  `work_left_pending_fails_the_settle_of_a_test_whose_window_closed`.
- **A clock the test moves is a bound.** `pump`, `pump_for`, `settle`,
  `try_settle` and `freeze_at` exist on a `Tester<C>` whose target is a
  `VirtualClock` (`flui_protocol::client`), as `Headless` is, so a
  scenario over a generic `Connection`, which a device on the wall's clock
  runs too, that settles or freezes a frame does not compile
  (`scenario_ui`'s `settle_on_a_connection`).
- **A frame is read in process, through types.** `Tester::frame` exists on
  `Tester<Headless<_>>` alone (`src/frame.rs`, ADR-0400 §4), so a scenario
  over a generic `Connection` that reads one does not compile
  (`scenario_ui`'s `frame_on_a_connection`). Lending it is one owner turn
  with no frame. Its reads select render objects by `TypeId` inside
  `PipelineCell::with` and copy an owned value out (`RenderGeometry`, the
  value a `fn(&R) -> T` returns, a `DrawList`, a `LayerOutline`): no borrow
  of a render object leaves the read. A read at an element resolves its
  `Find` through the agent and starts at the render object whose packed id
  is the semantics node's id, so it exists on `Headless<Observed>` alone; a
  read of one names how many it found otherwise
  (`a_typed_read_of_one_names_how_many_it_found`). `Frame::draw_commands`
  selects the scene's pictures by the painter ids of that render object's
  subtree in the pipeline, not through `inspect.render_tree`, so no inspection
  cut bounds it
  (`draw_commands_read_the_elements_painting_and_leave_a_siblings_out`).
- **A capture is the text of each seam of a frame.** `Frame::capture` (`src/frame/capture.rs`,
  ADR-0406 §1, §2) returns a `FrameCapture`: for each `Seam` it holds, the record the crate
  that computes the seam writes (`flui_view::testing::seam::build`,
  `flui_rendering::testing::seam::{configuration, layout, paint, semantics}`, the last only
  while the window's semantics are on, and the scene from the
  sink's `SceneVersion`), all through one writer, `flui_foundation::testing::seam::Record`, and, at
  a window mounted with a renderer (`TestWindow::drawn_by`), what a renderer opened for it records to draw
  the scene and a fingerprint of each row of the image
  it keeps. A
  record says what the frame is, never how it was reached: no id, address or dirty flag,
  a node named by its line, an identity the process minted by the order it
  was met in (`captures_of_two_mounts_of_one_view_are_equal`,
  `a_frame_reached_by_patches_and_the_frame_painted_whole_capture_alike`). `Seam::reads`
  (`src/seam.rs`, below both `frame` and `scenario`, whose `TestError::Stale` carries a
  `Divergences`) is
  the one table of which seam is computed from which, and `FrameCapture::divergence` blames
  a seam whose record differs while every seam it reads is equal, looking through a seam
  either capture lacks to what that seam reads; a planted change holds the table to the code
  (`a_planted_change_moves_its_seam_and_its_readers`). Captures of windows of another size
  or scale are refused, not compared (`captures_of_other_windows_are_not_compared`). A draw
  command prints as its `Debug`, which one build fixes and a toolchain or a field added to
  a command may move, so two captures are compared when one build took both. Off `wasm32` a
  capture is a directory (`src/frame/capture/files.rs`): `header.txt` (the window's size,
  scale and platform convention, whether the application was settled, the journal step the
  capture followed, the frame's number and what the window's renderer answered) and one `<seam>.txt` a
  held seam, which `FrameCapture::write` writes over the capture the directory held (its
  header and the seam files that header lists), refusing a directory with anything else in
  it, and `FrameCapture::try_read` reads back, refusing an entry the header does not list and
  a header in another form than `write` prints (`a_capture_survives_its_text`,
  `a_directory_with_an_unlisted_seam_is_refused`,
  `entries_named_like_a_capture_are_not_taken_for_one`). With `FLUI_TEST_CAPTURE` naming a
  root, the panicking form of every verb writes its step's capture before it raises, through
  `Tester::raise`, to `<root>/<package>/<binary>/<test>/<tester>/<step>/`
  (`src/scenario/capture.rs`), and the diagnosis names it or says why it wrote none
  (`StepCapture`); the connection writes it through its one hook,
  `Connection::write_frame_capture`, which a connection with no frame in process answers
  `NoFrame`; a parted recomputation writes the two captures it took
  (`two_tests_and_two_testers_write_apart`, `every_raising_verb_leaves_a_capture`,
  `a_run_with_no_place_writes_nothing`). Writing a capture runs no owner turn and no code of the
  application's, and runs contained after the failure is built, so a write that panics is the
  outcome `StepCapture::Panicked` (`a_failure_writes_the_frame_as_it_stands`). With
  `FLUI_TEST_CAPTURE_EVERY` set as well, a step that returns writes its capture through
  `Tester::returned`, except inside a `Tester::measure` window, whose last step writes once the
  window closes, its steps' panic included, when it returned and no later step, `connection_mut`
  or `frame` moved the frame after it (`every_returning_verb_leaves_a_capture`,
  `measure_counts_no_capture`, `a_window_writes_only_its_last_returned_step`,
  `a_measure_that_unwinds_closes_its_window`). The
  seams not held yet and what no record holds are in
  [gaps](../../docs/gaps.md#accepted-adr-sections-not-built-yet).
- **A tree is held to the frame its reassemble computes whole.** `Tester::recompute`
  (`src/frame/recompute.rs`, ADR-0406 §3) exists on `Tester<Headless<_>>` alone
  (`scenario_ui`'s `recompute_on_a_connection`). It settles, captures, sends the reassemble a
  hot reload sends (`UiCommandSender::request_reassemble`), settles, captures again and
  compares the two: a seam they part at is `TestError::Stale`, and the window then holds the
  frame computed whole (`a_planted_stale_result_is_named_at_its_seam`). It ends any
  `Settled` the test held. At a window mounted with a renderer the second capture's image is the
  scene drawn whole by a renderer opened for it, so an image kept past its scene parts at `Pixels`
  (`src/host/window_renderer.rs`, `an_image_kept_past_its_scene_is_named_at_the_pixels`), and a
  renderer that gives no image is `TestError::NotDrawn`. A window that would present no frame (hidden) is refused before
  the reassemble is sent, so a refusal leaves the tree as it was
  (`recompute_of_a_hidden_window_is_refused`). The frame the reassemble computes is presented
  in the turn that applies it, and a scenario's window keeps its size and scale, so a
  recomputation that sent its reassemble always has two comparable captures
  (`a_window_the_reassemble_minimizes_presents_the_frame_it_computed`,
  `a_resize_asked_by_the_reassemble_leaves_the_window_compared`).
  With `FLUI_TEST_RECOMPUTE` set to anything but an empty value the end of every headless tester, one with
  no agent too, makes the same comparison after its other reads of the tree and before the unmount, as the
  check `recompute` (`Headless::stale_at_the_end`, `a_stale_result_fails_the_end_of_its_test`).
- **A scenario's window is its `WindowSpec`, and the harness wraps nothing that lays out.**
  `scenario::WindowSpec` is the window's logical size, scale, platform convention and safe area;
  a `TestWindow` holds one and nothing else names them. `TestWindow::headless` is the one place
  a host window is built from a `TestWindow`, for both testers: it opens at the spec's scale
  (`HeadlessWindow::with_scale_factor`, the runtime and the surface built at it, no change
  reported) with the safe area as its insets
  (`a_view_reads_the_window_its_spec_names`, `the_agent_places_the_window_its_spec_names`,
  `a_window_opened_at_a_scale_presents_at_it_from_its_first_frame`). The root gets the
  window's tight constraints (the slot root around it, below, lays out nothing); a test that needs others writes `fixture::Constrain` around its
  view, which gives the child exactly the constraints it names, past the window's included
  (`a_child_under_constrain_is_laid_out_under_the_constraints_it_names`).
  `Tester::attach` (`src/scenario/attach.rs`) takes a window opened elsewhere and holds its
  `Placement` against the spec before the first step (`WindowSpec::differences`): another size,
  scale or safe area, or another platform when the spec names one, is
  `TestError::WindowMismatch` with each fact that differs
  (`a_window_that_is_another_is_refused_by_the_fact_that_differs`). `Tester::attach_any` asks for no
  window in particular: a test of what holds in any window has no spec to differ from, and it may lend its
  connection, `&mut` being one itself, for a few steps between its own calls
  (`a_lent_connection_is_driven_in_any_window`). The tester's end is still the connection's: a driver has
  released its input and goes on (`a_lent_driver_goes_on_after_the_tester`), a headless one
  has closed its window. An expectation holds out as long as the connection says (`Connection::expect_limit`),
  5 s unless it was told otherwise (`an_expectation_waits_as_long_as_the_session_was_told`).
- **A scenario for every target is listed once.** `scenarios!` (`src/scenario/scenarios.rs`,
  a `macro_rules!` that names the testing kit only through `$crate`, so the facade's re-export
  expands alone; the root and the scenarios are named in the invoking module)
  takes the root's constructor, the `WindowSpec` and the scenarios, each a function generic over
  one `C: Connection`. It writes `headless::<scenario>`, a `#[test]` over
  `Tester::mount_in(root(), TestWindow::new(window))` carrying the attributes written before the
  name, and `each`, which visits the list in order for any `C`
  (`each_visits_the_scenarios_in_the_order_listed`, `a_scenarios_test_is_named_after_it`, the
  facade's `each_lists_the_scenarios_in_order`). `flui-driver`'s `tests/device.rs` runs one list
  over its `Driver`, in process and in an application's window under Xvfb; the nightly platform
  lanes run none yet ([gaps](../../docs/gaps.md#accepted-adr-sections-not-built-yet)).
- **An end asks its connection only what it can check.** `Connection::end_checks` names the
  checks a connection can make, every one by default; a `Driver` names none, since a device
  holds no exact frame and reads no ledger, so its test's `finish` releases the held input and
  passes, and a device scenario audits with `Tester::audit`
  (`an_end_is_judged_by_the_checks_its_connection_can_make`).
- **One count of a frame's work.** `HeadlessHost::pump_reported_into`
  (`src/host/frame_report.rs`) is the frame the widget harness's deprecated
  `pump_report` (through `pump_reported`, into a fresh report) and the
  scenario tester's `pump` both run, so a scenario that moves from `lay_out`
  to `Tester::measure` keeps its baseline's frame counters
  (`measure_unobserved_matches_pump_report`); `Frame::report` reads the
  frames of the tester's last move of its clock (`pump`, `pump_for`,
  `freeze_at`) or the frame of its last `replace_root`. A frame and a
  measured window are reported the same way: `WorkTotals`
  (`src/host/work_totals.rs`) reads every running total of the window (build,
  pipeline, probes, shaping, scene) and a report is the difference of two
  readings. `Tester::measure` reads them as its window opens and closes,
  outside the counted window, so `Measured::report` holds every frame its
  steps ran and the hit test of input delivered outside a frame
  (`a_measured_window_reports_the_frames_and_hit_tests_of_its_steps`).
- **A root replacement is a rebuild of a root no read sees.** `Headless`
  attaches a slot root (`src/scenario/root.rs`) around the test's view: a stateful
  view that builds the view its slot holds and forms no render object and no
  semantics node, so every read finds the tree the test mounted. Its state is
  born with the element's rebuild handle, which it gives the slot.
  `Tester::replace_root` (on both depths, as Flutter's `pumpWidget`; a
  device has none) writes the slot and schedules that rebuild, then drops the
  slot's copy of the old view with no borrow of it held and presents the next
  frame, so the runtime's reconciliation keeps an element of the same type
  and key with its state and replaces any other
  (`a_root_of_the_mounted_type_updates_in_place_and_keeps_its_state`,
  `a_root_of_another_type_replaces_the_tree_and_disposes_its_state`,
  `an_unobserved_tester_replaces_its_root`); a panic in that frame unwinds
  under the step's guard, as a pump's does
  (`a_panic_in_the_replacing_frame_is_the_failure_and_poisons_the_tester`).
  The end takes the view out of the slot after the unmount and before it
  reads the ledger (`the_end_lets_go_of_the_view_it_could_replace`).
- **What the platform reports is written through the host's entries.**
  `Tester::platform` (`src/scenario/platform.rs`, on both depths; a device's
  operating system owns these values) lends a `TestPlatform` whose writes,
  each a step of the journal, call `HeadlessHost::set_system_preferences`,
  `set_motion_override`, `set_window_focused` and `set_window_visible`, the
  host's own entries for those reports: the tester resolves no preference
  and keeps no copy of the window's state. A write runs no frame; the
  runtime hears it at once, so a lifecycle listener runs inside the write,
  and the next pump builds what it changed
  (`a_reported_system_preference_reaches_a_reader_at_the_next_pump`,
  `an_applied_motion_policy_reaches_a_reader_at_the_next_pump`,
  `reported_focus_and_visibility_reach_a_lifecycle_listener`). After the end
  a write fails as every step does
  (`a_platform_write_after_the_end_fails_and_names_the_step`). Closing the
  window is not one of them: it retires the runtime the tester runs
  ([gaps](../../docs/gaps.md#accepted-adr-sections-not-built-yet)).
- **`measure`'s window holds no allocation of the tester's.** What it counts
  of the heap is the application's (ADR-0396 §1): a journal step is kept as
  its number, verb and caller in storage sized for the steps the journal
  keeps, and written as a line only when a failure reads it; `Headless`
  reads each frame into a report it keeps and sums an advance's frames in
  place, both made with room for every `RebuildReason`
  (`measure_counts_no_allocation_of_the_testers_own_steps`,
  `a_measured_rebuild_costs_the_tester_what_it_costs_a_bare_host`; the
  target installs the counting allocator). `pump_report` returns a new
  report, whose per-reason list it allocates inside the scenario's window
  when the frame built: a scenario held on it counts that list for each
  such frame, and the same steps under `measure` do not.
- **A gesture is a plan each depth plays.** `scenario::gesture::Gesture`
  builds the protocol's `ActionSequence` and checks it with
  `flui_protocol::input::plan`, the check every player makes; it refuses a
  pointer press it does not release and a release it did not press, and lets
  keys stay down (`a_gesture_refuses_an_unpaired_press_or_release`). On
  `Observed`, `Tester::perform` sends it through the window's driver lease as
  one `input.inject`, and the lease keeps what it leaves held, a key, a
  pointer's position or a gesture under way, for the next step. On `Unobserved` the host plays it as
  host input (below), and a sequence that ends holding input is refused. On
  both a `hold` is a pause on the test's clock
  (`a_gesture_held_past_the_long_press_delay_is_a_long_press_and_one_held_short_is_not`,
  `an_unobserved_gesture_held_past_the_long_press_delay_is_a_long_press`).
  A `Trackpad` is one gesture that ends where its steps end, lowered into the
  pan-zoom and the phased precise scroll a platform reports for one, and a
  `Wheel` names each scroll's unit, precision and phase; both reach the same
  offsets and the same transform on the two depths
  (`a_trackpad_gesture_pans_and_zooms_alike_with_and_without_an_agent`,
  `a_wheel_names_its_precision_and_phase_and_scrolls_alike_with_and_without_an_agent`).
  Their timing differs: through the agent each step is a frame after the one
  before, and with no agent the steps of a tick that lasts no time carry one
  timestamp, so a scenario whose recognizer reads a speed spaces its steps
  with `hold`. The agent's device in the window owns a scroll or trackpad
  gesture under way (ADR-0410): a wheel phase a sequence opens and does not
  close stays under way until a later step closes it or the end of the test
  takes it back (once the root is unmounted, so no widget of the test hears
  that cancel), an `Unobserved` tester refuses the sequence, and the device
  carries one such gesture at a time
  (`the_agents_device_carries_one_scroll_or_trackpad_gesture_at_a_time` in
  `flui-runtime`).
- **A contact held between steps is the lease's, not the test's.**
  `scenario::HeldPointer` (`src/scenario/held_pointer.rs`) is a pointer's name
  and device and nothing else: each verb is one `Tester::perform` of a
  one-source sequence under that name, and the window's driver lease keeps the
  press, the position and the buttons between them, so only `Observed` has
  one. The window reports a pointer once a frame and a step lasts a frame or
  two, so a stroke whose release speed a test reads is one step (`sweep`,
  `flick`), its points a frame apart
  (`a_held_pointer_keeps_its_press_between_steps_and_reports_a_sweep_a_frame_apart`).
- **An action by name and an audit are the protocol's.**
  `Tester::semantics_action`, `set_value` and `command` are `element.perform_action`, which the
  window answers from the actions the element's semantics published
  (`a_semantics_action_reaches_the_handler_an_element_published`) and which fails as
  `TestError::Declined` where the element did not do it, and
  `Tester::audit` and `Settled::audit` are `audit.screen` with the rules the
  test names: the kit judges nothing itself, and a verdict other than a pass
  (a finding, or a rule that did not run) is `TestError::AuditFailed` with
  the report
  (`an_audit_passes_only_a_frame_every_named_rule_ran_on_and_found_nothing_in`).
  An empty list asks every rule the protocol names, so it fails on a window
  that does not run them all. `Tester::audit` judges the frame last
  presented and `Settled::audit` the frame its settle holds still.
- **Larger text is audited by the protocol's own loop.** `Tester::audit_text_scale` runs
  `flui_protocol::client::audit_text_scale` over the test's connection, and `Tester::emulate` is
  `emulation.set_preferences` (ADR-0605), so both mean the same on a device. A scale the window
  did not settle at, or drew no frame at, fails the audit with its reason
  (`a_scale_the_window_was_not_judged_at_is_no_pass`). `TestPlatform::set_system_preferences` is
  the host's own report and stands under what is emulated.
- **A tester with no agent is not a connection.** `Headless<Unobserved>`
  (`Tester::mount_unobserved`) attaches no agent and takes no lease, so it
  implements the sealed `scenario::Target`, which the tester's end and
  diagnosis need, and not `Connection`: a verb aimed through the agent does
  not compile on it. It pumps, measures and reads its frame, and `settle` and
  `freeze_at` wait on the host's own list of causes (`HeadlessHost::unsettled`,
  both halves) through the sealed trait's `settle`, which its end settles
  through too (`an_unobserved_settle_runs_an_animation_to_its_end`); the end
  runs no audit (nothing reads its semantics), unmounts and checks the ledger
  and what was left behind
  (`an_unobserved_end_settles_reads_the_ledger_and_names_what_is_left_behind`).
  Its `perform` goes through the sealed trait's `perform` too: the host plays
  the `HostInput` rows `flui_runtime::input_lowering::host_input` lowers the
  sequence into from its clock now (`HeadlessHost::play`: the clock advanced
  to each row, a platform row dispatched, a frame row pumped), then runs an
  owner turn, as an act on the agent's path ends. The lowering is the one the
  agent's injection plays, so a gesture taps alike on both depths
  (`a_gesture_taps_alike_with_and_without_an_agent`), and the rows, played by the test's own loop on a
  host route the events the agent's injection and the driver's OS lowering
  route for each gesture kind (`flui-driver`'s `gesture_conformance`). The host has no lease and
  the tester keeps no record of held input, so a sequence that ends holding a
  key, a pointer or a scroll or trackpad gesture under way is refused, with the
  error object the agent answers a refusal with
  (`an_unobserved_gesture_left_holding_a_key_is_refused`). Each
  sequence also starts with nothing held, a pointer's position included: a
  pointer that goes down before a move of its own is refused, where the lease
  plays it at the position an earlier step left it. A `Gesture` always moves a
  pointer to its point first, so only a sequence built by hand meets this.
- **A headless root is the root a runner attaches.** `HeadlessHost::attach`
  and `attach_to` pass the view through `flui_widgets::app_root`, the one
  function `flui-app`'s runners call, before the UI runtime adds its scopes,
  so Tab, Shift+Tab and the clipboard chords work headlessly as on screen.
  Tests: `tab_moves_focus_in_a_headless_host_attached_app`.
- **The motion gate samples what paint would show, one sample per pump.**
  `motion::MotionRun` records `PipelineOwner::presented_nodes` after each
  `LaidOut` pump, with the time from the harness's `ManualClock`, so a
  recording holds no wall time and every frame is a `UiRuntime::pump`. A
  finding is charged to the outermost node that shows it
  (`charge_to_outermost`), and an allowlist row that matches nothing fails the
  gate (ADR-0321). Pinned by `tests/motion_gate.rs`.
- **A recording crosses the wire only through mirror types.**
  `flui_protocol::input_recording` declares the rows and header with pinned
  spellings, `flui-runtime` converts `InputRecord` rows to and from them
  (`record_to_wire`, `record_from_wire` in `flui_runtime::__runtime`), and
  `recording` frames them as JSON
  Lines; the vocabulary carries no serde. Unknown fields are skipped, an
  unknown variant (or key, code or action spelling) is
  `RecordingError::UnknownVariant`, never a skipped row. The conversions cannot
  match the `#[non_exhaustive]` vocabulary exhaustively, so the test
  `recording_vocabulary_table` checks `tests/generated/recording_variants.rs`
  against the sources (`FLUI_BLESS=1` regenerates it) and `every_vocabulary_variant_round_trips_through_the_recording_dto`
  needs a sample per entry that survives a write and a read. Text (key text,
  IME strings, assistive values, window titles, device names) is redacted
  unless the header keeps it, and a row that lost text is marked so replay
  refuses it (`an_assistive_set_value_on_a_password_field_records_no_plaintext`).
  The tap only converts rows on the owner thread; a worker thread writes them
  (inline on wasm).
- **Replay validates before it dispatches.** `ReplayableRecording::read`
  reads through the `End` row and refuses a `Gap`, a redacted row or a missing
  end (`a_truncated_recording_dispatches_nothing`) before
  `HeadlessHost::replay` can apply a row; the replay advances the clock to each
  row's arrival, applies preference rows at their positions and returns the
  decisions it made (`a_recording_replays_to_the_decisions_it_recorded`).
- **A headless frame is a delivered `HostInput::Frame`.** `HeadlessHost::pump`
  notes the clock's reading as every window's vsync before it frames, so
  recordings see frames where deadlines fire, and its wake sets the redraw
  flag, as a runner's does, so `pump_until_settled` observes a running
  animation's demand.
- **The host owns one list of what keeps the application from being idle**
  (ADR-0400 §3). `HeadlessHost::unsettled` gathers the runtime's half and the
  host's own: held background work (only the test releases it), runnable work
  (the next turn's) and a parked future (something outside wakes it); a turn
  owed for a close or a quit; a window observation not yet delivered; a
  window's timed frame request at its instant, and the owed surface frame once
  that instant has come; the scenario's next step. A window's observation
  waits for that window's dropped-frame retry, and the application's causes
  for none, by the runtime's one rule (`UiRuntime::list_for_next_turn`), which
  its own half follows too. `time_to_next_frame` is the list's wake, `pump_until_settled`
  settles when it is empty, and a pump that ends while an agent's wait is
  parked (`UiRuntime::awaits_settled_answer`) gathers it once its own steps are
  done (after the owed frames are asked and the observations delivered) and
  hands it to `UiRuntime::answer_settled`, so the agent's settled waits,
  timeouts and idle ends are answered from the list the settle reads, with
  `SettleScope::Complete`; a pump nobody waits on gathers nothing. The host builds its runtime with
  `composes_host_half`, so no wait is answered from the runtime's half alone.
  The pump's own steps and that answer pass unwind into one first-failure
  fold: a contained dropped-frame report is raised first, then the pump's own
  panic, and a later panic of the answer pass is discarded under containment
  (`a_pump_answers_its_settled_waits_behind_the_frame_s_failure`).
  `run_until_answered` runs turns for a parked request on the virtual clock:
  each at the list's wake, a re-armed next-turn cause a frame later, until the
  answer, `limit` of virtual time, nothing left to wake for, or
  `TURNS_AT_ONE_INSTANT` turns without the clock moving
  (`run_until_answered_stops_at_its_limit_and_when_nothing_wakes`,
  `run_until_answered_counts_turns_at_one_instant_only`). What the agent asks
  for itself (a held act's frames, a wait that counts frames) wakes the loop
  and keeps nothing unsettled
  (`an_act_the_agent_holds_asks_for_frames_as_a_wake_not_a_cause`). Tests:
  `tests/settledness.rs` (`the_host_settle_and_wait_settled_agree_on_every_cause`,
  its rows read through a match over every `UnsettledReason`, and every reason
  a row's lists name has rows of its own).

## Mapping decisions

### Registry drivers revoke their frame authority on replacement

A registry `LaidOut::adopt_vsync` adopts is attached as a child of the UI
runtime's own registry, which ticks it each frame and takes its frame requests.
Replacement attaches the new registry before it detaches and drops the old one,
so a refused attachment keeps the current registry and its pending runs. A
standalone old registry remains manually drivable; its observer clones cannot
wake the runtime that replaced it.

`starting_an_idle_bound_controller_requests_its_first_frame`,
`adopting_a_registry_revokes_the_previous_driver_binding` and
`widget_registry_adoption_preserves_its_driver_on_refusal` exercise public
handles in `tests/controller_restart.rs`.

### Unique accessibility queries materialize only failure diagnostics

`A11yTree::find` and `find_by_label` inspect their matching iterator directly.
One matching node returns without collecting a temporary node vector. A second
match establishes ambiguity, but the iterator is then exhausted to preserve
every matching description in tree order. Missing subjects retain the complete
reachable-tree diagnostic.
`unique_queries_preserve_subjects_and_complete_failure_diagnostics` in
`tests/a11y_query.rs` covers both selectors, unique and missing
subjects, and three distinguishable duplicates emitted in a different order.

These queries inspect the raw root-reachable AccessKit update; they do not
implement an OS adapter's hidden-node and transparent-container filters. The
development agent's wire projection performs the shared consumer filtering
under ADR-0095. Keeping the distinction explicit avoids treating a raw payload
query as proof that a screen reader can reach the subject.

### The harness pumps the UI runtime

The harness calls `HeadlessHost::pump(dt)`, which
advances the manual clock and runs `UiRuntime::pump`, the one frame
transaction every runner drives. `lay_out`'s mount is a frame:
post-frame callbacks registered in `init_state` run at its
end.

Two behaviors follow from the UI runtime, not from the harness. The UI runtime's
`Vsync` registry ticks with the pipeline, after the frame's tasks
(recorded in `flui-runtime`'s `ARCHITECTURE.md`,
"`Vsync` ticks with the pipeline, after the frame's tasks"); a caller's own registry passed to `lay_out_animated` is ticked
in the same phase at the same time. And the UI runtime coalesces pointer moves
until the next frame; the harness flushes the queue after each event, through
the same dispatch code the frame would run, so a test observes a move
immediately.

The host stands in for the raster side's motion tracks (ADR-0439): the sink keeps the cadence
the presented frame stated (`HeadlessSink::cadence`), and after each pump, once the tick of that
cadence at the clock's reading reaches the frame's `tracks_settle_at`, the host hands that tick
to `UiRuntime::settle_tracks` for every open window, once per scene version, as a raster host
hands on its executor's report. `Frame::shown_at` is that tick, and `Frame::transforms` reads
each tracked layer at it.

### Logical render roots follow reconciliation

`LaidOut::root`, `current_root` and render-type traversal resolve the caller's
live render subtree after every frame. A composition root remains mounted while
its child changes render type or a contained build failure installs an error
view; a cached render ID would then point at the detached child. The
`logical_render_root_tracks_replacement_and_build_recovery` in
`tests/runtime_driver.rs` checks healthy replacement, the rendered error
slot and recovery through the root's own rebuild handle.

### The conformance kit drops caught opaque panic payloads

`Case::run` borrows its fixture and converts a caught panic into a named
`CaseFailure`. After extracting string diagnostics, it drops the opaque
payload (ADR-0281). `kit_drops_opaque_failure_payloads_and_continues`
in `tests/text_store_kit.rs` injects two independent aggregate payloads through
public fixture reset, checks both named failures and that their destructors
ran, then runs the kit successfully again.

The kit's deliberately panicking-grant case also confirms that the supplied
grant actually ran. A store panic before invocation is reported through the
outer case boundary. The
`a_store_failure_before_the_grant_is_reported_and_next_grant_progresses` row
exercises that distinction and then issues a successful grant on the same
consumer store. Store ownership remains with the fixture in these regressions;
normal arbitrary store destructor behavior is governed by Rust's unwind rules.

### A reused signal probe follows its current mount

Each build refreshes the probe's observed signal and reactive graph together.
A sequential remount creates a new signal, so retaining the first pair would
read a released slot while the new mount remained live. Old graph retirement
occurs outside the observation cell's borrow.
`a_signal_probe_reads_and_writes_its_current_mount_after_remount` in
`tests/runtime_driver.rs` writes through actual pointer callbacks before
and after remount, and reads the new initial value between them.

### The gesture-alternatives check mounts afresh for every path

`assert_gesture_alternatives` builds a new copy of its subject for each path,
so one path's effect cannot be read as another's, and compares each path's
model with a reference path: the gesture for the first command, assistive
technology's custom action for the rest. A path that leaves the model
unchanged fails even when it matches, so a broken widget cannot pass by doing
nothing on every path. It reads the menu's items from the semantics tree, not
from the presenter, so a presenter whose items assistive technology cannot
reach fails; it never hovers, so what it reaches is reachable without hover.
`the_check_passes_a_conforming_row_and_names_each_broken_path` pins a
gesture with an effect of its own, an unanswered intent and a silent menu.
