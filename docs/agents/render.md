# The render pipeline

For `flui-rendering`, `flui-objects`, `flui-layer`, `flui-painting`, `flui-engine` and the shaders.
[rust](rust.md) applies too; [`AGENTS.md`](../../AGENTS.md) says what "Rules a reader holds" are.

## Before the change

A pull request here says in its body which it is: it closes an item of
[gaps](../gaps.md#accepted-adr-sections-not-built-yet), fixes a defect, restructures inside the
accepted decisions and names the targets it holds, or makes a decision and carries its ADR. A change
that needs a decision no accepted ADR makes does not land ahead of that ADR.

## Current forms

| Need | Use | Not |
|------|-----|-----|
| A render object that lays its one child out in its own constraints, at its origin, and its view | a `#[derive(RenderConfig)]` struct whose `Render::Children` is `Through`, or `Through<Kept>` for a sliver that is cut or painted by its last layout, and a `ConfiguredView` (ADR-0521; `RenderOpacity` and `Opacity`, `RenderSliverClip` and `SliverClipRect`) | a `RenderBox` or a `RenderSliver` with setters that answer an impact, or a twin for the other protocol; [the wrappers left](../gaps.md#accepted-adr-sections-not-built-yet) move by ADR-0521 §8 |
| A box that gives its one child another room or place | the same with `Children = One<BoxProtocol>` and one `BoxLayout` body, which answers every question about its size too (`RenderPadding`, `RenderAlign`); `One<BoxProtocol, Kept>` where a hook reads where the child lies, the hook `present` where it is shown elsewhere (`RenderFittedBox`), the hook `transform` where the whole box is (`RenderContainer`, `RenderTransform`) | a `RenderBox` with a layout, a dry layout, a dry baseline and four intrinsics; [the families left](../gaps.md#accepted-adr-sections-not-built-yet) move by ADR-0521 §8 |
| A box of several children, each with a role of its own, or laid over each other | `Children = Many<BoxProtocol>`, the `Kids` its body takes one after another, `only_drawn` for a child that is picture alone and `Line::Of` for the one whose line is the box's (`RenderMask`); `Many<BoxProtocol, D>` where the box is told something of each child (`Kid::data`), with `Kept` where it cuts a child that leaves it, and `Line::Highest` for the line of the highest (`RenderStack`) | a `Variable` `RenderBox` that repeats the role of a child in `hit_test` and `visits_child_for_semantics`, or its place in a dry baseline |
| A box without children that shapes no text and keeps nothing of its layout | `Children = ()` with one `BoxLayout` body and the hook `paint` (`RenderSkeleton`) | a `Leaf` `RenderBox` with a dry layout and intrinsic sizes beside its `perform_layout`; [those left](../gaps.md#accepted-adr-sections-not-built-yet) move by ADR-0521 §8 |
| A box whose size depends on the frames before, or whose layout starts a motion | `#[remembers(M)]` on the configuration, `LayoutContext::memory` and `LayoutContext::remember`, and `LayoutContext::propose` to an `Rc` that `Decides` once the layout of the frame has ended (`RenderAnimatedSize`) | a field a layout writes, and a controller driven from `perform_layout` |
| A node drawn away from where it lies by a plain move | `RenderObject::own_move`, which the paint walk, the coordinates and the presented boxes add; the hook `transform` in a configuration | the move added by hand to each draw call and child offset, and again in `apply_paint_transform` |

## Rules a reader holds

- **Bounds agree with what is drawn.** Damage, cull and ink bounds are checked against the drawing
  under a rotation and a non-uniform scale, with a stroke's joins and a filter's spread, not only
  axis-aligned.
- **A fast route gives the general route's answer:** the same pixels, geometry and events for every
  input it accepts, and a test compares the two. A new draw or effect layer joins the engine's random
  scenes ([testing](../testing.md#random-scenes)), which compare a frame drawn in part with one drawn whole.
- **A resource is charged once and released once,** and a cache does not evict an entry the current
  frame still uses. What a device rebuild invalidates is cleared with it.
- **Shapes and filters are tested off the easy case:** four different elliptical corner radii, zero
  and negative ones included; a filter with an asymmetric 2D four-channel input, its output alpha
  clamped to `0.0..=1.0`. A changed `#[repr(C)]` GPU struct has a `const` assertion on its
  `size_of`.
- **A WGSL derivative** (`dpdx`, `dpdy`, `fwidth`, an implicit-LOD `textureSample`) is taken in uniform
  control flow, before the first branch on a per-fragment value. A branch on a uniform value above one
  carries `// wgsl-uniformity: uniform` and why. Native naga accepts a shader that breaks this; Tint,
  in every browser, refuses it.
- **A changed shader** of the engine carries a new `shipped.bin`, its Direct3D bytecode
  (`tools/shipped-bytecode.sh`, on Windows or under Wine, ADR-0646). A test on every system asks for it.
- **Layout answers from the real value:** no geometry from a stand-in (ADR-0054), and intrinsics,
  baselines and hit-testing are implemented, not left at their defaults. `SliverGeometry` comes from
  `new` or `with_extents` and the `with_*` builders; a field assigned afterwards leaves the derived
  ones stale.
- **One `wgpu::Instance`** creates both the adapter and its surface.
- **Owner state that keeps an id from an argument is a `Held`** (ADR-0565 §2), which only
  `RenderTree::held` makes, and the method that takes the id gets its row in
  `a_render_id_of_another_owner_resolves_nowhere`; a question put to kept state resolves the id it
  is asked with first.
