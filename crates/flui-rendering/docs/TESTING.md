# Render-object test harness (`flui_rendering::testing`)

Headless integration testing for `RenderBox` and `RenderSliver` types through the
**real** [`PipelineOwner`](../src/pipeline/owner.rs) pipeline: no mocks, no GPU,
no window.

## Enabling

The module is **off by default** so it never lands in release builds.

| Consumer | How to enable |
|----------|----------------|
| This crate's own tests / benches / examples | Automatic via the self `dev-dependency` with `features = ["testing"]` |
| Downstream crates | `flui-rendering = { features = ["testing"] }` |
| `testing::strategy`, the `proptest` strategies | `features = ["strategy"]`, which turns `testing` on |

```bash
cargo test -p flui-rendering
cargo test -p flui-objects --test render_object_harness
cargo test -p flui-rendering --test rendering_it animation_pipeline
```

## Design

```text
TreeNode spec  →  RenderTester::mount  →  run_layout | run_frame
                                              ↓
                                         LayoutRun | FrameRun
                                              ↓
                                         Probe (offset, hit, render_snapshot, …)
```

1. **Describe** a tree with [`box_node`](../src/testing/tree.rs) /
   [`sliver_node`](../src/testing/tree.rs), optional [`ParentDataSeed`](../src/testing/parent_data.rs),
   and [`TreeNode::label`](../src/testing/tree.rs).
2. **Drive** the production pipeline at the depth you need.
3. **Inspect** through the shared [`Probe`](../src/testing/inspect.rs) trait and,
   for proxy query contracts, [`BoxQueryRun`](../src/testing/queries.rs).
4. **Animate** with multi-frame helpers on [`FrameRun`](../src/testing/harness.rs).

Snapshots combine each render object's **own fields** (its [`Inspect`](../../flui-foundation/src/inspect/fields.rs)
impl, its configuration, then what a parent-data view set on it as `parent.<name>` fields, such as
`parent.flex`) with the **facts** of its node: what the tree committed (`offset`, `size`,
sliver `geometry`, the dirty flags) and what the object's layout computed beyond that (its
`inspect_layout`, such as `shown` or `shrink_wrap_extent`). Names use **snake_case**;
read a field by type with `node.get::<f64>("width")` and a fact with
`node.fact_as::<u64>("shown")`.

## Core API

### Tree builders

| Item | Role |
|------|------|
| `box_node(obj)` | Box-protocol render object node |
| `sliver_node(obj)` | Sliver-protocol render object node |
| `TreeNode::child` / `children` | Nesting |
| `TreeNode::label("name")` | Register label for `run.id("name")` |
| `TreeNode::with_parent_data_seed` | Stack / flex / sliver parent metadata |
| `TreeNode::with_stack_parent_data` | Shorthand for stack positioning |
| `TreeNode::with_flex_parent_data` | Shorthand for flex factors |

### `RenderTester`

| Method | Returns | Purpose |
|--------|---------|---------|
| `mount(spec)` | `Self` | Configure from a `TreeNode` |
| `with_constraints(c)` | `Self` | Root box constraints |
| `with_size(size)` | `Self` | Tight root size |
| `run_mount()` | `LayoutRun` | Mounted, not laid out (what a render object describes before its first layout) |
| `run_layout()` | `LayoutRun` | Layout phase only (geometry / offsets) |
| `run_frame()` | `FrameRun` | Full frame (layout → paint → semantics) |

### `LayoutRun`

| Method | Purpose |
|--------|---------|
| `root()` | Root `RenderId` |
| `owner()` / `owner_mut()` | Escape hatch to the `PipelineOwner` |
| `update::<T>(id, edit)` | Mutate + `mark_needs_layout` (Box or Sliver) |
| `update_paint::<T>(id, edit)` | Mutate + paint-dirty (no layout pass here) |
| `mark_needs_paint(id)` | Paint-dirty only |
| `relayout()` | Re-run layout after `update` |
| [`BoxQueryRun`](../src/testing/queries.rs) | Intrinsics / dry layout / dry baseline (see below) |

Implements [`Probe`](../src/testing/inspect.rs) and [`BoxQueryRun`](../src/testing/queries.rs).

### `FrameRun`

| Method | Purpose |
|--------|---------|
| `painted()` | Whether the last frame produced a layer tree |
| `is_clean()` | No dirty nodes remain |
| `layer_tree()` | Last `LayerTree`, if any |
| `structure()` | Layer kind names (pre-order) |
| `picture_bounds()` | First picture layer bounds |
| `report()` / `pump()` | `FrameReport` snapshot; run another frame |
| `pump_frames(n)` | `n` consecutive frames, collect reports |
| `pump_idle_frames(n)` | Skip `n` settled frames (panics if anything paints) |
| `update::<T>(id, edit)` | Layout mutation (Box or Sliver) |
| `update_paint::<T>(id, edit)` | Paint mutation |
| `advance_layout::<T>(id, edit)` | `update` + `pump` |
| `advance_paint::<T>(id, edit)` | `update_paint` + `pump` |
| `simulate(ticks, \|t, run\| …)` | Per-tick callback then auto-`pump` |
| `paint()` | `FramePaint` of the last frame: `opacities()` (every opacity layer's alpha, pre-order), `pictures()` (picture layer count) |

Implements [`Probe`](../src/testing/inspect.rs) and [`BoxQueryRun`](../src/testing/queries.rs).

### `Probe` (shared inspection)

| Method | Purpose |
|--------|---------|
| `id("label")` / `try_id` | Resolve labeled node |
| `offset(id)` | Committed paint offset |
| `box_geometry(id)` | Committed box size |
| `sliver_geometry(id)` | Committed sliver geometry |
| `hit(x, y)` / `hit_first` | Hit-test path (leaf-first) |
| `render_snapshot()` | Typed snapshot of the whole render tree |
| `node_snapshot(id)` | Typed snapshot of one node (`get::<T>("name")`, `fact_as::<T>("size")`) |
| `dump()` | Printable outline (for failure messages) |

### `BoxQueryRun` (intrinsics / dry probes)

Implemented on both [`LayoutRun`](../src/testing/harness.rs) and
[`FrameRun`](../src/testing/harness.rs). The queries use the production
[`PipelineOwner`](../src/pipeline/owner.rs) memoization path. They do **not**
require a prior layout pass, but you can call them after `run_layout` or
`run_frame` to assert proxy forwarding contracts. `check_predictions` is the
exception: it bypasses the caches and asks only boxes whose layout is current, so
on a tree that was never laid out it asks nothing; the `Coverage` it returns lists
the boxes it asked, those it left stale and those never laid out.

| Method | Purpose |
|--------|---------|
| `intrinsic_dimension(id, dimension, extent)` | Raw intrinsic dispatch |
| `min_intrinsic_width(id, height)` | Minimum intrinsic width at a height |
| `max_intrinsic_width(id, height)` | Maximum intrinsic width at a height |
| `min_intrinsic_height(id, width)` | Minimum intrinsic height at a width |
| `max_intrinsic_height(id, width)` | Maximum intrinsic height at a width |
| `dry_layout(id, constraints)` | Size under constraints, without laying out |
| `dry_baseline(id, constraints, baseline)` | Baseline under constraints, without laying out |
| `check_predictions()` | The intrinsics, dry layout and dry baseline of every box whose layout is current, held to that layout, with queries that bypass the caches, and the `Coverage` of the boxes asked ([`predictions`](../src/testing/predictions.rs), ADR-0406 §4) |

```rust
use flui_objects::{RenderColoredBox, RenderOpacity};
use flui_rendering::layout::Mounted;
use flui_rendering::testing::{BoxQueryRun, RenderTester, box_node};
use flui_foundation::geometry::Size;

let constraints = flui_rendering::constraints::BoxConstraints::new(0.0, 200.0, 0.0, 200.0);
let mut run = RenderTester::mount(
    box_node(Mounted::new(RenderOpacity::opaque()))
        .child(box_node(RenderColoredBox::red(40.0, 40.0))),
)
.with_constraints(constraints)
.run_layout();

assert_eq!(run.min_intrinsic_width(run.root(), 100.0), 40.0);
assert_eq!(
    run.dry_layout(run.root(), constraints),
    Size::new(40.0, 40.0),
);
```

### Assertion helpers ([`assertions`](../src/testing/assertions.rs))

| Function | Purpose |
|----------|---------|
| `assert_properties(node, &[&str])` | Required field names |
| `assert_descendant_properties(tree, kind, required)` | Descendant field contract |
| `assert_has_committed_size(node)` | `size` fact present |
| `assert_has_committed_geometry(node)` | Sliver `geometry` fact present |

### Seam records ([`seam`](../src/testing/seam.rs))

The text of what a pipeline holds once a frame has run, for comparing two frames (ADR-0406
§1). A render object or a semantics node is a line, named by its place in the walk; no record
holds a `RenderId`, a `SemanticsId` or a dirty flag.

| Function | Record |
|----------|--------|
| `configuration(&owner)` | Each render object's kind and the fields it describes itself by |
| `layout(&owner)` | Each render object's protocol, constraints, size or sliver geometry, offset and what its layout computed beyond them (`inspect_layout`): every fact but the owed ones (`OWED_FACTS`) |
| `paint(&owner)` | The frame's content and each published boundary's: effect layers, paint runs with their commands, child slots |
| `semantics(&owner)` | Each semantics node the pipeline assembled, by depth: its configuration (role, names, states, live region, set position, scroll position, actions and custom actions), its transform and its rect; `None` while semantics are off |
| `write_command(&mut record, depth, command)` | One draw command as a line: an image by its size and a digest of its pixels, a paragraph with its spans, a texture by its number among the textures of the record (`Texture#2`) |

### `FrameReport`

Snapshot returned by `pump` / `advance_*` / `simulate`: `painted`, `structure`
(with depth), `picture_bounds`, `dirty`. Implements `Display`.

## Examples

### Single frame — layout + paint

```rust
use flui_objects::{RenderColoredBox, RenderPadding};
use flui_rendering::layout::Mounted;
use flui_rendering::testing::{RenderTester, Probe, box_node};
use flui_foundation::geometry::{Offset, Size};

let run = RenderTester::mount(
    box_node(Mounted::new(RenderPadding::all(5.0)))
        .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
)
.with_size(Size::new(200.0, 200.0))
.run_frame();

let child = run.id("child");
assert_eq!(run.offset(child), Offset::new(5.0, 5.0));
assert_eq!(run.structure(), vec!["Offset", "Picture"]);
assert!(run.painted());
```

### Layout only

```rust
let run = RenderTester::mount(/* … */).run_layout();
assert_eq!(run.box_geometry(run.root()), Size::new(200.0, 200.0));
```

### Stack positioned child (`ParentDataSeed`)

```rust
use flui_objects::{RenderColoredBox, RenderStack};
use flui_rendering::layout::Mounted;
use flui_rendering::parent_data::StackParentData;
use flui_rendering::testing::{RenderTester, Probe, box_node};

let run = RenderTester::mount(
    box_node(Mounted::new(RenderStack::new()))
        .child(box_node(RenderColoredBox::red(80.0, 80.0)).label("base"))
        .child(
            box_node(RenderColoredBox::green(20.0, 20.0))
                .with_stack_parent_data(StackParentData::new().with_top(12.0).with_left(18.0))
                .label("positioned"),
        ),
)
.with_size(Size::new(120.0, 120.0))
.run_layout();

assert_eq!(run.hit_first(25.0, 20.0), Some(run.id("positioned")));
```

### Multi-frame layout animation

```rust
let mut run = RenderTester::mount(/* padding + child */).run_frame();
let pad = run.root();
let child = run.id("child");

run.simulate([0.0, 0.5, 1.0], |t, run| {
    let padding = 5.0 + 50.0 * t;
    run.update::<Mounted<RenderPadding>>(pad, |node| {
        let _ = node.update(&mut RenderPadding::all(padding));
    });
});
assert_eq!(run.offset(child), Offset::new(55.0, 55.0));
```

### Paint-only (color / opacity)

```rust
// Color — read the typed field
run.advance_paint::<RenderColoredBox>(leaf, |b| {
    b.set_color([0.0, 1.0, 0.0, 1.0]);
});
assert_eq!(
    run.node_snapshot(leaf).get::<Rgba>("color"),
    Ok(Rgba::new(0.0, 1.0, 0.0, 1.0)),
);

// Opacity — assert via layer tree
run.advance_paint::<Mounted<RenderOpacity>>(fade, |o| o.update(&mut RenderOpacity::new(0.5)));
assert!(run.structure().contains(&"Opacity"));
assert_eq!(run.paint().opacities(), [0.5]);
```

### `AnimationController` integration

See [`tests/animation_pipeline.rs`](../tests/animation_pipeline.rs): call
`ctrl.tick_at(t)` then `run.advance_layout` and assert `offset` /
`picture_bounds` each frame. Finish with `run.pump_idle_frames(2)` to prove
the pipeline settles.

### CI catalog

[`flui-objects/tests/render_object_harness.rs`](../../flui-objects/tests/render_object_harness.rs) mounts every
exported `RenderBox` / `RenderSliver` type. `catalog_covers_every_render_object_name`
fails CI if a new render object lacks harness coverage.

## Cross-crate dependencies

| Crate | Re-use |
|-------|--------|
| [`flui_layer::testing`](../../flui-layer/README.md) | Layer-tree walkers (`structure`, `first_picture_bounds`, `opacity_alphas`, `picture_count`) |
| [`flui_foundation`](../../flui-foundation/docs/TESTING.md) | `inspect` snapshot query API for structured assertions |
| [`flui_painting::testing`](../../flui-painting/src/testing.rs) | Display-list recording when testing paint in isolation |

## Paint snapshots & phase pumping

_Design reference: [`docs/plans/2026-06-14-render-harness-paint-phase-design.md`](https://github.com/vanyastaff/flui/blob/e30ab7194d50ac1c11ffe17c59230958d2fbeecd/docs/plans/2026-06-14-render-harness-paint-phase-design.md)_

Sub-project A of render-harness 2.0 adds three integrated capabilities:

- **A.1** — Phase-granular run handles (compile-checked, not runtime-gated).
- **A.2** — Structural layer-tree + display-list snapshot via `insta`.
- **A.3** — Fallible run entry points, and reading an overflow answer from the object.

### A.1 — Phase-granular run handles

`RenderTester` drives a frame up to the phase a test needs:

| Method | Returns | Stops after |
|--------|---------|-------------|
| `run_layout()` | `LayoutRun` | Layout — geometry / offsets available |
| `run_to_paint()` | `PaintRun` | Paint — cheapest handle with a `LayerTree` |
| `run_frame()` | `FrameRun` | Full frame (layout → paint → semantics) |
| `run_to_semantics()` | `SemanticsRun` | All three phases (semantics stub; B's finders come later) |

Each handle drives the owner's passes (`FramePass`) up to its phase and stops.
The guarantee is **compile-time**: `LayoutRun` has no `snapshot` method — calling it is a
compile error, not a runtime panic:

```rust
use flui_objects::RenderColoredBox;
use flui_rendering::testing::{RenderTester, box_node};

// cheapest handle that exposes the painted layer tree
let run = RenderTester::mount(box_node(RenderColoredBox::red(40.0, 40.0)))
    .with_size(flui_foundation::geometry::Size::new(40.0, 40.0))
    .run_to_paint();
assert!(run.layer_tree().is_some());

// compile_fail — snapshot lives only on PaintRun / FrameRun:
// let layout = RenderTester::mount(…).run_layout();
// let _ = layout.snapshot(); // error[E0599]: no method named `snapshot`
```

`LayoutRun` exposes no layer tree; use `run_to_paint` or `run_frame` when you need
painted output.

### A.2 — Structural paint snapshot

`PaintRun` and `FrameRun` carry two snapshot helpers:

| Method | Purpose |
|--------|---------|
| `snapshot()` | Serialize the full painted `LayerTree` to stable indented text |
| `snapshot_of(node)` | Same, scoped to `node`'s layer subtree (falls back to full tree until `RenderId → LayerId` mapping is available) |

The serialized format is stable across runs: floats are 2-decimal, colors are `#RRGGBBAA`,
children appear in insertion order, and no hash-map iteration is involved.  Example snapshot
output for a `RenderColoredBox::red(40, 40)`:

```text
Offset dx=0.00 dy=0.00
  Picture bounds=(0.00,0.00 40.00x40.00)
    DrawRect rect=(0.00,0.00 40.00x40.00) fill #FF0000FF
```

**Pin snapshots with `insta`:**

```rust
use flui_objects::RenderDecoratedBox;
use flui_rendering::layout::Mounted;
use flui_rendering::testing::{RenderTester, box_node};
use flui_foundation::geometry::Size;

let run = RenderTester::mount(box_node(Mounted::new(RenderDecoratedBox::new(/* decoration */))))
    .with_size(Size::new(80.0, 60.0))
    .run_to_paint();                    // or .run_frame()

insta::assert_snapshot!("my_widget", run.snapshot());    // pinned to tests/snapshots/
```

**`insta` workflow:** run `cargo insta review` to inspect diffs and accept or reject them.
Committed `.snap` files are reviewed like code — never auto-accept blindly.  Snapshot files
live in `crates/flui-objects/tests/snapshots/`.

### A.2.1: typed reads of a frame

A test that asks one question of a frame reads it through types, not through the snapshot's
text. `RenderReads` is implemented for every run, and `flui_testing`'s `Frame` makes the same
reads of a window's frame by the same names:

| Read | Answer |
|------|--------|
| `only::<R>()` | The `RenderGeometry` of the one render object of type `R`; a `RenderObjectCount` error for none or several |
| `render_all::<R>()` | The geometry of every `R`, in tree order |
| `read_all::<R, T>(read)` | Every `R` with its geometry and the value `read` copies out of it |
| `geometry::<R>(at)` and `read::<R, T>(at, read)` | The one `R` at or under the node `at` |
| `FrameRun::draw_list()` | The frame's `DrawList`: every `DrawCommandBuf` in paint order, its `transform` placing it in the root |
| `FrameRun::draw_commands(at)` | The commands `at` and the render objects under it painted |

`DrawList` answers the usual questions without a `match` at the call: `rects()` (each
rectangle where it stands, with its colour), `rects_of(color)` (where the ones of one colour
stand), `texts()`, `colors()`, `clips()`, and `count` and
`position` over a predicate on `DrawOp` for the rest.

```rust
use flui_objects::RenderColoredBox;
use flui_painting::{DrawOp, styling::Color};
use flui_rendering::testing::{RenderReads, RenderTester, box_node};
use flui_foundation::geometry::Size;

let run = RenderTester::mount(box_node(RenderColoredBox::red(40.0, 40.0)))
    .with_size(Size::new(40.0, 40.0))
    .run_frame();

assert_eq!(run.only::<RenderColoredBox>().unwrap().size, Some(Size::new(40.0, 40.0)));
assert_eq!(run.draw_list().colors(), [Color::RED]);
assert_eq!(run.draw_list().count(|op| matches!(op, DrawOp::Shadow { .. })), 0);
```

**There is no pattern language for an op sequence.** The list is owned Rust values: an order
is asserted with `position`, a whole sequence with `matches!` over a slice of `&DrawOp`, and a
change that is meant to be seen whole goes to `snapshot()`.

### A.3 — Fallible runs and overflow inspection

#### `try_run_frame` / `try_run_layout`

The default `run_layout` / `run_frame` panic on any `RenderError`.  The fallible variants
surface the error instead:

| Method | Returns | Use for |
|--------|---------|---------|
| `try_run_layout()` | `Result<LayoutRun, RenderError>` | Layout errors (`UnboundedConstraint`, `ContractViolation`, …) |
| `try_run_frame()` | `Result<FrameRun, RenderError>` | Layout errors, and a frame in which a paint panicked: the run is returned and `FrameRun::paint_panics` lists the panics |

A render object whose `paint_raw` panics does not fail the frame (ADR-0478): the walk fills its
box with `flui_rendering::error::error_fill`, leaves its subtree out, and the owner reports it.
`run_frame` and `FrameRun::pump` panic on such a report; `try_run_frame` and
`FrameRun::try_pump` keep it:

```rust
use flui_rendering::testing::{RenderTester, box_node};

// PanicPaintBox is any RenderObject whose paint_raw panics.
let run = RenderTester::mount(box_node(PanicPaintBox::new()))
    .with_size(flui_foundation::geometry::Size::new(10.0, 10.0))
    .try_run_frame()
    .expect("a paint panic is contained in its node");

assert_eq!(run.paint_panics().len(), 1);
assert_eq!(run.paint_panics()[0].render_object, "PanicPaintBox");
```

#### Reading an overflow answer

Overflow is a flag on the render object, not an error variant, and `flui_rendering::testing`
has no reader for it: the boxes that answer it live in `flui-objects`. A test reads the
object's own `has_visual_overflow()` through the run's owner:

```rust
use flui_objects::{RenderColoredBox, RenderWrap};
use flui_rendering::testing::{Probe, RenderTester, box_node};
use flui_foundation::geometry::Size;

let run = RenderTester::mount(
    box_node(RenderWrap::new())
        .label("wrap")
        .child(box_node(RenderColoredBox::red(40.0, 100.0))),
)
.with_size(Size::new(50.0, 50.0))
.run_layout();

let wrap = run
    .owner()
    .render_object::<RenderWrap>(run.id("wrap"))
    .expect("the labelled node is the wrap");
assert!(wrap.has_visual_overflow());   // a child 100 high in a box of 50
```

A box whose clip follows an `OverflowClip` answers `true` before its first layout and after
a layout that failed, that a descendant degraded or whose size the walk refused: it then
clips to the size it keeps. The rows of
[`flui-objects/tests/harness/shown.rs`](../../flui-objects/tests/harness/shown.rs) read the
answer this way for each such box.

### Dogfood integration tests

[`flui-objects/tests/harness_snapshot.rs`](../../flui-objects/tests/harness_snapshot.rs) covers paint-logic-heavy objects
(not tautological single-rect tests) in the `paint_snapshots` test:

| Snapshot | Object | What the snapshot proves |
|----------|--------|--------------------------|
| `colored_box` | `RenderColoredBox` | Structural paint snapshot of a plain fill |
| `decorated_box` | `RenderDecoratedBox` | Shadow → fill → border command order |

The same file's `scrolling_lazy_sliver_request_band_tracks_scroll_position_and_stays_bounded`
(a row of `family_sliver_lists`, not a snapshot) proves `RenderSliverList`'s render-side windowing math tracks scroll
position and stays bounded. Through a real `ChildManager`,
[`flui-widgets/tests/lazy_list.rs`](../../flui-widgets/tests/lazy_list.rs)
(`lazy_list_view_builder_stateful_items_init_and_dispose_with_the_band`) checks sampled items
initializing as they enter the band and disposing as they leave it, and an item beyond the band
staying unbuilt; a bound on how many items are resident end to end is **Unasserted:** no test
pins this.

## See also

- Workspace overview: [`docs/testing.md`](../../../docs/testing.md)
- Production animation tests: [`tests/animation_pipeline.rs`](../tests/animation_pipeline.rs)
