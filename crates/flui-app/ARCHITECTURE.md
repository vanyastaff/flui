# Application runtime architecture

`flui-app` is the composition root: the platform runners, the loop-scoped
`AppRuntime`, the UI runtime dispatch layer, the raster host and the platform
wiring. The UI runtime itself (`UiRuntime`, its presentations and their frame
transaction) lives in `flui-runtime` (ADR-0083); `crate::app::ui_runtime`,
`presentation` and `lifecycle_state` alias its modules for the runners until
the dispatch layer moves there too.

## Invariants

- **The installed host owns the accepted display snapshot, and a window's display is
  derived from it.** A sample is committed before any window is told; the derived
  display travels to each followed window as an ordinary window observation, after
  every sample and after every window hint, and a presentation acts only on a real
  difference. A window failing to apply neither stops its siblings nor cancels the
  snapshot, and the next sample offers it the same value again. That retry waits for the next
  owner wake: nothing schedules one, so a window whose apply failed stays on its previous display
  until a wake arrives (a display change, a window hint or any other owner turn). Native hints reach the
  host as an owner wake, never as application code on a foreign thread. The desktop
  pacing fallback keeps no period: each arm reads the presentation's current refresh
  interval, so it follows a mode switch or a move without a resize.
  `display_delivery_contract`, `window_display_observation_contract` and
  `display_pacing_contract` (in `runner/owner_dispatch/display_tests.rs`, in-source
  because the host is private to the runner) cover these contracts.

- **Browser owner wakes refresh the installed host.** ADR-0196 uses the same
  loop-identity and logical-host checks as desktop delivery. DOM invalidation
  posts the shared owner signal rather than entering the runtime directly;
  source values reach the ADR-0195 projection through the existing host path.
  WASM platform adapter acceptance uses the controlled JS boundary described
  in `flui-native/ARCHITECTURE.md`; rendered browser live-update acceptance
  remains separate.

- **Window delivery retains its address.** Runtime wakes and redraw debt are
  independent; a sibling frame cannot clear another runtime's pending redraw.
  The desktop owner installs one deadline hook, folding every open presentation's
  metadata even while a native driver is leased. Service factories and executor
  calls run outside app storage; registration validates the original owner
  before invoking an executor. `host_delivery_contract` and
  `installed_frame_driver_contract` cover these contracts (ADR-0185).

- **Native numeric text preparation is an addressed owner service.** Android
  and UIKit installation retain one native capsule and the sole numeric admission
  writer per presentation. Runtime receives its read source before root mounting;
  scalar preference publication preserves that source. Native acquisition and
  queries run outside App storage guards and Runtime checkout. Replies verify
  presentation membership, source and capsule before numeric admission, then
  settle through the same owner FIFO. Source replacement installs fresh empty
  authority without an interim scalar frame; retirement fences native delivery.
  Native deadlines join the owner's earliest wake, independent of visibility.
  Accepted tickets hold Waiting. Stalled tickets and no-flight errors/retries
  cue Parked, permitting document edits while geometry remains unavailable;
  paced observation preserves eventual retry and matching late completion.
  An actual completion wake may observe a pending receipt before its deadline;
  an unchanged observation cannot create another wake. The private sampler in
  `installed_native_text_sizing_delivery` is necessary to inject native acquisition
  failures and due deadlines on this host. Its rows exercise installed records,
  actual owner turns, the Runtime frame driver and document grants. They do not
  establish Android/UIKit SDK conversion or OS-generated change ordering.

- **Native owner replacement establishes the logical host before construction.**
  The shared runtime builder seeds accepted preferences before mounting a root;
  Android/web preparation retains that host through publication.
  `bootstrap_keeps_the_host_that_seeded_the_first_build` exercises the builder,
  first rendered consumer and publication. `a_replacement_platform_starts_a_new_preference_owner`
  verifies that the old source closes and its values do not enter the next build.
  Outgoing hooks, clipboard and owner resources retire after the replacement is
  visible and outside the composition-root borrow. `platform_replacement_contains_reentrant_retirement`
  covers reentrant updates, single/competing destructor failures and the usable
  replacement after containment. Installation samples the native owner outside
  the composition-root borrow, checking both native and logical owner identity
  before accepting its result. Obsolete values and errors are discarded.
  `obsolete_native_observation_cannot_update_a_replacement_host` injects replacement
  during a getter; `windows_bootstrap_accepts_preferences_before_the_first_window`
  runs the real native source and observes text scale in the first build without
  changing OS settings. Read failure leaves observations unknown and does not
  skip outgoing resource retirement. Desktop owner wakes refresh through the
  same identity-fenced path before window completions; source caches avoid native
  reads when no invalidation is pending. `the_platform_preference_source_reaches_installed_consumers`
  drives the headless platform's preference source (`HeadlessPreferences`): the
  first build reads the value reported before any window, a change reaches the
  retained widget, a failed read keeps the accepted value and an unknown scale
  restores the consumer's baseline. This is delivery evidence, not an actual OS
  settings change. The same source pins what the owner's wake hook owes a
  change: `a_change_before_the_first_owner_turn_reaches_consumers_once` and
  `a_change_before_the_wake_hook_exists_reaches_consumers_once` report it before
  the loop starts (the second before any hook is installed, with the installation's
  own sample failing, so only the signal's retained wake can deliver it) and see it
  delivered once. `a_replaced_wake_hook_is_the_only_one_later_changes_reach`
  replaces the hook mid-run and sees later changes reach only the replacement.
  `a_panicking_preference_delivery_does_not_stop_later_changes` panics once in a
  consumer's wake or in the hook itself; the owner turn contains it and the next
  change still reaches the consumer.
  Windows retries native read failures through its window-independent loop wait;
  deferred reads retain the accepted snapshot without another failure diagnostic.
  `deferred_native_reads_preserve_accepted_preferences` checks the next build and
  subsequent successful refresh through the app builder.
  Mobile live refresh and end-to-end OS-generated change acceptance remain pending.
  `preferences_wake_each_isolated_window` constructs two runtimes with separate
  host wakes, points the loop's infrastructure redraw slot at the newer window, and verifies
  that preference publication requests each native redraw before pumping it.
  The presentation's build-scheduling callback supplies this addressed wake.

- **Admission is not window readiness.** A desktop rendered installation publishes its
  native driver and logical membership together, then applies initial facts
  through the runtime owner before reporting success. The window request
  waits for that receipt; secondary completion retains its loop-liveness
  reservation through initialization. `main_window_waits_for_deferred_runtime_publication`
  and `secondary_installation_contract` cover delayed publication, early native
  closure and initialization failure. Refused or failed secondary installation
  releases its reservation and leaves no registered presentation.
  Dropping a pending installation receipt cancels publication independently of
  native close delivery. Session installation retains its native acknowledgement
  until the receipt succeeds; a reconnect replaces that acknowledgement without
  rebuilding the logical runtime. Only ready sessions receive background work.
  `session_installation_contract` exercises these rules through the headless host,
  including abandonment without a native close callback. It does not establish
  UIKit attachment or simulator behavior.
  Unpublished native drivers and close handlers retire independently on
  abandonment or deferred cancellation. Competing destructor failures preserve
  the first failure; an existing unwind stays authoritative.
  `unpublished_window_retires_native_resources_independently` covers these paths
  and subsequent frame delivery. Containment does not rescue multiple panicking
  destructors within one opaque driver or handler aggregate.
  Native window closure is owned throughout preparation, pending publication and
  initialization. Only successful initialization releases that obligation;
  dropping an unfinished installation closes its retained window, even when a
  caller still holds another native handle.
  `unfinished_installation_closes_its_native_window` covers pre-submit abandonment
  and deferred receipt cancellation through real headless close callbacks.
  Development-agent notification belongs to the installation, not the frame
  driver. Native initialization may synchronously close the window or tear down
  the host; joint membership and native closure are rechecked before handing the
  agent its window and again after the hook before reporting readiness.
  `agent_notification_follows_live_native_initialization` covers native close,
  teardown, initialization failure, closure from the hook and subsequent frame
  delivery through the private native-initialization seam. It does not establish
  operating-system activation behavior.

- **The driver agent is the host's, installed from the launch (ADR-0239).** A
  debug build, or one with the `driver` feature, adds the driver agent after
  the application's own `DevAgentHook`s when its launch names an endpoint
  (`flui_protocol::launch`), read through the platform's `launch_value`: the
  environment on the desktop and the iOS Simulator, the launching intent's
  extras on Android, the page's launch object on the web (ADR-0288 §7). With
  none, nothing is created. The event loop
  owns the hooks (ADR-0288 §7): it takes them from its configuration when it
  starts into one `DevAgentHost` kept in its state, lends that host out for
  each call so no borrow is held while a hook runs, and drops it when it ends,
  which detaches them before the windows they serve are retired. A hook that
  panics is dropped alone and the others keep
  being served (`a_loop_takes_every_installed_hook_once_and_one_that_panics_is_dropped_alone`).
  `cfg(driver_agent)`, set by `build.rs` from the profile's debug assertions
  and the `driver` feature, names the build that compiles the agent.
  The conversation is `flui_runtime::agent`'s (ADR-0288); `flui-app` keeps the
  launch and the local-socket transport, a current-user named pipe or a Unix socket
  in a `0700` directory; on Android an abstract socket (`@name`, also taken on
  Linux), whose connections from a peer other than the app's user, root or the
  shell are closed unread
  (`an_abstract_socket_serves_its_user_and_closes_others_unread`). The acceptor
  blocks in `accept`, and each
  connection's thread parks until the session's waker or deadline wakes it:
  on Unix a reader thread blocks on the socket and a stop shuts it down; a
  Windows pipe takes no timeout, so its connection looks for input every
  10 ms while nothing else wakes it. No thread waits on an answer. An app
  launched without an endpoint runs no agent thread
  (`an_app_launched_without_an_endpoint_starts_no_agent`). Under
  `EXIT_ON_DISCONNECT` the connection admitted as the driver (ADR-0288 §8) is the one: when
  it closes, the loop quits past every close guard and the process exits with
  `EXIT_DISCONNECTED` after the teardown; the agent detaching asks no exit.
  `the_driver_agent_contains_every_failure` covers the refusals, timeouts,
  closed windows, events, a client that stops reading, a bind failure and the
  exit; `reads_the_counter_and_taps_it_by_element_and_by_locator` the
  conversation over a real socket or pipe.
  A debug build also journals its backend for the agent's recordings, a native
  host's and a page's alike (ADR-0288 §11, ADR-0390, `cfg(native_journal)`,
  which a `compile_error!` holds to the profile's debug assertions on every
  system with a transport): the runner installs `flui-native`'s line capture on
  the loop's thread before it starts the platform (`current_host()` names a
  native backend first, a page's is `web`), since a registry reports only to
  the capture present when it was made, and ends it right after the launch is
  read when no agent is served
  (`a_loop_nobody_serves_ends_its_native_journal_so_no_line_reaches_it`). Every
  runner holds it in a `JournalStart` until then, which ends it when dropped
  unsettled: the platform failed to start, another instance took the launch,
  the runner unwound; a page starts through `start_journaled`
  (`a_loop_keeps_its_journal_only_when_its_platform_starts_and_the_agent_is_served`,
  `a_journal_whose_start_goes_unsettled_ends_and_one_handed_to_its_loop_stays`). A
  served loop keeps it, attaches its `NativeLines` to each UI runtime it hands
  the agent, and the hello lists `native`
  (`the_hello_lists_the_native_layer_only_when_the_loop_journals`); a page's
  conversation carries the `recording.native_line` lines to its script like any other
  (`a_page_conversation_carries_the_native_layer_of_a_recording`).
  In a page the transport is `flui-native`'s page export: the global the launch
  names takes `connect(onLine)`, each connection's conversation is a task of
  the page's executor that hands the script's lines to its session, keeps the
  session's deadline with the page's timer and writes to `onLine` with nothing
  borrowed. The export is not `Send`, so a page task holds it and the hook a
  handle; stopping stops the service at once and ends the connections at the
  page's next turn. Under `EXIT_ON_DISCONNECT` the page's loop quits, which
  ends its hooks. The conversation runs on the Linux host with the test as the
  page's event loop
  (`a_page_conversation_answers_its_script_and_ends_when_the_script_closes_it`).

- **Quit is a closed operation.** The host stops installed runtimes in mount
  order and restores each checkout before continuing. A failing lifecycle
  listener cannot skip a sibling; reentrant work waits until notifications
  finish. `panicking_stop_notifies_siblings_and_restores_runtime_delivery`
  covers individual and competing listener failures and subsequent delivery.

- **Recovery does not start new windows.** An operation's own panic is
  contained where it ran (ADR-0258 §1) and leaves the turn healthy, so the
  window work it accepted runs in the same turn
  (`a_contained_callback_failure_runs_accepted_window_work`). After a failure
  that leaves the turn (a host hook's, or a terminal one), owner completion
  still retires native resources and settles terminal notifications, but
  leaves new main/secondary installation work for a healthy owner
  opportunity. An already-published secondary installation still settles its
  receipt and releases its loop-liveness reservation during recovery.

- **Native roots preserve accepted event order.** A fresh input or window event
  joins the existing owner FIFO, including when a continuation has been posted
  or failed. A physical callback spends its shared budget on that FIFO; it cannot
  prioritize a new key over older metrics, lifecycle or input. A keyboard reply
  unavailable before the native callback returns suppresses native default
  handling. `native_keyboard_cannot_overtake_queued_window_changes_and_keys`
  exercises the installed input callback and surface-metrics application;
  `carried_work_shares_one_callback_budget_across_runtimes` pins bounded progress.
- **Prepare windows before publishing membership.** Native identity reads and
  presentation assembly run outside `APP_RUNTIME` borrows. Assembly can reenter
  the host, so shared installation revalidates the exact authorizing presentation
  before publishing either membership. Refused presentations remain owned outside
  the registry borrow. `native_identity_is_observed_before_registry_publication`
  and `presentation_assembly_reentry_revalidates_its_authorizer` exercise platform
  callbacks, authorizer closure with and without a surviving sibling, and reuse
  of the refused window's native identity by the next installation.
- **The engine stays here.** The UI runtime renders through a
  `flui_runtime::sink::FrameSink` and names no engine type. This crate's
  one sink is a window's `RasterSlot` frame (ADR-0305), the web's canvas
  included.
  The raster host maps a slot's `FrameStatus` to its `SubmitVerdict` one to
  one; the UI runtime's own tests script verdicts and never reach it.
- **Every native window is a slot on one GPU context.** The loop's
  `RasterHost` (`runner/raster_host.rs`) sits in the composition root as
  `Rc<RefCell<_>>`. The first window to attach bootstraps the context on the
  owner platform's display connection and places a `RasterExecutor`; each
  later window mints a slot on it. Inline, a frame is sent and the executor
  turns at once, so its settlement is in hand before the pump returns; a frame
  that finds the host already turning is answered `Retry`. Threaded (the
  Linux and Win32 hosts; every other host stays inline, `desktop_placement`,
  ADR-0305 §10), a frame is answered `Queued` or `QueuedReplacing`, two may be
  in flight (one for a window whose compositor paces its surface, since only
  the present arms the frame callback that withholds its next frame,
  ADR-0305 §5), the raster thread's wake asks every window for a frame, and each
  window's wake hands its slot's settlements to `UiRuntime::settle_frame`
  before its frame gate (`RasterSlot::settle`): what they became paces the
  window and counts toward its first reveal, and a panic of the code they ran
  is resumed at the end of that window's own wake. A step of a live resize on
  Win32 (`FrameRequest::resize_step`) waits for the window's frames before its
  turn and for its own after it, each for at most `RESIZE_STEP_BOUND`
  (ADR-0523 §3). The host stamps each
  frame with the generation the executor's record requires at that moment, and
  makes a window's surface again over its kept `SurfaceTarget` when the record
  asks for one. The context retires with the loop's owner platform
  (`OwnerHostClearGuard`), never in the thread's teardown, where wgpu's own
  thread-locals are gone. `two_windows_draw_on_one_device` and `native_linux`
  exercise it.
- **A popup's input waits with its window's.** `WindowRoutes` holds what a window and its popups report
  before the route is there in one queue, and hands each input on with the popup that reported it, which
  the runner addresses as `InputSurface::Popup` (ADR-0536 §6).
  `a_press_on_a_popup_chooses_the_item_under_it` exercises it.
- **A popup is drawn on its own surface, after its window.** The host hands the surface over through
  `WindowHandler::popup_surface_changed`, and `RasterHost` keeps a slot for it beside its window's
  (`raster_host/popup_slots.rs`, ADR-0536 §5). The page is drawn from the scene the window last sent,
  kept for as long as it shows a popup, so a surface that comes late needs no frame of the window's.
  What becomes of the page's frame never changes the window's verdict: one that was not shown is
  drawn again on a pace of its own, and one a panic or a lost device took waits for its next change or
  the new device. The slot follows its window's visibility, display colour and latency. It lets go of
  the surface before the call that releases it
  returns, a raster thread waited for (an inline executor that met the host turning does when the turn
  ends, as for a window), and before its window's slot goes.
- **A run reads time from its own clock.** `AppRuntime::clock` is a `ClockSource`, the system's
  or the `ManualClock` `HeadlessRun::start_on_clock` installs, and the runner's deadlines, its UI
  runtimes, the placement host, clipboard expiries and the raster executors read it
  (`runner::run_clock`). A bound on a wait for another thread or the OS reads the wall clock,
  marked `// wall clock:`, and `the_runner_reads_the_run_clock` refuses any other system clock
  read under `src/app/runner/`.
- **A slot's snapshot carries the frame's cadence, and a window's frames draw its tracks.** The raster
  host copies the `ScenePublication::cadence` the UI runtime stated onto the `SceneSnapshot` it
  sends (ADR-0439 §3), and a raster thread draws a tracked layer at each tick of it. Inline, the
  window's own frame draws them (`FrameSink::draw_tracks`): the executor draws the scene again at
  that frame's time (`Ticks::InFrame`) unless the frame's own scene shows it already, and the
  runtime asks for the window's next frame while a track moves, as for an animation of the tree.
  No other turn of the executor draws a tick, so a frame with a
  scene of its own draws once, and the host paces the tracks at the display's rate.
  Each window's settle and pump take `RasterSender::take_track_settled` for its
  slot and hand it to `UiRuntime::settle_tracks` (`RasterSlot::settle_picture`), with no borrow
  of the host held; the hooks' first panic is resumed with the wake's or the frame's own. They take
  `RasterSender::take_tracks_cut` there too, and where a slot is hidden, and repaint a window whose
  tracks were cut on their way: a hidden one once it is seen. `RasterSender::take_redraw_owed` they
  answer with `UiRuntime::redraw_primary_scene`: the picture lacks glyphs that the next draw of
  the same scene has (ADR-0511 §2), or a list waits to be drawn again after a panic (ADR-0540 §2).
  Such a panic, of a frame that was shown, is reported as a failed frame's is
  (`RasterHost::take_frame_panics`) and refuses no frame.
- **The platform owns a window's surface.** Android and iOS take a window's
  native surface away (`TerminateWindow`, a backgrounded scene) and give it
  back; desktop platforms never do. The runner reports both to
  `RasterHost::set_surface`, which releases the slot's surface before it
  returns or makes it again at once, and a device the executor gave up on is
  asked to rebuild when the window returns. A released window's frames make
  no surface of their own; a surface the backend refuses is asked for again
  at the window's `RestorePace` (16 ms doubling to 1 s), only while the
  window is shown. `RasterHost::window_deadline` (that deadline and the
  device's next turn: its next rebuild or the deadline of its request under
  way, whose answer asks every window for a frame) is what a window's frame gate counts, and the
  loop's wake (`AppRuntime::next_wake`, on every platform) counts it for each
  window whose frames run (`RasterHost::wake_deadline`), so no window's
  deadline wakes the loop while only another window's frame would run. A native
  loop serves a due deadline with a frame of its windows; the Win32, X11,
  Wayland and UIKit loops wait on that instant again only after a frame ran
  (`flui-native`'s `owner::wake_deadline`). A window whose
  native surface does not exist yet is taken as released until the platform
  reports one. The development scene plugin draws through
  `RasterHost::render_immediate`, after which the window's next frame draws in
  full. The `raster_host` tests exercise each over scripted slots.
- **Resize uses the installed driver's lifetime.** Addressed resize checks out
  the same native driver as frame delivery. Its strong lease restores the exact
  registration or retires it after reentrant teardown, without consulting TLS.
  A sibling presentation cannot resize that driver's surface. A desktop window
  records the size its next frame is configured for, on every native
  platform; web preserves canvas rounding at fractional DPR.
  `resize_uses_the_installed_driver_lease_through_failure_and_teardown` pins
  retry, reentrant teardown, competing resource failure and subsequent delivery.
- **Native operations retain their owning registry.** `NativeBindings` owns window
  routes, frame drivers and close-request registrations. Frame and resize hold it
  through lease return, even when callbacks release the last external handle.
  Final release withdraws routes and retires resources independently, preserving
  the first failure. An outliving close-request router retains no old handlers.
  `native_operation_retains_owners_after_the_last_external_handle_is_released`
  covers normal release and competing operation, driver and handler failures.
- **Transient render failure retains demand.** Both sinks distinguish `Retry`
  from `Failed` (tried again after the dropped-frame backoff), from `Refused` (a surface or size
  the device refuses, or a renderer that panicked on the scene, which waits for the window's next
  change; ADR-0334) and from device recovery. The raster completion publishes
  retry debt reliably even when telemetry acks are full; the UI runtime retains epochs
  and requests a paced full repaint (ADR-0101). Pinned for the host by
  `every_settled_verdict_maps_to_its_submit_verdict`, and for a slot by flui-engine's
  `window_slots` table.
- **A frame carries the surface generation it was laid out for.** The host
  stamps each frame with the generation the executor's record requires when it
  is sent, and the executor refuses a frame of an older generation, even at an
  unchanged size: a surface made again after measurement cannot make an old
  scene fresh. flui-engine's
  `a_frame_stamped_before_a_restore_is_refused_on_its_generation` and
  `a_resize_answer_is_matched_to_its_send_by_generation` exercise it over
  scripted slots; they prove that boundary, not native callback reachability
  or GPU output.
- **A runner's frame is gate → pump → pacing.** Each runner's frame wake carries
  `RuntimeTask::Frame` with its installed surface binding. The concrete driver
  owns its backend resources across wakes; one `UiRuntime::enter` holds the owner-inbox drain
  (`UiRuntime::drain_owner_inbox`), the pre-frame runner work and the wake gate
  (`wake_action`, `frame_is_dirty`, `FallbackGate`, ADR-0353), which stays per
  backend here; the render arm calls `UiRuntime::pump` (ADR-0083 §1), the
  background arm `UiRuntime::pump_background`; the pacing after it only reads
  flags. No runner drives scheduler phases itself (pinned by
  `runner_frame_ordering`'s source scan over every runner file, `ios.rs`
  included). A driver lease restores its resources without consulting TLS;
  closing its originating presentation retires them even if another presentation
  becomes the logical primary. Close admission also refuses later async renderer
  publication, while an earlier accepted frame can still finish.
  `installed_frame_driver_contract` exercises product scene submission, stale
  binding refusal, reentrant teardown, competing failures and close-time
  publication through a private driver seam without requiring a native GPU.
  Android and web register native close and platform quit through
  `WindowInstall::terminal_callbacks`; the same table invokes both callbacks
  through the headless platform and refuses publication after either terminal
  notification. This tests callback wiring, not native GPU destruction or browser
  execution.
- **Native retirement follows registry mutation.** The close-request router
  returns removed handlers without invoking their destructors. App completion
  releases handlers and frame drivers individually through `NativeRetirement`,
  outside TLS and store borrows, preserving the first failure.
  `native_owners_retire_independently_after_registry_removal` covers ordinary
  close and full teardown, including competing destructor failures and the next
  scene. `retiring_a_handler_preserves_its_reentrant_registration` pins that a
  handler installed during an outgoing capture's destruction remains registered.
- **Owner events describe observations, not executable callbacks.**
  `RuntimeTask::Event(RuntimeEvent)` carries presentation input and window state.
  `RuntimeDispatcher` carries fonts, host lifecycle and background work by
  `UiRuntimeId`; closing its original window does not revoke runtime authority.
  Both use one FIFO and physical callback budget. `FontsChanged` invalidates all
  presentations; `SurfaceRestored`
  requests a full repaint of the window whose surface came back.
  Native surface callbacks end the raster host's turn before dispatch.
  `TestCallback` exists only under `cfg(test)` for private failure injection.
  The installed driver executes its backend frame protocol; extracting the owner
  host remains ADR-0083's migration work.
  `owner_dispatch_matrix` pins font registration fan-out/reentry and
  `recovered_surface_notification_resubmits_the_scene` pins a real scene
  submission after an idle frame, rather than a dirty-flag change.
  `font_notification_survives_the_primary_window_closing_before_delivery`
  separates font invalidation from redraw caused by close. Background polling
  also survives primary close and rejects a replaced runtime incarnation.
- **Device recovery brackets the pump.** On every native platform the
  executor asks for a lost device's replacement on a worker in the turn before
  the frame or in the frame's own turn, and installs it in the turn after the
  answer, which asks every window for a frame;
  attempts are paced on its own backoff; `RasterSlot::pump`, which the
  desktop, Android and iOS drivers share, maps its `DeviceHealth` to the
  presentation's `DeviceRecovery` before and after the pump, and a device
  that came back before the frame marks the tree for a full repaint. The
  pump's frame timestamp is the wake's own `now`.
- **Native frame callbacks run outside the raster host's turn.** A frame
  that finds the host already turning (a re-entry from code the turn runs) is
  answered `Retry` before it touches damage history, and work that must not
  be lost (a detach, a surface change, a memory trim) is deferred to the end
  of the turn that holds the host. The runtime and frame-driver execution
  leases remain in force: reentrant owner operations join the FIFO.
- **Web runs no frame before its canvas has a slot.** The web awaits its GPU
  context (`GpuContext::bootstrap` in a spawned future) and then attaches the
  canvas's slot on the raster host (`RasterHost::attach_bootstrapped`); until
  it has, a render wake returns without pumping, so no begin, draw or
  post-frame callback runs, and the UI runtime stays dirty for the first
  animation frame after it arrives. A lost device or WebGL context retires the
  executor with its slot before the next context is asked for, so no two
  contexts present to the canvas, and the slot attached on the new one starts
  healthy and draws in full; its texture images come from the slot it
  replaces. A build that fails is asked again at the next animation frame and
  never given up (`docs/gaps.md`). wasm-only: CI's `wasm-check` job
  compiles it; nothing on this host runs it.
- **A window reaches a UI runtime with its bridge.** `runner::presentation_window`
  reads a host window's accessibility bridge once and pairs it with the
  window in a `PresentationWindow`.
- **The app's fonts are one host scan and one collection, fed off the owner
  thread.** `SharedEngineServices::resolve`, reached before the first UI runtime is
  built, builds the app's `FontCollection` with the bundled faces and a
  `HostFontFeed` (`FontCollection::with_host_feed`); once the fonts the app
  registered before the start are in, the runtime launches the feed on a
  `flui-host-fonts` thread, which scans the host once (`HostFonts::scan`,
  fontdb), adds its faces and wakes the owner. The first frame does not wait
  for it. Every top-level owner turn (`dispatch_platform_ui_runtime`) asks the
  runtime whether the collection's generation moved since the UI runtimes were
  last told (`AppRuntime::take_font_change`) and, if so, sends every UI runtime
  `UiRuntime::fonts_changed`; a registration is announced the same way
  (`runner::fonts::announce_font_change`). A notice a UI runtime refuses because
  its presentation is closing or stale is not retried: its pipelines still
  see the new generation at their next frame. The feed's thread is detached
  and outside the runtime's execution services, which may refuse a job and
  drop it, while the feed must run once (ADR-0416 §7). The scan is a value dropped once
  the feed is done, and no font state is process-global. Every UI runtime the
  runners build gets a clone of that one collection. This crate's unit tests
  park the feed with its wake (`park_host_feed`), so none lands in the middle
  of a test, and a test runs both
  (`the_runtime_launches_one_host_feed_for_every_ui_runtime`,
  `the_host_feed_runs_off_the_owner_thread_and_wakes_once`,
  `a_landed_host_feed_wakes_every_ui_runtime_window`). An application a test
  runs whole (`flui_app::testing::HeadlessRun`) drops the feed unrun
  (`AppRuntime::leave_out_host_fonts`,
  `a_headless_run_launches_no_host_font_feed`).

- **State only the loop's thread reaches holds no lock (ADR-0323 §1, §5).**
  The close-request router and the handlers it calls, the host's memory
  receivers, a window's pacing fallback, background pace and first reveal,
  the browser's GPU-loss ledger, an installation's closed flag and window
  snapshot, the data-transfer slot and direct mode's renderer are `Rc` with
  `Cell` or `RefCell`: each is reached only from the loop's routes, its frame
  drivers and its wake-deadline query, none of which another thread calls.
  No call checks its thread at run time: the router and a handler are
  neither `Send` nor `Sync` (`flui-runtime`'s `close_request_matrix`, where
  the router lives with the other owner-turn steps, asserts it), and a thread
  that runs no loop finds no runtime of its own, so a close it asks for is
  answered `PresentationCloseError::NoHostedRuntime`
  (`a_close_from_a_thread_without_a_loop_is_refused`). A table is borrowed
  only inside its owner's methods (the router's publication holds the router,
  not a borrow of its table), and code the owner does not own (a handler, a
  guard's signal, a receiver, a `tracing` event, a window command, the drop
  of a removed entry) runs after the borrow ends: a handler that closes its
  own window from inside its answer finds the router free
  (`a_handler_that_closes_its_own_window_closes_it_once`), and a subscriber
  that reads the pacing deadline inside its event finds it stored
  (`a_subscriber_reading_the_deadline_inside_its_abandonment_event_finds_it_gone`).
  Direct mode's closure builds its scene with the renderer free; a scene
  built across a resize is not drawn and the frame is asked again, and a
  frame asked for inside the build declines
  (`a_scene_built_across_a_resize_is_not_drawn_and_the_frame_is_asked_again`,
  `a_frame_asked_for_inside_the_build_declines`). A close handler and a
  memory receiver may hold `Rc` state
  (`a_refused_quit_waits_for_the_record_then_exits`,
  `an_owner_thread_memory_receiver_is_reclaimed_per_notice`). What another
  thread reaches keeps its lock or atomic: the application's handle and its
  device retry, a pending window's waker, the frame wake and redraw flag, the
  raster thread's redraw list, the agent endpoint, workers and services,
  storage lanes and the development hooks.

## Mapping decisions

### Lifecycle observations are typed and lossless

Desktop primary and secondary windows, UIKit and Web submit their initial
execution, focus and visibility as one `WindowObservation::Snapshot` after
registering callbacks.
The queue entry supplies its exact presentation incarnation; the payload cannot
capture a different target. Android does the same: its focus, visibility and
execution callbacks are addressed observations, and the application lifecycle is
derived from them (`derive_lifecycle_state`), as on iOS; no Android callback sets
the lifecycle itself, since focus alone never means paused. These paths carry
closed operations.

Snapshots and lifecycle transitions stay lossless and ordered. A suspended or
unfocused observation can cancel pointer sequences and notify lifecycle listeners;
retaining only the newest observation would erase those effects. This is why
[Tokio watch](https://docs.rs/tokio/latest/tokio/sync/watch/index.html), which retains
only the latest value, is not a replacement for this part of the queue.
Existing `VecDeque` storage and incarnation/close admission remain sufficient;
no new channel or scheduling abstraction is needed for these events.

`web_startup_samples_native_changes_after_mount_and_observer_registration`
exercises `WindowInstall::submit_web`, the complete post-mount bootstrap phase
used by `bootstrap_web`, through a real headless owner. Callback wiring, native
sampling and addressed publication share that phase; the test installs neither
focus callbacks nor observations itself. Native focus, visibility or execution changed during mounting reaches
the addressed owner instead of retaining its constructor observation. An
unfocused, visible running window remains eligible for rendering, and focus
restoration reaches the same owner. Later native visibility changes use the same
installed observer: hide disables frames and show restores the lifecycle without
overriding suspended execution. This headless test does not execute GPU
construction or browser document/system focus transitions. Omitting the
production phase's snapshot makes the mount-time focus-loss row fail.

The public runtime owner test
`mounted_shortcut_recovers_after_native_focus_loss_without_replay` retains the
mounted `Focus` target through native loss and restoration. A missing foreign
release creates no synthetic key or replay: the next owned press runs the
`Shortcuts` action once. DOM admission remains the Web producer's responsibility,
independent of the runtime's retained logical primary focus.

This narrows the arbitrary-operation surface but does not complete ADR-0083's
closed owner vocabulary or bound lossless queue memory. Backend frame pumps still
capture renderer, recovery and pacing state. Their replacement needs
registration-lifetime host drivers and explicit wake admission before extraction
into the runtime; those host resources must not become runtime dependencies.

### Owner work yields between finite batches

The owner-local cross-UI runtime FIFO is cooperative: one logical operation is
never preempted internally, but a continuation callback executes at most 32
operations and then requests one later opportunity. Fresh native roots and
the carried FIFO share that physical-callback budget. Desktop and iOS use the platform
owner signal, Android pokes its window without falsely marking a frame dirty and
acknowledges that opportunity only while native execution is running,
and web consumes the logical continuation on its already-scheduled next RAF.
Stale operations still consume budget because validation and captured-value
destruction are real owner-thread work. A platform adapter may synchronously
re-enter its frame callback (the web window can do this from `request_redraw`);
that entry is a nested root of the existing physical callback and shares its
budget rather than consuming or finishing a second continuation opportunity.

Fresh native roots run synchronously while that callback still has budget;
excess roots join the carried FIFO rather than extending an event-loop turn.
An iOS continuation does not synthesize another background `Pump` for every
retained scene: it spends that callback on the carried FIFO, so a scene count
at or above the batch limit cannot starve old work or grow duplicate pumps on
every continuation. It re-arms one ordinary owner opportunity because the
platform signal coalesces causes; once the carried FIFO drains, that later turn
still services any async/frame wake that shared the continuation callback.
A close therefore installs a terminal barrier for its exact
presentation incarnation when admitted; later work for that address is
refused even before the bounded queue executes the close. The same barrier
revokes authority to install a sibling presentation alongside the closing
address, so a delayed shared-window completion cannot change an admitted
whole-UI runtime close into a partial close. This deliberately
diverges from a single total FIFO across independent native and owner-local
ingress: responsiveness has priority, while per-queue FIFO and terminal
ordering remain explicit and tested.

### A frame route answers what became of its request

A window's handler answers `frame_requested` with a `FrameOutcome`
(ADR-0254 §4), and a loop that waits on a wake deadline asks again for the
same due instant only after a frame that ran. Once a window's frame route is
set the route gives the answer (`WindowRoutes::route_frame_requested` takes
`FnMut(FrameRequest) -> FrameOutcome`), and every runner's route is
`dispatch_platform_frame`:

- a frame the owner accepted is `Produced`, whether it ran in the call or
  joined the owner turn that is running. That turn runs it once, and the
  platform has no later moment to count it, so answering `Declined` would
  leave work the frame put back at the same instant unasked for. A host that
  shuts inside that turn drops the frame it had queued: the platform counted
  it, asks once more, and that request is refused;
- a request whose presentation is gone is `Declined`, by name: the UI runtime
  was replaced (`StaleRuntime`), the binding is another presentation's
  (`StalePresentation`), the presentation is closing (`PresentationClosing`),
  or no runtime is left and the host is shut (`RuntimeUnavailable`). No frame
  ran and none will, and `Produced` would have the loop arm the same due
  instant on every iteration for as long as a deadline nothing serves stays
  due;
- a request off the owner thread (`WrongThread`) or inside a pure publication
  of the owner's registry (`Busy`) is a defect of this crate, and panics with
  its invariant: a window calls its handler on the thread that opened it, and
  nothing native runs inside a pure publication. The window contains the
  panic and answers `Failed`.

`a_frame_request_is_answered_by_what_became_of_it` holds the mapping, the
queued frame that runs once and the one a shut host drops, and
`window_routes_contract` that the window passes the route's answer on.

### The host keeps window placements in the application's storage

A window that remembers its placement (`AppConfig::restore_placement`) keeps
it in the storage the run's capability registry provides: the application's
override of `StorageCapability` when it registers one, otherwise the host's
own store. The host acquires it through `flui_runtime::capability::HostCapabilities`
over the launch registry, once per window that opens ([ADR-0338](../../docs/adr/ADR-0338-the-host-acquires-capabilities-from-the-launch-registry.md)).
The state is one `runner::placement::PlacementShared`, held by the
application runtime and by each remembered window's close handle; each list is
a cell of its own, borrowed only for a step that runs none of the
application's code. Storage, a provider and a window's subscription always
run with nothing borrowed.

- **A runtime nobody sees is served by the owner's turn (ADR-0507).** A window
  system gives a window nobody sees no frame, so while a runtime runs none its
  timers, tasks, commands and posted work run in `serve_unseen_runtimes`, which
  every runner's `on_wake` calls: one `RuntimeOperation::Background` per such
  runtime through its frame driver, at most once in `BACKGROUND_TURN_PACE` for
  the loop. A frame such a window is given all the same (Win32, X11) asks for
  that turn. A runtime whose window counts as seen and is given no frame for
  100 ms is served the same way until one comes. A new runner calls it from its `on_wake`; a new piece of per-frame
  owner work goes into the driver's wake, which both turns run
  (`runner_unseen`).
- **The owner's turns come from the turn deadline (ADR-0343 §1).**
  `AppRuntime::turn_deadline` answers `AppHandler::turn_deadline` with the
  placements' next due instant and the main window's read bound (and, on every
  host, the next expiring clipboard entry's clear, below, and the next portion
  of what left the trees); every host
  gives the owner a turn at it, with or without a window open, and asks no
  window for a frame. The answer may be past: a held write's
  `last_attempt + interval` is, when the change arrives after the interval
  ended. That change, made outside a turn, asked for one turn
  (`announce_turn_deadline`), and that turn serves the past answer; the seam
  never arms an instant not later than the last turn it served. Work ready now
  is no deadline: a storage answer wakes the owner itself, and a close carried
  over asks for a turn (`PlacementShared::ask_turn`).
  What left the trees is freed behind the input (ADR-0541 §3): `serve_freeing`
  frees a portion and plans the next turn at one instant after it
  (`FreeingTurn`), a pace later where another operation is under way (a modal
  loop of the system inside a runtime's own code) and nothing can be freed.
  Placement adds nothing to the frame deadline. A change made outside an owner
  turn (a window's report, a close, a display change, a window queued for its
  read) that moves the deadline asks for a turn
  (`PlacementShared::announce_turn_deadline`), after which every host reads the
  deadline again.
- **The read never blocks the owner.** `PlacementRecall` starts the read
  before the window opens and settles with a typed outcome (`Recalled`). The
  window waits at most `RECALL_BOUND`, measured on the run's clock
  (the system's, or the `ManualClock` a headless run starts on), and then opens from its
  configuration. The main window waits in `MainController::recalling`; a
  window opened through `Windows` waits in `PlacementShared::awaiting`,
  its failures then reaching its `OpenWindow`.
- **A late answer is never applied.** The read belongs to the window that
  started it and is dropped when the window opens, so an answer after the bound
  has nothing to arrive at.
- **Failure costs the placement, not the launch.** A provider that refuses or
  panics, a storage whose read or future panics, and bytes that are no
  placement (`WindowPlacement::from_bytes`, then `resolve` against this run's
  displays, which moves a window back onto a live display) each open the
  window from its configuration. A panic is reported and its payload
  discarded.
- **A position is placed on a display when the window opens (ADR-0364).** A
  restored placement opens at the `WindowPosition` `resolve` gives, on the
  display it chose; a configured `AppConfig::position` is whole logical
  pixels of the primary display (the first where none is marked), which
  `AppConfig::window_options` turns into a position against the owner's
  display snapshot at every open site (the main window, a
  secondary window, Android and the web); it is the one way to build a
  window's options from the configuration. A window state with no position
  stores nothing, and one whose position names a display the snapshot lacks
  keeps the placement stored before.
- **Only the user overwrites a placement the run could not read.** After a
  read that timed out, was refused or panicked, the recorder holds
  `StoredPlacement::Unknown`, which owes nothing until a change the host
  states was the user's (`ChangeOrigin::User`): the report that carries the
  change says `WindowState::interaction` is the user's
  (`WindowInteraction::is_user`: `UserPlacing` or `UserResizing`; ADR-0343
  §2, ADR-0354 §4).
  Nothing is inferred from what did not change nor from the report before:
  where the window opened, a display or scale change, a window manager's
  adjustment, an application's command and a change after the user's
  placement ended never write, and on a host that says `Unknown` nothing does
  until the read succeeds another run.
- **Writes are bounded.** At most one every `WRITE_INTERVAL` while the window
  changes. A refused write is tried again after twice the wait of the attempt
  before, `WRITE_ATTEMPTS` times in all, and then not until the window's
  placement changes or the window closes; giving up is reported once, and an
  idle application asks for no more turns.
- **Closing and ending.** A closing window hands its last placement to storage
  and the owner turns on. A close that finds the state busy answers
  `Closing::Deferred` and is carried out at the next turn. The loop's teardown
  waits for every write still out within the exit deadline's services part,
  before the pools close, running what providers post back meanwhile, and
  names each placement storage did not take. A session end does the same after
  the application's own work and the documents, within what the budget has
  left and at most `SESSION_END_PLACEMENT_BOUND`.
- **One window, and one writer, per name.** An open window holds its
  placement's `StorageName`; a second window asking for it opens from its
  configuration and is not remembered. A window reopened under a name whose
  closed window still has a recorder takes that recorder's placement, its
  knowledge of what storage holds and its write in flight
  (`PlacementRecorder::hand_over`, `HandOver::Taken`): the new recorder takes
  storage's answer to that write before it starts one, and the closed one owes
  and writes nothing more. While storage's code is running that write
  (`HandOver::Busy`), nothing moves and the reopened window is not remembered.

`placement_recorder` (the model's table) and the runner's `placement::tests`
hold each rule.

### An expiring clipboard entry is owed one clear, served at the turn deadline

The built-in clipboard provider holds the loop's `ClipboardExpiries` beside the
host's clipboard (ADR-0363 §2): every expiring write a handle passes on
(`ClipboardWrite::expires_after`) owes one clear at its time, counted from the
write's request and answered through the writer's UI runtime. A host that
answers `ExpiryClearing::Unavailable` (the web) is owed none.

- **The time is a turn deadline.** The earliest owed time is part of
  `AppRuntime::turn_deadline` on every host (the route is installed with the
  owner on all of them), and the owner's turn (`serve_clipboard_expiries`, from
  each runner's wake handler) asks the host for every clear due by its own
  time; a clear asked is no longer owed, so a served time is not armed again.
- **A clear names its own entry.** The host clears only the entry the clear
  names while the system still shows it, so a later write that lands takes the
  clipboard from the entry and the clear does nothing: a second expiring write
  replaces the first's time without the first's clear touching it, and where
  the second failed the first entry is still there for its own clear.
- **A lock clears now.** `SystemNotice::SessionLocked` and `Sleep` ask the host
  once to clear whatever expiring entry it holds (`ExpiredEntry::Any`), once any
  expiring write was made, before the application's subscribers hear the
  notice and contained apart from them; a retry of that clear is dropped once a
  later expiring write is made.
- **The loop's end asks once.** Right after the UI runtimes retire and before
  the flush, within a budget of its own (`EXIT_CLIPBOARD_BOUND`), the host is
  asked the same, once any expiring write was made.
- **A clear the host could not see the clipboard for waits for the
  application in front.** `Unseen` stays owed with no deadline until a UI
  runtime is `Resumed` again (`OwnerEffects::runtime_lifecycle`).
- **A clear the host could not reach the clipboard for is owed again** on
  `CLEAR_RETRY`, at most `MAX_CLEAR_RETRIES` times; at most `MAX_OWED` clears
  are owed at once, the oldest given up past it.
- **Each step contained.** The rule asks each clear contained apart; the desktop,
  Android and iOS owner turns contain the clear apart from their other steps,
  resuming the first panic after all of them.

`clipboard_expiry`'s table holds each rule over a host the test speaks for;
the runner's `clipboard_expiry_tests` hold the wiring (the provider, the turn
deadline, the lock and the loop's end) through the headless platform, the
expiries timed on a manual clock (`ClipboardExpiries::set_clock`).

### Native execution caps remain presentation-local

ADR-0072 adds a window execution observation to the existing presentation facts.
Suspension caps only that presentation at Paused; a running sibling can keep the
shared scheduler eligible. Host suspension and terminal close remain stronger than
late local Running/focus/visibility events. Callback registration precedes a batch
snapshot, whose execution/focus/visibility fields are committed together before
reconciliation and public lifecycle notification. Input cancellation uses the same
addressed path as focus loss and runs before lifecycle observers.

The facade continues to expose AppLifecycleState through its existing lifecycle
handle, without adding raw platform control types. A surface restoration failure
stays released and skips GPU work. Existing device recovery does not imply an
automatic surface recreation retry; another availability request is currently
required. Scene migration and background owner waking remain explicit follow-ups.

### What the operating system opens has one destination, decided at the runner

The rule is [ADR-0339](../../docs/adr/ADR-0339-an-opened-url-has-one-destination-decided-at-the-runner.md);
here is where the code keeps it.

- `OpenRouting` (`runner/opened.rs`) is the one place that decides, for every host and the
  headless one. A host reports what it opened (`AppHandler::opened`, or `take_launch_opened` in
  `ready`) and does nothing else for it.
- Admission is `OpenDeclarations::admit`, the rule `UiRuntime::open_url` applies again; the runner
  applies it before it holds a URL or asks for a window.
- `InstalledHost::open_target` names the destination (`OpenDestination`): the window registry's
  answer, with a window that has no presentation told apart by whether its installation is pending
  or initializing. The registry remembers the last `MAX_OPENED_ITEMS` closed windows.
- `HeldUrls` states each target's rule in its shape: the application's newest URL alone, and per
  window being installed at most `MAX_HELD_PER_WINDOW`. Its `Debug` prints counts, never a URL.
- Every URL that enters a window before its installation commits is on loan: `OpenedLoan`, a guard
  `build_lending_ui_runtime` returns and the runner hands to its `WindowInstall`
  (`lend_opened`); `WindowReceipt::finish` adds the URLs it opens as the installation becomes ready
  (`lend_to_installing`). `InstallationWindow::publish` commits it; any other end drops the
  `InstallationWindow` (`OpenedLoan::window_closed` when the window was closed) or the guard,
  before the installation is prepared. The drop only moves the URLs into `OpenRouting::returned`
  and wakes the owner through the `PlatformProxy` `OpenRouting` keeps (`bind_owner`, set in
  `ready`), on every runner, from any borrow of the loop's state (no window needed): no log line,
  no route, no navigation, so it is safe in an unwinding destructor. A loan whose navigation
  panicked (`OpenedLoan::open_each`) ends as that panic, and its URLs are refused for it. Nothing
  infers a loan from the registry; `WindowReceipt::finish` lends only its own presentation's URLs and
  navigates no other window.
- `destination` is the one authority: the routing step, the loans (`open_held_in`,
  `lend_to_installing`) and the reopen ask it. A URL for the application goes to the main window
  alone (`host::main_window`: `Open`, `Opening`, `Closed` on every runner, `Busy` while the loop's
  state is borrowed, when the URL is held and `deliver` asks for the owner turn that routes it
  (`Wait::Busy`); the desktop reads its
  `Ingress`, the other runners their one window), never a focused or first-opened other window;
  a window being built takes it only as the main window being opened (`is_main_window`, which each runner states).
- Each owner turn calls `host::route_owed_opened_urls` (desktop and web in the owner-turn hook,
  iOS in `drive_owner`, Android in its wake) while anything waits. What a loan returned is routed
  once; the URL held for the application is bound to the main window's opening (`HeldUrl::bound`,
  by `host::main_window_failures`) and refused when that opening fails, before or after its
  runtime was built. `Ingress::settle` and `fail_pending` ask for that turn through the ingress's
  own proxy, from any thread. Never a second
  opening for one URL.
- `OpenRouting::route_held` is the one step for "a URL is in the hold": into an open presentation
  (made visible by `reveal`: shown, restored, brought forward), kept, bound, refused, or the main
  window reopened through `host::reopen_current_run`, whose `ReopenAnswer` says whether the
  controller took it; a URL whose reopen was not taken is refused (`Refusal::ReopenNotTaken`).
- `Ingress::request_native_show` keeps a reopen asked during a quit and shows it only if the quit
  is abandoned.
- Every refusal is one `tracing` warning with the count and `Refusal::reason`, never the URL.

Pinned by `runner_open`'s rows and the failed-bootstrap rows of `app_handler_routes`.

### A window opened through `Windows` is a content window the loop's table answers for

The rule is [ADR-0446](../../docs/adr/ADR-0446-a-window-is-opened-through-a-context-capability-and-closes-with-its-owner.md);
`flui-view`'s `WindowTable` keeps every record and rule, and `runner/window_host.rs` only maps its
`WindowHost` calls onto the secondary-window machinery.

- One table per desktop loop (`DesktopLoop::windows`, a `LoopWindows`), kept across a development
  restart. `build_lending_ui_runtime` hands every UI runtime of the loop its capability, the main
  window's included, and `compose` and `OpenRouting` hand it to `on_ready` and `on_open_files`.
  Android, iOS and the web build no table (`loop_windows` answers `None`).
- An open is admitted at once (refused as `Quitting` while a quit is notified or lets the loop go,
  `LoopGone` once the table is gone or with the loop's state busy) and holds a window
  reservation from its admission, so
  `ExitPolicy::OnLastWindowClosed` does not end the loop while it waits. It waits in
  `RunnerWindowHost::waiting`: a widget opens from a lifecycle hook inside a frame, where the
  owner platform is not reachable (ADR-0039 §6). The next healthy owner turn starts it
  (`serve_opens`, from `drain_pending_secondary_window_completions`, which asks for that turn
  again when it returns early) as an isolated content window of the configuration the loop
  started with, and its installation answers through `TableOpen::answer`; `TableOpen::open_error`
  maps each `AppWindowError` onto an `OpenError`, and a panic in the start answers
  `OpenError::Panicked` with its text.
- An installed window is answered at the owner turn after its first frame (`Mounting`): the
  frame-failure handler beside the configuration's (`install_frame_failure_handler_beside`)
  keeps a panic its tree recovered from before that frame ended, or a render object's paint panic of that frame (`FirstMount`, ADR-0478 §5), which fails the open
  as `OpenError::Panicked` and closes the window; otherwise the table hears `installed`, and
  `installed` then `closed` when the window closed first. That frame is the first wake of
  `DesktopFrameDriver::turn` that pumps the window's UI runtime, whether the pump returns or
  panics; a wake whose frames are off (`WakeAction::PumpBackground`), whose gate skips or whose
  gate panics answers nothing, as the headless host answers only after a pump that built the
  root. A scene plugin that draws the window (ADR-0391) answers the open at its first scene,
  since no widget frame runs while it draws.
- A cancel takes the root out of the open's slot and lets the reservation go: a waiting open is
  never started, and an installation that finds the slot empty discards its window.
- An ask is the window handle's `request_close` (`CloseReason::Owner`) or `request_user_close`
  (`CloseReason::User`); a close without asking
  is the queued `DueClose` a guard lets through. Every close of a runner window reaches
  `WindowTable::closed` from `close_this_window`.
- A quit, and a development restart that retires the application, fail the opens still waiting,
  installing or mounting as `Quitting`, both through `cancel_queued_windows`: the waiting and
  mounting opens in `cancel_waiting_opens`, which it runs first, and an installing open (its
  completion still queued) failed through its `TableOpen`; an installed window
  closes through the quit's own consultation.
- `runner_windows` (in `tests/main.rs`) opens a window from a widget and from `on_ready`, drops
  one while it opens, mounts a root that panics (whose panic the application's own frame-failure
  handler still hears), holds one against its owner and passes the hold
  with `close_now`, closes one on a quit and one as the user; `runner_restart` and `runner_open`
  pin the restart and `on_open_files`, and `window_host_tests` the reservation, the wait of
  a window whose frames are off for the frame that builds its root, and a runtime built with no
  desktop loop, as the web, Android and iOS hosts build theirs, that lends no `Windows`.

### UIKit process and session ownership

The owner-only background turn drains the addressed UI runtime's owner inbox,
polls its async driver, and services input deadlines without animation or a
visual frame (ADR-0199). Poll-generated commands remain for the next owner opportunity.
It uses runtime incarnation authority and the shared finite FIFO budget; nested
wakes enqueue rather than recursively poll. Background operations remain lossless
and are not coalesced across other operations. Closing one presentation preserves
background work for the surviving runtime; removing the runtime revokes it.
`background_owner_pump_drains_before_polling_without_a_frame` exercises inbox
ordering, async polling after primary close and refusal after runtime replacement.

The UIKit runner starts services, execution pools and its development watcher
once per process. Its private session controller installs a real UI runtime only for
a fresh scene session; reconnect selects the retained UI runtime. Terminal discard
uses the existing addressed close path and removes the session before disposal.
The controller's generic key permits the same production ownership logic to run
with real headless UI runtimes in host tests; it is not another lifecycle reducer or a
public raw-platform capability. Root configurations can retain application-owned
state while a new session creates fresh `ViewState`. See ADR-0073 for native
attachment lifetime, panic containment and platform limits.

### Every native host lets the scene plugin own a frame, through one seam

Every native runner (Windows, macOS, Linux, iOS and Android) asks
`ScenePlugin::own_frame` (`app/hot_reload/scene.rs`) at the start of each
presentation's frame, after the owner-inbox drain and before the dirty gate
(ADR-0391). The hook is the one the loop built with the factory of `AppConfig::dev_scene` as it
started (ADR-0311 §3). It answers `None` with no hook installed, while the presentation's frames are off
and when the hook drew nothing or panicked; the widget frame then runs. A lent
scene is drawn within the call, so an application with a scene hook is
placed inline on every host (`desktop_placement`). Its `Some(PluginFrame)`
is spent by `PluginFrame::finish` in place of the widget frame: the runtime's
background pump consumes the frame request and serves commands, tasks and due
input deadlines, then the window reports a panic of the lent render. The
desktop also counts the frame as presented for its pacing fallback and its
first reveal. Pinned by
`a_desktop_window_draws_its_scene_plugins_frame_in_place_of_the_widget_frame`.

### Scene rendering discharges the plugin payload lifetime obligation

The host calls unsafe `DevSceneHook::scene_frame` with only its synchronous
callback that lends the scene to the window's slot (`RasterSlot::render_immediate`,
`RasterHost::render_immediate`, ADR-0108, ADR-0305 §10). The engine walks
borrowed layers and ignores annotated-region payloads. Cached image bytes
are concrete `Arc<Vec<u8>>`; glyph face admission copies source bytes into the
host registry's concrete `Arc<[u8]>`. The callback therefore retains no
plugin-backed trait object, including on unwind, before the hook can unload
its image. This proof is about the shipped renderer; a callback that clones
opaque scene payloads must establish its own ordering.

The callback passes the hook's pending font reset to the renderer and returns
true only for a successful rendering result. A failed rendering logs its error
and leaves the hook's reset pending. Ordinary fallback rendering restores the
renderer namespace separately; the next plugin frame therefore cannot alias
ordinary or prior-image font IDs.

### Background worker retirement preserves progress

A worker commits its newest result, then drops the result it replaced outside
the slot lock. A panic in that destructor, or in a lifecycle diagnostic, is
contained and the pump keeps running: pending input, including input submitted
by the retiring result, is still delivered. `submit` schedules the pump before
it drops the input it replaced; if scheduling is refused, the new input is
removed and dropped, as `WorkerHandle::submit` documents. A panic in the
replaced input's destructor propagates after scheduling, and a refused input in
the same call is still dropped, under containment (ADR-0281 §3).

Pending input and pump ownership share one inbox mutex, so installing work and
reserving its pump is one transition, and so is finding the inbox empty and
releasing ownership. A pump that released ownership returns without touching
the inbox again. Host spawning and every user destructor run outside the mutex.

Discarded lifecycle panic payloads are destroyed under containment, as is a future
whose poll panicked (ADR-0281 §2, §3); healthy completion and cancellation drop the future
normally. A compute panic is reported as complete before its diagnostics run.
Pinned by `service_lifecycle_matrix`.

### A service watches the application's lifecycle, not a window's

`ServiceContext::lifecycle` is a latest-wins watch of one owner-side fold
(`ServiceLifecycle`): the state each live UI runtime's scheduler last
committed, folded into the most active one, `Detached` while none is live.
The runner feeds it where it builds every UI runtime: it notes the scheduler's
state and listens to its lifecycle; the fold holds the `Subscription` per
runtime, and the listener's capture forgets the runtime when the scheduler
drops it with the runtime or the fold closes. The fold publishes only
a change, and its table's borrow ends before a reader's waker runs. Memory
pressure reaches a service through `AppConfig::memory_reclaim`, the route that
already exists. Pinned by `a_service_watches_the_application_pause_and_resume`.

### The owner's teardown raises its failure from functions, never from `Drop`

`owner_dispatch` implements no `Drop`: the exit's failure is held in the terminal slot and resumed
by the function that ends the loop (`teardown_platform_ui_runtime`), after every step has run, so
no field drop glue runs inside that unwind. A UI runtime the exit drops raises its own first
failure only after destroying its application values (`flui-runtime`).
