# ADR-0588: A model keeps its nodes, and an animation of it answers a scene for each moment

- **Status:** Implemented (2026-12-29)
- **Date:** 2026-12-29
- **Revised:** 2026-12-30 (§4: an animation moves the weights of morph targets,
  [ADR-0600](ADR-0600-a-mesh-has-other-shapes-as-the-vertices-they-move-and-an-instance-says-how-much-of-each.md);
  Consequences: two animations mix,
  [ADR-0601](ADR-0601-a-moment-of-a-model-is-a-pose-and-two-poses-of-it-mix.md))
- **Related:** [ADR-0434](ADR-0434-a-scene3d-draws-each-batch-of-identical-instances-in-one-instanced-draw-and-composites-translucent-ones-through-wboit.md)
  (what a scene is drawn from),
  [ADR-0435](ADR-0435-a-scene3d-shades-eight-punctual-lights-in-one-forward-loop-and-its-environment-as-sh9-radiance-through-a-precomputed-dfg-table.md)
  (the lights of a file),
  [ADR-0438](ADR-0438-a-meshs-live-surface-is-a-layer-subtree-recorded-under-its-id-and-entered-by-the-raycasts-uv.md)
  (an instance named by its index),
  [ADR-0439](ADR-0439-a-motion-track-is-a-pure-function-of-time-in-the-scene-that-the-raster-side-samples-on-a-cadence-and-the-hit-test-reads-at-the-events-time.md)
  (motion the executor samples without a UI frame)
- **Sources:** glTF 2.0, `KhronosGroup/glTF@748284ce8a88a147e7369ac404963d561a80b44f`
  `specification/2.0/Specification.adoc:3104-3500`; flutter_scene,
  `bdero/flutter_scene@2dc99664966035be003851e1b507f30b19907be9` `packages/flutter_scene/CHANGELOG.md`

## Context and problem statement

A `.glb` was read into a `Scene3d`: a list of meshes, each at its place in the world. The nodes that hold
one another were gone, and with them what the file says of time, so a model with a turning fan or a door
that opens stood still, and an application that wanted it to move had to know the numbers of the file.
What does FLUI keep of a model, and how does an application show it at a moment?

## Decision drivers

- The application says what is shown and when, as it does for every other widget: no player that lives
  beside the tree with a state of its own, to be started, stopped and disposed.
- A moment is a function of the file and the time. It can be asked for out of order, by a scrub bar, a test
  or a golden, and the same time gives the same picture.
- A frame costs its nodes, not its vertices.
- What an application says of an instance by its index holds in every frame.
- What the file says is what is shown: the defects others record are a step or a curve played as a straight
  line (`CHANGELOG.md:86`), a channel bound by the name of its node to the wrong one (`CHANGELOG.md:537`), and
  clips that lessen each other though they move different properties (`CHANGELOG.md:87`).

## Considered options

1. A retained tree of nodes the application changes, with a player that ticks.
2. A model that is a value, and an animation of it that answers a scene for a time.
3. The keys go into the scene, and the raster executor samples them as it does a motion track.

## Decision

Chosen: option 2.

### §1 `Model3d` is the file, `Scene3d` a moment of it

`Model3d::from_glb_bytes` keeps the nodes, each after the one that holds it, what stands at each, and the
animations. A clone shares them all. `Model3d::scene` is the model at rest, and is what
`Scene3d::from_glb_bytes` answers. That one does not read the animations, so a file whose animation is
broken still shows.

`Model3d::animations` and `Model3d::animation(name)` lend an `Animation3d<'_>`: a name, a duration and
`scene_at(Duration) -> Scene3d`. It borrows its model, so an animation cannot be asked of another one,
where its nodes would mean something else. A channel names its node by index, as the file does.

### §2 A moment is what glTF says of its time

A property goes from key to key by `STEP`, `LINEAR` or `CUBICSPLINE`, a rotation along the shorter arc, and
holds the first key before it and the last after it. Time that has passed the end shows the end: glTF
leaves the order of playing and the loop to the client, and here they are the caller's, by the time it
asks for. A property no channel names is at rest.

A rotation is a `UnitQuaternion` of `flui_foundation::geometry`, which `Matrix4::lerp` mixes by as well.

### §3 A scene of any moment can be drawn

The model at rest is checked as it is read. An animation is not, for all its moments: an instance it
carries past an `f32` gets a transform that draws nothing and is met by no ray, and keeps its index. A
model that has lights at rest is never lit by the light of a scene without any, so a moment that takes the
direction of its last light is dark, and a light carried past an `f32` does not shine.

### §4 A file is refused for what glTF does not allow

Times that do not rise, values that fit no interpolation, a rotation of no length, two channels for one
property and one that moves, turns or scales a node placed by a matrix refuse the `Model3d`. The vectors that all
animations of a file hold together are bounded (4 194 304), since many channels may name one accessor. The
`weights` of the morph targets a node shows are a channel beside those of its place (ADR-0600). The pointers
of `KHR_animation_pointer` move nothing, and their keys count
for the duration.

### Consequences

- Good, because a scrub bar, a spring, a scroll offset or a controller drives an animation: whatever gives
  a time does.
- Good, because the engine is not touched: a moment differs from the next in its lights and in the transforms of its
  instances, which are per-instance data already.
- Bad, because each frame of an animation is a frame of the UI thread: a build, a scene and its record. A
  moment is a pure function of the model and the time, which is what option 3 would sample, so it may be
  added under the same types.
- Good, because a pose stands between the time and the scene, so two animations of a model mix (ADR-0601).
- Good, because a skin asks nothing more of it: the pose of its joints is the places of their nodes (ADR-0592).
- Neutral, because every scene has a new identity, as each change of a scene has.

### Confirmation

- `scene3d_animations`: `a_property_goes_from_key_to_key_as_its_file_says`,
  `a_rotation_turns_along_the_shorter_arc`, `what_a_node_holds_goes_with_it`,
  `an_animation_out_of_range_leaves_a_scene_that_can_be_drawn`,
  `a_channel_with_nothing_to_move_moves_nothing`, `keys_that_gltf_does_not_allow_refuse_the_model`,
  `an_animation_at_its_duration_is_at_its_last_key`, `the_keys_of_a_file_are_bounded_together`,
  `a_moment_allocates_the_same_for_any_number_of_nodes`.
- The lifetime of `Animation3d<'_>`: the compiler refuses one that outlives its model.

## Pros and cons of the options

### Option 1: a tree the application changes

- Good, because it is what flutter_scene (`SceneModel.animations`, `CHANGELOG.md:766`) and most engines do,
  with masks and weights of clips.
- Bad, because the state of the player is a second owner of what is shown, beside the widget that asked for
  it, and a frame depends on the frames before it.
- Bad, because a node found by its name is found wrongly where two share one.

### Option 2: a value and a function of time

- Good, because there is nothing to tick, to stop or to dispose, and a test asks for one moment.
- Bad, because the scene is built anew for each moment: its list of instances is copied, though not their
  meshes or images.

### Option 3: the executor samples the keys

- Good, because a model moves while the UI thread is busy.
- Bad, because hit testing, the children that stand on a mesh and the semantics of ADR-0438 read the scene
  on the UI thread, and would each need the time of the frame they answer for.
- Bad, because it does not help a time that a gesture gives.
