# render-object-coverage: design, Flutter parity (W1–W18)

- **Status:** Approved by the owner on 2026-11-25 (the decisions in design.md stand as recommended); tasks in progress, see tasks.md
- **Date:** 2026-11-25
- **Base:** `main` @ `fcab477`
- **Overview, shared seams, ADR list, decisions:** [design.md](design.md); requirements:
  [requirements.md](requirements.md); tasks: [tasks.md](tasks.md)

One section per work item. The conventions of [design.md](design.md) hold: existing code was
read at `fcab477`, a new name is marked *proposed* where it first appears, and "the shown
answer", "the offset index" and "the sliver transform seam" are the seams of that file.

## W1. The harness reads its families from more than one file

`crates/flui-objects/tests/render_object_harness.rs` is one test target (`autotests = false`).
Its guard `catalog_covers_every_render_object_name` reads the root with
`include_str!("render_object_harness.rs")` and the family files through `FAMILY_FILES`, and
counts a name only inside a row. Most tasks of this spec add rows; with one file they would all
own it.

- **Shape.** Family modules under `crates/flui-objects/tests/harness/`, each mounted from the
  root by two consecutive column-0 lines, `#[path = "harness/<family>.rs"]` and `mod <family>;`,
  as `harness_snapshot.rs` is. `FAMILY_FILES` is `family_files![a, b]`: the macro takes the names
  alone and expands each to `(stringify!(name), include_str!("harness/<name>.rs"))`, so the text
  the guard counts is the file the name mounts. The expansion also imports the module
  (`use self::<name> as _`): a compile-time backstop, held by the compiler, for a mount the text
  check reads as present but the compiler does not build at the top level (a pair written at
  column 0 inside a multi-line string, a macro invocation's body or a `#[rustfmt::skip]` item;
  rule 3). A row has no such backstop. No test reaches the import: a case that must not compile
  needs a compile-fail suite, which `flui-objects` does not have, and a trybuild target for one
  macro defined inside a test file would need the macro moved out of it. Existing rows stay
  where they are; only new families use files of their own.
- **What a row looks like in a family file.** The root's `family_*` table calls it, so it is
  `pub(super) fn harness_*`; the function the root calls in `harness_snapshot.rs` is `pub fn`
  for the same reason. A row nothing calls is dead code under `-D warnings`.
- **The guard** is `rows_naming(root, families, type_name)`, which the tests call with the real
  sources and with literal text:
  1. *A row* starts at a column-0 line that opens `fn harness_` under any visibility (`pub`,
     `pub(crate)`, `pub(super)`) and that the compiler builds (`compiled_at_top_level`, the
     rule a mount pair also meets, rule 3). A line's code (`code_of`) is its text before the
     first `//`, without the block comments that open and close on it. A row whose opening
     line's code ends with `}` (a one-line row such as `fn harness_x() {} // to come` or
     `fn harness_x() {} /* to come */`) is that line alone; any other row is its opening line
     and the lines after it up to, not including, the first that starts at column 0 with `}`.
     When a signature leaves no room for its `{`, rustfmt puts the brace on the next line, at
     column 0 when the signature fits its line and after one space when the signature itself
     is longer; either line belongs to the row. Line ends are read without `\r`, so a CRLF
     source ends its rows where an LF source does.
  2. *A name* counts only as a whole identifier (`names_whole_identifier`) in the code of a
     row's lines: not preceded or followed by a letter, a digit or an underscore, and not in a
     comment (a row's lines below a block comment left open are not read). A row that names
     `RenderSliverFloatingExtentHeader` then does not cover `RenderSliverFloatingHeader`, and
     `// RenderX is covered elsewhere` covers nothing. A name inside a string literal counts:
     by convention a row that names a type in a string, such as an assertion message,
     exercises it.
  3. *A file* counts only when it is mounted (`is_mounted`): its two mount lines are consecutive
     at column 0 and the first is compiled (`compiled_at_top_level`). The rule, shared with
     rows, refuses an item whose nearest code above (blank lines skipped) does not end an item
     (`;` or `}`) or is an attribute (starts with `#[`, a one-line `#[attr] item;` included),
     and every item below the first line that opens a block comment which does not close on
     that line (`first_block_comment`; an opener with another inside it before its closer is
     read as open, since block comments nest); the catalog's failure names that line. An item
     on the opener's own line counts, read up to the opener; mount lines are matched whole, so
     a mount line never carries one.
     *Limits of a text guard*, which the root and the family files keep to. Column 0 is read
     as the top level of the file: rustfmt, which CI's format check holds, indents the items
     inside an item, but not the contents of a string literal, a macro invocation's body or a
     `#[rustfmt::skip]` item, so a row or mount line written at column 0 inside one of those is
     indistinguishable from code; literal guard input is written on one line with `\n`
     escapes. Strings are not told apart from code: a `/*` inside a string that its line does
     not close reads as an opener (every row below stops counting, and the catalog names the
     line), so a string spells it through `BLOCK_COMMENT_OPENER`; a `//` inside a string reads
     as a line comment, which refuses the item right below and hides a block comment opened
     after it on the line. The rule that keeps both out: no string in a code line of the root or
     a family file holds a `/*` its line does not close, and none holds `//` followed later on
     its line by a block comment.
     The directory is `FAMILY_DIRECTORY`, which `mount_lines` and `family_directory()` read
     and the default arm of `family_files!` spells as a literal for `include_str!`
     (`the_family_macro_reads_the_family_directory` holds the two equal).
     `family_files_are_mounted_and_listed` reads the directory (`family_directory()`: the
     run's `CARGO_MANIFEST_DIR` first, so a relocated nextest archive finds the sources, the
     compile-time path as the fallback) and fails for a file not in `FAMILY_FILES`, a listed
     name with no file, and a listed file that is not mounted. A directory that does not exist
     is the empty set (git stores no empty directory); one that cannot be listed for another
     reason fails with its path; the stems are sorted. CI's unmounted-tests step globs
     `tests/*.rs` only, so this test is the rung for the subdirectory (ADR-0303: a test of the
     owning crate).
- **The guard is tested on text**, so the change has tests that fail without it before any
  family file exists: `the_guard_counts_a_pub_row_of_a_family_file` (visibilities, CRLF),
  `the_guard_ends_a_row_at_its_own_end` (one-line rows, with and without a line or block
  comment after them, a closing `}` with a comment or trailing whitespace, both of rustfmt's
  brace lines below a wrapped signature, a name only in a comment against a name in a string),
  `the_guard_skips_a_row_the_compiler_does_not_build` (an attribute over it, a block comment
  opened at a line's start, after code or nested, against one closed on its line and a row on
  the opener's own line), `the_guard_refuses_a_name_inside_a_longer_one`,
  `the_guard_refuses_a_family_file_that_is_not_mounted` (every refused placement, the block
  comments among them, and each message of `mount_problems`),
  `the_mount_check_takes_a_missing_directory_as_no_files`,
  `the_mount_check_refuses_a_directory_it_cannot_list` (their scratch directories are
  `tempfile::tempdir()`, removed with their contents on drop), `the_mount_check_sorts_the_stems`
  (over an unsorted list, through `rs_stems`), `a_family_entry_is_the_file_its_name_mounts`
  (the pair the macro expands to; the import is the compiler's, above),
  `the_family_macro_reads_the_family_directory` and
  `coverage_map_lists_every_render_object_type` (the header's coverage map names each type of
  `RENDER_OBJECT_TYPES` once, so the map is checked against the list instead of copied).
- **What each later task still edits in the root.** One line in `RENDER_OBJECT_TYPES`, and the
  first task of a family adds its two mount lines, its name in `family_files![..]` and its
  `family_*` test. These are one-line, order-insensitive edits; a rebase resolves them
  mechanically.
- **Document.** `docs/testing.md` and the crate README link `RENDER_OBJECT_TYPES` and carry no
  count of it (AGENTS.md, "One source per fact").

## W2. The shown answer, starting with the overflow clip

Before the first task, `layout/stack.rs` (two objects), `wrap.rs`, `fitted_box.rs`,
`animated_size.rs` and `constraints_transform_box.rs` each kept `has_visual_overflow: bool`,
reset it at the start of `perform_layout`, and clipped in `paint` only, so semantics and input
regions were not cut; `animated_inset.rs` kept a private flag of its own that a failed pass
left stale. `RenderToolbarItems` still clips its paint from such a flag (its gap entry).

- **Shape, first task.** The `shown` module of [design.md](design.md), "The shown answer", is
  built here with `OverflowClip`. The seven objects each hold one. Their `lay_out` returns the
  size with "a child overflows" as a value (`OverflowClip::leaves` for a child placed by
  offset), and `perform_layout` is `begin`, `lay_out`, `commit(ctx, ..)`; `paint` clips only
  when `clip(behavior, size)` is `Some`, and `describe_approximate_paint_clip` returns the same
  value for every child. The bool fields and their resets are gone.
- **The public accessor stays.** `has_visual_overflow()` on each object returns the record's
  bool, and `RenderAnimatedInset` gains one. Its meaning is unchanged where a layout succeeds;
  after a layout that fails, that a descendant degraded or whose size the walk refused, it
  reports `true`, the state `begin` wrote. `flui-testing` reads it
  (`crates/flui-testing/src/widgets.rs`); `flui-rendering`'s `docs/TESTING.md` shows how a test
  reads it.
- **Shape, second task.** `SliverParts` lands with every lazy sliver `main` has:
  `RenderSliverCarousel` moves from its private `Shown` table, and `RenderSliverList`,
  `RenderSliverFixedExtentList` and `RenderSliverGrid` stop asking
  `PinnedChildren::is_pinned_slot` in `paint` and `hit_test`. Each announces the slots
  `PinnedChildren::lay_out` lays out on its pass; `slots`, `is_pinned_slot` and `clear_slots` are
  deleted. Two behaviours change: the three slivers paint and hit only the children their last
  layout showed and publish those and the ones it announced, where they painted and hit every
  attached child but
  the pinned and let the semantics walk publish every child it saw placed, and after their own
  failed layout they show nothing until one succeeds. Their rows and ADR-0265's tests are the
  check. The carousel's `describe_semantics_clip` keeps returning `SemanticsClip::Bounds` for
  an item's mask.
- **What an overflow clip does to semantics** is what any authored clip does
  ([design.md](design.md), "Which clip hook"): the overflow objects report through the paint-clip
  hook, as `RenderClip` does, and add no semantics-clip override. R2 holds that by comparison,
  not by a rule of its own: an object with an overflow clip publishes what the same children
  under a `RenderClipRect` of the box publish, alone and under a scrollable.
- **Hit testing** is unchanged and now stated: an overflowing child is hit only inside its
  parent's box, clipped or not (R2, #19445).
- **Breaks.** None in public API: the fields are private, the accessors stay and
  `PinnedChildren` is private to the `sliver` module. One visible change of behaviour: after a failed, degraded or refused layout
  `has_visual_overflow()` is `true` and a lazy sliver's children are neither hit nor
  published until a layout succeeds.
- **Alternatives** are those of the seam ([design.md](design.md)).
- **Mapping decisions to record:** the contract of the shown answer with its three states
  (rewriting "Lazy slivers lay out a pinned child outside the band"); the hit rule of an
  unclipped overflow.

## W3. The sliver pass-through base and the maximum paint rectangle

Seven slivers pass layout through to one child by hand (`sliver_semantics.rs`,
`sliver_ignore_pointer.rs`, `sliver_opacity.rs`, `sliver_offstage.rs`,
`sliver_animated_opacity.rs`, `sliver_constrained_cross_axis.rs` and, in `proxy/`, the sliver
half of `subtree_anchor.rs`): `Arity = Single`, `ParentData = SliverPhysicalParentData`,
`SliverGeometry::ZERO` without a child, otherwise the child's geometry. Six lay the child out
under their own constraints; `sliver_constrained_cross_axis.rs` rewrites `cross_axis_extent`
for the child and sets `geometry.cross_axis_extent`. Six hit-test the child at its layout
offset. `sliver_offstage.rs` forwards the position it was given instead (the walk's override
path): the layout-offset walk derives the child's position from the child's paint offset and,
in a reversed axis, from both paint extents, which can differ from the forwarded position by a
rounding, so moving it would change where its child is hit. W4, W5 and W11 add five more.

- **Shape.** A module `sliver/pass_through.rs` *(proposed)*, crate-visible so the anchor in
  `proxy/` reaches it, with the two rules as functions the proxies call from their own
  `perform_layout` and `hit_test`; the offstage sliver calls the layout rule only. The layout
  function takes the constraints to give the child as a parameter, so the cross-axis proxy
  passes its narrowed ones and adjusts the returned geometry itself.
- **`MaxPaintRect`** *(proposed, `pub(crate)`, `sliver/max_paint_rect.rs`)*: the rectangle W4
  and W5 need, computed from the constraints and the committed geometry at the end of layout.
  Its rule, transcribed from Flutter's `RenderSliver.getMaxPaintRect`
  (`rendering/sliver.dart`):
  - empty for zero geometry;
  - main-axis length is the geometry's maximum paint extent, and where that is infinite,
    `constraints.scroll_offset + geometry.cache_extent + constraints.cache_origin` (the
    geometry's cache extent, which is finite), so the rectangle is finite;
  - the leading edge is at minus the scroll offset clamped to
    `0 ..= scroll_extent - max_scroll_obstruction_extent`;
  - the cross-axis length is `geometry.cross_axis_extent` where the geometry states one, and
    the constraints' cross-axis extent otherwise;
  - for the axis directions left and up (after the growth direction is applied) the rectangle
    is flipped about the paint extent.
- **Migration.** The seven existing proxies move to the functions in the same change, with no
  behaviour change (their harness rows are the check).
- **Alternative: a generic `RenderSliverProxy<B>` with a behaviour trait,** as `RenderClip<S>`
  is generic over its shape. The seven objects differ in which hooks they override (paint
  effects, semantics, hit testing, cross-axis constraints, identity), so the behaviour trait would
  re-declare most of `RenderSliver` with defaults, and every public name would become an alias
  the export guard must special-case. Rejected: two shared rules do not pay for a second trait.
- **Alternative: leave them hand-written.** Twelve copies of the childless rule. Rejected.

## W4. Sliver clips

- **Shape.** `RenderSliverClip<S: SliverClipGeometry>` (`sliver/sliver_clip.rs`), with aliases
  `RenderSliverClipRect = RenderSliverClip<Rect>` and `RenderSliverClipRRect =
  RenderSliverClip<RRect>`.
  `SliverClipGeometry` is a sealed trait of the sliver module, not built on `ClipShape` of
  `proxy/clip.rs`, since `proxy` imports `sliver` and the modules import one way (ADR-0081 §5):
  a sliver clip needs the shape built over a rectangle from its corners, its bounds, a copy moved
  to new bounds, the extent that may slide under an overlap, its containment and its paint clip.
  `Arity = Single`, `ParentData = SliverPhysicalParentData`. `ClipOverlapBehavior {
  None, FollowEdge, PreserveShape }` (`#[non_exhaustive]`) beside it; the default is
  `FollowEdge`, as in Flutter. The generic root joins the three the export guard already
  excludes.
- **Layout.** Pass-through (W3), then the clip is committed as the object's shown answer,
  `ShownClip` ([design.md](design.md), "The shown answer"), whose keeper runs the shared row: the
  shape built over `MaxPaintRect`, with its leading edge moved to the overlap origin when the
  behaviour is not `None`. With `flexible = max(0, inside_extent - max_scroll_obstruction_extent)`,
  the origin is `flexible - scroll_offset` clamped to `-flexible ..= max(0, overlap)`; Flutter's
  `getClipOriginForOverlap` writes the lower bound `-min(flexible, scroll_offset)`, which gives
  the same origin, since where the two differ the unclamped value is above both. The moved edge
  stops at the opposite edge, so a shape left with nothing is empty, not inverted.
  `inside_extent` is the clip's main-axis extent for `FollowEdge` and, for `PreserveShape` on a
  rounded clip, the extent between its corners at the radii as drawn (`RRect::normalized`),
  which is what makes the corners slide instead of being sheared. A negative radius is a square
  corner. The moved shape keeps its radii under both. For a rectangle the two behave alike. A
  shape that is not finite (a corner radius, or a cross axis a parent hands on unbounded) is kept
  as no shape: nothing is shown while the behaviour clips, and the child is shown whole at
  `Clip::None`. The behaviour tests of R3 are the contract.
- **Paint.** `ctx.with_clip` around `paint_child`, from the committed shape at the object's clip
  behaviour; nothing when the clip is empty, and the child unclipped at `Clip::None`.
- **Hit test.** A point outside the committed shape is rejected before the child is asked (the
  rounded shape's containment, not its bounding rectangle), inclusive on every edge until
  ADR-0098 §3 is built.
- **Semantics, regions.** `describe_approximate_paint_clip` returns the committed shape's
  bounding rectangle, none at `Clip::None`, and the seam's rule for an authored clip follows
  ([design.md](design.md), "Which clip hook").
- **Seams between neighbours.** R3's readback rows draw two clipped slivers of one colour and
  sample the boundary row, at a whole-pixel scroll offset, which CI and the nightly platforms
  run, and at a fractional one. The object does not snap: ADR-0098 §6 puts snapping in
  `flui-engine`, in raster-target coordinates, on edges and only under a translation and a
  positive axis-aligned scale, and a render object knows none of that. The fractional row shows
  a seam on lavapipe, for the boxes at `Clip::None` as for the clips, and is listed in
  `docs/gaps.md` with the failing row.
- **Widgets.** `SliverClipRect::new(sliver)` and `SliverClipRRect::new(border_radius, sliver)`
  with `.clip_behavior(..)` and `.overlap_behavior(..)`
  (`crates/flui-widgets/src/scroll/`). Flutter's custom `clipper` is not offered for slivers in
  this spec: `RenderClip<S>` has one for boxes, and no report asks for the sliver form.
- **Alternative: two hand-written objects,** as Flutter has. They differ only in the shape;
  `RenderClip<S>` already made that a parameter. Rejected.
- **Alternative: a boolean `clip_overlap`,** the form of Flutter's first proposal (PR #179003).
  It cannot say what a rounded corner does at the moving edge. Rejected.

## W5. Decorated sliver

- **Shape.** `RenderDecoratedSliver` (`sliver/sliver_decorated.rs`) with a `BoxDecoration` and a
  `DecorationPosition`, which moves from `proxy/decorated_box.rs` to a module of its own
  (`decoration_position.rs`) since `proxy` imports `sliver` (ADR-0081 §5). Pass-through layout
  keeps the `MaxPaintRect` of the pass, and paint calls `decoration.paint(ctx.canvas(), rect,
  DecorationPaintOptions::default())` over it, before or after the child. Hit testing and
  semantics are the child's. No `anti_alias`: `RenderDecoratedBox` keeps it for `ColoredBox`,
  which has no sliver form, so no widget would set it.
- **Why `MaxPaintRect` and not the paint extent.** The rectangle starts at minus the scroll
  offset and has the whole scroll extent, so a rounded corner is at the sliver's real end
  (#107498), and the overlap and both axes are in its rule. A pinned child changes the
  geometry's obstruction, which the clamp of the leading edge reads (#179801).
- **Shadows.** The decoration paints inside the viewport's clip, which the viewport pushes while
  its content overflows. The scroll view's `clip_behavior` is the caller's switch (R4,
  #156819); the object adds none.
- **Widget.** `DecoratedSliver::new(decoration).child(sliver).foreground()`, the form
  `DecoratedBox` has, since the child is optional (the render object paints nothing without
  one); `DecorationPosition` is not in
  `flui-widgets`' API.
- **No alternative considered:** the object is `RenderDecoratedBox` with a different rectangle.

## W6. Composition widgets and the overflow bar

- **`BlockSemantics`** *(proposed, `crates/flui-widgets/src/semantics/`)* builds a `Semantics`
  with `block_previous_siblings`. No render object: ADR-0226 made the barrier a property of the
  configuration, and `RenderSemanticsAnnotations` carries it. The sentence that defers
  `BlockSemantics` in `packages/flui-material/src/drawer.rs` is corrected in the same change;
  ADR-0020's "Not carried" line lists what the modal route carries and stays. Removing the
  barrier republishes the earlier siblings; R9's restore test holds that they return under the
  ids and with the text they had. Whether a platform adapter announces a returning live region is
  the adapter's: AccessKit's Windows and macOS adapters raise a live-region event for a named
  live node that is added, and a barrier that removes nodes cannot prevent it (R9's record,
  #166258).
- **`SliverVisibility`** *(proposed, `scroll/sliver_visibility.rs`)* composes `SliverOffstage`,
  `SliverOpacity` (whose render object has `always_include_semantics`), `SliverIgnorePointer`,
  `TickerMode`, the sliver form of `ExcludeFocus` and a replacement sliver, with the builder
  methods `Visibility` has (`maintain_state`, `maintain_animation`, `maintain_size`,
  `maintain_semantics`, `maintain_focusability`, `maintain_interactivity`). A hidden retained
  sliver gives up focus as a hidden `Visibility` child does. Flutter has a private render
  object for it; FLUI has every part as a sliver proxy already.
- **`RenderOverflowBar`** *(proposed, `layout/overflow_bar.rs`)*, `Arity = Variable`,
  `ParentData = BoxParentData` (what `RenderWrap` uses). Children are laid out under the bar's
  constraints loosened, as Flutter's are, so no child is wider than the bar may be; if their
  widths plus spacing fit the maximum width they form a row aligned by the
  main-axis alignment, otherwise a column with `overflow_spacing`, `overflow_alignment` and a
  vertical direction. The intrinsic heights decide the branch by a row of the children's maximum
  intrinsic widths, each bounded by the width (an intrinsics query has no child dry layout, so a
  child that breaks narrower than that bound can make them answer the column where the layout
  takes the row), and the dry layout is the layout without placement. The baseline is the
  highest child baseline where the child is placed, in the layout and the dry baseline alike,
  and a negative or non-finite spacing is taken as 0, so no two children overlap. Widget
  `OverflowBar`.
  Flutter keeps this object private; FLUI exports it because `flui-widgets` cannot reach a
  private type of another crate.
- **A flex child under an overflow bar** (#188272). The parent data type is `BoxParentData`, so
  a widget that contributes `FlexParentData` (`Expanded`, `Flexible`, `Spacer`) meets the
  composition diagnostic `flui-view` raises when a `ParentDataView`'s type differs from what
  its render parent stores (`crates/flui-view/src/tree/element_tree/mounting.rs`, "the same
  failure in debug and release"), naming the widget and the parent it belongs under. Nothing
  is added; R9's test pins it for the bar.
- **Alternative: `RenderWrap` with one run and a fallback direction.** A wrap breaks a row into
  several runs; the bar switches the whole axis. Two rules in one object. Rejected. The wrap
  that stops (W22) and the bar stay separate for the same reason.

## W7. `RenderImage` paint properties

`RenderImage::paint` calls `self.placement.paint(ctx.canvas(), rect, image, natural, filter,
paint)`, where `filter: Option<ColorFilter>` carries the tint and the inversion and `paint:
Option<&Paint>` the opacity and the filter quality. `Image` has a builder for each: `color`,
`color_blend_mode`, `invert_colors`, `opacity` and `filter_quality`.

- **Ungated half.** `color: Option<Color>` with `color_blend_mode` becomes `ColorFilter::Mode`
  in the `filter` argument; `opacity` becomes the alpha of the `Paint` argument. Both are
  setters on `RenderImage` that mark paint, and builder methods on `Image`. The default blend
  mode is source-in, as in Flutter, so a tint keeps the image's transparent pixels (#12990);
  the builder's documentation names the modes that fill them.
- **Gated half.** `invert_colors` applies after the tint, as Flutter 3.50.4's Impeller wraps a
  paint's colour filter in its inversion (`impeller/display_list/paint.cc`). A tint in an
  arbitrary blend mode followed by an inversion is not one `Matrix`, so `flui-painting` gains
  `ColorFilter::ModeThenMatrix`, a blend and then a matrix over its result, which the image
  shader of `flui-engine` draws as one uniform and a filter layer draws as two fused stages.
  `RenderImage` hands the tint, the inversion or both to `ImagePlacement::paint` as that one
  filter. `filter_quality` needs no payload field: every image op samples by the
  `filter_quality` of its `Paint` (ADR-0457), which `RenderImage` already sets, so
  `ImageRegionPlacement`, `image_placement.rs` and the sampler are unchanged.
- **Intrinsics before the image resolves** (#32116): R10's row runs first; if `RenderImage`
  answers a non-finite intrinsic today, the fix is in the ungated half.
- **Centre slice in a small destination** (#27827): the first step of the ungated task runs the
  case against `Image::center_slice` and records the result under the task; a defect found is
  fixed there or listed in `docs/gaps.md`.
- **Alternative for inversion: wrap the image in W13's subtree filter.** It allocates a layer
  for what is a per-draw colour operation. Rejected unless the composed `ColorFilter` is
  refused.
- **Breaks.** None; new setters.

## W8. Varied-extent list

- **Shape.** `RenderSliverVariedExtentList` *(proposed, `sliver/sliver_varied_extent_list.rs`)*
  joins `LazyMultiBoxRender` (`Arity = Variable`, `ParentData =
  SliverMultiBoxAdaptorParentData`). In `flui-view` that is not a line: each of the four lazy
  slivers has its `LazyMultiBoxRender` implementation and its configuration type as a block
  of `crates/flui-view/src/element/sliver_adaptor.rs` (2,159 lines). The new list's block and
  its `pub type SliverVariedExtentList = SliverMultiBoxAdaptor<RenderSliverVariedExtentList>`
  go in a file of their own beside it. Its configuration holds an
  `Rc<dyn ItemExtentDelegate>`.
- **The delegate** *(proposed, `sliver/item_extent.rs`, in `flui-objects`)*:

  ```rust
  pub trait ItemExtentDelegate {
      fn extent(&self, index: usize, dimensions: &ItemExtentDimensions) -> f64;
      /// False when `extent` ignores the dimensions, so a resize asks nothing again.
      fn depends_on_dimensions(&self) -> bool { true }
      fn should_relayout(&self, old: &dyn ItemExtentDelegate) -> bool;
  }
  ```

  the shape of `SliverGridDelegate`. `ItemExtentDimensions` *(proposed, `#[non_exhaustive]`)*
  has the viewport main-axis extent and the cross-axis extent, and deliberately not the scroll
  offset or the preceding scroll extent Flutter's `SliverLayoutDimensions` has: with them an
  answer changes on every scroll and cannot be kept.
- **Offsets and layout.** The offset index of [design.md](design.md): a `Virtualizer` driven
  through `walk_virtualizer_band` with the authored extent source. For an index the walk
  reaches that the index has not been told, the source asks the delegate, validates the
  answer (finite, not negative; otherwise the layout fails with a contract violation, which
  names no index:
  [gaps](../../../gaps.md#a-lazy-slivers-refusal-of-an-authored-extent-does-not-name-the-index-in-its-error))
  and stores it. The child is laid out tight on the main axis at the stored extent, read back
  with `extent_of`, never recovered from two offsets and never replaced by the child's own
  size. An item whose answer is zero takes no room, so the walk neither builds it nor counts
  it against the band's limit.
- **Every writer of the index** ([design.md](design.md), "One owner, every writer"). A change
  of delegate (`should_relayout`), or of dimensions when `depends_on_dimensions` is true, is
  `invalidate_from(0)`, made by the next layout at its own scroll offset. The lazy element's
  `set_item_count` is the count's one source, and the walk's `set_count` at the start of a
  pass repeats it. An index whose builder answers `ChildLayout::NoChild` ends the list there,
  as it does for `SliverList`: the count the element reports next is the truth. The adaptive
  default estimate applies only to items not yet asked, and a pass that leaves every item
  answered sets it to the mean of every answer, for the items a larger count adds. Each
  answer the walk asks is charged to the item visible at the scroll offset of the layout that
  asks. A change of answers (an invalidation, or the eager pass after a count change) is
  owned by the list's answer settlement (`answer_settlement.rs`), which the tree shares. A
  layout takes its point at its own scroll offset, on the rows as the last layout laid them
  out, before the first answer moves (the first visible item's leading edge, the list's end
  when the viewport is past it, nothing at the list's start or before a layout has shown the
  list), and the correction is how far the answers moved that point: returned once, alone
  before the walk or on the walk's geometry, and kept by the viewport whatever becomes of
  its pass. A layout that a refusal or a panic stops keeps its point, and the next layout
  measures from it while its offset names the same row; a jump made in the frame of a
  change keeps the row the jump's offset names (ADR-0417).
- **Pinned rows.** A pinned row outside the band whose answer the index does not hold is
  asked once and laid out at that answer, kept beside the index since a pin moves no offset
  (ADR-0265 §2); a band that reaches the row later stores the held answer without asking.
- **Readers.** The list is born on `SliverParts`: its band children are parts and its
  ADR-0265 pinned slots are announced. It has no `is_pinned_slot` call to remove.
- **The count, and how much one layout asks.** `LazyMultiBoxRender::create` takes a `usize`,
  and an `ItemCount::Unknown` source that probes as endless arrives as `usize::MAX`.

  | Count | A layout asks | Scroll extent |
  |-------|---------------|---------------|
  | Known, at most `EAGER_EXTENT_LIMIT` | Every index not yet answered, so all of them in the first layout and after an invalidation | `Extent::Exact` from that layout on |
  | Known, above the limit | Its window; the rest are estimated at the mean of the answers | `Extent::Estimated` until all are asked; an anchor correction keeps the visible items in place |
  | Endless (`usize::MAX`) | The same, and the window is bounded | Estimated |

  `EAGER_EXTENT_LIMIT` *(proposed, in `item_extent.rs`)* is a budget of delegate calls in one
  layout. It is a constant of this list, set by a perf scenario held by
  `flui_testing::perf::Baselines` (ADR-0396), 10,000 until the scenario exists. It is not
  `MAX_UNBOUNDED_WINDOW_CHILDREN`: that constant (1,000,000, `sliver_grid.rs`) bounds a window
  whose end is unbounded, its documentation says it is "deliberately NOT a 'large grids are
  too slow' budget", and it stays where it is with that meaning.
- **What a resize costs.** With a delegate that depends on the dimensions, a change of
  dimensions invalidates every answer, and each layout of a continuous resize asks again: at
  most `EAGER_EXTENT_LIMIT` calls in the eager case, the window otherwise. That is the bound
  the limit exists to set: the perf scenario sizes it so that one eager layout fits its
  stated share of a frame, and a resize frame is one such layout. A delegate that returns
  `false` from `depends_on_dimensions` (a table of fixed heights) is asked once per item for
  its life.
  - *Alternative: ask only the window while the dimensions change and fill when they
    settle.* Cheaper frames, but the fill needs a layout nothing asks for once the resize
    stops, and the extent is estimated for as long as the user drags. Rejected while the
    limit holds the cost.
  - *Alternative: keep the stale answers and refine the window.* Rows outside the window
    then sit at extents authored for other dimensions, and the "exact" extent is wrong.
    Rejected.
- **An unbounded main axis** uses `bounded_unbounded_window` as the measured list does. Its
  extent reaches the delegate as `viewport_main_axis_extent`, infinite there, where a delegate
  that reads it still answers a finite extent. Above the eager limit one walk asks at most
  `AUTHORED_BAND_LIMIT` answers it did not hold, over a run of zero extents too.
- **Why the eager case exists.** With every extent known, the scroll extent is exact, the
  scrollbar thumb does not move under the user, and a jump to an offset lands exactly. That is
  why a caller picks this list over `SliverList`. Above the limit the list says in its
  documentation that its extent is provisional.
- **What the walk already does.** The window, child requests (`request_child_build`), the
  retain band (`emit_retain_band`), pinned children (`PinnedChildren`, ADR-0265) and the
  placement hand-off. The fixed-extent list keeps its own arithmetic walk; nothing is
  extracted from it.
- **Placement.** `set_placement` is implemented by `RenderSliverList` and `RenderSliverGrid`
  only. The varied-extent list implements it too, through the walk's `placed` output, so an
  animated list can use authored extents.
- **Widgets.** `SliverVariedExtentList` (builder and delegate) and a `ListView` constructor
  beside `ListView::builder`.
- **Mapping decisions to record:** the two extent sources of the walk (the record "A lazy
  list records only measured extents" is rewritten); the delegate's dimensions omit the
  scroll offset; the three count cases and the eager limit.
- **Alternative: lay the child out loose and compare its size with the answer.** The walk
  unchanged, and an authored extent that a child can contradict on every layout. Rejected.
- **Alternative: keep Flutter's dimensions and walk from zero.** O(n) per layout (#144390).
  Rejected.
- **Alternative: accept only a known count.** Simple and always exact, and it refuses the
  endless feed a varied-extent list is often wanted for (PR #178021). Rejected.
- **Alternative: a second index of prefix sums.** [design.md](design.md), "The offset index".
  Rejected.

## W9. Tree sliver

Flutter's `RenderTreeSliver` extends the varied-extent list, keeps a map of active animations
keyed by a parent index, applies the animation's offset in its index arithmetic and pushes a
clip layer per animation in paint. Its tracker (R6) is a list of the orders of events that map
gets wrong.

- **Shape.** `RenderTreeSliver` *(proposed, `sliver/sliver_tree/`)* joins `LazyMultiBoxRender`
  (its implementation and configuration in a file of their own in `flui-view`, as W8's) and
  holds the offset index of W8. Flutter extends the list by inheritance; here both objects
  drive the same walk with the authored extent source, the tree's adding the indent.
- **One owner.** The widget's state owns the expansion state of every node, the flattened
  roster of rows, and one clock per running toggle. The render object owns one thing across
  layouts, the offset index, a cache of the extents of the roster snapshot it holds. It holds
  no expansion state and no animation, and "Every writer of the index" below is the whole
  list of what changes it.
- **The roster** *(`flui-widgets`)*: the visible nodes in depth-first order, each with its
  depth. It is eager over *expanded* nodes only: a node's children are asked from the
  application's node source when the node expands, and row widgets are built lazily by the
  sliver's element, each under a key made from its node's id so that a row keeps its state
  when rows are inserted above it ([design.md](design.md), "Unverified"). While a block
  collapses its rows stay in the roster as ghosts; when the clock ends they leave it.
- **What the render object reads is a snapshot.** The delegate is a value of the roster at
  one revision, and its answers never change for its life: an edit makes the roster's next
  value (the rows are shared and copied once per edit while a snapshot is held, the cost a
  `Vec` insert already has) and the object reads the one it holds until `update` hands it
  the next. No answer can come from a revision the index has not applied.

  ```rust
  /// One revision of a tree's visible rows. An implementor is immutable.
  pub trait TreeRowDelegate {
      fn len(&self) -> usize;
      fn extent(&self, index: usize, dimensions: &ItemExtentDimensions) -> f64;
      fn depends_on_dimensions(&self) -> bool { true }
      fn depth(&self, index: usize) -> usize;
      fn revision(&self) -> RosterRevision;
      /// The edits after `since`, oldest first; `None` when `since` is of another roster or
      /// the log no longer reaches it.
      fn edits_since(&self, since: RosterRevision) -> Option<Vec<RosterEdit>>;
      /// The row of this revision that holds what `row` of `earlier` held, for a reset;
      /// `None`, the default, keeps nothing in place.
      fn row_of(&self, earlier: &dyn TreeRowDelegate, row: usize) -> Option<usize> { None }
  }
  ```

  `RosterRevision { roster: RosterId, edit }` *(proposed)* is typed per roster: `RosterId`
  comes from a private `AtomicIdMint`, as `OverlayEntryId` does
  (`crates/flui-widgets/src/overlay/entry.rs`), and the edit number from the roster's own
  `IdMint`, so a replaced roster cannot answer for the old one's number. A changed extent
  rule, node source or controller is a new roster, started in `did_update_view`; there is no
  `should_relayout`, and one channel carries every reason to reset. The log is bounded and
  holds `RosterEdit { at, removed, inserted }` *(proposed)*, one per expand or per collapse
  that ended.
- **Every writer of the index** ([design.md](design.md), "One owner, every writer").
  1. A layout's first step. `update(config)` only replaces the revision the object holds;
     the next layout asks it for the edits since the revision the index applied and applies
     them as `Virtualizer::splice`, in order, so several toggles in one build are several
     splices and the index between two layouts holds the rows as the last one laid them out.
     The correction is the settlement's (W8): the layout takes the row its scroll offset
     names on the rows and reveal fractions of the last layout, each splice moves that row
     with its index, and the layout returns how far the rows as laid out now moved it, as
     the scroll offset correction of a pass that does nothing else
     ([ADR-0417](../../../adr/ADR-0417-a-structural-edit-is-corrected-by-the-measured-move-of-the-shown-row.md),
     which supersedes ADR-0051 decision 1's sum of the splices' corrections and, for a sliver
     whose rows its offset index does not place, its in-pass accumulator, since both are in
     the index's coordinates and wrong by what the blocks above hide while a reveal runs).
     The viewport lays out
     again at the corrected offset, so the row at the top of the window stays where it is.
     `None` is a reset: `set_count(len)` and `invalidate_from(0)`, after which the revision's
     `row_of` says where the recorded row went, so a new roster and a log outrun by its edits
     keep the top row by its node. Afterwards the index's length must equal the snapshot's
     `len()`; a mismatch is a reset with a diagnostic, never an index used at the wrong length.
  2. The authored source, in the walk: `set_measured` for a row not yet asked, and the
     re-store of the first visible row that hands over the anchor.
  3. A change of dimensions when `depends_on_dimensions` is true: `invalidate_from(0)`.
  4. The walk's `set_count` at the start of a pass. The tree passes its snapshot's `len()`,
     which the layout's first step has already made the index's length, so it changes nothing.
  5. The lazy element's `set_item_count`, its clamp included. The tree ignores it: the
     count's one source is the snapshot, which the same build produced.
  6. The walk's truncation on `ChildLayout::NoChild`. The tree requests a row that has no
     child (`request_child_build`), which answers `Scheduled` or `Unwired` and never
     `NoChild`, so this writer never runs for the tree.
  7. The adaptive default estimate, which moves only rows not yet asked.
- **What the render object is given.** Its `Config` holds:
  - `Rc<dyn TreeRowDelegate>` *(proposed)*, above. The lazy family's parent data type is
    fixed by the trait, so a row's depth cannot live there as Flutter's
    `TreeSliverNodeParentData.depth` does;
  - `TreeIndentation` *(proposed)*: a newtype over logical pixels per level with `try_new`
    refusing a negative or non-finite value. Flutter's `TreeSliverIndentationType` (standard,
    none, custom) becomes two constants and the constructor;
  - a bounded list of `TreeReveal { rows: Range<usize>, progress }` *(proposed)*: the rows of
    one animating block and the animation whose value in `0.0 ..= 1.0` says how much of the
    block is uncovered. The object samples `progress` in layout, the way the animated proxies
    sample theirs (`crates/flui-objects/src/animation_sample.rs`), and is marked for layout
    when it ticks.
- **The reveal map.** `RevealMap` *(proposed, private)* is built at the start of layout from
  the reveals and the offset index. For a reveal with rows `a..b` and sampled value `t`, let
  `E` be the block's extent (the sum of its rows, with each nested reveal counted at its own
  uncovered extent). From that one value:
  - the block's layout extent is `t · E`: rows after it are placed `(1 − t) · E` earlier, and
    the scroll extent shrinks by the same amount;
  - the block's rows are shifted by `−(1 − t) · E`, so they slide out from under the parent
    row;
  - the block's clip is the main-axis range from its start (the trailing edge of the row before
    `a`, after the shifts of enclosing blocks) to `start + t · E`.

  Reveals are laminar: two blocks are disjoint or one contains the other, because each is a
  subtree. A row's shift is the sum over the blocks that contain it and its clip the
  intersection. The map is piecewise linear, so the scroll window is mapped back through it
  before the walk and the placed rows forward after it, in O(reveals) per row.
- **No sentinel.** A reveal is addressed by its row range. Nothing in the object names a parent
  index, and where a row may be absent the type is `Option` (PR #188626: `parentIndex == 0`
  meant two things).
- **Layout.** A row is laid out with the cross-axis extent left after its indent and placed at
  the cross-axis start plus the indent, so in a right-to-left context it indents from the
  right. The indent and the reveal shift are the row's committed paint offset; the clips are
  committed through `SliverParts`. All four axis directions work.
- **Paint, hit test, semantics** read the shown answer: a row under a reveal clip takes no hit
  where it is clipped, and a row wholly outside it is not shown (PR #194172). The reveal clip
  is in the sliver's paint coordinates, which already include the scroll offset, because it is
  derived from committed row positions.
- **Toggles.** A toggle with no duration changes the roster and creates no reveal (#153889†). A
  second toggle of a node whose reveal runs reverses its clock; the roster does not change
  until the clock ends at zero. A collapse of a parent over an animating child adds an
  enclosing reveal; when the parent's clock ends, the roster drops the block and the owner
  drops every reveal inside its range. Replacing the tree drops every reveal. A cap bounds the
  running reveals; a toggle past it completes the oldest at once.
- **Cost.** A toggle at row `i` is one splice, O(log n) plus the runs it touches, and the
  delegate is asked only for the rows it added, as the window reaches them
  ([design.md](design.md), "The offset index"). The tree waits on that fix.
- **Semantics.** The widget wraps each row in a `Semantics` carrying level, position, set size
  and expanded state; the render object adds none.
- **Widget.** `TreeSliver` *(proposed)* with a node source (children on demand), a controller
  for expand and collapse, a row builder and the indentation. A controller drives one tree
  at a time and is handed over when a tree replaces another in one build. A row of an
  animating block takes no focus, since the reveal may hide it whole. The block's clock is
  an `AnimationController` of normal behaviour, which the motion clock settles at its first
  sample under reduced motion, the seam the implicit animations use. Keyboard traversal
  follows the focusable list (ADR-0265).
- **Departures from Flutter to record in "Mapping decisions":** a row is laid out in the
  extent left after its indent (Flutter lays it out at the full extent and shifts it, so it
  overflows the trailing edge by its indent); all four axis directions; children on demand;
  the reveal is a layout result; the delegate is a snapshot, and the seven writers of the
  index.
- **Alternative: the render object diffs the old and the new roster.** No log, and an O(n)
  comparison per build over rows that are answers of a delegate, not values the object holds.
  Rejected.
- **Alternative: `invalidate_from(i)` on a toggle.** [design.md](design.md), "The offset
  index". Rejected.
- **Alternative: a reveal at paint time,** by the lazy family's `Placement` (the slide the
  animated list uses) or a displacement of the tree's own. The index would hold every row at
  its final extent, so a splice's own correction would be exact. It moves paint only: the
  scroll extent and every sliver after the tree would jump at the toggle while rows slide,
  and paint, hit testing and semantics would each apply the displacement to the rows after
  the block. Rejected; ADR-0417 weighs it as its option 5.
- **Alternative: Flutter's `activeAnimations` map inside the render object.** Two owners of the
  expansion state, and the orders of events of R6's table. Rejected.
- **Alternative: a column of nested lists.** Not lazy across nodes. Rejected.

## W10. Child-sized headers

The four persistent headers of `sliver_persistent_header.rs` take explicit minimum and maximum
extents and share `PersistentHeaderCore`; the floating ones are
`RenderSliverFloatingExtentHeader<M: FloatingHeaderMode>`. Flutter's three newer headers are the
same three behaviours with extents measured from children.

- **Shape.** Three objects in a new module `sliver/child_sized_header.rs` *(proposed)*, reusing
  the core's geometry rules with a measured extent in place of the authored one:
  - `RenderPinnedHeaderSliver` *(proposed)*: `Single`. The child is laid out with an unbounded
    main axis; its main-axis size is the scroll extent, the maximum paint extent and the
    scroll obstruction; paint origin is the overlap; paint extent is the child's extent capped
    by the remaining paint extent minus the overlap.
  - `RenderSliverResizingHeader` *(proposed)*: `Variable`, the child first and then the
    prototypes its configuration says are present. The child is laid out between the minimum
    and `max(minimum, maximum - shrink)`; the scroll obstruction is the minimum (#162661).
  - `RenderSliverFloatingHeader` *(proposed)*: `Single`, the floating state of
    `RenderSliverFloatingExtentHeader` (effective scroll offset, snap through
    `FloatingHeaderSnapConfiguration` and `SnapCommand`) with the child's extent as the maximum
    and zero as the minimum.
- **The resizing header's maximum.** With a maximum prototype it is the prototype's extent.
  Without one it is the child's maximum intrinsic extent on the main axis, asked through the
  sliver layout context's `box_child_intrinsic`, which `sliver_fill_remaining.rs` already uses.
  The query is asked before any child is laid out, so the layout context's
  `descendant_layout_degraded` after it says whether it failed: the pipeline answers a failed
  query with a stand-in of zero, which is not a measure. A poisoned node also counts a degradation
  when answering an intrinsic query and ancestors skip caching degraded intrinsic answers, so a
  descendant that recovers on resize does not leave a stale zero-based answer cached. A
  measure the walk substituted for a prototype or a pinned header's child (`measure_box_child`
  answers `StandIn`), a failed or untrusted query and a non-finite answer leave the header on
  both extents of its last measured layout, and it writes nothing to its record and reports
  `measured=false` (ADR-0054, "A stand-in is not a measurement"); before any measured layout it
  takes zero for each stand-in, and a maximum below the minimum is raised to it. The resizing
  header's own child is not a measure: over a stand-in for it, the header takes the extent it
  offered. `RenderLayoutBuilder`'s
  intrinsics answer zero without a failure, so such a header takes its minimum as its maximum,
  since an answer below the minimum is raised to it. The widget's documentation says such a
  child needs a maximum prototype. A typed error naming that remedy would need the context to
  hand the query's error to the header, a frozen-crate change.
  - *Alternative: a probing layout* (lay the child out unbounded, read its size, lay it out
    again under the real constraint). `measure_box_child` is a real layout, so this works with
    no new seam; it lays the child out twice on every pass and commits a size the child's
    descendants see between the two. Rejected while the intrinsic query answers.
  - *Alternative: a dry-layout entry on the sliver layout context.* A frozen-crate addition for
    one caller. Rejected.
- **Prototypes are not shown.** They are laid out and have no part in the header's
  `SliverParts`, so they are not painted, not hit and not published (#153014). The widget
  mounts each inside `ExcludeFocus` and a disabled `TickerMode`, as `Visibility` keeps
  `Offstage` content, so they take no focus and run no ticker, and inside the header's
  `HeaderFrame`, so a prototype that reads it is measured in the state its child reads.
- **The element.** No slot-typed multi-child sliver element exists. The widget is a
  `Variable`-arity sliver render view whose children reconcile densely, as `SliverMainAxisGroup`
  is; a dense list has no slot tag, so the render object learns "has a minimum prototype" and
  "has a maximum prototype" from its configuration in `update_render_object`. `flui-view` is
  not touched. The flags and the children are two records of one fact, so layout checks them
  first: the number of children must be one plus the prototypes the flags name, and a
  difference is a typed layout error that states the number the flags name and the number
  found, up to three: the pipeline's error carries a static message, so past three it says
  "more than 3", and a message with any count needs an owned field in `RenderError`, a
  frozen-crate change. No child is read by a
  position the flags imply before that check.
- **What the child can read.** `HeaderFrame::of(ctx)`, an inherited view the header puts
  around its child, returns a `HeaderLayout` (`flui-objects`, re-exported by `flui-widgets`):
  the minimum and maximum extent and whether content is scrolled under the header (the
  overlap or the scroll offset is positive). It is `None` outside a child-sized header and
  before the header's first measured layout has reached the child. The current extent is not in it: it
  is the child's own constraint, which a child reads in the same frame with a `LayoutBuilder`.
  A child that reads it depends on it like on any inherited value.
- **How the child learns it changed.** A pinned header's "content is scrolled under it" flips
  on a scroll that lays out neither the header's child nor anything that repaints it. The
  header is the owner that knows: it writes the frame to the record it shares with the
  widget's state when layout commits, and calls the state's wake when the value differs
  from the last ([design.md](design.md), "A value a frame decided reaches a widget on a
  change"). The state installs the wake when it is created; the wake schedules one
  post-frame callback, which requests the header's rebuild. The state rebuilds with the new
  value and the dependents of `HeaderFrame::of` rebuild with it; a scroll that changes nothing
  wakes nobody. The child follows one frame
  late, which the documentation states. A header whose content must follow in the same
  frame uses the existing persistent header, which builds during layout.
- **Overlap arithmetic.** The floating header's return under a preceding pinned sliver is where
  Flutter's review found a `min` for a `max` (PR #151145). The geometry is written once in the
  shared state machine, and R7's row runs it in both scroll directions and all four axis
  directions.
- **Groups.** `RenderSliverMainAxisGroup` already pulls a pinned child back inside the group's
  remaining extent (its module documentation), so a header leaves with its group (#178808).
  R7's group rows run the three new headers and the existing pinned one in a main-axis group
  and in a cross-axis group after a pinned sliver; a failing row is fixed in the group, which
  is an unfrozen file of `flui-objects`.
- **Reading order.** A pinned header is painted over the content it overlaps and published as
  a sibling before or after it. R7's test asserts the order a screen reader meets; if it fails,
  the header's node takes its place through ADR-0226's reading order, with no new mechanism.
- **What moves.** The floating state machine is lifted out of
  `RenderSliverFloatingExtentHeader` into a private type both families own, in its own file;
  `sliver_persistent_header.rs` shrinks, and its public names do not change.
- **Widgets.** `PinnedHeaderSliver::new(child)`, `SliverResizingHeader::new(child)` with
  `.min_extent_prototype(..)` and `.max_extent_prototype(..)`, `SliverFloatingHeader::new(child)`
  with `.snap_mode(..)`.
- **Alternative: add a "measure the child" mode to the existing persistent headers.** They are
  `Single` and rebuilt during layout through `HeaderShrinkCell`; prototypes need more children
  and no rebuild. One object would carry two arities' worth of rules. Rejected.

## W11. Sliver layout builder and fractional padding

- **Shape.** `RenderSliverLayoutBuilder` *(proposed, `sliver/sliver_layout_builder.rs`)*, a
  pass-through sliver (W3) that, before laying out its child, hands what it was built for to a
  cell implementing `BuildDuringLayoutCell`, the seam of ADR-0017 that `RenderLayoutBuilder`
  and `LayoutConstraintsCell` use for boxes. `SliverConstraintsCell` *(proposed)* sits beside
  `LayoutConstraintsCell`.
- **Element.** `flui_view::element::LayoutBuilder` hard-codes the box protocol, its constraints,
  its cell and its render object. The sliver form is a twin element with its own cell; the
  registry of cells and the fixpoint between layout passes are reused unchanged
  ([design.md](design.md), "One list of listeners"). Making the box element generic over
  protocol, constraints, cell and render object is the larger change for the same behaviour.
- **What triggers a rebuild.** Two constructors, one cell:
  - `SliverLayoutBuilder::new(|ctx, dimensions| ..)` rebuilds when `SliverLayoutDimensions`
    *(proposed: cross-axis extent, viewport main-axis extent, axis direction, growth
    direction)* changes. A scroll does not change it.
  - `SliverLayoutBuilder::of_constraints(|ctx, constraints| ..)` rebuilds when the
    `SliverConstraints` change, which is on every scroll step. Its documentation says so
    (#168064).

  The cell's `needs_build` compares the value the form was built for.
- **A rebuild requested during layout.** Build never runs inside a layout pass: a cell is
  serviced between passes, and `service_layout_builders` rebuilds the dirty elements under a
  builder with it. `commit` clears the cell's edge for the value it built for and nothing else,
  so an element dirtied while the pass ran is still dirty when the fixpoint looks again, and it
  is rebuilt in that frame or the next (Flutter PR #193331 loses it). R8's test holds this for
  both builders with one table: a child that requests a rebuild from inside the layout the
  builder caused, twice in a row.
- **`RenderSliverFractionalPadding`** *(proposed, `sliver/sliver_fractional_padding.rs`)*: pads
  its sliver child at both main-axis ends by a fraction of the viewport's main-axis extent,
  computed in layout from the constraints. `PageView` gains `pad_ends(bool)` (default true) and
  wraps its `SliverFillViewport` in one with the fraction `(1 − viewport_fraction) / 2` clamped
  at zero; the sentence in `page_view.rs` that lists centring as missing is corrected.
- **Why not the builder for `pad_ends`.** A page view scrolls on every frame of a swipe;
  Flutter built it on the builder and reverted for the cost (PR #37024†). The padding is a
  function of the constraints and needs no build.
- **Page arithmetic.** With `pad_ends(false)` the last pages cannot be scrolled to their
  centred offset. The page for an offset is clamped so that the maximum scroll extent maps to
  the last page, and a jump to a page clamps its target to the scroll range (#115755).
  `ViewportFraction::try_new` already refuses a fraction that is not finite and positive
  (#95710).
- **`user_scroll_direction`** (#79250). `SliverConstraints::user_scroll_direction` exists; R8's
  row pins that it is the logical direction in all four axis directions, with no code expected
  to change.
- **Alternative: compose the padding from `SliverLayoutBuilder` and `SliverPadding`.** No new
  object, and a build per resize; acceptable for one caller, but it puts a build-during-layout
  fixpoint under every page view. Rejected.

## W12. Tap regions

Flutter's `RenderTapRegionSurface` wraps the application, caches the hit-test result of each
pointer, and on a down or up event compares it with a registry of `RenderTapRegion`s. FLUI's
hit path is owned by the driver, a `PointerTarget` is data, and a render object's handler does
not see the path. What a render object can do is mark its entry: `RenderBox::targets`
carries a `HitMetadata`, and the gesture binding already reads one kind of it on the path
(`FirstClickTarget`, read by `first_click_route` in
`crates/flui-interaction/src/binding/mod.rs`).

The mechanism is the tap ADR's to decide ([design.md](design.md), "ADRs this spec needs"):
[ADR-0424](../../../adr/ADR-0424-a-tap-is-classified-against-the-regions-on-the-path-of-its-down-by-the-binding.md),
`Accepted (2026-12-09)`. This section is its brief: the shape this spec holds fixed, and the
scenarios the ADR answers with a type or a named test. Where the ADR chose among the forms a
point left open, the point says which. The ADR lists what it leaves open under "Open
questions"; the last list of this section names those points. The tasks build what the ADR
accepts.

### What the spec holds fixed

Each point names the section of the ADR that decides it.

- **The event** *(proposed, `flui-interaction`; ADR §1)*:

  ```rust
  #[non_exhaustive]
  pub struct TapRegionEvent {
      pub phase: TapPhase,
      pub contact: TapContactId,
      pub buttons: PointerButtons,
      pub origin: TapOrigin,
  }

  #[non_exhaustive]
  pub enum TapPhase { Down, Up, Cancel, Tap }

  #[non_exhaustive]
  pub enum TapOrigin { Pointer(PointerKind), Semantics }
  ```

  A region that hears a contact's `Down` hears exactly one `Up` or one `Cancel` for it,
  whatever ends the contact, a close that preserves a failure apart. `contact` is one value
  from the `Down` to its terminal, minted by the registry, so a region that keeps a pressed
  state per contact clears the right one when two contacts are down. `buttons` is latched at
  the `Down` and is the same set in every phase (#136706). `Tap` follows an `Up` whose
  contact never exceeded the hit slop of its pointer kind
  (`GestureSettings::exceeds_hit_slop(kind, delta)`), latched by the first move that exceeds
  it, so a contact that leaves and returns is not a tap. `Tap` is kinematic, has no bound on
  its duration and is independent of the arena's verdict: a region learns of a tap whoever
  won the contact. The one arena fact it reads is a hold on the down (scenario 8). A drag
  reports `Down` and `Up` and no `Tap` (#138190). A field and a popup route act on `Tap`. A
  region hears the `Down` after the route's targets have heard it, and the `Up` and the `Tap`
  before the route's dispatch of the up. A host action without a contact (a status-bar tap,
  #175606) gets a `TapOrigin` variant when a host first produces one; none is delivered as a
  pointer at an invented position.
- **One registry, owned by the binding** *(proposed, `flui-interaction`, `TapRegionRegistry`;
  ADR §2)*: the `GestureBinding` creates it, and the presentation's assembly passes the same
  `Rc` to the `BuildOwner` through the constructor that takes the focus manager.
  `LifecycleContext::tap_regions()` *(proposed, `flui-view`)* is infallible like
  `focus_manager()`. `TapRegion` registers once, in `create_state`, and holds the
  `TapRegionRegistration` whose `Drop` removes the region. A region is its registration: an
  entry is a `TapRegionId` and a `Weak<dyn TapRegionCell>`, and the registry stores no group,
  no callback and no flag. The state writes its cell from its view at each build, and the
  registry reads the group and the consume flag from the cell when a record is built, so a
  view rebuilt with another group, callback or flag is the same region. A group belongs to
  the state that minted it (`TapRegionRegistry::mint_group()`). State only the owner thread
  touches (`Rc`, `RefCell`); callbacks run through `flui_foundation::panic::commit` with the
  borrow released, members are told newest registration first, and the registry is never
  borrowed across a call into a cell. There is no surface widget and no surface render
  object.
- **`RenderTapRegion`** *(proposed, `flui-objects`, `interaction/tap_region.rs`)*: a proxy box
  whose `metadata()` is its `TapRegionMember` and which joins the hits below it
  (`joins_hits_below`), so a region under another is still on the path. It is on the path
  wherever the point is inside its box, whether or not its child takes the hit (#112924). It
  writes its `RenderId` into the `SubtreeAnchor` its state's cell holds, on attach, and
  clears it on detach, so liveness reads the object that is in the tree now.
  **`RenderTapRegionScope`** *(proposed, beside it)* marks a scope: a down whose path passes
  one does not reach the regions outside the scope's subtree that the last paint drew before
  it. A scope never hides its own ancestors, so a region above the navigator hears a tap on
  every route, as Flutter's does.
- **Inside or outside is decided once, from the answer of the down's hit test** (ADR §3). The
  binding records the members that hear the contact, each with its side, and every later
  event of the contact goes to those members with that side. A region that mounts, or whose
  group becomes a recorded one, after the down hears nothing of that contact; one whose
  group changes during it keeps the answer of the down; one unmounted after it is skipped.
  Nothing is classified against a second hit test. The closure a down is hit-tested with
  answers a `DownHit` *(proposed)*: unanswered, or the path with, for an embedded surface, the
  marked render ancestors of its root, and whether a hit-test hook panicked. A path a panic
  cut answers no member as outside and takes no hold.
- **Liveness is read from the tree the hit test read** (ADR §3): a member is live when the
  window shows its render object (`PipelineOwner::shows` *(proposed: the hit test's private
  gate, made public)*) and no scope on the down's path hides it
  (`PipelineOwner::painted_before` *(proposed)*). No navigator, no `needs_layout`, no stored
  flag and no per-frame read. The two predicates are public API of a frozen crate, which no
  existing read replaces: the owner granted them to RC15 as an exception
  ([design.md](design.md), "Decisions for the owner", 21).
- **Groups and the two forms of a popup route** (ADR §5). A down inside any member of a group
  is inside every member. A popup route holds its pointer dismissal in one private field: it
  is modal (its barrier and page inside a `TapRegionScope`, as a dialog stays) or dismissed
  outside (`PopupRoute::dismiss_outside(OutsideDismissal)` *(proposed)*: no barrier, the page
  in a `TapRegion` of the group, an outside `Tap` pops it), and the setter called last wins.
  `PageHandle::push_popup` takes the route it takes today. So a menu is inside its opener
  (#128317) and what is under an open menu still scrolls and hovers. Escape pops a route that
  is dismissible in either form (ADR-0079), both forms stay modal to assistive technology
  (ADR-0226), and the outside form publishes its dismiss node (ADR-0020 §6) from a box under
  the page that takes no hit. A region's group is readable below it
  (`TapRegionGroup::maybe_of(ctx)` *(proposed)*). A region has one group and groups do not
  nest.
- **`ContextMenuArea` moves to the second form** (ADR §5) and consumes on every platform,
  since the barrier it leaves swallowed the press that closed the menu. It closes its menu
  when the nearest scrollable above the area scrolls: the menu's anchor is a rectangle fixed
  when it opened, and without a barrier the content under it can move away.
- **Consuming an outside tap is a hold** (ADR §4). The flag is off unless a region's view
  sets it, on every platform; no `PlatformConvention` field holds it. For a down outside a
  live consuming member the binding joins the contact as a hold
  (`ArenaMembership::holding_contact`), before the route's dispatch of the down and so before
  `arena().close(pointer)`. The members that do not move lose on its admission and later ones
  are refused, so no detector under the tap acts (#135327). A drag or a scroll still takes
  the contact from the hold, and the raw `Listener`s on the route are not cancelled, because
  nothing claimed the contact (ADR-0208 §2 rule 5): a selection drag in a field under an open
  menu still runs. This makes one more producer of a hold, beside the moving scrollable and
  the double tap's bounced down; who admits a hold is the part of ADR-0208 §2 rule 4 the tap
  ADR's acceptance supersedes ([design.md](design.md)).
  - *Alternative: resolve the registry's member as accepted,* Flutter's form. A claimed
    hand-off sends `Cancel { reason: Claimed }` to every other `Listener` on the route and
    makes every moving member lose. Rejected ("Decisions for the owner", 14).
- **An accessibility activation passes one door, and no region stops it** (ADR §6). An
  activation never reaches the binding. The door is
  `PresentationState::dispatch_semantics_action`
  (`crates/flui-runtime/src/presentation/accessibility.rs`), which the hosts and the
  development agent reach: it checks that the presentation is not closing, resolves the
  request, tells the regions when the action is an activation
  (`TapRegionRegistry::tell_activation`), checks again, and invokes the handler.
  `SemanticsActionInvocation::invoke` joins `disallowed-methods` in `clippy.toml`, and that
  one call carries the `#[expect]` with its reason. An activation is `Click` or
  `ShowContextMenu`, what a tap and a long press do; no other action is classified.
  Classification is by render ancestry in both directions: the regions and scopes passed on
  the way from the target's render object to the root, and a live region whose own render
  object has the target as an ancestor (a region below a merged node). A region hears `Down`,
  `Up` and `Tap` with origin `Semantics` and one `TapContactId`. The handler runs whatever
  the consume flags say: a flag is a hold in a pointer's arena, and an activation has no
  arena. No pointer is synthesised (PR #183093). A keyboard activation is not classified: it
  has no position, and keeping keys inside a popup is its route's focus scope.

### What the ADR answers

Each is a failure a design of this behaviour allows. The ADR names, for each, the type or the
test that rules it out; R12 lists the tests.

1. **Every action has a class, and the class is a tap's.** `SemanticsAction` is
   `#[non_exhaustive]` (the `vocabulary!` macro of `flui-protocol` emits it), so a `match` in
   another crate needs a wildcard and a new action falls through it unclassed. The class is a
   method beside the enum in `flui-protocol`, `SemanticsAction::is_activation`, where a
   `match` without a wildcard compiles: `Click` and `ShowContextMenu`, the two Flutter's
   regions hear. A wider class would have a focus request close a popover elsewhere.
2. **An activation is told, never stopped, and a panic decides nothing.** Nothing in the tree
   could stop one: a route in either form hides what is beneath it from assistive technology,
   and a field does not consume. So the dispatch keeps its return type, the agent's answers
   keep their values and the protocol gains none. The order under a panic: every region is
   told, the handler is invoked, and the first panic of either resumes afterwards
   (`FirstPanic`). A region's callback that closes the presentation runs no handler: the
   door's second closing check answers `PresentationClosed`. The agent's answer for a panic
   stays the one it sets before its call, and the rustdoc of `AgentError::HandlerPanicked`
   names the region's callback beside the handler.
3. **The tests use the doors applications have.** An activation is tested through
   `Tester::try_semantics_action` (`crates/flui-testing/src/scenario/tester.rs`), which
   reaches the runtime's dispatch through the window's agent.
   `flui_testing::a11y::invoke_semantics_action` stops resolving and invoking by hand: it
   hands the decoded request to the door of its caller's presentation, through a
   testing-gated accessor of `flui-runtime`
   (`UiRuntime::dispatch_semantics_action_for_test` *(proposed)*), so `Harness` and `LaidOut`
   pass the door production passes. The one new case on them is the kit's own parity test.
   The four test files of `flui-widgets` that resolve and invoke by hand move to
   `Tester::semantics_action` in the change that builds the door.
4. **Liveness is one rule, per member, from the frame on screen.** A page under a modal
   route, a page in a nested navigator under a dialog of the navigator around it, a region
   marked for layout by an earlier event, a route pushed and not yet built, a region above
   the navigator, and a region moved by a `GlobalKey` all have one answer, read from the last
   layout, the last paint and the scopes on the path. `TickerMode` is not read.
5. **The record sees the whole path, and every end of a contact reaches it.** The binding
   prunes the hit path for a first click (`first_click_route` keeps the first-click target
   and drops its ancestors) before the route is resolved, so membership is read from the
   answer of the hit test, before any pruning. A click that only activates the window reports
   nothing: the binding refuses it before it is a contact, as it does a down refused for
   identities or the pointer cap. A hit test the tree could not answer builds no record.
   `PointerSequences` removes a route in three functions, `detach`, `drain` and `admit` when
   it replaces one, and each hands the route out only through `Removed::end`, which commits
   how the contact ended; the removers and `end` are `#[must_use]`, and a value bound and
   dropped is what the table test, one row per caller, is for. In a close the regions are one
   step of `retire_closed`, after the arena's drain and in its mode: a close that preserves a
   failure tells no region, as it tells no arena member, and a terminal in flight when a
   close is asked for is owed to the retirement. A lifecycle pause tells regions `Cancel`, as
   the arena tells its members. An end that arrives while the down is being delivered is
   committed at once; when the running callback returns, the members that heard the down
   hear `Cancel`, no further member hears the down, and the down's arm stops without closing
   the arena for a pointer that is no longer its contact's.
6. **A field's own overlays are inside it.** Selection handles, the selection toolbar and
   the magnifier are overlay entries (`text/editable_text/handles.rs`,
   `text/selection_menu/toolbar.rs`), outside the field's render subtree; a press on a handle
   would dismiss the field it belongs to. The field's state mints the field's group, and its
   overlay entries read it from that state.
7. **A rebuilt region uses what it was rebuilt with.** The registry copies nothing but the
   identity ("Rules every item follows"); the ADR's test changes the callback and the consume
   flag between two contacts.
8. **A fling stopped by a down** (#144221). A contact that a member other than the binding's
   own hold holds on its down reports `Down` and `Up` and no `Tap`: the scrollable's hold, and
   the double tap's hold on a bounce. The arena's public surface names no role, so the arena
   answers the question to its own crate and the binding asks once per contact, before the
   arena closes for it. The scrollable tells the registry nothing.
9. **A route with no barrier is still dismissed by a key and by a screen reader, once.**
   Escape reads the one dismissal field, and the outside form's dismiss node is outside the
   route's region, so its click is an outside activation: the region pops the route, and the
   node's own `maybe_pop` is refused for a route that has popped.

- **Crates.** `flui-interaction` (event, registry, `TapRegionCell`, the record in the
  binding, `DownHit`), `flui-objects` (`RenderTapRegion`, `RenderTapRegionScope`),
  `flui-view` (the capability), `flui-runtime` (wiring, the hit closure, the door and its
  testing accessor), `flui-semantics` (the render object a resolved action carries),
  `flui-protocol` (the class), `flui-sdk` (the per-name re-exports of
  `flui_sdk::interaction`, so a package can name the event and the group), `flui-testing`,
  `flui-widgets` (`TapRegion`, `TapRegionScope`, the cell, the popup route's two forms,
  `ContextMenuArea`, the field's overlays). `flui-rendering`, frozen, gains the two public
  predicates, which decision 21 granted.
- **Alternative: a surface render object that caches hit results,** as Flutter has. It needs
  the path inside a pointer handler, which the protocol does not carry
  (`crates/flui-rendering/ARCHITECTURE.md`, "The hit-test path is driver-owned"), so it means a
  change to the frozen crate's behaviour. Rejected.
- **Alternative: a global pointer listener that tests the region's rectangle.** Wrong under an
  overlay, a clip or a transform: R12's first test. Rejected.
- **Alternative: liveness from the navigator,** as an observer (Flutter's first fix, which
  missed shell routes and branch switches, PR #155297's own thread), or as the currency of
  every enclosing page read at the down, which reads a history written a frame before the
  route it names is built. Rejected.
- **Alternative: the barrier for every popup route.** It freezes what is under a menu and
  always consumes; Flutter moved its menus off it (`RawMenuAnchor`). Rejected for menus, kept
  for modal routes.
- **Alternative: a dismiss layer that absorbs nothing,** a full-entry box under the page that
  hears the outside tap in place of a region. It cannot put the opener inside the menu, and
  it is a second mechanism beside the region a field needs anyway. Rejected.
- **Alternative: a consuming region stops an activation outside it.** It needs an outcome
  type, an error code and a protocol value for a case nothing in the tree produces. Rejected;
  the ADR names when to revisit it.
- **Alternative: a tap from the arena's winner** instead of the kinematic rule. A region would
  then hear no tap when a detector under the pointer won, which is the case a region exists
  for. Rejected.

### What the ADR leaves to its acceptance

The ADR's "Open questions" list; the first was granted at acceptance and the rest stay open:

1. the two public predicates in `flui-rendering` (decision 21, granted);
2. a scope beside what it does not cover: a dialog of a nested navigator hides a region in a
   sibling pane drawn before that navigator's pane, and none in a pane drawn after it;
3. groups that nest, for a field inside a popover that is dismissed outside;
4. consuming by button, or by platform;
5. the ownership table of ADR-0208 §1 and §3 with ADR-0251 as one record;
6. two stacked routes dismissed outside, where one outside tap reaches both regions.

## W13. Subtree filters

`ColorFilterLayer` and `ImageFilterLayer` exist in `flui-layer` and `flui-engine` lowers both.
Paint has no way to ask for one: `FragmentScope` has opacity, clip, shader mask, backdrop
filter, annotated region, leader and follower scopes, and `PaintEffects` has opacity, clip and
transform.

- **Shape.** `PaintEffects` gains a filter, as its own documentation anticipates ("a future
  filter or mask (once those fields exist)") and as `crates/flui-rendering/ARCHITECTURE.md`
  plans under "Deferred producers" (`ImageFiltered`: "a field; `enabled` → `PAINT`").
  `RenderColorFiltered` and `RenderImageFiltered` *(proposed, `proxy/`)* are proxies whose
  `paint_effects(size)` returns it; hit testing and layout are the child's. An effect is pure
  in the object and its size, so the retained scene can patch a filter change without
  repainting the child.
- **A filter is a function of the size.** `paint_effects` takes the size and not the offset,
  so a filter built from the box (a matrix about its centre) cannot depend on where the box is
  painted (PR #73613).
- **Order.** Today the order is opacity, clip, transform, outermost first
  (`crates/flui-rendering/src/traits/paint_effects.rs` and `ARCHITECTURE.md`: "opacity, clip,
  transform, in that fixed nesting order"), and a node that needs another order uses a child
  node, "never by reordering the fields". Recommended to the ADR, outermost first: the group
  composite, the clip, the filter, the transform. The three existing fields keep their
  relative order.
  - *The composite is one step.* `ARCHITECTURE.md` already plans the group blend as an
    "additive field on the `#[non_exhaustive]` struct" `PaintOpacity`: a group is composited
    once, with an alpha and a blend mode. Opacity and blend are therefore not ordered against
    each other, and a half-transparent multiply group is one offscreen group, not two (W26).
  - *The clip bounds the filter.* A blur's output is cut by the object's own clip, as a
    clipped blurred element is in CSS and a `graphicsLayer` with `clip` in Compose
    (recollection; [design.md](design.md), "Unverified"). The layer and damage bounds of a
    filtered node then never exceed its clip. An author who wants the blur to spill wraps the
    filter around the clip, in a parent node.
- **Records the change owns.** The sentences that state the order and the two "Deferred
  producers" rows (`ImageFiltered`; "`blend` on `PaintOpacity`") in
  `crates/flui-rendering/ARCHITECTURE.md` and the documentation of `PaintEffects` in
  `traits/paint_effects.rs` are rewritten by the task that adds each field, so no record
  teaches the three-field order after it has four.
- **Bounds.** A blurred subtree's damage and layer bounds grow by the filter's reach. They are
  computed in the same space and with the same rounding as the offset the layer is painted at
  (#105674); R11's fractional-offset row runs over the retained scene's damage.
- **A native view under a filter** is refused or defined by W17's ADR (PR #188542); until it
  exists there is nothing to filter.
- **Alternative: `PaintContext::with_color_filter` and `with_image_filter` scopes,** like
  `with_shader_mask` and `with_backdrop_filter`. Consistent with the two effects that exist as
  scopes, and free in nesting, but a scope is inside the object's paint, so a change of filter
  repaints the subtree's fragment.
- **Gate.** Either form edits `flui-rendering`; the readback rows are engine tests.
- **Widgets.** `ColorFiltered::new(filter, child)`, `ImageFiltered::new(filter, child)` with
  `.enabled(bool)`.

## W14. Inline children

Today `RenderParagraph` and `RenderEditable` are `Arity = Leaf`. `InlineSpan` is
`Text(Arc<TextSpan>) | Placeholder(PlaceholderSpan)`, but `TextSpan.children` is
`Vec<TextSpan>`, so a placeholder can only be the root. `PlaceholderSpan` carries an authored
width and height. Measurement emits U+FFFC for a placeholder and shapes it as a glyph;
`ParagraphSpec` has no inline boxes, and three readers of a placed line pass over
`PositionedLayoutItem::InlineBox` (`parley_text/shape/kept_line.rs`,
`parley_text/line_ends.rs`, `parley_text/shape.rs`). `PlaceholderDimensions` exists as a type
and nothing consumes it. Parley is 0.14.0 and supports inline boxes.

[ADR-0452](../../../adr/ADR-0452-a-paragraph-lays-out-the-boxes-its-spans-embed-and-an-editing-value-holds-its-placeholders.md)
decides the seam, which both text objects use; a section number below is its.

- **Span tree (`flui-painting`, breaking, §1).** `TextSpan.children` becomes `Vec<InlineSpan>`.
  `PlaceholderSpan` keeps its alignment and baseline and states its size as one of two forms: a
  fixed width and height, as today, or `Measured`, with no payload, whose size the owner of the
  child supplies at layout. The types keep their `serde` derive; the serialized form of
  `PlaceholderSpan` and of a `TextSpan` with children changes. Every constructor and walker of
  the tree in the workspace moves in the same change (`rg 'children'
  crates/flui-painting/src/typography`, then the callers the compiler names).
- **What ties a child to its placeholder (§2).** Its ordinal: the n-th `Measured` placeholder of
  the span tree in depth-first order belongs to the paragraph's n-th child. The ordinal is
  derived by the one walk of the tree and stored nowhere, so it has no lifetime to manage: a
  span tree rebuilt on every build names the same children, `PlaceholderSpan` keeps its
  `PartialEq`, and a child's state follows ordinary reconciliation (its key, or its position
  among the children). `PlaceholderOrdinal` is the newtype the children, the render children
  and the painter's rectangles are indexed by.
  - *Alternative: an id minted per placeholder when the span tree is built.* The tree is
    rebuilt each build, so either the id changes each build and every child loses its state,
    or something outside the tree must remember ids across builds: a second owner. An id in
    the span also has no honest equality or serialised form. Rejected.
- **The count is checked once (§4).** The painter refuses, with a typed layout error naming both
  numbers, a measurement whose number of boxes differs from the text's number of measured
  placeholders, for both text objects. It returns one entry per `Measured` placeholder,
  `Some(rectangle)` or `None` for one the layout hides or cuts, so a later child is found at its
  own ordinal and not at the count of boxes before it (#35869). A child's semantics node is
  attached by its child slot, so a child that publishes none shifts nobody (#69787).
- **Shaping (§3, §4).** A placeholder keeps one position in the text (U+FFFC stays in the
  logical string, so offsets, selection and published text runs do not shift), is not shaped as
  a glyph, and is passed to Parley as an inline box with its size and baseline. The boxes are an
  input of one measurement, in ordinal order, and the rectangles come back in the same order.
  `PlaceholderDimensions` exists today, is listed in `typography/README.md` and has no
  consumer; this is its consumer, and the README line is corrected to say what it carries. A
  painter measured without dimensions for a measured placeholder returns a typed error; it
  never asserts (#49883). A box whose size changes is edited in the shaping and the lines are
  broken again with no shaping. A long field takes its boxes block by block.
- **What a layout showed (§5).** No nullable offset in parent data as in Flutter's
  `TextParentData`, and no loop that stops at the first child without one. In ADR-0521's form a
  child whose placeholder has no rectangle is a dropped `Laid`; while the text family has the
  form of `main`, the answer is `shown::InlineParts`, written by `perform_layout` and read by
  paint, hit testing, `visits_child_for_semantics` and the child's paint transform.
- **Layout (§5).** One sequence, which is one body under ADR-0521: each child is laid out once
  under a loose constraint whose maximum width is the width the lines break at; for
  `PlaceholderAlignment::Baseline` (and only then) its baseline is read; the text is laid out
  with those dimensions; the children are placed at their rectangles. `Arity` becomes
  `Variable`, `ParentData` the box offset data. The rectangles are the ones the shaper returns
  after bidi reordering and alignment, so a child moves with a justified, centred or
  right-to-left line (#50009, #54400); R13's rows are the check that Parley does this
  ([design.md](design.md), "Unverified").
- **Intrinsics and dry layout (§5).** The intrinsic widths are asked with each child's intrinsic
  widths as its box's width. The height for a width, the dry size and the dry baseline measure
  the children dry and lay the text out with those sizes, over every line (#27293†).
- **Paint and hit test (§5).** The selection, the text, the shown children in ordinal order,
  then the highlight of each selected placeholder over its child (#30688).
- **Semantics (§6).** The paragraph's node keeps its text. Its children's nodes are read among
  its regions, in the place the placeholders stand, through
  `SemanticsRegions::among_children`: a parent cannot key a child. The spoken label is
  assembled in reading order with each child's content where its placeholder stands, never the
  replacement character (#111931). Selection treats a placeholder as one position, and copied
  text omits it.
- **No implicit scaling (§7).** Flutter wraps a `WidgetSpan`'s child in a render object that
  scales it by a linear factor of the text scaler, which scales text inside it twice (#126962).
  ADR-0183 made text sizing non-linear, so there is no one factor. An inline child reads the
  ambient sizing itself, like any other widget.
- **Widgets (§8).** `InlineSpan` lives in `flui-painting` and cannot hold a view.
  `InlineContentBuilder` produces the span tree and the child list together, appending a child
  each time it emits a `Measured` placeholder (`Text::rich` and `RichText` take its result), so
  the two counts agree by construction and the painter's check is for a span tree made by
  hand. `RichText` mounts a multi-child element, and `Text` mounts the children too, through
  the `children` hook of a render view with state; with no inline child there are no children
  and both behave as today.
- **`RenderEditable` (§5, §9).** The editing value's text holds one U+FFFC per placeholder, so
  the model, the shaper and the platform's text input count the same positions: one scalar, one
  grapheme, one caret stop, one deletion. `TextEditingController`
  (`crates/flui-widgets/src/text/controller.rs`) holds the text as UTF-8 and the selection as
  byte offsets on character boundaries, so a placeholder is three bytes there and a caret never
  stands inside them. The caret beside a placeholder takes the line's height and can stand after
  a trailing one.
  - *One owner: the editing value (§9).* In a field an ordinal is not an identity: after a
    deletion or a restored value the n-th placeholder is another chip. The value is one type,
    `EditingText` (`text/editing_text.rs`): the text and a list of placeholder positions, each
    with a `PlaceholderId` from a mint of the module, one for the process, and the content the
    application gave it. It is changed by two methods and has no other way in.
    `replace(range, &str)` never changes the text it is given: it narrows the write to the
    stretch of its range that the text changes, widens that stretch where repeated text leaves
    the placeholders it covers open, and keeps the stretch's placeholders when the new text
    holds as many U+FFFC as it did, each what it was; otherwise it removes them and every
    U+FFFC of the new text is a character. `insert_placeholder(at, content)` writes one U+FFFC
    and records the content it stands for beside its id. A value made from a plain string has
    no placeholders.
  - *Every holder of the text shares one handle (§10).* The controller's stored text, the
    session's document, its write-back and the history hold the value through the one shared
    handle. A session's writes are range replacements already, and the writes of one lock that
    touch are one `replace`, so a composition beside a chip cannot delete it. The undo history
    restores values: a step holds the placeholders of its stretches, with their ids and
    contents, so an undo puts a chip back as it was.
  - *Who builds the spans (§11).* The field builds the span tree from the value: it walks the
    segments and each placeholder's content builds its child, keyed by the id, so a chip keeps
    its state when another is deleted before it. The field takes no builder, and the
    application supplies no second text, so a span tree whose text differs from the value
    cannot be made (#107432). A read-only paragraph has no edits and keeps ordinals.
  - *An obscured field (§11).* `RenderEditable` is given masked text and "never sees the source
    characters" (`editable.rs`). A placeholder is masked like any character, one position for
    one position, and its content is not built ("Decisions for the owner", 15).
  - A controller that turns typed text into chips and what a chip serialises to are catalog
    work on top of this.
- **Alternative: ordinals in a field, with U+FFFC stripped at each write point.** A session's
  edits are range replacements, and an ordinal names a different chip after any deletion, a
  deletion an input method composes past included. Rejected.
- **Alternative: a separate widgets-layer span tree** that lowers to the painting one. Two
  trees to keep in step. Rejected.
- **Alternative: a list of boxes and a list of nodes zipped with the children,** Flutter's
  form. The lists differ in length when a placeholder has no box or a child has no node, and
  every Flutter defect of R13's first two rows is that difference. Rejected: both of FLUI's
  lists have one entry per placeholder, present or `None`.
- **Alternative: the editing value holds the replaced text** (a mention's full name) and the
  shaper maps ranges to placeholders. Two offset spaces and a map between them on every caret
  move; Flutter's #107432 is open on exactly this. Rejected.
- **Alternative: lay text out around floats in the widget layer** (a `Wrap` of text runs and
  widgets). Loses line breaking across runs, bidi and selection. Rejected.

## W15. List wheel

Flutter's `RenderListWheelViewport` is a box that is its own viewport: it owns a scroll offset,
creates and destroys children during layout through a child manager, and paints each under a
cylinder transform that it saves into parent data for hit testing. FLUI's lazy children exist
only for slivers: `request_child_build` and `emit_retain_band` are on the sliver layout
context, and the element is `SliverMultiBoxAdaptor`.

- **Shape: a sliver.** `RenderSliverWheel` *(proposed, `sliver/wheel/`)* joins
  `LazyMultiBoxRender` and sits alone in an ordinary viewport built by `ListWheelScrollView`.
  It depends on the sliver transform seam ([design.md](design.md)) and edits no frozen crate
  itself.
  - *Extents.* Like the carousel, whose scroll extent is its strip plus the viewport: the wheel
    reports `(count - 1) * item_extent + viewport_extent` and places item `i` so that its
    centre is at the viewport's centre when the scroll offset is `i * item_extent`. The scroll
    range is then exactly `0 ..= (count - 1) * item_extent` with no anchor. The viewport's
    centre is `viewport_main_axis_extent / 2`; the sliver's own origin in the viewport is
    `viewport_main_axis_extent - remaining_paint_extent` in the forward group.
  - *Geometry.* `WheelGeometry` *(proposed)* owns the arithmetic: the item at an offset, the
    offset of an item, and for an item its angle on the cylinder and its transform. Its
    parameters are validated newtypes (`try_new`): diameter ratio, perspective (above 0, at
    most 0.01, Flutter's bounds), squeeze, off-axis fraction, magnification, off-centre
    opacity. An unbounded cross axis or a transform that is not finite is a layout error
    (#31650).
  - *Layout.* Children in the window are requested, laid out at the item extent and the full
    cross-axis extent, and for each the object computes its transform, its opacity and its
    clip and commits them as `SliverParts`. Items beyond a quarter turn are laid out and not
    shown. The transform therefore exists after the first layout, before any paint (#126491).
  - *Paint, hit test, semantics* read the shown answer; the semantics rectangle goes through
    the sliver's paint-transform hook.
  - *Magnifier.* The magnification is a continuous function of an item's distance from the
    centre across the band's edge, not a step (#131544). An item that crosses the edge is
    shown in two parts, each under its clip; the seam's third change makes it one set of
    regions.
  - *Along either axis* (#25074†): the geometry is written in main-axis and cross-axis terms.
- **The selected item** is `WheelGeometry`'s answer for the scroll offset. Before the first
  layout it is the controller's initial item, so a child that reads it in its first build gets
  a defined value (PR #194859); a negative initial item and a looping wheel are in R15's test.
- **A change of count or delegate** marks the sliver for layout through the lazy element's
  `update`, as for every lazy sliver (#58144); R15's row pins it.
- **Looping.** The item count is a `usize`, so the wheel cannot use negative indices as
  Flutter does. Recommended: two wheel slivers around the viewport's `center`, with the
  viewport's `anchor` at 0.5. The forward one shows items `0, 1, 2, …` modulo the count and
  the reverse one `-1, -2, …`; `RenderViewport` already has `center`, `anchor` and a reverse
  growth group whose scroll extent counts down. `WheelGeometry` owns the half-item shift
  between the two halves' offsets ([design.md](design.md), "Unverified").
  - *Alternative: one sliver with a very large count and an origin in its middle,* re-centred
    while the wheel is idle. No second sliver; the scroll offset loses precision far from the
    origin and the re-centre is an extra rule. The fallback if the reverse group's arithmetic
    does not work out.
- **Scrolling.** A released drag or fling settles through a `SnapPolicy` *(proposed:
  `WheelSnap`)* beside `PageSnap`. A mouse wheel's notch is a step, not a release:
  `WheelSnap` implements `SnapPolicy::step` ([design.md](design.md), "One settle rule for a
  scrollable, and a notch that moves one item"), and the scrollable's one `WheelMotion`
  holds where the wheel is heading, so two quick notches move two items and one notch moves
  one whatever the host's line height (#125291†). What counts as a notch on each host is
  that section's table; a touchpad's pixel stream, and every browser packet, scrolls freely
  and settles at its end. The controller is the fixed-extent form of `ScrollController`. Bringing a tapped item to the centre (#24089†) is
  the catalog's use of the tap that R15's test shows reaching the item.
- **Alternative: a box viewport as in Flutter.** It needs lazy children on the box layout
  context and a second lazy element: a second form of the request strategy, in a frozen crate.
  With W16's typed key a wheel keyed by a signed index becomes possible there, and looping
  becomes simple; the ADR weighs this against the sliver with the costs of
  [design.md](design.md), "Decisions for the owner", 2.
- **Alternative: an eager wheel** (all children built). Fine for a 12-item picker, wrong for a
  date wheel of thousands. Rejected as the only form.

## W16. The two-axis viewport

Flutter's `RenderTwoDimensionalViewport` is abstract: it owns two offsets, asks a delegate for
the child at a `ChildVicinity`, and leaves `layoutChildSequence` to a subclass. FLUI's request
strategy is keyed by `usize` and retains one contiguous band.

- **The contract (ADR-0453, frozen crate).** Lazy children are requested by a typed key. The
  request strategy and its element are made generic over the key: the lazy slivers use a
  `usize`, the two-axis viewport a `CellIndex { row, column }`. The retain set becomes a region
  the key type describes: a band for `usize`, a product of runs of rows and columns for a cell
  (the visible region plus pinned rows and columns). Pinned children (ADR-0265) take the key
  type too.
- **One owner of the mapping.** The keyed element holds the only map from key to child, with
  kept-alive and pinned children in it. Reconciliation of one layout's requests is a single
  pass over that map: a child whose widget key moved to another cell is re-slotted, and when
  the target cell holds a live child the two are swapped, never overwritten (#141101). A
  kept-alive child outside the region whose lease is released leaves in the frame the release
  schedules, and a query for a child that has no geometry returns `None` (#138977).
- **Shape.** `RenderTwoAxisViewport<L: TwoAxisLayout>` *(proposed, `flui-objects`,
  `sliver/viewport/two_axis.rs`)*, in the form the record of the two-axis viewport names (ADR-0453
  §10). `TwoAxisLayout` *(proposed)* is the policy
  Flutter leaves to a subclass: given the viewport size, both offsets and the cache extent, it
  requests children by cell, lays each out, places it, and returns the content extent on
  each axis and the paint order. The viewport reports the extents to its two scroll positions
  (`apply_content_dimensions`) and commits the shown answer: the children in paint order and
  one clip only when a child extends past the viewport and the clip behaviour is not
  `Clip::None` (#149907†, #134858†). One policy ships with it so the object has a harness row
  and a widget: a grid of uniform cells with pinned leading and trailing rows and columns.
- **Hit testing** is the reverse of the committed paint order, so a pinned cell, painted last,
  is hit first on any side and with either axis reversed (#186876, #135386). Flutter walks its
  child map.
- **Cache.** The cached region extends by the cache extent on all four sides of the visible
  one, whatever the scroll direction (#157350†).
- **Cost.** The policy's work is proportional to the cells in the region and the pinned cells
  in view, not to the content's extent (#161421): the uniform grid computes its visible range
  by division, and pinned rows and columns are ranges, not per-cell lookups.
- **Widget.** `TwoAxisScrollView` *(proposed)*, which owns two scroll positions and one
  two-axis drag (`DragSlot::pan()`), and gives each axis that can scroll its component of the
  motion. An axis whose content fits takes none and blocks nothing (#144982).
  `DiagonalDrag::{Free, Locked}` *(proposed)* says what a drag off the axes does: `Free`
  moves both, and `Locked` gives a contact to the axis that led when it left the slop, which
  is what a table wants. It is a filter on the deltas after both owners began, so the
  contract below is the same for both. Table and tree views are layouts on top, outside
  this spec.
- **One contact, two owners, begun together or not at all.** Each axis has a `ScrollOwner`,
  and one owner's `begin_contact` resumes its `FirstPanic` before it returns
  (`crates/flui-widgets/src/scroll/scroll_owner.rs`), so two calls in a row leave the second
  owner unbegun, still flinging, when a listener of the first panics. The widget begins the
  contact through one entry *(proposed, in `scroll_owner.rs`)* that calls
  `begin_contact_with` on both owners with one sequence id and one `FirstPanic`, and resumes
  it after both have begun. `begin_contact_with` returns `None` when an owner cannot begin;
  the entry then ends the sequence the other owner began (`ScrollEndReason::Cancelled`) and
  reports that no contact began, so the drag moves neither axis. Updates and the end of the
  contact go to both owners under the same rule: both are told, then the first panic is
  resumed. No code begins one contact on two owners today ([design.md](design.md),
  "Unverified").
- **A resize or a jump mid-frame** invalidates the region; the request strategy's fixpoint
  (ADR-0017) settles it in the frame within ADR-0308's bound, and a frame that reaches the
  bound paints what it has, logs, and goes on in the next (#147292†).
- **Alternative: a second request seam for boxes,** leaving the sliver one alone. Two
  implementations of the build-during-layout rule, the retain rule and the pinned rule.
  Rejected.
- **Alternative: map a cell to a `usize` row-major and use today's seam.** No frozen-crate
  change, but the column count must be known and fixed, and one contiguous band between the
  first and last visible cell retains every column of every row between them. Rejected for
  wide tables; acceptable as a stopgap only if the owner wants a table before the freeze ends.
- **Alternative: a lazy column of lazy rows sharing one horizontal position.** A viewport per
  row, no shared column geometry, no pinned column. Rejected.

## W17. Native views

Not designed here; the gap says it needs an owner decision. What the ADR must settle is R17's
table. The shape this spec recommends it consider:

- **One render object.** `RenderPlatformView` *(proposed)* for every host, not one per OS as in
  Flutter: OS types stay in `flui-native` (ADR-0082, ADR-0151), and the object holds a typed
  id from the contract crate.
- **Placement is scene data.** Paint records a placement node (id, rectangle, clip, transform)
  in the retained scene. After the scene is applied the host reads the placements and moves the
  OS views in the same turn. Layout never asks the native side for anything, so no geometry is
  requested before the first layout or at zero size (#190833, #20456): a view that is not laid
  out has no placement node, and a placement of zero area is not sent.
- **No placement means hidden.** A view whose frame holds no placement node for it (scrolled
  out of a lazy list, offstage, under a page that is not painted, not yet laid out) is hidden
  by the host in the turn that applies that frame. The host keeps no placement from an
  earlier frame, so a view cannot stay on screen at a stale rectangle. The placements move
  with the frame that is presented: the ADR states what a host does with them when the
  present fails, so the OS view and the pixels around it never come from different frames.
- **A host that cannot embed a view says so.** Creating a native view on a host without
  support, the headless host included, returns a typed refusal the widget shows as its
  fallback; it is not a panic and not an empty box. The rule is the contract crate's, so
  every host answers the same way.
- **Resize.** A size change is one placement, applied with the frame that shows it. For a
  texture-backed view the host resizes the texture and the placement carries the size the
  texture was drawn for, so a frame never stretches content drawn for another size (#139230).
  The ADR states the cost of a resize per host and whether a view inside a scroller is
  resized or clipped while it scrolls (#31243).
- **Two compositions.** A view rendered into a texture rides `RenderTexture` and
  `TextureRegistry`, which exist; a view composited by the OS needs the placement node and a
  rule for what the GPU surface draws under it and for order and clipping under a scroller
  (#164899†). The texture path is the first stage.
- **Input and semantics.** Which side wins a contact is a rule of the gesture arena, stated
  per host (#53490, #49084†); who owns focus and the IME (#19718†); how a foreign accessibility
  tree joins the published one.
- **`RenderWebImage`** is the web host's case of the same seam (an `<img>` element for an image
  the canvas may not read) and waits for it, with rows over every fit and alignment
  (PR #171916†) and release of the element on disposal (PR #193408†).

## W18. The record of what stays covered by a different design

A document change. "Mapping decisions" of `crates/flui-objects/ARCHITECTURE.md` gains the six
entries of [design.md](design.md), "Covered by a different design", each citing by name the
tests that hold the FLUI form. For the nested-scroll entry the task reads ADR-0209 and the
tests of `crates/flui-widgets/src/scroll/nested/` and `collapsing_header.rs` against R18's six
behaviours, and for each either cites the section and the test, adds the test where the
behaviour holds and no test names it, or adds an entry to `docs/gaps.md` where the connection
does not define it. It designs nothing: a behaviour ADR-0209 does not define becomes a gap for
that ADR's owner, not a decision of this spec.
