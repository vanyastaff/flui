# ADR-0622: A viewport paints what it scrolls in a space that moves, so a scroll changes one layer

- **Status:** Implemented (2026-12-30)
- **Date:** 2026-12-30
- **Revised:** 2026-12-30: §5, what stays in the window while the rows scroll has a space of its own; it was painted again in each frame. 2027-01-01: §5, a raster side that scrolls the space by itself is told for how long the child stays, and a repaint boundary has the layer then
- **Related:** [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md) (§2, a clean
  child that stands where it stood is taken over without a walk; §4, a changed effect damages its scope once),
  [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  (§3, what a recording is kept by; §6, a viewport lays out at a whole device pixel of its offset),
  [ADR-0441](ADR-0441-a-viewport-is-a-repaint-boundary.md) (the content the space is a layer of),
  [ADR-0490](ADR-0490-a-paint-draws-the-subtrees-its-clips-show-and-measures-the-ones-they-hide.md) (the clips that
  hide a child, which are asked inside the space)
- **Sources:** Chrome for Developers,
  [Key data structures in RenderingNG](https://developer.chrome.com/docs/chromium/renderingng-data-structures)
  (a scroll is a 2D transform in the transform tree); WebRender `spatial_node.rs`, read in ADR-0425 §6

## Context and problem statement

A sliver is laid out from the scroll offset and puts its rows at the places they have in the window. So a scroll
moves every row in the content of the viewport, and nothing that follows a place holds: a row is walked and
recorded again, since its commands hold its origin, and a row in a repaint boundary is placed again in the scene,
which damages it at its old place and at its new one. What was drawn is the same.

In a window of 29 rows, each in a boundary, one frame of a scroll within a row took 803 000 instructions (release,
callgrind), 255 000 of them for applying the patch to the scene. Over the gallery's home page three quarters of
what a patch costs is damage, half of that the landing of each row in two places.

How does a scroll cost what it changes, with slivers, hit testing and semantics left as they are?

## Decision drivers

- A row that only moved is not painted, not recorded and not placed again, in a boundary or out of one.
- The scene stays a function of the render tree (ADR-0406), and the picture is the same to the pixel.
- A sliver, a pinned header and an application's own render object show the same without knowing of it.
- What a clip hides is still left out (ADR-0490).

## Considered options

1. The viewport paints its slivers in one space that holds the scroll.
2. Each row has a layer of its own that holds its place.
3. The scene takes an offset for each slot, and a scroll sends one operation that moves a range of them.
4. A sliver is laid out in the coordinates of its content, and the viewport alone knows the offset.

## Decision

Chosen option: 1, because one entry of the scene changes with a scroll, whatever stands under it, and it is
decided in the one place that knows the offset.

§1 **A node may paint in a space that has moved.** `PaintContext::in_moved_space(by, f)` records what `f` paints
under one transform layer that holds `by`, and less `by` in every place inside it: the node's own drawing, its
scopes, its children. Everything shows where it would without the space. What is below learns of it only where a
painter sets or reads the whole matrix of its canvas, which holds a place in the space. A row that a
scroll moves by what the space moves by has the same place in it before and after. A child that stands still in
the window, as a pinned header does, moves in the space, and §5 says how it keeps its recording.

A space that has not moved is no layer. The places in it are those of the space after it moves, so the first
frame of a scroll keeps the rows too.

§2 **Each viewport paints its children in one.** `RenderViewport`, `RenderShrinkWrappingViewport` and
`RenderSingleChildViewport` open the space inside their clip, moved by the scroll offset their last layout used.
The offset is taken modulo 8192 logical pixels. A place in the space grows with it, and what is recorded holds
places as `f32`, which are a thousandth of a pixel apart there. A scroll across that step paints the rows again
once.

§3 **The snap stays in layout.** ADR-0425 §6 has the viewport lay out at a whole device pixel, and the space holds
that offset. So the layer moves by whole device pixels and the engine replays every recording under it. An end of
the range is laid out as it is, and where that is a part of a pixel the rows are recorded for it, once, and their
edges meet the viewport's.

§4 **What the paint walk asks about a place, it asks in the space.** The clips around the space and the reach of
what is drawn in it are carried over its edge by the offset, both ways, so a clip hides what it hid. A stretch
(ADR-0304 §2) is taken over when

- its child stands where it stood within 2⁻²⁰ of a pixel. A row's place is the sum of an offset that grew and one
  that shrank by the same amount, and comes back within their rounding. The place compared with is the one the
  child was recorded at, so what is let through does not add up;
- the clips around it are the same within that distance, or show all of what it reached both then and now. The space moves under the
  clip, so the clip moves in the space with every scroll;
- it slots no boundary and no paint anchor is in force, or the space has not moved. A boundary's record says where
  its layer space begins, through which an anchor above it is read.

A boundary placed within the same distance of its place stays where the scene has it.

§5 **What a sliver keeps still in the window has a space of its own.** `PaintContext::paint_child_in_own_space`
paints one child at its place under a transform layer that holds the place, with none of it in the recordings. The
child stands at the origin of that space wherever it moves, so §4 takes it over, and a scroll changes one more
layer. It is taken over though it has no siblings, and what it slots is no reason to walk it while it stands still
in the window: the layer spaces around it add up to the same place, within the rounding of §4. A child that is a
repaint boundary is placed as before, since its slot is that layer already, but where the raster side scrolls the space
by itself ([ADR-0637](ADR-0637-a-run-of-a-scroll-states-the-way-ahead-of-it-and-the-raster-side-drives-it.md)): the layer then holds the place over the offsets its `StaysWithin` names.

The headers that pin or float paint their child so (`RenderPinnedHeaderSliver`, `RenderSliverFloatingHeader`,
`RenderSliverResizingHeader` and the persistent ones but the scrolling one), and so does a list its stuck row, while
that is away from its own place. A header asks for it whether it is at the edge or not, so nothing changes in the
scene where it comes to a stop. One that an edge of the window cuts is painted again, as a row is (§4).

### Consequences

- Good, because a scroll sends the scene one changed effect: the frame above takes 641 000 instructions for
  803 000, and applying the patch 97 000 for 255 000. A row out of a boundary keeps its recording as one in it.
- Good, because an application's sliver that scrolls gains it with no change.
- Good, because a header of 24 texts over a list costs a scroll nothing but its layer: four frames paint 15 nodes
  for 251 and take 1 541 000 instructions for 2 888 000.
- Bad, because an application's sliver that keeps something at the edge has to ask for the space of §5: with
  `paint_child` it shows the same, is painted in each frame of a scroll, and leaves the edge while a late UI thread
  lets the content go on (ADR-0637).
- Neutral, because a scroll by a whole window costs what it did: every row in it is new.
- Bad, because a row that slots a boundary beside its own drawing, or whose reach has no bound (something under a
  transform, a leader, an annotated region), is painted in each frame of a scroll, as before.
- Bad, because under a paint anchor (a skeleton's page) every row is painted in each frame of a scroll, as before.

### Confirmation

- `crates/flui-rendering/tests/moved_space.rs`: the picture, the clips, the boxes and coordinates and what an
  anchor reads are those without the space, over ten surroundings; which rows a scroll paints; a pinned child; a
  scroll by parts of a pixel; the placements of boundaries; a child in a space of its own, still and sliding.
- `harness_a_header_at_the_edge_is_painted_once_while_the_content_scrolls` and
  `harness_sticky_row_is_painted_once_while_the_rows_scroll`: §5 for each header and list, alone and in a group.
- `harness_viewport_holds_its_scroll_in_one_layer` (`crates/flui-objects/tests/render_object_harness.rs`): the
  layer of each viewport type in each direction, and the step at 8192.
- `perf_scrolling_a_list_within_a_row_places_none_of_its_rows_again` and
  `perf_scrolling_a_list_under_a_pinned_header_paints_none_of_the_header` (`crates/flui-widgets/tests/perf.rs`).

## Pros and cons of the options

### 1. One space for what a viewport scrolls

- Good, because Chromium and WebRender have the same shape, a scroll as one node of the transform tree, and it
  held for pages of any size.
- Good, because the damage of a changed effect is one join of what it holds and one landing in each version.
- Bad, because places in the space grow with the offset, and have to start over before they lose precision.

### 2. A layer for each row

- Good, because a row keeps its recording wherever it moves, a pinned header too.
- Bad, because a scroll changes as many entries as there are rows in view, and each is damaged in two places: the
  cost this record is about. A row in a boundary has that layer already, and the measured frame is of such rows.
  Of a header there are one or two in view, and §5 takes this option for them.

### 3. An operation that moves a range of slots

- Good, because the scene is told exactly what happened.
- Bad, because it serves boundaries alone, and a content that is changed by an operation is no longer the one its
  paint left, which is what a fresh paint is compared with.

### 4. Slivers in the coordinates of their content

- Good, because the places are exact and nothing has to be taken out of them.
- Bad, because it changes the sliver protocol: every sliver, a pinned header, hit testing, semantics and every
  application's sliver, for the places paint can take out by itself.

## More information

Revisit when a page shows many slivers at the edge at once, each with a layer that changes with the scroll.
