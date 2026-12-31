# ADR-0230: Grouped backdrop filters share one capture per surface

- **Status:** Accepted (2026-10-17)
- **Date:** 2026-10-17
- **Revised:** 2026-12-29: the reads of a group are lowered together: they copy only what they read, with
  no snapshot of the whole surface, and share a run of their filter where that costs less.
- **Revised:** 2026-12-29: a pane is drawn in the pass of the segment it stands under, and a pane of a group
  goes before the draws recorded since the pane before it where it meets none of them.
- **Revised:** 2026-12-30: panes in no group share a backdrop where nothing they read was drawn since, and the
  runs of one capture blur in the same passes.
- **Revised:** 2026-12-30: a display list that meets no pane before it is recorded beneath them.
- **Revised:** 2026-12-30: panes a mask cuts are drawn beneath a segment too, and the quad of a pane applies the
  colour matrix that ends its filter.
- **Revised:** 2026-12-31: the runs of one capture share their passes whatever their filter, a pane of colour matrices
  alone has none, and the quad applies all the matrices that end a filter.
- **Related:** ADR-0115 (image source regions)

## Context

Every backdrop filter reads the attachment at its position in the ordered
command stream, so a later glass pane filters the content an earlier pane
painted, and each pane copies its own backdrop region. Toolbars and sidebars
built from several adjacent panes want the opposite: all panes sample the same
background, and the backdrop is read once. No widget exposed a backdrop filter
at all.

## Decision

`flui_layer::BackdropGroupKey` is an identity (an `Arc` compared by pointer):
clones are equal, separately created keys never are, and no label or counter
stands in for it. `BackdropFilterLayer`, `RenderBackdropFilter` and the
`PaintContext::with_backdrop_filter` scope carry an optional key.

The engine records the key on each backdrop operation. The frame lowering takes one ordered item
list at a time, for one attachment: the root surface or one offscreen layer. At the first operation
of a group that has a place in the attachment it plans every operation of the group in the list, and
there replay copies what they read from the attachment and filters it, before anything later draws
over it. Each operation then composites its part. The textures are stages of the frame graph
(ADR-0429), so a group never reads another surface's pixels. Ungrouped filters show what the live
attachment holds where they stand.

Operations that run one chain under one clip of the enclosing layers share one run of it over a box
that holds them both, wherever the box reads at most 131 072 pixels more than the two apart
(`record::backdrop_share`). A blur's texels are counted from the root's origin (ADR-0506 §3), so a
pane shows what a run of its own would give it, within the rounding of a texture coordinate. A page
of cards takes one run; a bar at the top and one at the bottom take one each. A run of its own keeps
whatever is not the same in every frame: a blur that mirrors its backdrop, whose rows past the frame
the device may cut short, one that repeats it, whose period is what the
frame reads, a program, which reads the box of its content, and a resample. So does a pane whose
shared frame a texture of the device would cut short.

Runs of one capture that lie too far apart to be one run, or whose filters are unlike, share their passes: each pass
writes a sheet with a tile for every run, as those of filtered pictures do (ADR-0429 §4,
`FrameGraphBuilder::runs_of_a_sheet`). Two bars and the page between them take the passes of one bar. What the runs copy is
held until the first of the passes, so as many share as copy no more texels together than the attachment has, and the
rest run their chains one after another as before.

The cost: every run of a group is filtered where its backdrop is captured, so the last texture of
each lives until its panes are drawn. Panes that share none, large and one over another, hold an
output each at once.

Rejected: one run over the whole group whatever its shape, which blurs the page between two bars;
and a snapshot of the attachment for the group, a copy of every pixel of it that each pane then
copied its part from again.

A pane is a quad of the segment recorded after it, drawn beneath its other draws in the same pass
(`SealedSegment::show_beneath`, called by the lowering), and not a pass of its own: a pass loads and
stores its whole attachment, which on a GPU that renders by tiles costs more than the pane. Its quad
is the pixels whose centres it holds, in either pass, so four samples cover it as one does. Panes a mask
cuts stand beneath too, each run of one mask in a draw of its own. The colour matrices that end the filter of
a pane mixed by `SrcOver`, and turn no transparent pixel into a visible one, are applied by the quad,
which reads each texel once, and not by passes before it. Matrices that are the whole filter are applied so even if they
colour transparency, since such a pane covers its shape and no more: its quad reads the copy. A pane keeps
a pass where it is mixed by another mode than `SrcOver`, the segment's table of clips
has no room for its shape, no segment follows it in its layer, or it ends a rect of a partial frame,
since the next rect is drawn in a pass that may hold none of its pixels. A pane that captures reads
what the panes before it drew, so those stay in passes before its copy.

Where nothing is drawn after two panes, the last of which captures nothing, recording seals an empty
segment behind them (`RecordTarget::close`), which draws them in one pass: at the end of a frame or of a damage rect, and
before an item that is no segment.

A later pane of a group reads nothing of what was drawn since the first one its clips leave a pixel,
which is the one that captures, so it may be drawn before any draw it shares no pixel with. Recording
leaves the open segment open where the pane meets none of its draws (`DrawSegment::is_apart_from`),
and a page of 24 cards with text on them is the panes and one segment, in one pass, where it was
24 segments and 48 passes. A mark that reaches under the next card seals the segment, and that card
covers it.

Panes in no group come to the same where they may (`FramePainter::join_an_earlier_pane`). A pane that follows others,
with one open segment on them, takes the backdrop the latest of them captured, where no pixel it reads was written
since: not by a pane from that one on, nor by a draw of the segment. It finds the same pixels there as on the live
attachment, so the group changes no image and needs no key: a bar at the top of a page and one at the bottom are one
copy point and one pass. What it reads is what its copy would hold (`Geometry::plan`), the reach of its kernel
included, so cards of glass closer to each other than that reach still read one another, and a page of them is one
pass only under a key. A pane looks back over 32 others at the most, and over nothing but panes: any other item
between them, a layer or a segment sealed for another reason, ends the walk. Two more places keep a pane to a copy of
its own. Under an image filter the layer may reach past the target, and what is drawn out there is not compared. In any
open layer the group the application gave another pane is not taken: a layer that composites nothing puts its panes
into the list around it, where that group may already have an older backdrop.

What lies between two panes need not part them. A display list that shares no pixel with what the panes before it read
or write, nor with a draw of the segment on them, looks the same beneath them, so it is recorded there, at the end of
the segment they stand on (`FramePainter::go_beneath`), and the next pane follows them directly: a feed of pictures
with a frosted button on each copies one page with every picture on it, where each button copied a page of its own.
The pixels of a list are its damage extent (ADR-0545 §3) and two more on each side, since a stroke thinner than a pixel is
drawn a pixel wide, its corners cut to reach no farther than that. A list keeps its place where its extent says too
little: under a map that turns, and in a layer that is filtered. So it does after a pane of a group the application gave,
since a later pane of the group shows the page without what was drawn after the first; where the blur of a pane reaches
it; and after more than 32 panes in a row, so that a long feed copies the page once for as many.

Rejected: a pass held open from one segment to the next, since a segment uploads its instances by
commands no pass may hold; and moving the draws of a later segment into an earlier one after
recording, which rebases every arena.

Content painted after the group's first filter is therefore not part of what
later grouped filters sample, including an earlier pane's own child: that is
the contract, not an artifact.

A partial frame keeps the capture where a full one makes it. The capture
belongs to the group's first member whose clips leave it a pixel. Damage that meets one member
takes the rect over every member's read footprint (ADR-0304 §6), so the
whole group lies in one rect of the region: the frame, and the one region
pass that redraws the group, replay every member that writes in a full frame,
and the first of them captures.

`flui-widgets` adds `BackdropFilter` (filter, blend mode, enabled, and
`grouped()`), and `BackdropGroup`, a stateful widget whose key lives in its
state, so rebuilding it keeps the identity and does not repaint its filters.
A grouped filter with no group above it reads the live backdrop.

## Verification

`grouped_backdrops_share_one_capture`, a row of the engine's
`layer_effects_capture_as_specified` GPU family, reads back an overlapping
pane that is tinted by the first pane's child when ungrouped or in different
groups, untinted in one group, and tinted again when the two members sit on
different surfaces. Both engine readbacks named
`a_backdrop_group_outside_the_damage_still_captures_at_its_first_member` (the
tree path and the version path) draw a partial frame whose damage meets only
the second member, with the first under the root, in its own node, and with
one pass per rect, and compare it with a full frame;
`a_backdrop_group_takes_one_rect_of_a_region_frame` plans two damaged
members as one rect;
`damage_under_one_backdrop_group_member_takes_every_member` pins the closure.
`a_pane_shows_what_it_shows_alone`, a row of the same family, holds nine panes of one group against
each alone, and `panes_of_a_group_share_a_run_where_that_costs_less` which of them share.
`panes_in_the_pass_of_a_segment_look_as_in_their_own` holds frames of panes in and out of groups, under
clips and in layers, against the same frames with a pass a pane, and
`a_page_of_cards_is_its_panes_and_one_segment` when a segment goes on past a pane, and
`panes_in_no_group_that_read_nothing_drawn_since_share_a_pass` when panes with no key are a group.
`panes_apart_blur_in_the_passes_of_one` counts the passes of bars.
`a_pane_in_no_group_shows_what_was_drawn_in_or_around_its_layer` holds the two places where such a pane keeps its copy.
`harness_backdrop_filter_carries_its_group_to_the_layer`
pins the render object, and
`backdrop_filters_in_one_group_share_a_stable_identity` pins the widgets,
including identity across a rebuild.
