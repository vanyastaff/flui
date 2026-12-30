# ADR-0601: A moment of a model is a pose, and two poses of it mix

- **Status:** Implemented (2026-12-30)
- **Date:** 2026-12-30
- **Revised:** 2026-12-30: two poses mix in a part of a model (§4).
- **Related:** [ADR-0588](ADR-0588-a-model-keeps-its-nodes-and-an-animation-answers-a-scene-for-each-moment.md)
  (a model, its animations and the scene of a moment),
  [ADR-0592](ADR-0592-a-mesh-that-bends-at-its-joints-is-bent-once-before-the-passes-that-draw-it.md)
  (the pose of a skin, made from the places of its joints),
  [ADR-0600](ADR-0600-a-mesh-has-other-shapes-as-the-vertices-they-move-and-an-instance-says-how-much-of-each.md)
  (the weights a pose has beside its places)
- **Sources:** Filament, `google/filament@4ba9a34739acd325f3fad13cbd5fde3ca8b33eac` `libs/gltfio`; three.js,
  `mrdoob/three.js@33f7dedd58bd75e16e468e7c84cd7fa6a70ee888` `src/animation/PropertyMixer.js`; Bevy,
  `bevyengine/bevy@0438cc105c4d53f3f640a20e9604df241fd52028` `crates/bevy_animation/src/graph.rs`;
  ozz-animation, `guillaumeblanc/ozz-animation@744eb9d99f606eda849acb0b1204f7a3dc20bca1`
  `src/animation/runtime/blending_job.cc`; flutter_scene,
  `bdero/flutter_scene@2dc99664966035be003851e1b507f30b19907be9` `packages/flutter_scene/CHANGELOG.md`;
  D. Holden, ["Dead Blending"](https://theorangeduck.com/page/dead-blending), 2023

## Context and problem statement

An animation answers a scene for a time (ADR-0588 §1). A scene has the places of its instances in the world
and no nodes, so two scenes cannot be mixed: half way between two world matrices an arm is shorter than it
is. An application that goes from one animation to another, a figure that stops walking, could only cut. What
stands between the time and the scene, and who mixes it?

## Decision drivers

- What is shown stays a function of what the application says (ADR-0588): no player with a state of its own.
- A fade is cut short by the next one, and goes on from what is on the screen without a jump.
- The mix is of what the file animates, in the space it animates it: a bone keeps its length.
- Nodes mean something in one model only.
- The defects others record: a mirrored bone collapses (flutter_scene `CHANGELOG.md:768`), clips lessen each
  other where they move different nodes (`CHANGELOG.md:87`), and Filament fades from one earlier animation
  alone, by its index and its time (`Animator.h:76`), and reads the parts back from matrices to mix them
  (`Animator.cpp:533-534`), which loses the axis a mirror is on.

## Considered options

1. A graph of blends the model evaluates, with a weight for each clip.
2. A method that shows two animations at two times with a share.
3. A pose as a value, and the mix of two of them.
4. Inertialization: the next animation alone, and an offset from the last one that dies away.

## Decision

Chosen: option 3.

### §1 A pose stands between the time and the scene

`Animation3d::pose_at(Duration)` answers a `ModelPose3d`: where each node stands in the one that holds it,
as a translation, a rotation and a scale, and the weights of the morph targets. `ModelPose3d::scene` places
the nodes in the world, the joints of the skins and the lights. `Animation3d::scene_at` is the one after the
other, and `Model3d::pose` is the model at rest.

A pose shares its model by an `Arc` and borrows nothing, so the state of a view may keep one after the build
that made it.

### §2 Two poses of one model mix

`ModelPose3d::lerp(&a, &b, t)` answers the pose between two: a translation, a scale and a weight go straight,
a rotation along the shorter arc. It is said as `Path::lerp` and `Gradient::lerp` are, with the same `Option`
and the same `t`, which a spring may take past an end. The mix is a pose, so three are mixed by two calls.

The answer is `None` where the two are poses of different models, told by the identity of the model and not
by the number of its nodes, and where `t` is not finite. A clone is the same model, and a file read again is
another.

A node one of the two animations does not move is at rest in its pose, and goes to its rest or from it. No
weight is divided among clips, so none lessens another.

### §3 The course of a fade is the caller's

How long a fade takes, along which curve, and at which time each animation is while it goes, the application
says by the `t` and the times it asks for. One that is cut short keeps the pose it showed last and goes on
from there.

### §4 Two poses mix in a part of a model

A node and all it holds is a part of the model, and `Model3d::part("LeftArm")` finds it by the name the file
gives the node. Where two nodes share a name, the part that holds the one meant is asked for it:
`figure.part("LeftArm")?.part("Hand")`. `ModelPose3d::lerp_part(&walk, &wave, part, t)` is the pose of §2 in
the part and `walk` in the rest, so at `t = 1` the arm waves over the walk. The nodes of the part keep their
places in the node that holds them, so the arm goes where the walk takes the shoulder. The shape of a mesh goes
with the node that holds the mesh. A part of another model is refused as a pose of one is.

A figure that does several things is several mixes, the later over the earlier. "The trunk without the head"
is the trunk by the wave and then the head by the walk again, so a part needs no algebra of its own. The
nodes of a model are in the order of a walk down from its roots, so a part is a range of them, and each mix
costs what §2 costs, however small its part.

Three other shapes were weighed:

- A share for each joint, as ozz-animation takes (`include/ozz/animation/runtime/blending_job.h:50-52`). It
  says the most, and says a share that rises along a spine in one call, which here is a mix for each joint of
  it. It asks the caller for a list by the numbers of the joints, which the names of the file do not give. It
  can be added beside a part where a figure needs it, over the same walk.
- A mask in what plays the animations: on a clip or a blend by groups of bones it leaves out (Bevy,
  `graph.rs:81-97`), or on a clip by a set of nodes (`AnimationMask.subtree`, flutter_scene
  `CHANGELOG.md:21`). It belongs to the graph of option 1 or to a player, and neither is here.
- A bare `&str` in `lerp_part`. A name the file does not have would then read as a pose of another model.

### Consequences

- Good, because whatever gives a number drives a fade: a controller, a scroll offset, a joystick between a
  walk and a run.
- Good, because the engine and the scene are not touched: a mix ends in the same `Scene3d`.
- Good, because a mix costs its lists: one allocation for the nodes, however many, and one for each row of
  weights beside their list.
- Bad, because a fade evaluates two animations, which inertialization does not. A held pose saves the first:
  it is not evaluated again, and stands still while the second takes over.
- Bad, because a node that two poses turn half a turn apart goes by the shorter arc, which changes sides where
  the two move past the half. Every mix by the shorter arc does.
- Bad, because a node without a name is reached only by its place in `Model3d::parts`, and a file that spells
  a name otherwise is found out at run time, by `None`.
- Bad, because shares of a part inside a part compound: the trunk at a quarter and then the chest at a half is
  a chest at five eighths. For a share of its own, the chest is mixed at 1 with the two poses mixed at a half.
- Bad, because a mesh with a skin follows its joints and keeps the shape of its own node. In a file that holds
  the mesh beside the joints, the part of the head turns the head and leaves the smile, which is the part of
  the mesh's node.
- Bad, because a part stands in the space of what holds it: a trunk that goes by another pose leans with the
  hips of the first. Holding its direction in the world is a mix of another kind, and is not here.

### Confirmation

- `scene3d_poses`: `a_node_goes_between_two_poses`, `a_node_keeps_its_distance_from_one_that_turns`,
  `a_mix_goes_on_past_its_ends`, `a_shape_goes_between_two_poses`,
  `a_mirrored_node_stays_mirrored_between_two_poses`,
  `poses_of_two_models_do_not_mix`, `a_mix_allocates_once_for_any_number_of_nodes`,
  `a_part_of_a_model_goes_by_another_pose`, `a_shape_goes_with_the_part_that_holds_it`,
  `a_part_is_found_in_the_one_that_holds_it`, `a_part_of_another_model_does_not_mix`.
- A pose outlives the model it was asked of: `poses_of_two_models_do_not_mix` drops the model first.

## Pros and cons of the options

### Option 1: a graph of blends

- Good, because a tool may write it: Bevy loads its `BlendGraph` from a file (`graph.rs:114`), with masks and
  with nodes that add.
- Bad, because it is a second tree beside that of the views, with its own nodes, weights and identities, to
  say what an expression over poses says: `lerp(&idle, &lerp(&walk, &run, 0.5)?, t)`.

### Option 2: two animations and a share

- Good, because it is the shortest call, and what Filament has.
- Bad, because a fade that is cut short is a mix of three, and then of four.

### Option 3: a pose as a value

- Good, because the mix is closed over poses: what is on the screen is one, whatever made it. ozz-animation
  mixes buffers of local transforms the same way, and three.js a buffer for each property
  (`PropertyMixer.js:130`), both under weights that are then divided by their sum.
- Bad, because a pose of another model has to be refused at run time.

### Option 4: inertialization

- Good, because one animation is evaluated, and the speed of the last one carries on into the next.
- Bad, because it needs the speed of every node at the change and the time since it, a state the application
  would hold or a player for it. Holden's form of it is a cross-fade from a pose that is carried on by its
  speed, so it can be built over the poses of this record by who wants it.
