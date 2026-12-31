# ADR-0562: A recording of a long text holds the lines in a window around the target

- **Status:** Implemented (2026-12-28)
- **Date:** 2026-12-28
- **Revised:** 2026-12-30: a long text in a layer that opens a group is cut as one outside is, where it was
  recorded whole
- **Supersedes:** [ADR-0306](ADR-0306-display-list-commands-hold-local-geometry-under-interned-transforms.md)
  §2 "no culling by them" only (a kept recording held every glyph its chunk placed); §2 there states
  the current rule
- **Related:** [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)
  §9 (the recording cache and its admission),
  [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md)
  §4 (the paragraph a display list carries),
  [ADR-0481](ADR-0481-a-stroke-whose-blend-is-not-idempotent-tests-and-writes-a-monotonic-per-draw-depth-step-in-its-pass.md)
  §1 (the other condition a recording is kept with),
  [ADR-0492](ADR-0492-a-long-text-is-laid-out-in-blocks-and-an-edit-lays-out-the-blocks-it-touches.md)
  (the blocks a long field is laid out and painted in)
- **Sources:** Blink `third_party/blink/renderer/platform/graphics/paint/cull_rect.cc` at `bc3c4e4d7e01`
  (`kPixelDistanceToExpand`, `ChangedEnough`), read 2026-12-28; flutter/flutter#25155, closed 2024-05-02

## Context and problem statement

A static text is one paragraph and one chunk, however long. The engine recorded every glyph of it, and
a frame that replayed the recording tested each glyph against the scissor. In a scroll of a text through
a hard-edged clip of 800 by 1200 pixels (a hit in the recording cache on every frame, best of 60 frames,
container CPU), a frame cost 0.33 ms at 40 lines, 1.25 ms at 400, 3.4 ms at 1300 and 13 ms at 5000, while
about 60 lines show. The recording held 80 bytes for each glyph of the text.

How does the engine draw a long text so that a frame, and what the frame keeps, cost what shows?

## Decision drivers

- A scrolled frame costs what the target shows, whatever the length of the text.
- A scroll replays a recording on most of its frames, as a list of short texts does.
- A chunk whose text lies in the window keeps one recording for every place it is drawn at.
- The pixels are those of a frame that records the chunk in place.

## Considered options

1. Every glyph recorded, and blocks of them culled at the splice
2. One display list command for each line
3. No recording kept of a long text
4. The lines in a window around the target recorded, and the window kept with the recording
5. A static text painted by blocks, as a many-line field is (`LongTextPainter`)

## Decision

Chosen option: 4. It alone bounds the first frame, the memory and the replay by the target.

**The paragraph finds its lines.** `ShapedParagraph` keeps how far any of its runs inks above and below
its baseline. Its runs stand in the order of their baselines, so `runs_between(top, bottom)` finds the
ones that can ink between two rows by a binary search, with no table of lines. A paragraph whose runs
do not stand in that order, or with a face that gives no bounds, gives every run.

**A draw asks for the rows its cull rect shows.** `DrawBatcher::draw_paragraph` maps the box of the ink
to the device. A cull rect that holds the box tests no glyph, one that misses it draws nothing, and one
that cuts it is mapped back to the rows it shows. This serves a chunk recorded for its frame alone too,
whose cull rect is the scissor, or the target under none.

**A capture is culled by a window.**

```rust
// crates/flui-engine/src/record/cache/window.rs
pub(crate) struct CaptureWindow { pixels: Option<RootRect>, entry: ScissorRect, left_out: bool }

impl ChunkRecording {
    pub(crate) fn shows(&self, shown: ScissorRect, origin: PixelOrigin) -> bool;
}
```

- The window is the target and the entry scissor together, with half the target on each side. It comes
  from the target and not from the scissor alone, since the scissor of a partial frame is its damage,
  and a window around that would be left on the next frame.
- A chunk entered under no scissor shows in the target, and the target stands for its scissor.
- A layer that opens a group gives its content no scissor. What stands for one there is what the content
  can bring to the target: the target itself, taken through each image filter around the content
  (`SavedLayer::reads`, `ImageFilterSpec::reads`): grown by the reach of a kernel, mapped by a transform.
  The clips around the layer and the damage do not cut it, so what a layer records, and whether it takes
  a target, are the same in a partial frame and a full one. Under a filter that goes by all of its input
  there is no such part: a blur that carries on, repeats or mirrors the edges of its input, and a program,
  whose coordinates span it. A chunk is recorded whole there, and a recording with a window is not spliced
  there.
- A text whose box, with room for hinting and the padding of a distance field, lies in the window is
  recorded whole. A recording that may lack a glyph keeps the window, which moves with it by whole
  pixels. It is spliced where the window holds the pixels the chunk can change. Elsewhere the chunk is
  recorded again, at once and not after a new admission.
- A recording that lacks nothing has no window and serves every place.
- A chunk drawn at two places of one frame further apart than a window is kept for the first and
  recorded for the frame at the second. The two do not push each other out in frames that draw both; a
  partial frame that draws only the second takes the recording over.
- The window is not in the key: a key is compared by equality, and a window is compared by whether it
  holds what shows.

### Consequences

- Good, because the same scroll costs 0.32, 0.59, 0.63 and 0.61 ms at 40, 400, 1300 and 5000 lines.
- Good, because the glyph atlas takes only the glyphs of the lines recorded.
- Bad, because a scroll that passes the margin records two targets of text in one frame, where
  recording in place would record one. A scroll of more than half a target in each frame does so on
  every frame.
- Bad, because a long text under a filter that goes by all of its input is still recorded whole.
- Bad, because a group around another whose letters all lie in the margin takes a target in the frame that
  records them, and none in its replays. The pixels are the same, and the letters are not dropped: where the inner
  layer is a chunk's own, its recording needs them.
- Neutral, because only glyphs are left out: a chunk's shapes, images and paths are recorded whole.

### Confirmation

- `runs_between_rows_are_the_ones_that_ink_there` (`crates/flui-painting/tests/text_context.rs`) holds
  the search to the reach of each run.
- `a_cut_paragraph_records_every_glyph_the_scissor_shows`
  (`crates/flui-engine/src/painter/tests/glyph_route.rs`) compares the glyphs recorded under a clip
  with the ones of the whole paragraph it shows, upright, scaled, mirrored and turned.
- `a_long_text_is_kept_where_it_shows` and `a_long_text_at_two_places_keeps_one_recording`
  (`crates/flui-engine/src/tests/version_readback/recordings.rs`) hold which frames of a scroll record,
  every frame's pixels to those of a frame drawn without the cache, and what is recorded for the cache to
  a few times what shows.
- The unit tests of `record/cache/window.rs` hold the window and the scissor it gives way to.
- `a_cut_paragraph_asks_for_the_runs_beside_the_rect` (`crates/flui-engine/src/record/batches/text.rs`)
  holds the number of runs a cut asks for to the same few at any length, and
  `runs_are_searched_only_where_their_baselines_fall` (`crates/flui-painting/src/parley_text/shape/display.rs`)
  the order the search needs.
- `a_long_text_in_a_layer_shows_what_its_filter_reads` (`recordings.rs`) holds the pixels of a long text in
  an opacity, a blur, a dilation, a transform and a program to those of a target three times as tall, and
  which of them leave lines out.
- `a_faded_text_is_drawn_by_one_route_while_it_is_captured` (`recordings.rs`) holds that a group is not judged by the
  letters of the margin, which a replay leaves out.
- `a_text_outside_the_window_shows_once_scrolled_to` (`recordings.rs`) holds the same of a text or a shadow the
  window holds nothing of.

## Pros and cons of the options

### 1. Every glyph recorded, and blocks of them culled at the splice

- Good, because a scroll never records again.
- Bad, because the first frame and the capture still place every glyph, and the recording keeps them.

### 2. One display list command for each line

- Good, because the display list's own bounds would cull lines with nothing new in the engine.
- Bad, because every text pays a command for each line, and a recording would still hold them all.

### 3. No recording kept of a long text

- Good, because it needs no window and no rule for leaving it.
- Bad, because each frame of a scroll places its lines again, and a text just past the bound would cost
  more than one just under it.

### 4. The lines in a window around the target recorded, and the window kept with the recording

- Good, because every cost is bounded by the target. Blink bounds the paint of a composited scroller so:
  4000 pixels past what shows on each side, painted again once the scroll moved by more than 512.
- Good, because the margin follows the target, so a small window keeps little. A fixed one of thousands
  of pixels would hold a text many screens long where the target is a panel.
- Bad, because the recording has one more condition to check at a splice.

### 5. A static text painted by blocks

- Good, because a many-line field already paints only the blocks that show (ADR-0492).
- Bad, because the field owns its scroll and paints again as it moves. A static text inside a scrolled
  page is not painted again by the scroll, and its paint does not know what of it shows.
- Bad, because it leaves the cost with every other painter of a long paragraph.

Flutter's raster cache kept a picture whole, larger than what its clip shows (flutter/flutter#25155), and
Impeller has no such cache.
