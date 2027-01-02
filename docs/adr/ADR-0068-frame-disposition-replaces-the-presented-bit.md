# ADR-0068: A frame's outcome is a three-state disposition, and a withheld frame is retained under a bound

- **Status:** Accepted (2026-09-17)
- **Date:** 2026-09-17
- **Superseded-by:** [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)
  for §3's repaint half only: a `NotShown` retry republishes the held scene version instead of
  calling `mark_needs_full_repaint_for`; the wake half (`wake_frame()`) stands.
  [ADR-0335](ADR-0335-a-withheld-frame-commits-nothing-and-joins-the-dropped-frame-backoff.md)
  for §3's commit (a withheld frame commits nothing) and §4's park (past the budget each attempt
  waits out the dropped-frame backoff, and the withheld streak clears only when a frame presents
  or finds no damage, or the window is shown again).
- **Related:** [ADR-0044](ADR-0044-driver-loop-hybrid.md) §7 (wall-clock wake); [ADR-0353](ADR-0353-production-is-paced-by-the-platform-and-a-frame-that-showed-nothing-waits-for-the-fallback.md) (the fallback gate)

*A `Result<bool>` cannot say "this frame owed the screen something and did not
get it there". Collapsing that into "nothing was owed" parked the native macOS
back end on a window that had never drawn. `PresentOutcome` splits the two
answers, the UI runtime retains the withheld one, and the retention carries its own
cap because the platform's occlusion gate does not bound it.*

## Context

`RasterBackend::render_scene` returned `Result<bool, flui_engine::Error>`: `true` if
the frame reached the screen. Every way of *not* reaching the screen collapsed
into `false` — nothing to draw, the drawable was occluded, the surface had
been released — and the frame tail treated all of them the same way: the
frame is finished, the loop may park.

For one of those cases that is wrong, and the failure is total. When the
backend is handed content it cannot put on screen, the pipeline has already
consumed the work that produced the scene. Parking there leaves the loop with
nothing to wake it (no scheduled frame) and nothing to draw if it did (the
scene was taken). The window never paints again.

This is reachable on ordinary cold start. Under the native AppKit back end,
[`sliver_demo`](https://github.com/vanyastaff/flui/blob/e8a42673ad23a2e88614940a266cd01224dcb25f/examples/sliver_demo.rs) cold starts presented 0 or 1 frames in ~8 s: the surface's first
drawable reported `Occluded`, the frame was classified as finished, and the
process parked at 0% CPU on a window that had never drawn. With the retention
below (and later with the cap of §4 as well) the same runs presented hundreds
of frames.

## Decision

### 1. `PresentOutcome` replaces the `bool`

```rust
pub enum PresentOutcome { Presented, NoDamage, NotShown }
```

- `Presented` — the frame reached the screen.
- `NoDamage` — nothing was owed; the loop may park.
- `NotShown` — content *was* owed and was not shown. The caller owes this
  frame a retry.

The engine answers each where it is known. `NotShown` is a window slot that
holds no configured surface, which `GpuContext::draw_slot` answers before it
takes a painter for the frame (`WindowSlot::target_format`), or an acquisition
that hands out no texture with nothing wrong (`AcquireOutcome::Occluded` of
`surface::present`), which `WindowSlot::draw_and_present` answers. `NoDamage` is the
frame plan finding nothing to repaint, before the surface is asked.
`Presented` is the frame on the surface. Scripted acquisitions reach both
`NotShown` answers without a window:
`a_window_frame_without_a_texture_answers_its_acquisition`.

### 2. The enum is exhaustive, not `#[non_exhaustive]`

Every sibling protocol type in this workspace is `#[non_exhaustive]`; this one
deliberately is not. The defect was a *silent conflation* of two answers, and
`#[non_exhaustive]` invites exactly the wildcard arm that reconstitutes it — a
future state folded into "nothing owed". Exhaustiveness paid for itself
immediately: adding the variant made the compiler name the one `SubmitVerdict`
match site that had to classify it (`raster_lane.rs`).

### 3. `NotShown` is retained, and the retention is two-part

The frame tail commits nothing (ADR-0335 §1) and does not finish the frame:

```rust
retry_needed = true;                          // wake_frame()
retry_draw = RetryDraw::Republish(withheld);  // the scene owes the withheld version
```

Both halves are required, for the reason issue #637 records for the
submit-failure arms. `wake_frame()` alone reopens the segment gate but leaves
`PipelineOwner` with nothing dirty; the retry pump produces `Idle`, never
reaches the sink, and parks — the frame is lost exactly as before. The debt
the scene holds is what gives the retry its work: a retry whose paint finds
nothing to change publishes the withheld version again, with nothing painted
(ADR-0304 §7). A retry that finds another surface size or device pixel ratio
than the version was applied for, or a newer version applied since, repaints
the tree in full instead, and one the host asked to repaint (a device rebuilt,
a surface restored, a display changed) paints as any dirty frame does.

`NoDamage` clears: nothing was owed, so nothing is retained. That is the other
half of the contract, and without it "retain everything" would satisfy the
retention test while repainting an idle app at the fallback pace forever.

### 4. The retention is bounded by count, and the platform does not bound it

The retry asks for a frame on every attempt, so an unbounded
retention is a self-sustaining frame loop paced by the runner's fallback
deadline (~9.5 ms, ~105 Hz).

It would be convenient if the platform's own occlusion gate bounded it. It
does not. A window AppKit reports as occluded *does* stop reaching this arm —
`windowDidChangeOcclusionState:` → `WindowVisibility` →
`AppLifecycleState::Hidden` → `frames_enabled == false` → `wake_action`
short-circuits to `PumpBackground` — but that gate keys off AppKit's
`occlusionState`, while what withdraws the drawable is the *swapchain's* own
availability. **Measured on cold start, they disagree**: `occlusionState`
reported the window visible throughout the ~132 ms (12 consecutive withheld
frames) the drawable was unavailable. Wherever
they disagree and stay disagreeing — a window on an inactive Space, a display
asleep — the lifecycle gate never engages and the loop is unbounded.

So the cap lives in the frame tail: `MAX_NOT_SHOWN_RETRIES = 128`, with the
per-presentation streak on `PresentationState` (`record_frame_withheld` /
`clear_not_shown_streak`). Past the cap each attempt waits out the dropped-frame backoff
(ADR-0335 §2).

The value is chosen against measurement: the withheld cold-start transient ran
at most 12 consecutive attempts (~132 ms), so 128 sits ~10× above the worst
observed (~1.2 s at the same pace). The two error directions are asymmetric, so
the generous side is the right one: too large costs one bounded burst of wasted
frames on a surface that never returns, too small reintroduces the blank window
this exists to fix. In ordinary runs the cap never engages — a backstop against
the pathological case, not a limit the ordinary transient touches.

Exhausting the budget does not park the frame (ADR-0335 §2): each further attempt waits out the
dropped-frame backoff, which doubles to one second, until a frame presents or finds no damage, and
a window shown again after it was hidden starts a new budget once a running wait ends. A surface
that returns therefore shows the tree within a second, with no unrelated event needed.

## Alternatives considered

- **`Result<bool>` plus a separate `fn was_withheld()` query.** Rejected: two
  facts that must be read together, with no guarantee the second is consulted.
  The conflation being fixed was precisely a caller reading only the first.
- **`#[non_exhaustive]`.** Rejected — §2.
- **No cap, relying on the platform's occlusion gate.** Rejected on the
  measurement above; it is the reading this ADR exists to correct.
- **A cap measured in wall-clock time rather than attempts.** Equivalent at
  the fallback pace and would need a clock inside the frame tail; the attempt
  count is the same quantity one layer down.

## Consequences

**Accepted cost.** A surface that stays unavailable while frames are enabled
publishes its held version again at the fallback deadline's pace for up to `MAX_NOT_SHOWN_RETRIES`
attempts, then once per backoff interval (ADR-0335 §2) — the same steady-state trade the
`SubmitVerdict::SurfaceStale` arm already documents and accepts. In the
measured runs the loop is never observed in steady state: the withheld streak
occurs once, at cold start, and does not recur.

The cold-start measurements bound the transient but do not exercise the
unbounded loop (the demo only repaints while pointer events arrive), so the cap
is justified by the mechanism and carries its own tests.

**Residual.** The consumer half is executed end to end: a backend reporting
`NotShown` is classified at the lane and retained and bounded by the UI
runtime. The producer is executed up to the surface: a slot that holds no
surface and an acquisition scripted `Occluded` both answer `NotShown` in
`a_window_frame_without_a_texture_answers_its_acquisition`. A real surface
that answers `Occluded` is read, not executed: no test of `flui-engine`
constructs an occluded drawable, and wgpu's no-op surface answers every
acquisition `Timeout`. The runtime contract registry tracked this as
`frame-disposition-distinguishes-withheld-from-idle`, state `partial`.
