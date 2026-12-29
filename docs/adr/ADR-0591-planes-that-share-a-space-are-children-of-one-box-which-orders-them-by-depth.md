# ADR-0591: Planes that share a space are children of one box, which orders them by depth

- **Status:** Accepted (2026-12-29)
- **Date:** 2026-12-29
- **Related:** [ADR-0436](ADR-0436-a-tilted-card-is-its-live-subtree-under-a-perspective-transform-and-a-scene-view-picks-meshes-by-raycast.md)
  (one tilted card), [ADR-0437](ADR-0437-a-transform-layer-with-a-perspective-row-draws-its-subtree-offscreen-and-composites-it-through-a-per-fragment-projective-resample.md)
  (each transform layer flattens, which this record keeps), [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  (a transform states its motion)
- **Sources:** CSS Transforms Module Level 2, §3 "Transform rendering" and `transform-style`,
  `backface-visibility`, <https://www.w3.org/TR/css-transforms-2/>; M. E. Newell, R. G. Newell and
  T. L. Sancha, "A solution to the hidden surface problem", ACM 1972 (the test of one polygon
  against the plane of another, which §2 does not take)

## Context and problem statement

`Transform3d` turns one live widget under a camera. A cube, a carousel or a deck of cards is several
live widgets in one space, and FLUI has no way to state it: a transform inside a transform flattens
at each layer (ADR-0437 §1), so two turns do not compose as one 4x4 matrix, and siblings are drawn in
the order of the tree, whichever is nearer. How does an application place several live widgets in one
space, and what keeps drawing, hits, coordinates, damage and semantics in agreement about it?

## Decision drivers

- Everything that answers where a box stands reads one flattened map a link: the walk of a hit, a
  coordinate query, a semantics node, the damage of the scene, the contrast audit. A second rule
  beside it would have to reach each of them.
- What is nearer is drawn later and hit first, by one order.
- The planes are live widgets: text, focus, input method, semantics.
- A turn of the space is a tick of paint, with no layout and no paint of what stands on the planes.

## Considered options

1. **A box that owns the space**: its children are the planes, each with its whole matrix into the
   space; the box multiplies the camera in, orders them and draws each under one transform layer.
2. **A flag on a transform** that keeps the depth of its subtree, as `transform-style: preserve-3d`
   does, and a compositor that gathers the planes below.
3. **Meshes**: a `Scene3dView` with a quad for each plane and its widget as the surface
   (ADR-0438), ordered by the depth buffer.
4. **A z-index the application computes** for siblings, each a `Transform3d`.

## Decision

Chosen option: 1, because every reader of a place keeps the rule it has, and the depth of a plane
is known where the order is decided.

### §1 The box

`flui_objects::RenderSpace3d` has a `Placement3d` for each child, `{ pose: Matrix4, back: BackFace }`, and
for all of them a camera distance and a pose of the space. It lays each child out loosely, takes the
size of the largest as its own, and stands each in the middle. The matrix of child `i` is
`C · camera(d) · space · pose(i) · C⁻¹`, `C` the move to the middle of the box: the camera looks at
the middle, and the origin of the space is there.

`flui_widgets::Space3d::new(planes)` takes `Plane3d`s, `Plane3d::new(child).pose(matrix)`. A pose is a
`Matrix4`: groups of planes compose by the product of their matrices, in the application's code, and
no group type exists. There is nothing between the space and its planes that could flatten them,
which in CSS an opacity, a clip or a filter does silently.

`BackFace::Hidden` neither draws, hits nor speaks a plane whose back is to the camera: the two sides of
a card that flips. The side that shows is the one the camera stands on, which is one side for the whole
plane; one seen from its edge is not drawn.

### §2 The order

Of two planes whose boxes share a part of the screen, the one that is nearer there is drawn later. After
the division by `w` a plane is still a plane, so the difference of two depths is an even slope over what
they share, and its signs at the corners of that part say all: one sign, and that plane covers the
other wherever both are seen; both signs, and the planes cross. A box is cut in front of the camera
first. One that is behind it, or is seen from its edge, is not drawn, hit or spoken, and orders nothing.

Two that differ by less than a thousandth of a logical pixel after that division, which is more in the
space the farther they are, stand in the order of the list. Of two that cross, the one that is nearer by
the sum of the differences at those corners is drawn later. The boxes are drawn in a topological order of these relations, which takes the earliest of
the list where several can be next. Where three or more go round in a circle, as woven bars do, the
farthest of that circle is drawn first. The hit walk goes through the same order backwards.

Sorting by the distance of the middles alone is what most cube and carousel widgets do, and it is wrong
where a wide plane passes behind a narrow one: its middle may be nearer. The painter's test of one
polygon against the plane of the other (Newell) is exact where such a plane divides the two, and has no
answer for two that lie edge to edge, each through the plane of the other and past its box.

What a widget draws past its box, a shadow or an open overflow, is not asked about. The order costs a
test for each pair. A space is made for tens of planes, and hundreds of cards are a list.

### §3 What a turn repaints

A pose, the camera and the space's pose are paint: a change writes the transform layers of the planes
and their order. `Space3d` puts each plane's child behind a repaint boundary, so a turn paints
the space, and no node that stands on the planes. The size and the text baseline of the space are those of its
children before any pose.

### Consequences

- Good, because a hit, a coordinate, a semantics rect and the damage follow with no change to any of
  their readers. What a reader gets wrong for one tilted card, it gets wrong here: the semantics rect of
  a plane that goes on past the camera (`docs/gaps.md`).
- Good, because the order is exact for boxes that neither cross nor go round in a circle.
- Bad, because those are drawn whole. Cutting them takes a
  composite of one plane's picture in parts, before and after another's (`docs/gaps.md`).
- Bad, because a plane is a picture under a projective resample, as every tilted card is (ADR-0437).
- Neutral, because the order of the tree, and with it of focus and of what a screen reader reads,
  stays that of the list. A side turned away stays mounted, and the application keeps the keyboard off it
  with `ExcludeFocus`, as on a hidden face of a mesh (ADR-0438 §4).

### Confirmation

- `flui-objects`' harness, `space_3d_draws_its_planes_from_the_farthest_and_hits_the_nearest`,
  `space_3d_draws_a_wide_plane_behind_a_narrow_one_first`,
  `space_3d_neither_draws_nor_hits_a_hidden_back`; `layout::space_3d::order`'s
  `the_nearer_of_any_two_is_drawn_last`, `no_face_of_a_cube_is_drawn_over_one_that_hides_it` and
  `a_circle_is_broken_by_one_of_its_own`.
- `flui-widgets` `space_3d::a_turn_of_a_space_paints_nothing_on_its_planes`.

## Pros and cons of the options

### 2. A flag that keeps the depth

- Good, because it is what a web author knows, and existing `Transform3d`s would nest.
- Bad, because each reader of a flattened map learns when not to flatten, the hit walk learns to order
  boxes across subtrees, and any layer between two transforms has to be given a meaning.
- Bad, because a property that another one turns off silently is the best known trap of the feature.

### 3. Meshes

- Good, because the depth buffer orders each pixel, crossing planes included.
- Bad, because a plane is a texture of a fixed size on a lit mesh, translucent ones go through an
  approximation of their order, and the caret and native views do not survive it (ADR-0436 §1,
  option 2).

### 4. A z-index

- Good, because nothing is added.
- Bad, because every application writes the test of §2, or the wrong one.
