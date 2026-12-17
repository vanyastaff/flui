# ADR-0464: A partial frame seeds its candidate with only what changed since the spare was current

- **Status:** Proposed (2026-12-16)
- **Date:** 2026-12-16
- **Related:** [ADR-0100](ADR-0100-prepared-gpu-work-and-retained-frame-commit.md) (a retained
  frame renders into a distinct candidate and commits only after its whole submission: kept; on
  acceptance this record supersedes only its sentence "A partial candidate is seeded from the
  prior committed image before damage is repainted"),
  [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md) §9 (the
  partial frame's region and its cost model: kept, and the seed's pixels join the cost),
  [ADR-0460](ADR-0460-a-frames-gpu-errors-reach-its-outcome-and-one-classification-and-one-owner-of-owed-damage-decide-the-retry.md)
  §3 (a faulted frame does not commit, and owed damage is paid by the plan a frame drew: kept),
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
  (the spare is a transient holder: kept)
- **Sources:** `gfx-rs/wgpu@v31.0.1`; Android HWUI and Chromium from knowledge, not read for this
  record

## Context and problem statement

What a partial frame costs at `d808d39954`:

| Fact | Evidence |
|---|---|
| A retained frame draws into a candidate: the spare if its size, format and device match, else a new texture | `crates/flui-engine/src/frame/retained_target.rs:150-186` |
| A partial candidate is seeded by copying the whole committed image into it, whatever the damage | `retained_target.rs:212-231` |
| A commit makes the candidate the committed image and the replaced one the spare, so the spare holds the image two commits back; a discarded candidate never becomes the spare | `retained_target.rs:236-245,148-149` |
| The committed image is then blitted whole to the swapchain image, and the present carries the redrawn rects as damage (`present_with_damage`, honoured by Vulkan with `VK_KHR_incremental_present` and EGL) | `frame/present_damage.rs:1-30`, `surface/slot.rs:845` |
| The planner weighs a partial region's commands, pixels and passes, not the seed copy | `frame/region_cost.rs:1-25` |

A blinking caret on a 3840 × 2160 `Rgba8` window therefore copies 33 MB into the candidate and
blits 33 MB to the swapchain on every frame: about 133 MB of reads and writes for a few hundred
pixels, 8 GB/s at 60 Hz. A desktop GPU absorbs it; a tile-based mobile GPU with 25 to 50 GB/s
spends a fifth of its bandwidth on it.

wgpu 31 reports no buffer age for a swapchain image, so the blit to the swapchain stays whole.
The copy into the candidate is the engine's own, between two textures it owns.

The question: what does a partial frame copy into its candidate?

## Decision drivers

- **Copy what differs,** not the image: the seed is proportional to recent damage.
- **ADR-0100's commit stays atomic:** the committed image is never written before the whole frame
  submits, and a failed frame leaves it as it was.
- **The seed is known, not guessed:** when the spare's content is not known, the copy is whole.
- **The planner sees the cost** of the seed beside the cost of the redraw.

## Considered options

1. Keep copying the whole committed image.
2. Seed the spare with the region the last commit drew (its age, as Android HWUI and Chromium
   read a swapchain buffer's age to repaint only what changed since it was shown).
3. Draw into the committed image in place, without a candidate, and require a full frame after
   a failure (ADR-0460 already makes a faulted frame's next frame full).
4. Copy only the frame's own damage rects from the committed image into a fresh candidate.

## Decision

Chosen option: 2, because it copies only what the spare lacks, keeps ADR-0100's two images and
its commit, and falls back to the whole copy exactly when the spare's content is not known.

### §1. The spare carries its age

`RetainedTarget` records, beside the committed image, `drawn: DrawnRegion`, the region the commit
that produced it drew: the rects of a partial frame, or `Whole` for a full frame or a whole seed.
When a commit turns the old committed image into the spare, the spare's lag is that `drawn`: the
spare equals the committed image outside it. A spare that is new, resized, of another format or
device, or not known to be the image one commit back has `Unknown` lag. The lag lives in the
`Slot` of the spare, so it moves and drops with the texture it describes.

### §2. The seed

A partial frame drawing `region` into the spare copies `lag \ region` from the committed image,
rect by rect with `copy_texture_to_texture`, at most 16 rects, else their bounding box; `Unknown`
or `Whole` lag copies the whole image, as today. The frame then draws `region`, as today, and the
candidate equals what a whole copy would have produced: outside `lag` the spare already matched,
inside `region` the frame overwrites every pixel. The frame's `drawn` is its `region`.

### §3. What breaks the chain

- A discarded candidate (a refusal, a GPU fault, an unwind) is dropped, as today, so the next
  frame's spare is new and copies whole.
- A resize, a format change, a device rebuild and a `Critical` reclaim drop the spare.
- A frame whose region the planner widened (backdrop readers, ADR-0304 §9) records the widened
  region as `drawn`.

### §4. The planner weighs the seed

`region_cost` adds `PIXEL_COST × seed area` to a partial plan, and a whole copy's area when the
lag is `Unknown`, so a frame after a broken chain can prefer a full frame, which seeds nothing.

### Consequences

- Good, because a caret blink on a 4K window copies a few hundred pixels into the candidate
  instead of 33 MB, and the swapchain blit is the remaining whole-image cost.
- Good, because the commit, the failure path and the committed pixels are those of ADR-0100.
- Bad, because the second full-size image stays; option 3 would drop it.
- Neutral, because the spare already exists; it gains one region.

### Confirmation

- A test through `HeadlessRenderer` that alternates partial frames over two rects for 10 frames:
  each committed image equals a full frame of the same scene
  (`region_frames_match_a_full_frame` keeps passing), and the copy bytes of frame k are those of
  frame k − 1's region.
- A test that a frame after a discarded candidate, after a resize and after `Critical` copies the
  whole image.
- A test with 20 scattered rects in the lag: the seed copies their bounding box.
- `retained_frame_submits_once_and_recovers_without_changing_committed_pixels` keeps passing.
- A perf scenario of a blinking caret at 3840 × 2160: copy bytes per frame proportional to the
  caret, held in its baseline.

## Pros and cons of the options

### 1. Whole copy

- Good, because it needs no record of the past.
- Bad, because a frame copies the whole image whatever it changed.

### 2. The spare's lag

- Good, because the copy follows recent damage and every fallback is the whole copy of today.
- Bad, because a frame copies the last frame's region as well as drawing its own.

### 3. Draw in place

- Good, because it drops the second image and the seed.
- Bad, because a frame that fails after a submission has written part of the image the screen
  shows, so ADR-0100's promise of the last committed pixels goes, and every re-present of the
  retained image before the next full frame shows the broken one.

### 4. Copy the frame's own rects

- Good, because it is simple.
- Bad, because it copies the wrong thing: the candidate needs what lies outside the frame's
  region, which a fresh texture does not have, so it is a whole copy minus a hole.

## More information

- wgpu 31's `present_with_damage` carries the redrawn rects to the compositor where the backend
  supports it (`frame/present_damage.rs`); it does not tell the engine what a swapchain image
  holds, so the swapchain blit stays whole on every backend.
