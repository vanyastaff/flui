# ADR-0449: A restored presentation repaints nothing unless its tree changed

- **Status:** Accepted (2026-12-15)
- **Date:** 2026-12-15
- **Supersedes:** [ADR-0035](ADR-0035-lifecycle-consolidation-and-frames-enabled.md) §2's
  sentence that the re-enable edge re-dirties the presentation's root, and its Flutter divergence
  "No retained scene"; [ADR-0345](ADR-0345-the-lifecycle-starts-where-its-window-is-and-every-change-walks-the-ladder.md)
  §4's sentence "Restoring a presentation re-dirties its own root and wakes a frame"
- **Related:** [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)
  (the scene is retained), [ADR-0353](ADR-0353-production-is-paced-by-the-platform-and-a-frame-that-showed-nothing-waits-for-the-fallback.md) (pacing of a backgrounded
  pump)
- **Sources:** `flutter/flutter@3.50.3` `packages/flutter/lib/src/scheduler/binding.dart:416-431`
  (`handleAppLifecycleStateChanged`), `:878-886` (`_setFramesEnabledState` schedules a frame on
  re-enable), `packages/flutter/lib/src/rendering/binding.dart:691-697` (`drawFrame` composites
  every frame it runs), `engine/src/flutter/shell/common/rasterizer.h:311` (`DrawLastLayerTrees`)

## Context and problem statement

A presentation whose window the system stops showing is suspended (`Hidden` and below), and is
restored when the window is shown again. On Wayland that happens for every `wl_surface.enter`
after the first commit and for every `suspended` state an `xdg_toplevel.configure` lifts. Restoring
re-dirtied the presentation's root, asked for a redraw and woke a frame, so each return to the
screen laid out, painted and presented the whole tree, unchanged, with full damage.

| Fact | Evidence |
|:--|:--|
| An idle FLUI window under fakeland presented a full frame about every 3 s; Flutter presented none | gui-bench idle preset, WSL2 CPU run of 2026-12-15 |
| Under FLUI's scripted Wayland compositor a still window drew frames 1 → 2 on `enter` and 2 → 3 on unsuspend; activation, keyboard and pointer enter drew none (a hand run also played preferred and fractional scale: none) | `an_idle_window_draws_no_frame_and_sleeps` before the change |
| The re-dirty came from `reconcile_lifecycle_after_failure` → `redirty_pipeline_root` | `crates/flui-runtime/src/ui_runtime/presentation_lifecycle.rs` |
| The rule rested on "FLUI keeps no retained scene" (ADR-0035 §2), which ADR-0304 made false: the raster side keeps the last scene and the window system keeps the last buffer | ADR-0304 |
| A host whose surface lost its content already asks for a frame itself: `FrameRequest::content_lost` on X11, the restored Android surface, a resize | `flui-native` hosts |

Does showing a window again repaint it?

## Decision drivers

- Zero work in an idle frame (the standing allocation and idle rule): a window that is shown
  again with nothing changed draws nothing.
- Work gathered while suspended is not lost: a build, layout or paint mark made while the window
  was hidden is drawn when it returns.
- Lost pixels are a host fact. Only the host knows whether the system kept the surface's buffer,
  so the rule for lost content lives where that fact is read, not in the lifecycle.
- One owner for frame demand: the presentation's own dirty state decides, not a lifecycle edge.

## Considered options

1. **Keep the re-dirty** on every restore.
2. **Restore asks for a frame only when the presentation has frame work**; lost content
   is the host's request.
3. **Re-present the retained scene** on every restore, without build, layout or paint.

## Decision

Chosen option: 2, because it is the only one that draws nothing for an unchanged window and
still draws what changed while it was hidden.

When a presentation leaves `PresentationLifecycle::Suspended`, or its window is shown again, the
UI runtime asks for a redraw and wakes a frame only if `PresentationState::has_frame_work()`
holds: demand its clock keeps, a redraw mark, tree work, a frame a post-frame handle asked for
(`PostFrameHandle::schedule_frame`, which a hidden presentation keeps until it is shown), a
texture frame, or content a host reported lost. It marks nothing dirty. On a restore the read and the wake run
inside the lifecycle's panic containment, one presentation at a time; the wake of a window
shown again is the visibility update's own, as before. A host whose surface lost
its last frame asks for the frame through its own request (`FrameRequest::content_lost`, a
surface restore, a resize). The scheduler's re-enable `request_frame` of ADR-0035 §2 stays: with
nothing dirty that pass is `FramePaintOutcome::Idle` and presents nothing.

Re-dirtying the root (`redirty_pipeline_root`) is left to lifting a deferred first frame
(`RenderingBinding::allow_first_frame`, `UiRuntime::allow_first_frame`), whose withheld frames
were never shown.

### Consequences

- Good, because an idle window presents nothing when it is shown again, which is fewer frames
  than Flutter 3.50 draws on resume: `_setFramesEnabledState(true)` schedules a frame and
  `drawFrame` composites a full layer tree for it even when nothing is dirty.
- Good, because changes made while hidden still reach the screen on return.
- Bad, because a host that loses its buffer without telling FLUI shows stale or empty content
  until the next change. Each host that can lose a buffer has to report it.
- Neutral, because the scheduler still runs an Idle pass on the re-enable edge.

### Confirmation

- `a_window_shown_again_with_nothing_changed_draws_no_frame` and
  `a_window_shown_again_draws_what_changed_while_unseen`
  (`crates/flui-runtime/tests/contracts/occluded_frame.rs`) pin both halves headless, and
  `a_window_shown_again_draws_the_frame_a_post_frame_handle_asked_for_while_unseen` pins a
  frame request kept while hidden.
- `an_idle_window_draws_no_frame_and_sleeps` (`crates/flui-app/tests/native_linux.rs`) runs a
  real Wayland host under the scripted compositor through enter, activation, focus, pointer
  enter, suspend and unsuspend, and holds one frame and a bound on wakeups over a quiet span.

## Pros and cons of the options

### 1. Keep the re-dirty

- Good, because a host that loses its buffer silently is repainted anyway.
- Bad, because every return to the screen costs a full build, layout, paint and present, which
  on a compositor that sends `enter` and `suspended` often makes an idle window draw forever.
- Bad, because it rests on a premise ADR-0304 removed.

### 2. Frame work decides

- Good, because the frame demand has one owner, the presentation's dirty state.
- Good, because lost content is reported where it is known.
- Bad, because it relies on each host reporting lost content.

### 3. Re-present the retained scene

- Good, because it covers a host that loses its buffer silently without a build or layout.
- Bad, because it still presents a full-damage frame on every restore, which is the cost the
  benchmark measured, and wakes the GPU for pixels the window system already shows.

## More information

Revisit if a host is found that drops its buffer on suspension without a signal FLUI can read;
that host then raises `content_lost` on restore, not the lifecycle.
