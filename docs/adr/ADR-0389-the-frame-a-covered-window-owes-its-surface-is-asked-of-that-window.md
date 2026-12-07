# ADR-0389: The frame a covered window owes its surface is asked of that window

- **Status:** Accepted (2026-11-18)
- **Date:** 2026-11-18
- **Related:** [ADR-0357](ADR-0357-a-window-says-whether-it-reports-a-covering-and-a-surface-that-shows-nothing-backs-off-on-one-schedule.md)
  (a window says whether it reports a covering; `OccludedSurface`),
  [ADR-0254](ADR-0254-window-contract.md) §4 (`AppHandler::wake_deadline`) and §5 (a window's
  frame request, and an absence stated by the host),
  [ADR-0353](ADR-0353-production-is-paced-by-the-platform-and-a-frame-that-showed-nothing-waits-for-the-fallback.md)
  (what paces a frame)

## Context and problem statement

Where the window system keeps a covered window's last frame and shows it again on uncovering
(AppKit, `OccludedSurface::Kept`), a covered window whose content changed draws one frame once it
has drawn nothing for a quiet period, so its uncovering shows the content of then
(`flui-runtime`'s `ARCHITECTURE.md`, "An unseen window waits, and a covered one owes its surface a
frame"). That frame's instant was one more term of `UiRuntime::next_wake`, which `flui-app` folds
into the application's single answer to `AppHandler::wake_deadline`. The answer names no window,
so every native host delivers a due one as a frame request to every window, and arms the same
instant again once a frame of any window ran (`WakeDeadline`, the rule of every native host). With
one window covered and another shown on AppKit, the shown window's frame ran for the request, the
covered window drew nothing when AppKit ran no display pass for it, and the owed instant was
delivered again after each of the shown window's frames: the loop turned at that window's frame
rate until the covered window drew or was uncovered.

The question: how does a frame one window owes reach that window, and only it, on the host that
owes one?

## Decision drivers

- An obligation that belongs to one window is attributed to that window by a typed identity, not
  by "whichever frame ran" (`AGENTS.md`, "Recurring defects").
- A wake reported where nothing serves it is a defect: no deadline may be re-armed by frames of a
  window it does not belong to.
- The UI runtime has no platform edge (ADR-0083); a host's code runs with no runtime checked out
  and no registry borrow held.
- One rule in one place, headless included: the runtime decides what is owed and when, every host
  only serves it.
- The absence of a host capability is stated by the host, not inherited from a default
  (ADR-0254 §5).

## Considered options

1. A timed frame request of the window: `PlatformWindow::request_frame_at`, which the runtime
   makes of the presentation's own window and the host serves for that window alone (chosen).
2. Keep the merged wake deadline and let its answer name its windows
   (`wake_deadline -> Option<(Instant, WindowSet)>`), with a frame count per window in
   `WakeDeadline`.
3. Keep the merged deadline and stop re-arming a delivered instant on any frame: arm it again
   only after an owner turn that changed the answer.
4. Draw the owed frame inside an owner turn, with no frame request of the window at all.

## Decision

Chosen option: 1, because the frame is the window's, so the request that brings it is made of
the window; option 2 widens an application-level answer every host shares into a per-window
table each host must keep consistent with its windows, option 3 loses a frame that a hold left
due at the instant just served (the reason `WakeDeadline` re-arms after a frame), and option 4
runs a frame outside the window's frame path, which a host paces (a display pass, a present that
blocks) and the runtime does not.

1. **`PlatformWindow::request_frame_at(&self, at: Option<EventTime>)`** is a required method of
   the window contract. `Some(at)` asks for a frame of this window once `at` has come on the event
   timeline: the host then makes the request `request_redraw` makes, of this window alone, once. A
   later call replaces the instant; `None` withdraws it; a window closed before it is served
   reaches nothing. A host whose windows keep no surface while covered is never asked and says so
   in its body, returning at once; so does a standalone `flui_platform::testing::MockWindow`, and
   one built over another window hands the request to it. `OccludedSurface::Kept` names a window
   that serves it.
2. **The runtime asks, once per instant.** `UiRuntime::owed_frame_requests()` returns, for each
   presentation whose owed instant (`occluded_frame_at`, on the event timeline counted from the
   runtime clock's epoch) differs from what its window was last asked, an `OwedFrameRequest`: the
   instant, or a withdrawal once nothing is owed (seen again, drawn with nothing left, refused, a
   full sink, closing). `OwedFrameRequest::deliver` calls the window's `request_frame_at` and then
   records the instant as asked, so a host that panics is offered the same instant by the next
   call, and an instant once asked is not asked again whatever other windows draw.
   `UiRuntime::next_wake` no longer carries the owed instant.
   **Only its window's served request makes the owed frame due.** A frame the presentation's own
   window delivers once its instant has come (`note_frame_request`) serves it: the presentation
   marks it served, `UiRuntime::owed_frame_served` is true, `runs_frames` counts it and a runner's
   dirty gate renders the wake (`PendingWork::owed_frame`); the attempt that grants it takes the
   serve whatever comes of it. It is never due work otherwise: `has_pending_due_work` does not count
   it, so the passing of its instant draws nothing and a frame held past its serve keeps no loop
   turning. The grant itself stays in the presentation's clock until a poll produces it
   (`FrameClock::grant_hidden_frame`), so once a held preparation can run, the next poll of the
   presentation draws it: in a runtime of several presentations that may be a frame another window
   delivered, after the serve its own window's request made.
   **A held frame is asked again once its preparation releases it.** When the served frame is held
   (its text preparation waits on an answer or is parked), it draws nothing; the presentation marks
   what its window was asked as held at the preparation's outcome generation (`AskedFrame::hold`),
   and the same instant is asked again only once the preparation releases it
   (`PreparationOutcome::releases`, read by `text_preparation::outcome`, the one reader, with no
   side effect, so `owed_frame_requests` stays a pure read). It releases it when the generation
   moved on (an answer made the saved segment resumable, or the segment left: withdrawn, replaced,
   finished), or when the saved segment's premises do not accept it now: a build, the layout, the
   text-sizing policy or the scale moved since it was saved. A premise that moves during the hold's
   own sampling (another presentation's animation or input, after this presentation's
   reconciliation and before its admission) is found by the frame's revalidation before drawing
   (`PresentationSampling::reconcile_for_segment`, which every presentation the frame sampled and
   did not reject passes), which withdraws the segment and so moves the generation; one that moves
   after that frame is found by the premises. No answer settles such a segment
   (`settle_text_sizing` refuses it) and no export serves it; the frame asked for withdraws it in
   its reconciliation and lays the text out again, and the request that asked cleared the hold, so
   a premise that keeps not accepting asks once per held frame, never per weigh. Nothing else, a
   pending build whose premise did not move included, counts: a
   preparation that waits with nothing observable changed would otherwise be asked for at the frame
   rate of its own held frames. Both generations, the preparation's and the AppKit tick's below,
   come from an `IdMint`; an exhausted mint mints no more, so a frame held by a segment its
   premises still accept waits for its window to be seen, and a request arms no tick.
3. **Every host delivers at the end of a work item.** `deliver_owed_frames` takes the requests under the
   lease of each runtime work item that is not terminal, and after an installation that succeeded,
   and delivers them once the runtime is back, each contained in the work item's `FirstPanic`.
   `flui_testing::host::HeadlessHost` delivers after each pump, window observation and system notice, and
   before it decides how long its loop waits (`time_to_next_frame`) or whether it has settled
   (`pump_until_settled`), so a change written between two pumps is asked for as the work item
   that wrote it would ask on a runner.
4. **The host serves a request for its window alone.** AppKit keeps one tick on the owner lane
   live per window (`TimedFrame`): each armed tick carries the generation it was armed at
   (`ArmedTick`), and only the tick armed last serves; a request for the instant the live tick
   serves arms none, any other request arms a tick of a new generation, so a tick armed earlier is
   stale whatever instant it names (an instant asked, replaced and asked again included). The live
   tick, at its instant, makes the window's `request_redraw` and is gone, so the same instant asked
   again (a held frame) is armed again; a live tick that runs early waits out the rest. Nothing of
   it reaches the wake pump's deadline. The headless host asks no frame of a window that cannot be
   seen, as a window system does, except the frame that serves its timed request: its loop waits no
   later than the earliest unserved instant of an open window, and the first pump at or after it
   delivers that window a frame. A text-sizing provider the test scripts
   (`HeadlessHost::script_text_sizing`) takes the runtime's frontiers after each pump and answers
   them at once or when the test says, so a test reaches a real held frame.

### Consequences

- Good, because the frames of a shown window never deliver a covered window's owed frame again: an
  instant is asked of one window, once.
- Good, because the application's wake deadline again holds only work any window's frame serves.
- Good, because the headless host serves the request through the same runtime seam a runner does,
  so a test drives it through the public API.
- Good, because only its window's served request grants the owed frame: work due elsewhere, the
  passing of its instant or a held frame never does.
- Good, because a frame held when its served request came (text preparation in flight) is asked
  for again once the preparation's outcome moves on, an answer or a moved premise included, and a
  hold that lasts asks nothing meanwhile.
- Bad, because a grant held by text preparation stays in the presentation's clock, so in a runtime
  of several presentations the frame of another window that polls it after the hold ends draws it,
  without a second serve: one frame, as the grant asked, not one per frame.
- Bad, because a window whose host serves the request and whose frame then does not run at all
  (AppKit running no display pass for a covered window) is not asked again for that instant: no
  frame of it ran, so nothing marks it held. Its surface keeps the content of before the covering
  until what it owes changes, for one when it is uncovered, and no loop turns for it. Whether
  AppKit runs that pass is owed a run on a Mac (`docs/platform-parity.md`).
- Neutral, because every window type gains one method, and the hosts that keep no covered surface
  state their absence in one line.

### Confirmation

- The compiler: `request_frame_at` has no default, so every window type states what it does.
- `the_owed_frame_is_asked_of_its_window_and_not_of_the_wake_deadline`,
  `the_owed_frame_is_drawn_only_by_its_windows_served_frame`,
  `a_hold_leaves_the_owed_frame_due`,
  `an_owner_work_item_asks_the_covered_window_for_its_owed_frame` and
  `a_window_installed_covered_is_asked_for_its_owed_frame_by_the_install` (`flui-runtime`,
  `occluded_frame`); `a_held_instant_is_asked_again_once_its_outcome_moved_on` (its unit tests).
- `a_covered_window_beside_a_shown_one_is_asked_for_its_owed_frame_alone`,
  `a_change_between_pumps_is_still_owed_its_frame`,
  `a_held_owed_frame_is_asked_again_once_its_text_is_answered`,
  `a_held_owed_frame_keeps_no_loop_turning`, `a_moved_premise_asks_a_held_owed_frame_again` and
  `a_covered_window_is_delivered_no_frame_it_did_not_ask_for` (`flui-testing`, `occluded_window`),
  with the other `occluded_window` cases.
- `leftover_work_after_a_frame_that_presented_nothing_waits_for_the_fallback` (`flui-app`: a served
  owed frame renders its wake).
- `a_timed_request_is_served_once_at_its_instant`,
  `only_the_tick_armed_last_serves_an_instant_asked_again`,
  `a_served_instant_asked_again_is_served_again`, `an_exhausted_generation_mint_arms_no_tick` and
  `a_shown_windows_frames_do_not_serve_a_covered_windows_request_again` (`flui-native`, AppKit's
  `timed_frame`, run on every host).

## Pros and cons of the options

### 1. A timed frame request of the window

- Good, because the obligation and its delivery name the same window.
- Good, because the runtime keeps the rule and each host only times a request.
- Bad, because the window contract gains a method every window type implements.

### 2. A wake deadline that names its windows

- Good, because the loops keep one deadline to wait on.
- Bad, because `AppHandler::wake_deadline` becomes a per-window table, each host's `WakeDeadline`
  a per-window frame count, and every host must keep both consistent with the windows it has.
- Bad, because every other term of the deadline is any window's work and gains nothing.

### 3. Re-arm a delivered instant only when the answer changed

- Good, because it is a one-line change of `WakeDeadline`.
- Bad, because a frame a hold left due at the instant just delivered (a full sink, text
  preparation) is never delivered again: the reason the rule re-arms after a frame.

### 4. Draw the owed frame inside an owner turn

- Good, because no host is involved.
- Bad, because the frame runs outside the window's frame path, unpaced by the host, and on AppKit
  outside the display pass its layer expects.

## More information

`docs/gaps.md` ("Occlusion") and the parity row "Visibility, minimize, occlusion" hold what has run
and what a Mac run still owes.
