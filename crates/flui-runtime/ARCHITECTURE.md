# flui-runtime Architecture

The frame runtime of [ADR-0083](../../docs/adr/ADR-0083-one-frame-transaction-in-flui-runtime.md) §1: the
UI runtime (`ui_runtime::UiRuntime`) and the per-presentation frame machinery it
drives, placed below the hosts (`flui-app`'s runners, platform wiring, raster
host and UI runtime dispatch layer) and above the widget spine. It arrived in
steps; the ADR's `## Migration` section lists them, and what is still to move
(the UI runtime-neutral owner host and typed operation application). Native-window
demultiplexing and the platform/raster tails of an owner turn remain in the
host.

## Invariants

- **A pump owns its selected timestamp.** The host clock is read once. Every
  controller in a presentation's parent and child registries samples that
  timestamp through the presentation motion clock, even if the host clock
  advances during the pump or an earlier animation callback.
  `one_pump_shares_its_selected_time_across_parent_and_child` uses the public
  runtime pump and distinguishes its selected time from later host readings.

- **Motion follows one host observation.** Presentation clocks resolve the
  runtime's application override against accepted `SystemPreferences` before
  publication callbacks. Both current and later presentations inherit it.
  Normal runs use the duration-scale timeline and settle under Reduce; Preserve
  keeps authored timing. Changed motion wakes parked work, while duplicate host
  observations do not republish inherited data (ADR-0195).
  `system_motion_change_reaches_media_query_and_the_clock` exercises actual
  frame sampling, inherited publication and late presentation seeds.

- **A window reads its user's preferences through what is emulated in it.** `presentation::emulated`
  holds a text scale, a brightness, a motion preference and a contrast over the host's, and nothing of
  the host's is saved: the end takes the value away, and the window reads the latest report
  ([ADR-0605](../../docs/adr/ADR-0605-a-client-emulates-the-users-preferences-as-a-hold-of-its-window.md) §1).
  `effective_sizing` alone decides how a window sizes its text (the emulated scale, else the installed
  `TextSizingSource`, else the reported scale), for a report, a set and a source installed or withdrawn;
  the application's motion policy stands over all of them.
  `an_emulated_scale_stands_over_an_installed_source` and
  `the_window_reads_its_hosts_latest_report_once_its_lease_ends`.

- **Sampling failure preserves independent progress.** Each presentation owns
  its sampling provenance, first failure and independent publication blocker
  ([ADR-0199](../../docs/adr/ADR-0199-presentation-sampling-recovery.md)). All
  presentations sample before any builds. Fresh admission polls the frame clock
  once before diagnostics. Delivery-only failure preserves committed samples
  and can continue; computation or unknown failure rejects an admitted fresh
  or retained attempt. Independent controllers, input deadlines and sibling
  presentations still progress. In `tests/contracts/frame_clock.rs`,
  `healthy_sampling_builds_and_completes`,
  `value_delivery_failure_keeps_healthy_frame_work`,
  `curve_computation_preserves_healthy_work`,
  `delivery_then_computation_rejects_the_frame` and their siblings
  distinguish displayed values, build, completion, addressed reports and the
  next healthy operation.

- **Scheduling reads invoke no foreign code.** Host wake and pending
  getters read committed deadline snapshots. Guard-free owner execution refreshes
  changed observations; scheduling reports wait until runtime checkout returns.
  Explicit deadline update authority commits each revision before waking.
  A failed pure query receives one automatic probe after 100 ms, then parks;
  an unknown poll cannot automatically replay the same revision. Healthy earlier
  deadlines remain eligible. `tests/contracts/owner_sampling.rs` exercises the restored
  owner boundary, inert reads, competing diagnostics and live publisher updates;
  interaction's `tests/deadline_recovery.rs` pins quarantine and revision
  identity. The interval is FLUI recovery policy, not an OS execution guarantee.
  Deadline-query reentry shares the enclosing owner opportunity; nested inbox
  work does not recursively rediscover its active source or restart a poll
  budget. The table's
  `deadline_query_reentry_does_not_rediscover_its_active_source` row distinguishes
  one admitted observation from a second nested query and checks inert wake
  reads afterwards.
  Armed query retries contribute to both the cached wake deadline and pending
  work: a native frame gate must admit their owner pump. The same mapping of
  observation state supplies both facts; parked/retired sources contribute
  neither. `query_retry_participates_in_the_pending_gate_and_then_settles`
  drives the public owner frame/drain/pending-gate path, distinguishes delivery
  on the due owner opportunity from discovery on lease return, and verifies
  that repeated failure parks without another wake or report.
  Successful explicit query observations remain cached through unrelated owner
  work, including after recovery. `registered_query_revision_is_observed_once`
  and `registered_query_reprobe_success_stays_cached` pin new refresh admission,
  unchanged numerical timing and cancellation. Query-derived due polls still
  resample changed timing; legacy arena sources keep owner-driven discovery.
  The pending-gate family also covers registered post-poll resampling and silence
  after the member clears its timing.

- **Completion belongs to a presentation.** Assembly installs that
  presentation's weak post-frame handle before mounting elements. An incomplete
  segment retains its callbacks; only a completed segment makes them eligible.
  A callback scheduled between segments asks for no frame (ADR-0367); a
  caller that needs one asks with `PostFrameHandle::schedule_frame`, whose
  completion demand
  wakes a clean presentation without rebuilding its widget tree or submitting
  another scene. Withdrawal closes admission before retiring callback captures.
  `measured_text_delivers_its_lifecycle_completion_callback`,
  `missing_captured_sizes_withhold_the_lifecycle_completion_callback` and
  `a_clean_presentation_delivers_successor_callbacks_without_rebuilding` in
  `tests/contracts/text_frame.rs` pin the real pump paths.

- **Invalid authored text waits for changed input.** A typed text-layout error
  withholds scene submission and retains layout debt. The failure handler receives
  the ordinary error; unchanged invalid input does not request a continuous frame
  retry. A pending build or live layout invalidation resumes work.
  `rejected_text_parks_until_rebuild`,
  `independent_animation_does_not_retry_unchanged_rejected_text` and
  `failure_handler_rebuild_recovers_the_retained_layout` in
  `tests/contracts/text_frame.rs` drive the real
  pump, rebuild handle and sink through rejection and recovery (ADR-0181).

  A competing shared text-context loan also retains layout debt until an explicit
  input invalidation. It reports `TextContextBusy`, without poisoning the node,
  requesting native sizing or continuously retrying unchanged work. Releasing
  the loan alone does not create frame demand.
  `a_competing_text_loan_waits_for_an_explicit_input_change` in
  `tests/contracts/text_frame.rs` pins refusal and subsequent
  changed-input recovery through the public runtime pump.

  An exact sizing source without a preparation owner likewise cannot progress
  by repeating unchanged measurements. Its first refusal retains layout and
  callback debt; changing the inherited provider resumes the presentation.
  `an_unregistered_capture_parks_until_its_provider_changes` in
  `tests/contracts/text_frame.rs` covers the
  unavailable-source case and observes one callback after repaired geometry.

- **Registered text preparation resumes the same presentation segment.** The
  saved segment owns its original tick, host instant, constraints, accepted DPR,
  numeric policy, multi-source cohort and sealed layout/build identity premises. Actual
  admission advances premises before deduplication; retained transport does not.
  Dirty-channel requests are applied before compatibility is checked. Premises
  are checked again immediately before a segment, after sampling and its
  diagnostics. An obsolete retained sample is withdrawn and retried with
  a fresh next-pump tick; it cannot discharge completion debt.
  The sampled retained identity remains authoritative even if diagnostics
  remove the saved segment or replace it. A later preparation report gets one
  passive validation of its own admissions, without recursively draining
  callbacks or reporting. Fresh input remains same-pump eligible when the
  sampled operation had no former retained attempt.
  `a_sibling_animation_admission_replaces_ready_text_before_geometry_publication`
  pins accepted sibling input, withheld completion and the repaired glyph size.
  Native service receives an owned frontier after Runtime checkout returns and settles
  through the exact addressed owner FIFO. A frame whose sizes are answered before its
  delivery ends runs again in it, at most eight times (`owner/text_sizing.rs`, `FrameRun`);
  a later answer asks the window for a frame. Lost receipts retain bounded retry
  debt; held expired receipts park geometry and permit document edits, while
  matching late replies can heal. Waiting requires the installed producer's
  readiness or park cue. Incomplete geometry is unavailable to IME, hit-testing
  and scene submission. `an_animated_size_resumes_its_original_tick_after_host_service_yields`
  and `a_same_queued_rebuild_admission_cancels_the_old_preparation_premise` in
  `tests/contracts/text_frame.rs` pin fractional continuation and repeated
  already-pending rebuild admission;
  `tests/contracts/owner_delivery.rs` pins released-checkout service and close fencing.
  Delivery-only sampling preserves a compatible frozen frontier. A publication
  blocker invalidates old receipt authority, withdraws geometry and restores
  runnable layout while the replacement barrier stays uncommitted. The retained
  table's `unknown_deadline_withdraws_the_old_receipt_and_recovers_fresh_geometry`
  and `a_sampling_report_replaces_ready_text_before_geometry_publication` rows
  distinguish rejected late settlement from valid replacement geometry.
  Withdrawn closed numeric cohorts release their answer pins outside borrows;
  preserving an incoming opaque failure does not keep obsolete numeric answers
  pinned indefinitely.

- **Inherited DPR agrees with the render pipeline.** Initial media data uses
  the pipeline's accepted ratio. Direct updates reject non-positive and
  non-finite ratios before mutation. Native metrics reject these observations
  before coalescing, preserving an earlier accepted resize and independent
  appearance observations. `initial_inherited_scale_matches_the_renderer`,
  `resize_and_surface_restore_reach_the_product_frame` and
  `queued_state_bursts_coalesce_between_observing_frames` pin these paths.

- **Preference projection is updated with the accepted snapshot.** Root media
  publication derives text scale, text-weight adjustment, contrast and ordered
  preferred locales together. Unknown text weight leaves authored weights
  unchanged; categorical Bold projects to a deliberate +300 adjustment, and
  numeric observations preserve their signed value (ADR-0174).
  Unknown contrast uses
  normal contrast without altering the raw host observation. The mounted row
  `resize_and_surface_restore_reach_the_product_frame` checks contrast changes,
  unknown fallback and the seed seen by a later runtime's first build.
  `preferred_locales_select_resources_and_direction` checks actual localized
  resources and direction after publication and on a late runtime's first build
  (ADR-0173). The languages the build declares (`[app] languages` of `flui.toml`)
  stand beside them from the first build on, read by the runtime and not by a
  runner, so a test of an application resolves the language its window does
  (`ui_runtime/application_locales.rs`).
  `bold_text_changes_the_painted_glyphs` checks actual painted font instances for
  Text, `Text::rich` and EditableText, live restoration, subtree overrides and late
  runtime seeds.

- **Rebuild delivery is assembled before mount.** Every presentation connects
  its build owner and widgets binding to the scheduler and its own weak window
  before creating elements. Rebuild handles capture that hook when mounted;
  installing it later in a runner leaves existing handles without a wake.
  `preference_fanout_survives_a_failing_runtime` observes the wake before driving
  a frame, and covers competing wake/completion failures, sibling delivery and
  the next preference update. `queued_state_bursts_coalesce_between_observing_frames`
  pins preference snapshots on opposite sides of a queued frame boundary.

- **Assembly is separate from publication.** `UiRuntime::presentation_factory`
  captures the capabilities for assembling another presentation without keeping
  the runtime borrowed. Its scheduler reference is weak; assembly temporarily
  upgrades it and may invoke platform callbacks. A successful assembly grants no
  publication authority: the host checks its exact authorizer again before
  installing the result. The app's
  `presentation_assembly_reentry_revalidates_its_authorizer` pins that reentry
  cannot publish through a presentation that closed during assembly.
- **No host, platform or GPU edge.** The crate's normal dependency closure
  names none of `flui-native`, `winit`, `android-activity`, `ndk`,
  `windows`, `objc2-app-kit`, `objc2-ui-kit`, `wgpu`, `flui-engine` or
  `flui-app`: tier K's forbid set in the root
  `[workspace.metadata.flui.reach]`, over every root build. A seam that needs a
  host type (the frame sink, the platform window) crosses as a trait this
  crate defines or one from `flui-platform`; a window's accessibility
  bridge is `flui_semantics::platform::PlatformAccessibility` (ADR-0082 §2,
  amended), and a development reload reaches a UI runtime as a reassemble
  (`UiCommandSender::request_reassemble`), which the host applies per ADR-0393 §3.
- **Every host runs one set of owner-turn steps.** The close, quit and
  session-end steps (`owner_turn`) and the built-in tier of an application's
  registry (`capability::BuiltIns`) live here, so `flui-app`'s runners and
  `flui-testing`'s headless host call the same code: one
  `CloseRequestRouter::consult` asks a window's guard before its handler for
  a close and after it for the session's end, whoever asks; `QuitRequest`
  holds a quit, and the `QuitConsultation` its `begin_consult` hands out asks
  the presentations, keeping a panic of the code it runs instead of
  unwinding, into the answer `finish_consult` alone takes: a panicked
  consultation cancels the quit, and the host resumes the panic only after it
  has finished the quit and released its own state, so nothing of a host runs
  while a panic unwinds (`quit_consultation`); `settled_steps` routes what
  the guards let through; and `SessionEnd::answer` orders the session end
  (notice, `Detached`, flush, host state, teardown, background hold) within
  its budget, on the clock the host names (`SessionEndHost::clock`: the
  operating system's on a runner, the manual clock on a headless host),
  containing a panic at each step that runs application code, a window's
  question at the query and the host's report of a contained panic included.
  A host supplies only what a step does to its own state, through
  `SessionEndHost`, whose methods take no borrow of the book, so application
  code they run may re-enter it. A host states its `WindowSystem`
  (`window_system`, a platform's or a browser's page) once, and every policy
  that differs between them reads it, none the build target: the built-ins
  (`BuiltIns::new`; the primary selection only in Linux's window system,
  never a page's), `close_vetoes`, and the session end
  (`SessionEndHost::window_system`; a page's end is `pagehide`, the notice
  alone, and its support is `NotifyOnly` whatever the host reports,
  `WindowSystem::session_end_support`).
- **A UI runtime is owner-affine.** `UiRuntime` is `!Send + !Sync` (a raw-pointer
  `PhantomData` marker; pinned by `assert_not_impl_any!` in the UI runtime tests).
  Everything that crosses a thread goes through a `UiCommandSender` into a
  bounded inbox that the owner drains only while the scheduler is idle.
- **The owner host is an ordinary owner-affine value.** The implemented
  `OwnerHost` is `!Send + !Sync` and owns only the UI runtime registry, one
  host-wide FIFO of typed operations carrying `PresentationAddress`, UI runtime
  checkout/restore state and deferred UI runtime-map mutations. It owns no TLS,
  native-window registry, platform capability, native resize driver, engine/raster
  object, application service or execution-pool lifetime. `flui-app`'s sole
  `APP_RUNTIME` trampoline contains it beside those host-only owners.
- **Owner work is non-reentrant across UI runtimes.** A reentrant operation for any
  UI runtime appends to the same FIFO; only the outermost owner turn executes it.
  `flui-app` never rejects UI runtime B while UI runtime A is checked out: a
  rejection could lose B's UI close after its native window had already
  closed. The app keeps one host-wide FIFO:
  `flui-app` executes at most 32 logical
  operations per continuation callback, sharing the budget between fresh
  native roots and carried FIFO entries, counts stale entries against it, and
  requests one sequence-stamped continuation opportunity when work remains.
  There is no additional per-runtime queue: each checkout executes exactly one
  entry selected by the host-wide FIFO. The app test
  `carried_work_shares_one_callback_budget_across_runtimes` verifies delivery
  across callbacks, shared fresh/carried budget, nested callback scope and no
  continuation after the queue settles.
  A fresh native root stays synchronous while budget remains, while a close fences its exact
  `PresentationAddress` from later work at admission time so root priority
  cannot let input jump a deferred terminal operation. The remaining
  pre-extraction work is the closed operation vocabulary and its
  operation-specific admission rules.
  Checkout restoration and deferred mutations are unwind-safe, and
  UI runtime-owning values are dropped after every mutable host borrow is released.
  A contained callback panic, including installation initialization, emits a
  typed report at its presentation address before returning the runtime lease.
  Reporting does not increment frame-failure streaks or replace the original
  panic; diagnostics retain their own containment boundary (ADR-0185).
  A runtime operation's own panic stops there (ADR-0258 §1): its payload is
  retained, the turn stays healthy and the FIFO tail behind it runs
  (`a_failed_frame_is_contained_and_the_fifo_tail_runs`). Only a terminal one
  leaves the turn: the close of the last presentation of the last running UI
  runtime, or an operation the host shut down in (§2). A host hook's own
  failure (`after_turn`, the frame-rate hook, text preparation) leaves the turn
  as before.
- **Owner operations form a closed vocabulary.** Input, lifecycle, normalized
  metrics, close, install, uninstall, pump and background-pump are typed
  operations or explicit methods. The host accepts no arbitrary
  `Box<dyn FnOnce(&UiRuntime)>`, `Box<dyn FnOnce(&mut UiRuntime)>`, `dyn Any` or
  executor job. A bounded typed ingress plus a wake capability is the only
  cross-thread path; an owner-local dispatcher is `!Send` and appends to the
  same FIFO. Operation-specific admission distinguishes lossless transitions,
  latest-value state and edge-coalesced wakes.
- **Pending window state batches stop at observable operations.** Adjacent metrics,
  safe-area and brightness updates for one exact presentation retain the latest
  values together. Input, frames, lifecycle, close and another presentation's work
  terminate the batch. Size and DPI are one value, and native resize precedes the
  media-query update. No executing operation is replaced or delayed to collect a
  batch. `queued_state_bursts_coalesce_between_observing_frames` and
  `pending_metrics_do_not_cross_ordered_operations` pin this owner-admission policy;
  pointer-motion sampling remains the interaction layer's responsibility.
  A failed native resize leaves its size/DPI pair unpublished but does not discard
  the batch's accepted safe-area and appearance values. State publication and
  redraw settlement preserve the first failure across competing wake and owner
  completion failures. `resize_failure_preserves_other_batched_window_state`
  reads those values through a mounted `MediaQuery` consumer, then renders a
  subsequent successful resize.
- **Inherited window data is runtime-owned.** Hosts do not obtain the mutable
  `MediaQuerySource`. A scale reaches the runtime only in a window's metrics
  observation. Before it publishes the complete accepted size/DPI/appearance
  batch, the resize batch writes the presentation's ratio through
  `UiRuntime::set_presentation_device_pixel_ratio` (internal, taking a
  `DevicePixelRatio`) after the surface resize, in the same contained step, so
  a resize that panics leaves the ratio as it was. The ratio has one store, an
  `Rc<Cell<DevicePixelRatio>>` that the `PipelineOwner`, its pipeline cell and
  the presentation's `AnimationRegistryDriver` share: paint and the scroll physics read it
  through the cell without borrowing the owner, and a spring on a length rests
  against it through the registry (ADR-0415 §3). Assembly hands the cell's
  store to the driver (`AnimationRegistryDriver::share_device_pixel_ratio`) once both
  exist, then writes the window's ratio, or `DevicePixelRatio::ONE` when it
  reports none, through `PresentationState::set_device_pixel_ratio`, which
  writes only the owner (`PipelineOwner::set_device_pixel_ratio`, which also
  republishes semantics); any writer of the owner's ratio reaches the
  registry. `MediaQueryData::device_pixel_ratio` is the media query's
  published copy for widgets, started at assembly's ratio and refreshed by the
  metrics dispatch. `the_pipeline_and_the_registry_share_the_presentation_ratio`
  holds the pipeline, the registry and the media query together after
  assembly, after a metrics change and after a resize that panics, and
  `resize_and_surface_restore_reach_the_product_frame` reads the new ratio
  from a mounted consumer. The headless host's `set_scale_factor` sends the same
  observation. The pipeline holds its ratio as a `DevicePixelRatio`, so no reader
  checks it again. The source also holds the frame of a keyboard floating over
  the window (ADR-0373), which its root wrapper's element publishes as a
  provided `FloatingKeyboard` while one floats, and not as a field of
  `MediaQueryData`: a `MediaQuery` a widget nests copies the data, and the
  frame is the window's alone. While none floats the root publishes nothing,
  so it adds no layer to any node's inherited scope (the control baselines
  hold this). An insets observation commits the media data and the frame,
  then wakes the root once
  (`a_floating_keyboard_reaches_the_media_query_as_a_frame`,
  `a_window_opened_under_a_floating_keyboard_reads_its_frame`,
  `a_widget_reading_only_the_floating_keyboard_hears_it_come_and_go`).
- **Every entry composes every presentation.** `UiRuntime::enter` activates a
  `GlobalKey` registry composite over all the UI runtime's presentations for the
  whole dynamic extent of the call, closing included. A binding whose own
  lock is held reports itself busy and the composite skips it (`flui-view`'s
  `key::registry`), so no entry needs to exclude a presentation.
  `state_read_across_presentations_during_a_segment_resolves` pins a read of a
  live sibling's key; a closing presentation's keys are **Unasserted:** no test
  pins this.
- **A failed presentation segment is contained to that presentation.**
  `draw_frame_entered` runs each presentation's segment under its own
  `flui_foundation::panic::catch` (ADR-0048); a panic or structured pipeline error is
  reported through `frame_failure` and re-dirties only that presentation,
  and siblings still frame (pinned by
  `an_escaped_segment_panic_is_contained_to_its_own_presentation_and_the_sibling_still_frames`).
- **A UI runtime's frame runs only through `UiRuntime::pump`.** The pump takes
  `&mut self`, so no second frame on the same UI runtime can start while one runs,
  and it enters the UI runtime itself for the whole transaction, in this order:
  apply commands (the owner inbox, at the Idle boundary) → begin frame (the
  frame's async tasks) → the pipeline and the submit through
  the sink → end frame (both post-frame queues, the UI runtime's owner-local lane
  included). Its clock is read once: that timestamp is the scheduler's
  frame time projected through each presentation's motion clock before `AnimationRegistry`
  controllers tick (see "`AnimationRegistry` controllers tick at the
  frame's timestamp" below).
  Scheduler execution runs through `DriveFrame::drive_frame` (`flui_scheduler::__runtime`, imported by the runtime as `DriveFrame as _`). A wake while
  frames are disabled, or are asked for and do not come
  (`UiRuntime::owner_turn_due`, ADR-0507 §1), runs
  `OwnerFrame::pump_background` instead: consume old
  demand, drain commands and service runtime gesture geometry, acknowledge the
  drained redraw request, then poll ready tasks once and advance due input
  deadlines without animation sampling or a presentation segment. Preparation runs
  inside owner admission; the host background dispatcher does no prior drain.
  Whether a wake
  becomes a pump is the host's per-backend wake gate (ADR-0353), not the
  UI runtime's. Pinned by `ui_runtime/tests/pump_transaction.rs`, each test failing
  against a pump that skips or reorders the phase it names; `flui-app`'s
  `runner_frame_ordering` scan pins that every runner goes through it.
  Outside this crate the invariant holds by type: the draw step
  (`render_frame`) is crate-private and the accessor to the owner-local frame
  state (`UiRuntime::owner_frame`, which returns `OwnerFrame`) is `testing` only,
  so a host has no way to
  draw a frame, or end one, except the pump. Tests of the draw step alone
  reach it through `RuntimeProbe::render_frame` and `draw_frame`, both under
  `testing`. `trybuild_ui::ui_tests` checks the private draw-step diagnostic
  from a host caller and compiles a valid pump caller. It also rejects moving
  a clone from `RenderingBinding::root_pipeline_owner` to another thread while
  accepting local access to that same binding's pipeline.
- **The UI runtime renders through a sink, never an engine.** `UiRuntime::pump`
  takes any `&mut dyn FrameSink`; the host picks one (`flui-app`'s raster
  host's window slot, on every runner the web's included), and
  the UI runtime tests pick `testing::ScriptedSink`. How a host maps its
  backend's outcomes to verdicts is that host's to test.
- **Internal, and only the hosts depend on it.** Tier K,
  `tier-kind = "internal"`: nothing here is an embedder API (ADR-0027 §9)
  except the `execution` host-injection seam below.
  `allowed-dependents = ["flui-app", "flui-embed", "flui-testing"]` makes the application
  host, the host of an application's own loop (ADR-0554) and the headless test
  driver the only crates allowed a normal edge.
  That rule is what keeps ADR-0047's
  invariant true while `ExecutionServices` is `pub`: only a host crate, one
  of the runtime's `allowed-dependents`, constructs the services, and no other
  workspace crate reaches the pools. `flui-testing` is the host of its own
  headless loop (ADR-0083 §4) and constructs no execution services, nor does
  `flui-embed`. Dev edges
  are not restricted.
- **The execution host-injection seam carries the Stable promise.**
  `HostExecutors`, `HostComputePool`, `HostIoPool`, `ComputeJob`, `IoFuture`,
  `SpawnError` and `DeterministicExecutors` are defined in `execution` but
  re-exported as `flui_app::…` and, through the facade's
  curated `flui::app` module, as `flui::app::…`; `AppConfig::executors`
  takes `HostExecutors`. The promise follows the item, not its crate's
  `tier-kind` (ADR-0089 §1), so a change to any of these signatures is a
  breaking change of `flui` (`SpawnError` is `#[non_exhaustive]`, so a new
  variant is not).
  The rest of `execution` (`ExecutionServices`) is reached
  only by `flui-app` and carries no promise. `execution_public_paths` in
  `flui-app` pins the re-exported paths.
- **The test driver shares the transaction, not the production host.**
  `flui-testing` sits above this crate: its `HeadlessHost` drives
  `UiRuntime::pump` directly with its manual clock and headless sink, and its
  scenario tester runs every frame through it. It neither constructs
  `OwnerHost` nor reproduces native event-loop routing; owner-turn behavior
  is tested in this crate's own host tests.
- **A UI runtime reads time from one `ClockSource`.** `UiRuntime::try_new` takes the
  source: the UI runtime's frame-time origin, every presentation's gesture arena
  (its deadlines) and `FrameClock` (its produce gate) read it, so a
  `ClockSource::Manual` UI runtime keeps them on the timeline its driver
  advances, and a host passes `ClockSource::Platform`. The pump's
  `FrameClockSource` is the frame's timestamp; a driver hands it the same
  `ManualClock` (`a_ui_runtime_on_a_manual_clock_fires_gesture_deadlines_on_that_clock`,
  `a_manual_clock_ui_runtime_gates_its_min_produce_interval_on_that_clock`).
- **Per UI runtime, per presentation or per host loop, never per process.** Every
  type here is owned by one UI runtime (`UiRuntime`, its scheduler and command
  inbox), one presentation (`PresentationState`, `HeldPointerQueue`,
  `SemanticsHost`, the commit epoch) or, for
  `ExecutionServices`, one host loop, constructed only by the host's
  composition root. The one static is `runtime_services`' incarnation counter,
  an identity counter with an explicit ADR-0097 counter grant. Its `try_update`
  helper preserves permanent exhaustion instead of wrapping into a previous UI runtime.
- **The UI runtime's surface is the host's, not an embedder's.** `UiRuntime`,
  `PresentationState` and their methods are `pub` only where `flui-app`
  calls them; what only `flui-app`'s tests call is `pub` under
  `testing`; the rest is `pub(crate)`. `flui-app` re-exports none of
  them, only `frame_failure`'s report types, at the crate root of
  `flui_app`. `flui-testing` hosts a UI runtime in its
  `HeadlessHost` and keeps it crate-private, so `flui::testing` does not
  reach it either.
- **The frame sink is the host's, the verdict is the UI runtime's.** A host
  implements `sink::FrameSink`; the UI runtime reads its `SubmitVerdict` and
  classifies retry, device loss and not-shown (ADR-0068). The trait stays
  object-safe: `UiRuntime::pump` drives it as `&mut dyn FrameSink`, so the
  compiler holds object safety at that signature.
  `SubmitVerdict` stays exhaustive, never `#[non_exhaustive]`: a new variant
  must make the compiler name the UI runtime's match site and every host's
  mapping, and a wildcard arm would swallow it (pinned by the enum's
  doctest, which matches every variant from outside the crate).
- **A UI runtime owns one text context over the app's font collection.**
  `UiRuntime::try_new` takes the app's `FontCollection` (the host's shared engine
  services hold it), and `RuntimeServices::construct` builds the UI runtime's one
  `TextContext` over it (ADR-0416 §3), behind a `TextContextHandle`. A
  presentation builds none: `PresentationState::new`, the one place a
  presentation's pipeline gets its capabilities, builds that pipeline from the
  UI runtime's handle (`RuntimeCapabilities::text`, a required field; `PipelineOwner`
  has no constructor without one), so every presentation's
  layout, intrinsic and dry queries measure through the UI runtime's one context
  (ADR-0416 §3). No static holds one, and the context drops with the
  UI runtime and its presentations. Pinned by `ui_runtime::tests::text_context`,
  among them `two_ui_runtimes_measure_text_through_their_own_contexts` and
  `every_presentation_pipeline_holds_the_ui_runtimes_text_context`.
- **Test hooks stay behind `testing`.** Items that exist for tests, or
  that have no production caller yet (`HeldPointerQueue::append`/`len`,
  `SemanticsHost::ensure_semantics`,
  `ExecutionServices::with_limits`/`owns_default_pools`/`default_pools_started`,
  the announce/event delivery, the UI runtime's
  `for_test` constructors, what `UiRuntime::probe` answers and the other
  items of `flui_runtime::testing`),
  compile only under `cfg(test)` or the `testing` feature, which only
  dev edges and the headless test driver `flui-testing` enable (it is a
  test-only crate, reached by applications through dev edges or the facade's
  `testing` feature). Wiring one into production removes its gate in the same
  change. `UiRuntime::active_text_store` is one of them until a pull-model
  platform input method reads it. The exception is the `FrameClockSource`
  impl for `ManualClock`, which a trait impl cannot gate per caller.

## Mapping decisions

### Rejected execution restores enclosing text and clock transactions

The runtime maps owner execution refusals to an invariant failure: its live
driver owns scheduler and frame owner together, so terminal refusal is not an
ordinary frame that presented nothing. Preparation runs under owner admission,
before frame phases: it publishes time, drains commands, services geometry and
closes text commits. Rejection invokes no preparation, leaving accepted commands
pending. Timestamp and text-commit guards restore
their enclosing values on every exit. Rejected execution never reaches the
successful deferred-grant anchor. The internal frame helper returns only a
presentation boolean, so no opaque pipeline output survives into grant cleanup.

A drive that unwinds, or an anchor that fails, leaves the anchor owed
(ADR-0142 item 5). The next owner turn runs it first: the inbox drain, the
background pump, and the pump before its frame. A turn that ends with it still
owed asks for a wake, and only a completed anchor clears it. A failure owner
code parked in a presentation's gate after a grant the platform asked for
directly, outside any dispatch or frame, makes the anchor owed too, so it is
reported at that next turn.

While an owner lease holds the runtime, every presentation's commit gate is
checked out (ADR-0142 item 6): it admits only the `TextInputOwner`'s own calls
(`CommitGate::owner_entry`), so a text service reaching a store from a message
loop nested in a handler gets no synchronous lock and its asynchronous one
waits. The lease runs the commit anchor before the runtime returns to its
slot, and that grant runs there.

`rejected_nested_pump_preserves_outer_commits_and_animation_time` observes queued
store grants, synchronous lock exclusion, retained command delivery and animation
progress after refusal.
It uses the internal pump producer because safe public `pump(&mut self)` cannot
express native callback recursion. Guard restoration is private implementation;
the observations cross the text-store and animation interfaces.

### Native gesture geometry belongs to one accepted coordinate context

Each presentation queries its window when it is created, when accepted host
preferences change, and when its renderer accepts a different device pixel
ratio (ADR-0172). New contacts copy the complete checked projection; active
contacts retain their admission profile. Timing and wheel preferences publish
before inherited-data callbacks. A failed exact query retains usable geometry
only at the same ratio; a different ratio admits the consumer baseline until
recovery. Successful absence clears the cache. A successful but unrepresentable
projection acknowledges the query, retains that same-context fallback, and
waits for a real source/context change instead of repeating a deterministic
failure indefinitely.

Failed native reads retain a separate query obligation, paced by the injected
clock from 100 milliseconds to a one-second cap. Idle inbox drains, normal
pumps and background pumps service due obligations. One owner operation and
its nested host gates share a typed-presentation attempt budget, so slow
getters or host work cannot cause a second retry in the same operation.
Standalone pumps create their own turn. Deadlines join `next_wake`; querying
does not create redraw or synthetic-frame debt. Closing the presentation removes
the obligation, and so does a query that finds its window gone, since a
presentation is never given another. Strong barrier identities refuse stale
query or diagnostic continuations without a wrapping generation counter. Containment
preserves the first query, publication or pacing failure through recovery.
Background preparation failure leaves ready futures unpolled and restores their
wake delivery. Recovery adopts geometry before the next task batch, while
self-wakes remain pending for a subsequent background turn with frames disabled.

In `tests/contracts/owner_metrics.rs`,
`native_geometry_controls_admission_and_retries_without_a_frame` and
`late_geometry_recovery_is_isolated_per_presentation` use actual mounted touch
contacts, the owner pump and an exact scripted window. They pin initial and
late admission, different-DPI fallback, active-contact continuity, independent
timing, capped repeated failure, slow getter and before-gate work, recovery
after a query panic, and isolated cancellation on close. They exercise the
runtime contract; native operating-system event translation requires its own
platform execution evidence.

`native_fling_profile_controls_real_scroll_inertia` connects the exact native
touch fling range to observed scrolling pixels, including an active contact's
retained maximum and the next contact's changed minimum. Its raw-velocity
source inverse produces an excessive coast instead of the positive bounded
motion required by the admitted profile.

Two private tests stand in `ui_runtime::tests` because its required
failure boundaries are unreachable through the current public runtime
baseline and the non-reentrant owner lease. The default touch ratios are one;
`checked_geometry_refusal_acknowledges_the_query_and_keeps_safe_admission`
injects a baseline ratio of two to exercise overflow of a valid finite native
reading, then recognizes a real tap using the retained or fallback projection.
`newer_geometry_publication_survives_query_and_diagnostic_reentry` invokes a
same-presentation replacement inside the actual getter and diagnostic. Mounted
inherited values, tap recognition and a hold deadline distinguish the latest
geometry/timing publication from stale healthy or panicking continuations.

### Host input is one value on one timeline

A presentation accepts `HostInput::{Platform, Window, Frame { vsync }, Accessibility}`
and nothing else (ADR-0207 §1). The owner FIFO admits platform input, window
observations and frames through `PresentationDispatcher::dispatch` (frames also
through the frame driver's `FrameDispatcher::deliver`, which admits the same
`Frame` work), so they share one order. An AT request is produced on the
accessibility adapter's thread, so it crosses the runtime's bounded command inbox
stamped for its presentation, and `dispatch` queues an owner-thread caller's
request there too (ADR-0207, amendment): every AT request is applied at the next
owner turn's Idle drain, before that turn's frame begins, so the frame the wake
runs already reflects it. The runtime unwraps the input: platform input to the
gesture binding (`dispatch_pointer_on`, whose sequence id is traced), focus and
text owners, a window observation to metrics and lifecycle, a frame's vsync to the
next render's motion sampling, and an AT request — decoded on the owner thread,
after the adapter's thread only transported it — to the semantics owner with an
assistive sequence id the binding minted. The window payload is the runtime's
normalized `WindowObservation`, derived from the window's state snapshot, so
no raw platform event crosses into it. `tests/contracts/owner_input.rs`'s
`accessibility_input_reaches_the_semantics_owner` pins the AT path.

### Recorded input is emitted where it is applied

While a tap is registered (`UiRuntime::input_taps`, ADR-0215 §1) the runtime
emits an `InputRecord` per applied input from the methods that apply it —
`handle_input_addressed`, `apply_window_observation` (and the merged pending
window state, one row per value), `note_frame_vsync` and `dispatch_accessibility`
— so the owner FIFO and a headless host record the same rows. Each row is
admitted after its dispatch committed (a dispatch panic is recorded, then
resumed), followed by the arena decisions a `GestureObserver` on each presentation's
arena reported during it, each stamped with the time its arena committed it
(`a_decision_row_carries_its_commit_time`); decisions made inside a frame
follow its frame row when the pump ends. Pointer input a presentation holds for
its committed tree carries its row with the held event (`HeldInputRow`): the
frame's replay admits it after the verdicts reached before that dispatch, with
the input's arrival and the dispatch's sequence; a dispatch that fails still
admits it, in no sequence, before the failure resumes. Dropped undispatched,
wherever the held queue drops it, it admits itself as `Queued` with no
sequence, which replay skips. An applied preference revision is a
`Preferences` row.
Without a tap nothing is cloned and no arena is observed. Delivery is a batched pass over owned rows
with no runtime or registry borrow held: rows a tap admits reentrantly wait for
the next pass, which an owner wake starts. Taps fan out: each registration is
offered the rows admitted after it was installed (each row carries its admission
number) and keeps its own losses, so an application's recording and a driver's
run side by side. Every call is contained; the first
failure is kept, a lost row becomes the tap's pending `Gap` count delivered in a
second contained call or before its next row, and a removed tap is retired after
the failure is reported, so its destructor's panic never comes first. Finishing (the
handle's `finish`, or the registry's drop for taps installed for the runtime's
life) delivers that tap's pending gap and `End` row, or reports
`RecordingIncomplete`; finishing inside a tap call counts the rows its pass has
not offered that tap yet (the running row too, when its call has not started),
and rows queued for a later pass, as lost in those final rows.
An AT request no handler ran for is recorded `Unhandled`, as a key is. Handles are
generation-bound and generations are never reused. `tests/contracts/input_tap.rs`
pins each of these.

### Observing input follows its presentation's accepted motion

Keyboard and IME drain a frozen measured motion prefix before dispatch without
advancing frame time or ending contacts (ADR-0163). Keyboard retains the active
presentation resolved at admission through reentrant focus changes; IME retains
its addressed presentation. Callback failures finish accepted motion, deferred
arena settlement and the observing input before the first failure resumes.
Reentrant movement stays debt for the next operation or frame. This observes
input-produced state; layout and paint still follow their frame transaction.

In `flui-testing`'s `tests/runtime_input_lifecycle.rs`,
`mouse_motion_precedes_keyboard_without_a_frame`,
`touch_motion_precedes_keyboard_without_a_frame` and their resampled variants
pin measured coordinates before Key. The single and competing rows
`motion_failure_keeps_following_keyboard_and_contact_terminal`,
`keyboard_failure_keeps_preceding_motion_and_contact_terminal` and
`motion_failure_precedes_competing_keyboard_failure_and_recovers` pin recovery.
`ime_commit_observes_preceding_measured_motion` and
`ime_commit_survives_competing_motion_and_owner_failures` pin actual text edits.
`keyboard_reads_all_frozen_contacts_after_sibling_failure`,
`keyboard_barrier_keeps_reentrant_contact_motion_for_the_next_round`,
`keyboard_barrier_keeps_frozen_coalesced_motion_before_reentrant_replacement`,
`keyboard_coalesced_prefix_survives_reentrant_capture_release`,
`runtime_keyboard_barrier_preserves_scale_contacts_and_continuity` and
`keyboard_motion_barrier_uses_resolved_focus_owner_during_reentrant_focus_change`
pin sibling prefixes, newer debt, gesture continuity and resolved ownership.

The default-policy frozen Contact payload retains its exact live contact
authority when a callback replaces its queued marker. Old cleanup leaves newer
debt intact; terminal/replacement invalidation still refuses stale publication.
Capture guards hold the committed prefix through reentrant release, then loss
settlement drains its accepted tail and one Cancel before observing input.

Independent removal of Keyboard or IME barrier wiring makes the corresponding
public rows observe stale motion state and the wrong competing first failure.
Per-contact dispatch-time measured draining admits newer reentrant movement
into the old Key round. Removing coalesced prefix authority loses the committed
old Move; removing only its capture guard loses that Move during release.
These source inverses distinguish production behavior from eventual frame
delivery and from a test-only flush seam (ADR-0163).

### Frame input and ambient hover belong to each presentation

The frame drains deferred arena decisions and queued pointer motion in
presentation insertion order. Each phase has its own containment boundary:
a failing callback does not suppress the remaining motion or a sibling's
accepted work, and the first failure resumes after the input pass completes.
The decisions that a turn itself leaves (a build unmounted a recognizer that held a
contest, a post-frame callback or a task cancelled one) are drained where the turn
ends, whether or not it drew a frame: nothing else comes back for them on a still
screen (`a_contest_a_build_leaves_is_settled_in_its_turn`).
Ambient hover refresh uses each presentation's own hit-test tree only when
that tree's terminal revision has been acknowledged. A failed or uncommitted
sibling supplies neither another window's tree nor a reason to skip a
committed window's refresh. Within a presentation the refresh covers each
surface's devices against that surface's tree (ADR-0207 §5): the window's from
the tree's root, an embedded surface's from the root it is bound to, in that
root's coordinates. A device a window leave swept is not probed until its next
motion, and a surface that is rebound or released has no devices left to
probe: the end of its input exits what they hovered and forgets them
(`rebinding_or_releasing_a_surface_ends_what_it_had_open`).
The popups follow the acknowledged tree just before that refresh (`follow_popups`), on the frame path and
at a later settlement: each shows the page the tree holds for it, and what it had open over a page it lost
ends before the new one shows (ADR-0536 §6, `a_queued_page_takes_input_once_its_frame_settles`,
`a_page_that_takes_a_popup_over_ends_the_press_on_the_last`).
Between the layout of a frame and its paint `show_laid_out` asks the window for each native view whose node
has an area for the first time (ADR-0577 §5, `a_view_is_made_at_its_size_and_shown_once_ready` of
`flui-widgets`) and for each popup whose page was laid
out or stands elsewhere since it was asked last (ADR-0536 §3), at the point the tree puts the page's corner
(`a_menu_at_the_window_edge_opens_past_it`). A minimized window is asked for nothing: the page rebuilds as
the window comes back, and that frame asks (`a_popup_opened_while_minimized_is_shown_on_return`).
A press that reaches one window takes away the popups of the others that were open as it arrived, and none
that its own handlers open (ADR-0536 §9). Those of the same UI runtime go inside `apply_platform_input`,
where an agent's press passes too, before the press is routed. Those of the other runtimes go once the
pressed runtime is back with its owner, ahead of everything the queue already holds: `RuntimeWork::run`
reads them before the press and `OwnerCore::dismiss_next` puts them first
(`a_press_elsewhere_closes_a_popup_before_the_input_that_follows`). An agent's press plays inside a frame,
and for the other runtimes takes away the popups that were open as that frame began. A press its window
refuses as it arrives, one that is closing for example, takes away nothing.
The refresh is told the presentation's hit revision at the time its hit tests read tracks
(`PipelineOwner::hit_revision`), so after a frame that changed nothing a resting pointer is not
probed. A surface's binding is not part of that revision, since a rebind or a release already
ended its devices' hover. A refresh whose hit test failed, panicked in a render object or found
the tree unreadable is forgotten, and the next frame probes again.

The public `flui-testing` rows
`a_secondary_contact_move_is_delivered_by_the_next_frame`,
`a_secondary_deferred_arena_verdict_is_delivered_by_the_next_frame` and
`a_secondary_layout_refreshes_its_stationary_hover` pin the frame producers.
`a_panicking_primary_motion_does_not_erase_the_secondary_motion` and
`competing_frame_motion_failures_preserve_the_first_and_recover` pin accepted
sibling delivery, exact first-failure authority and the next healthy frame.

### Suspension drains queued motion while focus loss preserves hover

Pointer cancellation first delivers terminal Cancel to active widget routes.
Hidden, paused and detached execution additionally invokes the binding's
lifecycle drain, including when a Cancel callback fails; ordinary window
focus loss keeps its queued hover. A completed contact held for the first
tree acknowledgement remains accepted input across a reversible pause.

`host_pause_discards_a_queued_hover_before_resume`,
`window_blur_keeps_a_queued_hover` and
`host_pause_keeps_a_completed_held_tap_for_the_first_commit` exercise these
contracts through addressed platform input and the real realm pump in
`flui-testing`'s `tests/runtime_input_lifecycle.rs`.

The binding commits this drain before emitting its optional diagnostic.
`a_panicking_pause_diagnostic_cannot_skip_motion_drain` and
`a_cancel_failure_precedes_a_pause_diagnostic_failure_and_recovers` verify
the actual diagnostic is delivered, stale motion is gone despite its panic,
the first terminal failure remains authoritative and new input recovers.

### Focus leaves a removed node between layout and paint

A presentation segment runs build, then the build-during-layout fixpoint
(`WidgetsBinding::settle_layout_with_builders`), then
`FocusManager::settle_orphaned_focus` with no tree borrow held, then paint
(`PipelineCell::run_frame`). Removal records an orphan marker inside reconciliation
and runs no user code, so the one focus edge to the successor is published
here, in the frame that removed the node, and never through `None` while a
candidate remains. When that edge moved the primary, the segment rebuilds
(`rebuild_within_frame`, which keeps the frame's recovered-panic records) and
settles layout exactly once more before paint; what the listeners dirty beyond
that waits for the next frame. When that repeat itself removed the new focus,
the segment asks for the next frame (`FocusManager::has_orphaned_focus`), which
moves it on; nothing else may ask for one. Settling after paint would show a frame with
focus on a node that is gone; settling inside the fixpoint would run listeners
under the binding's write lock. In `flui-widgets/tests/focus.rs`,
`removal_moves_focus_to_the_next_field` pins the edges, and
`the_successor_rebuilds_in_the_frame_that_moved_focus` the single repeat (a loop
would publish the second edge in the same frame) and the frame it asks for.

### A pointer press is focus input

`dispatch_pointer_event_entered` — live and replayed held input alike — calls
`FocusManager::note_pointer_input` on a button press (a `Down` or a
`ButtonChange::Pressed`) before routing it, so focus a click moves is not shown.
After routing, the back button (X1) going down or up is delivered to the same
presentation's focus as the `BrowserBack` key through
`FocusManager::dispatch_pointer_back`, which holds it apart from every keyboard
key. The three steps are contained separately and the first panic resumes.
A window that loses activation (`update_window_focus`, a window snapshot, or a
sibling taking focus) forgets its held keys: their releases go elsewhere. The
`addressed_input_routing` rows `the_back_button_is_a_back_key`,
`the_back_button_is_held_apart_from_the_back_key`,
`a_pointer_press_hides_keyboard_focus` and `deactivation_forgets_held_keys`
pin each.

### The frame runtime is a crate below the hosts

The frame runtime is per UI runtime and per presentation (ADR-0027, no process-wide
singleton), and its host is not the only thing that drives
frames: a test driver pumps the same UI runtime on a virtual clock. The runtime
therefore lives in its own crate that names no host type, and the hosts depend
on it. Semantics enablement follows: `SemanticsHost` is one per presentation,
so two windows never share an enablement count or a platform callback.
**Unasserted:** no test pins this.

### The owner host is scheduling state, not a fourth physical owner

ADR-0037 keeps three physical owners: the event-loop/native-window side in
`flui-app`, the UI runtime/presentation state here, and the raster executor in
`flui-engine`. `OwnerHost` is the owner-thread non-reentrant operation
mechanism for the middle owner, not a facade that forwards platform or raster
operations.
`flui-app` consumes `WindowId`, applies renderer surface changes, normalizes
native appearance, removes native mappings before close, and then submits a
FLUI-owned addressed operation. The runtime admits and drains that operation
without naming the window, platform backend or engine.

The acceptance scenario installs UI runtimes A and B and runs an A operation whose
user callback synchronously requests B's close. A completes first; B's close
and Detached teardown then run exactly once; B's address is gone; A remains
live; and the host FIFO is empty. Companion tests pin A/B/A FIFO order, a
stale operation queued behind close being dropped, panic-safe UI runtime restore,
and destruction outside mutable `OwnerHost` and `APP_RUNTIME` borrows.

### A submit returns a verdict

Whether the engine presented a frame, dropped it for a lost surface or lost
the device is something the UI runtime must know in order to retry.
`FrameSink::submit` returns a `SubmitVerdict`, and the UI runtime classifies it: a stale surface
or a lost device arms a retry and keeps the frame's input epochs. `Retry` does the
same for transient rendering failure without a surface restamp or device rebuild:
it marks full repaint as well as waking, so a static scene progresses without new
input (ADR-0101). A frame that
rendered but could not be shown commits nothing, so its pointer input waits for the frame that
shows the tree, and it is retried: at the display rate for `MAX_NOT_SHOWN_RETRIES` attempts, then
after the dropped-frame backoff (ADR-0335); a window shown again after it was hidden starts a new
budget. The retry publishes the withheld version again, with nothing painted, while the
presentation's scene still holds it as current and the target it was applied for is unchanged;
otherwise it repaints in full (ADR-0304 §7, `PresentationScene::held_retry`, pinned by
`a_frame_not_shown_is_retried_from_the_held_version` and
`a_not_shown_retry_repaints_when_the_held_version_is_stale`). A frame with nothing to present falls back to
no-present pacing (ADR-0068). The
verdict is a crate contract. Pinned on the host side by `flui-engine`'s `window_slots`
and `executor` tests and `flui-app`'s `every_settled_verdict_maps_to_its_submit_verdict`,
and on the UI runtime side by `surface_lost_keeps_needs_redraw_armed_for_a_retry` and
`the_withheld_retry_is_bounded_and_then_waits_out_the_backoff`.

### An idle frame publishes nothing; a texture frame publishes the held version

A frame whose segment paints nothing publishes nothing (ADR-0304 §8): the retained
scene already holds what the window shows. These cases publish the current version again
with nothing painted: a version the surface withheld (above), a frame of an external
texture, the frame a window that lost what it showed or whose image lacks glyphs is owed
(ADR-0511 §2), and the frame a window whose
background changed is owed. The last one publishes a version of its own carrying the new
`SceneBackground` with full damage (ADR-0469 §1): a colour set through `WindowHandle` or a
backdrop a published snapshot reports runs the window source's hook, which asks for the frame,
and until a frame publishes it the presentation owes it (`PresentationState::owes_background`,
`background_change_publishes_and_damages_whole_frame`). The last three are one answer,
`PresentationState::owes_publication`, which the runner's gate, the frame work a settlement or
a shown window wakes for, an unseen window's owed frame and sampling admission all read. A texture frame or retirement waits in the presentation's `TextureRegistry` and
wakes the runtime, as Flutter's `markTextureFrameAvailable` schedules a frame. One predicate
says whether the held version owes a publication for it
(`PresentationState::owes_texture_frame`, over `PresentationScene::owes_texture_frame`): the
version was applied for the target the pipeline now lays out for (`SceneTarget::of` its root
constraints and ratio), the window has not refused it, and a retirement waits or an attached
entry of the version draws a texture with a pending frame. The runner's gate counts it as tree
work (`UiRuntime::has_pending_tree_work`, under the holds tree work has), so a frame fed while
the previous one renders outlives the redraw mark that frame's end clears; sampling admits the
segment on it; and it is frame work a settlement or a shown window wakes for. A segment that
paints nothing then publishes the held version, with the damage since the acknowledged base,
which is none once the raster side showed it. A target change owes nothing: the repaint it asks
for carries the frames, and one that cannot run (a layout waiting for input) leaves the gate
nothing to spin on. The raster host takes the frames from the registry with the publication and
damages the texture's users alone (ADR-0304 §9); a host whose executor died takes them into the
slot's carry. A texture nothing attached draws (an offstage subtree) owes no frame, and a version
the window refused (`SubmitVerdict::Refused`, `SceneSlot::refuse`) owes none while it is current,
until the raster side shows it or a later version of its lineage, as a refused window costs none
(ADR-0334 §4); their frames wait in the registry, the newest per id. The registry is the one
record of what is owed: it keeps a frame until a host takes it, so a frame withheld before the
host took it leaves it for the next, a texture frame that arrives with a tree change rides that
change's frame, and a frame after the host took it publishes nothing. The `Texture` widget
neither rebuilds nor repaints for a frame. Pinned by the `external_textures` tests of
`ui_runtime::tests` (`a_fed_frame_republishes_the_held_version`,
`a_texture_frame_not_taken_is_published_again`, `a_hidden_texture_repaints_nothing`,
`a_frame_fed_during_a_submit_is_still_owed`, `a_refused_window_costs_no_texture_frame`,
`a_shown_refused_version_takes_texture_frames_again`,
`a_texture_frame_while_a_new_size_waits_owes_nothing`), `flui-widgets`' perf scenarios
`perf_a_texture_frame_republishes_the_held_version`,
`an_idle_frame_after_a_texture_frame_publishes_nothing`,
`texture_frames_between_two_frames_go_out_in_one_publication` and
`a_texture_frame_rides_the_frame_of_a_tree_change`, `flui-testing`'s
`each_window_takes_its_own_texture_frames` and
`a_frame_in_a_lineage_a_reload_renewed_takes_its_texture_frames`, and `flui-app`'s
`a_texture_frame_reaches_the_slot_as_its_users_damage`,
`a_refused_window_costs_no_texture_frame` and
`a_window_whose_attach_the_raster_thread_does_not_answer_is_kept`.

### An unseen window waits, and a covered one owes its surface a frame

A presentation whose window is not seen (`WindowState::is_seen`) has a hidden clock: its polls
skip, the demand and tree work it gathers wait, and none of it is tree work a host wakes for
(`has_pending_tree_work`), so a covered window with a dirty tree asks the loop for nothing.
Shown again, it asks for a frame when anything waits, its clock's demand or its tree's, and its
dropped-frame retry, which waited while it was unseen, runs.

A covered window owes its surface a frame where that frame would be shown on uncovering
(`occluded_frame::Sight::owes`): the window may be covered (shown, unminimized, running,
occluded, on a host whose `reports_occlusion` is available), its host keeps a covered window's
last frame (`OccludedSurface::Kept`, which the host names through `PresentationWindow`: AppKit
and Win32; X11 without a compositing manager keeps no image, a suspended Wayland toplevel's frames
are held), and its session shows windows (`occluded_frame::Session`: the lock and the machine's
sleep are two flags, set and cleared by `SessionLocked`/`SessionUnlocked` and `Sleep`/`Wake`, so
a lock that outlasts a sleep still counts). The frame is the window's own (ADR-0389): its instant,
the end of `OCCLUDED_FRAME_QUIET` with work waiting and not before the dropped-frame retry, is
asked of the presentation's window (`PlatformWindow::request_frame_at`, which the host serves for
that window alone) and is no term of `next_wake`, which a host delivers to every window.
`owed_frame_requests` makes the request only where the instant differs from what the window was
last asked, so a window hears an instant once whatever other windows draw, and withdraws it once
nothing is owed; `OwedFrameRequest::deliver` records it as asked after the host's call returns.
`OwnerDelivery` delivers them at the end of every runtime work item that is not terminal and
after an installation, with the runtime back; the headless host after each pump, observation and
notice, and before it computes its wait or decides it has settled. Only a frame of the
presentation's own window, delivered once its instant has come (`note_frame_request`), serves the
owed frame (`note_owed_frame_served`): then `owed_frame_served` and `runs_frames` are true (every
runner's wake gate and the headless host ask it, so a runner whose frames are off runs the frame,
and a runner's dirty gate counts it), and `FrameClock::grant_hidden_frame` lets the first poll
that can produce it. The owed frame is no due work otherwise (`has_pending_due_work` leaves it
out): the passing of its instant never runs it, and the attempt takes the serve whatever comes of
it. A grant a held preparation kept stays in the clock, so once the preparation can run the next
poll of the presentation produces it, a frame another window delivered included in a runtime of
several presentations. The frame stays owed until it runs, however late the host serves its
request. A hold leaves it owed: the dropped-frame backoff moves the instant to the retry; while the
sink holds as many frames as it may the request is withdrawn, the settlement that frees a place
asking for it again; and a served frame held by its text preparation marks what the window was
asked as held at the preparation's outcome generation (`hold_owed_frame`), so the same instant is
asked again only once the preparation releases it (`PreparationOutcome::releases`, read by
`text_preparation::outcome` with no side effect): the generation moved on (an answer made the
segment resumable, or the segment left), or the segment's premises do not accept it now (a build,
the layout, the text-sizing policy or the scale moved since the frame that held it), so the frame
asked for withdraws the segment in reconciliation. A premise moved during the holding frame's own
sampling is found by that frame's revalidation before drawing (`reconcile_for_segment`), which
withdraws the segment and moves the generation. Never while it waits. Only a frame that runs
starts the next quiet period (`occluded_frame_drawn`). The owing follows every
change of sight (`follow_sight`: each window snapshot, the visibility edge, each session notice):
a window whose frame would no longer be shown owes nothing, one that owes keeps its quiet period
through any snapshot, and one that owed nothing starts one. A frame drawn while the window is
unseen is marked so in its `PendingFrame`; the surface refusing or dropping that frame, and no
other, ends the owing until the window is seen again. A hidden presentation's redraw request and
its dropped-frame retry raise no redraw flag and wake no host. The rule records what ADR-0357
leaves open, that a covered window's uncovering shows the frame of before the covering. **Tests**:
`an_occluded_window_draws_its_change_in_exactly_one_frame`,
`a_covered_window_owes_by_its_sight_on_every_snapshot`, `a_late_wake_still_draws_the_owed_frame`,
`an_owed_frame_the_surface_refuses_is_not_drawn_again`,
`a_covered_window_owes_nothing_while_its_session_is_locked_or_asleep`,
`a_covered_window_beside_a_shown_one_is_asked_for_its_owed_frame_alone`,
`a_change_between_pumps_is_still_owed_its_frame`,
`a_held_owed_frame_is_asked_again_once_its_text_is_answered`,
`a_held_owed_frame_keeps_no_loop_turning`, `a_moved_premise_asks_a_held_owed_frame_again`,
`a_covered_window_is_delivered_no_frame_it_did_not_ask_for` (`flui-testing`, `occluded_window`);
`a_hidden_window_raises_no_redraw_flag`, `an_owed_frame_is_refused_by_its_own_settlement_only`,
`a_hold_leaves_the_owed_frame_due`,
`the_owed_frame_is_asked_of_its_window_and_not_of_the_wake_deadline`,
`the_owed_frame_is_drawn_only_by_its_windows_served_frame`,
`an_owner_work_item_asks_the_covered_window_for_its_owed_frame`,
`a_window_installed_covered_is_asked_for_its_owed_frame_by_the_install` (`flui-runtime`,
`occluded_frame`); `a_held_instant_is_asked_again_once_its_outcome_moved_on` (`flui-runtime`,
`occluded_frame` unit tests).

A sink that cannot answer within the call (the threaded raster placement) answers `Queued`, or
`QueuedReplacing` with the stamp of the unrendered frame the new one replaced in its inbox, whose
record folds then, so a presentation keeps no more records pending than the sink holds frames.
The UI runtime then keeps a `PendingFrame` for the frame, captured when it was submitted: the
tree revision it was painted from, its input regions, the layer reads parked for its scene, its
haptic cut and its segment's span. The host later hands the raster side's
`FrameSettlement { address, epoch, verdict, counters, fault }` to `UiRuntime::settle_frame`, which
applies that verdict to the record its address and epoch name, by the same code an inline verdict
runs, so the settlement commits the frame it names and not the tree as it is by then. Its
`counters` are the raster counters the frame settled with (`FrameSettlement::counters`), which
the runtime records on the frame's `FrameSnapshot::raster`; a sink that presents a frame inline
hands them over through `FrameSink::take_raster_counters`, which the runtime asks once the
sink answered the frame inline, and a sink that reports none keeps its default `None`. Its
`fault` is the `GpuFault` the GPU refused the frame's work with (`FrameSettlement::fault`,
ADR-0460 §2); an inline sink hands it over through `FrameSink::take_gpu_fault`, asked beside the
counters. A verdict with a fault is reported as `FrameFailureKind::GpuFault` after the verdict's
own consequences (its retry armed, its own report delivered), and the frame counts once into
`consecutive_failures`: a frame its verdict counted (`Failed`, `DeviceLost`) is reported with the
streak as it stands, a retried one is counted by the report
(`each_verdict_with_a_gpu_fault_reports_it_with_the_frames_count`). A frame
the sink replaced in its inbox folds when the frame that replaced it is queued (`QueuedReplacing`), and
records still queued before a settled one fold into it (the raster side settles a slot's frames
in order, except that a render still running when its executor dies settles after the inbox frame
the death settles `Failed`); their layer reads wait for a later scene. A frame its host dropped
undrawn (`Skipped`) leaves alone: one queued before it may still be drawn, so its record stays. The
version it held is offered again at once, with no streak and no backoff; one painted from an older
tree owes nothing while a pending frame or an armed retry shows the current one. A settlement no record
matches is `SettleOutcome::Stale` (ADR-0305 §4). The frame's
telemetry is recorded against the `FrameTelemetryCut` taken at submit: its own frame id and only
the inputs stamped before it; a frame that fails inline meanwhile takes only the inputs stamped
since (`FrameTelemetryCut::after`).
Pointer input and OS drag hovers held for a commit replay, pointer input first (ADR-0211 §16),
at the commit of the tree the first of them was held at or of a later one, once the tree answers a hit test: a
loop that always has a frame in flight is never committed while it animates, and hears a press one
frame late (`PresentationState::held_input_is_due`). An older frame's settlement leaves the input
for the later frame, and asks for a repaint when no later frame is
still pending. Pinned by
`a_queued_frame_settles_by_its_stamp_and_a_stale_settlement_is_ignored`,
`a_settlement_commits_the_revision_its_frame_was_painted_from`,
`a_later_settlement_folds_the_frames_it_superseded`,
`two_hundred_skipped_frames_leave_no_backoff`,
`the_newer_of_two_skipped_leaves_the_older_its_answer`,
`an_older_skipped_frame_leaves_its_debt_to_the_newer_one`,
`a_replaced_frame_folds_by_its_stamp_and_never_the_frame_being_rendered`,
`held_input_waits_for_the_settlement_that_commits_the_tree`,
`held_input_waits_for_no_tree_later_than_the_one_it_was_held_at`,
`a_held_drag_waits_for_no_tree_later_than_the_one_it_was_held_at`,
`input_a_panic_left_held_replays_at_the_next_commit`,
`held_input_behind_a_failed_frame_asks_for_the_frame_that_shows_the_tree`,
`a_settlement_leaves_input_held_while_the_presentation_is_not_committed`,
`a_failed_frame_takes_the_inputs_stamped_since_the_queued_frame` and
`a_failed_frame_leaves_a_queued_frames_inputs_to_its_settlement`.

### `AnimationRegistry` controllers tick at the frame's timestamp

Playback/debug progression is [ADR-0176](../../docs/adr/ADR-0176-presentation-animation-playback.md).
Host/application Normal/Preserve policy and rebasing are
[ADR-0195](../../docs/adr/ADR-0195-presentation-motion-policy.md). Their loading
feedback consumer is [ADR-0192](../../docs/adr/ADR-0192-accessible-loading-motion.md).
Registry ownership/topology and notification custody retain their separate
animation/foundation authorities; clock projection does not create a second driver.

The UI runtime's `AnimationRegistry` ticks at the timestamp the
pump's `FrameClockSource` returned (`raw_frame_time` reads it for the
frame's duration, relative to the UI runtime's start), so a controller advances by
frame time, not by whenever the tick happened to read the wall clock. A frame
driven outside a pump (a bare `draw_frame`/`render_frame` in a test) reads the
UI runtime's `ClockSource` (the wall clock for `ClockSource::Platform`, or
`ManualClock` for `ClockSource::Manual`). The public
`one_pump_shares_its_selected_time_across_parent_and_child` row distinguishes
this selected timestamp from a host clock moved by an earlier callback.

Each presentation maps that one raw time through its own
`flui_animation::MotionClock` before ticking its registry, so the time a
registry sees is finite and never runs backwards: a frame timestamp earlier
than the previous pump holds the animation
(`a_backwards_frame_time_holds_the_animation`). Each presentation
can change its own rate, pause or step through its exact agent window's owner
inbox ([ADR-0176](../../docs/adr/ADR-0176-presentation-animation-playback.md)).
There is no process-wide time multiplier or scheduler ticker controller path.

The presentation keeps one driver-bound registry for its lifetime. A bound
controller requests its first frame through its live seat, including a restart
whose directional status is unchanged. The frame capability holds only the
scheduler's weak wake edge, a weak window and the presentation's revocable
lifetime. A retained registry cannot wake surviving windows after its owner
closes (`closed_presentation_animation_cannot_wake_a_surviving_window`).
Registry callbacks and outgoing
capture retirement occur outside borrows. The public pump row
`starting_an_idle_presentation_animation_requests_its_first_frame` asserts
the request before pumping and then observes completion through that driver.

`agent_playback_drives_independent_windows_and_one_paused_step_frame` drives
two real runtime presentation registries at different rates, then observes
paused frame production and one addressed step frame without sibling demand.
`agent_motion_sets_rate_and_steps_a_paused_window` pins whole-request validation
and closed-window refusal through the public agent handle.

Hidden presentations and disabled frames do not invoke controllers or create
animation continuation demand. Each pump withdraws stale animation demand when
the presentation cannot advance a running animation. Explicit agent steps use
host demand, so an accepted inspection frame survives pausing or completion;
independent widget-build demand remains deliverable.
Their clocks still observe raw time, so the first visible frame catches up
instead of replaying hidden frames.
`gated_presentations_hold_samples_then_catch_up_when_visible` pins both gates
through the runtime frame producer for tween, repeat and spring, including
exactly-once terminal status and future delivery. The addressed step row above
also checks a completed run's inspection frame and an independent root rebuild.

Playback requests admitted by an animation listener stay in the owner inbox
until the next pump's idle boundary. The current traversal retains its selected
time for every presentation. `step_during_a_tick_applies_next_frame` drives the
public pump and addressed agent handle with a manual clock: a compound pause
and step remains unanswered during the current frame, advances only its target
on the next frame and leaves sibling continuation independent. Moving inbox
delivery to the end of the current frame fails the pending-answer assertion.

Stopping is terminal for frame eligibility even if the host later reports
`Resumed`. `a_stopping_realm_ticks_no_presentation` retains active registry
owners in two presentations, stops through the public runtime entry and pumps
past both deadlines. Source evaluation and displayed values stay held; removing
the stop entry's lifecycle commit fails the same scenario.

### `AnimationRegistry` ticks with the pipeline, after the frame's tasks

Scheduler tickers are retired under ADR-0175, and the scheduler keeps no frame-callback lane
(ADR-0368). A frame polls its ready async tasks first; the UI runtime's `AnimationRegistry` is then
ticked by `draw_frame_entered` before a new presentation segment, ahead of that segment's build.
A controller's listener that spawns a task therefore sees it polled at the next frame's begin, not
this one's. The registry is separate from the animation registry, so a controller has no second
ticker admission. Registered text preparation retains its
original tick and resumes only its layout/fixpoint tail; an intervening pump does
not advance that controller or reenter its widget build. Healthy presentations
can enter their own new segments. The public row
`an_animated_size_resumes_its_original_tick_after_host_service_yields` pins the
retained tick and resulting fractional glyph/IME geometry.

### Addressed dispatch retains redraw demand across unwind

**Rule.** An owner-thread operation that may run user mutation follows
`catch dispatch → request the resolved presentation's redraw → resume the
original panic`. Graph-addressed `SignalWrite`, active-presentation keyboard
dispatch and presentation-addressed IME dispatch all use this ordering, as the
pointer path already did. A partial signal commit can therefore become visible
on a later frame even when its callback unwinds; the operation never redirects
demand to the primary or wakes an unrelated sibling.

The `SignalWrite` command callback is `FnMut`, although it is invoked at most
once. Its envelope stays owned outside the caught invocation. Redraw demand is
durable before a successful callback's captures are destroyed; after a callback
panic the envelope is destroyed under containment and the callback's panic is
the one resumed (ADR-0281 §3). A stale command likewise rearms an existing
FIFO tail before destroying its envelope. If a tail arrives concurrently while
that destruction is blocked and its ingress wake fails, a caught destructor
panic retries the shared delivery debt before it resumes. This prevents framework
state from being stranded even though Rust cannot recover from two panicking field
destructors inside one aggregate's generated drop glue.

Every command and input-redraw wake has UI runtime-scoped delivery debt shared by
the UI runtime and every `UiCommandSender`. Each wake takes the next ticket of a
`u64` counter in one atomic update that also publishes it, and only a wake that
returns acknowledges its own ticket, the acknowledged count rising to the newest
one seen. An older overlapping successful wake therefore never erases a newer
failed delivery; exhausting the counter is a `BUG:` panic, unreachable in practice. Later command
ingress or a completed owner-inbox drain retries the newest unacknowledged
ticket; no retry is promised without a
later host opportunity. A send refused because the bounded inbox is full is
also a host opportunity: it retries existing debt before returning the rejected
command, because otherwise no successful ingress could reach the wake path.

A queued `HotReload` follows the same failure ordering. If reassembly or its
frame-request callback panics, partial tree changes retain redraw demand and a
fresh owner wake is attempted before the first panic resumes. A failed retry
keeps shared delivery debt for the next ingress or owner boundary. The accepted
FIFO tail is neither discarded nor executed inside the failed turn. This does
not roll back reassembly or promise a host turn after every delivery fails.
`failed_reload_wake_rearms_the_accepted_tail` and
`competing_reload_wakes_preserve_the_first_failure_and_retry`, and
`reassemble_failure_keeps_priority_over_a_failed_rearm` exercise the real
widget reassembly callback with a queued agent read.

This is continuation safety, not rollback. Arbitrary external effects remain
the application's responsibility. Pinned by the panicking secondary-presentation
signal command, command-capture destructor, and addressed keyboard/IME tests.

Today the first panic still leaves the dispatch boundary after the continuation
above. ADR-0258 (accepted, not implemented) ends that: each owner operation is
contained on its own and reported once as `FrameFailureKind::CallbackPanic`
through `UiRuntime::report_contained_panic`, the runtime goes back to its slot
and the FIFO tail runs; only a terminal failure (the last runtime closing, or
loop exit) leaves, and it goes to the host's terminal slot, to resume with 101
after the exit flush. The continuation rules here stay as they are; what
changes is that the panic stops after them instead of resuming.

Runtime and scheduling topology, including background execution
(`execution`), is designed for Rust (ADR-0027); ADR-0047 records its design.

### Agents read the committed tree through the owner inbox

**Rule.** `UiRuntime::dev_agent_window` vends a `flui_view::dev_agent::AgentWindow`
(`Clone + Send + Sync`) for one presentation. Every call goes through a `WindowLease`, which
`AgentWindow::lease(role)` asks the owner for (ADR-0421 §1): `WindowLease::call::<M>` takes any
window method of the protocol's one method table (`flui_protocol::method::WindowMethod`, the rows
marked `Agent(window)`), enqueues it as one `UiCommand::Agent` on the UI runtime's bounded inbox
and returns an `AgentAnswer` the owner fills at its next drain, a frame boundary. The owner opens
the call by its method's type (`serve_lease_call`, generated from the same table) and serves it
through that method's `Serve` impl, in `agent_serve.rs` or a module beside it (`agent_audit.rs`,
`agent_perf.rs`), which answers now or parks the reply and answers later. The one call that is
no window method, `session.holds` asked through the lease (`WindowLease::holds`, ADR-0421 §6),
is opened first (`WindowCall::open_holds`) and answered in the drain that takes it
(`serve_holds`), waiting for no frame: `UiRuntime::lease_holds` reads the lease's record
(`Leases::record_of`), the input it holds (`AgentInput::held_by`), and sets `input_queued` while
the lease has a job queued or playing (`AgentInput::has_work_of`) or an act held
(`HeldActs::holds_for`). A panic while it reads is answered `platform` before it continues.
`run_window_method` does what every method shares: the presentation lookup, panic containment,
the record of issued handles and the conversion of an `AgentError` to the protocol's
`ErrorObject` with its handle. A row whose effect is `Annotates` (`overlay.show_build_status`,
`overlay.set_debug_overlays`) takes another route: the dispatch sends it to its `Annotate` impl
through `run_annotation`, whose handler is handed the presentation's `Annotations` (its
`BuildBanner` and the debug overlays asked for) and its parameters and nothing else (no
`ServeContext`, runtime or presentation), under the same lookup, containment and error conversion, and the frame
a change owes is requested once the answer is sent. `run_window_method` asserts at compile time
that its method does not annotate (a post-monomorphization error, so a build reports it and
`cargo check` does not). A table method this runtime does not serve answers
`not_supported`, and `window_answers` lists the ones it does, so a session advertises only what
it serves; a method added to the table without a `Serve` impl, or an annotating one without an
`Annotate` impl, does not compile. A read projects the pipeline's semantics owner
as it stands after the last committed frame (`flui_semantics::SemanticsOwner::read_wire`); an
action is resolved against that same tree and dispatched through
`PresentationState::dispatch_semantics_action`, the path an assistive technology's action
takes. An action's `Ok` means it was delivered to the element's semantics handler, not that its
effect happened: a `GestureDetector` runs a semantics tap synchronously inside the drain, so the
callback has run when the reply arrives, and what it changed reads in the tree committed by the
next frame. No lock guards per-node state: the owner reads its own tree on its
own thread, and the agent's side holds only its channel ends and the record of handles its reads
reported, which tells `gone` from `unknown_handle`. The record keeps the newest count
reported per render slot, so it is bounded by the slots the presentation has used, not by how
many elements came and went. Element handles are render objects' names (`SlotName`, ADR-0565 §4), scoped to the one
presentation; a server that spans windows keeps its own table over them (ADR-0095 §3).

**Leases.** A lease is one client's standing in one window (`agent_lease.rs`, ADR-0421 §1, §2),
and the window's `Leases` table on the owner thread is the one record of what each client holds:
a `Lease<DriverHolds>` in the driver's seat and up to `MAX_WINDOW_OBSERVERS` (7)
`Lease<ObserverHolds>`, at most `MAX_RUNTIME_OBSERVERS` (32) observers' leases over the runtime,
and at most `MAX_RUNTIME_LEASES` (256) leases of any role, the 257th open refused `busy`. A
lease holds its perf span, its recordings (at most 4, and observers at most 6 of a runtime's 8,
so a driver's start finds a place) and its subscriptions (at most 16); the driver's also holds
the clock rate it set and whether it emulates the preferences of the window, and its synthetic input, held acts and queued injections are kept by
`AgentInput` and `HeldActs` under its `LeaseId`; `session.holds` reads all of it through
`Leases::record_of`, which names every field of the lease's holds, and `AgentInput::held_by`.
`Leases::overlay` names the lease whose build
status the window draws. A role a method needs is the protocol's (`ClientRole::may_call`), read
when the call is served. A lease is admitted by delivery: `AgentSide::open_lease` puts it in the
table and hands it to the asker, and one whose asker went is taken out in the same turn with no
end queued; the driver's seat is read from the table in the order the inbox gives, so a second
driver is refused `not_driver` until the first one's end is served. A lease is admitted only
with an `EndPlace` kept (`UiCommandSender::keep_end_place`), one of `MAX_RUNTIME_LEASES` places
beside the inbox's capacity, and the inbox is a channel of both, so a lease's end always has
room and a command's send allocates nothing. Ending a lease (`WindowLease::end` or its drop,
which never unwinds) sends `UiCommand::AgentLeaseEnd` with that place, which follows every call
the lease sent; the drain gives the place back when it takes the end. `AgentSide::end_lease`
takes the lease out of the table first, then releases each item contained (`FirstPanic`): the
clock's own rate, the preferences it emulated, the overlay it set, its input, its parked requests answered `gone`, its span,
its recordings and subscriptions, then the end of its stream; a release that redraws marks frame
demand. A close, and the runtime's drop as it withdraws each window, end every lease through
`AgentSide::end_leases_of` before the jobs parked on it are answered `gone`: each recording's
`end` row and the `window.closed` event its subscriptions select are pushed past the stream's
bound first, and a recording's end runs no tap of the application, so a reader sees the last
line before its stream finishes. Each lease's stream (`LeaseLines`) holds 1024 lines: one that
falls behind has the overflow counted and the next line that fits is preceded by
`events.gap { missed }`. Pinned by
`a_close_ends_a_recording_with_its_end_row_and_answers_a_parked_wait`
(`src/ui_runtime/tests/lease_table.rs`) and `tests/contracts/agent_service.rs`.
**Locate and actionability.** `element.locate` and `element.actionability` are served like
`window.snapshot`. A locate resolves the locator over the committed tree
(`SemanticsOwner::locate_wire`) and records the handles it reports like a read, and
`element.locator` answers the other way, a locator for a handle
(`SemanticsOwner::derive_locator_wire`, ADR-0497). A
`element.perform_action` whose target is a locator resolves it in the same owner turn that runs the
action, so the element acted on is the one the locator matched on the tree the action starts on:
while nothing matches it is held as a gesture is, and answers `not_found` (retry when it appears) at
its deadline, and a strict pick that matches several is
`ambiguous` with the outlines of up to 10 candidates. An actionability job runs three steps, none inside another's borrow: the semantics owner
says where the pointer would land (`actionability_point`), the render tree's pointer hit-test runs
there (render objects are user code, so never under a semantics borrow), and the owner reads the
facts against the path found (`actionability_wire`). A hit-test the render tree cannot serve
(`TreeBusy`) answers `RenderTreeBusy` (`busy`, retry `soon`); a render object that panics in it
answers `HitTestPanicked` (`platform`, nothing ran) first and its panic then continues on the
owner, as an action's does. `stable` needs bounds from an earlier call: `AgentStability`, on the
presentation, is the one owner of what every reader (a held act, a poll) saw of an element, and a
comparison counts once a terminal frame has run since (the presentation's tree revision moved) or
while the presentation has no work pending that could still move the element. The first call for
an element answers unstable; every later call at the same revision with work pending reads the same
tree and answers what the comparison across the frame into that revision did, so two readers of one
frame are told the same. A comparison made only because the presentation was idle is not replayed
once work is pending: that work may move the element on the next frame, so no act passes on it.
Unknown stability holds an act back, but its answer names a check the committed tree fails
outright before `stable` (`ActionabilityRead::compared`). Pinned by
`src/ui_runtime/tests/agent_locate.rs`, `agent_stability.rs` and
`tests/contracts/agent_gestures.rs`
(`a_last_attempt_on_a_turn_without_a_frame_names_the_check_that_failed`,
`stability_answered_while_idle_does_not_pass_an_act_once_work_is_pending`).

**Act and read.** `element.perform_action` with a `snapshot` takes the committed tree
as the before-snapshot (`SemanticsOwner::snapshot_wire`), serves the action as one without it, parks
the reply on the presentation (`agent_reads`, at most 256) and requests a redraw. The reply
completes in `drive_frame`, right after the frame the effect landed in (before the commit anchor), by diffing
the new tree against the snapshot (`TreeSnapshot::delta_to`): appeared, gone and changed nodes
(name, value, description, state, actions; bounds only when asked), a role change counting as
appeared, capped at 256 entries with `truncated`. A presentation that closes first answers each
owed reading with the effect its handler answered, and `readback_failed` when a
snapshot was asked for. A gesture's answer waits in the same place for the frame after its input
or its semantics action, and carries the end of its act's promise (the deadline, and the time its
input takes to play past it; for a semantics action, which has run, a second from then in a window
that draws and no time in one that does not): an owner turn without a frame a frame's time past it answers it
without the reading (`UiRuntime::expire_act_reads`), and that instant wakes the owner, so a window
that stops drawing after the input played still answers by the deadline; in a window that draws,
the drain that opens a host's wake leaves the reading to that wake's frame (`Frameless`, below).
Pinned by
`src/ui_runtime/tests/agent_act_read.rs`, `crates/flui-semantics/tests/delta.rs` and
`tests/contracts/agent_gestures.rs`
(`an_act_whose_window_stops_drawing_after_its_input_played_is_answered_by_its_deadline`).

**Injected input.** `input.inject` and `input.release_actions` reach the owner through the
window's driver lease (the call carries its `LeaseId`) and are refused `not_driver` through an
observer's (ADR-0421 §1). The sequence is planned once with `flui_protocol::input::plan`, the
one planner the driver's OS lane plays too, whose bounds and refusals are the protocol's, and
lowered by `input_lowering` into the events a window takes (`input_lowering::lower`, which refuses
the whole sequence, adding only what the window cannot deliver: a key that is no W3C name nor
text, a composition caret outside its text). The same module holds the held
input that steps each lowered input into the `PlatformInput` a platform would deliver
(`PressedInput::step`): one event for a pointer, wheel or key input, and for a trackpad step the events of
the two streams a platform reports a trackpad as (ADR-0217 §4), a `PanZoom` of the cumulative
pinch and rotation and a precise `Scroll` with a phase for a pan, each stream started by the
first step of its kind and ended with the gesture; a step outside a gesture, a gesture begun
inside another and a pinch that takes the cumulative scale out of the positive finite numbers
fail where they play, at their tick. The scroll or trackpad gesture under way has one owner, the
agent's device in the window (`AgentDevice`, ADR-0410): a trackpad gesture begun, or the scroll
gesture a wheel opens with a phase and has not closed with `Ended`, `Cancelled` or
`MomentumEnded`. The window's driver lease plays through that device and `host_input` keeps one
for its sequence, since a window keys a device's scroll and pan-zoom by the device and every
lowered pointer is of `DeviceId::AGENT`. The device carries one gesture at a time: a scroll or any
trackpad step of one source while another source's gesture is under way fails at its tick
(`invalid_argument`), and a pointer's cancel, which withdraws the device's streams in the window,
takes the gesture back ahead of itself (`AgentDevice::take_back`). A release takes it back when a
source of its lease began it and
counts it in `ReleasedInput::gestures`. The gesture is the device's side of it: a window that ends
its own record first (a latch idle past its time, focus lost, a pause) leaves it under way.
The other player of the held input beside the agent,
`input_lowering::host_input`, plays a sequence whole,
from a fresh held state, into `HostInput` rows (each input at its tick's start plus its offset,
a `Frame` at each tick's end, the agent's pointer ids and device), and refuses a sequence that
ends holding a pointer, a key or a scroll or trackpad gesture under way
(`LoweringError::LeftHeld`, which counts each), since only a lease keeps held
input between sequences (for the same reason a pointer that goes down before a move of its own in
the sequence is refused, where the lease would press it where an earlier sequence left it);
`flui-testing`'s tester with no agent plays those rows. `agent_input.rs`
keeps what only a lease does with held input (its release, the mark an act takes as it starts,
the let-go of what the act pressed since) and the queue; it queues the lowered script
on the presentation (`agent_input`, at most 64 jobs holding at most twice the plan's
`MAX_INPUTS` planned inputs together, then `InputQueueFull`, `busy`). The frame that plays a
job is asked for before the job is queued: the wake reaches the platform, user code, and one that
panics leaves nothing queued, so the panic's answer is what happened. `drive_frame` advances
the queue once per frame boundary, after the commit anchor, on the plan's timeline: a tick starts
at a boundary, each input goes out at the first boundary at or past its offset in the tick,
stamped with the instant the plan gives it, and the next tick starts at the first boundary at or past
the tick's end unless the ending tick started or delivered an input there, so a boundary delivers the
inputs of one tick and a release follows a move by a frame at least. An input goes in through
`handle_input_from`, the path the platform's input takes (`handle_input_on`), marked as the
agent's; each event is contained so one handler's panic does not keep the rest out, and the wake
for the next tick and the parking of the answer run inside the same containment, after the
input, so the first panic continues once all went in. What the driver lease holds (contacts down,
keys pressed) is kept under its `LeaseId`, and the scroll or trackpad gesture under way by the
window's one `AgentDevice`. A release cancels the lease's contacts and lifts its keys, the latest
to go down first, and ahead of them takes the device's gesture back, each stream the window was
told of cancelled, in two cases: a source of this lease began it, which the release counts in
`ReleasedInput::gestures` (a lease that opened a wheel's gesture and pressed nothing answers
`pointers: 0, gestures: 1`), or the release cancels a contact, since that cancel withdraws the
gesture in the window, and then a gesture `host_input` began is taken back and counted by neither.
A lease's end is served in the order the inbox gives (above): a call asked through the lease was
enqueued before its end, so it is taken first, and work still queued through the lease when it
ends is answered `LeaseEnded` (`gone`). The last tick parks the reply as an act's
reading (`ReadingOwed`), so it is answered once a frame has passed since that input, with
`observed`, the window's journal entries its ticks made. A failure part of the way answers
`InputPartial`, the failure's code with a `partial` effect counting the ticks that went out in
full, whenever an event of the sequence reached the window: none in full included, since the
tick that stopped may have sent inputs ahead of the one that stopped it
(`Injection::stopped_by`). A failure with nothing sent is the failure alone. What the ticks
before it pressed or began stays held after an `input.inject`, until a release, and an act lets
go of what it pressed since it started (`PressedInput::let_go_since`). A window that closes
answers its queued input `gone`. Pinned by `tests/contracts/agent_input.rs`, `agent_service.rs` and
`input_lowering.rs`.

**Gestures.** The agent answers every `element.*` gesture on the synthetic and semantic paths
(ADR-0400 §2; `agent_gesture.rs`, `agent_scroll.rs` for `scroll_until_visible`), and refuses the `os`
path, which the driver composes with its lane; every gesture asks `takes_semantic_path` before it
is held, `scroll_into_view` (a semantics action alone) included, so a path a call requires and the
gesture has no form on is refused `not_supported`. A gesture is a held act (`agent_held.rs`): the
presentation's `HeldActs`, at most 64 (`TooManyActs`, `busy`, refused before anything of the act
runs), is the one owner of every act it holds. An act is attempted when it is served, at each frame
boundary before injected input goes on (`AgentSide::advance_held_acts`, so an act that passes
injects its first tick at that boundary), and on an owner turn without a frame once its deadline
passed: every held act's deadline wakes the owner (`AgentSide::next_act_deadline` in `next_wake`),
so a window that draws nothing still answers it. A window that draws leaves what is overdue (a held
act, the input it queued, the reading it owes) to its next frame, as the headless host's frames do:
a native runner's wake drains its inbox (`UiRuntime::drain_owner_inbox`) before it frames, and
that drain answers only a window that draws no frame (hidden or covered, or the runtime runs none;
`agent_held::Frameless`), so a last attempt that passes plays on the wake's frame and the reading
it owes is taken at that frame's end; `pump_background`, which runs no frame, answers every window.
Pinned by `tests/contracts/agent_gestures.rs`
(`a_last_attempt_that_passes_plays_on_a_host_that_drains_before_its_frame`,
`a_reading_an_act_owes_is_taken_on_a_host_that_drains_before_its_frame`). While any act is held the
window asks for frames,
the frame asked for before the act is held or its input queued. An answer or a wake after an
attempt runs inside the pass's `FirstPanic`, and `after_turn` evaluates the parked waits inside it
too, so the first panic of a turn continues; a parked wait asks for the frames it counts before it
is parked, and the answer pass contains each window's wake, so a wake that panics parks nothing and
leaves the next windows' waits answered. The stability check remembers the two elements each
held act reads and room for polls beside them (`AgentStability`), forgetting the element read
longest ago.

An agent aims at points of the window's content, the page of a popup past its edge among them. Injected input
is sent where a system would report it (`AgentSurfaces`): to the popup shown at its point, in the coordinates
of that page, and a contact or a scroll in phases to the surface it began on until it ends. A cursor that goes from one surface to
another sends the first a `Leave`, and the agent has one, as it is one device. The hit test of the actionability check finds the
page too, and the journal names each point where it is in the window.

An act's deadline is a promise: every act is answered by it, the input it queued included (an act
that types moves it on, once, by the time its focus takes to play and to show). The
input an act queues (a gesture's injection, `type_text` and `press_keys`, a scroll step) carries
the act's deadline. At the first pass at or past it (an owner turn without a frame in a window
that draws none, after the acts whose deadline passed are attempted; a frame boundary, after its
input went on, so the input
a last attempt queued on that frame starts on it) input none of whose ticks started is withdrawn
and the act answers `timeout` (`InputTimedOut`, retry `soon`), nothing played; input under way
then has its play time past the deadline (`Script::plays_within`, the bound the reply counts,
ADR-0288 §4), and still running then, because its window stopped drawing, stops where it is and
answers `timeout` with the ticks played. An act's input is a gesture whole: when it stops before its
last tick, its deadline passed or a tick failed, what it pressed and still holds is let go at once
as `input.release_actions` lets go (the contacts it put down cancelled, its keys up, the latest first), a
button it pressed on a contact the lease already held down released with the contact left down,
and what the lease held before it started stays held, button by button (`PressedInput::let_go_since`),
but for the scroll or trackpad gesture under way when a contact is cancelled, taken back ahead of
the cancel, so
the lease's next gesture
through the same source presses again. Until then the input's deadline is a wake of the agent
(`next_act_deadline`), so a window that draws nothing answers its acts on time and nothing plays
once it draws again. `input.inject` carries no deadline: its asker bounds its own reply, and what
it leaves held, stopped or not, stays with its lease. Pinned by `tests/contracts/agent_gestures.rs`
(`an_act_stopped_mid_play_lets_go_of_what_it_pressed`).
An attempt resolves a locator again in the application (none holds on, several under a strict
pick answer `ambiguous`, counting every match and naming the first ten, by
`flui_protocol::locator::resolve_strict`, the rule `scroll_until_visible` and the driver follow too),
reads the element's actionability as `element.actionability` does (the
same `actionability`, its stability included), and performs once every check passes, or only
attached under `force`: the sequence `flui_protocol::input::gestures` composes from that frame's
point and the part of the element the window shows (`flui_semantics::ActionabilityReading::shown`;
the whole bounds only where none shows), with what the call leaves unnamed (a long press's hold, a
stroke's speed and least length) taken from the window's own gesture settings by
`window_defaults`, each rule stated there, a long press at most `Defaults::LONGEST_LONG_PRESS_MS`,
which the reply bound counts (a long press the window would need longer for is refused, naming the duration
to give). A tap, a double tap and a drag play with the window's primary pointer
(`agent_gesture::primary_pointer`: a touch contact on Android, iOS and Fuchsia, a mouse elsewhere,
`Defaults::pointer`), so on a touch platform a tap is a touch and a drag scrolls what a finger
scrolls; a long press, a swipe, a fling and a pinch are touch gestures everywhere. The audit's
`target_size` judges by the same pointer's minimum and names it. What the shared composer refuses
it refuses for every composer: a drag no longer than the primary pointer's pan slop
(`Defaults::min_drag`), a fling whose window-chosen stroke is over in fewer than the two moves a
release velocity is measured from (naming the distance or velocity to give); the agent also refuses
a pinch whose scale change does not pass the window's scale slop. A drag holds still before it
lifts (`SWIPE_SETTLE_MS`), so it is dropped where it ends, not flung. The sequence is injected
through the call's lease as `input.inject` is, or on the semantic path
the semantics action that does the same (a primary tap invokes; a focus before text or keys
focuses). The deadline is the act's own timeout on the presentation's clock; the attempt at or
past it is the last, and answers the check that failed (`NotActionable` with `failed` and
`covered_by`), `not_found` or `gone` when it does not perform. An act is dropped as it is answered,
so nothing it would send goes out after its answer; an act nobody awaits is dropped unanswered; the
lease an act injects through being let go answers it `gone`, as does the presentation closing; a
panic in app code an attempt reaches (a hit-test, a semantics handler) answers the act once, with
the step that failed, before it continues
(`app_code_that_panics_in_a_held_acts_attempt_answers_the_act_once`). `scroll_until_visible` turns the wheel at the scrollable's visible centre a viewport at a time,
each step an injection whose answer the next attempt waits for, until the locator resolves under
the scrollable to an element that shows, or a step leaves the scrollable's descendants where they were in
it and what took the wheel where it stood (`ScrollEnded`, `not_found`), so a scrollable that does not
move ends the search. The scrollable nearest the pointer with room that way takes the wheel, and a step
is as long as what shows of it, so nothing on its way passes unseen; one that turns what is around the
target is no longer than the target is cut off, and none is made once nothing more of the target comes
out. A call that names no direction goes the ways that the scrollables the wheel meets say bring out more
of the target (`ways_to_scroll`): those in which one hid something when the search first met it, while it
is met (`Ways`). Where all of the target shows it makes no step; where none says that it scrolls, it goes
down and then right. A direction the call names is taken at its word where nothing in the target says that
it scrolls: a guess, which ends with the first step that moves nothing in the target, or moves the target.
While no wheel reaches the target it waits, and answers `not_actionable` at its deadline.
An element that shows under a pinned header or a floating bar, found by the hit test a tap makes, is
brought to the scrollable's middle by one more step, along an axis where nothing lies over that place;
where there is none, under a dialog or at the content's end, no step is made. At its deadline a step not
played yet is withdrawn, the wheel gesture of one under way is taken back, and the window is looked at
once more, so no scroll goes out after the answer; a read of more than 4096 descendants or matches is
refused, never taken for the whole. The conversation asks every window it calls through one
lease in its role, opened on the window's first call (`Leases` in `agent/dispatch.rs`), and
counts a gesture's act timeout and the time its input plays in the reply's deadline
(`RouteTarget::holds_for`). Pinned by `tests/contracts/agent_gestures.rs` and
`tests/contracts/agent_gesture_unwinding.rs`.

`element.perform_action` is held the same way until its element is there, for its own timeout, and then
asked of it at once: a screen reader does an action without a look at whether a pointer would reach the
element, so none of a gesture's checks are made. It takes a place among the held acts while it is asked,
so a window that holds its most refuses it (`Checks::Attached`; pinned by
`a_command_waits_for_its_element` in `flui-testing`).

**Acts that type.** `element.type_text`, and `element.press_keys` with a target, are held as a
gesture is, and then until their target holds the keyboard focus (`agent_typing.rs`, ADR-0400 §2).
The committed tree answers whether it does, and only while it shows the focus the window has:
`FocusManager::transitions` counts the moves of the focus, and a frame that completed notes the
count it began at (`PresentationState::focus_drawn`). A tree behind that count holds the act for the
next frame, unless no frame is owed: a move inside a frame that the rest of it drew, or one nothing
shows, asks for no other. One held act of a window moves the focus at a time
(`HeldAct::moves_focus`), and the input starts in the attempt that passed the check, at a boundary
with nothing of the window queued ahead of it. That boundary's turn is then spent
(`UiRuntime::play_injection`), so a key pressed there is released in a later frame. Pinned by
`tests/contracts/agent_typing.rs`.

**Input journal.** Once `dev_agent_window` has made the presentation's agent slot, every input
routed to the presentation is journaled in the slot (`agent_journal.rs`): the platform's and the
agent's alike, the agent's marked `injected`, on the presentation the input is routed to (a key
on the active one). `journal_and_route` notes the entries just before `route_platform_input`,
after the input survived the lifecycle and press-commit drops, so held pointer input is journaled
once, when it is taken, and a handler that panics does not keep its input out. Each entry takes
the next sequence number, from 1, and is emitted as an `input.entry_added` event at once. The journal keeps
the last 4096 entries; `input.journal` reads the ones after `since` and counts in `dropped` those
it no longer holds. Input that is not a step a driver plays (enter, leave, a revision, a device
change, drag-and-drop, capabilities, an input method turning on or off) is routed without an
entry. The journal also counts what the platform delivered, by kind and for good, and answers both
with each read; the agent's own input is journaled and not counted, since its injection answers for
it. The counts say the same of one act on every platform. What a press or a release of a key counts
is `flui_protocol::input::counting::KeyCount`, the function a driver expects by too: a key that
types counts the UTF-16 code units of its text and not itself, and what only some platforms deliver
counts nothing. The journal leaves out a repeat and a key an input method composes with besides.
A text the platform writes into a field itself never passes the input path, so it is counted where
it is written: the presentation's text-input backend wraps a pull host in
`flui_interaction::text_input::WrittenText::counting`, which adds up what each lock on the focused
store leaves committed there, and what the presentation commits for a host that could not end its
composition; the journal adds what was written since the agent was first handed the window.
`Condition::Input` and `Condition::Typed` hold once the count they name is reached: they are
evaluated at the owner's wake the input arrived in, and a wait that names one ends at its deadline
and never `idle`, because an idle application can still be given input. An injection's answer
carries `observed`, the span of the window's entries its ticks made, measured around each batch it
sent. Pinned by `tests/contracts/agent_input.rs`, `tests/contracts/settledness.rs`, for the written
text `flui-interaction`'s `tests/written_text.rs`, and for a key `flui-protocol`'s
`tests/key_counts.rs`.

**Log journal.** Once the slot exists, every `FrameFailureReport` the runtime makes for the
presentation is also an entry of the slot's log (`agent_log.rs`), journaled through
`AgentSide::journal_failure` before the application's handler sees it: by
`deliver_failure_report` for a report delivered at once, and by `queue_sampling_failure` for a
sampling report, which is delivered later without the runtime. The journal runs contained: a
panic in it is traced and the report still reaches its handler. Each entry takes the next
sequence number, from 1, once its `window.log_entry_added` event is queued for the window's
subscribers, so the journal and the stream hold the same entries; it carries the text the
runtime's `FrameFailureDetail` keeps and nothing more. The readers' wakers run where the report
is delivered: at once for an immediate report, wherever it is made, and after the pass and the
owner checkout for a sampling report. The journal keeps the last `ENTRIES_HELD`; `window.log`
reads them as `input.journal` reads its own. Pinned by `agent_log.rs`'s tests and
`tests/contracts/agent_log.rs`.

**Recordings.** A recording is a hold of the lease `recording.start` was asked through
(ADR-0421 §1). The owner starts it as a tap of the runtime's (`agent_record.rs`), beside the
application's own, so it covers every presentation of the runtime, and answers with the window
it was started on, its number there and the header `recording_start` gives, in the recording
format (`start_to_wire`, in the hidden `__runtime` seam with `flui-testing`). The tap converts
each row and writes it to the lease's stream as a `recording.row` event: a row with no room is
counted, the next that fits is preceded by a `gap` row, and the `end` row goes in past the bound,
counting the stream's losses with the tap's.
`recording.stop` names the window and the number, finishes the tap
(`InputTapHandle::finish`, so the rows admitted before it go out first) and answers the summary
counted as the rows were written. A recording also ends with its `end` row when its window
closes, before the lease ends, and with none when its lease ends, since its reader went. A tap
removed before its `end` row ends without one, so a reader never waits on a recording nothing
fills. At most 8 per runtime, 6 of them held by observers' leases and 4 by one lease
(`TooManyRecordings`, `busy`). Pinned by `observers_hold_six_of_a_runtimes_recordings_and_a_driver_finds_a_place` (`src/ui_runtime/tests/lease_table.rs`) and
`tests/contracts/agent_service.rs`.

A recording of the `native` layer also joins the `NativeLines` the host attached
(`UiRuntime::attach_native_journal`), the fan-out its backend journal sends its lines to (a
runtime nobody attached refuses the layer `not_supported`). The fan-out is shared with the
journal's thread, so it is behind a mutex that is held only to queue or keep a line, never across
a waker: the queues it filled are woken after it lets go. It keeps each stream's header and last 64 setup
lines in both forms, of the rows about one state the last of each kind (a read that failed leaves
the last one observed), so a recording that joins later begins each stream with them, after a
`gap` for what the bound let go, and `wants()` tells the journal which forms of an ordinary row
the live recordings want, so a form nobody wants is not made. Native lines share the
lease's stream but take at most 768 of its places: past that a line is counted against its
stream, and that stream's next line, or the recording's end, is preceded by a `gap` line, so a
flooding backend never costs the input a row. The rows reach the connection as `recording.native_line`
events, counted apart as `native_lost_rows`.

**Waits.** `wait.until`, `wait.settled` (`Condition::Settled`) and `wait.frames`
(`Condition::Frames`) park a condition on the presentation (`agent_waits`) instead of polling it.
A condition that holds without reading settledness is evaluated when it arrives, so one that
holds already answers at the drain; after each frame `drive_frame` ran, which also counts that
frame for `Frames`; and at every owner wake that ran none (`drain_owner_inbox`). The tree part
of a condition is a pure function of the committed tree, read once for each state the tree is
in (`flui_semantics::Watch`), so a wait parked on an idle window costs its turns no walk of
it. A condition that contains `Settled`, every wait's timeout and the idle end are answered
only from the list of what keeps the application from being idle (ADR-0400 §3, below), so
no host's answer can be made from a half it does not see. A condition that counts frames asks
for a redraw while it is parked, because an idle window presents none. The deadline is on the
presentation's clock (a manual clock expires it deterministically) and is a wake of the list
(`UnsettledCauses::wake_at`), so a window that draws nothing still times out; a timeout is an answer,
ending `unsatisfied` with the last observation and the causes. The window closing answers `gone`,
unless the close is what the wait held out for: its `window.closed`, or the input that closed it.
A tree that cannot be read keeps its waits parked for the frame that mends it, and
a wait that ends on one still broken answers `platform`. A presentation holds 256 waits:
the next is refused with `TooManyWaits` (`busy`, retry `soon`), never dropped and never in
place of an older one. A condition on an event holds once the window emitted an event of
that kind after the wait began (see Events). Pinned by `src/ui_runtime/tests/agent_wait.rs`,
`tests/contracts/settledness.rs` and `crates/flui-semantics/tests/wait.rs`.

**Settledness** (ADR-0400 §3). The host that runs the runtime's turns owns one list
(`flui_runtime::settledness::UnsettledCauses`): after each turn and its own steps it gathers the
runtime's half (`UiRuntime::unsettled`) and its own, its loop wakes at `UnsettledCauses::wake`, a settle
ends when the list names no cause, and, while an agent's wait is parked
(`UiRuntime::awaits_settled_answer`), it hands the list to `UiRuntime::answer_settled`
(`HostHalf::Complete`); a turn nobody waits on gathers nothing. A cause is added through the
method of what discharges it (`next_frame`, `deadline` with its exact instant, `test`, `outside`),
which writes `cleared_by` and the rounded `due_in_ms`; what the development agent asks for itself
is a wake, never a cause: a parked wait's or held act's deadline (`wake_at`) and the frames it
asks for (`wake_at_once`, from `UiRuntime::request_agent_frame_for`: a held act's boundaries, a
frame-counting wait's frames, an owed reading), which drive a frame without marking a
presentation's work. The runtime's half: a redraw, a scheduled frame, work a frame takes (tree
work, due work, pointer motion) and each presentation's running animation (`Ticker`, painted or
not) are the next turn's while frames are on, and not listed with frames off. A motion track the
raster side draws is a `Ticker` of its shown window with a deadline, when the first tick that shows it at rest is due, or with
none and listed as cleared from outside where it repeats without end; one that
only frames move (`RuntimeHostServices::with_tracks_in_frames`) is work of the next frame, and waits for the
sink while that is full. A cause of a
presentation whose dropped frame's retry is ahead is listed at that retry, and another
presentation's retry holds nothing of it: `UiRuntime::list_for_next_turn` is that one rule, which
the headless host's own causes follow too. A redraw, a scheduled frame, tree work and motion carry
the window of each presentation whose work the next frame serves
(`has_frame_work_for_next_frame`); a presentation that cannot be seen, whose sink is full or whose
device was given up is named for none, and demand only such presentations hold is not listed, as
with frames off; a scheduled frame no presentation's work asks for, and due work, carry no window.
A task woken on the owner's driver is the application's, whatever any window holds: the next turn
polls it, so it is a `FrameScheduled` of no window while frames are on and `PendingWork` of no
window while a background turn polls it. Input an act queued is the application's work, a redraw
of its window until it has played; a queued command or owner job is `PendingWork` of the
application. Every deadline it wakes for is a `Timer` at its instant, read from the one
enumeration `UiRuntime::next_wake` also reads (`visit_armed_deadlines`), a presentation's
in-flight floor in both only where the host owes it (`RuntimeHostServices::with_floor_owed`, the
one floor rule: the owner registry's wake, `OwnerStatus::next_wake`, reads each runtime's), so the
two cannot disagree. A frame a covered window
owes its surface is the host's half. Whether a host composes a half is fixed at construction
(`RuntimeHostServices::composes_host_half`): a runtime whose host does not answers its settled
waits itself from its own half (`HostHalf::Absent`), through the agent's owner side
(`AgentSide::answer_from_runtime_half`, so a binary with no agent keeps none of it, ADR-0402),
with `SettleScope::RuntimeOnly` and never idle, wherever its outermost turn ends: the end of an
owner dispatch (`RuntimeWork::run`, which holds the turn open around a runner's every entry), a
turn its host ran outside one (`finish_owner_activity`), and a frame's settlement outside any turn
(`settle_frame`); while a turn is open it answers nothing, and each answer pass runs contained
behind the failure of the work before it. On a complete half a false wait ends `idle` when every
cause listed, in any window, is one only the test discharges, none at all included, unless it
counts frames, which the agent's own frames change; `wait.settled` on a window counts that
window's causes and the application's, not another window's. A wait answered 10 000 times at one
instant (`TURNS_AT_ONE_INSTANT`) ends `unsatisfied`, naming the causes due then; a pass at a later
instant counts from one again. Image loads are not among the runtime's causes: the runtime sits
below the layer that loads images. A running ticker carries its window but no owner or site: the
registry that knows it runs does not expose where its controller was made.

**Events.** A subscription is a hold of the lease `events.subscribe` was asked through
(`agent_events.rs`, ADR-0421 §1): its filters sit in the lease's `ObserverHolds`, and the events
they select go to the lease's one stream, beside its recordings' rows; `events.unsubscribe` or the
lease's end ends it. A `window.frame` event goes out as a presentation counts a frame it presented or
dropped, whichever turn that is in: a sink with a raster thread of its own settles a frame after its
pump, and an application gone idle runs no other. The settlement then evaluates the waits parked on
the window as well (`AgentSide::after_settlement`). After each frame `drive_frame` ran, a
`window.snapshot_changed` event goes out when the tree's revision changed. Closing pushes a last
`window.closed` to each lease whose subscriptions select it, past the stream's bound, before the
lease ends. Each emission also notes the event's name on the waits parked on the window, which is
what a `Condition::Event` reads, so a wait and a subscription see one stream. A window with nothing
to draw presents no frame and emits nothing. A subscription names its lease's window and selects
that window's events only; one naming another window, or `app.reloaded`, is `invalid_argument`, as
is one with no filter. A lease holds 16 subscriptions and a window 64 (`TooManySubscriptions`,
`busy`, retry `soon`). Only events after the registration are delivered, never a replay.
`input.entry_added` comes from the input journal (above), and `window.announcement_added` from the
announcement journal, after the frame that sent the message; `window.dialog_opened` and
`window.dialog_closed` from the open question, after the turn that changed it. A filter for `window.opened`, which
nothing emits, is `not_supported`, and for an event sent unasked `invalid_argument`; a wait whose condition
names either is refused the same. Pinned by `src/ui_runtime/tests/agent_events.rs` and `a_subscription_is_one_hold_of_one_lease` (`src/ui_runtime/tests/lease_table.rs`). `app.reloaded` is no
window's: a conversation subscribes to it on a cursor of its own, which holds nothing in a window,
and the agent service streams it from one bounded log of the application's events, which
`Service::code_reloaded` feeds and each such cursor reads from where it subscribed, with an
`events.gap { missed }` for what the log let go before it read it (`src/agent/process_events.rs`;
`tests/contracts/agent_service.rs`).

A `window.frame` says what the frame took (`FrameWork`) and what led to it: the entries of the input
journal, and the part of the application's trail, that came since the last frame that presented and
before this one was painted. Where the two logs stood is noted as the frame is painted (`FrameCut`)
and told with the sink's verdict, so what runs while a frame waits in a raster thread's queue is the
next frame's; so is a pointer's input that waits for a frame to show the tree it is for, and what
came after it. A frame that was not shown leaves what led to it to the next one as well. One that the
GPU reports lost after it was told as presented (ADR-0460 §1) is told again under its own number, as
one that was not, and its causes go to the next one unless a later frame has shown them. The event
names spans and copies neither log: whoever watches the frames reads one with `app.trail` or
`input.journal`.

It also says what the frame's raster took where the sink's backend counts it (`FrameRaster`: the
whole, the wait for its thread, the steps the frame ran, the pipelines built, the engine's GPU
memory) and the bytes of counted heap. The GPU answers after a frame was told and the window reads
its answers once a frame's verdict is in, so a frame's GPU time comes with a later frame's event,
under its own number (`FrameGpuTime`), one time an event, while the frame's number is kept
(`PresentationState::shown_frame_number`); a window whose last frame nothing follows is not told
that frame's. The runtime reaches both through `AgentSide`
(`a_frame_says_what_its_raster_took`, `a_frames_gpu_time_is_told_with_a_later_frame`).

**Inspect.** `inspect.widget_tree` and `inspect.render_tree` answer at the owner with the typed
snapshot a tree describes itself with (`flui_foundation::inspect`): `inspect_elements` for
widgets, `inspect_render` for render objects. The snapshot becomes the protocol's `InspectReading` in
`agent_inspect.rs` (the protocol crate has no foundation edge), a list in the tree's order whose nodes
say their depth, written with an iterative walk: a deep chain costs no Rust stack here and no nesting
in the JSON, which a reader follows 128 levels down at most. At most 4096 nodes are reported whatever
the caller asks. A render object says where the window shows it (`InspectNode::shown`) from
`PipelineOwner::presented_nodes`: one walk over all the window draws, however small the part of the
tree asked for, since a place in the paint order is known only from the whole. A window whose layout
is withdrawn answers no places, and neither does one with a render object that panics when asked
where it is drawn: that panic is logged and the tree is answered. A reading names the window's last
frame that is in it (`InspectReading::frame`), by the number `window.frame` tells, so a client that
follows the frames reads again after a later one and not after the frame it has read: a layer tree is
read by asking for a frame, and a client that took that frame for news would ask forever. Ids on the
wire are the tree's own handles (`v3.2`, `r12`), an `InspectHandle`; a
`root` that is a node of another tree is `invalid_argument`. A root that left its tree is `NodeGone`
(`gone`); a tree a frame holds is `TreeBusy` (`busy`, retry `soon`). `inspect.layer_tree` is read from
the next scene the window shows: the sink takes the scene a frame paints and the window keeps no
copy, so the read parks on the presentation (at most 16, then `TreeBusy` with the reason),
the root render object is marked for paint and a frame is requested. The frame reads the scene before
the sink takes it and answers once the sink shows it; a scene the surface withholds, retries or
fails leaves the read parked for the next one, and a reply that panics does not cost the others
theirs. A window that closes first answers `PresentationGone`.
Pinned by `src/ui_runtime/tests/agent_inspect.rs`; the text of a handle by
`a_link_prints_and_parses_as_one_text` in `flui-foundation` and `a_node_has_one_name` in
`flui-protocol`, and the depth by `an_inspected_tree_is_read_to_its_last_level` in `flui-driver`. A
render object or view that panics while the tree is read (`kind`, `inspect`) answers
`InspectPanicked` (`platform`) first and then continues on the owner thread, as an action does;
pinned by `a_render_object_that_panics_while_read_answers_platform_before_the_owner_resumes`.

**Where an element stands.** `layout.explain` (`agent_layout.rs`, ADR-0582) reads the committed layout
and the version the scene last applied through `flui-rendering`'s `PipelineOwner::standing`, and
writes the answer for the wire: distances to a hundredth of a pixel, a render object as its name, its
kind, its measures and its creation site. A measure is an allow-list of value kinds (`measure`), so a
text a render object describes itself with is in no answer; pinned by
`a_wide_text_stands_where_its_letters_are` in `flui-testing`.

**Audit.** `audit.screen` answers at the owner's turn (`agent_audit.rs`) and writes no rule of its
own: `unnamed`, `target_size`, `unreachable` and `no_keyboard` are `flui-semantics`' `SemanticsOwner::audit_unnamed`,
`audit_target_size` (by `flui-rendering`'s `PipelineOwner::revealed_size`), `audit_unreachable` and `audit_no_keyboard` over the committed tree, `content_overflow` and `text_cut`
are `flui-rendering`'s `PipelineOwner::audit_content_fit` over the committed layout, `off_centre` is its
`PipelineOwner::labels_off_centre` for the controls of `SemanticsOwner::pressed_controls`, `near_miss` its
`PipelineOwner::near_misses`, and `text_contrast` its
`PipelineOwner::audit_text_contrast` over the version the presentation's scene last applied
(`SceneSlot::current_version`; the scene keeps holding it, so the copy releases nothing when it
drops). `same_name` is `SemanticsOwner::audit_same_name`, and `covered` `audit_covered`, given a hit test that
says which of two controls a press comes to. `no_alternative` (`agent_audit/gestures.rs`, ADR-0596) takes the shown pointer targets from the
pipeline (`PipelineOwner::shown_pointer_targets`), asks their handlers what they take with the pipeline
borrowed by nobody (`PressProbe::gestures`), and gives `SemanticsOwner::audit_no_alternative` the claims.
The target-size minimum is the presentation's gesture settings' `min_target` for the
platform's primary pointer: touch on Android, iOS and Fuchsia, mouse elsewhere. An empty `rules`
asks for every rule the protocol names, and a rule asked twice runs once; a rule that cannot run
(one this agent does not run, a semantics rule before the first committed tree, `text_contrast`
before the first applied frame, `no_alternative`, `off_centre`, `near_miss` and the rules of layout before the first paint) is listed in `not_checked` and the verdict is never `pass`, and
the rules of layout with a shown box that awaits its layout, or a misfit no element names, are listed there
beside what they found, and `text_contrast` with any text it could not judge is listed there too, with how many and the
first three quoted, beside the findings of the texts it judged. The text of a disabled control
is not judged (WCAG 1.4.3 exempts it); which controls are disabled comes from one read of the
committed tree, bounded (`INACTIVE_READ_NODES`), and a text below its contrast whose element
that read did not reach is listed as not judged, never a finding. A window with no tree yet is
answered this way, not with an error. A report carries at most `AuditReport::MAX_FINDINGS`
findings and counts the rest in `truncated`, so it stays one bounded reply. The elements findings name
are recorded as issued. Pinned by `src/ui_runtime/tests/agent_audit.rs`.

**Performance spans.** `perf.start` and `perf.stop` (`agent_perf.rs`) keep a span as a
hold of the lease the call was asked through, one per lease (ADR-0421 §1); a second start on a
lease whose span runs is `invalid_argument`. After each frame
`AgentSide::after_frame` takes, for each running span, the snapshots the frame clock recorded
since the span's cursor; `perf.stop` takes the last ones and answers. Only presented frames count;
a frame's time is its segment (build to the end of paint), without the submit, whose instant holds
the vsync wait where the present blocks; raster work is not counted. A draw of the scene that only
moves its motion tracks on (ADR-0439 §3) is no frame of the span: `track_ticks` counts those apart,
with those that were due between them and did not come, from the host's running count
(`RuntimeHostServices::with_track_ticks`). Each frame is judged against
the interval of its window when taken (`frame_interval`): past one it is dropped, and a dropped frame past
`jank_multiplier` periods is janky too; both counts are `None` once a frame had no known period,
and `refresh_period_ms` is the period every frame was judged against (`None` when it changed). The
span keeps the times of its last 3600 frames and the 64 slowest at most, so its memory is fixed at
its start; past the cap the percentiles describe the last frames and the counts the whole span.
A presented frame's inputs count toward `input_to_present` once the platform reports the frame
shown (ADR-0347): `note_frame_request` lands the report on the frame clock and hands the shown
snapshot to `AgentSide::frame_shown` before it drains the inbox, so a `perf.stop` in that drain
counts it. A frame the span took unshown waits among its last 16 such frames
(`MAX_AWAITING_SHOWN`), and the span keeps the latencies of its last 1024 inputs
(`MAX_LATENCIES`). A frame a raster thread presented records its submit when the owner drains
its settlement, so its showing can come first: the latency runs to the showing and its
submit-to-showing phase is 0.
A span also holds a `BuildProfile` of the window's build owner (`agent_perf/view_costs.rs`, ADR-0448 §4):
`perf.stop` names the views whose own builds took the longest, 10 unless `views` asks for another
number and 64 at most, with their causes and what keeps each from being skipped. With `views` at 0
no build is timed. The profile keeps one entry per view type and place of creation, which the
app's code bounds.
`perf.start` refuses a `jank_multiplier` that is not finite and at least 1, reports at most 64 of
the `worst` frames asked for and refuses a second start through the same lease `invalid_argument`;
`perf.stop` through a lease with no span is `invalid_argument` and touches no other
span. A span goes when its lease ends, and
a closed window drops its spans with its slot.
A span that asks with `timeline` holds the window's time line (`agent_perf/time_line.rs`,
ADR-0603): one `WorkTrack` the window's build owner and pipeline owner write each build, layout,
paint and pass to, and a journal of what became of each segment's frame. The spans hold it and the
window's agent slot holds it weakly, so the first asking span makes it, a later one joins it and
it goes with the last. The frame path tells it through `AgentSide::frame_fact` that a
segment began, the making of its scene began and ended, it ended, its frame was handed over under an
epoch, an epoch was counted under a frame number,
and the steps and passes the sink timed, which the runtime asks of the sink only while
`AgentSide::times_frames`. `perf.read` answers one journal after `since` and takes nothing, so a
read asked again answers the same; it is refused `invalid_argument` through a lease whose span
asked for no time line. Pinned by `tests/contracts/agent_time_line.rs` and
`src/ui_runtime/tests/agent_time_line.rs`. With no span running, a frame of a window an agent
serves pays one borrow of its lease table and, at each of those facts, one of its agent slot. Pinned by `src/ui_runtime/tests/agent_perf.rs` and `tests/contracts/agent_perf.rs`.

**Enablement.** Every window handle shares one `SemanticsHandle`, so semantics are
collected while any clone lives, whatever assistive technology does; the tree an agent reads is
the one published to assistive technology. Vending requests a frame, and until the first
semantics frame commits a read answers `NoTreeYet` (`busy`, retry `soon`). Dropping the last
clone lets the next frame's reconcile stop collection; an unanswered `AgentAnswer` holds only the
record of handles, not the semantics handle.

**Failure.** A panic while the owner serves an agent's action answers that action first, then
re-arms the owner's wake if the inbox still holds a tail, then resumes the original panic, which
stays the one that escapes. The answer is `HandlerPanicked` (`may_have_run`) when the handler had
been invoked, and `ResolvePanicked` when the owner panicked before reaching it. A handler that
defers its work to a later frame, as a `GestureDetector` does, has already answered `Ok`; a panic
there belongs to that frame. A reply whose receiver is gone
is traced by element id and error code only, never a label or a value, and the drain goes on.
Pinned by `src/ui_runtime/tests/agent_semantics.rs`.

**Wiring.** Production reaches the agent through the development-agent hook
(`flui_view::dev_agent::DevAgentHook`, ADR-0095 §3). `UiRuntime::dev_agent_window` vends one
agent per presentation, keeps it on the `PresentationState`, and hands out
`flui_view::dev_agent::AgentWindow`s that hold it weakly through the hidden
`flui_view::__runtime::AgentPort`, so the hook never keeps a closed window alive: closing the
presentation drops the agent and every call on a window answers `gone` (kind `window`), at once
and before anything is enqueued, even while another thread's call still holds the port: the port
carries an open flag the presentation clears as it closes, and a call enqueues while it holds the flag's
lock, which the close takes too, so nothing is admitted for a closed window. The lock spans only a non-blocking enqueue, and the
wake runs after the guard retires, including a full-inbox debt retry. A wake
may therefore re-enter close without deadlocking the admission fence; the
already admitted command keeps its place in the inbox. The bounded child rows
in `ui_runtime::tests::agent_admission` exercise both public reads and actions, then
verify that later calls answer `gone`. The windows hold the presentation's semantics handle strongly instead of the presentation, so the
cost lasts exactly as long as the hook keeps a window: a hook that does not serve is handed none,
and one that detaches or panics drops its windows, and collection stops on the next frame. `flui-app`'s runners
and `flui_testing::host::HeadlessDevAgent` drive the hooks through `dev_agent::DevAgentHost`, one per
loop; the conversation over it is `agent::Service`'s (ADR-0288), which `flui-app`'s driver agent
(ADR-0239) drives over its endpoint. Pinned by
`an_agent_for_a_closed_presentation_answers_gone`, `dev_agent::tests` and
`flui-app`'s `served::tests`.

### A window under a dialog is asked, not pressed

**Rule.** The question a window asks a person (`flui_platform::capability::questions`) is owned by the
capability that shows the dialog; the agent side reads it there through `UiRuntime::asks` and keeps no copy.
`AgentDialogs` installs itself as the slot's `Client` when the first agent window is vended, and answers "does the
client take this window's questions" from the lease table (`DriverHolds::dialogs`), so there is no second flag.
While one is open, a row that changes the application is refused in the dispatch by its
`Serve::UNDER_A_DIALOG`, and the acts held for a target or a turn are ended at the next boundary. A lease's end
clears the hold and has the question shown by the system in the same owner turn, unless a reply sent before
it has not had its turn (ADR-0558 §1). Pinned by
`flui-system/tests/dialogs_driven.rs` and `tests/contracts/agent_row_holds.rs` (ADR-0558).

### The development agent host lives in the runtime

**Rule.** `dev_agent::DevAgentHost` is the only code that calls an installed `DevAgentHook`, and
an event loop owns it (ADR-0288 §7): `DevAgentHost::attach` attaches the hooks the loop took when
it starts (a hook whose `attach` answers that it does not serve, or panics, is dropped and never
detached), each window with content is handed to every hook in order, and dropping the host
detaches each hook, then drops it; each outcome of the loop's reload hook is handed to every hook
the same way (`code_reloaded`). The host is `!Send + !Sync` and a plain value: every call that
runs a hook takes `&mut self`, so a hook cannot reach the host, nothing re-enters it, and no lock
is held while a hook runs. A panic drops that hook alone (its `Drop` contained too, its payload
discarded under containment) and the others keep being served; the host's own drop, unwinding or
not, detaches and drops under the same containment. Nothing is vended while no hook serves, so a
hook that does not serve or failed to attach costs no semantics work, and a window's semantics
work ends once the hooks drop its `AgentWindow`.

**Why here.** Two hosts drive it, `flui-app`'s windowed runners and `flui-testing`'s headless
UI runtime, and the headless one is the only one CI executes (a windowed install creates a GPU
renderer first). Writing the containment once below both keeps the tested path and the shipped
path the same code. The devtools server cannot name the runtime (an official package depends on
`flui-sdk` and the contract crates only), so the hook trait is `flui-view`'s and reaches it
through the SDK; the runtime holds no transport. Flutter has no counterpart: its service
extensions are the VM's. Pinned by `dev_agent::tests` (`src/dev_agent/tests.rs`).

### The runtime reaches the agent only through the side a vended window installs

**Rule.** The UI runtime's own paths (the command drain, a frame's end, an owner turn, the next
wake, platform input, a presentation leaving, a scene's settlement, a presentation's close, the
runtime's own drop) call the development agent only through `ui_runtime::agent_side::AgentSide`,
the reference `UiRuntime::dev_agent_window` installs on the runtime and on the presentation it
vends for, never cleared. Installing it on a presentation brings the presentation's event hub up
to the frames and the tree already shown, which no frame reported before, so a subscriber hears
no replay. `DevAgentHost::attach` takes a `dev_agent::AgentWindowSource` before the hooks, and
only `AgentWindowSource::dev_agent` names `dev_agent_window`. A direct call from those paths into
an agent module is the defect this rule exists to catch (ADR-0402).

**Why here.** Linking follows reachability: a binary in which no code installs a hook names
neither `AgentWindowSource::dev_agent` nor `dev_agent_window`, so it links none of the agent's
owner side (ADR-0402 gives the bytes), in every build mode and with no feature for two crates to
disagree on. Flutter's counterpart is `BindingBase.initServiceExtensions`, guarded so its tree
shaker drops the extensions from a release build. The `*_bytes` lines of `perf/size.toml` see a
change that links back more than 2% of a binary; a smaller one is held by its reader (AGENTS.md,
"Rules a reader holds"). Every agent test vends its windows through `dev_agent_window`, so a vend
that installed no side fails them.

### The agent's conversation is one service, and it does no I/O

**Rule.** `agent::Service` serves the windows a development-agent hook is handed (the hook calls
`Service::window_opened`), and the application's events it is told (`Service::code_reloaded`), to
every conversation it accepts: the token, `Limits`, the app's
introduction and the driver's seat are the service's, and a `Session` is one conversation. A
session never reads, writes, sleeps, spawns or reads a clock. A transport hands it what it read
(`receive`, `peer_closed`) with the current instant, writes what `transmit` gives, and calls
`poll` again when the waker it passed is woken or `next_deadline` passes; it closes the
connection once `status` is `Closed`. Framing, the hello, the constant-time token compare, the
version check, refusals and the linger after one, the queue cap (waiting, running, withdrawn and
untransmitted answers), timeouts (`reply_timeout` plus a wait's own), subscriptions and the
dispatch over the protocol's table are the session's. Requests run in order, one at a time.
Events are taken between answers, in turn from each stream, while fewer than 64 lines wait; past
1024 waiting lines the client is not reading and the conversation closes. One conversation holds
the driver's seat at a time: a hello naming no role, or `driver`, takes it, a second is refused
`not_driver`, and an observer reads, subscribes and annotates beside it: it may call a method
whose effect is `read_only` or `annotates`, and is refused `not_driver` for any other
(`ClientRole::may_call`, which `dispatch::may_call` reads, ADR-0288 §8).

A request nobody waits for is withdrawn (ADR-0421 §4): its budget ended, a `cancel` line named
it, or its client went. The asker and the owner race for the call's `Claim`
(`flui_view::__runtime`), one atomic step, so a call the owner had not taken never runs, whatever
its row, and is answered `timeout`, retry `soon`, with no effect. One it had taken is answered with
retry `soon` when it repeats (`Method::repeats`: it changes nothing of the app and passes or sets
its hold) and with `may_have_run` when it does not. A withdrawn request keeps its place in the
queue cap until the owner's drain has passed over its command, so asking and withdrawing in a loop
fills no inbox.

The driver's obligation runs once, contained, when the driver's conversation
is dropped while the service is not stopped. A waker the session registers is woken by the seam
after the answer or event is in place (`flui_view` §"The development-agent hook lives here too"); the registry wakes
it when a window opens and when the service stops, after its lock is released.

**Why here.** Every host serves the same protocol: the desktop sockets, Android, the web page and a
headless run. A limit or a refusal written in a transport would hold on one of them only, and the
web has no thread to block on an answer. Below the transports and above the seam, the runtime is
the one place all of them reach (ADR-0288). It is always compiled: a feature could not follow
`debug_assertions`, and an app that starts no agent creates no service, so it pays nothing at run
time (`flui-app`'s `an_app_launched_without_an_endpoint_starts_no_agent`). Pinned by
`tests/contracts/agent_service.rs`, `tests/contracts/agent_withdrawal.rs` and `flui-app`'s
`served::tests`.

### A font change reaches a UI runtime through its owner turn, on its next frame

**Rule.** `UiRuntime::fonts_changed` requests a redraw for every presentation the UI runtime hosts, and
nothing else: the marking is each pipeline's, at its next drain
(`PipelineOwner::apply_font_change`, flui-rendering), which compares the collection's
generation with the last one it applied. The host sends the notice: `flui-app`'s
`register_font` registers on the app's `FontCollection`, then dispatches `fonts_changed` to every
installed UI runtime as a frame task, so a UI runtime checked out for the task that registered gets it
queued behind that task. Bytes registered before are refused at that door
(`FontRegistrationError::AlreadyRegistered`) and notify nothing.

**Why.** The collection is shared by every UI runtime, but a UI runtime's state is touched only on its
owner turn. A notice that only wakes is idempotent: a second notice, or a pipeline that already
applied the change, lays nothing out. Pinned by `ui_runtime::tests::font_registration`
(`src/ui_runtime/tests/font_registration.rs`).

### Incarnation exhaustion cannot reissue a stale address

The incarnation counter issues every nonzero `u32` generation once, then keeps
zero as a permanent exhaustion sentinel. Catching an exhaustion panic cannot
restart identity allocation. `exhausted_incarnations_never_alias_previous_ui_runtimes`
in `ui_runtime::tests` exercises the production allocator
with a local counter at its terminal boundary; exhausting the actual global
source is impractical and would invalidate unrelated UI runtime tests.

### The performance overlay reads the frame history

The overlay's frame rate and frame time come from `flui_scheduler::frame_pace`
over the presentation clock's `FrameSnapshot` ring, the window its latency
percentiles already use: frame time is segment start to submit, on the frame
clock, and an idle gap longer than `FRAME_RUN_GAP` starts a new run instead of
counting as one slow frame. There is no second, wall-clock frame window.

### The debug overlays are nodes of their own after the frame node

**Rule.** The scene's root slots the pipeline's frame node, then the performance overlay's node
while it is on, then the build banner's while a development tool's report shows one
(`presentation_scene`). Each overlay is one chunk under a clip to its bounds, under the
device-pixel-ratio scale when there is one, its labels shaped through the UI runtime's
`TextContext`; content equal to what the version shows, at the same fonts and scale, records
nothing and damages nothing (`OverlayContent`), and content whose labels do not shape is kept
unpublished, so it is not recorded again until it, the fonts or the scale change. The readout is
composed only on frames that paint; a banner that changed is published on a frame whose pipeline
paints nothing, as a patch of its node and the root that keeps the readout as the version shows
it, so no boundary of the pipeline repaints for it. A frame that paints nothing and records no
banner (the text context lent, the lineage out of content versions) publishes no patch: the
banner is tried again on the next frame the presentation draws, which nothing asks for on its
behalf; the context is free at scene assembly, so a real frame meets neither case.

The banner (`build_overlay`) is the presentation's `BuildBanner`, which `overlay.show_build_status` alone
writes: a chip in the top-right corner while a build runs, and while one failed a panel along the
bottom with the error count ("see the terminal" when the failure carries no diagnostic) and one
line per diagnostic cut to the panel's width, laid out from the surface's logical size and kept
clear of the performance overlay's readout while the scene shows it (a frame that does not paint
keeps the readout it showed, the overlay's switch aside); a surface without room for it shows
none. A report is formatted when it is taken: each diagnostic's message and file are cut to one
line of at most `FIELD_LIMIT` characters, with control characters made spaces and the bidirectional
formatting characters dropped, and a frame for the surface the last one laid it out for draws
that layout again. A report with more than `MAX_DIAGNOSTICS` diagnostics does not decode (the
protocol's `Diagnostics` holds that bound), so it is refused `invalid_argument` before the banner
sees it and changes nothing; an equal report asks for no frame, another replaces it, and
`Succeeded` clears it; nothing else does.

The banner takes no input. It is in no render, semantics or hit-test tree and no input path reads
it, so a press on it reaches the widget under it as it would were the banner not drawn, and what
a driver reads of the app (an element's actionability included) is what it would read without
the banner.

**Why.** The banner is the development tools', not the application's: an observer may report it
(ADR-0288 §8, ADR-0395), so it lives where nothing of the application reads it, beside the overlay
that already draws over every frame, and a test that drives the app passes the same with it
shown. Pinned by `ui_runtime::tests::build_overlay` (`src/ui_runtime/tests/build_overlay.rs`, its
`a_tap_on_the_banner_reaches_the_app_under_it` included), `build_overlay`'s unit tests and
`presentation_scene`'s `an_unshapeable_banner_holds_still` and
`a_banner_only_frame_keeps_the_readout` and
`a_banner_waits_for_the_text_context_without_publishing`.


### Deterministic execution preserves concurrent admission during compaction

Completed deterministic tasks retire under the task-list mutex; pending futures
stay in the same list, including tasks admitted by another producer before the
lock is acquired. Removed slots contain no future, so their retirement invokes
no user destructor under that mutex. Taking a snapshot and replacing the list
would discard concurrent admission. `compaction_preserves_concurrently_admitted_future_and_next_work`
in `execution::tests` uses a private before-lock seam to admit a real public
spawn exactly at that boundary, then proves both that task and the next task run.

### Refused first-frame counter operations preserve existing deferrals

An unmatched release or exhausted deferral count refuses its atomic update
before mutation. Catching that refusal therefore leaves later valid operations
usable. `unmatched_first_frame_release_preserves_the_next_deferral`
in `flui-testing`'s `tests/first_frame_deferral.rs` proves the gate withholds and then
releases after recovery; the production frame's use of it is
`deferred_painted_frame_waits_for_the_later_present_to_commit`. `renderer_binding::tests` in `renderer_binding.rs`
also contains the terminal-count row; only its initial count is injected
privately because the public boundary requires billions of calls to reach.

### Frame failure delivery isolates diagnostics and opaque ownership

A sampling operation records the first cause and any independent publication
blocker before recovery or diagnostics. Its one aggregate `SamplingPanic`
report is dropped only for an admitted attempt with a blocker. An outside-frame
query or deadline fault without retained work remains contained and does not
invent a frame-failure streak. A later preparation failure after diagnostics is
a separate operation and reports its own cause; it never repeats the earlier
sampling payload or changes that sealed disposition.

A segment failure is classified by borrowing its payload, then the opaque payload
is retained before recovery or diagnostics can run. The typed report owns only
framework values and strings. Diagnostics and the registered handler run under
separate boundaries: subscriber failure cannot suppress callback delivery, and
neither can replace the presentation's original failure or stop sibling frames.
A failed callback's owning envelope is destroyed under its own boundary, as a
successful one is, and a panic from its destructor is discarded (ADR-0281 §3).

`ui_runtime::tests` isolates aggregate payload and callback-capture
cases in subprocesses: producer alone, handler alone, diagnostics alone, competing
failures, and failed-handler retirement during UI runtime teardown. Each case asserts
one segment report, no partial submission and the next automatic retry presenting.
The existing private segment probe injects a failure that consumers cannot place
at this exact outer boundary; the registered report handler and real frame driver
are the production paths.

A dropped frame that retries backs off (ADR-0258 §6). After the `k`-th consecutive
drop the presentation waits `T · 2^min(k − 1, 10)`, `T` the interval of its frames,
capped at `FAILURE_RETRY_CAP` (1 s); the exponent is bounded before the shift. The
wait is a deadline on the presentation that `UiRuntime::next_wake` reports, not a
frame asked for: until it ends the presentation's segment is not admitted, its
frame work does not count as pending, and a late redraw request does not wake the
host, so a host that sleeps until `next_wake` makes one attempt per deadline. A key
press or a pointer button press ends the wait once per interval; motion, signal
writes, tickers and the frame's own invalidations keep their demand for the
attempt. A text failure that waits for input arms nothing. A clean segment that paints nothing
clears the streak and the wait; a painted one clears them once its verdict commits the current
tree, and a frame that settles `Failed` waits out the same backoff before its tree is painted again
(ADR-0334); a frame the host answers `Refused` waits for its window's next change instead.
`tests/headless_host.rs` in `flui-testing` (`a_repeating_frame_failure_backs_off_but_keeps_retrying`,
`a_single_frame_failure_redraws_without_input`, `a_pointer_move_does_not_bypass_the_backoff`,
`a_failure_streak_past_thirty_three_keeps_the_one_second_cap`) pins the
cadence at 60, 120 and 240 Hz, the single-failure redraw, the press bypass and a
streak of forty.

Sampling diagnostics run after every presentation has sampled and established
recovery, before the build walk. Their mutations are reconciled before any
retained geometry can publish. Outside-frame scheduling reports use an owned
batch taken before checkout returns and delivered afterwards, without a runtime
storage guard. Each report uses the current handler, so replacement can affect
later reports without reentering the original checkout. `tests/contracts/owner_sampling.rs`
pins this public owner path with query, tracing, handler and earlier-operation
failures in competition.

### Frame-aligned haptics resolve with a painted frame

Each presentation owns a `HapticsHost` (ADR-0210 §4) on its gesture clock,
playing on its window's actuator through a weak reference, with the platform
row's deadline factor and the current interval of the window's frames. A frame the sink
reports `Presented` plays the requests queued before it was submitted (its `HapticCut`) whose deadline has not passed; a
frame that paints nothing, one the backend found no damage in (`NoPresent`: the
screen keeps the previous frame) and one it could not show (`NotShown`) present
nothing, so their requests wait for a later presented frame or resolve to
`Suppressed` at their deadline, as the ADR wants feedback only with the change it
confirms. Resolution runs no user
code: outcomes wait in the mailbox, and the observer runs in the
`HapticDelivery` sampling stage, under the presentation's failure custody, on
frame and background owner turns alike. The host's next wake (the first time
after the earliest deadline, or now while a delivery pass is due) joins
`next_wake`, so recovery and expiry need no unrelated input. Hiding, occluding or
suspending the window drains the queue; the accepted haptics preference reaches
every presentation, including one opened later, and turning haptics off drains
its queue the same way; closing runs one final delivery
pass, or, after a failure, withdraws the observers without running them. Any
number of observers register through `HapticsHandle::observe`; each outcome
reaches every one of them once, and leaves the mailbox when all have it. **Tests:** `a_presented_frame_plays_the_queued_request`,
`a_frame_never_presented_suppresses_the_request` and `hiding_the_window_drains_the_queue`
(`flui-widgets`' `tests/haptics.rs`), `haptics_preference_suppresses_both_tiers`,
`frame_aligned_haptics_play_only_with_a_presented_frame`, and the queue's own tests in
`flui-interaction`'s `tests/haptics.rs` (`the_frame_is_requested_and_the_ticket_matched`,
`an_expired_request_is_suppressed_and_never_played_late`, and the
mailbox tests ADR-0210 names, with `several_observers_each_receive_every_outcome_once`
and `removing_an_observer_releases_the_head_it_held`).

### A presentation stores its display; every pacing reader reads that one value

The host derives which display a window is on (and its refresh period) and delivers
it as `WindowObservation::Display` ([ADR-0236](../../docs/adr/ADR-0236-display-snapshot-and-refresh-period.md)).
Pending updates merge as a whole `DisplayUpdate`, so a newer "unknown" replaces an
older known display instead of losing to it
(`newer_unknown_display_replaces_a_pending_known_one`). A presentation applies a
changed display by moving everything that follows it (the pointer resampler's
window, the gesture-geometry barrier, a redraw) and stores the value last, so a step
that fails part-way leaves the previous value and the next delivery, even of an equal
value, applies it again; an unchanged value does nothing.

`UiRuntime::frame_interval` is the one reader's answer: what the host told with the window's
last frame, where it shows each for several refreshes (`FrameRequest::interval`,
[ADR-0518](../../docs/adr/ADR-0518-on-a-machine-that-saves-energy-a-frame-is-shown-for-several-refreshes-and-the-host-tells-their-interval.md)),
else the display's period, or
`DEFAULT_REFRESH_PERIOD` (60 Hz, a policy of this crate, never a value the snapshot
carries) while it is unknown, and it falls back when the window moves to a display that
reports nothing. The scheduler labels its frames with the shortest interval among the
runtime's shown presentations in the pump's preparation, before the frame begins, so the
frame's span carries the interval of the window it is produced for
(`frame_period_follows_the_current_display`,
`shared_frame_period_is_the_shortest_one`). The presentation shares its
`WindowPace` with its haptics host, whose frame deadline is ADR-0212's metric:
`flui_interaction::haptic_frame_deadline` multiplies that interval by the
preset's factor, and a period that is unknown or whose product overflows uses the 60 Hz
fallback with a diagnostic (`unknown_refresh_period_uses_the_60_hz_fallback`). The frame tick
carries that interval for one reader, a run that answers an input (`animate_to_at_once`, `animate_with_at_once`), whose
first step it is; no media-query field carries it.

### A presentation owns the cadence its tracks are sampled and hit on

Each frame states the cadence its scene's motion tracks are sampled on
([ADR-0439](../../docs/adr/ADR-0439-a-motion-track-is-a-pure-function-of-time-in-the-scene-that-the-raster-side-samples-on-a-cadence-and-the-hit-test-reads-at-the-events-time.md)
§3): `render_frame` anchors a `TrackCadence` at the frame's time on the runtime's clock, every
`frame_interval` of the presentation, seen at the request's `target_present` where it
names one, and sets it on the `ScenePublication` the sink
receives, from which the host builds the raster side's snapshot
(`presentation/tracks.rs`). The presentation keeps the value stated last, so a pointer route maps its
event's `EventTime`, which counts from the same epoch, onto the tick drawn at that time, and
hit-tests with `HitQuery::at` (§4): the node is found where the raster side drew it for that event.
Where the sink says that the window's frames move the tracks (`FrameSink::draw_tracks`, asked in each
frame once its scene is submitted), the hit test reads the time of the last frame that did, and
`render_frame` asks for the next one while a track moves. Before its first frame a presentation
states no cadence, and its hit tests read every track at rest, as a snapshot without a cadence is
drawn. An event that carries no time (an OS drag, a hover refresh after a frame) is read where the
window shows the tracks now.

A host that draws a frame when it likes and has no clock beside it (`flui-embed`) says so with
`RuntimeHostServices::with_tracks_in_frames`. While the scene submitted last left a track on its way
the presentation owes a publication (`PresentationState::owes_tracks`), so the next frame at a later time publishes
the scene again at its own time, painting nothing. The frame that shows them all at rest is the last:
one that is not drawn is owed again by its verdict. Hit tests read the time of the frame settled as
drawn last, and its settlement tells the render objects whose tracks rest there.

The raster side's report that a scene's tracks came to rest reaches the tree through
`UiRuntime::settle_tracks(address, at)`, which a host calls in its owner turn: an address of
another runtime or of a closed presentation is `SettleOutcome::Stale`, otherwise the presentation's
root pipeline tells each render object whose track rests at `at`
(`PipelineOwner::settle_tracks`). A track still moving at `at` is not told, so a late report or
one for an older frame tells nothing wrong. flui-widgets' `motion_tracks` contract and
flui-testing's `each_frame_states_its_cadence_on_the_host_clock` pin both halves.

## Exceptional terminal presentation ownership

A presentation close that holds a failure is in preserving mode
([ADR-0123](../../docs/adr/ADR-0123-exceptional-presentation-close.md)); an
unwind alone is no reason for it (ADR-0281 §1). The close first withdraws the
presentation's authority: its lane targets and cached routes, signal graph,
writers, rebuild handles, local and UI runtime GlobalKeys and agent ports refuse
further use, while siblings stay live. It then skips optional disposal, and the
values it withdrew, the removed presentation included, are destroyed under the
close's containment, the first failure kept
([ADR-0281](../../docs/adr/ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md) §3).
The platform window and the accessibility bridge are released in either mode. A healthy close drops everything normally, and a lifecycle drain
still runs every eligible callback before propagating its first failure. Tested
by `presentation_close_retirement_failures_preserve_focus_ime_and_siblings`.

Animation authority is withdrawn independently of retained tree ownership.
Each presentation prepares terminal registry closure before other teardown
callouts, then publishes cancellation after its capabilities are withdrawn.
Whole-runtime close prepares every presentation before delivering the first
cancellation; addressed close leaves sibling registries live. Saved animation
observers refuse new runs even if exceptional retention keeps their widget
owner allocated. The retirement receipt borrows the enclosing failure policy
and completes healthy cancellation tails without invoking opaque destructors
after a failure. `stopping_the_realm_mid_animation_cancels_every_run` pins these
ordering, outcome, reentry and competing-failure contracts (ADR-0175).

Accessibility input uses the whole-request translator of ADR-0124 before
presentation inbox admission, preserving numeric values and explicit
expand/collapse requests. Payload admission remains with the current semantics
owner at delivery.

### A dropping UI runtime destroys its application values before it raises a failure

**Rule:** `UiRuntime::drop` raises its first failure only once no field it still owns holds an
application value. A failure raised from `Drop::drop` unwinds through the field drop glue that
follows; a capture whose destructor panics there is a second panic in one unwind, and aborts.

**Choice:** after the presentations and the owner-local frame work retire, the drop takes the
queued commands (a cross-thread signal write carries the application's closure) and the
frame-failure handler, closes the command inbox, and only then destroys them under the same catch,
first failure kept: a destructor that sends through a sender it kept is refused with `OwnerGone`
rather than queueing a capture only the drop glue would reach. After a held failure, and while the
thread unwinds, they are destroyed the same way, each under its own catch (ADR-0281 §3). Every other field
holds framework values, or values already contained where they run: the input tap's calls and
retirement, and the presentations' trees, whose `dispose` and pending futures are contained per
element so the rest of the tree still disposes; the first of those is then the presentation's
close failure, since no frame follows to report it (ADR-0258 §2). Tested by
`a_queued_command_outliving_a_teardown_failure_does_not_abort`,
`a_handler_capture_sending_on_drop_is_refused`, `a_failing_dispose_and_future_drop_do_not_abort`
and `a_runtime_dropped_inside_an_unwind_destroys_its_values`,
each run in a child process because the broken shape aborts.

### A presentation's frame-rate demand is decided here and delivered as an owner effect

**Rule:** the runtime has no platform edge (ADR-0083), so it decides what a
presentation wants of its display's refresh rate and publishes the change; the host
turns it into a window request.

**Choice:** a presentation is `FrameRateDemand::Active` while an animation runs
(the animation registry has a running controller, the motion clock is not paused, frames are
enabled and the presentation is shown) or a pointer is down, and `Idle` after
neither has held for 250 ms (`FRAME_RATE_HOLD`). The demand is read live at the end
of every runtime work item, next to the text-sizing frontiers: the clock's
animation bit cannot be read there, because `poll` clears it after each produced
frame. The host opts in through `OwnerEffects::tracks_frame_rate_demand` (Android and
iOS answer `true`): without it no demand is observed, no hold
is armed and no deadline joins the host's wake sources. The owner keeps, per
presentation, the demand it last delivered, and each work item offers
`OwnerEffects::frame_rate_demand_changed` whatever differs from it, after the
runtime has returned to the owner and not for a presentation that retired. A
demand counts as delivered only once the hook returned, so a hook that panics is
offered the same change again at the next work item. The hold is a wall-clock
deadline: it joins `UiRuntime::next_wake`, and `has_pending_work` reports it once
due, so a static screen, which produces no frames, still reaches `Idle` and the
frame closure of a host does not skip a due wake and spin. A hidden or closing
presentation draws nothing: it is released at once, with no hold, and reports no
hold deadline, so a hold that comes due while it is hidden cannot leave
`has_pending_work` true with no work item to clear it.

**Alternatives considered:**
- Calling the window from the runtime — it would give the runtime a platform edge.
- Handing the request to the application — the owner decided the runtime asks, by
  activity.
- Releasing without a hold — the rate would flutter between the frames of an
  animation.

**Trade-off:** a host that tracks demand pays one extra wake per interaction, 250 ms
after it ends; the host re-applies its stored demand when a native surface is
replaced.
