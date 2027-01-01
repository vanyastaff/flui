# ADR-0488: A sealed segment draws each run with the last of its kind when it meets no draw between them

- **Status:** Implemented (2026-12-23)
- **Date:** 2026-12-23
- **Superseded-by:** [ADR-0510](ADR-0510-the-runs-of-a-segment-have-one-order-and-every-pass-draws-in-it.md)
  for the clip of a joined run and which of two runs moves in "The step", and for "Early-Z first" only
- **Related:** [ADR-0427](ADR-0427-a-rounded-box-and-its-concentric-border-are-one-analytic-instance-and-early-z-reorders-runs-that-do-not-overlap.md)
  §3 (the pass that tests depth, which draws the runs of a segment early-Z has every pipeline for),
  [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)
  §9 (a kept chunk is captured from and spliced into the open segment, before this step),
  [ADR-0481](ADR-0481-a-stroke-whose-blend-is-not-idempotent-tests-and-writes-a-monotonic-per-draw-depth-step-in-its-pass.md)
  §2 (the depth steps one run may count)
- **Sources:** `servo/webrender@e1c924e webrender/src/batch.rs:341`
  (`AlphaBatchList::set_params_and_get_batch`), `google/skia@0442877
  src/gpu/ganesh/ops/OpsTask.cpp:55` (`kMaxOpMergeDistance`) and
  `src/gpu/graphite/geom/BoundsManager.h`

## Context and problem statement

`DrawSegment` records a `DrawRun` for each stretch of draws of one kind, and the ordered replay
draws at least one call per run. A list brings every kind back in every row. Early-Z (ADR-0427 §3)
draws each kind once, but only where every kind of the segment has a batch in its pass: one image
or path anywhere in the segment sends all of it to the ordered replay.

`GpuWork::draws` of a warm 512x512 frame of twelve cards, each a rounded box, a line of text and a
divider:

| Each row also holds | Draws |
|---|---|
| nothing | 3 |
| a picture | 37 |
| an icon path | 63 |
| both | 87 |

No row of that list touches another. How does a segment that holds a kind early-Z cannot draw come
to a number of draws its rows do not set?

## Decision drivers

- Paint order is the contract: two draws that share a pixel keep their order.
- Runs index arenas, clip slots, gradient stops and chunk marks, so a reordering that moves
  instances rewrites all of them.
- The walk is bounded for each run, and a warm frame allocates nothing.
- A segment early-Z draws well stays as it is.

## Considered options

1. Join only runs that follow each other (main).
2. Give images and paths a batch in the early-Z pass. Both would need depth-tested variants of
   their pipelines, and a path draws at four samples where early-Z draws at one (ADR-0454 §3).
3. Give each draw the lowest painter's order above everything it overlaps and sort by order and
   pipeline, as Graphite does with `BoundsManager`. It finds the fewest batches, and moves every
   instance to its sorted place.
4. At each draw, look back through the batches for one of its kind, and stop at the first that the
   draw overlaps. WebRender's `AlphaBatchList` does this while it builds batches that own their
   instances, with no bound on the walk; Ganesh merges the operations of a task the same way and
   looks at no more than 10.
5. Option 4 over the runs of a finished segment, with the last run of a kind as the only candidate.
6. One indirect multi-draw for the segment. It saves calls and no pipeline change, and WebGL2 has
   no such draw.

## Decision

Chosen option: 5. It keeps option 4's exact and local test, and because a run joins only the last
one of its kind, the instances of a kind stay in recorded order: joining extends one range and
removes a run, and nothing in an arena moves. Option 3 may find a batch fewer for a kind whose
first run could wait for a later one. That is a constant for a segment, not a cost of each row.

**The step.** When the frame is recorded, `SegmentPool::join_runs` runs `RunOrder::join`
(`record/run_order.rs`) over each of its segments, those of nested groups and surfaces included. A
segment is not joined where it is sealed: a list that faults later takes the segment it began in
back and cuts it to the runs it held there (ADR-0463 §1), which a join would have merged. A run
joins the last run of its kind when:

- both are under the same clip chain and the second's instances follow the first's;
- both composite source-over, with no filter of an image's own, so that a run drawn in a pass of
  its own does not take the other with it;
- together they count no more single-coverage steps than one pass holds;
- it meets no run drawn after the first.

**What meets.** `DrawSegment::visit_boxes` (`record/ink.rs`) gives the box of each draw, by
`Reach::Geometry` for the shape and by `Reach::Ink` for every pixel its vertex stage may shade.
A run's box is the union of its inks, each cut by its scissor, rounded out to whole pixels. An ink
that is not finite meets everything. The same walk sizes a layer's offscreen
(`painter/bounds.rs`), so the two cannot disagree on what a draw covers.

**A kept recording holds its boxes.** `capture_since` measures each run of a chunk once, under no
scissor (`ink_under_no_scissor`), and the recording keeps the box beside the run (`CapturedRun`).
A splice moves the box by the whole pixels the chunk moved, cuts it by the scissor the chunk is
entered under and gives it to the run (`RecordedRun::ink`), so `join` measures only the runs with
a draw recorded in this frame. A run that takes more draws has the union of the boxes when all of
them are known, and is measured when one is not. Draws that extended a path batch of the chunk
before them are in no run of their own recording, which keeps their box apart (`grown_batch`). A
recording that moves while one of its draws is 2^20 pixels or more from the origin of the device
gives no box (`ChunkRecording::ink_at`): a position rounds there by more than a 32nd of a pixel,
so a shape that starts far off a target and ends inside it would land beside its box. In a debug
build `join` compares each box it was given with the samples the run's shapes cover
(`a_run_that_rounds_over_the_edge_of_its_scissor_holds_nothing`).

**The bound.** Placed runs lie in blocks of 16 with a union each, and eight blocks in a span with one
of its own, so that a run is compared with the blocks of a span only where it meets the span. It is
compared with those since its candidate was placed, and with at most 64 blocks; past that it starts a new run
of its kind.

**Early-Z first.** A segment whose every kind has a batch in the early-Z pass
(`DrawSegment::early_z_has_a_batch_for_all`) is left as recorded. That pass draws runs of one kind
under different clips in one call, and it orders the kinds by the reach of each run, which a
joined run would widen.

**Paths.** `TessellatedBatch`es that joining brings next to each other draw in one call where one
state covers them (`TessellatedBatch::runs_on_into`), the rule the recorder merges by.

### Consequences

- Good, because the list above takes 8 draws with a picture and an icon in every row, 3 with a
  picture alone, and as many with more rows until the walk reaches its bound.
- Good, because one walk over the draws gives the boxes of layers and of ordering.
- Bad, because joining a segment with a repeated kind reads the instances of each run no recording
  holds the box of: 0.12 ms for 20 200 glyphs in 400 runs, and 0.7 ms for a page of 8000 runs, on
  one x86-64 core at `opt-level` 3. A kept recording's runs come with their boxes, and one a new
  draw joins is measured again. A pile in which every run lies inside the reach of the blocks it is
  compared with takes 1.9 ms for 8000.
- Bad, because a segment early-Z has every batch for and then refuses, for its overlaps, its
  transforms or its clips, still draws run by run.
- Neutral, because a run's box is one rectangle: a run of draws far apart meets whatever lies
  between them.

### Confirmation

- `draws_that_meet_keep_their_order` (`record/run_order.rs`) joins 64 random scenes and checks each
  pair of draws that share a pixel; `overlapping_draws_of_every_kind_keep_paint_order`
  (`src/tests/run_order_readback.rs`) reads back rects, images, paths and gradients laid over each
  other against the last draw over each pixel.
- `a_scissor_bounds_what_a_draw_meets`, `a_run_of_unknown_reach_meets_every_other`,
  `a_run_joins_one_whose_clip_is_in_its_draws_and_of_its_blend` and
  `a_long_page_joins_within_the_bound`
  (`record/run_order.rs`) hold the rules above one at a time.
- `runs_drawn_together_come_back_apart_from_a_rewind` (`src/painter/tests/chunk_scope.rs`) holds
  that a list's fault finds the runs as they were recorded.
- `a_spliced_run_holds_the_box_a_measurement_finds` compares the boxes of a spliced recording,
  moved, under a scissor and recorded under another, with fresh ones;
  `a_spliced_run_holds_the_box_of_draws_that_grew_a_batch`,
  `a_mesh_from_far_off_the_target_is_measured_where_it_lands` and
  `a_spliced_run_that_grows_meets_what_its_new_draws_meet` hold the three cases above (all in
  `record/run_order.rs`).
- `rows_of_mixed_content_draw_each_kind_once` (`src/tests/run_order_readback.rs`) and the perf
  scenario `mixed_list_frame` count the draws.
- `hundred_material_cards_draw_in_four_calls_without_tessellation`
  (`src/tests/card_batching.rs`) counts the draws of cards early-Z has every pipeline for.
