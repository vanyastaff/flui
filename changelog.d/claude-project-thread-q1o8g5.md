### Added

- **`flui-foundation`**: `Matrix4::quarter_turns`, a rotation by quarter turns whose entries are
  exactly zero and one.
- **`flui-rendering`**: `flui_rendering::layout`, a render object written as the struct it is
  configured with (ADR-0521). `#[derive(RenderConfig)]` makes each field say with `#[affects(..)]`
  what a change of it marks, so no setter forgets one; `Render` names the kind of children, `Through`
  for a wrapper of one child, and the `Hooks` it adds; `Mounted` is the node, in a box tree and in a
  sliver tree alike. `flui::rendering::layout` and `flui_sdk::rendering::layout` lead to it.
- **`flui-rendering`**: the hooks a wrapper needs for the pointer, the window and assistive
  technology: `hit` with `Hit`, `hit_shape` and `hit_area` for a box, `targets` with `Targets`,
  `adds_regions`, `passes_presses`, `boundary` with `Boundary`, `semantics` and `excludes_semantics`.
  A type with `hit_shape` or `hit_area` does not compile in a sliver tree.
- **`flui-rendering`**: the hooks of a wrapper that draws or is hit beyond its child: `paint`, which
  paints the node and its child; `hit_self`, the part of a box it is hit in itself;
  `asks_child_outside_size`, for a box whose child is shown elsewhere; and `line` with `Line`, which
  hides the baseline of the child. `RenderObject::draws_itself` answers whether a node paints more
  than its child: one that does not shows neither its opacity nor its filter while it has no child.
- **`flui-rendering`**: the hook `clip`, one `PaintClip`, or none, that cuts the picture, the hits and the
  semantics of a box wrapper alike. `PaintClip::contains` and `PaintClip::approximate_bounds` answer
  a hit and the bounds for assistive technology, and `traits::read_path_clip` the path the last paint
  asked for.
- **`flui-rendering`**: the hooks `fills_without_child`, for a wrapper that is an area before it has
  a child, and `claims_presses`; and `Hit::letting_through`, for a node that hides nothing below it.
- **`flui-rendering`**: `layout::SubtreeAnchor` and the hook `identity`: a node of a configuration
  that names an anchor is named there while it is mounted. The hook `bounds_no_hits` is for a wrapper
  that sets no bound on the hits of its child.
- **`flui-rendering`**: `layout::Watched`, an object a configuration listens to while its node is
  mounted, alone in a field, in an `Option` or in a `Vec`: a change it tells of marks what
  `#[affects(..)]` of the field names, and an update keeps the subscription of a source that stays.
  `layout::Source` is what can be watched.
- **`flui-rendering`**: `layout::Tracked`, the value of an animation in a field of a configuration,
  with the motion track that may draw it alone. All the ticks before a frame cost one read of the
  animation, and a changed value marks what `#[affects(..)]` of the field names. `layout::Sampled` is a
  value that can be read so and `layout::Track` a track; `RenderObject::sample_animations` reads them.
  A value may move the layout: such a change is read before a layout alone, and a tick later in the
  frame waits for the next one. `Tracked::with_fallback` is what stands until the first usable value.
- **`flui-rendering`**: the hook `offstage`, for a wrapper that takes itself and its child out of the
  picture and keeps the child laid out.
- **`flui-rendering`**: a field of a configuration can be a configuration itself: `#[affects(part)]`
  updates it, marks what its own fields say and listens to its sources, and
  `#[affects(part = semantics)]` holds one in an `Option` and names what its arrival and departure mark.
- **`flui-rendering`**: `pipeline::NotedLayouts`, what `PipelineCell::note_layout_marks` is given in place
  of a set of nodes. A tick of an animation nobody has read counts beside a layout mark.
- **`flui-foundation`**: `ChangeNotifier::is_same`, whether two notifiers are clones of one.
- **`flui-objects`**: `ClipShape`, the trait of a shape that `RenderClip` cuts its child to, open to
  an application's own shape.
- **`flui-view`**: `ConfiguredView`, a render view that answers what its render object is configured
  with, in place of a function that creates it and one that updates it. `unmounted` releases what
  `configure` registered, and the targets registered by an update that panics are withdrawn.
- **`flui-rendering`**: `layout::BoxLayout`, the layout of a box of one child in one body. The walk
  runs it to lay the box out and to answer an intrinsic size, a dry layout and a dry baseline, so a
  size asked is the size taken. The body is given a `Room`, whose `limit` tells no limit from a
  question about the content, and with the kind of children `One` a `Kid`, which is laid out once,
  has a size only then, and is hidden unless it is placed. The hook `same_room` names two rooms the
  box cannot tell apart.
- **`flui-rendering`**: the kind of children `One<BoxProtocol, Kept>`, whose node keeps where its last
  layout placed the child. A hook reads it as `Shown::child_rect`, `is_sound` and `overflows`; a type
  that keeps no place does not compile with one.
- **`flui-rendering`**: the hook `present` with `Presented`: one matrix says where a child is shown over
  where the layout placed it, and the picture, the coordinates, the hits and the semantics follow it.
- **`flui-rendering`**: for a body of a `BoxLayout`, `Laid::line`, the baseline of a laid out child,
  live and predicted alike; `Kid::overlay`, a child that decides nothing of the size and is not asked
  for one; and `Room::OPEN`, `open`, `flipped` and `clamp_keeping_ratio`.

- **`flui-rendering`**: the kind of children `Many<BoxProtocol>`, for a box of several: its body is lent
  `Kids`, an iterator that gives each child once. The hook `only_drawn` names a child that is painted
  and neither hit nor presented, and `clip_in_paint` cuts a node as `clip` does, in its own picture and
  without a layer. The `paint` hook of such a box is given a context that paints a child by its slot.
- **`flui-rendering`**: what a node remembers from frame to frame, `#[remembers(M)]` on a configuration, and
  `layout::Cx`, the third argument of a `BoxLayout` body. `memory` reads it, `remember` and
  `remember_settled` leave the next one, and `propose` asks something outside, a `Decides`, to start a
  motion or move a position. Both are taken over once a frame, after its last layout, however often the
  body ran, and a question leaves neither.
- **`flui-rendering`**: `RenderObject::own_move`, how far a whole node is shown from where it lies without
  a layer. The paint walk, the coordinates and the presented boxes add it, so no render object adds it to
  its draw calls and its children by hand.
- **`flui-rendering`**: `PaintTransform::new`, and `is_collapsed`, `needs_layer` and
  `move_without_layer`, which say whether a matrix paints anything, whether a layer carries it, and how
  far it moves without one.
- **`flui-rendering`**: the hook `transform` shows a whole box through a matrix, its own paint included:
  the picture, the hits, the coordinates and the semantics follow it. The hook `hit_child` narrows where
  the child of a box is asked, and `Laid::place_in` with `Shown::child_area` keeps the area a child is
  aligned in for it.
- **`flui-rendering`**: `layout::Pose`, the answer of the hook `transform`: a `PaintTransform`, the
  `TransformTrack` that draws it where there is one, and whether hits follow. `layout::InMotion`, a value in a
  `Tracked` field with whether a run holds its animation, both one reading.
- **`flui-rendering`**: `Cx::device_pixel_ratio`, the ratio in the body of a layout. A new ratio lays out
  the boxes whose body read it and no other.
- **`flui-rendering`**: `layout::Stated`, a value in a field of a configuration with the motion track its
  view states for it, drawn until it settles. `layout::Settles` is what such a track says of itself.
- **`flui-rendering`**: the kind of children `layout::Through<Kept>` for a sliver whose hooks compute
  from its last layout, which `Shown::laid` answers as a `layout::SliverLaid`: the constraints and the
  geometry. Such a sliver may have the hooks `clip` and `clip_in_paint`.
- **`flui-rendering`**: the hook `clip_child`, the clip of the child of a box whose own paint reaches past
  it, and the hook `inspect`, what the last layout left for a snapshot.
- **`flui-rendering`**: `constraints::SliverFrame`, which reads a hit position of a sliver in the
  coordinates it paints in, and `PaintClip::is_empty`.
- **`flui-rendering`**: the hooks `hit_over_child` and `hit_under_child`, where a box that draws over its
  child or under it is hit itself, with the cursor there, and `semantics_regions`, the parts of its picture
  assistive technology is told of.
- **`flui-rendering`**: `()` as a kind of children, for a box that has none: its `BoxLayout` says its size,
  and it is hit in all of it until its hit hooks say otherwise.
- **`flui-rendering`**: `Many<P, D, K>` names what a box is told of each child, `D`, which its body copies
  by `Kid::data`, and with `Kept` its node knows whether a child it shows leaves it
  (`Shown::overflows`). `Kid::prepare` lays out a child that is not shown now, and `Line::Highest` makes
  the line of the box the highest of the children it shows.
- **`flui-rendering`**: the hook `in_sequence`, for a box that places its children one after another: a hit
  test searches them. The hook `holds_children`, for one whose children are meant to stand in it: an audit
  of the screen reports the one past its edge. `Line::Child` of several children is the line of the first
  that has one, and `Line::Of` that of the child in one slot. `testing::BoxQueryRun::baseline` reads the line of a box that is laid out.
- **`flui-rendering`**: the hook `in_runs` with `layout::Runs`, for a box that places its children in runs:
  a hit test finds where a run ends from the places of the children, so the box keeps no list of them.
  `Kids` is read from its end too, for a last child that is not like the others.
- **`flui-rendering`**: what a layout leaves for the hooks of its node, `#[keeps(G)]` on a configuration: the
  body gives it to `Cx::keep`, and `Shown::kept` reads it with the size and the places of the same layout. The
  hook `kept_line` reads the line of text of the box from it. `Kids::peek` asks a child about its size before
  the body takes the children in turn.
- **`flui-rendering`**: `Cx::contribute` with `Gathers`, a record that several nodes are laid out by and that
  each adds what it measured to, inside the layout pass, so that they agree in the frame that is painted.

### Changed

- **`flui-objects`**: `RenderPhysicalModel` takes its outline as one value, a `SurfaceOutline` (a
  rectangle with corner radii, a stadium or an oval), with `with_outline` in place
  of a shape and a radius set apart; its inspected field `shape` is `outline`. `PathClipConfiguration`
  and `RectangleClip` are gone.
- **`flui-material`**: a `Material` draws and clips by its shape as a rounded rectangle and registers
  no path function, so moving the pointer over it computes no path. Its render object is a
  `RenderPhysicalModel`, and `MaterialShape::to_path` is gone: `to_rrect` gives the shape.
- **`flui-sdk`**: `flui_sdk::rendering::objects` holds `RenderPhysicalModel` and `SurfaceOutline`, what
  a `Material` is made of now, in place of `RenderPhysicalShape` and `PathClipConfiguration`.
- **`flui-objects`**: the path of a `ClipPath` or a `PhysicalShape` is asked for at each paint and at
  most once between two paints, not at every pointer event over it.
- **`flui-interaction`**: a `HitTestResult` made through `GestureBinding::hit_paths` returns its
  memory for the next hit test when it is dropped.
- **`flui-objects`**: a button, a label, a text field or an image in a long row, column, list body,
  table, wrap or grid no longer makes a hit test try its children one by one.

- **`flui-rendering`**: a parent asks `BoxLayoutContext::settled_sliver_child` once for the last
  layout of a sliver child, in place of `cached_sliver_child_layout`, `sliver_child_needs_layout` and
  `sliver_child_geometry_degraded`: it answers only a layout the parent may use as it stands.
- **`flui-rendering`**: laying out a parent of thousands of children frame after frame, as a resize
  does, reuses one list instead of asking for it each time, of 72 bytes a box child in place of 250. A
  page of thousands of nodes that leaves no longer keeps the buffer it was taken out through.
- **`flui-material`**: painting a linear progress indicator allocates no list of its track's pieces.
- **`flui-objects`**: `RenderOpacity` is a configuration, built with `new` and
  `with_always_include_semantics`, and serves a sliver tree too. It is mounted as
  `Mounted::new(RenderOpacity::new(0.5))` and changes by `Mounted::update`. The opacity of a sliver
  tree is inspected as a `RenderOpacity`.
- **`flui-objects`**: more wrappers of one child are configurations, mounted as
  `Mounted::new(RenderIgnorePointer::new(true))` and changed by `Mounted::update`, in a box tree and in
  a sliver tree alike: `RenderAbsorbPointer`, `RenderIgnorePointer`, `RenderPressPassThrough`,
  `RenderInputRegion`, `RenderMetadata`, `RenderTapRegionScope`, `RenderVisibility`,
  `RenderRepaintBoundary`, `RenderPaintAnchor`, `RenderIndexedSemantics`, `RenderMergeSemantics`,
  `RenderExcludeSemantics` and `RenderSliverSemanticsAnnotations`; `RenderContentShape` and
  `RenderHitSlop` in a box tree. `RenderPressPassThrough::new` takes whether it is enabled,
  `RenderMetadata::new` the metadata and the behaviour, and `RenderInputRegion::with_enabled`,
  `RenderVisibility::with_maintain_semantics`, `RenderMergeSemantics::with_identifier` and
  `RenderSliverSemanticsAnnotations::with_exclude_descendants` set the rest. The three without a
  configuration are unit structs.
- **`flui-objects`**: `RenderAnnotatedRegion`, `RenderLeaderLayer`, `RenderFollowerLayer`,
  `RenderBackdropFilter`, `RenderColorFiltered`, `RenderImageFiltered`, `RenderDecoratedBox` and
  `RenderIgnoreBaseline`, and `RenderBlendGroup`, are configurations too, mounted as
  `Mounted::new(RenderDecoratedBox::new(decoration))`. `RenderColorFiltered::updating` and
  `RenderImageFiltered::updating` keep the filter shown while the next one is equal.
  `RenderBackdropFilter::with_group` takes an `Option` as well, and `RenderIgnoreBaseline` is a unit
  struct.
- **`flui-objects`**: `RenderClipRect`, `RenderClipRRect`, `RenderClipRSuperellipse`, `RenderClipOval`,
  `RenderClipPath` and `RenderShaderMask` are configurations too. A clip is built with `new` for its
  default shape or `of(shape, behavior)` for one of `RectClip`, `OvalClip`, `RRectClip`,
  `RSuperellipseClip` and `PathClip`.
- **`flui-rendering`**: a render object answers what its entry of a hit path carries in one value,
  `RenderObject::targets` with `layout::Targets`, in place of `pointer_target`, `scroll_target`,
  `pan_zoom_target`, `smart_zoom_target`, `mouse_cursor`, `mouse_tracker_annotation` and `metadata`.
  `RenderBox` and `RenderSliver` have it alike, so a sliver can listen for the pointer.
- **`flui-objects`**: `RenderListener` and `RenderMouseRegion` are configurations.
  `RenderListener::new` takes the behaviour, and `with_targets` and `with_claims_presses` set the
  rest; `RenderMouseRegion` is built by `with_target`, `with_cursor`, `with_opaque` and
  `with_behavior`.
- **`flui-objects`**: `RenderSubtreeAnchor` is a configuration and serves a sliver tree as well: its
  setter and its `Default` are gone.
- **`flui-objects`**: `RenderSemanticsAnnotations` is a configuration: `with_custom_actions`,
  `with_refresh_sources`, `with_scroll_source` and `with_routed_actions` stand in place of its setters. A
  new refresh source describes the node again. The getters of its four switches are gone.
- **`flui-objects`**: `RenderAnimatedOpacity` is a configuration and serves a sliver tree as well,
  where it is inspected under this name. `new` takes the `Rc<dyn Animation<f64>>` itself, and
  `with_always_include_semantics` the switch. An opacity that is not finite leaves the last one.
- **`flui-objects`**: `RenderAnimatedBlur` and `RenderAnimatedBackdropBlur` are configurations too:
  `new` takes the `Rc<dyn Animation<f64>>`, and `with_track` and `with_group` stand in
  place of the setters.
- **`flui-objects`**: `RenderOffstage` is a configuration and serves a sliver tree as well, where it is
  inspected under this name.
- **`flui-widgets`**: `FadeTransition` and `SliverFadeTransition` are views of their render object, with
  no state.
- **`flui-widgets`**: `ClipOval::clipper` takes the `Rect` the ellipse is inscribed in, in place of an
  `Oval`.
- **`flui-objects`**: `RenderPhysicalShape` takes its path as one `PathClip`, by `with_path_clip`,
  and reads it back by `path_clip`, in place of a target and a source token set apart
  (`with_path_clip_target`, `with_path_clip_source_token`, their setters, `path_clip_target` and
  `has_custom_clipper`).
- **`flui-objects`**: what ignores the pointer in a sliver tree is inspected as a
  `RenderIgnorePointer`.
- **`flui-rendering`**: a sliver that answers `joins_hits_below` joins the path of a hit below it, as a
  box does.
- **`flui-objects`**: `RenderPadding`, `RenderAlign`, `RenderConstrainedBox`, `RenderLimitedBox`,
  `RenderAspectRatio`, `RenderFractionallySizedBox`, `RenderIntrinsicWidth` and
  `RenderIntrinsicHeight` are configurations, mounted as `Mounted::new(RenderPadding::new(insets))`
  and changed by `Mounted::update`.
  `RenderAlign` is inspected with its `alignment`, and a `Center` as a `RenderAlign`.
- **`flui-objects`**: `RenderBaseline`, `RenderConstrainedOverflowBox`, `RenderSizedOverflowBox`,
  `RenderConstraintsTransformBox`, `RenderRotatedBox`, `RenderFittedBox` and
  `RenderFractionalTranslation` are configurations too, mounted as
  `Mounted::new(RenderRotatedBox::new(1))` and changed by `Mounted::update`.
- **`flui-rendering`**: `RenderObject::forwards_baseline_to_only_child` is given the kind of baseline that
  is asked for, so a box can forward one kind and place the other.
- **`flui-objects`**: a box turned by no quarter, or by a whole turn, and a `RenderFittedBox` that
  only moves its child paint without a layer of their own.
- **`flui-objects`**: `RenderAnimatedAlign` and `RenderAnimatedInset` are configurations: `new` takes the
  `Rc<dyn Animation<_>>` itself, and that of the inset the clip as well. `RenderAnimatedSizeFactor` is the
  box as large along one axis as its child times an animated factor, which the former had as a mode.
- **`flui-objects`**: `RenderAnimatedSize` is a configuration as well, and what it follows is a memory of its
  node.
- **`flui-widgets`**: `AlignTransition`, `SizeTransition` and `PositionedTransition` have no state.
- **`flui-objects`**: a `RenderRotatedBox` is hit inside its size alone, as a padding is: a child that
  shows itself elsewhere is out of its reach there. A child fitted into a box without an area is not
  announced to assistive technology, as it is not seen.
- **`flui-testing`**: `has_visual_overflow` of a widget test answers for a `FittedBox`, an `AnimatedSize` and an
  `UnconstrainedBox` whether the box cuts a child, so `false` where it clips nothing.
- **`flui-objects`**: `RenderContainer` is a configuration, mounted as
  `Mounted::new(RenderContainer::new().with_color(color))`. `with_decoration` takes a `BoxDecoration` or an
  `Arc` of one held elsewhere too, `with_transform` a matrix in the same way, and the other builders a value
  or an `Option`. Asked how high it is at an open width, a container whose constraints bound its width
  answers for that width, and answered for one line before.
- **`flui-objects`**: `RenderTransform` is a configuration, mounted as
  `Mounted::new(RenderTransform::rotation(0.5))` and changed by `Mounted::update`. `new` takes a `Matrix4` or an
  `Arc` of one, `with_alignment` and `with_origin` a value or an `Option`, and neither clears the other.
- **`flui-objects`**: `RenderAnimatedTransform` is a configuration of one kind of movement, `Sliding`, `Scaling`,
  `Turning` or `Shifting`: `RenderAnimatedTransform::<Scaling>::new(animation)` takes the
  `Rc<dyn Animation<f64>>` itself, and a track of another shape than the movement's does not compile. A tick is
  read by the next frame.
- **`flui-widgets`**: `SlideTransition`, `ScaleTransition` and `RotationTransition` have no state.
- **`flui-rendering`**: `skip_paint` of a render object is given its size.
- **`flui-rendering`**: `presented_nodes` places the box of a `RenderTransform` that is moved at rest where it
  is shown, as it does while the move is under way.
- **`flui-rendering`**: a `skip_paint` that panics is a paint of its node that panics: the box is filled and
  the frame goes on. The fill is hit where it lies, without the transform of its node.
- **`flui-objects`**: `RenderSliverClip`, `RenderDecoratedSliver`, `RenderPhysicalModel` and
  `RenderPhysicalShape` are configurations: one is mounted by `Mounted::new`, read by
  `configuration()` and replaced whole by `Mounted::update`. A change of the corners or of the overlap
  behaviour of a sliver clip repaints, where it laid the sliver out. A clip whose shape holds
  nothing is not hit on its line.
- **`flui-objects`**: `PhysicalClipShape` asks for `to_paint_clip` in place of `contains`, `bounds` and
  `with_clip_scope`, and a `PhysicalClipSource` is `PartialEq`.
- **`flui-rendering`**: `RenderObject::inspect_layout` is given the size of the node; that of `RenderBox`
  and of `RenderSliver` is as it was. The bounds `PaintClip::approximate_bounds` gives of a path that is a
  value are the path's, in place of the whole box.
- **`flui-objects`**: `RenderCustomPaint` is a configuration, mounted as
  `Mounted::new(RenderCustomPaint::new(painter, foreground_painter, preferred_size))` and changed by
  `Mounted::update`.
- **`flui-objects`**: `RenderSkeleton` is a configuration, mounted as
  `Mounted::new(RenderSkeleton::new(base, band, phase))` with the animation in an `Rc`, and changed by
  `Mounted::update`. Its builders `with_corner_radius`, `with_width_factor` and `with_sweep` stand in
  place of the setters, and its getters but `phase` are gone.
- **`flui-objects`**: `RenderStack` and `RenderIndexedStack` are configurations, mounted as
  `Mounted::new(RenderStack::new())` and changed by `Mounted::update`. A `RenderIndexedStack` is built
  over a `RenderStack` by `of`. A stack reads no
  baseline in its layout, so a line that moves in a child of a fixed size lays out neither the stack
  nor what is above it unless something above reads the line. A line past what an `f64` holds stands at
  `f64::MAX`, where a stack had none. A positioned child an `IndexedStack` shows is no longer cut because
  the layout of a child beside it failed.
- **`flui-rendering`**: `RenderObject::line_owner` stands in place of
  `RenderObject::forwards_baseline_to_only_child` and says whose line is that of the box: its own, its
  first one of a child or the highest of its children's (`LineOwner`). The method of `RenderBox` is as it was.
- **`flui-rendering`**: `Laid::is_sound` answers of the child it is asked of, and not of every child laid
  out before it.
- **`flui-objects`**: `RenderFlex` is a configuration, mounted as `Mounted::new(RenderFlex::row())` and changed
  by `Mounted::update`; `along` takes the `FlexDirection`. It asks its children for no line of text in its layout
  unless it is aligned by them, where it asked each for two, so a line that moves in a child of a fixed
  size lays out neither the flex nor what is above it unless something above reads the line. A line past what
  an `f64` holds stands at `f64::MAX`, where a flex had none. A row or a column of more than eight children
  allocates once in a layout, not three times or four.
- **`flui-objects`**: `RenderWrap` is a configuration, mounted as `Mounted::new(RenderWrap::new())` and
  changed by `Mounted::update`. It reads no line of a child in its layout. The wake of a `WrapSplit` runs once a
  frame, after its layout: one that panics leaves the children shown where they were laid out, and the
  change is delivered again by the next frame.
  A snapshot reads the room held for its indicator as `indicator_room`, and which children it shows off the
  children. A line past what an `f64` holds stands at `f64::MAX`, where a wrap had none.
- **`flui-rendering`**: a child that the last layout left out by name no longer makes a hit test of a box
  with `in_runs` try its children one by one.
- **`flui-objects`**: `RenderOverflowBar` is a configuration, mounted as
  `Mounted::new(RenderOverflowBar::new())` and changed by `Mounted::update`. It reads no line of a child
  in its layout, and a layout of up to eight children allocates nothing. A line past what an `f64` holds
  stands at `f64::MAX`, where a bar had none, and a bar without children takes the width its `alignment`
  asks for.
- **`flui-widgets`**: `ListBody` holds a `RenderFlex`, as long as its children and with each stretched
  across it. A body may stand in any parent: a debug build asked for one without an end along it and with
  one across it. Without an end across it the children keep their own width. A layout of more than eight
  children allocates once. One held longer than its
  children keeps them at the edge it begins at, also where it is reversed; a reversed vertical one has
  the line of text of its first child, which is the lowest, as a `Column` that goes up does. An
  `Expanded` in it takes what it needs, as in any flex without an end. A body without children takes no
  width, where it took all there is.
- **`flui-objects`**: `RenderTable` is a configuration, mounted as `Mounted::new(RenderTable::new(columns))`
  and changed by `Mounted::update`. It takes the size of every column in their order, in place of a count, a
  map and a default; the other setters are the builders `with_vertical_alignment`, `with_shared_content`,
  `with_rows_around` and `with_row_index` beside those it had. A `ColumnContent` is cloned to be shared, in
  place of an `Rc` around it. A layout of up to five columns and one row allocates nothing for the lines of
  the table; one of more rows allocates one block for them.
  A cell of `IntrinsicHeight` is asked for its height and laid out once, where it was laid out twice: one that
  answers no question about its size, as one that builds in layout, no longer makes its row taller. A child
  count that is not a whole number of rows is no longer warned of by the render object; `Table::new` still
  squares its rows up and says so.
- **`flui-objects`**: `RenderGrid` is a configuration, mounted as `Mounted::new(RenderGrid::new())` and
  changed by `Mounted::update`. It holds its tracks as `Rc<[TrackSize]>`, so a rebuild of the widget `Grid`
  copies none. It reads no line of a child in its layout. Its `has_visual_overflow` is the field of that name
  in a snapshot.
- **`flui-widgets`**: `Grid::columns` and `Grid::rows` take anything that becomes an `Rc<[TrackSize]>`, an
  array and a `Vec` among them.
- **`flui-rendering`**: the hook `in_runs` reads `Shown` and answers an `Option`, for a box that learns from
  its children whether they lie in runs. `TableCellParentData` holds the alignment of a cell alone: its
  offset and its column and row, which nothing read, are gone, and `new` takes nothing.

### Fixed

- **`flui-objects`**: a floating header whose layout is refused below it, as while its text is still
  being prepared, reveals by the scroll once when the layout is run again, not once per attempt.
- **`flui-objects`**: a pinned row of a fixed-extent list or a pinned tile of a grid stays laid out
  at its own place once the sliver is scrolled fully past.
- **`flui-objects`**: `RenderSliverFillRemaining` and its scrollable form report the extent they can
  paint, so a clip or a decoration around one no longer cuts what is scrolled into view.
- **`flui-objects`**: a stretching persistent header behind a pinned sliver no longer stretches or
  runs its stretch trigger without an over-scroll.
- **`flui-objects`**: a `RenderFractionallySizedBox` with a factor of zero answers its intrinsic
  sizes with zero, not an infinity or a NaN.
- **`flui-objects`**: a rotated box paints through an exact quarter turn, so its rectangles stay
  rectangles.
- **`flui-objects`**: a new border or row decoration of a table repaints it and lays nothing out, and
  setting a paragraph's line limit from none to zero, which means the same, does nothing.
- **`flui-rendering`**: a child moved to another parent starts at that parent's origin, not at the
  offset the former parent gave it.
- **`flui-rendering`**: a `SliverGridLayout` of no columns is read as one column, not divided by zero.
- **`flui-objects`**: the boxes and the sliver that ignore or absorb pointers withhold the
  accessibility actions of what they hold, so a screen reader cannot press what a finger cannot.
- **`flui-objects`**: a floating header brought back by a scroll stands below a pinned sliver before
  it, not under it, and a pinned header whose child is shorter than its room reports what it paints.
- **`flui-objects`**: a `RenderLimitedBox` predicts the baseline it lays out.
- **`flui-objects`**: the toolbar pages report the clip they paint, and hit and publish nothing
  outside it.
- **`flui-objects`**: a list that has measured its rows keeps its own estimate of the rest, and a new
  default estimate moves nothing.
- **`flui-rendering`**: a parent that hands a child constraints no size satisfies is told so by its
  own name in the error, and the child is not laid out under them.
- **`flui-rendering`**: an intrinsic size, dry layout or dry baseline asked over a child whose layout
  failed is computed again once the child is repaired.
- **`flui-rendering`**: a viewport is not laid out a second time by the extents it has just reported.
- **`flui-rendering`**: the place of a widget below a render object whose paint panicked is not
  asked of that object again: `PipelineOwner::transform_to` answers `None` through it.
- **`flui-rendering`**: a child whose layout failed under new constraints is laid out again when the
  former ones come back, not served the layout from before the failure.
- **`flui-widgets`**: a `Listener` whose captured value panics when it is dropped still releases the
  rest of its claims.
- **`flui-objects`**: a `RenderConstrainedBox` or a `RenderLimitedBox` asked for its height at no width in
  particular, or for its width at no height, asks its child within its own limits, as its layout does. So
  the answer above a text held to a width is the height the text takes. A `RenderIntrinsicWidth` with a
  step for the height asks its child for it as its layout does too.
- **`flui-objects`**: the intrinsic sizes of a `RenderBaseline`, a `RenderFittedBox` and the overflow
  boxes are the sizes their layouts take: a line placed below its child adds to the height, a fitted box
  answers for the scaled child, and an overflow box asks its child within the bounds it lays it out in.
- **`flui-objects`**: a `RenderConstrainedOverflowBox` that fills its room takes the size of its child
  along an axis without an end, not an infinite one.
- **`flui-rendering`**: a box whose parent laid it out and left it out of the picture lends the parent
  no baseline.
- **`flui-rendering`**: an object a render object listens to that panics as it is listened to no longer
  leaves the others of that node unheard, nor the node showing what it was before the update.
- **`flui-rendering`**: a mark an animation or a subscription makes while the host is asked for a frame
  rides that frame. An animation that changed at each such request asked for another without end.
- **`flui-objects`**: a row asked how high it is asks each child at the width the child takes while its height
  is open, at the most its share of the row, and one without a flex factor in an open width, as its layout
  does. It asked a loose child at its whole share, and one without a factor at its widest content.
- **`flui-objects`**: the room a `Wrap` holds for its overflow indicator stays when only the room across its
  runs changes.
- **`flui-objects`**: an `OverflowBar` asked how high it is answers for the form its layout takes, also
  where a child breaks narrower than its content is wide. It chose the form by the widths of the content.

### Removed

- **`flui-objects`**: the setters `set_painter`, `set_foreground_painter` and `set_preferred_size` of
  `RenderCustomPaint`.
- **`flui-objects`**: the setters of `RenderSliverClip`, `RenderDecoratedSliver`, `RenderPhysicalModel` and
  `RenderPhysicalShape`. The builders of the first are `with_clip_behavior`, `with_overlap_behavior` and
  `with_border_radius`.
- **`flui-objects`**: `RenderSliverOpacity`, in place of which `RenderOpacity` serves both trees; the
  setters `set_opacity` and `set_always_include_semantics` of `RenderOpacity`, and its `Clone`.
- **`flui-objects`**: `RenderSliverIgnorePointer`, in place of which `RenderIgnorePointer` serves both
  trees; the setters of the wrappers that are configurations now, most of their getters, their
  `Clone`, and `Default` but for `RenderMergeSemantics` and `RenderSliverSemanticsAnnotations`;
  `paint_count` and `increment_paint_count` of `RenderRepaintBoundary`, which nothing in the
  pipeline counted.
- **`flui-objects`**: the setters of `RenderAnnotatedRegion`, `RenderLeaderLayer`,
  `RenderFollowerLayer`, `RenderBackdropFilter`, `RenderColorFiltered`, `RenderImageFiltered` and
  `RenderDecoratedBox`, those of `RenderBlendGroup`, the getters nothing read, their `Clone`, and `RenderIgnoreBaseline::new`.
- **`flui-objects`**: `ClipGeometry`, `RoundedClipGeometry` and `Oval`, in place of which a clip holds
  a `ClipShape`; the setters of the clips and of `RenderShaderMask`, and `RenderClip::hard_edge` and
  `RenderClip::anti_alias`: `new` takes the `Clip`.
- **`flui-objects`**: the setters of `RenderListener` and of `RenderMouseRegion`, the switch
  `valid_for_mouse_tracker`, which nothing turned off, and the type `MouseRegionCallback`, which
  nothing took.
- **`flui-objects`**: `RenderSliverOffstage`, in place of which `RenderOffstage` serves both trees, and
  `set_offstage`, `Clone` and `Default` of the latter.
- **`flui-objects`**: `RenderSliverAnimatedOpacity`, in place of which `RenderAnimatedOpacity` serves
  both trees, and the setter `set_always_include_semantics` of the latter.
- **`flui-widgets`**: `FadeTransitionState` and `SliverFadeTransitionState`.
- **`flui-testing`**: `sliver_opacity_paint_alpha` and `sliver_opacity_skip_paint` of a widget test,
  which `opacity_paint_alpha` and `opacity_skip_paint` answer for both trees.
- **`flui-rendering`**: the compositing phase of a frame (ADR-0529): `FramePass::into_compositing`,
  `run_compositing` and the `Compositing` marker, so `into_paint` follows layout;
  `RenderUpdateImpact::COMPOSITING_BITS`, in place of which a setter returns `PAINT`; the hook
  `always_needs_compositing` of a render object, which is deleted from an implementation with nothing
  in its place; `mark_needs_compositing_bits_update` and `DirtyKind::Compositing`.
- **`flui-objects`**: the switches that forced a layer: `set_always_needs_compositing` of
  `RenderOpacity`, its `needs_compositing` and
  `RenderTransform::set_needs_compositing`. No widget set them.
- **`flui-objects`**: the setters of `RenderTransform` and of `RenderAnimatedTransform`, `without_alignment`, and
  `RenderTransform::set_track` with its `track`: a motion is drawn by `RenderAnimatedTransform::with_track`.
  `TransformMotion` and `ValueTrack`, in place of which stand the `Movement` of a `RenderAnimatedTransform` and
  its `Track`.
- **`flui-widgets`**: `SlideTransitionState`, `ScaleTransitionState` and `RotationTransitionState`.
- **`flui-devtools`**: `Phase::Compositing`, which no span reports now.
- **`flui-rendering`**: the layer of contexts below `LayoutContext` and `HitTestContext`:
  `RawBoxLayoutContext`, `RawSliverLayoutContext`, `RawBoxHitTestContext`, `RawSliverHitTestContext`,
  `ChildState`, `SliverChildState`, `LayoutContextApi`, `HitTestContextApi` and `IntoRenderObject`,
  with the hit results and cache keys of a protocol, `UsageByParent` and
  `Protocol::{CacheKey, LayoutContext, HitResult, HitEntry, HitTestContext, DefaultParentData}`. A
  render object's `ctx` keeps its type; `new`, `inner` and `inner_mut` of both contexts are gone,
  since the pipeline alone builds them. A parent of a changing child count names it
  `LayoutContext<'_, P, A, PD>`.
- **`flui-rendering`**: `push_transform`, `push_offset` and `pop_transform` of a hit-test context. A
  transform holds for a closure: `BoxHitTestContext::{with_transform, with_offset}`. A sliver's context
  had them without effect and has none now. `is_hit` is `is_within_bounds` on both contexts, and the
  sliver's `is_within_main_axis_range` is gone: compare `ctx.position().main_axis`.
- **`flui-rendering`**: hooks of a render object that nothing asked, or that answered the same
  everywhere. An implementation deletes its override: `RenderObject::{is_relayout_boundary, child_count}`,
  `RenderBox::{hit_test_behavior, create_default_parent_data}` and `RenderSliver::{child_main_axis_position,
  child_cross_axis_position, child_scroll_offset, absolute_size, absolute_size_relative_to_origin,
  create_default_parent_data}`. `RenderObject::sized_by_parent` goes too: an object that answered `true`
  was a relayout boundary under loose constraints, and now only tight constraints or the root make one.
- **`flui-rendering`**: `RenderAbstractViewport`, `RevealedOffset` and further items without a caller.
- **`flui-objects`**: `RenderCenter`, in place of which stands `RenderAlign::new(Alignment::CENTER)`,
  with `with_width_factor` and `with_height_factor`.
- **`flui-objects`**: `RenderMask::new` and its `Default`: the mask is a unit struct, mounted by
  `Mounted::new(RenderMask)`.
- **`flui-objects`**: the setters of the fifteen boxes of one child that are configurations now, and
  `has_visual_overflow` of `RenderConstraintsTransformBox` and `RenderFittedBox`, and `scale_factors`,
  `align_offset`, `source_offset` and `effective_transform` of the latter.
- **`flui-objects`**: `AnimatedSizeState`, and the setters of `RenderAnimatedSize`, its `state` and its
  `has_visual_overflow`.
- **`flui-testing`**: `fitted_box_transform` of a widget test, which nothing read.
- **`flui-objects`**: `RenderLimitedBox::DEFAULT_MAX_WIDTH` and `DEFAULT_MAX_HEIGHT`, which were `None`.
- **`flui-rendering`**: `context::DryBaselineChildRequest` and `context::DryBaselineChildResponse`: a dry
  baseline asks its child by `DryLayoutChildRequest`.
- **`flui-objects`**: the setters of `RenderContainer`, and its `child_offset` and `inner_size`: the latter is
  the size of the node less `margin()`.
- **`flui-objects`**: the setters of `RenderStack` and `RenderIndexedStack`, their `has_visual_overflow`,
  and `PositionedSpec`, which nothing outside them took.
- **`flui-objects`**: `RenderFlex::new`, which was `row`, and its `update_directions`,
  `update_layout_configuration` and `set_vertical_direction`.
- **`flui-objects`**: the setters of `RenderWrap`, its `update_configuration` and its `has_visual_overflow`.
- **`flui-objects`**: the setters of `RenderTable` and `RenderGrid`, `RenderTable::baseline_distance`,
  `with_column_widths`, `with_default_column_width` and `default_vertical_alignment`, and
  `RenderGrid::has_visual_overflow`.
- **`flui-objects`**: `RenderListBody`, in place of which stands `RenderFlex::column()` or `row()` with
  `MainAxisSize::Min` and `CrossAxisAlignment::Stretch`; its `RightToLeft` is `with_text_direction`, its
  `BottomToTop` `with_vertical_direction`.
- **`flui-objects`**: `RenderOverflowBar::update_configuration`.
