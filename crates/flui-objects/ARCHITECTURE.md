# flui-objects Architecture

Per-crate ledger for the concrete `RenderBox` / `RenderSliver` catalog.
Decisions that span more than one module in this crate land
here. Module-level `//! # Mapping decisions` comments may repeat a local note
and should cite this file when the contract is shared.

Adopted incrementally: sections below cover the decisions this crate has
recorded so far.

---

## Module map

| Object | FLUI module | Notes |
|---|---|---|
| `RenderSliverFixedExtentList` | [`src/sliver/sliver_fixed_extent_list.rs`](src/sliver/sliver_fixed_extent_list.rs) | Index math over the band its demand states; see mapping decision below. |
| `RenderSliverGrid` | [`src/sliver/sliver_grid.rs`](src/sliver/sliver_grid.rs) | Delegate-windowed geometry + the same finite-domain scroll-window policy. |
| `RenderViewport` | [`src/sliver/viewport/viewport.rs`](src/sliver/viewport/viewport.rs) | `center`/`anchor` layout over the shared `ViewportCore` ([`src/sliver/viewport/core.rs`](src/sliver/viewport/core.rs)): child walk, paint, hit testing, clips. |
| `RenderShrinkWrappingViewport` | [`src/sliver/viewport/shrink_wrapping.rs`](src/sliver/viewport/shrink_wrapping.rs) | Main axis sized to its slivers, over the same `ViewportCore`. |
| `RenderSingleChildViewport` | [`src/sliver/viewport/single_child.rs`](src/sliver/viewport/single_child.rs) | One box, no slivers; takes that box's size within its constraints. All three viewports hold their offset and its relayout subscription as a `SubscribedOffset` ([`src/sliver/viewport/subscribed_offset.rs`](src/sliver/viewport/subscribed_offset.rs)). |

---

## Mapping decisions

### A toolbar row hides by the outcome of its layout

`RenderToolbarItems` measures every item and its overflow button each layout,
then shows the leading items that fit, with the button when some are left over:
the row's length is `leading_run`'s (`src/layout/leading_run.rs`), the rule a
`RenderWrap` with an indicator splits its last run by. Its expanded column holds
the button and the left-over items. Children it leaves out are laid out but not
painted, not hit-tested and not visited for semantics
(`visits_child_for_semantics`). An offstage child or a layout delegate cannot
hide a child by what layout decides; a `RenderWrap` with `max_runs` hides the
children after its last run the same way (next section). The row keeps its
first item even when that item and the button do not fit, laying it out again in
what the button leaves. A short room spreads the expanded column into more
columns, or into runs across the room when those are too wide, and the expanded
split holds back the collapsed button's width too, so every command stays
reachable. Each layout writes the row length to the
`ToolbarItemsSplit` it holds, so the widget above can offer the left-over items
another way after the frame. Harness row
`harness_toolbar_items_hide_what_does_not_fit_behind_the_button` checks the
split, both layouts, dry layout, intrinsics, paint, hits and semantics, and
`harness_toolbar_items_keep_every_command_reachable` the three cases above.

### A wrap stops after a number of runs

`RenderWrap` with `max_runs` lays every child out and keeps at most that many
runs. The children after the last run are hidden: not painted, not hit-tested,
not visited for semantics, and they keep the offset they had. With an indicator
(`with_indicator`, its last child) the last run kept is split again by
`leading_run`: the longest leading run that leaves room for the indicator and
the spacing before it, which may be empty. The indicator ends that run; with
nothing left over it is hidden and takes no part in the runs, and the main-axis
intrinsic sizes leave it out. A negative or non-finite spacing or run spacing is
taken as 0 (`layout/gap.rs`, the rule `RenderOverflowBar` follows for its gaps), so
no child overlaps another out of the extent its run is measured by and no offset
is non-finite.

The room held for the indicator is a reserve kept with its key: the
constraints, the direction, the spacing, `max_runs`, the number of children and
the main-axis sizes of the children the runs read, up to the first one past the
runs kept. The indicator's own size is not in the key, and a layout whose runs
leave nothing out keeps no reserve. Under one key the reserve is the wider of
the indicator now and the reserve kept. The widget tells the wrap the hidden
count it built the indicator with (`set_indicator_count`, which lays the wrap
out again when the count changes), and the wrap keeps instead the indicator's
size last measured for each count and holds the widest of the indicator now and
the other counts' sizes, so a replaced indicator gives up the old one's room as
each count is measured again; zero, the count before the first layout, keeps no
size. Either way an indicator whose size depends only on its count settles: the
room held widens from the first relabel on, so the hidden count steps back at most
once, then only grows, and at most to the number of children. An indicator that
resizes at one count (an animated label) moves only that count's size, and the
size a count held when the split moved past it keeps the split there, so the
split settles once the indicator does. A change of the key starts the reserve
again from the indicator's size.

What a layout shows is cleared when it starts and written once the walk accepts
its size, so a layout that fails or whose size is refused shows nothing. The
overflow answer, the reserve and the split (`WrapSplit`: the shown and the
hidden count) are written only by a layout whose runs read no stand-in. The
runs read the children up to the first one past the last run kept, and the
indicator, which the layout lays out right after that child; the hidden
children after it come last, and the stand-in report is read after each
child, so one of them that stays poisoned holds nothing back. A child the runs
read that stays poisoned keeps the split and the reserve of the last measured
layout and leaves the wrap clipping, while what the wrap shows follows each
layout, until the child recovers and the wrap lays out again. The split is
written first and runs its wake when either count changed, with no borrow of
the split held, before the wrap writes what it shows, the overflow answer and
the reserve, so a wake that panics fails the layout with the wrap showing
nothing and clipping, the split holding the new counts and the reserve of the
last measured layout; a change written while no wake is installed, or whose
wake panicked, is delivered by the next measured layout, which a wrap poisoned
by the panic gets once it or a node below it is marked. `Wrap::overflow_indicator` makes the widget stateful: its state installs
the wake in `create_state`, the wake schedules a post-frame callback that
rebuilds the wrap, and the rebuild labels the indicator with the new count, one
frame after the layout, and builds the hidden children under `ExcludeFocus` and
a disabled `TickerMode`. A dry layout and a dry baseline read the reserve kept,
so they make the layout's choice, except in a pass where a child of the layout
reads a stand-in, which no dry query sees. The rows of
`tests/harness/wrap_overflow.rs`, the shared row
`harness_wrap_that_stops_hits_and_publishes_a_child_only_where_it_paints` and
the widget tests of `crates/flui-widgets/tests/wrap_overflow.rs` hold this.

### Cross-axis sliver tracks preserve the scrolling protocol

Content and positively weighted flexible tracks use a dedicated parent-data
type; committed offsets stay in the render tree. Limits refuse nonfinite and
negative values before mutation. Layout stages physical positions, propagates
scroll corrections and withholds dimensions when those positions cannot be
represented. [ADR-0228](../../docs/adr/ADR-0228-cross-axis-sliver-tracks.md)
records allocation, composition and recovery. Its public render and mounted
widget rows cover both axes, reversed placement, weight updates and accessible
child bounds.

### Sliver annotations keep their original layout protocol

`RenderSliverSemanticsAnnotations` forwards its child's committed sliver geometry
and hit coordinates. It contributes the same `SemanticsConfiguration` as box
annotations and can exclude descendant accessibility independently of paint or
layout. The public consumer is `SliverSemantics`; no Box adapter or extra
viewport is introduced. Harness row
`harness_sliver_semantics_annotations_preserves_geometry_paint_and_hits` and
widget row `sliver_annotations_update_and_exclude_without_adapting_geometry`
check geometry, publication, exclusion and retained identity.

### Spoken span labels preserve rendered text and child content

`RenderParagraph` uses each span's semantics label in place of that span's own
spoken text, retaining its children in declarative order. An empty override
silences only the owning span. Label-only replacement invalidates semantics even
when the painter keeps its existing glyph layout. The mounted widget row
`rich_text_accessible_labels_follow_span_overrides_and_replacement` checks
published labels, nested overrides, empty labels, replacement identity and
unchanged text geometry.

A placeholder speaks nothing. What the child at it reads is the child's own node, read where the
placeholder stands (below), and a paragraph whose spans hold a measured one publishes its text in
regions rather than as one label, also at a width whose ellipsis hides the child, so a resize
retires no node.

### A paragraph shows the children its layout has room for

The n-th measured `PlaceholderSpan` of the spans is the box of the n-th child (ADR-0452 §2, §5).
Layout measures each child once under the paragraph's own width, breaks the lines around the sizes
and places the children where the painter answers their boxes are; intrinsics and the dry layout ask
the children the same way without laying them out. `InlineParts` (`src/shown.rs`) records which of
them have a place. Paint, the hit test and the semantics visit read it, so a child that `max_lines`
or an ellipsis takes is in none of the three, and the ones after it are untouched. A count of
children other than that of the placeholders fails the layout with both numbers, and a layout that
fails shows no child.

**Read among the text.** The text is cut after each measured placeholder's character, and each piece
is a region of `SemanticsRegions::among_children` read before the child whose character it ends with.
Every region of a paragraph is in that list, with children or without, so the first child a text
gains moves no node before it to another identity. The highlight of a selection is painted once more
over a selected child, which would cover the one behind the glyphs.

One answer (`RenderParagraph::reading`) says whether the paragraph is read as nothing, as a label or by
regions, and its configuration, its regions and its runs go by it. One that routes a link is read by
regions also where it says nothing (`harness_paragraph_reads_a_routed_link_that_says_nothing`).

**Several languages.** Where part of a text is in another language than the rest, a paragraph read as a
label gives that label in parts too (`SemanticsRegions::label_parts`), and the assembly reads the parts
where the paragraph has a node and the label where another node takes its words (ADR-0590 §2). One
read by regions, for its links or its children, or because it is selectable, is cut at each change of
language as well. `SpanRuns` holds the language of each run and `Cuts` says where it is cut.

A selectable paragraph whose words every span silences publishes no runs, and its children are read
(`harness_paragraph_reads_the_children_of_a_silenced_text`). The box clips the children where it
clips the text, so `set_overflow` asks for semantics again when there are any
(`harness_paragraph_reads_its_children_by_the_box_that_clips_them`).

**Tests:** `harness/inline_children.rs`, and in `flui-widgets` `inline_content.rs`.

### A field shows a child at each of its placeholders and scrolls it with the text

`RenderEditable` is given its text with the byte offset of each placeholder's U+FFFC in it
(`set_text`), and the n-th child stands at the n-th (ADR-0452 §5). It measures, places and records its
children by the functions a paragraph does (`text/inline_children.rs`, `InlineParts`), each aligned to
the baseline of the words, and no wider than its lines or, on the one line that does not break, than
the field. A caret, a selection and a deletion count a child as the one character it stands for.

A child's offset is its place in the laid-out text. The position of the field is moved between two
layouts by what shares it, the scrollable of a field of many lines or the focus on a child, which
repaints and lays nothing out, so paint, the hit test and `apply_paint_transform` take the scroll off
when they read the place. The field answers its own box as the clip of each child, so one scrolled out
of it is neither hit nor read, and paint leaves it out. The highlight of a selected child is painted
over it, as in a paragraph.

Offsets that name no placeholder's character place no child, and the layout then fails by the count.

**Tests:** `harness/editable_inline_children.rs`, the shared row of `harness/shown.rs`, and in
`flui-widgets` `field_chips.rs`.

### A paragraph's links are parts of its hit and nodes of their own

A paragraph keeps its links and its selection in one `Interaction`, made by the first setter
that gives it one, since most text has neither.

A span's link and cursor cover its children unless a child sets its own.
`RenderParagraph` cuts its text into runs where either changes and answers a
pointer from the layout it committed, so it follows the text scale (ADR-0183):
`TextPainter::position_for_offset` names the run, and the run answers only
when one of its glyph boxes holds the position. Over a link with a
`TextLinkRoute` the hit routes to the link's pointer target and asks for the
span's cursor or a pointing hand; over a span with a cursor it asks for that
cursor. A link without a route is plain text: no target, no default cursor, no
link node, because nothing could run it.

With a routed link the paragraph stops labelling itself with its whole text. It
is a semantics boundary with explicit child nodes, and its regions publish, in
reading order, one `Link` node per link (with a `Click` action through the
route) and one node per stretch of text between links, each bounded by the
union of its glyph boxes, so nothing is read twice. A stretch that `max_lines`
cut publishes nothing. One an ellipsis stands for has the ellipsis for its box, and
a link with no glyph that is shown, behind an ellipsis or past the edge of a
paragraph that clips, is read as text in the node it had (ADR-0503 §5). Link nodes are
focusable, focused while their link holds the primary focus
(`set_link_focus`), and take a `Focus` action through the route; with a
visible focus the paragraph paints the `FocusRingStyle` bands just outside
each of the link's glyph boxes. A link's node is keyed by its route's
`TextLinkKey`, which the router keeps for a link across rebuilds, so
assistive technology keeps its place when links before it come and go; a
link that encloses another is cut in two by it, and the later part is counted
in a key space of its own. After each layout that changes it, the paragraph
tells its `ShownLinksListener` which links have a glyph that is shown, so a link
`max_lines`, an ellipsis or the edge of the box hides can stop taking focus;
`set_text` asks for a layout when
the links change, even where the glyphs do not, since the listener is told by
a link's place in the text. A link whose children all set their own links covers no content
(`TextSpan::link_covers_content`): it is no link at all, neither numbered nor
routed. A link that holds only a placeholder is one: it is tapped, hovered, focused and ringed over
the placeholder's box, except where the child there takes the tap, and is named by its span's label.
Placeholders cut a link too. While a part of it with words shows, the parts with words are the links
to read (`harness_paragraph_reads_a_link_by_its_words`); where every such part is cut, each part
that shows is one, so an avatar whose name does not fit is still a link
(`harness_paragraph_reads_the_widget_of_a_link_whose_words_are_cut`). A textless span's semantics label has no glyphs of its own, so its
node is bounded by the paragraph and still read in its place. The widget rows
`a_tap_on_a_link_reaches_on_link_at_the_current_text_scale`,
`a_link_shows_a_pointing_hand_and_a_span_its_own_cursor` and
`a_handled_link_is_a_link_node_assistive_technology_clicks` check taps, cursors
and link nodes at a non-1.0 text scale.

### Stack intrinsic sizing uses only non-positioned content

Positioned overlays do not contribute to Stack's allocated size, so they do not
contribute to its intrinsic dimensions either. Querying their size would let an
IntrinsicWidth/IntrinsicHeight wrapper enlarge the container from overlay content
that ordinary layout excludes. The existing child parent-data query identifies
these children without a second positioning cache. IndexedStack installs ordinary
BoxParentData and continues to size from all children.
`harness_stack_intrinsic_sizing_ignores_positioned_overlays` observes real intrinsic
wrapper layout plus all four queries for edge-positioned, explicitly sized and
ordinary children at finite and unbounded cross-axis inputs.

### Fill-viewport geometry does not own a separate reveal policy

FillViewport eagerly lays out its attached children at viewport-fraction extents.
Its former implicit-scrolling flag had no behavioral consumer and is removed.
Registered semantics ancestry controls descendant reveal under ADR-0168/ADR-0225,
including materialized children beyond a cache window. The widget cases
`show_on_screen_reveals_offscreen_targets_on_both_axes_and_reverse` and
`show_on_screen_walks_nested_axes_and_replacement_uses_current_geometry` observe
that contract through real scroll owners.

### Animation and viewport subscriptions end with their render owner

Animation samplers, opacity, transforms, animated size, placement tracks and
floating headers own cancellation independently of the widget's animation run.
Detaching or dropping a render object removes its listener without stopping or
disposing that run. Callback-capable owned registrations preserve each sampler's
generation checks and pending delivery; they do not replace sampling with a
plain invalidation callback. Opacity must cancel even when its own callback holds
the proxy strongly. `harness_animated_opacity_owner_release_releases_its_animation_parent`
observes both box and sliver parent lifetime through a mounted public tree.
The private sampler test
`owner_release_retires_samples_even_while_the_proxy_survives` observes cached-value
retirement with an independently retained proxy, a seam unavailable through the
concrete catalog's closed value types.

Viewport offsets cancel by callback identity rather than `ListenerId`. Their
private registration stores a cancellation function selected for the offset type;
owner destruction can therefore cancel without adding a public generic bound or
another shared owner of the offset. Callback activity is revoked before invoking
user cancellation. A replacement commits its offset first, then independently
cancels, subscribes and retires outgoing ownership through `FirstPanic`.
Since callback identity is available before registration, even an unacknowledged
registration can attempt cancellation. After a failure, outgoing ownership is
destroyed under the same `FirstPanic` containment (ADR-0281 §3).
`harness_viewport_owner_release_cancels_offset_callbacks`,
`harness_viewport_subscribes_while_it_is_bound`,
`harness_viewport_reports_what_its_offset_raises` and
`harness_viewport_replacement_finishes_subscription_migration_after_failure`
cover the three viewport types, competing failures, stale callbacks and recovery.

### A viewport lays out at a whole device pixel of its offset

Every viewport reads its offset through `ScrollRange::layout_pixels`
(`src/sliver/viewport/core.rs`, ADR-0425 §6): content moves by whole device
pixels, so a row keeps its device height and the engine replays its recording,
while the offset, its metrics and the physics stay exact. An end of the range is
laid out as it is, so the last row meets the viewport's end. A row's place on
screen and the exact offset differ by up to half a device pixel, which a reveal
does not count in yet ([gaps](../../docs/gaps.md)).
`harness_viewport_lays_out_at_a_whole_device_pixel_of_its_offset` covers the
three viewport types at four ratios.

### A viewport is a repaint boundary

`RenderViewport`, `RenderShrinkWrappingViewport` and `RenderSingleChildViewport`
answer `true` from `is_repaint_boundary`, as Flutter's viewports do (ADR-0441). A
scroll view's content records apart from the boundary above it, so a repaint above
the viewport places its slot without walking the rows the clip hides, and a
repaint inside it stays in its content. `harness_viewport_is_a_repaint_boundary`
checks each type and that a sibling's repaint paints as many nodes over 400 rows
as over 4.

### A viewport over one box takes the box's size

A sliver is told its cross extent before it lays out, so a viewport of slivers
needs a bounded cross axis, and `RenderViewport`, which fills its main axis, a
bounded main one: under an unbounded axis it refuses the layout with
`InvalidGeometry`. A list's row is unbounded along the list, and so is a child of
a column, so a scroll view built over a sliver viewport could be neither without a
box of a fixed size around it.

`RenderSingleChildViewport` lays its one box out unbounded along the scroll axis,
under its own constraints across it, and takes the size that comes back within
its constraints on both axes. The rule is one for every constraint, so a scroll
view does not change its size by jumping from filling to fitting when an axis
becomes unbounded, and an axis with no bound has nothing to scroll along it.
Flutter 3.50.1's `_RenderSingleChildViewport` sizes itself the same way.
Two answers are FLUI's own. The intrinsic extent across the scroll axis is
asked of the child with no extent along it, since layout gives the child none.
What its semantics keep past the edge is the cache extent of a sliver viewport.

It answers no baseline: the child's moves with the scroll, and a parent that
aligns by it would move with it. `harness_single_child_viewport_*` pin the size
under each kind of constraint, the placement in the four directions, the clip and
the predictions, and `a_scroll_view_is_an_item_of_each_scrolling_host` the scroll
view as an item of the measured, fixed-extent and varied-extent lists, a grid and
a column.

### Delegate subscriptions own cancellation and revoke callbacks before callouts

CustomPaint and Flow retain the actual listenable and registration ID. Cleanup
does not call the delegate's source getter again. Each registration revokes its
relay before invoking cancellation, so a source that panics before removing the
callback cannot wake the current presentation through an outgoing registration.
RAII also cancels registrations on owner release. CustomPaint moves both
subscriptions and both painter owners out before exceptional destruction, so
an earlier cancellation or capture failure cannot strand the healthy tail.

Comparisons run before replacement admission. A failed comparison preserves the
old presentation and retires rejected ownership through `FirstPanic`. Once
replacement commits, cancellation, new registration and outgoing retirement
are separate contained operations. If one fails, the committed update is
admitted through the invalidation handle before the first failure resumes:
an unwinding setter cannot return its impact to the normal caller.

Healthy ownership is destroyed normally; after a failure it is destroyed under
the operation's containment
([ADR-0281](../../docs/adr/ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md)
§3). A source that
registers then panics without returning an ID supplies no cancellation
capability; its relay is revoked and ownership retained. An upstream
cancellation that panics likewise cannot prove removal, although the relay is
already inert. These boundaries cannot rescue a user-owned aggregate that
double-panics internally before returning to the framework.

Public harness rows
`harness_custom_paint_detach_finishes_both_subscriptions_after_failure`,
`harness_custom_paint_owner_release_removes_external_subscriptions`,
`harness_custom_paint_failed_replacement_commits_new_painter_and_revokes_old_relay`,
`harness_custom_paint_comparison_failure_keeps_the_old_presentation`,
`harness_custom_paint_failed_subscription_is_inert_and_can_be_replaced`,
`harness_custom_paint_owner_release_preserves_first_retirement_failure`,
`harness_custom_paint_old_painter_retirement_cannot_erase_the_replacement` and
`harness_flow_subscription_migration_and_owner_release_finish_after_failure`
pin initial, single-failure, competing-failure and subsequent-operation paths.

### Flow accessibility follows presentation without owning another geometry cache

Flow's pure replay selects presented children and supplies their transforms;
hit testing reads the record of the last paint instead (ADR-0224's amendment,
`harness_flow_hits_where_it_painted_until_it_repaints`).
`FlowPaintingContext::paint_child_with_opacity` records continuous group opacity
through the ordinary fragment recorder. Its zero-opacity call occupies the slot
but omits presentation, input and accessibility; partial opacity keeps child
geometry and actions. `harness_flow_child_opacity_reaches_compositing_and_input`
checks inline and repaint-boundary children. The mounted widget row
`flow_repaint_and_delegate_replacement_update_accessible_children` also pins
notifier-driven transparent/partial/opaque transitions.
The pipeline passes committed size to the semantics child-selection hook.
Its clip bounds accessible geometry, and repaint notifications admit both paint
and semantics work together. Logical reading order stays declarative even when
the delegate reverses paint order. [ADR-0224](../../docs/adr/ADR-0224-geometry-aware-semantics-child-selection.md)
records the protocol and alternatives. The public rows
`harness_flow_accessible_bounds_follow_clip_without_layout` and
`harness_flow_only_announces_presented_children_after_repaint_and_replacement`
pin bounds, visibility, actions, replacement and reading order.

### Flex resolves both physical axes before positioning

Text direction controls the horizontal axis, and `VerticalDirection` controls
the vertical axis, independently of which is the main axis. Reversing direction
preserves declarative child identity and baseline selection. Live and dry
baseline use the same positioned-child calculation.
`harness_flex_vertical_direction_positions_and_reports_baselines` covers both
axes and RTL, while `vertical_direction_updates_mounted_flex_children` covers
the widget configuration path and updates without remounting.

### A flex searches its children's rects when they stay in their sizes

`RenderFlex::hit_test` calls `hit_test_children_in_sequence` along its main axis when its spacing
is not negative: `compute_child_offsets` clamps the free space, so alignment only adds space
between children, and each child starts after the one before it in index order or, for `Rtl` or
`Up`, in reverse. With negative spacing the children overlap, and it tests them from the last, as
before; NaN spacing fails the comparison and scans the same way. The search runs only while every
child declares `RenderBox::HIT_TEST_STAYS_IN_SIZE`
([ADR-0440](../../docs/adr/ADR-0440-a-parent-whose-children-stay-in-their-sizes-finds-the-hit-child-by-searching-their-laid-out-rects.md)).
A box whose `hit_test` misses outside its size before anything else, and that has no hit-test
transform and no expanded hit area, declares it; `each_box_says_whether_it_is_hit_outside_its_size`
(`tests/harness/flex_hit.rs`) holds the catalog to that and lists the boxes that are hit outside
their size on purpose or test their child first (`RenderTransform`, `RenderHitSlop`, a follower,
`RenderContainer`, which may hold a transform). Those must not declare it.
`RenderTable::hit_test` binary-searches its `row_tops` and calls
`try_hit_test_children_in_sequence` on each candidate row's horizontal range while every cell
stayed inside its row interval, falling back to scanning otherwise. `RenderWrap::hit_test` tests
any shown overflow indicator first, then binary-searches its committed cross-axis run intervals
and calls `try_hit_test_children_in_sequence` on each candidate run's leading children along its
main axis. `RenderGrid::hit_test` binary-searches its committed row intervals and calls
`try_hit_test_children_in_sequence` on each candidate row's horizontal range when every child has
a single-row span, stays inside its cell, and appears in row-major order, falling back to scanning
otherwise. The slivers still test every child. The rows of
[`tests/harness/flex_hit.rs`](tests/harness/flex_hit.rs) compare the search with a scan on both
axes and directions, all six main and three cross alignments, two spacings, whole and fractional
sizes, tables, wraps, grids and children overflowing the flex, and pin the fallbacks.

### An overflow bar decides its form once, and its intrinsic heights estimate it

`RenderOverflowBar` lays each child out once under its constraints loosened, so no child is
wider than the bar may be, and takes a row when the children and their spacing fit the maximum
width, else a column as wide as that maximum. Flutter 3.50.1 keeps its counterpart private;
FLUI exports it because `flui-widgets` cannot reach a private type of another crate. Its
children carry `BoxParentData`, so a flex child under it meets the parent-data diagnostic of
`flui-view` in its first build. Like Flutter's, it does not clip: a column taller than a
bounded height paints below the bar, and hit testing stops at the bar's own size. Where it
differs from Flutter's `_RenderOverflowBar`, on purpose:

- **The fit has a tolerance.** A row fits when it is no wider than the maximum width within
  `PRECISION_ERROR_TOLERANCE`, so a sum of widths that rounds a hair over the width it was
  measured to fill stays a row; Flutter compares with a strict `>`. A fitting row up to that
  tolerance wider than the bar leaves a negative free width, which `End`, `Center` and the
  spread alignments share out as given.
- **The intrinsic heights decide the form by the children's maximum intrinsic widths**, each
  bounded by the queried width as the loosened constraints bound it; Flutter decides by the
  minimum intrinsic widths, which answers a row's height for a bar that lays out as a column.
  An intrinsics query cannot ask a child for its dry layout, so this is an estimate: it is the
  layout's form wherever each child takes that bounded width, and differs where a child takes
  another, as a line of words that breaks narrower than its maximum intrinsic width does (the
  layout's row, the intrinsics' column). The dry layout and the dry baseline measure the
  children as a layout does and take its form.
- **The minimum intrinsic width is the widest child's**, as `RenderWrap`'s is, so the bar
  leaves each child room for its own minimum in either form; Flutter sums the children and
  their spacing, which is the maximum here.
- **Spread alignments keep the spacing.** `SpaceBetween`, `SpaceAround` and `SpaceEvenly` share
  out the width left after the spacing, so no gap is narrower than the spacing, except in a
  row the tolerance lets be wider than the bar, whose gaps share out that excess; Flutter uses
  the spacing only to decide the fit.
- **An aligned row under an unbounded width keeps its own width** rather than an infinite one.
- **A negative or non-finite gap is taken as 0**, in both forms and every build profile, so no
  two children overlap and no non-finite offset is published; Flutter uses the value as given.
- **The baseline is its layout's, dry or not.** Both report the highest child baseline where the
  child is placed, as Flutter's actual baseline does, and leave a non-finite one out. Flutter's
  dry baseline takes, in a column, the first child from the top that has one, which differs
  when a baseline lies outside its child's box, and, in a row, offsets a child shorter than an
  earlier one by the whole difference instead of the half its layout centres it by. A bar that
  is a relayout boundary and moves its baseline at an unchanged size lays out the parent that
  read the old one, since that read is a layout dependency
  ([ADR-0433](../../docs/adr/ADR-0433-a-live-baseline-read-is-a-layout-dependency-of-its-reader.md)).

The `harness_overflow_bar_*` rows of `family_overflow_bar` pin each of these: the form, the
tolerance, the clamp and a single child
(`harness_overflow_bar_wraps_to_a_column_when_its_row_does_not_fit`,
`harness_overflow_bar_mirrors_its_row_in_rtl`), the intrinsics and the breaking child
(`harness_overflow_bar_intrinsic_heights_decide_by_intrinsic_widths`), the column's order
(`harness_overflow_bar_orders_its_column_by_direction`), the baseline
(`harness_overflow_bar_reports_its_highest_baseline`,
`harness_overflow_bar_reports_no_baseline_after_a_layout_that_fails`), an update that relays
out only when the configuration changes and drops the recorded baselines
(`harness_overflow_bar_relays_out_only_for_a_changed_configuration`) and the inspector's fields
(`harness_overflow_bar_describes_its_configuration`);
`an_expanded_child_of_an_overflow_bar_is_refused` pins the refusal.

### A first-that-fits layout lays each alternative out once and skips the rest

`RenderFirstThatFits` probes its alternatives in order under its constraints loosened, with the
maximum lifted on the axes `FitAxes` names, and shows the first whose size there is within the
maximum it was given, at that size: the probe is the layout, never followed by a second one under
other constraints. The last alternative is never probed; when nothing earlier fits it is laid out
once under the incoming constraints. One set of constraints per child per pass is what lets a
`LayoutBuilder` in an alternative settle: two would rebuild it twice a pass and change its
constraints on every pass of the frame. A probe would be cheaper as a dry layout and cannot be
one, since `RenderLayoutBuilder` answers a dry layout with zero. The alternatives after the
choice are not laid out at all. The pipeline accepts a mounted child its parent skips: one that
needs layout marks its parent, which skips it again, and keeps its flag; a queued entry whose
parent did not lay it out and that has no cached constraints is dropped from the batch
(`flush_layout`, `crates/flui-rendering/src/pipeline/owner/layout.rs`); one that is a relayout
boundary is laid out alone under the constraints it last had; and paint, hit testing and the
semantics walk pass over a child whose placement stamp is not the parent's current layout
(`RenderState::was_placed_by`). A child never laid out has no stamp and reads as placed, so the
object's paint, hit test and semantics visit read its own record, as `RenderTheater` does for
its offstage entries.

A refused size ends the probing. An alternative that fills what it is given has no finite size
once a maximum is lifted, and the walk refuses a non-finite size as a failure and hands the
parent a zero stand-in, which would fit. The context answers only whether some layout of the
pass was degraded (`descendant_layout_degraded`), so after a probe that degraded it no later
probe can be told from a stand-in: the layout shows the last alternative, and its dry layout does
the same at a dry size the walk would refuse (not finite, or outside the probe constraints). A
probe served from a cache that a degraded pass built counts as degraded too. An alternative
that recovers below a relayout boundary is probed again in the frame it recovers in: the pipeline
lays out every degraded node above a recovered relayout root, the object included.
A dry layout sees no failure, poison or degraded cache, so the dry choice and the layout's are
the same only while no alternative the layout lays out is degraded. SwiftUI's `ViewThatFits` compares each alternative's
ideal size on the constrained axes with the proposed size, and the ideal size of a flexible view
is not the size it then takes; here the probe's size is the size shown, so an alternative that
fills never fits and belongs last.

The shown child and its baselines are one record, cleared when a layout starts and written when
it returns a size the walk accepts, so a layout that fails or is refused shows nothing until one
succeeds. Paint, hit testing, `visits_child_for_semantics` and the actual baseline read it. A
pass in which a probe fails commits the last alternative; while the direct probe child itself has
open retriable failures the walk keeps the object unsettled (`RenderFlags::LAYOUT_UNSETTLED`), so
paint, hit testing and semantics all skip it until the probe poisons or recovers, whereas a
deeper failure contained by a wrapper probe leaves the wrapper unsettled while this object settles
on and paints the last alternative.
The intrinsic sizes are the first alternative's. `harness_first_that_fits_*` in
`tests/harness/first_that_fits.rs` and the shared row
`harness_first_that_fits_hits_and_publishes_a_child_only_where_it_paints` pin each rule, and
`a_layout_builder_in_an_alternative_builds_once_per_pass_and_settles` in `flui-widgets` the
builder's.

### A grid's parent data is defined beside the grid

`GridParentData` is the first parent-data type defined outside `flui-rendering`: `ParentData` is
a public trait whose copy is the type's `Clone`, `RenderBox::ParentData` is any such type with a
`Default`, and the layout walk stores a child's offset apart from its parent data
(`position_child`), so the type holds only what the `GridCell` view writes and the view replaces
it whole. The harness seeds only the types of `flui-rendering` at mount (`ParentDataSeed`), so the
rows of `tests/harness/grid.rs` write it through `PipelineOwner::update_parent_data` after mount,
as the view does
([gaps](../../docs/gaps.md#the-render-object-harness-seeds-no-parent-data-type-defined-outside-flui-rendering)).
`RenderGrid` sizes its columns and then its rows with `tracks::resolve`, the resolver
`RenderTable`'s columns use, and the gap between tracks is a parameter of that resolver, zero for
the table. Placement, the sharing of a spanning child's excess and the errors are in the module
documentation of `src/layout/grid.rs`; `harness_grid_*` pins each rule.

### Custom-painted accessibility follows paint traversal order

`RenderCustomPaint` supplies background regions, real child semantics, then
foreground regions. The two painter lists have independent key namespaces;
their regions use the normal ancestor merge, exclusion, blocking and geometry
rules rather than a single host annotation. [ADR-0223](../../docs/adr/ADR-0223-authored-semantics-regions.md)
records identity ownership and failure behavior.
Painter repaint notifications refresh regions as well as recorded paint;
`harness_custom_paint_repaint_refreshes_region_geometry_identity_and_actions`
checks both painter roles, retained identities, current actions and removal.
`harness_custom_paint_semantic_regions_keep_order_geometry_identity_and_actions`
and `harness_custom_paint_regions_obey_merge_exclude_and_action_blocking`
observe the actual assembly and action-resolution paths.

### Baseline selection follows the object's layout policy

Sizing and positioning wrappers forward through the pipeline's committed
child edges. Stack selects the highest natural line across both aligned and
positioned children using the same child-offset helper for live and dry
queries; `harness_stack_baselines_include_positioned_and_aligned_children`
checks both paths and subsequent loss of every natural line.
Wrap selects the highest positioned child baseline, sharing
`visit_offsets` between committed positioning and dry-baseline queries;
Theater considers only onstage children and clears its recorded lines when
none remain. LayoutBuilder's live forwarding does not enable speculative dry
layout. [ADR-0433](../../docs/adr/ADR-0433-a-live-baseline-read-is-a-layout-dependency-of-its-reader.md) records
the shared contract and FLUI's explicit authored-line policy for Baseline.
`harness_wrap_reports_its_highest_positioned_baseline`,
`harness_theater_baselines_follow_only_onstage_children` and
`harness_offstage_and_layout_builder_forward_live_baselines` observe these
rules through a real baseline-positioning parent.

### Floating-header snap subscriptions follow the attached controller

The floating state (`sliver/floating_header_state.rs`: the effective scroll offset, the snap
animation and its controller subscription) is one private type that the two floating persistent
headers and `RenderSliverFloatingHeader` each hold. It retains the current invalidation handle
while attached, and detach withdraws the handle before removing the current listener; the
widget continues to own cancellation and controller retirement. A floating persistent header
can have its snap controller replaced or withdrawn: the outgoing value subscription is removed
and the replacement installed outside controller borrows.
`harness_swapping_the_snap_controller_moves_the_layout_listener` tests initial absence,
replacement, withdrawal and detach through complete render frames for both floating and
floating-pinned headers; the frame's layout telemetry distinguishes callbacks from an outgoing
controller from the new controller. `RenderSliverFloatingHeader` takes its controller once, in
`new`, and has no setter for it: `harness_floating_header_snaps_open_when_released_past_half`
tests that an attached one asks for layout when its controller moves, that a removed one asks
for none, and that one without a controller never snaps.

### Hidden layout retention does not imply accessibility retention

Static box and sliver opacity omit child semantics at exactly zero opacity,
unless `always_include_semantics` is set, which keeps them at any opacity. A
change of the flag republishes semantics only when the visit changes
(`harness_static_opacity_changes_report_their_exact_impact`).
Nonzero opacity retains accessibility even
when raster alpha rounds toward zero. Box opacity retains its independent
pointer hit-testing contract. `RenderOffstage`, in either tree, excludes the whole
hidden subtree and its input regions while retaining child layout. The assembled-tree and stale
action contracts are pinned by
`harness_static_opacity_visibility_controls_semantics_and_actions` and
`harness_sliver_offstage_removes_hidden_semantics_and_stale_actions`, the regions by
`harness_offstage_reports_no_input_region`.

`RenderVisibility` lays its child out even when hidden. Its child participates
in semantics only when visible or explicitly retained with `maintain_semantics`.
This uses the `visits` hook of its configuration, independently of paint and
hit testing. A visibility change requests paint and, unless semantics is
retained, a semantics update. Changing retention while hidden requests only
semantics; changing it while visible changes no current presentation.

`harness_visibility_keeps_child_geometry_while_hidden` pins layout retention,
and `harness_visibility_reports_effective_semantics_changes` pins public update
impacts. The widgets' `retained_visibility_hides_child_semantics_by_default` and
`retained_visibility_updates_semantics_without_changing_layout` assert the
assembled accessibility output and mounted configuration changes.

### Physical surfaces share their clip with accessible bounds

Physical surfaces derive the conservative accessibility clip from the same
local shape used to clip the child. Shadow elevation does not expand that
clip. `Clip::None` imposes no accessible clip; changing clip behavior updates
semantics without requiring layout. Bounds are conservative for curved and
nonrectangular paths, as with ordinary path clips.
`harness_physical_shape_clips_accessible_bounds_and_updates_without_layout`
checks initial clipping and transitions through the mounted pipeline.

### A paragraph and an icon read a live colour at paint

`RenderParagraph::set_live_color` and `RenderIcon::set_live_color` take a `PaintValue<Color>` for the
glyphs whose style names no fill (ADR-0423 §4). `LiveColor` (`text/live_color.rs`) holds the
object's node, from which it takes the handle of the present attachment when it subscribes
(`LocalRenderNode`), and the value with its subscription in one box that exists only while
the value is live, so text of a fixed colour carries a pointer more and asks the heap for nothing.
The paragraph paints through `TextPainter::paint_with_root_color`: the colour is no part of what is
shaped or laid out, so a new one marks `PAINT` alone. The icon multiplies its opacity into the value
as it paints. `harness_paragraph_follows_its_live_color` and `harness_icon_follows_its_live_color`
hold the marks, the change of source and the detach.

### A physical surface reads a live colour or elevation at paint

`RenderPhysicalModel` and `RenderPhysicalShape` take a `PaintValue` for the fill, the shadow
colour and the elevation (ADR-0423 §3).
A `Live` value reads one field of its owner's
`PaintSource` through flui-painting's own reader, so no application code runs at paint.
The object's `PaintSubscriptions` (`paint_subscriptions.rs`) holds its self-dirty handle and,
inline, one subscription per distinct source its live values read, compared by its `Rc` and held
in the slot of the first value that reads it, so a button's fill and elevation, read from one
source, are one subscription. Each subscription's relay, which holds a clone of the handle and
marks `PAINT`, is its one allocation: an object whose values are fixed asks the heap for nothing.
The relay is not gated (the rule is in `subscription.rs`): a `PaintSource`'s withdrawal is
flui-foundation's own and always takes the entry, and the owner refuses the handle's marks once
detach withdraws its attachment, so the next attach subscribes with relays of the new handle. A
setter given the same field of the same source, or an equal fixed value, reports nothing; any
other value repaints, and the subscriptions follow the sources: one no value reads any more is
closed, one no slot subscribed is subscribed while the object is attached (a slot whose `listen`
panicked included), and the others stay, but for a source whose first reader took another source,
which is subscribed again in the slot of its next reader. A setter called
while the object is detached stores its value and subscribes nothing until the next attach. A
replaced source is dropped under containment, since its owner's captures may run in its
destructor. The elevation is normalized by `RenderPhysicalClip::shadow_elevation` where it is
read, so a live source holding a negative or non-finite value paints no shadow whoever wrote it;
an owner that writes a live elevation calls the same function. The objects are not `Clone`.
`harness_physical_shape_live_values_repaint_without_layout`,
`harness_physical_shape_values_of_one_source_subscribe_once`,
`harness_physical_shape_detached_live_values_mark_nothing` (a relocation's detach and attach, and
a setter while detached), `harness_physical_shape_swapped_live_value_resubscribes_once` and the
live case of `harness_physical_model_unusable_elevation_casts_no_shadow` pin it, and
`a_slot_whose_listen_panicked_is_subscribed_by_the_next_follow` (`paint_subscriptions.rs`) the
slot a panicking `listen` left empty.

### A decorated box reads its fill and border at paint

`RenderDecoratedBox::with_fill_and_border` takes a `PaintValue<FillAndBorder>`. A live one is a
`Watched<LiveValue<_>>` field of the configuration, so `Mounted` subscribes it, hands the subscription
over while the source and the field stay, and ends it at the removal; the relay is the subscription's
one allocation. The box paints its decoration with the two parts replaced by what the source holds,
and is hit by the decoration's shape, which neither part changes. The two are one value because they
are one resolution of the control that writes them: two live values would be two subscriptions.
`harness_decorated_box_live_fill_and_border_repaint_without_layout` and
`harness_decorated_box_swapped_live_value_follows_the_new_source` hold it.

### An overflow clip is one answer, written when layout commits

`RenderStack`, `RenderIndexedStack`, `RenderWrap`, `RenderGrid` and
`RenderSingleChildViewport` keep whether they must clip to their size in one `OverflowClip`
(`src/shown.rs`), and nothing else writes it. `perform_layout` begins with
`begin`, runs the object's own `lay_out`, which returns its size with the
answer, and ends with `commit`. An early
return (no child, a hidden index, an empty wrap) therefore answers like the last
line. A layout that returns `Err`, or panics and is caught by the pipeline,
leaves what `begin` wrote: the box clips to the size it keeps, because the
failed pass already moved children. A box that keeps more records of the pass
clears beside `begin` the ones paint, hit testing and the semantics visit read,
and its own decision says what a failure leaves in the others: a `RenderWrap`
shows nothing, and
[A wrap stops after a number of runs](#a-wrap-stops-after-a-number-of-runs)
says what its split and its room keep.
`paint` pushes the clip, and
`describe_approximate_paint_clip` returns the same rectangle, so the semantics
walk and the input-region walk cut a child where paint does, as they do under a
`RenderClipRect`. The viewport alone overrides the semantics clip, to keep its cache extent;
under the others a child wholly outside
publishes what it would publish under `RenderClipRect` (nothing alone, hidden
under a scrollable). The public `has_visual_overflow()`, which every one of them but
`RenderSingleChildViewport` has, reads the record, so it
is `true` before the first layout and after a pass that commits no answer, and
`RenderIndexedStack` answers for the displayed child only. The record is a bool,
not a rectangle: the hook builds the rectangle from the size the walk hands it
(ADR-0224).

`RenderFittedBox`, `RenderConstraintsTransformBox` and `RenderAnimatedInset` keep no such record:
their node keeps where the
child lies and whether that is known (`One<BoxProtocol, Kept>`, ADR-0521 §3), and their `clip` hook
answers from it, with the same rule for a pass that fails, is degraded or is refused.

A descendant whose own layout fails hands the box a stand-in size, one this pass
did not compute: zero in the pass where its layout fails, its last committed size
in a later pass that skips it as poisoned. The box therefore takes no answer from
a degraded pass: `commit` reads `descendant_layout_degraded()` and keeps
`begin`'s answer, so a degraded pass keeps the clip until the box lays out again
in a pass without a stand-in, as after a layout of its own that failed. An
indexed stack refuses only a stand-in its displayed child read
(`OverflowClip::commit_shown`): it lays that child out before the children it
does not wait on and reads the report right after it, so a hidden child that
stays poisoned does not keep the shown one clipped. A positioned displayed
child waits on the non-positioned children that size the stack, so a stand-in
among them counts for it. A wrap that stops refuses only a stand-in among the
children its runs read, laid out first, as
[A wrap stops after a number of runs](#a-wrap-stops-after-a-number-of-runs)
says. A descendant that recovers below a relayout boundary lays the box out again
in the frame it recovers in, since the pipeline lays out every degraded node above
a recovered relayout root, so the clip ends with the failure.
A size the walk refuses once `perform_layout` returns fails the pass as well, and
the box keeps its old geometry: `commit` stores an answer only when
`Protocol::validate_layout_output` accepts the size. Of that check's two halves
the boxes can meet only the non-finite one (a tight infinite constraint): each
derives its size from `constrain`, `smallest` or `biggest` of its constraints,
so it never passes them; the other half is the walk's rule, kept so that
`commit` and the walk agree. A child that fits exactly is no overflow:
`OverflowClip::leaves` and the fitted box's crop test allow
`PRECISION_ERROR_TOLERANCE`, since placing a child at the far edge as
`size - child` and adding the child back can round past the box. The tolerance
is absolute, 1e-10 px, more than one `f64` ulp of a side shorter than 2^19 px (524,288
px); past that a child that fits can again read as leaving by an ulp. The answer of a box that
places its child by offset is the child's rectangle against the box
(`OverflowClip::leaves`), for every child it shows: the stacks test an aligned
child as they test a positioned one, since an alignment beyond -1..=1 carries it
outside. The fitted box does not place its child by offset: it answers whether
its fit crops the child, and its alignment, a paint property, can still carry
the fitted child outside the box unclipped. An overflow box written as its configuration
(ADR-0521) cuts by `Shown::overflows`, which is where its child lies: `RenderAnimatedSize` does so,
whatever size it is on its way to, and in a tight room it aligns the child it lays out there.

At `Clip::None` an overflowing child is painted and published in full, but a
box hit test rejects a point outside the box's own size, so the child is hit
only inside the box (Flutter #19445). A parent sized to contain the child is
the remedy, not a hit test that reaches outside the box.

`RenderToolbarItems` keeps its overflow clip in `OverflowClip` and reports it
to the semantics and input-region walks through `describe_approximate_paint_clip`.

Tests: the `harness_<object>_hits_and_publishes_a_child_only_where_it_paints`
and `harness_<object>_cuts_semantics_and_regions_at_its_overflow_clip` rows,
`harness_overflow_clip_publishes_what_a_clip_rect_publishes`,
`harness_an_overflow_box_clips_after_a_layout_that_fails` (a returned error, a
panic in the box's layout, and a child's panic that leaves a stand-in),
`harness_an_indexed_stack_answers_through_a_hidden_child_that_fails`,
`harness_an_overflow_box_clips_after_a_size_the_walk_refuses`,
`harness_an_overflow_box_clips_before_its_first_layout`,
`harness_an_overflow_answer_is_cleared_by_a_layout_that_returns_early`,
`harness_no_overflow_reports_no_clip`,
`harness_an_overflow_by_one_operand_alone_clips`,
`harness_a_child_that_fits_exactly_does_not_clip`,
`harness_an_animated_size_answers_from_where_its_child_lies`,
`harness_an_animated_size_serves_the_baseline_of_the_child_it_laid_out`,
`harness_an_unclipped_overflow_is_painted_and_published_but_hit_only_inside_the_box`,
and `every_keeper_of_a_shown_record_runs_the_shared_row`, which fails the
crate's tests for a type that keeps a record without running the shared row.

### A transform states whether it is moving

**Rule:** a transform states its motion with its matrix (ADR-0425 §2): `Moving`
while a run or a gesture holds it, `AtRest` otherwise. `PaintTransform::needs_layer`
(`crates/flui-rendering/src/traits/paint_effects.rs`) is the one owner of the fork between a layer
and a plain move, which `RenderObject::own_move` reports to the paint walk: `RenderTransform` and
the hook `transform` of `RenderContainer` (ADR-0521 §6) answer through it, and
`RenderAnimatedTransform` keeps a layer for a translation at rest too. A child shown by a `present`
hook is at rest and follows the same rule. A translation at rest is a child offset,
with no layer, so a static `Transform.translate` costs nothing. A moving
translation keeps a layer, because without one each frame repaints the moved
subtree. Neither a collapsed matrix nor the identity is ever a layer.
A setter
of the matrix or of the motion compares the answer before and after: a layer on
both sides is a composited-layer update, a crossing marks paint, and no layer on
either side marks nothing. The engine reads the matrix alone until the grid
change; the motion moves no pixel yet.

**Track:** `RenderTransform::set_track` states a movement the raster side animates
(ADR-0439 §2). A tracked transform owns a layer, `TransformLayer::tracked` over its matrix,
stated `Moving`; a change of track on a layer that stays is a composited-layer update, and a
track that brings or removes the layer marks paint. `hit_test_transform(size, at)` answers the track's
matrix at the query's time over its own, and `apply_paint_transform` the one at rest.
`harness_a_tracked_transform_is_hit_where_its_track_puts_it` hits the node within half a pixel
of where `TransformLayer::sample` draws it at the start, mid-flight, at the settle time and at
rest.

**Choice:** `RenderAnimatedTransform` reads its source's value and
`is_animating()` as one sample under one generation ticket, and reports every
finite, invertible, non-identity matrix, pure translations included, through
`paint_effects().transform` with that motion. A tick that stays in that class
is a composited-layer update, and so is a change of the motion alone. At rest on
the identity there is no layer; crossing identity, layered and degenerate (a
scale of 0, or a matrix that overflows) marks paint. A reading that is not
finite keeps the published matrix and takes the new motion. A disposed source
calls no listener (ADR-0177), so the node keeps its last sample until `attach`
reads the pair again. Paint, hit-testing and coordinate mapping read one cached
sample, never the animation. Measured with the `slide_transition_tick` perf
scenario (`crates/flui-widgets/tests/perf.rs`, a slide over a 30-row panel
under a repaint boundary): one tick rebuilt 64 elements and painted 66 nodes
through the previous rebuild-per-tick `SlideTransition`, and rebuilds 0 and
paints 3 here.

**Test:** `harness_animated_transform_tick_dirty_marking`,
`harness_animated_transform_states_its_motion` and
`harness_a_moving_translation_owns_a_layer`.

**Track:** `RenderAnimatedTransform::set_track` states the whole motion of the value as a
`ValueTrack` in that value's units (ADR-0439 §2): fractions of the node's size for a slide, its
`dx` mirrored under right-to-left, logical pixels for a translation, a factor or turns about the
centre for the other two. The node keeps the stated track and draws a matrix of it at the size and
pixel ratio of its last layout, at rest once no corner is half a device pixel from where it stops
(`MotionTrack::try_scaled`). The drawn track takes the place of the sample, whose animation the
widget holds at the track's rest: the node owns a layer stated `Moving` whatever the sample's class,
so a scale that rests at nothing is drawn on its way there; `hit_test_transform(size, at)` answers
the drawn track at the query's time, and `apply_paint_transform` the one at rest. `track_settled`
drops the drawn copy once the track rests at the reported time on the sample itself (a track that
rests away from it stays drawn, or dropping it would move the child) and keeps the stated one, so
the widget stating the same track again changes nothing.
flui-widgets' `motion_tracks` contract pins the hit and the settle through `AnimatedSlide`.
`RenderAnimatedOpacity::with_track` does the same for an alpha: the node owns an `OpacityLayer` that
carries the `MotionTrack` until it settles, over a sample of nothing too, while semantics read the
sample (`harness_animated_opacity_states_its_fade`).
`RenderAnimatedBlur` does it for the standard deviation of a blur. Its layer stays at a deviation of
zero, which the engine draws with no group and a tick's damage does not widen for. The paint holds for the strongest blur
of the motion, so the enclosing boundary is painted once as a motion starts and once as it rests, where the
step of that reach differs, and never between
(`harness_animated_blur_states_its_sample_and_its_track`).
`RenderAnimatedBackdropBlur` reads its strength alike and records a backdrop scope in its paint, so it is stated and settled by a
paint of the boundary, and with no lens reads no backdrop at zero (`harness_animated_backdrop_blur_states_its_sample_and_its_track`).
`RenderAnimatedClip` does it for the sides and the corners it cuts its child to (`InsetClip`), by arcs or by a superellipse; both blurs
and it keep the value, the track and its settling in a `Tracked` field (`harness_animated_clip_states_its_sample_and_its_track`).

The sample cache stays on the UI owner (ADR-0175): `Rc` shares whole-value
`Cell` records, without atomic buffers or reader/writer spin loops. A ticket
precedes each user read; an outgoing reading or delivery cannot overwrite a
newer record after reentry. Published and delivered records remain separate,
so a failed invalidation retries even after the value returns to its last
delivered value. Exhaustion preserves the last sample permanently. The
private recovery cases `failed_mark_retries`,
`newer_generation_wins_in_either_commit_order` and
`restoring_a_delivered_value_while_a_newer_one_is_in_flight_still_marks` pin
these obligations. A hit visit reads the sample once, in `hit_test_transform`:
the walk maps both the position and the entries through that one matrix.

The facade's `a_slide_tick_moves_pixels_without_rebuilding` also drives a
mounted `SlideTransition` through identity-to-layer and retained-layer ticks.
GPU interior samples observe the rectangle moving from zero to twenty and
forty pixels while the frame reports zero element builds. Suppressing delivery
after the first moving sample leaves a red pixel at the outgoing location,
distinguishing a stale retained transform from successful rasterization.

### Layout and decoration transitions relayout or repaint one node per tick

**Rule:** an explicit transition whose value changes layout (alignment, a size
factor, a stack rectangle) or a decoration would otherwise rebuild its child
subtree each tick, as a rebuild-per-tick builder does.

**Choice:** each holds its value in a `Tracked` field (ADR-0521 §6), so a tick rebuilds nothing.
`RenderAnimatedDecoratedBox` paints again; `RenderAnimatedAlign`, `RenderAnimatedSizeFactor` and
`RenderAnimatedInset` lay out again, and their value is read before a layout alone. The first two
have the body of `RenderAlign` (`align`). `RenderAnimatedInset`
admits negative insets, which `RenderPadding` rejects, because a positioned
stack child may sit partly outside its stack. Filling its stack slot exactly,
it hides that overflow from the stack's clip, so it clips the child to its own
bounds itself, by the hook `clip`
(`harness_animated_inset_clips_a_child_outside_its_box`).

**Tests:** `harness_animated_align_tick_moves_the_child`,
`harness_animated_inset_tick_places_the_child_at_the_rect`,
`harness_animated_decorated_box_tick_repaints_without_layout`,
`harness_animated_align_refuses_a_non_finite_sample`; the widgets' rows of
`transitions_tick_without_rebuilding` assert zero element builds per tick.

### Aligning boxes bound their child offset, not the whole subtree's geometry

**Rule:** a finite but extreme alignment over a large free space overflows
`alignment × free space`, and offsets add along the paint, semantics and
hit-test walks.

**Choice:** `aligned_offset` in `src/layout/shifted_box.rs` (shared by every aligning
box, live and dry) limits each offset component to `f64::MAX / 2^20` in the
negative direction and, in the forward direction, to `(f64::MAX − child
extent) / 2^20` capped at the same bound, and the dry baseline saturates at
`±f64::MAX`.

**Admitted range:** the immediate child's far edge (`offset + extent`) is
finite, and so is any chain of up to about 2^20 nested aligning boxes whose
offsets share a sign. Outside the range, and not handled: a descendant that
paints or reports bounds past its parent's reported extent, a composition of
extreme offsets of mixed sign through children that themselves overflow, and
nesting deeper than about 2^20 levels. Such geometry may reach the paint and
semantics walks as non-finite; making those walks saturate their accumulated
translation is a separate, pipeline-wide change.

**Tests:** `harness_nested_extreme_alignments_keep_paint_and_semantics_finite`,
`harness_oversized_child_keeps_paint_and_semantics_finite`,
`harness_oversized_child_keeps_centre_and_right_alignment`,
`harness_aligning_boxes_saturate_an_overflowing_dry_baseline`.

### Skeletons paint their own share of one shimmer band

**Rule:** every placeholder under one shimmer must show the same moving band,
and each placeholder is a separate node painting in its own coordinates.

**Choice:** `RenderSkeleton` lays a `ShimmerBand` gradient across its nearest
paint anchor (`RenderPaintAnchor`, also a repaint boundary) and translates it
by its own offset from the anchor (`PaintContext::paint_anchor`), so placeholders
cut windows out of one band without an offscreen group around them. The band
starts one band-width before the anchor's leading edge and ends past its
trailing edge, so a repeating phase has no seam. Given a `RepeatTrack`
(`set_sweep`) it paints once: the band as it begins, over all of its way, behind a
clip of the placeholder's shape, moved by the raster side
(`PaintContext::draw_in_motion`, ADR-0439 §2). Without a band or without an
anchor the skeleton paints its flat base colour. `RenderShimmerMask` uses the
same band across a single child, through a `SrcAtop` shader mask that tints
only what the child painted; it pushes the mask only mid-sweep.

**Tests:** `harness_skeleton_band_spans_its_paint_anchor`,
`harness_skeleton_paints_flat_without_anchor_or_band`,
`harness_skeleton_tick_repaints_without_layout`,
`harness_skeleton_sweep_shows_what_the_phase_paints`,
`harness_shimmer_mask_masks_only_mid_sweep`.

### Non-finite scroll-window edges never reach `f32 as usize`

**Rule:** Rust's `f32 as usize` saturates (`+∞ → usize::MAX`, `NaN → 0`), so
malformed scroll/cache constraints can silently mint a band to build and keep at
`usize::MAX` and freeze the viewport without a crisp error.

**Choice:** `RenderSliverFixedExtentList` and `RenderSliverGrid` share one
finite-domain policy for the cache-extended window:

| Edge | Value | Behavior |
|------|-------|----------|
| Leading (`scroll_offset + cache_origin`) | `NaN` or `+∞` | Reject: the empty `IndexBand`, report the declared scroll extent, `tracing::error!` naming the render object and constraint fields. |
| Leading | `−∞` or negative finite | Clamp to `0` via `.max(0.0)` — same as a negative finite offset; layout proceeds from the origin. |
| Trailing (`leading + remaining_cache_extent`) | Finite | Normal index conversion, clamped to `item_count − 1`. |
| Trailing | `+∞` | Intentional unbounded window (shrink-wrap); existing `MAX_UNBOUNDED_WINDOW_CHILDREN` / `UNBOUNDED_SENTINEL_WINDOW` truncation. |
| Trailing | `NaN` or `−∞` | Reject: same empty-band fallback as a poisonous leading edge — not an unbounded window. |

Public index helpers on the fixed-extent list apply the same poison test to a
single offset (`NaN`/`+∞` → `0` + error; `−∞` → `0` without error).

**Alternatives considered:**

- Rely on `SliverConstraints::is_normalized()` / debug asserts alone — too late
  and not a production guard on the hot layout path.
- Panic / return a layout `Result` — the sliver protocol today commits geometry
  infallibly; a local empty window is the recoverable fallback.
- Clamp `+∞` leading to `0` like `−∞` — would hide a genuine overflow and lay
  out the wrong end of a large list.

**Trade-off:** malformed constraints produce an empty window and a structured
error log instead of a saturated index. That is louder than silent saturation
and quieter than a crash; diagnostics name the sliver type and the offending
fields so production reports identify the bad window.

**Tests:** unit tests on
`sliver_fixed_extent_list::window` / index helpers and on
`sliver_grid::classify_cache_window` / poison geometry prove the contract;
a healthy viewport cannot inject non-finite scroll edges into the harness.

---

### `RenderParagraph` publishes no semantics node for empty text

**Rule:** a text-less paragraph contributes no semantics (plain-text branch only,
the only one this object's V1 scope supports; see `src/text/paragraph.rs`'s
module doc "Out of scope").

**Choice:** `RenderParagraph::describe_semantics_configuration` sets neither
`label` nor `text_direction` when `TextPainter`'s plain text is empty, leaving
the configuration un-annotated.

**Why:** `SemanticsConfiguration::set_text_direction` (like
every other setter in `flui-semantics`) calls `mark_annotated()` on its own,
with no emptiness check — so setting them unconditionally would mark *every*
text-less paragraph in a tree as contributing semantics (`has_been_annotated
== true`), which forms or merges an empty, unlabelled node wherever a
`RenderParagraph` sits directly under a semantics boundary or an
explicit-child-node ancestor. The headless test harness constructs the empty
case (see `crates/flui-widgets/tests/semantics.rs`).

**Alternatives considered:**

- Set `label`/`text_direction` unconditionally — rejected: publishes a spurious node (or spurious merge
  input) for any empty-text paragraph, which is strictly worse for an
  assistive-technology consumer than publishing nothing.
- Fix `set_text_direction` to skip `mark_annotated()` for a "no-op" value —
  rejected: `text_direction` has no such value (`Ltr`/`Rtl` are both
  meaningful), and the fix would have to special-case this one call site
  rather than the setter, which is what this decision does instead, kept
  local to `RenderParagraph`.

**Trade-off:** an empty-text `RenderParagraph` publishes nothing at all, not even a (redundant) text direction. No known
consumer depends on an empty-labelled paragraph node's `text_direction`
alone; the alternative (a phantom node with no label) is the actively worse
default.

**Tests:** `crates/flui-widgets/tests/semantics.rs` mounts a
`Text` with empty content and asserts no node forms; a `Text("hello")` mount
asserts the label does.

---

### Subtree anchor rebinding preserves mounted identity

An update of a mounted `RenderSubtreeAnchor` moves its `RenderId` to a new `SubtreeAnchor` and
clears the old slot only if it still names this node. Detach uses the same ownership check, so a
sibling swapping slots or taking over a slot cannot have its name erased by the previous one. An
update that keeps the slot changes nothing, and a node outside the tree is named nowhere. The move
does not invalidate geometry or replace the child, so reconciliation preserves child state when the
anchor of an `AnchoredBox` changes. The `harness_subtree_anchor_*` rows of
`family_layer_links` cover publication lifetime, and the widgets `anchored_box` regression rebuilds the
real element tree and checks preserved render IDs and child state.

---

### `RenderParagraph` asks its painter at paint whether its text leaves the box

A paragraph whose overflow is not `Visible` clips the selection and the text to its box where
`TextPainter::overflows` says that some of it is laid out past the size it is painted at (ADR-0503 §1).
Nothing is kept from the layout for it: a recolour can add a background behind the blanks a line ends
with, and it repaints without a layout. The clip is one of the canvas, open for the text alone, so the
focus ring of a link is drawn past the edge as it is elsewhere, and a paragraph that fits records no clip.
The leaders of a selection's handles stand under a clip layer of the same box: a handle whose end the box
cuts off is hidden, as one scrolled out of a viewport is. What the clip cuts is not shown to a pointer
either: a hit, a cursor, the ring, the semantics of a link and `ShownLinksListener` read glyph boxes
through the same `ShownGlyphs`, which holds the clip.

A selection area asks the paragraph the same way, with the size it is laid out at: `shown_bounds` ranks the
texts around a press, `shown_position` finds the byte under it, and `shown_caret` is where an end's handle
hangs and how high its line is. That caret stands at the side of the box, not a rounding past it, while some of
the character it is beside is shown. **Tests:** `harness/paragraph_overflow.rs`, and in `flui-widgets`
`a_press_below_a_clipped_text_finds_the_text_there`, `a_handle_past_the_edge_of_a_clipped_text_takes_no_touch`,
`a_handle_hangs_from_the_shown_part_of_a_clipped_line` and
`an_area_s_toolbar_stands_over_the_shown_part_of_a_clipped_selection`.

---

### Text objects measure through the context their layout lends

`RenderParagraph` and `RenderEditable` acquire fallible `ctx.text()?` loans for every
measurement of their text: `perform_layout`, the four intrinsics,
`compute_dry_layout` and `compute_dry_baseline`. The context is the UI runtime's
`TextContext`, lent by the pipeline (flui-rendering's "Layout and paint contexts lend the
UI runtime's text context"), so a paragraph measures with its own UI runtime's fonts
rather than an ambient collection (ADR-0416 §3; flui-painting mapping decision 14), and
paints the runs of the layout that measured (step 4). Every
`harness_*` test for both objects runs through the lent context. flui-runtime's
`two_ui_runtimes_measure_text_through_their_own_contexts` shows the loan reaches a
UI runtime's context through a mounted `Text`.

---

### Finite sizing survives intermediate normalization overflow

An intrinsic quantum smaller than the representable spacing of a finite size
cannot enlarge that size. `RenderIntrinsicWidth` keeps the finite intrinsic
answer when dividing by its positive quantum overflows, while ordinary stepping
still rounds upward. `family_intrinsics` checks a tiny quantum against the
child's natural width and an ordinary step against the next multiple.

`family_sizing` also checks a large finite constrained width against a distinct
parent maximum, plus ordinary hundredth quantization. Rounding extra constraints
must not turn that finite width into infinity and force the parent maximum.

### Aspect-ratio sizing admits finite geometry deliberately

With normalized finite nonnegative minima and finite or unbounded maxima,
`RenderAspectRatio` selects a finite size covering the minima where the ratio
permits it. Intermediate overflow is capped at the representable range; parent
constraints take precedence when preserving the ratio is impossible. Invalid
unchecked factors use the minimum size. Infinite minima cannot admit finite
geometry and reach the pipeline's typed geometry rejection, without a clamp
panic. The `family_sizing` rows
`aspect_ratio_unbounded_minima_remain_finite` and
`aspect_ratio_infinite_minima_reject_without_panicking` exercise the real
constrained-parent producer and recovery after a finite parent update.

### Lazy slivers slide a moved child only across a roster change

`RenderSliverList`, `RenderSliverVariedExtentList` and `RenderSliverGrid` take an
optional `Placement`: one `PlacementSlot` per logical index, a clock the owning state
binds and disposes (ADR-0013: the render object only restarts it and listens), its
motion, and the owner's roster generation. After positioning, each pass compares every
child's content position (main-axis layout offset, cross-axis offset) with the one its
slot recorded in the previous pass, and on a move rebases every visible child's
remaining displacement onto a restarted run. Content positions make the scroll
offset cancel out; the displaced position goes through the sliver's own
placement function, so growth and cross-axis directions stay consistent, and
paint and hit testing read the same offset.

Two rules keep a slide to real reorders. A child not laid out in the previous
pass has no position to come from and appears in place, however long ago its
slot was last laid out. Comparison is armed only by a new generation, and stays
armed until a pass requests no child and corrects no scroll offset; a resize or
an estimate correction under an unchanged generation places children at once.
Displacements of the passes in between add up, so a child built mid-frame still
shifts its followers once. `harness_sliver_list_placement_slides_moved_children_into_place`
and `harness_sliver_grid_placement_slides_tiles_between_cells` pin both axes, the
unchanged-placement no-op and the unarmed resize;
`harness_varied_extent_list_placement_slides_moved_children_into_place` pins the
varied-extent list's slide and a push for a generation a pass with a request left armed;
the widgets row `an_item_entering_the_band_takes_its_place_without_sliding` pins the band rule
through a mounted list.

An owner can push one item without a reorder: `PlacementSlot::displace` records a
physical offset tagged with the roster generation it comes with. The first armed pass
of that generation turns it into the sliver's axes (the main axis against the paint
direction when the sliver is not the right way up), adds it to the item's displacement
and restarts the run, so a reorderable list's dropped item lands from where it was let
go on the clock its neighbours slide on. A push no armed pass of its generation carries,
because the item was not laid out or the change was already applied, lands at once; the
list applies the cross-axis displacement too, so a landing moves on both axes.
`harness_sliver_list_placement_displace_slides_an_item_home` pins it.

### A lazy list takes its extents from the child or from a delegate

The band walk of the request-strategy lists (`sliver/virtualized_band.rs`) takes
where an item's extent comes from as a `BandExtents`. An authored source may also
say where its rows lie when that is not where the offset index puts them
(`BandRows`: the window of the index that covers what the constraints show, and
how far each row is set in across the axis), which the tree sliver does; nothing
else about the walk differs between the sources.

- **Measured** (`RenderSliverList`): a resident is laid out through
  `measure_box_child` with an unbounded main axis, and `Virtualizer::set_measured`
  is written only for a `BoxChildSize::Measured` answer. A `StandIn` (the child
  failed, is poisoned, or the slot is empty) leaves the item's previous extent or
  its estimate in place, so the first visible item neither jumps when a child
  above it fails nor jumps back when it recovers (ADR-0054). Pinned by the three
  `harness_sliver_list_*` rows in `family_recovery` and
  `harness_sliver_list_records_each_child_at_its_own_extent`.
- **Authored** (`RenderSliverVariedExtentList` over its `ItemExtentDelegate`, and
  `RenderTreeSliver` over its roster, both as `ExtentAnswers`,
  `sliver/item_extent.rs`): an index the offset index holds no answer for is asked,
  the answer is refused unless it is finite and not negative, and it is stored
  with `set_measured`. The resident is laid out tight on the main axis at the
  stored extent, read back with `Virtualizer::extent_of`, never recovered as the
  difference of two offsets and never replaced by the child's size, so a stand-in
  changes no extent either. A refused answer is a `RenderError::RefusedExtent`, which
  names the index and the answer: the layout pipeline poisons the list and serves
  its last committed geometry.

The delegate reads `ItemExtentDimensions`, the viewport's main-axis extent and
the cross-axis extent. The scroll offset and the extent of the slivers before
this one are left out on purpose: an answer that read them would change on every
scroll and could not be kept, which is why Flutter's `SliverVariedExtentList`
walks its offsets from item 0 on every scroll (flutter/flutter#144390).

How much one layout asks depends on what the count is:

| Count | A layout asks | Scroll extent |
|-------|---------------|---------------|
| At most `EAGER_EXTENT_LIMIT` (10,000) | every index not yet answered, so all of them in the first layout and after an invalidation | exact from that layout on |
| Above the limit | its window; the rest stay at the mean of the answers | estimated until every item is asked; a correction above the first visible item keeps it in place |
| Endless (`usize::MAX`) | the same | estimated |

The render object holds a count, never an unknown one: the lazy element probes an
`ItemCount::Unknown` builder to a finite count in its first build, which the first
two rows take, and only a builder the probe finds endless hands over `usize::MAX`.

`EAGER_EXTENT_LIMIT` is a budget of delegate calls in one layout, held by the
`flui-widgets` perf scenario `varied_extent_list_eager_layout`; it is not
`MAX_UNBOUNDED_WINDOW_CHILDREN`, which bounds a window whose end is unbounded.
An item whose answer is zero takes no room, so the walk never builds it. An
authored band spans at most `AUTHORED_BAND_LIMIT` items that take room, counted
from the first visible item, and one walk asks at most that many answers it did
not hold: an authored extent is known before its child is built, so a run of
zero extents would otherwise cover every item without covering the viewport.
The walk steps over a run of answered zero extents with one query, so a run of
any length below or above visible rows never takes the band from them; what the
limit cuts is the rest of the cache window.

The list owns its `Virtualizer`, and each writer of it has one rule:

- the walk's `set_count` at the start of a pass repeats the count the lazy
  element last told `set_item_count`, the count's one source; the element clamps it there at the
  first index its builder declines, and the count it reports next is the truth;
- an answer the walk asks is stored the first time the walk reaches its index,
  against the first item visible at that layout's scroll offset;
- the adaptive estimate re-hints only the items not yet asked, in a pass that
  asked something, and a pass that leaves every item answered sets it to the
  mean of every answer, for the items a larger count adds;
- a change of answers is owned by the list's `AnswerSettlement`
  (`sliver/answer_settlement.rs`), which the tree sliver shares. An invalidation
  (a delegate of another type or whose `should_relayout` answers true, or new
  dimensions while `depends_on_dimensions` answers true) marks the answers stale,
  and the next layout calls `invalidate_from(0)` and, when the count is within
  the eager limit, asks every item not yet answered. A scroll offset is a place
  in the rows as the last layout laid them out, so a layout takes its point at
  its own offset on those rows before the first answer changes (`begin`): the
  first visible item's leading edge, the list's end when the viewport is past
  it, nothing at the list's start or before a layout has shown the list. The
  correction is how far the answers moved that point. One known before the walk
  is returned alone, as the geometry of a pass that does nothing else; what the
  walk's own answers move leaves on the walk's geometry. Either is returned once
  and the point dropped with it, since the viewport applies every correction it
  is handed and keeps it whatever becomes of its pass
  (`ViewportCore::keep_corrections`). A jump made in the frame of a change
  therefore keeps the row the jump's offset names. A layout that does not return
  (a refused answer, a panicking delegate, a pinned row that refuses after the
  walk) keeps its point: the next layout whose offset names the same row (the
  same offset, or another inside the row as it lay) measures everything that
  moved it and returns the whole correction, and one whose offset names another
  row takes a new point once it has applied what changed and measures its own
  walk, because where that other row lay before the failed layout is not
  recorded
  ([ADR-0417](../../docs/adr/ADR-0417-a-structural-edit-is-corrected-by-the-measured-move-of-the-shown-row.md)).

A delegate the list holds already, handed on through the shared `Rc`, is no
change and is not asked `should_relayout`.

The rows of `tests/harness/varied_extent.rs` (`family_varied_extent`) pin both
tables. The fixed-extent list, the grid and the carousel record no extents, so
they keep `layout_box_child`.

### A tree sliver lays out a roster's rows and keeps the shown row in place

`RenderTreeSliver` (`sliver/sliver_tree/`) lays out the visible rows of a tree,
in depth-first order, from one revision of a roster (`TreeRowDelegate`). The
widget that owns the tree's expansion hands each revision over whole; the render
object reads a row's extent, its depth and the revision's identity, and nothing
else of the tree.

- **The revision is the count's one source.** `set_item_count` is ignored, and a
  row not built yet stays requested while the count stays the revision's. A
  `RosterRevision` is a `RosterId` and an edit number: the id comes from a
  process-wide `AtomicIdMint`, the edit numbers from the roster's own `IdMint`
  (the first revision is number 1), so a roster replaced by another with the same
  edit number is told apart.
- **Edits are spliced, anything else resets.** A revision of the same roster
  names its edits since the revision the index applied (`edits_since`), and each
  is spliced into the offset index with `Virtualizer::splice` in order, so every
  other row keeps its answer; the eager pass visits every row and asks those the
  index holds no answer for, which are the rows the edits inserted (the index is
  the one record of which rows are answered). An edit naming more removed rows
  than run from its start removes all of them. Another roster, an edit log that
  no longer reaches the applied revision, an edit past the rows or edits that do
  not add up to the revision's length reset the index, which forgets every
  answer: the eager pass asks every row again while the rows number at most
  `EAGER_EXTENT_LIMIT`, and past that the walk asks the rows of its band and
  estimates the rest; the revision then says where the row at the top of the viewport went
  (`TreeRowDelegate::row_of`, which a roster answers by the row's identity and
  whose default answers nowhere), and the settlement follows it there. Extents
  are asked as the varied-extent list asks them
  (`EAGER_EXTENT_LIMIT`, the same refusal of an answer that is not finite or is
  negative, charged to `RenderTreeSliver`).
- **A reveal moves rows without changing the index.** `set_reveals` takes up to
  `MAX_TREE_REVEALS` (32) blocks, each a range of rows and an animation of the
  fraction it shows; the rest are shown whole. A block's hidden extent is
  `(1 - t)` times its rows' extent less what the blocks nested in it hide, and
  blocks that neither nest nor stand apart are dropped. A row starts where the
  index puts it less what the blocks at or above it hide, and the rows the
  blocks hide are clipped at the trailing edge of the row above the block
  (`RevealMap`, `sliver/sliver_tree/reveal.rs`). A row the clip hides whole is
  laid out but not shown, so it takes no tap and is not published. An animation
  tick marks layout only; `set_reveals` marks layout and semantics. The walk
  maps the viewport's window to index coordinates through the map
  (`BandRows::window`), so rows a block hides inside the band are still built.
- **One owner keeps the shown row in place.** The tree shares the list's
  `AnswerSettlement` (`sliver/answer_settlement.rs`, above) and differs only in
  where a row lies: `RevealedRows` (`sliver/sliver_tree/reveal.rs`) states the
  rows as the reveals place them, through the settlement's `LaidRows`. A layout
  takes its point on the rows and the reveal fractions of the last layout,
  splices the revision's edits (each moves the recorded row with its index, and
  a removed row lands on the row now at the edit), samples the reveals and asks
  its answers, and returns how far the row moved: alone before the walk, or on
  the walk's geometry for what the walk's answers moved. Every writer of the
  offset index is a step of a layout, so the index between two layouts holds the
  rows as the last one laid them out. The rule is
  [ADR-0417](../../docs/adr/ADR-0417-a-structural-edit-is-corrected-by-the-measured-move-of-the-shown-row.md),
  which supersedes ADR-0051 decision 1's sum of the corrections `splice`
  returns and, for a sliver whose rows its offset index does not place, its
  in-pass accumulator: both are in the index's coordinates and wrong by what the
  blocks above hide while a reveal runs, so the object discards a splice's
  correction and the walk's own index-space correction alike. Over a whole
  reveal the two agree.
- **Rows are set in by depth.** `TreeIndentation` (`try_new` refuses a width that
  is not finite or is negative; `STANDARD` is 10, `NONE` is 0) gives each row
  `depth * per_level` of the cross axis, never more than the cross extent. When
  the cross axis runs backward the inset is on the far side and the row starts
  at the leading edge.

Rows hidden whole by a reveal clip are skipped during band cutting and
absent-row requests, so a large revealing block does not build hidden rows or
starve visible rows after it. The rows
of `tests/harness/tree_sliver.rs` (`family_tree_sliver`)
pin these rules, and the tree sliver is one of the shown family's lazy slivers
(`tests/harness/shown.rs`).

### Lazy slivers lay out a pinned child outside the band

`RenderSliverList`, `RenderSliverVariedExtentList`, `RenderTreeSliver`, `RenderSliverFixedExtentList`,
`RenderSliverGrid`, `RenderSliverCarousel` and `RenderSliverWheel` share `PinnedChildren<K>`
(`sliver/pinned.rs`). The host hands each the indices of its pinned residents outside the
region it committed (`set_pinned`), ascending; after the band, the sliver lays every such
attached child out under the band's child constraints, at the place the band would give
it: the virtualizer's offset (`RenderSliverList` at the extent its index
holds; the varied-extent list at its answer, asked once for a row the index
holds none for and kept beside it, since a pin moves no offset; the tree sliver
where the reveals put its row, at its answer as the list takes it, with the same
`PinnedAnswers`),
`index × item_extent`, the tile layout's cell, the wheel's flat list, or
the carousel item's rest place on the large keyline. `PinnedChildren::lay_out`
announces the slots it lays out on the sliver's pass and keeps none.

Which of its children a sliver shows is one record, its `SliverParts`
(`src/shown.rs`), written once by each layout: `perform_layout` begins it, lays
out and commits. A child the band positions is shown (painted, hit and
published; under its mask, for the carousel), a pinned child is announced
(published, neither painted nor hit), and every other attached child is absent,
but for the stuck header of a list with sticky rows (`RenderSliverList`,
`RenderSliverVariedExtentList`): `sliver/band_parts.rs` lays the band, the
pinned children and then the header out, leaves the header out of the first two,
and shows it last, inside the band or outside it, held or not.
Paint, hit testing, the semantics visit and the reported clip read the record
and compute nothing of their own. The pinned child gets a fresh
placed-generation stamp, so the pipeline's walks reach it and semantics and
focus see it; it is the record that keeps it out of paint and hit testing, since
a viewport clip would hide it only under a clipping viewport, and `Clip::None`
has none. A layout of the sliver that returns an error or panics leaves the record empty, so
no child is hit or published until a layout succeeds. A panic poisons the sliver until it or
a descendant is marked as needing layout, and a later pass that skips it serves its parent
the last geometry it committed: the sliver paints a blank band of that extent, and the
slivers after it keep their places. A pass in which a child's layout
failed and was handed a stand-in still commits: while the child remains unpoisoned, the pipeline
keeps the sliver unsettled (`RenderFlags::LAYOUT_UNSETTLED`) so paint, hit testing and semantics
all skip it until the child poisons or recovers.
A hit is read back into
the sliver's paint coordinates through the directions and paint extent of the
committed layout, so a child is hit where it is painted in every axis and growth
direction. The pinned child's extent feeds none of the geometry, the anchor
correction or the measured extents, so the sliver reports the same result pinned
or not (ADR-0265). `harness_lazy_slivers_keep_a_pinned_child_out_of_band` pins
every lazy sliver under both clips; in `tests/harness/shown.rs` the
`harness_<sliver>_publishes_its_pinned_child_without_painting_it` rows, the
shared row `harness_<sliver>_hits_and_publishes_a_child_only_where_it_paints`,
`harness_a_lazy_sliver_shows_nothing_after_a_layout_that_fails`,
`harness_a_lazy_sliver_keeps_showing_past_a_poisoned_child`,
`harness_a_sliver_part_is_hit_where_it_is_painted`,
`harness_overlapping_parts_are_hit_in_reverse_paint_order` and
`harness_a_pinned_child_under_the_point_is_not_hit` pin the record.

### A carousel sliver lays items out at the large extent and masks them

`RenderSliverCarousel` lays every shown item out tight at the item extent (the layout's large
keyline) and draws it at the centre the keylines give it, clipped to a mask of the extent its
keyline has at that offset, so an item shrinks without its content reflowing. Paint clips each
item to its mask, the largest in front; hit testing and the semantics clip use the same mask, so
a tap or a touch exploration reaches only the item that shows there, though a neighbour's box
reaches over it. An item whose mask is empty (a centred hero layout whose spacing leaves its
large keyline no room) is laid out and not shown. The masks and parallax progress of the last
layout go to `CarouselItemFrames`,
which item content reads in paint or in build; once a layout that changed them is complete, the
record's `listen` subscribers hear it, so content that read them in build can build again. The
scroll extent is the strip's range plus the viewport, and a
controller asking for an item before the first layout opens there through a scroll-offset
correction. Under an unbounded viewport (a shrink-wrapping one) there is no keyline to measure
against: the sliver publishes zero geometry and warns once.
`harness_sliver_carousel_geometry_and_frames`,
`harness_sliver_carousel_frames_listeners_hear_each_changed_layout`,
`harness_a_carousel_paints_its_largest_mask_last`,
`harness_a_carousel_item_with_an_empty_mask_is_not_shown`
and the widgets row
`carousel::a_tap_lands_only_where_an_item_shows` pin it.

### A child-sized header measures its extents and wakes its widget on a change

`RenderPinnedHeaderSliver` lays its child out with an unbounded main axis and takes the child's
extent as its scroll extent, its most paint and its scroll obstruction; it paints from the
overlap, at most what the viewport leaves after it. `RenderSliverResizingHeader` takes the
child first and then the prototypes its `HeaderPrototypes` name. Its layout checks the number of
children against the flags before it reads any child by position, and a difference is a
contract violation that states the count the flags name and the count found, up to three (the
pipeline's error carries a static message). The minimum is the minimum prototype's extent, or
zero; the maximum is the maximum prototype's extent, or the child's maximum intrinsic extent,
raised to the minimum. The child is laid out between the minimum and what the scroll leaves of
the maximum, and the obstruction is the minimum. Prototypes are laid out and have no part in
the header's `SliverParts`, so they are not painted, hit or published. A size the walk
substituted (`BoxChildSize::StandIn`), an intrinsic query after which the pass is degraded and
a non-finite intrinsic measure nothing (ADR-0054). A poisoned node counts a degradation when
answering an intrinsic query and ancestors do not cache degraded intrinsic answers, so the child's
answer counts only when measured without degradation.
Over a stand-in for a measure the header writes nothing, its `Layout` facts say
`measured=false`, and it lays out with both extents of the last layout it wrote, or zero for
each stand-in before it has one. The resizing header's own child is not one of its measures:
over a stand-in for the child it takes the extent it offered and still writes its extents. A
layout clears `measured` when it starts and sets it before the wake runs. Each
layout that measured its extents writes the minimum, the maximum and whether content is
scrolled under (the overlap or the scroll offset is positive) to the `HeaderFrameRecord` the
header shares with its widget, and runs the widget's wake when the value differs from the last.
A wake that panics fails that layout; its delivery, and a change written with no wake
installed, stay owed to the next write. The rows of `harness/child_sized_header.rs` and the
shared row `harness_resizing_header_hits_and_publishes_a_child_only_where_it_paints` pin it.

`RenderSliverFloatingHeader` measures its child as the pinned header does and writes a minimum
of zero and the child's extent. Where it is drawn is the effective scroll offset of the floating
state the persistent floating headers keep too, hiding at the child's extent. It paints from
the overlap a preceding pinned sliver leaves, so it returns below that sliver (in Flutter #129869
a floating header ignores the overlap and stays hidden under the pinned one), with its
child's trailing part showing; the negative overlap of a scroll view pulled past its start is
no paint origin, so a header at its own place moves with the content
(`a_floating_header_moves_with_the_content_pulled_past_the_start`; the pinned and persistent
headers keep the viewport's edge there). It reports no scroll obstruction, since it is not pinned.
A settle snaps a partly shown header open when more than half shows and to its hidden
place otherwise, where the persistent floating headers snap by the direction of the scroll that
ended; a header still at its own place does not snap. The layout after a settle decides it
(`FloatingHeaderState::owe_settle`, which a stop drops): the update path can deliver the settle
before the layout of the scroll's last steps, and the decision reads where the header shows once
they are in. A child whose extent changes while the header snaps hidden moves the snap's end to
where the header now hides (`FloatingHeaderState::retarget_hiding_snap`). Both are rows of
`harness_floating_header_snaps_open_when_released_past_half`. Its layout extent is what is left of it
past the real scroll offset (`FloatingHeaderSnapMode::Overlay`) or its paint extent (`Scroll`).

### A wheel sliver places its items round a cylinder at layout

`RenderSliverWheel` (`src/sliver/wheel/`, ADR-0544 §2) lays every item of its window out at one
extent and places it under the scale and offset `WheelGeometry::pose` answers, through
`SliverLayoutContext::place_child_under`. Paint, hits, semantics and input regions read that one
placement and the wheel computes nothing in them. Flutter's wheel is a viewport that projects its
items while it paints.

- **It fills its viewport and stands alone in it.** Its scroll extent is one viewport more than the
  rest of its last item, so the first and the last item can stand at the centre without padding.
- **Its window is the items in sight.** It follows from the geometry and the offset and not from the
  cache extent or the item count, and no item comes or goes inside the viewport:
  `harness_wheel_window_is_every_item_in_sight`,
  `harness_wheel_lays_out_its_window_whatever_the_item_count`.
- **An item turned out of sight is not built.** A pinned one is laid out on its flat place, so that its
  rectangle is finite, and announced: `harness_wheel_keeps_a_pinned_item_out_of_sight`.
- **The centre is painted last and hit first.** Consecutive items of one opacity are one group, so a
  faded wheel opens at most three.
- **A magnifier is a scale of the distance** and not a second drawing of the band, so an item has one
  place, one region and one semantics node:
  `harness_wheel_item_across_the_band_edge_reports_its_regions_once`.

### A sliver clip is one answer, written when layout commits

`RenderSliverClip<S>` (`RenderSliverClipRect`, `RenderSliverClipRRect`) passes layout through
to its child and then builds its shape over the sliver's maximum paint rectangle
(`sliver/max_paint_rect.rs`, Flutter 3.50.1's `getMaxPaintRect`: the geometry's maximum paint
extent from where the leading edge is now, less what the sliver keeps pinned past its end
(`SliverGeometry::pinned_extent`), `scroll_offset + cache_extent + cache_origin` where
that extent is infinite, across the claimed cross-axis extent). Unless
`ClipOverlapBehavior::None`, the leading edge moves to the end of a preceding pinned sliver's
overlap by Flutter's `getClipOriginForOverlap`, and never past the opposite edge, so the shape
is empty, not inverted; under `PreserveShape` the part that may slide under the overlap is the
clip's length less its corners at the radii it is drawn with (`RRect::normalized`), where
Flutter reads the radii as authored. A negative radius is a square corner. The shape `S` is a
sealed trait of the sliver module, which builds, moves and contains the shape and gives its
paint clip, so `sliver` imports nothing of the box clips in `proxy`, which import `sliver`.
The shape and the frame a hit is read in are one record, `ShownClip` beside the render object,
emptied when a layout starts and written once the child's geometry is in hand, so paint, the
hit test, the semantics visit and the reported clip read one answer. It is a shown record as
those of `src/shown.rs` are: `every_keeper_of_a_shown_record_runs_the_shared_row`
names it with them, and the clip runs the shared row under a pinned header
(`harness_sliver_clip_hits_and_publishes_a_child_only_where_it_paints`). A layout that returns
an error leaves the record empty; a child replaced by the walk's stand-in is clipped over the
stand-in geometry, an empty shape in the pass that poisons it, and shown as the pipeline serves it
once poisoned,
over the served child's constraints (`SliverLayoutContext::served_child_constraints`), so after a
scroll the shape still matches where the served child paints.
A shape that is not finite (a corner radius, or a cross axis a parent hands on unbounded) leaves
the record without a shape: the child is not shown while the behaviour clips, and shown whole at
`Clip::None`, which reads no shape. The reported clip is the moved shape's bounding rectangle,
where Flutter reports the unmoved one, so semantics and input regions are cut where paint is.
The hit test's containment is inclusive on every edge until ADR-0098 §3 is built. The object
does not snap: the engine fits each fill's and clip's edges to the device grid (ADR-0425 §1),
so two clipped slivers meeting inside a device row meet on one row boundary
(`adjacent_clipped_slivers_leave_no_seam_at_a_fractional_offset`).
The rows of `harness/sliver_clip.rs` and the pass-through rows of `harness/sliver_pass_through.rs`
pin it.

### A decorated sliver covers its maximum paint rectangle

`RenderDecoratedSliver` passes layout through to its child and keeps one value from the pass:
the rectangle its `BoxDecoration` covers, the sliver's maximum paint rectangle
(`sliver/max_paint_rect.rs`), emptied when a layout starts and written once the child's geometry
is in hand. The rectangle starts at minus the scroll offset and runs the maximum paint extent, so
rounded corners, a border and a gradient's ends lie at the sliver's real start and end in every
axis direction, not at the visible slice (flutter/flutter#107498), and a child that pins part of
itself keeps that part inside it, overscrolled or reversed (flutter/flutter#179801). A layout
that returns an error leaves no rectangle; a child the walk replaces with its stand-in reports
zero geometry in the pass that fails, which is not painted, and the geometry it last committed
once poisoned, which the rectangle covers over the served child's constraints
(`SliverLayoutContext::served_child_constraints`), so after a scroll the decoration still covers
where the served child paints. A rectangle
that is not finite (a cross axis a parent hands on unbounded) is not kept, and the child is
painted without the decoration. The geometry is the child's, so a child that is not visible
paints no decoration: the pipeline paints no invisible sliver. Hits and semantics are the
child's: unlike `RenderDecoratedBox`, the decoration takes no hit of its own, as in Flutter. A
shadow is cut by the viewport's clip while the content overflows, and the object adds no clip.
`BoxDecoration::paint` keeps no state, so Flutter's `BoxPainter`, disposed when the decoration
changes, and its `ImageConfiguration` have no counterpart, and the background is anti-aliased
(`RenderDecoratedBox`'s switch exists for `ColoredBox`, which has no sliver form).
`DecorationPosition` and `paint_decoration` are modules of their own (`decoration_position.rs`,
`decoration_paint.rs`), since `proxy` imports `layout` and `sliver`, which paint decorations too. The
rows of `harness/sliver_decorated.rs` and the pass-through rows pin it.

### Editable text scrolls its content within the allocated viewport

`RenderEditable` lays its text out, one line in a `TextPainter` and many in a
`LongTextPainter` (`text/editable/field_text.rs`), where an edit lays out the blocks
it touches and the field paints the ones it shows
([ADR-0492](../../docs/adr/ADR-0492-a-long-text-is-laid-out-in-blocks-and-an-edit-lays-out-the-blocks-it-touches.md)), and clips text, selection,
composition and caret to the allocated viewport. A field of one line
(`FieldLines::ONE`) displaces its text sideways and a field of many, which wraps at
its width, down its lines. Both do so by the `ScrollPosition` they are lent
(`text/editable/text_scroll.rs`), which `perform_layout` corrects (ADR-0485 §2, the
rows of `harness/editable_lines.rs`). Painting subtracts the displacement;
pointer lookup adds it back. Caret movement reveals the active caret without
changing the allocated size; a position written elsewhere stays, though the caret
leaves the view, until the caret or the text changes.
An absent caret-height override resolves to the shaped height of one line.
Paint and collapsed-range/IME rectangles use that same resolved height;
dry layout and intrinsics derive it from their own text measurement. Explicit
heights remain logical lengths. The mounted widget contract
`inherited_text_sizing_updates_editable_glyphs_and_caret` covers scaled and
empty text, decorated fields and override removal.
The widgets text-editing contract table checks actual editing and pointer
selection through the viewport, including RTL and obscured text.

### A content shape is the hit area, not a filter over the child

`RenderContentShape` takes the hit anywhere inside its `HitShape`, even where
its child paints nothing, and rejects everything outside it without testing the
child. A shape that only filtered the child's own hits would leave a circular
button with a transparent icon padding unhittable between the glyph and the
rim. It clips nothing and opens no layer, unlike `RenderClipOval`, which also
hit-tests by shape. `harness_content_shape_rounded_rect_is_the_hit_area` pins
the hit through a child that ignores pointers;
`harness_content_shape_oval_rejects_the_corners_of_its_box` pins the corners.

`RenderHitSlop` does not hit-test its area itself; it reports the area and the
pipeline resolves it (flui-rendering ARCHITECTURE.md, "Expanded hit areas are
resolved after the visual walk"). Its area is the box grown by the insets, then
grown symmetrically to the minimum target per axis; a negative or non-finite
input counts as zero so the area never shrinks below the box. The minimum is a
`MinTarget`: an authored length, or the scope's `GestureSettingsProvider`,
read on every hit test so a live host update needs no rebuild (the provider is
owner-local data, not a callback). An absorbing `RenderAbsorbPointer` reports
`blocks_hit_slop`, so no area takes a point that landed on a barrier.
`harness_hit_slop_min_target_centres_on_the_child` pins the growth.

### Image fitting follows painting's placement contract

RenderImage paints through painting's `ImagePlacement` (ADR-0229), the same
contract decoration images use: any `BoxFit` at a fractional alignment with
optional repetition, or a nine-slice whose corners keep their logical size.
Fitting works on the natural size (source size over scale); the cropped
source converts back to decoded texels axis by axis before Canvas records an
ImageRegion (ADR-0115), so Cover paints inside the allocated box and high-DPI
cropping uses the decoded image's coordinates. A natural extent that
overflows `f64` (a tiny scale) is bounded with its ratio preserved, both in
layout and in placement. The placement is paint-only; layout never reads it.
The GPU consumers are `render_image_scaled_cover` and
`sliced_placement_keeps_logical_corners`, rows of the engine's
`painter_images_and_offscreen_results_read_back_as_specified` family.
`harness_image_extreme_scale_preserves_constrained_aspect_and_paint` pins the
bounded layout and recorded paint for every fit at tiny scales, and
`harness_image_placement_slices_and_repeats_in_logical_units` pins a mounted
2x slice and logical-size repetition.

Its colour and its inversion reach every drawn region as one colour filter
(ADR-0447 §9): a `ColorFilter::Mode` in the colour blend mode for a colour alone,
source-in by default so that a tint keeps the image's transparent pixels
transparent, the matrix of `ColorMatrix::invert` for an inversion alone, and a
`ColorFilter::ModeThenMatrix` for both, the inversion over the tinted pixel
(`harness_image_draws_its_tint_then_its_inversion_as_one_filter`). Its opacity is
the alpha of the region's paint, and its filter quality rides that paint
(`FilterQuality::Low` by default). The engine filters the image's colour before
it multiplies by the paint's colour, so the fade applies last, as Flutter
3.50.4's Impeller draws an image whose paint has a colour filter
(`Canvas::DrawImageRect` defers the texture's opacity to the filter). All are
paint-only: a change marks paint alone and the value already held marks nothing,
the opacity compared after it is clamped
(`harness_image_paint_properties_mark_paint_only_on_a_change`). The facade's
`image_paint_readbacks` rows (`tests/image_paint_readback.rs`) hold the
pixels, and `harness_image_intrinsics_are_finite_before_the_image_resolves`
holds an image with no pixels yet to finite intrinsics under unbounded
constraints.

### An image lays out by its source and hands its constraints to its owner

`RenderImage` holds its source's size apart from its pixels (ADR-0422 §6): layout and
intrinsics read `source_size` over the scale, and paint maps the pixels it holds onto that
extent, so pixels decoded smaller than the source lay out and fit as the full decode does. A
nine-slice's `center` is in source pixels, and paint and `paint_rect_in` scale it by the pixels'
share of the source on each axis before they slice.
`RenderImage::box_size` is the box a layout takes under folded constraints, and `compute_size`
calls it, so an owner that predicts the box shares the one rule. A new image of the same source
marks paint alone; a new source size marks layout. An owner that wants the constraints hands the
object a `DisplayDemand` (ADR-0422 §1): layout writes the folded constraints into it and, when they
changed, runs the owner's wake once, which schedules nothing of its own. Replacing the demand
with another record marks layout, so the new one is written at the next layout. Paint records
that it ran in the demand, pixels or none, and runs the wake at the first paint (ADR-0431 §2): a
sliver paints only the children in its visible extent, so the owner reads `painted` as shown.
`harness_image_lays_out_by_its_source_and_draws_its_pixels_over_it`,
`harness_image_slices_a_reduced_decode_at_its_scaled_centre`,
`harness_image_box_size_is_the_box_its_layout_takes` and
`harness_image_writes_its_folded_constraints_to_its_display_demand` and
`harness_image_marks_its_display_demand_painted_at_its_first_paint` pin them.

### Rounded clips hit the shape they paint

`RenderClipRRect` hit-tests with `RRect::contains`, which fits oversized radii
by `RRect::normalized` — the CSS/Skia factor the engine's clip mask applies — so
a `BorderRadius::circular(100)` pill on a 200x20 box takes hits along its whole
straight run (`harness_clip_rrect_pill_hit_tests_the_painted_radius`; the
engine row `rrect_hit_testing_matches_the_mask_with_oversized_and_elliptical_radii`
reads oversized and elliptical corners back from the GPU against the same
`contains`). At `Clip::None` a clip paints nothing and reports no accessible
clip, so it clips no hits either. A directly drawn rounded rect (a decoration) is
fitted the same way at the engine's draw entry: `harness_decorated_box_pill_hits_the_painted_radius`
and the readback row `a_drawn_rrect_matches_hit_testing_with_oversized_radii`.

### Superellipse clips hit the curve they draw and backdrop filters share a group

`RenderClipRSuperellipse` hit-tests with `RSuperellipse::contains`, the same
normalized exponent-4 corner curve the engine's clip mask draws (ADR-0231);
`harness_clip_rsuperellipse_hit_tests_the_drawn_curve` pins a corner hit a
circular corner would reject. `RenderBackdropFilter` carries an optional
`BackdropGroupKey` onto its layer; grouped filters on one surface sample one
capture (ADR-0230), pinned by
`harness_backdrop_filter_carries_its_group_to_the_layer` and the engine row
`grouped_backdrops_share_one_capture`.

### Annotated regions and external textures ride the layer tree

`RenderAnnotatedRegion` annotates its own box through a paint scope that becomes an
`AnnotatedRegionLayer`; readers use `SceneVersion::find_annotation` (ADR-0232). The harness
pins the region over its box (`harness_annotated_region_is_found_in_the_scene_over_its_box`),
and `flui-layer` pins that a version answers as its flattened tree does
(`a_version_resolves_links_and_annotations_as_its_flattened_tree_does`). `RenderTexture` fills
the largest box its constraints allow and draws its texture there, and repaints only
when it is given another texture, pinned by
`harness_texture_fills_its_box_and_repaints_on_another_texture`. A frame fed through the
presentation's `TextureRegistry` repaints nothing: the presentation publishes the version
it holds with the frame, and the raster host damages the texture's users in it
(ADR-0304 §8, §9), pinned by `a_fed_frame_republishes_the_held_version` in flui-runtime
and `perf_a_texture_frame_republishes_the_held_version` in flui-widgets. It is not a
repaint boundary; the `Texture` widget puts one above it, so the texture is composited in
a layer of its own.

### A scene view is hit only where its raycast meets a mesh

`RenderScene3dView` fills the largest box its constraints allow, as `RenderTexture` does, and
paints its `Scene3d` over that box with `Canvas::draw_scene3d`, repainting only for an unequal
scene. Its `hit_test` answers `Scene3d::raycast` at the position in that box, so the scene's empty
background hits nothing and a pointer there reaches what lies behind; `size_for` and `pick` are
the sizing and the raycast the `Scene3dView` widget's tap callback uses, so a pick reads the
viewport the paint does (ADR-0436 §2). Pinned by
`harness_scene3d_view_paints_its_scene_and_is_hit_only_on_a_mesh`.

Each child is the live surface of one instance's material (ADR-0438 §4). The child at an index is laid
out tight at the size of the `SurfaceBinding` at that index, painted inside
`PaintContext::with_mesh_surface` under the `MeshSurfaceId` the view minted for the binding, at the zoom the
camera shows it (`Scene3d::surface_zoom`, ADR-0568), and the
scene shown binds that id as a `SurfaceContent::Layer` on the instance, so the children's subtrees are
recorded before the scene that samples them. A hit meets the meshes nearest first and enters the child of each, until one is hit, at the
hit's `surface_2d_point` (`uv` times the binding's size) through the map of the plane hit
(`Scene3d::surface_transform_at`), then the view reports itself hit, so a widget in the child wins a
gesture over the view's own `on_pick`. A child's paint transform is `Scene3d::surface_transform`, so its
window geometry and semantics stand where the mesh shows it, and a child on a mesh that
`Scene3d::may_show` denies has no semantics.
Pinned by `harness_scene3d_view_enters_its_child_where_a_hit_lands_on_its_surface` and
`harness_scene3d_view_enters_the_child_of_the_nearest_mesh`.

### Assistive activation is a semantics action of the detector, not a handler object

Flutter's `RenderSemanticsGestureHandler`, which a `GestureDetector` builds around its child,
turns the semantics actions it publishes into calls of the detector's callbacks, a scroll action into a
synthesized drag update among them. FLUI has no such object. `GestureDetector` puts a
`Semantics` annotation around its own recognizers whose `on_click` runs its tap callback and
whose `on_show_context_menu` runs its long-press callback, each in the request's own event
context (`GestureDetectorState::semantics_actions` in `flui-widgets`); a control assembles the
same actions into its one node
([ADR-0322](../../docs/adr/ADR-0322-a-control-mounts-one-element-for-its-behaviours.md) §6). A
path gesture is not driven by assistive technology at all: a behavioural widget whose drag
performs an operation offers it through `GestureAlternatives`, a visible control or a context
menu that performs the same command
([ADR-0216](../../docs/adr/ADR-0216-gesture-alternatives.md) §1). What FLUI does not reach,
on purpose, is a bare drag detector that a screen reader's scroll action moves as a synthesized
drag. `repeated_assistive_taps_run_once_each_in_their_dispatch`,
`repeated_assistive_long_presses_run_once_each_in_their_dispatch` and
`a_panicking_assistive_action_leaves_the_next_one_deliverable` pin the detector's actions, and
the `gesture_alternatives` table (`dismissible_with_a_visible_control`,
`interactive_viewer_with_pan_controls`, `page_view_with_page_controls`) the alternatives of the
path gestures.

### Nested scrolling is a connection chain, not an overlap pair

Flutter's `NestedScrollView` lays its header slivers and its body out in one
`RenderNestedScrollViewViewport`, coordinates an outer and an inner position, and passes the
overlap of a pinned header to the body through a `RenderSliverOverlapAbsorber` and a
`RenderSliverOverlapInjector` the application wires by hand. FLUI has none of the three.
`CollapsingHeader` sits above its body, never over it: the body is laid out in what the header
leaves, and the header is a participant of the nested scroll connection that every scrollable
in its body reaches through its own ancestors
([ADR-0209](../../docs/adr/ADR-0209-nested-scroll-connection.md) §1, §7). What FLUI does not
reach is content that scrolls under a translucent pinned header. Six behaviours are recorded for
this design (flutter/flutter issue numbers where a thread was read); against ADR-0209 they stand
as follows.

- **Several inner scrollables under one header** (flutter/flutter#40740; the issue numbers
  below are of the same tracker). Each scrollable
  snapshots its chain from its own ancestors (§7), so the header decides by the scrollable that
  moves, and a scroll of one leaves the others where they are:
  `two_kept_alive_bodies_under_one_header_scroll_apart`, two lists kept in an `IndexedStack`
  under one header. `shared_connection_hears_a_sequence_once` pins that a connection above two
  scrollables counts each sequence it hears once (it counts starts and ends, not which contact
  began them).
- **A header that returns on an inner scroll, and its snap** (#17518). The connection sees each
  step before the scrollable below it (§1), so a `CollapsingHeader` that expands
  `BeforeContent` returns before the list moves (`collapsing_header_expands_first_or_last`), and
  its `SnapPolicy` settles it once the sequence ends (§9,
  `collapsing_header_snaps_to_an_extent`). A `SliverFloatingHeader` above a box holding a list
  returns by the remainder the list leaves at its start and snaps open on the lift
  (`a_floating_header_returns_on_a_scroll_of_its_nested_body`); it hears nothing while the list
  is away from its start
  ([gaps](../../docs/gaps.md#a-floating-header-hears-a-nested-scroll-only-once-the-nested-scrollable-reaches-its-start)).
- **Overscroll at the boundary** (#54059). The inner scrollable's own physics answers a pull past
  its edge, and what it leaves goes up the chain (§5); `Contain` keeps it (§6). A bouncing list at its start overscrolls itself, and the list around it stays at its start, held
  there by the clamp a drag remainder meets at its extents
  (`a_bouncing_list_at_its_edge_overscrolls_itself_and_not_the_list_around_it`),
  `contained_scrollable_keeps_its_remainder` pins `Contain`, and a fling residual reaches a
  bouncing scrollable at its extent, which overshoots (§4,
  `nested_fling_bouncing_parent_at_extent_absorbs_before_grandparent`). A drag remainder never
  takes a bouncing ancestor past its extent, and ADR-0209 does not say whether it should
  ([gaps](../../docs/gaps.md#a-drag-at-a-nested-scrollables-edge-never-stretches-the-scrollable-around-it)).
- **A fling handed across the boundary**. The leaf runs the fling and a participant
  above takes part of each step, so a header's collapse and the list's motion are one run, and
  a residual the list leaves at its edge goes on in the header or in the scrollable around it
  under the same sequence (§4): `collapsing_header_inherits_the_fling_across_its_collapse`,
  `fling_handoff_inherits_sequence_across_three_levels`. The residual is the run's speed at the
  edge and the outer list moves at it on the frame right after the crossing
  (`a_fling_handed_across_the_boundary_keeps_its_speed`), though no fling is handed the other way,
  from the outer list to the inner one
  ([gaps](../../docs/gaps.md#a-fling-is-never-handed-from-a-scrollable-to-the-one-inside-it)).
- **A snapping header under a pull to refresh**. `post_scroll` runs leaf to root, so a
  pull at the list's start opens the header before it reaches the indicator. The indicator decides at
  `released` (§1), refreshing past its threshold; the header settles by its policy once the
  sequence ends, after any fling the release starts
  (§9). The contact that opens the header stays latched to it (§5), so the next contact pulls
  the indicator, and under the mid-drag hand-off preset (§6) the same contact goes on to pull it:
  `a_snapping_header_under_a_pull_to_refresh_settles_and_refreshes`.
- **No pair of slivers wired by hand to pass an overlap**. There is no overlap to pass:
  the body starts where the header ends (`collapsing_header_collapses_before_or_after_the_content`),
  a focused or revealed row is brought out below the header
  (`collapsing_header_reveals_focused_row_from_tab_and_assistive_request`), and each scrollable
  joins the connection by where it is mounted (§7), with nothing for the application to wire.

### The performance overlay is a node the runtime composes

Flutter's `RenderPerformanceOverlay` is a render object an application places with a widget,
and it draws the engine's frame-time bar charts. FLUI's overlay is not in the application's
tree: the presentation draws a frame-statistics readout over its scene, turned on by
`UiRuntime::set_performance_overlay` or `AppConfig::performance_overlay`, and publishes it as a
scene node of its own, one chunk under a clip to its bounds, recorded again only when the
readout changes
([ADR-0304](../../docs/adr/ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)
§9). Layout never places it, and it shows text, not a chart. `flui-runtime`'s
`performance_overlay_matrix` holds it
(`the_overlay_is_one_chunk_under_a_clip_to_its_bounds`,
`an_overlay_frame_changes_no_other_chunk`, `the_overlay_off_publishes_nothing`), with
`the_overlay_records_its_readout_only_when_it_changes` and
`the_banner_and_the_performance_overlay_show_apart`.

### A sibling barrier is a semantics annotation

Flutter's `RenderBlockSemantics` drops the semantics of the siblings painted before its child.
FLUI keeps that rule on `RenderSemanticsAnnotations` as the preceding-sibling barrier of
[ADR-0226](../../docs/adr/ADR-0226-semantics-reading-order-and-sibling-barriers.md), which
`Semantics::block_previous_siblings` authors and the `BlockSemantics` widget wraps around a
child. Nothing of Flutter's behaviour is left out. `a_semantics_barrier_crosses_proxies_but_stops_at_its_boundary`
pins the barrier and the refused click on covered content, and
`block_semantics_hides_what_was_painted_before_it` and
`removing_block_semantics_restores_earlier_siblings_with_their_ids_and_text` the widget.

### Tap regions have no surface object

Flutter's `RenderTapRegionSurface` wraps the application and collects the `TapRegion`s below
it, so that a tap can be classified as inside or outside each. FLUI has no surface object: the
presentation's gesture binding hit-tests and routes every contact's down, so it classifies the
contact against the regions on that path (ADR-0424). A `RenderTapRegion` only marks its own hit
entry with its `TapRegionMember` and publishes its `RenderId` into a `SubtreeAnchor` while
mounted; a `RenderTapRegionScope` marks its entry with a `TapRegionScopeMark`. A region is on
the path of every point inside its box and blocks nothing painted below it. What that leaves
out is a second, nested surface with its own set of regions, for which no use was found.
`harness_tap_region_marks_its_hit_entry_and_joins_the_hits_below` and
`harness_tap_region_scope_marks_its_hit_entry` hold the marks.

### A proxy box is a one-child `RenderBox`, not a base object

Flutter's `RenderProxyBox` is a base class that sizes itself to its child and forwards every
query. FLUI has no such object to instantiate. A proxy is a type written as its configuration
over `Children = Through` (`RenderOpacity`, `RenderClip`, ADR-0521), whose queries `Mounted`
passes through, or one that implements `RenderBox` with `type Arity = Single`
(`RenderAnimatedTransform`, `RenderPhysicalModel` and others of `src/proxy/`, whose
leaves and sliver anchor are not proxies) and passes them through
`flui_rendering::context::proxy_queries`. Nothing of Flutter's
behaviour is left out. What every box of the catalogue holds is a contract over its row of
`tests/harness/configuration.rs`: `every_box_predicts_its_own_layout` (its intrinsics, dry
layout and dry baseline agree with its layout), `every_frame_is_finite_and_the_next_one_is_idle`
and `a_hit_names_only_boxes_under_the_point`; `harness_deep_proxy_nesting_preserves_live_baselines`
pins a baseline read through 80 nested proxies.

## Thread safety

No locks. Catalog objects are mutated on the UI runtime's layout/paint thread
through `PipelineOwner`; they hold no shared mutable state of their own.

