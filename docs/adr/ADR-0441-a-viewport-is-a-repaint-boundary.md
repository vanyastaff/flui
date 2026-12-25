# ADR-0441: A viewport is a repaint boundary

- **Status:** Implemented (2026-12-12)
- **Date:** 2026-12-12
- **Related:** [ADR-0490](ADR-0490-a-paint-draws-the-subtrees-its-clips-show-and-measures-the-ones-they-hide.md) (a paint
  leaves out what a clip hides, at one lookup per hidden child),
  [ADR-0253](ADR-0253-retained-paint-captures-hold-slots-for-nested-boundaries.md) (a repaint
  boundary keeps its slot), [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)
  (the retained scene a boundary's content lives in)
- **Sources:** `flutter/flutter@ae9b586f` (3.50.1)
  `packages/flutter/lib/src/rendering/viewport.dart:748-749` (`RenderViewportBase.isRepaintBoundary`
  is `true`, for `RenderViewport` and `RenderShrinkWrappingViewport` alike) and
  `packages/flutter/lib/src/widgets/single_child_scroll_view.dart:426-427`
  (`_RenderSingleChildViewport.isRepaintBoundary` is `true`)

## Context and problem statement

A repaint boundary that owes a paint walks every render object under it that is not under another
boundary. ADR-0490 bounds what that walk costs for a child a clip hides: one lookup, and the child is
left out. It does not bound how many such children the walk meets. `RenderViewport` and
`RenderShrinkWrappingViewport` were not boundaries, so a scroll view's content belonged to the
boundary above it, usually the window's root, and any change anywhere under that boundary walked
the scroll view's content again.

The dashboard shows it. Its sidebar and its scrolled table of orders share the root boundary, and
moving the mouse onto a sidebar item repaints the item's button. Under callgrind (release, the
measured window of `dashboard_hover_nav_{300,3000}`), that hover cost 2 804 645 instructions over 300
orders and 4 395 513 over 3 000. The difference was the paint of the table's column: one loop turn,
one child marker and one sealed run for each of 3 000 rows, about 590 instructions per row, for a
change that touched none of them. The work and heap counts were already equal (746 nodes painted and
418 allocations at every size), because ADR-0490 leaves the hidden rows out of the paint; what grew
was the walk that meets them, which only the instruction count sees.

Which render objects should hold their content apart from the boundary above them, so that a change
outside a scroll view costs nothing for what scrolls in it?

## Decision drivers

- A change outside a scroll view does not walk, compose or patch the scroll view's content, however
  many children it holds.
- A repaint of a scroll view's content stays in the scroll view's content.
- No application has to wrap its scroll views by hand for either.
- The scene stays a function of the render tree (ADR-0406): which nodes are boundaries is fixed by
  their types, not by which paints came before.

## Considered options

1. Every viewport is a repaint boundary.
2. Applications wrap a scroll view's content in a `RepaintBoundary` where they measure a need.
3. A clean child's chunks are reused without a walk (ADR-0490's option 6).
4. A `RepaintBoundary` inserted by `SingleChildScrollView` and the other scroll widgets.

## Decision

Chosen option: 1, because it removes the walk at the type that causes it, with no change for an
application and no new rule in the paint walk.

§1 `RenderViewport`, `RenderShrinkWrappingViewport` and `RenderSingleChildViewport` return
`true` from `RenderBox::is_repaint_boundary`. Each is a constant answer, as the paint walk and the
scheduler require (the boundary assertion of `enter_node`, issue #995).

§2 Nothing else changes in the walk. A viewport's content records into the viewport's own content
and slot (ADR-0253); the viewport's clip opens inside that content, so ADR-0490 leaves out the
slivers and rows the clip hides exactly as before. A repaint above the viewport places its slot and
does not descend.

### Consequences

- Good, because a sidebar hover over 3 000 orders costs what it costs over 300: 964 841 instructions
  against 963 253 under callgrind, from 4 395 513 against 2 804 645. Its other counts fall too: 216
  nodes painted where it painted 746, and 230 allocations where it made 418.
- Good, because a repaint inside a scroll view that changes no layout above it (a row's hover, a
  caret) repaints the viewport's content alone, where it repainted the window's.
- Good, because Flutter applications ported to FLUI find the boundaries where Flutter puts them.
- Bad, because every viewport is a scene node with retained content of its own: one more node and one
  more content per scroll view, and a page of nested scroll views (a column of carousels) pays one
  for each.
- Bad, because a change inside a scroll view still walks every child of the column it changes in
  (`dashboard_hover_row` over 3 000 rows): this record moves the walk's bound from the window to the
  scroll view, and ADR-0490's option 6 or a lazy list is what bounds it within one.
- Neutral, because a viewport's own clip and the scroll offset's transform stay inside its content,
  so the boundary changes no pixel.

### Confirmation

- `dashboard_flat::perf_scaling_hovering_a_navigation_item_costs_the_same_over_any_table`
  (`tests/perf/dashboard_flat.rs`) holds `dashboard_hover_nav_300` and `dashboard_hover_nav_3000`
  with `Baselines::hold_scaling`: equal work and heap counts, and in `perf.yml`'s `perf-gates`
  instructions within 5%.
- `harness_viewport_is_a_repaint_boundary` (`crates/flui-objects/tests/render_object_harness.rs`)
  pins §1 for each viewport.

## Pros and cons of the options

### 1. Every viewport is a repaint boundary

- Good, because the scroll view is where content grows past what is shown, so it is where a walk's
  cost grows past what changed.
- Good, because it needs no new trait item and no walk rule.
- Bad, because a viewport that holds a few rows and never scrolls pays for a scene node it does not
  need.

### 2. Applications wrap scroll views by hand

- Good, because a boundary is added only where one was measured to help.
- Bad, because the cost does not show where it is paid: the dashboard's sidebar hover grows with a
  table its author never connected to the hover, and every application has to find that again.

### 3. Reuse a clean child's chunks without a walk

- Good, because it would serve every clean subtree, under a clip or not, inside a boundary or above
  one.
- Bad, because no record decides it yet (ADR-0490 names what it needs), and its cost is larger: the
  hidden rows stay in the content, which the composer copies into each new content, so the patch
  still grows with the page.
- Neutral, because it does not exclude option 1, which bounds the walk before option 3 would shorten
  it.

### 4. A boundary inserted by the scroll widgets

- Good, because a render object written by hand under a viewport keeps today's behaviour.
- Bad, because only `SingleChildScrollView` has one box child to wrap: a `ListView`'s or a
  `CustomScrollView`'s children are slivers, which a box `RepaintBoundary` cannot hold, so each would
  need a sliver boundary of its own, where the viewport is the one type every scroll widget builds.

## More information

Revisit when ADR-0490's option 6 is decided: a clean child reused without a walk would let a
viewport that never scrolls drop its boundary without paying the walk.
