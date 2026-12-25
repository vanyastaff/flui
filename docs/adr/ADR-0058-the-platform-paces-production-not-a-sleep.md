# ADR-0058: The platform paces production; a sleep never does

- **Status:** Superseded (2026-11-17)
- **Date:** 2026-09-05
- **Superseded-by:** [ADR-0353](ADR-0353-production-is-paced-by-the-platform-and-a-frame-that-showed-nothing-waits-for-the-fallback.md) whole: it states the
  current rule, with decision 4 changed, and restates the pacing clauses of the records below.
- **Amended:** 2026-10-11 — removed the self-referential absorption label; platform pacing and fallback-deadline decisions are unchanged.
- **Superseded-by:** [ADR-0347](ADR-0347-a-frame-request-carries-the-hosts-frame-times-and-reports-that-name-their-frame.md), decision 0 only: the swapchain's frame
  latency is a setting whose default is 2.
- **Superseded-by:** [ADR-0249](ADR-0249-the-android-loop-blocks-until-woken.md), decision 5 for Android
  only: its backgrounded pump is paced by a deadline, not a sleep, which
  [ADR-0507](ADR-0507-a-runtime-without-frames-is-served-by-the-owners-turn.md) now does for every host.
- **Superseded-by:** [ADR-0268](ADR-0268-the-ios-display-link-paces-the-backgrounded-pump.md), decision 5 for
  iOS: nothing sleeps there either; ADR-0507 took the display link's place.
- **Superseded-by:** [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md),
  decision 1's delivery only (`RasterBackend::set_pre_present_hook` and
  `install_pre_present_hook`): the raster executor's slot holds the window's `SurfaceTarget` and
  calls its `pre_present_notify` directly. When it is called, and for which frames, stands.
- **Amended-by:** [ADR-0236](ADR-0236-display-snapshot-and-refresh-period.md) — decision 2 only: where the
  fallback period comes from. The deadline, its 0.95 factor and the rest are unchanged.
- **Absorbs:** [retired ADR-0029](https://github.com/vanyastaff/flui/blob/aaecd27847a6338538f70e230a1aa01a018b0fd6/docs/adr/ADR-0029-frame-pacing-swapchain-block-with-fallback-throttle.md), the original FIFO pacing and fallback context.
- **Amends:** [ADR-0044](ADR-0044-driver-loop-hybrid.md) §4 (the Wayland row),
  [ADR-0045](ADR-0045-raster-lane.md) decision 3 (what paces production once the produce loop
  stops blocking)

Frame pacing is a sanctioned leapfrog zone (ADR-0027): Flutter's engine-driven vsync callback
is a different runtime model, not a contract FLUI transcribes.

## Context

Pacing used to be a fixed `thread::sleep` computed from `AppConfig::target_fps`, applied
whenever a ticker kept re-requesting frames. It was a polling interval uncorrelated with the
display, and it existed only because the present mode was `Mailbox`, whose `present()` never
blocks; without the sleep a running animation spun at tens of thousands of frames per second.

The first fix made the GPU's blocking `Fifo` present the pacer and kept a fixed ~16 ms sleep
only for frames that ran the pipeline but never presented. Measured later, that sleep had
become the pacer: a frame presents, the ticker immediately asks for another, the redraw
arrives ~0.1 ms later with nothing changed, the pipeline presents nothing, and the sleep blocks
the event-loop thread for 16 ms. A 165 Hz panel ran at ~60 fps with input stalled for most of
every cycle. Two further facts came from reading winit's source:

1. winit withholds `RedrawRequested` while a Wayland frame callback is outstanding, and arms
   that callback only in `Window::pre_present_notify()`, which FLUI never called. Wayland
   compositor pacing was never on.
2. The `Fifo` block engages behind the swapchain, not per call: an acquire cannot block until
   the image queue is full, and the sleep drained the queue before that could happen.

## Decision

**0. `Fifo` is the default present mode, and the event loop waits.** `select_present_mode`
picks `Fifo`; `Mailbox` stays a possible future opt-in for latency-sensitive apps and is not
reachable from `flui-app`. `WinitApp::about_to_wait` sets `ControlFlow::Wait` explicitly every
iteration even though it is winit's default, so a change of default upstream is a visible diff
rather than a silent busy poll. `AppConfig::target_fps` is advisory; nothing paces from it.
The swapchain's `desired_maximum_frame_latency` is 2 (wgpu's default): at 1, a frame whose own
work exceeds what is left of the period after the previous drawable leaves scanout waits a
whole extra period in the acquire, which halved the frame rate of a realistic workload on
AppKit/Metal.

**1. The platform's own frame-pacing signal is armed before every present.**
`SurfaceTarget::pre_present_notify` (the window's surface target, ADR-0254 §5; a host
without a frame callback returns at once) is called immediately before `queue.present`, only for
a frame that will present, never on a skip path: a Wayland frame callback requested with no
commit behind it withholds every later redraw. A window's slot on the raster executor holds its
`SurfaceTarget` and calls it itself (ADR-0305). `flui-engine` names only `flui-platform`'s
`SurfaceTarget`, never a native window.

**2. No sleep. What replaces it is a deadline.** `FallbackWake` defers the next ticker-only
wake to `0.95 ×` one display period after the last present, and reaches the loop through the
wake-deadline hook (`ControlFlow::WaitUntil`, ADR-0044 §7). The event-loop thread never
sleeps, so input dispatches during the interval. The period comes from the window's own
display (the display snapshot, ADR-0236), re-read when the window's display or its period
changes because a window can change monitors and monitors change mode; `DEFAULT_REFRESH_PERIOD` (16.667 ms, `flui-runtime`) covers a display that reports none,
including Wayland, which is compositor-paced by decision 1. The factor is 0.95 rather than a
full period so that, where the present blocks, the pump stays phase-locked to the display
instead of sliding later every frame and beating against vsync.

**3. Only the frame callback may consume the deadline; the wake query must report it.**
`FallbackWake::gate` (frame callback) consumes; `next_wake` (wake-deadline hook) reports and
never clears an armed deadline still within one period of `now`. winit runs `about_to_wait` on
the iteration a deadline expires, before the redraw its `ResumeTimeReached` poke queues has
been dispatched. Clearing a just-passed deadline there made the hook answer `None`, the loop
parked in `ControlFlow::Wait`, and — because a pending deferral suppresses the UI runtime's own
redraw echo — nothing ever woke it: a real freeze. A deadline more than one full period late
is abandoned instead of re-reported; that is the hidden-Wayland-surface case, bounded at about
one wasted wake, and clearing it lifts the echo suppression.

**4. The dirty predicate ignores the UI runtime's own redraw echo while a deferral is pending, and
admits the due deadline.** Every pump with a running ticker ends by re-requesting a frame,
which sets `needs_redraw`; while deferring, that echo *is* the deferred wake, so it is not
dirty. Inbox redraws, pending build/gesture work and an armed device-recovery attempt always
are. A deadline source must be in the dirty predicate **and** self-clearing, or its wake
arrives and is skipped.

**5. Android keeps its sleep, renamed.** `BACKGROUNDED_PUMP_PACE` bounds the backgrounded
(`PumpBackground`) arm, which has no wake-deadline hook to arm instead. `DeviceRecoveryBackoff::BASE`
no longer aliases a pacing constant.

[ADR-0199](ADR-0199-presentation-sampling-recovery.md) adds due input-deadline
service to that background operation; it does not change Android's pacing or
enable frame production while frames are disabled.

## Per-backend facts

- **Wayland / Vulkan:** compositor-paced once decision 1 arms frame callbacks; a hidden
  surface gets no callbacks, so its tickers freeze (battery-correct).
- **X11 / Windows:** redraws still arrive while occluded; decision 2's deadline bounds them.
  The `Fifo` acquire does the pacing (measured acquire p90 just under the panel period).
- **macOS (AppKit / Metal):** `queue.present()` does not block, and a frame starts once the
  window's layer has a drawable for it, as late before its refresh as it may (ADR-0514 §12).
  The acquire blocks for a frame AppKit wants for itself while no drawable is free, and once
  for one started as the window is covered.
- **Unmeasured:** Windows' native backend; a window moving between monitors with different
  refresh rates. VRR panels report their ceiling; the deadline is a floor on produce rate, so a
  narrower range costs at most one deferred wake per frame.

Time-based UX (an auto-dismiss timeout driven by a ticker) does not advance while a surface is
frozen. That belongs to a wall-clock timer service, not to pacing.

## Consequences

- A 165 Hz panel animates at 165 fps, not 60, and the event-loop thread never blocks on a
  sleep.
- Wayland gets compositor pacing and hidden-surface silence from the protocol rather than a
  timer.
- The pacing path is traced: `flui.gpu`'s `surface_acquired` (with the acquire duration),
  `pre_present_notified`, and `flui.pace`'s `fallback_armed` / `fallback_abandoned` /
  `segment_poll`. The [live-smoke harness](https://github.com/vanyastaff/flui/tree/e8a42673ad23a2e88614940a266cd01224dcb25f/tools/live-smoke) asserts one `pre_present_notified` per
  `present_submitted`.

## Alternatives rejected

- **A shorter fixed sleep.** Still uncorrelated with the display, and it still blocks input.
- **`WaitUntil(next_vsync)` computed from the refresh rate as the primary pacer.** A second
  pacing mechanism where the platform already provides one; decision 2 uses the period only
  as a fallback deadline.
- **Deriving the fallback from `target_fps`.** Ties a floor to a value that is explicitly not
  pacing.
- **`CVDisplayLink` on macOS.** The measured tail was a swapchain pool-width effect, not a
  trigger-timing one.
