# ADR-0464: A retained frame draws into its retained image in place, inside its one submission

- **Status:** Implemented (2026-12-20)
- **Date:** 2026-12-16
- **Superseded-by:** [ADR-0511](ADR-0511-a-glyph-page-is-made-of-tiles-that-fill-once-and-empty-whole.md)
  for the clause of "Consequences" that a second submission inside a frame would break §2 only: one
  that writes no window's image does not, and a glyph page that changes its size makes one.
- **Supersedes:**
  - [ADR-0100](ADR-0100-prepared-gpu-work-and-retained-frame-commit.md) Decision paragraph 2 for the
    distinct candidate seeded from the committed image and promoted on commit only: a retained frame
    draws into its one retained image in place, and device-loss invalidation and the distinction
    between GPU completion and surface present stand
  - [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md)
    §2 and §3 for the candidate target only: a retained frame draws into its single retained image
    in place, and a partial frame's rect-sized pass copies its resolve scratch into that retained
    image (seeding from it only on a later `Four` pass after a break)
  - [ADR-0460](ADR-0460-a-frames-gpu-errors-reach-its-outcome-and-one-classification-and-one-owner-of-owed-damage-decide-the-retry.md)
    §1 and §2 for dropping a retained candidate and spare only: a fault leaves the single retained
    image invalid (§2), and streak 1 drops that one image
  - [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
    §1 and §4 for a window's candidate and spare only: a shown window holds one retained image, with
    no spare to drop or hold under pressure
- **Related:**
  [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md)
  (a partial frame's rect-sized pass: kept, with the retained image in the candidate's place),
  [ADR-0460](ADR-0460-a-frames-gpu-errors-reach-its-outcome-and-one-classification-and-one-owner-of-owed-damage-decide-the-retry.md)
  §3 (a faulted frame's owed damage comes back as a full repaint: kept),
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
  §1 (its `Retained` class holds the one retained image),
  [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md) §9 (the
  partial region and its cost: unchanged)
- **Sources:** `gfx-rs/wgpu@v31.0.1` (`wgpu-core/src/device/queue.rs:1681-1720`)

## Context and problem statement

What a retained frame costs and promises at `origin/main`:

| Fact | Evidence |
|---|---|
| A frame encodes its plan, content and blit into one list of command buffers, the encode worker's included, submitted by one `queue.submit` | `frame/encoder.rs:15-40`, `frame/protocol.rs:627-770` |
| wgpu 31 runs none of a submission's command buffers once one fails validation | `wgpu-core/src/device/queue.rs:1681-1720` |
| A retained frame draws into a candidate: the spare when its size, format and device match, else a new texture | `frame/retained_target.rs:169-288` |
| A partial candidate is seeded by a copy of the whole committed image | `frame/retained_target.rs:290-310` |
| A commit makes the candidate the committed image and keeps the replaced one as the spare | `frame/retained_target.rs:316-337` |
| A partial frame's pass that draws a tessellated edge still copies the whole candidate into a pool scratch, seeds a candidate-sized 4× attachment and resolves the whole attachment back (`GpuReplay::draw_background_clears` clears the damage rects in a one-sample pass first) | `frame/sample_pass.rs:182-302`, `replay/background_clear.rs:131-198` |
| ADR-0454's accepted partial pass (a rect-sized attachment, a rect-sized resolve scratch copied into the candidate) is not built | `docs/gaps.md`, ADR-0454 entry |

A caret blinking on a 3840 × 2160 `Rgba8` window therefore copies 33 MB into the candidate and blits
33 MB (and when a pass in it draws a tessellated edge, copies 33 MB again into the seed scratch,
writes 133 MB of samples and resolves 33 MB), and the window holds two full images. These are bytes
the commands name, not a measurement.

The candidate exists because ADR-0100 was written when a frame made several submissions, so a
failure after the first could leave a half-written image. A frame now makes one submission: a
failure before it writes nothing, a failure in its validation runs nothing.

The question: where does a retained frame draw?

## Decision drivers

- **A partial frame writes bytes in proportion to its damage,** apart from the blit to the
  swapchain, which wgpu 31 leaves whole because it reports no buffer age.
- **The image a window shows is never a half-written frame:** a frame that fails is not presented,
  and the retained image it may have touched is not presented again before a full frame redraws it.
- **One image per window,** not two.
- **One state:** no record of what a second image lags behind.

## Considered options

1. Keep the candidate and its whole-image seed.
2. Keep the candidate, and seed it from the spare with only the region the spare lags behind.
3. Draw into the retained image in place, inside the frame's one submission.
4. Seed a candidate with only the frame's own rects.

## Decision

Chosen option: 3, because the one submission already gives the atomicity the candidate was made
for, and it removes the second image, the seed and the lag record, where option 2 keeps all three.

### §1. One retained image per slot

`RetainedTarget` holds one image and its `valid` flag. A retained frame draws into it: a full frame
as its resolve target, a partial frame through ADR-0454 §3's rect-sized pass, whose first `Four`
pass clears its 64 px-rounded attachment and draws the frame's background clear over the rect inside
that pass without a seed copy, resolves into the rect-sized pool scratch, and copies only the rect's
bytes into the retained image when the pass ends (seeding from the retained image's rect only on a
later `Four` pass after a pass break). Every read the frame makes, a backdrop across a rect's border
included, reads the retained image, as ADR-0454 says of the candidate. The candidate, the spare,
`begin_encoded`'s seed copy and the `objects: 4` footprint of two images go. The change that builds
this record builds ADR-0454 §3's rect-sized pass with it: no earlier change does, and without it a
partial frame still seeds and resolves an attachment the size of the image.

### §2. Validity follows the submission

The frame clears `valid` immediately before its submission. It sets `valid` again only when its
verdict (ADR-0460 §1, the frame's error window closed after the submission) holds no fault, where
`commit` stands today; `queue.submit` returning is not that verdict, since wgpu reports a
validation or out-of-memory error through the error scope, not the call. A frame that fails
before the submission wrote nothing and leaves the image valid. A frame whose verdict holds a
fault, a panic between the submission and the verdict, and a fault answered after the frame (on
wasm32, where the scopes answer on a later turn) leave or make `valid` clear, and the frame's
`OwedDamage` comes back as `Full` (ADR-0460 §3), so the next frame redraws the whole image and
nothing presents a retained image whose `valid` is clear. A fault answered after the frame was
presented has shown that frame, as it does today with a candidate; the full frame after it
replaces it. A device loss promises no image, as in ADR-0100.

### §3. Writers of the retained image

Only the frame writes the retained image. A test hook that writes it (`RetainedCapture::
paint_retained`, `headless.rs:835`) keeps `valid` as it is, so a test can still stand for a stale
image.

### §4. What it removes from the content pass

The whole-target seed and resolve a partial frame's four-sample pass takes today
(`frame/sample_pass.rs:182-302`) go: a partial frame's rect whose first pass draws at `Four` clears
its rect-sized attachment and draws its background clear inside that pass without a seed copy
(ADR-0454 §3, ADR-0469 §2), seeding from the retained image's rect only on a later `Four` pass after
a break, while `ReplayContext::clear_waiting_rect` clears in a one-sample pass into the retained
image in place only for damage rects whose first pass draws at `One`. The seed of a loaded root that
is not a partial frame (`FramePainter::render` and `render_to_texture` with `LoadOp::Load`) and of a
later `Four` pass on a target stays, as ADR-0454 §3 decides. A full frame clears and needs no seed.

### Consequences

- Good, because a caret frame on a 4K window writes the caret's rect, rounded up to 64 px, and
  blits the image: the candidate seed, the pool seed and the whole resolve go.
- Good, because a window holds one 33 MB image at 4K instead of two.
- Bad, because a frame that fails after its submission costs a full frame, where the candidate
  kept the last committed image: failures after a submission are GPU faults and device losses,
  which ADR-0460 already answers with a full frame.
- Bad, because the order of work inside the one encoder is now what keeps a half-written image
  off the screen: a second submission inside a frame would break §2, so the frame path keeps its
  one submission as a rule.

### Confirmation

- `GpuWork` gains `copied_bytes` and `resolved_bytes`, counted from the extents the frame encodes,
  the presentation blit apart. A test through `RetainedCapture` draws a 3840 × 2160 scene, then 10
  frames whose damage is one 8 × 16 rect holding a path edge: each frame's `copied_bytes` are the
  rect's 512 bytes, its `resolved_bytes` those of the rect's attachment rounded up to 64 px, and
  its image equals a full frame of the same scene (`region_frames_match_a_full_frame` keeps
  passing).
- A test through `RetainedCapture` that a frame whose verdict holds a fault (`FrameErrors::arm`,
  `device/frame_errors.rs:200`, ADR-0460) leaves `valid` clear, presents nothing, and that the next
  frame is full and reads back as a full frame; and that a fault answered after the frame clears
  `valid` and owes a full frame.
- `bounded_reused_targets_preserve_pixels` and `missing_partial_source_preserves_both_targets`
  (`tests/damage_readback.rs`), together with `critical_drops_a_shown_windows_spare_until_a_moderate_notice_or_a_quiet_horizon`
  and `a_window_drawing_under_critical_pressure_makes_one_candidate_not_one_a_frame`
  (`gpu_context/memory_tests.rs`), test the candidate and spare and go with them (replaced by
  holding that `Critical` keeps a shown window's one retained image); the change says so.
  `retained_frame_submits_once_and_recovers_without_changing_committed_pixels` keeps passing: its
  failure comes before the submission.
- `rg "CandidateTarget|begin_encoded|spare"` over `crates/flui-engine/src/frame/` finds nothing.

## Pros and cons of the options

### 1. Candidate with a whole seed

- Good, because a fault after the submission keeps the last committed image.
- Bad, because every partial frame copies the whole image, and the window holds two.

### 2. Candidate seeded by the spare's lag

- Good, because the seed follows recent damage.
- Bad, because it keeps both images, adds a record of what the spare lags behind that every writer
  must keep, and saves nothing until the content pass stops re-copying the whole candidate.

### 3. In place

- Good, because it writes only the damage and holds one image.
- Bad, because a fault after the submission loses the last committed image and costs a full frame.

### 4. Seed only the frame's rects

- Bad, because a fresh candidate needs what lies outside the frame's rects, which this does not
  copy.

## More information

- `present_with_damage` carries the redrawn rects to the compositor where the backend supports it
  (`frame/present_damage.rs`); it does not tell the engine what a swapchain image holds, so the
  blit stays whole.
