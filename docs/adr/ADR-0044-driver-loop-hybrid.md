# ADR-0044: The three-owner frame split and the driver-loop hybrid

- **Status:** Accepted (2026-08-06)
- **Date:** 2026-08-06
- **Amended:** 2026-10-11 — current runner/raster ownership and swapchain configuration are distinguished from historical accounting and the unimplemented production backpressure target.
- **Amended by:** ADR-0058 (§4, the Wayland row)
- **Superseded-by:** [ADR-0199](ADR-0199-presentation-sampling-recovery.md), in
  part: the exclusion of due gesture deadlines while the UI runtime's
  `frames_enabled` gate selects background work;
  [ADR-0254](ADR-0254-window-contract.md) decision 4, in part: §7's registered
  `Platform::set_wake_deadline_hook`, which is `AppHandler::wake_deadline`; the wall-clock wake
  the loop computes from the answer stays.
- **Superseded-by:** [ADR-0356](ADR-0356-a-surface-its-compositor-paces-presents-without-waiting-on-the-compositor.md)
  §4 only, the pacer of its Wayland row: the compositor's frame callback alone paces a Wayland
  surface, which presents without the blocking `Fifo` present.
- **Related:** [ADR-0027](ADR-0027-owner-affine-ui-realms.md) §1 (sanctioned leapfrog zone: runtime/scheduling topology is not Flutter-loyal by the Prime Directive's own carve-out); [ADR-0058](ADR-0058-the-platform-paces-production-not-a-sleep.md) (the pacing mechanism this record's "real pacer" column defers to on every platform)
- **Issue:** #556 — Runtime `UpdateScheduler`, presentation `FrameClock`, raster backpressure

*Logical update scheduling, physical per-presentation pacing, and raster capacity are three separate owners (`UpdateScheduler`, `FrameClock`, and the raster executor's slot). This record covers all three: the actuator that connects `FrameClock`'s demand mask to the platform (the pre-existing wake channel remains the sole produce trigger on every backend, edge-triggered against the demand mask so repeated ticks collapse into one platform-facing poke; a genuinely compositor-paced `RedrawRequested` additionally feeds pacing-feedback bookkeeping, but marks no demand of its own, because nothing at that call site can tell a self-triggered tick apart from a platform-driven one); hidden-surface gating and wall-clock wake (`ControlFlow::WaitUntil`, §6/§7: a hidden presentation produces and submits nothing, its ungate→wake edge does not strand retained demand, and gesture-arena deadlines resolve on an idle loop via a computed wall-clock deadline); and the executor slot's reliable in-flight counter with a retire→wake edge (§9 below), landed as contract and accounting on the executor slot, with production wiring of a live `FrameClock` reading a live executor slot remaining #559's job. The "What this buys" section below states what this three-owner split buys over an always-vsync engine: a deterministic multi-presentation test clock, exportable per-input-attributed frame telemetry, and demand-driven idle.*

## Context

The native-event vocabulary named `PlatformToUi` in this record is now
`RuntimeEvent`; it also carries host font and surface-restoration observations.
Frame production still follows the host's `on_request_frame` callback, not an
event variant containing executable UI work.

Before this record, one component (`Scheduler`, since renamed `UpdateScheduler`) combined logical phase/callback/task scheduling, a fixed 60fps assumption, and the frame-drive loop's own dirty predicate. Splitting this into owners that "know" different things — logical time, physical per-surface time, and raster capacity — needed each piece decided before wiring it into the runner, per the ownership rule:

| Owner | Owns | Answers | Never knows |
|---|---|---|---|
| `UpdateScheduler` (UI runtime) | logical time: phases, transient/persistent/post-frame callbacks, the task queue, async drive | "what runs, in what order, within the granted slice" | a refresh rate, a display, a surface, a GPU |
| `FrameClock` (one per presentation) | physical time for one surface: demand coalescing, actuator-edge coalescing, compositor pacing feedback, first-frame deferral, visibility gating, a produce-capacity threshold, frame timestamps, and — extending that last responsibility, not a fourth owner — per-presentation frame telemetry (see "What this buys" bullet (b) below) | "does this surface produce a frame now, and by when" | phases, callbacks, element trees |
| Raster scheduling (engine seam) | capacity: latest-frame-wins slot inbox, a reliable in-flight counter with a retire→wake edge, GPU backpressure | "will the GPU accept another frame" | demand, ordering, widget state |

Flow rule (normative): demand flows up (clock → UI runtime aggregate wake → platform); frames flow down (logical pass → clock-gated segment → raster submit); backpressure flows up (retire → decrement + owner wake → clock re-fires). No cross-level reads. **Honest boundary (§9):** the executor slot's own retire→wake edge is real and tested against the inline executor, but no production `FrameClock` reads a live executor slot yet — wiring that live connection is #559's job, so `poll` never actually returns `Skip(Backpressure)` in production today.

An earlier design pass split this into two pieces of work specifically because the driver loop — *who calls `FrameClock::poll`, and what actually drives the pump between polls* — was underspecified. `UpdateScheduler`'s reshape and `FrameClock` itself landed first, deliberately keeping the pump's own driver mechanism untouched and behavior-identical at the single-presentation topology this workspace still ships (proven by an executable equivalence table over the `woken`/`has_pending_work` predicate `FrameClock::poll` replaced). This record is what that first pass explicitly deferred: the actuator.

### What already existed, verified against this tree before deciding anything

- **The desktop frame-production callback** is `window.on_request_frame` in
  `crates/flui-app/src/app/runner/desktop.rs`. The native driver queues the addressed
  owner operation which reaches `UiRuntime::pump`; the generic window-event route
  is not a second frame producer. The former single `runner.rs` locator and its
  helper names describe the original wiring. Native backends still owe exactly
  one accepted production path per delivered frame request.
- **`request_redraw()` (the native platform call) fires unconditionally today, once per `wake()` invocation**, from several call sites (`WidgetsBinding::set_on_need_frame`, `BuildOwner::set_on_build_scheduled`, and — before this record — `draw_frame_entered`'s registry-continuation check on every tick a controller was running). On real winit this is harmless (the platform's own `request_redraw()` already coalesces to at most one pending event), but nothing in FLUI's own layer modeled or tested that coalescing discipline, and a deterministic test double has no such coalescing for free.
- **Wayland's frame-callback pacing is not a free-running signal — but it is not the ONLY reason `RedrawRequested` fires, either.** `WinitWindowEvent::RedrawRequested` on Wayland fires in response to a prior `request_redraw()` call, at the compositor's next frame-callback slot, and only while the surface is visible (see ADR-0058's per-backend facts) — winit's own docs and behavior also deliver it for OS-driven signals FLUI never asked for (an expose/damage event after another window stops occluding this one, a resize-triggered redraw), which have nothing to do with a prior `request_redraw()` call at all. X11 delivers the equivalent event immediately, with no compositor pacing at all. Neither "always caused by our own request" nor "always compositor-paced" is a universal property of `RedrawRequested` — both are per-platform, per-event facts, which is why the table below exists as a checked deliverable rather than an assumption baked into one code path, and why §3 below could not simply treat every delivered tick as demand.
- **`AnimationRegistry::has_running()`, sampled to decide whether to keep the pump alive across an animation's duration, was never wired to mark `FrameClock`'s own `DemandKind::Animation`.** A running controller with no other tree-visible side effect (no listener dirtying a widget) would keep the platform loop alive (`wake_frame()` fired every tick) but the segment gate itself would never see nonzero demand from that fact alone — silently diverging from Flutter's own `Ticker`-driven `scheduleFrame`, where the running ticker alone is sufficient to schedule a frame.

## Decision

### 1. The demand mark: Animation, sampled before the tick

`draw_frame_entered`'s registry-continuation loop now samples `animation_registry.has_running()` **before** `tick_all(now)`, not only after. If a controller was running entering this tick, `presentation.clock().mark_demand(DemandKind::Animation)` is marked unconditionally — this is what makes a running controller with zero other dirty state still flush its own segment every tick, and it is what makes the tick that completes a controller still flush that completion's final value and status change, mirroring `.flutter/packages/flutter/lib/src/scheduler/ticker.dart`'s `_tick` (:272-285): `_onTick` runs unconditionally before `shouldScheduleTick` is even consulted. This is a Flutter-fidelity fix, verified correct against `.flutter/`, independent of §2's own finding below.

### 2. The actuator edge: `FrameClock::try_arm_redraw_request`, and where it must NOT live

A new, pure (`Cell`-backed) latch on `FrameClock`: test-and-set semantics, `true` at most once per pending demand mask, `false` on every following call until the next granted `poll` produce clears both the mask and the latch.

**Where this latch is consulted matters, and getting it wrong is a real, production-confirmed stall, not a hypothetical.** The first version of this record placed the "should the NEXT pump be scheduled" check — `if animation_registry.has_running() && try_arm_redraw_request() { wake_frame(); }` — inside `draw_frame_entered`'s vsync loop, sampled **after** `tick_all`, alongside §1's before-tick demand mark. This is wrong: `draw_frame_entered` runs, and produces a scene, *before* the render that scene feeds into; `UiRuntime::render_frame_entered` (the caller) then either retries or calls `mark_rendered()`, which unconditionally clears `needs_redraw` to `false` — clobbering, within the SAME callback, any `wake_frame()` call `draw_frame_entered` already made. On the real desktop path, the next platform callback's own dirty gate (`wake_action`, `runner.rs`) reads `needs_redraw()`/`has_pending_work()` fresh, before `draw_frame_entered` runs again — and neither flag stays true for a running controller with no other tree-visible effect once that clobber happens. The result: the controller renders its anchor frame and then silently never ticks again.

This was found by driving the real production sequence (`record_compositor_tick` → `wake_action`'s dirty gate → `render_frame_entered`) rather than calling `draw_frame_entered` directly, which never reaches `wake_action`; under the first version a controller rendered one frame and then skipped every following callback.

**Fix:** the continuation check moved to `UiRuntime::render_frame_entered`, positioned AFTER `mark_rendered()`/the retry check, not inside `draw_frame_entered`:

```rust
// In render_frame_entered, after mark_rendered()/the retry check:
for presentation in self.presentations.iter() {
    if presentation.animation_registry().has_running() {
        presentation.clock().mark_demand(DemandKind::Animation);
        if presentation.clock().try_arm_redraw_request() {
            self.wake_frame();
        }
    }
}
```

`presentation.animation_registry().has_running()` here reads the same post-tick state the old in-loop check did (the tick already ran, earlier in this same call, via `draw_frame_entered`) — only the WHEN of the wake call changed, not the underlying "is Flutter's `shouldScheduleTick` true" signal. The demand mark here is fresh (this pump's own mask was already cleared by the produce that ran moments earlier) — a genuinely separate concern from §1's before-tick mark, which feeds only THIS pump's own segment.

N ticks that land before a produce actually clears the mask — GPU backpressure (once the executor slot is wired), a configured throttle window, or several ticks in a row that all skip for the same reason — still collapse into exactly one platform-facing wake instead of one per tick; the coalescing property is unaffected by the move, only its timing relative to `mark_rendered()` changed. One observable, pinned-not-implicit consequence: the SAME callback that frees backpressure capacity and produces now also re-arms and wakes again in that same callback (the check runs after `poll()` already reset the latch), where the pre-fix in-loop check — running before `poll()` — would have deferred that wake to a separate, later callback.

**Limitation:** reaching `poll` is necessary but not sufficient to disarm this latch. A `poll` that returns `Skip(Hidden)` or `Skip(Backpressure)` retains BOTH the mask and the latch, so a caller stuck on either reason stays armed-but-withheld until something else causes a produce to actually succeed — and this clock has no mechanism of its own to make that happen. Two edges close the gap structurally: the unhide wakes the owner once visibility returns (§6), and the settlement that frees an in-flight place wakes it once a sink at its limit settles a frame (`UiRuntime::settle_frame`, ADR-0305 §5). The throttle's own wake once its interval passes is not built (§ "Not a change to raster backpressure").

A caller settling its OWN demand away (via `clear_demand`) without ever reaching a produce is a different, already-handled case: `clear_demand` disarms the latch itself when it empties the mask, so a later genuinely-new mark can still arm a fresh request — this is what stops `clear_demand`'s own documented use (an `AnimationController` completing and clearing its `Animation` bit outside a produce) from permanently stranding the actuator.

### 3. Pacing feedback: `FrameClock::record_compositor_tick` marks NO demand

A second new method, called unconditionally from `bootstrap_desktop`'s `on_request_frame` closure on every fire, before the existing dirty/`wake_action` gate decides whether anything actually runs this pump. It records the interval between consecutive ticks (`last_compositor_tick_interval`, diagnostic data — no produce decision reads it in this record) and does nothing else.

**Rejected first design.** The first version also marked `DemandKind::Host`, on the theory that "the host platform asked for a frame directly" (that variant's own pre-existing doc) is exactly what a delivered compositor tick is, and that this would only matter as a rare safety net since a tick normally follows a `request_redraw()` already made for a real `Dirty`/`Animation` reason. That reasoning is false in two ways the "What already existed" section above states plainly: (a) `record_compositor_tick` is called on **every single production pump** on every desktop backend, not just on the rare unsolicited tick — so if it marks demand, `poll` can never return `Skip(NoDemand)` on that path, which makes the demand-mask gate — the entire point of `FrameClock`, and of this whole issue — **inert** wherever this method is called; (b) `RedrawRequested` is not always "the host asking for a frame with no dirty state of its own" the way the `Host` variant's doc assumes — winit also delivers it for OS-driven expose/resize signals FLUI never requested, so even the narrower "only mark it for genuinely unsolicited ticks" reading is not implementable at this exact call site, because nothing here can distinguish a self-triggered tick from a platform-driven one; the two cases are indistinguishable by the time `record_compositor_tick` runs. Under the first version an idle UI runtime that received compositor ticks produced a frame on every pump; without the demand mark it produces none.

If a genuinely unsolicited tick ever needs to become its own demand source, the caller — not this method — would need to distinguish the two cases before calling it, and mark `DemandKind::Host` itself in the unsolicited branch only; that is not something this record attempts.

### 4. The per-platform table (this record's own checked deliverable)

| Platform | Does `RedrawRequested` carry compositor pacing? | What actually triggers a produce | The real pacer today |
|---|---|---|---|
| Wayland (winit) | Yes — per-surface frame callbacks, delivered only while visible — **but only once the embedder calls `Window::pre_present_notify()` before each present**: winit arms the surface's frame callback there and withholds the next `RedrawRequested` until it fires; without that call every `request_redraw()` is delivered immediately, exactly as on X11. FLUI never called it until ADR-0058 (2026-09-05), so this row described winit's capability, not this tree's behaviour, for the whole life of this record — corrected there, with the measurement the honesty note below asked for | `on_request_frame` (fed by the compositor-paced native event; produce itself still requires a real `Dirty`/`Animation`/`Host` demand mark from elsewhere, per §3) | Compositor cadence + the blocking Fifo present (ADR-0058) |
| X11 (winit) | No — delivered immediately, no compositor pacing (self-wake, degenerate case) | `on_request_frame` (fed immediately) | Blocking Fifo present + the fallback wake deadline (ADR-0058) |
| Windows native | Not run in CI (`cross-typecheck` type-checks only; see AGENTS.md's CI section) | `on_request_frame` (same `bootstrap_desktop` bootstrap as winit) | Fifo present; DWM's own vsync feed is not wired as a distinct signal — named future work, not part of this record |
| macOS (AppKit) native | Not run in CI (same `cross-typecheck`-only coverage) | `on_request_frame` (same `bootstrap_desktop` bootstrap) | **AppKit's own display-pass cadence** — measured on the native backend, not inferred (ADR-0058's per-backend facts): `queue.present()` returns in **42 µs**, the frame's work is 0.78 ms, and the app idles ~92 % of each 10 ms period waiting for the next display pass, with per-window produce cadence equal to tick cadence. So the blocking Fifo present, which *is* the pacer on winit/X11 above, is **not** the pacer here. No display link is wired as a distinct signal — named future work, not part of this record. **Correction (2026-09-17):** this row previously read "Fifo present", and named `CADisplayLink`; the pacer sentence is refuted by that measurement, and the API named is iOS's — on macOS it is `NSView.displayLink(target:selector:)`, macOS 14+, above this crate's 11.0 deployment floor, so any adoption goes through CoreVideo's `CVDisplayLink` (which is what both shipping Rust macOS stacks use). Whether to adopt one at all remains open on ownership grounds, not pacing — **decided 2026-09-17: not adopted; see the honesty notes below for the decision, its grounds, and the trigger that reopens it.** |
| Headless (`flui-testing`) | N/A — no native window at all | `HeadlessHost::pump`, which runs `UiRuntime::pump` on the host's manual clock; presentations at independent cadences are separate hosts | The test script itself |
| wasm32/web | RAF-shaped in principle, but not wired this record — see the honesty note below | The existing wake-channel path (unchanged) | Browser `requestAnimationFrame` throttling, informally; not measured or asserted here |
| Android | Suspend is *surface loss*, not occlusion — a different lifecycle transition entirely (`Suspended`, presentation.rs) | The existing wake-channel path (unchanged) | Fifo present |

**Honesty notes, not silently assumed:**
- **Wayland is unmeasured too, and it is the table's single load-bearing row** — the entire justification for `record_compositor_tick`'s existence rests on it. This is not omitted by oversight: CI's dedicated `flui-native` step runs under `FLUI_HEADLESS=1`/`xvfb-run`, i.e. an X11 (virtual) display, never a Wayland compositor — see AGENTS.md's Testing Quirks section. Every claim in this table's Wayland row (frame-callback pacing, visibility-gated delivery, the OS-driven-expose caveat above) is sourced from the prior measurement session behind ADR-0058 (a real Wayland/GNOME desktop, recorded there with its own evidence) and from winit's documented behavior, not from a fresh measurement taken for this record.
- wasm32/web keeps the wake-channel driver exactly as before this record. `WaitUntil` on web is `setTimeout`-emulated (a 4 ms nested-timer clamp; background tabs throttled to ≥1 s), and the web renderer is `Arc<Mutex<Option<Renderer>>>` (a registry-documented gap, tracked cleanup on a later issue) — wiring RAF as a genuine compositor-paced actuator is deferred, not attempted here.
- Android's suspend transition tears down the `SurfaceView`'s swapchain outright; there is no occlusion-shaped `RedrawRequested` to make targeted in the first place. §6's `set_presentation_hidden` wiring is stamped-`presentation_id`-addressed and reachable from any backend that dispatches `PlatformToUi::WindowVisibility` for a real visibility signal — Android's own surface-lost lifecycle transition is a DIFFERENT signal (`presentation.rs`'s `Suspended` state, not an occlusion event) that this record does not wire into it; remains named future work.
- **macOS produce signal: no display link, and the bar for adopting one is now recorded rather than open (2026-09-17).** The macOS row's pacer is AppKit's own display-pass cadence, measured (ADR-0058's per-backend facts), and the remaining question was whether this backend should *own* a produce signal instead of having one scheduled for it. **Decision: it should not, today.** No measured gap on this backend asks for one: the only quality gap it has — a ~3 % waiting-frame rate and a 12.6–14.1 % late-frame tail — is a swapchain pool-width effect removable by a configuration constant, with no produce signal of any kind (ADR-0058's per-backend facts), and the steady-state cadence already sits within 0.2 % of the display period. Against that, both routes to owning the signal cost more than the problem does. `NSView`/`NSWindow`/`NSScreen.displayLink(target:selector:)` is the non-deprecated API but is macOS 14+, above this crate's 11.0 floor, so it means either raising the floor or shipping a dual path. `CVDisplayLink`, which works on the floor and is what both shipping Rust macOS stacks use, is itself **deprecated as of macOS 15** — verified in the SDK on the development machine, where `CVDisplayLink.h` wraps its whole API in `API_DEPRECATED_BEGIN(…, macos(10.4, 15.0))` naming the `displayLink(target:selector:)` family as the replacement — so adopting the market's shape would mean adopting the one API Apple is retiring, for a problem that is already solved. It would also add the second producer in this backend that is not on the owner lane (a `CVDisplayLink` callback runs on its own thread), which ADR-0045 decision 5's wake relay — not end-to-end today, since the hook calls `request_redraw` directly — cannot absorb unchanged. **What reopens this:** a case where AppKit's display-pass cadence is unavailable or wrong — content drawn but never entering a display pass, or a presentation AppKit does not schedule. If that appears, the route is re-decided against the deprecation above rather than assumed from the market's current API.
- **The room in the window's Metal layer paces macOS since [ADR-0514](ADR-0514-a-windows-frame-starts-as-late-before-its-refresh-as-its-frames-allow.md) §12**, counted from the presents that Metal reports: still with no display link, and still in a display pass. The macOS row above and the decision before this line give what was measured with AppKit's own cadence as the pacer.
- Windows/macOS native backends are compiled (typechecked) but never linked or executed by CI — this record's claims about them are architectural (the code path is identical to winit's `bootstrap_desktop`), not measured on those platforms. **macOS is the one whose claims have since been re-measured** (ADR-0058's per-backend facts, on a real AppKit/Metal backend, off-CI): its pacer row above is a measurement now, not the architectural inference this note originally covered, while the `on_request_frame` column stays architectural for it exactly as for Windows. The note is kept as written for Windows, which is still unmeasured.

### 5. What this is not

- **Not a second produce mechanism.** Every produce still traces back to exactly one call to `FrameClock::poll` per presentation per pump, from `draw_frame_entered`'s existing segment loop. The generic `WindowEvent::RedrawRequested` platform-event path (§ above, "context") remains genuinely unconsumed — this record does not wire it, to avoid a second trigger for the identical native event `on_request_frame` already handles.
- **Not a change to raster backpressure.** `FrameClock::set_min_produce_interval` remains a unit-tested capability with no production caller. The in-flight bound is ADR-0305 §5's gate: `FrameClock::poll` is handed the presentation's `FramesInFlight` (its frames a sink queued and has not settled, against `FrameSink::in_flight_limit`), so `Backpressure` means the throttle or a sink at its limit. §6 below DOES wire `set_hidden`/`is_hidden` into production (closing half of §2's honest limitation note — the `Hidden` skip reason); the throttle's own wake once its interval passes remains the unbuilt half.
- **Not a claim that any platform's produce cadence changed.** The demand-marking and edge-triggering additions (§1, §2) are platform-agnostic — they run identically regardless of which backend eventually calls `on_request_frame` — so a platform whose `RedrawRequested` was never compositor-paced to begin with sees the identical produce decisions it had before this record: `record_compositor_tick` marks no demand (§3), so it cannot itself cause a produce that would not otherwise have happened, on ANY platform. What changes is bookkeeping only: fewer, not more, native `request_redraw()` calls under sustained demand (the edge-triggered latch), and a new pacing-feedback sample with no consumer yet.

### 6. Hidden-surface gating and the ungate→wake edge

`FrameClock::set_hidden`/`is_hidden` existed since the clock's own introduction, unit-tested in isolation, with **zero production callers** — the gap this section closes. `UiRuntime::set_presentation_hidden(presentation_id, hidden)` calls `FrameClock::set_hidden` on exactly the addressed presentation and is wired from `PlatformToUi::WindowVisibility`'s real dispatch arm, using the `presentation_id` every `PlatformToUi` event is already stamped with at enqueue time — additive alongside, never replacing, the pre-existing loop-scoped `AppLifecycleState` derivation that same event also drives. While hidden, `FrameClock::poll` returns `Skip(Hidden)`: the segment gate in `draw_frame_entered`'s second loop skips build/layout/paint entirely for that presentation, so `render_frame_entered` never reaches `render_scene` — zero GPU submits, demand mask retained.

**The critical liveness dependency this section closes.** §2's own honest limitation stated that a `poll` returning `Skip(Hidden)` retains both the mask and the `try_arm_redraw_request` latch, and that "an unhide waking the owner" was one of two structural edges not yet built — dormant only because nothing called `set_hidden` in production. Since this section *does* wire `set_hidden` into production, that dependency stops being dormant: wiring the gate without also wiring the ungate→wake edge in the same change would strand every presentation that gets dirtied while hidden.

The fix is `set_presentation_hidden`'s own unhide branch: it wakes the platform loop **unconditionally** when the retained demand mask is nonempty — deliberately **not** gated on `try_arm_redraw_request`'s own return value. The latch is untrustworthy here: it may already be armed from a demand mark that occurred *before* this presentation went hidden (a poke the loop already delivered and wasted, since that poll saw `Skip(Hidden)` and skipped) — consulting it at unhide time would read `false` (already armed, nothing new to arm) and incorrectly stay silent, stranding the presentation gated forever with retained demand nobody ever wakes for. An idle (never-dirtied) presentation's unhide correctly wakes nothing — there is no retained demand to act on.

The covered sequence is occlude → dirty → several pumps with zero produces, zero submits and no additional wakes while hidden → unhide, which wakes exactly once and produces exactly once, then settles. Unhiding an undirtied presentation wakes nothing.

Gesture-arena deadlines are input correctness, independent of presentation frame
production. The presentation sampling operation advances them before fresh
admission consults `FrameClock::poll`, so a frame-gated presentation can resolve
an in-flight deadline without a GPU submit. [ADR-0199](ADR-0199-presentation-sampling-recovery.md)
defines that operation's containment and extends deadline progression to
background owner work; neither path bypasses the frame clock to produce a segment.

**Scope is backend-conditional.** Per winit 0.30.13's `platform_impl` and its own `WindowEvent::Occluded` doc: the emitting backends are **X11** (Xlib's `VisibilityFullyObscured` state — fires only on FULL obscuration, never partial), **macOS**, **iOS**, and **Web**. Winit's own doc states plainly: "Android / Wayland / Windows / Orbital: Unsupported." **There is no Wayland emitter anywhere in `platform_impl` at all** — not a compositor-dependent one, none. On this workspace's own Wayland/GNOME desktop reference, `set_presentation_hidden(true)` is therefore never called via this path today; on X11 (this repo's actual CI device, via `xvfb-run`) it fires only when a window is fully covered, which a compositing window manager may rarely or never produce. Where the signal is never delivered, this presentation's clock is simply never marked hidden and behavior is unchanged from before this section — the fallback wake deadline (ADR-0058) still bounds the degenerate spin case regardless. `flui-native`'s CI coverage for this backend runs under `FLUI_HEADLESS=1`/`xvfb-run` (X11) — the automated coverage is at the `UiRuntime`/`FrameClock` level, not a live-window occlusion measurement on any backend.

### 7. Wall-clock wake: `ControlFlow::WaitUntil`

`about_to_wait` no longer sets `ControlFlow::Wait` unconditionally. It consults a newly registered hook (`Platform::set_wake_deadline_hook`, a default-no-op trait method the winit backend overrides, mirroring `set_exit_policy_hook`'s exact existing seam) fresh every idle iteration, and sets `ControlFlow::WaitUntil(deadline)` when that hook answers `Some`, falling back to `Wait` when it answers `None` — the previously-unconditional behavior for the case where nothing anywhere needs a wall-clock wake.

**Why this exists at all.** An idle `ControlFlow::Wait` loop only re-enters `on_request_frame` on an actual external event or an explicit `wake()`/`request_redraw()` call. A pending gesture-arena deadline (an armed long-press hold, a double-tap give-up window) needs *nothing else* to be dirty for it to eventually need resolving — without a wall-clock wake, `tick_deadlines` would never run again once the loop goes idle, and the deadline would silently never fire until some *unrelated* input happened to wake the loop first.

**`ControlFlow::WaitUntil` alone does not run a pump — it needs an actuator.** When a `WaitUntil` deadline expires, winit calls `WinitApp::new_events` with `StartCause::ResumeTimeReached` — but delivers no `WindowEvent`. Nothing dirty, nothing redrawn, no `dispatch_request_frame`. Without an explicit actuator, `about_to_wait` runs again immediately, re-consults the SAME hook (nothing has changed, so it answers the same now-past deadline), and re-arms `WaitUntil` at an instant already behind `Instant::now()` — winit fires it again on the very next iteration, unboundedly: a `WaitUntil` with nothing on the other side degenerates into a busy-spin, not a wake, and the deadline it was meant to serve never actually resolves either.

**The actuator.** A standalone winit 0.30.13 probe of this exact shape (armed deadline already past, no `new_events` override) spun `about_to_wait` at roughly 1.3–1.4 MHz. The fix: `WinitApp::new_events` calls `request_redraw()` on every window this platform currently tracks when `StartCause::ResumeTimeReached` fires — this queues a REAL `WindowEvent::RedrawRequested` for the next iteration, re-entering `dispatch_request_frame`/`on_request_frame`/`wake_action` exactly like any other wake in this backend, never a second, parallel produce path. With the actuator and a real 100 ms deadline, the same probe ran 6 iterations in 500 ms and resolved the deadline within tens of microseconds of its instant. The probe was a one-off measurement, not part of the automated suite.

**Native Win32.** The native loop honours the same hook. When the hook returns
a deadline, the loop waits in `MsgWaitForMultipleObjectsEx` for at most the time
remaining (rounded up to whole milliseconds) instead of parking in
`GetMessageW`; when the deadline passes it invalidates every live window, so
the next `WM_PAINT` delivers the frame. A minimized or hidden window is the
exception: Windows does not paint it, so an invalidation would strand the
deadline until unrelated input. Its frame callback is instead dispatched
directly and synchronously from the loop's deadline step, outside any
`WM_PAINT`, before the loop dispatches another message or queries the hook
again. No platform or window-registry lock is held across that call, so the
callback may re-enter the platform (open or close windows, replace the hook,
request quit); windows it opens during the step are not visited by it. A due
deadline is delivered before the hook is queried again. The hook answers an
instant only, so the loop uses its count of frame callbacks that ran as the
delivery generation: the same instant from the same hook re-arms whenever a
frame callback has run since it was delivered — once per frame, so a hook with
several obligations due at one instant gets one frame per obligation — and
otherwise stays delivered until the hook answers a different instant or `None`.
A frame request no callback answers is not counted, so a delivery that reaches
no frame callback (no live window, or only windows with none registered)
never re-arms its own answer, and the loop parks instead of spinning. A hook that keeps answering an instant its frames do
not service gets a frame per iteration, as on winit: draining the source is the
producer's half of this contract (the invariant at the end of this section).
Replacing the hook discards a deadline armed by the old one. Input, paint and quit messages are
dispatched as usual while a deadline is armed.

**The deadline itself, and why a boolean was not enough.** Scheduling needs the
due instant, not just whether a timer is armed. The current open member hook is
`GestureArenaMember::deadline() -> Option<web_time::Instant>`. Standalone
`GestureArena::next_deadline`/`GestureBinding::next_deadline` perform live queries.
Runtime-hosted sources instead publish or refresh identity-bound observations
under [ADR-0199](ADR-0199-presentation-sampling-recovery.md), so host scheduling
reads their cached due time without executing the member. Built-in recognizers
publish the deadline derived from their committed contact state.

**N UI runtimes on one loop thread.** `UiRuntime::next_wake` folds its
presentations' current owner observations, including cached gesture deadlines;
`AppRuntime::next_wake` folds every resident runtime's result. The loop owner can
see these runtimes together; one runtime cannot inspect its siblings. The fold
chooses the earlier due time regardless of install order and skips a currently
checked-out runtime until restoration. Owner activity refreshes observations
outside storage guards. An idle-loop hook folds the current snapshots without
querying foreign members, tracing or retiring user-owned values under the host
registry borrow. A changed external deadline uses ADR-0199's update authority;
silent mutation has no wake guarantee.

**The abandoned ambient alternative is retired.** An earlier version folded a standalone process-global timer service into `AppRuntime::next_wake`. Nothing on the wake path drained that service, so a past deadline could re-arm itself indefinitely; a standalone probe measured ~310K–390K `about_to_wait` iterations per 500 ms with that source present, versus 6 without it. The service had zero production callers and duplicated the UI runtime-owned arena, so it was removed instead of gaining a second lifecycle. The invariant: every source in the aggregate has one explicit UI runtime owner and is drained by the path its wake re-enters.

### 8. What this buys: demand-driven idle, measured with a real wall clock

The clock-level half is simple: an empty mask, no gating, and `poll` returns `Skip(NoDemand)` every pump. The live half is measured through the real dirty gate (`wake_action`, `keeps_frame_gate_open`, `no_present_fallback_pace`), waking only at `UiRuntime::next_wake`'s computed instant, never on a fixed interval. The hazard this guards against: `has_pending_work` includes `gestures().has_pending_deadlines()`, so a pending gesture-arena deadline keeps the gate dirty for its whole armed lifetime, and any wake before it is due runs a full, unpainting pump. Over a real ~100 ms window with a long-press deadline armed and resolving naturally, the loop takes exactly one callback: produce and submit counts stay flat, a live `spawn_local` task is polled once, and the deadline resolves. A freshly requested redraw then produces on the very next callback. This is the battery/idle contrast with an always-vsync engine (Flutter's scheduler asks for vsync whenever anything is scheduled): FLUI's produce path burns zero frames and zero GPU work when idle, and idle is structurally the empty mask rather than a mode a caller opts into.

### 9. Raster backpressure: a reliable in-flight counter with a retire→wake edge

The third owner's accounting: each slot of the raster executor
(`crates/flui-engine/src/executor/`) carries an in-flight count in its
record, incremented on an accepted frame and decremented when the frame settles,
including a contained panic in `render`. Its settlement is independent of any lossy
channel. Supersede, frame completion and shutdown/device-loss all settle their frames.
The slot carries the count; no production gate reads it yet.
The former `RasterOptions` configuration type is removed. Current renderer
surface configuration uses `desired_maximum_frame_latency: 2`; that swapchain
setting is not a production `FrameClock` backpressure permit.

**Current boundary:** `flui-app`'s raster host (`app/runner/raster_host.rs`) turns
an inline `RasterExecutor` (ADR-0305) synchronously on the owner thread. This is a
real consumer; it does not establish the proposed threaded raster lane. Production
frame-clock backpressure integration remains separate work: the current producer
does not report that accounting to the frame clock, which no longer counts frames in flight.
The retire→wake accounting edge is implemented and tested; a threaded pacing or
backpressure claim still requires its actual producer and execution evidence.

## What this buys

The three-owner split (§ above) is a leapfrog zone by the Prime Directive's own carve-out (ADR-0027 §1: runtime/scheduling topology, not widget-tree semantics) — Flutter is not the behavioral reference here, so the comparison below is deliberately against Flutter's own scheduler, not a divergence needing an excuse.

**(a) A deterministic, multi-presentation test clock.** `FrameClock::with_source(ClockSource::Manual(..))` lets a caller drive one presentation's produce decisions from a scripted virtual timeline while a sibling presentation keeps its own independent cadence — the same script, replayed twice, yields byte-identical produce counts and timestamps (nothing in `poll` reads the wall clock). Flutter's own `WidgetTester.pump(duration)` is the closest prior art and is single-view by construction; per-presentation clocks make the multi-window version close to free, precisely because `FrameClock` was designed as a pure state machine from the start rather than retrofitted onto one later. Limitation stated alongside the claim: the manual source replaces the *timing input* only — the same `DemandMask`, gating, and backpressure rules decide every produce, so this is not a second, laxer test-only produce path.

**(b) Exportable frame telemetry with per-input latency attribution.** `FrameClock` now retains a fixed-capacity ring of `FrameSnapshot`s (`crates/flui-scheduler/src/frame_telemetry.rs`) — segment timing, submit instant, present outcome, and every routed input event coalesced into that frame, each with an id and arrival instant stamped by `UiRuntime::handle_input_addressed` at dispatch time. A consumer pulls owned snapshots (`FrameClock::frames_since`, allocating only on that call — the frame-production path itself allocates nothing); the UI runtime traces each recorded frame as a `flui.frame` `frame_telemetry` event, which `flui-devtools`' capture reads, and a timeline over the capture exports each produced frame as a Chrome/Perfetto trace event through the same `export_chrome_trace` serializer every other timeline event uses — no second trace format. This directly answers this record's own Consequences section's negative bullet about `last_compositor_tick_interval` having no consumer, with a real mechanism, though that SPECIFIC pacing-feedback field is still not itself one of the values threaded into a `FrameSnapshot` — a future consumer of compositor-cadence data specifically remains open. Limitation stated alongside the claim: attribution is per-frame-coalesced (two inputs before one produce both survive, with the older one showing the larger latency), not per-input-frame in the sense of one frame per input. Shipping exposure now exists in two forms: `UiRuntime` emits one structured `flui.frame` tracing event for every recorded frame, and the opt-in performance overlay pulls snapshots to show p99 present/input latency plus deferred/dropped counters. The overlay also surfaces whether bounded input attribution overflowed, because an unmarked truncated sample would bias input p99 downward. The event carries the input count and the largest input latency, not each input's id: the per-input attribution stays in the snapshot ring. On top of the ring itself, `crates/flui-scheduler/src/frame_histogram.rs` supplies fixed-bucket, allocation-free p50/p90/p99 histograms (`LatencyHistogram`) for frame interval, produce-to-present span, and input-to-present latency — pure functions over a `frames_since`-pulled slice, never a second persistent ring.

**(c) Demand-driven idle.** §8 above already states and measures this: an idle presentation burns zero frames and zero GPU work at any visibility, and a mode enum does not exist because idle IS the empty mask. Restated here only for the "what this buys" summary's completeness — the evidence lives in §8, not duplicated here.

Each of the three states its own limitation next to its claim, per this record's own standing discipline: a claim without a stated boundary is a claim not yet trusted here.

## End-state invariant

Every produce still has exactly the trigger it always had — a demand mark (`Dirty`/`Animation`, or an explicit `Host` request from a caller that itself decided one is warranted) consumed by `FrameClock::poll`, reached via the wake-channel pump (armed by `try_arm_redraw_request`, consumed by `wake_frame()`). `record_compositor_tick` is not a trigger at all — it is pacing-feedback bookkeeping with no demand-mask side effect, precisely so it cannot become a second, uncontrolled trigger firing on every pump. No `request_redraw()`-shaped actuator exists whose delivered event feeds nothing: the generic `WindowEvent::RedrawRequested` path is the one remaining dangling wire, named and left unconsumed deliberately (§5), not silently forgotten. Platforms whose `RedrawRequested` carries no compositor pacing (X11, and every platform in the table's fallback column) are byte-identical, in produce cadence, to the baseline before this record — and, per §3, so is Wayland: §2 and §3 added a bookkeeping sample there, not a new way to produce.

**Extended by §6/§7:** a hidden presentation produces zero segments and zero submits regardless of demand, with the mask retained and released exactly once on unhide (no stranding, no double-produce). Wall-clock time is no longer invisible to the driver loop: `about_to_wait` wakes at the earliest instant any hosted UI runtime's own armed gesture-arena deadline needs it to, computed fresh every idle iteration, never a stale snapshot from whenever the hook was installed — AND, critically, `WinitApp::new_events`'s `ResumeTimeReached` actuator turns that expiry into a real `RedrawRequested`, so the wake genuinely re-enters the exact same `on_request_frame`/`wake_action` gate every other wake already goes through, with no bypass of the demand-mask decision. The aggregate contains only UI runtime-owned sources; the former undrained ambient alternative is deleted. Neither addition changes what counts as a produce trigger — a gated presentation's deadline resolves through the arena's own callback, never through `FrameClock::poll`.

## Consequences

**Positive:**
- The driver loop is now a named, documented mechanism instead of an implicit consequence of how `wake()`/`request_redraw()` happen to interact with winit's own event delivery.
- A running animation with no other tree-visible effect now correctly flushes every tick (a real behavioral fix, Flutter-faithful, verified against `.flutter/`), closing a latent gap an earlier slice explicitly deferred rather than silently left in place.
- The actuator-edge and pacing-feedback primitives are pure, `Cell`-backed, and unit-tested entirely inside `flui-scheduler` — no live window, no winit event loop, and no flakiness risk, satisfying this workspace's stated limits on what a live winit smoke test can prove here.
- The demand-mask gate — the reason `FrameClock` exists at all — stays load-bearing on every platform that calls `record_compositor_tick`, including the desktop backends this record actually wires (§3).
- A running controller with no other tree-visible effect now genuinely keeps producing across real platform callbacks instead of silently stalling after its anchor frame (§2).
- A hidden presentation now genuinely burns zero GPU work — closing the other half of §2's own honest liveness gap (the `Hidden` skip reason), with the ungate→wake edge proven not to strand retained demand (§6).
- Gesture-arena deadlines survive an idle, fully-gated platform loop: `about_to_wait`'s `ControlFlow::WaitUntil`, actuated through `new_events`'s `request_redraw` poke, means a long-press/double-tap timeout resolves within microseconds of its own instant instead of waiting for an unrelated wake to happen to occur first — and does so WITHOUT the unbounded busy-spin an un-actuated `WaitUntil` would otherwise cause (§7).

**Negative / deferred:**
- The generic `WindowEvent::RedrawRequested` platform-event path stays unconsumed. A future embedder-facing use for it (an app author wanting to observe raw platform redraw requests) would need its own design, not an accidental side effect of this record.
- `last_compositor_tick_interval`'s cadence data specifically has no consumer yet, even though a general frame-telemetry mechanism now exists (see "What this buys" bullet (b)) — a `FrameSnapshot` does not thread this particular pacing-feedback field through. A future jank-analysis consumer reading it is still open.
- The table's Wayland row (the load-bearing one) and the Windows/macOS/Android/web rows are none of them freshly measured for this record — see the honesty notes in §4 for what each claim is actually sourced from; the same is true of §6's occlusion-delivery claims (no live Wayland minimize/restore pass in this environment).
- `try_arm_redraw_request`'s latch has one open half of its documented liveness dependency (§2): the `Backpressure` skip reason's own retire→wake edge is now BUILT at the contract level (§9 — the executor slot's reliable in-flight count), but no production `FrameClock` reads a live executor slot yet, so this latch's `Backpressure` half stays dormant in production until issue #559 wires that connection (the `Hidden` half closed in §6).
- General application timers remain a separate future capability. They must enter through an owner-scoped scheduling abstraction whose wake source and drain path are inseparable, not by restoring the retired ambient service.
- **Superseded in part by ADR-0199:** the `AppLifecycleState`-driven
  `frames_enabled`/`WakeAction::PumpBackground` gate now advances due input
  deadlines after its admitted background transaction. It still executes no
  animation sample or build/layout/paint segment. Frame-clock admission, native
  wake folding and platform pacing retain this record's rules; operating-system
  suspension does not promise an executing owner turn.
