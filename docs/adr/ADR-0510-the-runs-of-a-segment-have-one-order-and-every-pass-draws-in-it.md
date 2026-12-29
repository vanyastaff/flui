# ADR-0510: The runs of a segment have one order, and every pass draws in it

- **Status:** Implemented (2026-12-24)
- **Date:** 2026-12-24
- **Supersedes:** [ADR-0427](ADR-0427-a-rounded-box-and-its-concentric-border-are-one-analytic-instance-and-early-z-reorders-runs-that-do-not-overlap.md)
  §3 only (the order the early-Z pass batches its families in, and which of its draws take the pipeline
  that reads clips),
  [ADR-0488](ADR-0488-a-sealed-segment-draws-each-run-with-the-last-of-its-kind-when-it-meets-no-draw-between-them.md)
  "The step" for the clip of a joined run and for which of two runs moves, and "Early-Z first" only
- **Related:** [ADR-0489](ADR-0489-a-draw-under-one-rounded-clip-is-cut-by-the-slot-it-carries-in-every-pass.md)
  (what cuts a draw is a scissor or a slot it carries, so draws under different clips fit one run),
  [ADR-0481](ADR-0481-a-stroke-whose-blend-is-not-idempotent-tests-and-writes-a-monotonic-per-draw-depth-step-in-its-pass.md)
  §2 (the depth steps one run may count)
- **Revised:** 2026-12-24: §4 says what a stretch of plain draws costs and saves, measured on two cards
  for a larger `MAX_PLAIN_AREA`; §5, neighbours that no scissor cuts share one
- **Revised:** 2026-12-28: §2, a run is joined by its own form, not by that of its chain (ADR-0489)
- **Revised:** 2026-12-29: §6, a fill that nothing cuts takes a shader with no clip
- **Sources:** `google/skia@0442877 src/gpu/graphite/geom/BoundsManager.h`;
  `servo/webrender@e1c924e webrender/src/batch.rs:341`
  (`AlphaBatchList::set_params_and_get_batch`)

## Context and problem statement

A recorded segment had two orders. Recording joined each run with the last of its kind (ADR-0488),
unless early-Z had a batch for every kind of the segment. Then nothing was joined, and the early-Z
pass worked out an order of its own: one batch a family, in a topological order of their overlaps
(ADR-0427 §3). It refused a segment when two families must each draw before the other, past a bound
of runs, or when a circle, a gradient or a shadow had a scissor, since their compact instances hold
none. A refused segment drew run by run, for nobody had joined it.

A viewport clips every row of a list, so the everyday case was a refused one. Draws of a warm
frame of 1280x720:

| Page | No clip | In a viewport |
|---|---|---|
| 24 cards: shadow, box, title | 4 | 73 |
| 24 cards: box, circle, title | 4 | 73 |
| 24 cards: box, gradient, title | 4 | 73 |
| 40 rows a pixel apart: box, circle, title | 120 | 121 |

The rows a pixel apart were refused without a clip too: each box was compared with a fringe of a
pixel around it, which met the title of the row above.

How does a segment come to few draws in whichever pass draws it?

## Decision drivers

- Paint order is the contract: two draws that share a pixel keep their order.
- One rule says which draws may change places, held in one place.
- Early-Z keeps what it is for: nothing under an opaque rectangle is shaded.
- The walk is bounded for each run, and a warm frame allocates nothing.

## Considered options

1. Two orders (main), with the refused segment joined at replay. The replay reads a segment that is
   sealed, and would join it once a pass and frame.
2. Teach the topological order scissors and several batches a family. That is a second joining of
   runs with rules of its own, over the same boxes.
3. One order. The runs are joined when recording ends, whatever pass will draw them, and a pass
   draws them as they lie.
4. A level for each draw, one above the highest it overlaps, and a sort by level and pipeline, as
   Graphite does with `BoundsManager`. It finds the fewest batches of all. Every instance moves, and
   with it the clip slots, gradient stops and scissor regions that ranges of an arena name.
5. One pipeline that draws every kind, so that no run ends. A rounded box then pays the registers of
   a shadow's blur and a gradient's stops at each pixel ([ADR-0427](ADR-0427-a-rounded-box-and-its-concentric-border-are-one-analytic-instance-and-early-z-reorders-runs-that-do-not-overlap.md),
   option 4 for the shape).

## Decision

Chosen option: 3. The joined order is the one ADR-0488 has already, it moves no instance, and the
early-Z pass needs only an order, not its own. Option 4 finds a batch fewer where a kind waits for
two others, and costs a sort of every instance each frame.

### §1 Every segment is joined

`RunOrder::join` (`record/run_order.rs`) joins the runs of each segment when the frame is recorded.
A run goes back to the last run of its kind when it meets nothing drawn after that one. When it
does, and that last run meets nothing drawn after itself, the last run goes on to it instead: a kind
that is painted over another draws after it, once. The boxes of the two stay apart, so a draw that
lies between the title of a page and the first title below it still joins; a run that goes on a
second time is one box around all it held. WebRender's `AlphaBatchList` looks back only.
Where quads read what is under them the draws are first put in the order that takes the fewest copies
(`run_order::copy_levels`, ADR-0429 §4).

### §2 A joined run holds draws under different clips

A draw carries its scissor and the slot it names, so two runs join when the form of each
(`RecordedRun::form`, ADR-0489) is `Unclipped`, `Scissor` or `Slot` (`cut_alike`). The joined run keeps
the chain of a draw with a slot, which tells a pass to ask its draws for theirs. A run of the form
`Mask` reads one through a binding, so it joins only under its own chain.

### §3 The early-Z pass draws the runs as they lie

`EarlyZState::lay_out` (`replay/flush/early_z/layout.rs`) gives each run, and each rectangle of a run, the
next depth, and draws the opaque rectangles front to back first and the rest in the order of their
runs. An opaque rectangle is cut by its scissor on the CPU: both lie on whole pixels, so it hides
what is under it inside a viewport as it does outside. A gradient and a shadow draw once a
scissor, and no longer send the segment to the ordered pass for having one.

### §4 A pass splits a run by whether its draws name a slot

The code that reads a slot slows a fill down where it cuts nothing too. So a run that holds both
kinds of draws is split into stretches (`clip_stretch::split`), one for each pipeline, by one rule for
both passes: draws in a row that name no slot draw apart where they come to more than
`MAX_PLAIN_AREA` pixels, and with the draws beside them where they come to less. That saves the
processor the 2 to 4 us of a call, more than their pixels cost a discrete card, and costs an integrated
one up to 16 us. The opaque rectangles of the early-Z pass are in neither.

### §5 Draws that no scissor cuts share one

A clip gives each draw under it a scissor of its own, and a scissor is state of the pass, so 192 pictures in a circle each
were 192 calls of one run. Most such scissors cut nothing: the clip was made to the bounds of what it cuts, and the slot
the draw names does the cutting. When the runs are joined, `DrawSegment::share_scissors`
(`record/command_ir/shared_scissors.rs`) goes over each run that holds more than one scissor and gives neighbours one
where each keeps the pixels its own left it: the scissor of either, or, where neither is cut, the smallest around both. It
measures the draws of such a run once more (`record/ink.rs`). Draws of two runs keep their scissors, for no call draws
both, and a mask is made to those of its run. Kept recordings hold the scissors their draws were recorded under: the
sharing comes after the splice.

An indexed table of scissors in the shader would join the draws that are cut too. It costs every pixel a comparison, and
the draws left are few. Paths, fills of a shader and textures of the application keep a scissor each.

### §6 A fill that nothing cuts takes a shader with no clip in it

Images, gradients, fills of a shader and gradients over a grid of points read the clip by `clipAlpha` or
`clipAlphaFromTable`, which cost each pixel a comparison and a `discard` where no draw names a slot. Both ask the
constant `may_be_clipped` of the pipeline (`shaders/include/clip.wgsl`), which is true unless a pipeline says
otherwise, so a driver drops the test, and the `discard` with it, from the same text. `BlendKey::UnclippedOver` and
`FillOutput::UnclippedOver` name the pipelines that say so. A run of images or of gradients takes one by its form:
`Slot` and `Mask` read the clip, `Unclipped` and `Scissor` do not. A fill of a shader, which is a draw of its own, takes
one by what cuts it alone. Both are in the lists of the warm-up, the one without a clip first.

Measured over a full window on Direct3D 12 (2026-12-29), with the test and without it, in µs:

| A page of | UHD 770 | RTX 3070 Ti |
|---|---|---|
| one image, read once a pixel | 1372, 1162 | 87, 84 |
| one image with levels | 1422, 1177 | 76, 72 |
| an image shader | 1665, 1341 | 105, 105 |
| a program | 1217, 1114 (the clock varied) | 54, 49 |
| a radial gradient | 1199, 1085 | 75, 68 |

Only `SrcOver` has such a pipeline: the other modes are seldom drawn over a page. A program and an image shader have one
for a box and none for a path or a mesh, since each program is compiled once more for each. A run of images or of
gradients is not split as §4 splits rectangles: where one draw of it names a slot, all of it reads the table.

### Consequences

- Good, because each page of the table takes 4 draws, in a viewport and out of it.
- Good, because the topological order, its bound of runs and its scan are gone, and with them the
  segments early-Z refused for their overlaps: they draw in as many calls as their overlaps ask for.
- Good, because the CPU work of a frame falls with the draws it no longer encodes: by 14 to 19% of
  the instructions of the lists above in a viewport, on wgpu's no-op device, where a call costs least.
- Bad, because joining reads the instances of runs early-Z had a cheaper scan for: 1.4% more
  instructions for 24 cards that each clip a header.
- Good, because a draw that fills a clip of its own shares its scissor (§5): a page of 192 pictures in a circle each takes 3
  calls where it took 193, and 5% fewer instructions on the no-op device. A page of text under one clip takes 0.1% more.
- Bad, because a kind whose instances hold no scissor still takes a call for each draw that its scissor cuts, as a
  shadow is that reaches past its row.
- Neutral, because the order is greedy. Three kinds that each paint over the next may take a draw
  more than the fewest.

### Confirmation

- `overlapping_draws_of_every_kind_keep_paint_order` (`src/tests/run_order_readback.rs`) reads back
  random scenes of seven kinds under no clip, a scissor or a rounded clip against the last draw over
  each pixel, in both passes, and bounds their calls.
- `rows_under_a_viewport_clip_draw_each_kind_once` (the same file) counts the draws of rows in no
  clip, in a viewport and each in a clip of its own.
- `a_family_batches_after_the_family_it_is_painted_over` (`src/tests/card_batching.rs`) holds the run
  that goes on, `a_run_that_goes_on_meets_nothing_between_its_draws` that its boxes stay apart, and
  `a_run_joins_one_whose_clip_is_in_its_draws_and_of_its_blend` which clips join (both in
  `record/run_order.rs`).
- `a_rounded_clip_cuts_each_kind_of_draw_over_an_opaque_page` and
  `a_rounded_clip_cuts_letters_alike_in_both_passes` (`src/painter/tests/rounded_clip.rs`) read back
  draws under a slot in the pass that tests depth, and check that it is the one that drew them.
- `draws_without_a_slot_are_split_off_where_they_are_large` (`replay/flush/clip_stretch.rs`) checks
  every sequence of up to seven draws, and
  `a_large_unclipped_fill_beside_a_clipped_one_takes_the_pipeline_without_a_clip`
  (`src/painter/tests/rounded_clip.rs`) counts the pipelines of both passes.
- `a_fill_nothing_cuts_shows_what_the_same_under_a_clip_does` (`src/painter/tests/unclipped_fills.rs`) reads back nine kinds
  of fill under no clip, a scissor and a rounded clip, and checks by which pipelines they were drawn.
- `draws_that_share_a_scissor_look_as_under_their_own` (`src/painter/tests/held_draws.rs`) compares random frames of every
  kind of draw pixel by pixel, with the sharing and without, and `draws_that_fill_a_clip_each_take_one_call` counts the
  calls of seven kinds. `a_draw_under_a_mask_keeps_its_scissor` holds that runs share none.
- `RunOrder::join` asserts in debug builds that every draw recorded under a chain of the form `Slot`
  carries one.

## Pros and cons of the options

### 1. Two orders, the refused segment joined at replay

- Good, because the topological order stays as good as it is.
- Bad, because a rule on which draws may change places is held twice.

### 2. A topological order that knows scissors

- Good, because one batch a family is the fewest draws where no two families need two.
- Bad, because it is the joining of ADR-0488 written again for five kinds.

### 3. One order

- Good, because a pass that is added later has its order already.
- Bad, because a run goes only to the last of its kind.

### 4. Levels

- Good, because it finds the fewest batches.
- Bad, because every instance moves each frame, those of kept recordings included.

### 5. One pipeline

- Good, because no order is needed.
- Bad, because each pixel of a rectangle pays for the dearest kind.
