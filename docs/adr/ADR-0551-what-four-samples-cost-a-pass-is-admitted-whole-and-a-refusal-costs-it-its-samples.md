# ADR-0551: What four samples cost a pass is admitted whole, and a refusal costs it its samples

- **Status:** Implemented (2026-12-28)
- **Date:** 2026-12-28
- **Supersedes:**
  [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md)
  §3 only (the clauses that a pass admits its scratch after the cache grants its attachment, and that
  a refused scratch refuses the frame and is no downgrade)
- **Related:**
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md) §4
  (the hard limit),
  [ADR-0482](ADR-0482-a-four-sample-pass-is-bounded-to-the-rects-that-hold-its-edges-where-they-cost-less-than-its-target.md)
  (whose refused rect is already a downgrade),
  [ADR-0481](ADR-0481-a-stroke-whose-blend-is-not-idempotent-tests-and-writes-a-monotonic-per-draw-depth-step-in-its-pass.md)
  §3 (the stroke depth, taken with the colour)

## Context and problem statement

A pass that holds a tessellated edge draws at four samples. It needs an attachment of four samples a
pixel and, where it loads, a copy of its target to be seeded from; over a rect it needs a second
scratch to resolve into. The memory ledger was asked for these one after another, and the answers
differed. A refused attachment drew the pass at one sample. A refused scratch, a quarter of the
attachment's size, lost the frame, unless the pass was over a rect, whose caller caught the error.

So at one width of the window an application near its hard limit drew aliased edges, and at another,
where the attachment fitted and the scratch did not, its window stopped. The frame that failed had
taken an attachment by then, 16 MiB for a target of 1024 by 1024, and used none of it. What does a pass
do when the memory for its four samples is not there?

## Decision drivers

- A window short of memory shows its content. A pixel's edge is worth less than the frame.
- One answer for one cause, whichever texture is the one that does not fit.
- A refusal takes nothing: memory made for a pass that cannot use it is memory the next pass lacks.
- An error that is no shortage, a lost device or submitted work the domain waits for, stays one.

## Considered options

1. A refused attachment draws at one sample and a refused scratch refuses the frame (ADR-0454 §3).
2. Each caller of a four-sample pass catches the scratch's refusal, as the rects' caller does.
3. The attachments and the scratches are one request, granted or refused whole.
4. A refused scratch seeds the pass by drawing the target into the attachment by a texture binding of
   the target itself, with no copy.

## Decision

Chosen option: 3, because the pass needs all of it or none.

### §1 One request

`GpuResources::take_four_samples(size, formats, SampleScratches { format, count })` weighs the
attachments the cache lacks and the scratches the layer pool holds no idle texture for
(`TexturePool::idle_count`) together against the ledger's hard limit (`PassAttachments::room_for`),
then asks the device's domain for the scratches' objects, and only then takes anything. It answers

- the attachments, with room admitted for the scratches the pass acquires next;
- `AttachmentRefused`, where the hard limit does not hold them. The pass draws at one sample and
  `GpuWork::sample_downgrades` counts it, over the whole target and over a rect alike;
- an error for what the device's domain refuses: `Error::GpuBackpressure`, which the next frame retries,
  `Error::DeviceLost`, and `Error::PreparedResourceLimit` where the frame has spent the domain's
  objects. That frame is lost at one sample too: its submission asks for an object more.

### Consequences

- Good, because no frame is lost for the memory of its four samples. A clip mask, a filter or a layer that
  the hard limit refuses still loses its frame.
- Good, because a refused pass leaves no texture behind it.
- Good, because the callers hold no rule about the refusal, and the next texture four samples need is
  one more entry in the request.
- Bad, because a retained image keeps the aliased edges a refused pass drew until something repaints
  them, after the memory is there again. ADR-0454 gave this as the reason to refuse the frame. The
  refusal of an attachment, four times the size of the scratch and so the commoner of the two, has
  had the same effect since ADR-0454, and a window that does not repaint at all is the worse of the
  two.
- Neutral, because the frame that is granted its request makes the same textures as before.

### Confirmation

- `a_refused_seed_scratch_draws_the_pass_at_one_sample` and
  `the_seed_scratch_is_reserved_once_per_scratch_the_pool_creates`
  (`crates/flui-engine/src/tests/sample_pass_readback.rs`): the frame is drawn, no texture is made, and
  passes that share a scratch are asked for it once.
- `a_refused_scratch_draws_its_edges_at_one_sample`,
  `a_loading_rect_is_granted_both_its_scratches_or_none` and
  `a_partial_frame_refused_its_samples_is_drawn_at_one`
  (`crates/flui-engine/src/tests/edge_rects_readback.rs`): the same over a rect, one that loads and so
  needs two scratches, and the rect of a partial frame.

## Pros and cons of the options

1. **Two answers.**
   - Good, because no retained image keeps an aliased edge.
   - Bad, because the window stops for as long as the memory is short.
2. **Caught by each caller.**
   - Good, because it is a few lines.
   - Bad, because the attachment is made for nothing, and each new caller has to know the rule.
3. **One request.**
   - Good, because the rule stands where the memory is asked for.
   - Bad, because the pool is asked for its idle textures and then for a texture, two locks a pass.
4. **No copy.**
   - Good, because the scratch goes.
   - Bad, because the pass resolves into the texture it would read, which WebGPU refuses in one pass.
