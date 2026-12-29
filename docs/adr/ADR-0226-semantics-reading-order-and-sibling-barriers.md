# ADR-0226: Semantics reading order and sibling barriers

- **Status:** Accepted (2026-10-17)
- **Date:** 2026-10-17
- **Superseded-by:** [ADR-0483](ADR-0483-an-unchanged-subtree-keeps-its-semantics-nodes-and-a-move-is-its-containers-transform.md) §2, for the
  full assembly a graft with a changed key or barrier falls back to only.
- **Superseded-by:** [ADR-0575](ADR-0575-tab-visits-the-controls-in-the-order-the-screen-is-read.md) for the order of siblings only: a rank among the children of one
  parent in place of a key among elements.
- **Revised:** 2026-12-22: a node with a rank, or whose barrier changed, is assembled with its siblings;
  no graft falls back to a full assembly.

## Context

Paint order, accessible reading order and action blocking express different
policies. A mask may hide previously presented content while leaving its own
controls accessible. A reading order changes traversal without changing
layout or stacking. Span labels change speech without changing shaped text.

## Decision

`SemanticsConfiguration` carries the preceding-sibling barrier as an assembly
directive. `Semantics::block_previous_siblings` authors it through the existing
annotation object; a second box proxy with identical layout is unnecessary.
Barriers remove preceding fragments in presentation order, cross transparent
render wrappers and stop at a formed semantics boundary. Descendant action
blocking and exclusion retain their separate contracts. Discarded callbacks
remain under the assembly operation's ADR-0127 retirement policy.

Custom-painter regions use the same directive in background/child/foreground
presentation order. A foreground region can cover the render child; a background
region leaves later child contributions available. Repainting reevaluates the
directive without requiring a widget rebuild.

After barrier resolution, the children of one parent stand by their reading rank and, at equal
ranks, in declaration order ([ADR-0575](ADR-0575-tab-visits-the-controls-in-the-order-the-screen-is-read.md) §1 to §3). A node whose rank or
barrier is not what it was is assembled together with its siblings
([ADR-0483](ADR-0483-an-unchanged-subtree-keeps-its-semantics-nodes-and-a-move-is-its-containers-transform.md) §2).

Spoken text uses each span's explicit semantics label instead of its own text,
then preserves the span's children. Empty overrides silence only that span's
own contribution. Label-only edits invalidate accessibility even when shaped
geometry is retained. Paint and text-selection offsets still use authored text.

## Evidence

The public widget rows
`rich_text_accessible_labels_follow_span_overrides_and_replacement`,
`reading_ranks_reorder_published_siblings_after_local_updates` and
`a_semantics_barrier_crosses_proxies_but_stops_at_its_boundary` exercise actual
publication and replacement. The barrier row also refuses a platform click on
covered content. Rendering's
`harness_custom_paint_region_barriers_follow_painter_placement_and_updates`
checks both painter placements and notifier-driven changes.
These are targeted contracts, not a claim of full native text navigation.
