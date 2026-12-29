# ADR-0542: A 3D scene's passes are planned from what it holds, and what one pass alone touches has no memory on a tile-based GPU

- **Status:** Implemented (2026-12-25)
- **Date:** 2026-12-25
- **Supersedes:** [ADR-0414](ADR-0414-render-graph-pass-scheduling-and-3d-scene-composition.md) §3
  only (the clause that a `Scene3d` and a `CardScene3d` schedule their passes through a
  `RenderGraph`, and the depth and resolve attachments the graph held for them)
- **Superseded-by:** [ADR-0571](ADR-0571-every-light-of-a-3d-scene-that-casts-a-shadow-draws-it-into-its-tiles-of-one-depth-atlas.md) §2 only (what shadows are drawn into)
- **Related:**
  [ADR-0429](ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)
  (the frame graph, which keeps the 2D stages, and its option 5, memoryless attachments),
  [ADR-0432](ADR-0432-a-frames-3d-scenes-record-on-an-encode-worker-and-bind-one-group-per-material.md)
  (a scene is prepared ahead of the walk and recorded on a worker),
  [ADR-0434](ADR-0434-a-scene3d-draws-each-batch-of-identical-instances-in-one-instanced-draw-and-composites-translucent-ones-through-wboit.md)
  (batches and the translucent passes),
  [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md)
  §3 (the attachment cache, its usages and the downgrade),
  [ADR-0461](ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)
  (the ledger that admits an attachment),
  [ADR-0473](ADR-0473-a-still-3d-scene-keeps-its-resolved-image-in-its-windows-cache-and-composites-pixel-exact-at-rest.md)
  §2 (which image of a still scene is kept)
- **Sources:** `bevyengine/bevy#22144` (merged 2026-01-28), which replaces Bevy's `RenderGraph`
  with ordinary systems

## Context and problem statement

At `dace335d`; paths are under `crates/flui-engine/src/`:

| Fact | Evidence |
|---|---|
| Every `Scene3d` and `CardScene3d` fills, compiles and walks a `RenderGraph` of its own, of one to four passes | `replay/scene3d/pbr.rs:159-291`, `replay/scene3d/cards.rs:176-230` |
| The passes always come out in the order they were declared, and none is culled: each one's output is the image or is read by the next | the same lines |
| That graph binds no texture. Its transients are names; the textures come from six caches chosen by hand, and each of the four passes is told from the others by its id after the compile | `replay/scene3d/pbr.rs:576-660`, `:683-770`, `replay/scene3d/resources.rs:220-227` |
| Every one of those textures is created with memory behind it, the four-sample ones that are cleared at the start of a pass and dropped at its end included. At 1920 by 1080 a scene of four samples holds 66 MB in them, 170 MB where something in it is translucent | `replay/scene3d/resources.rs:103-124` |
| Each cache holds four sizes, so a frame of five viewports of five sizes creates its attachments anew every frame | `replay/scene3d/resources.rs:44` |
| None of them asks the memory ledger, while the attachments of a 2D pass do and draw at one sample when it refuses | ADR-0454 §3, ADR-0461 §4 |
| Depth attachments, resolve targets, the sample count and the pass kind `Render3d` exist in the graph for these scenes alone: no 2D stage of `FrameGraph` declares any | `graph/node.rs`, `graph/compile.rs`, `graph/frame.rs` |
| `prepare_scene3d` is one function of 749 lines, most of it the graph and what stands in for it | `replay/scene3d/pbr.rs` |

A render graph earns its place where the set of passes is open: who reads what is not known until
the frame is described, as with the filters, shadows and layers of a 2D frame. A scene's passes are a
closed set of four that follow from two facts about it. What schedules them, and where do their targets
come from?

## Decision drivers

- **An attachment no later pass reads costs a phone nothing.** A tile-based GPU can hold it in tile
  memory; the texture has to be created for that (`TRANSIENT_ATTACHMENT`).
- **One owner for what every pass of the painter can share.** The 2D passes already take their
  four-sample colour and their depth from one cache that the ledger bounds.
- **A load and a store are derived, not chosen.** The reason ADR-0414 gave for the graph: a call
  site that picks them by hand gets one wrong.
- **A scene is prepared before the walk and recorded on a worker** (ADR-0432), from handles of its
  own.
- **The reader sees the passes of a scene in one place,** the same for meshes and for cards.

## Considered options

1. A graph for each scene, as at `dace335d`, whose compiler also derives which targets need no memory.
2. The scenes' passes on the frame graph, beside the 2D stages.
3. A plan: the passes and their targets as a function of what the scene holds, with no graph.
4. Option 3 with the opaque and the translucent draws in one pass of three colour attachments.

## Decision

Chosen option: 3, because the two facts that decide a scene's passes decide every load, store and
owner with them, so a compiler finds nothing the plan does not state.

### §1. The passes

A scene runs, in this order: the shadow pass, where a light casts one; the opaque pass, always; and, where
something in it is translucent, the accumulation pass and the composite of its two targets over the image. A
`CardScene3d` has no light and draws at one sample; the rest is the same code.

```rust
// crates/flui-engine/src/replay/scene3d/passes.rs
struct SceneShape { px: (u32, u32), format: TextureFormat, samples: Samples, translucent: bool }

impl SceneTargets {
    fn take(shape: SceneShape, /* the device, the resources, the encoder */) -> Self;
    fn samples(&self) -> Samples;
    fn opaque(&self, label, image: &TextureView, clear: Color) -> ScenePass;
    fn translucent(&self) -> Option<&TranslucentTargets>; // accumulation(), composite()
}
```

A `ScenePass` is made by one of four functions and holds the operations of its attachments, so a
caller chooses none. The accumulation pass and the composite can be had only from a
`TranslucentTargets`, which exists only in a scene whose opaque pass stores its depth.

### §2. The targets

- **What one pass alone touches comes from `PassAttachments`,** the cache of ADR-0454 §3: the
  four-sample colour, the four-sample accumulation and weight, and the depth of a scene with
  nothing translucent. So does the depth an early-Z pass tests against (`replay/flush/early_z.rs`), whose boxes have
  another route: it is taken where it fits, and the frame that makes it is not weighed with it (ADR-0461 §4).
  They are created with `RENDER_ATTACHMENT | TRANSIENT_ATTACHMENT`, cleared
  as their pass begins and dropped as it ends. Every scene of a size takes them in turn, and the 2D passes of that size
  the colour among them. A scene at one sample and an early-Z pass of its size share a depth; a stroke's has another
  format (ADR-0481).
  One call takes all of a scene's, and the ledger admits what is missing together, so a refusal
  creates none. A format named twice is one texture: in an HDR window the opaque colour and the accumulation
  target are the same.
- **The ledger charges an attachment its bytes whether or not the GPU backs it,** as it does for the 2D passes. Charging
  none where the adapter says a transient attachment saves memory (`AdapterInfo::transient_saves_memory`) was weighed and
  left out: on Vulkan the answer says only that some memory type is allocated lazily, not that this image takes none.
- **A browser is asked first.** WebGPU got `GPUTextureUsage.TRANSIENT_ATTACHMENT` later than its first releases: Chrome has it
  since 146, Firefox since 157, and Safari has none
  ([GPUTexture.json](https://github.com/mdn/browser-compat-data/blob/main/api/GPUTexture.json)). A browser refuses a texture
  whose usage has a bit it does not know
  ([the specification](https://gpuweb.github.io/gpuweb/#abstract-opdef-validating-gputexturedescriptor)), and wgpu passes the
  bits on as they are, so there an attachment is created without this one, and has memory.
- **What a later pass reads is the scenes' own** (`KeptTargets`): the depth the translucent draws test against
  and the single-sampled accumulation and weight. One list holds the twelve targets of four sizes, the least
  recently used pushed out, and they age as ADR-0461 §2 says. The ledger counts them and does not admit them: a scene
  that needs them draws, over the hard limit if it has to. They are not lent by the `TexturePool`, whose texture goes
  back when its handle drops: the scenes of a frame are prepared before the first of them is recorded (ADR-0432), so
  each would hold a set of its own, where the kept set serves them in turn.
- **Shadows have an atlas,** which the scenes of a frame draw into in turn (ADR-0571).

### §3. A refusal

A scene whose four-sample attachments the ledger's hard limit refuses draws at one sample, as a 2D pass does, and counts one
`GpuWork::sample_downgrades`. Its image then has fewer samples than the scene asks for and the device draws, so it is not kept
under ADR-0473 §2: the still scene is drawn again, at four once there is room. A scene cannot draw
without a depth, so where that is refused too it takes one of the kept targets, with memory and without admission.

### §4. The graph

`RenderGraph` orders the 2D stages of `FrameGraph` and nothing else. It declares colour writes and
copies; a write no later pass reads is discarded and a transient drawn over is kept for it. Depth
attachments, resolve targets, sample counts and `PassKind::Render3d` are gone from it.

### Targets

| Target | Bar | Held by |
|---|---|---|
| Bytes of a pixel a scene holds in textures with memory, on a tile-based GPU: opaque; opaque at 4x; translucent; translucent at 4x | 0; 0; 14; 26 (at `dace335d` 4; 32; 14; 82) | `a_pass_loads_what_one_stored_and_drops_what_none_reads` |
| Textures a warm frame creates for six opaque viewports of six sizes at 4x | 0 (at `dace335d` 12) | `a_warm_frame_of_many_viewport_sizes_creates_no_texture` |
| Four-sample colours of one size a frame creates for its 2D passes and its scenes | 1 (at `dace335d` 2) | `a_scene_and_a_path_of_one_size_draw_through_one_colour` |

The bytes are for an image of four bytes a pixel, its shadow atlas aside.

### Consequences

- Good, because a scene without translucent draws holds no memory but its image on a tile-based GPU, and its
  passes write nothing back but that.
- Good, because a desktop GPU keeps one four-sample colour of a size for the 2D passes and the scenes, where
  it kept two.
- Good, because the largest attachments of a scene are asked of the ledger, and a scene it refuses them still draws.
- Good, because the graph holds what the 2D stages use.
- Bad, because the kept targets are still made without asking: a translucent scene of 3840 by 2160 takes 116 MB of them
  at one sample and 216 MB at four over whatever the limit is.
- Bad, because a budget an application sets low can have a scene drawn at one sample on a tile-based GPU for bytes no
  memory holds, as it can a 2D pass.
- Bad, because a fifth kind of pass is a function to write and a rule to keep, where a graph would take one more
  declaration. A post-processing chain of an application's own would be a reason to open this again.
- Bad, because five or more sizes of translucent scenes in one frame still create their kept targets anew.
- Bad, because nothing but the budget and the age bounds the sizes the shared attachments keep, where a cache of four sizes did: a
  view that changes its size in every frame leaves a set in each until the ledger evicts it or 120 draws pass.
- Neutral, because the shared attachments of a scene no frame draws go after 120 draws, as those of the 2D
  passes do, where they went after 60.

### Confirmation

- `replay::scene3d::passes::tests::a_pass_loads_what_one_stored_and_drops_what_none_reads`: in each of the four
  shapes, and in an HDR window, a pass loads only what an earlier one stored, leaves only what a later one reads or the
  image shows, and an attachment is memoryless if and only if one pass alone touches it (the depth of a refused scene, §3,
  is the exception). The device validates the passes: wgpu refuses a pass that loads or stores a `TRANSIENT_ATTACHMENT`
  texture. The shadow pass is outside it.
- `replay::scene3d::passes::tests::a_scene_refused_four_samples_draws_at_one`: the limits at which the four samples are
  admitted to the byte, refused, and refused with the depth.
- `tests::scene3d_composite_readback::an_image_drawn_at_fewer_samples_than_asked_is_not_kept`.
- `resources::pass_attachments::tests::a_format_named_twice_is_one_attachment`.
- `resources::pass_attachments::tests::every_attachment_is_transient`, and in a browser's or Node's VM
  `resources::pass_attachments::browser_tests::a_page_has_transient_attachments_where_its_webgpu_names_them`.
- `tests::sample_pass_readback::a_refused_early_z_depth_leaves_the_boxes_to_the_ordered_route` and
  `tests::sample_pass_readback::a_granted_early_z_depth_refuses_no_later_pass`.
- `tests::sample_pass_readback::a_scene_and_a_path_of_one_size_draw_through_one_colour`.
- `scene3d_instancing::a_warm_frame_of_many_viewport_sizes_creates_no_texture`
  (`crates/flui-engine/tests/scene3d_instancing.rs`).
- The order of the recorded passes, the shadow pass first: the golden `scene3d_pbr_wboit`, a lit scene with a shadow and a
  translucent cube at four samples; `translucent_meshes_composite_through_wboit_whatever_their_order` at one and at four;
  `card_scene_readback` for the cards.
- The memory a tile-based GPU saves is owed to a run on a device.

## Pros and cons of the options

### 1. A graph for each scene, with memoryless derived

- Good, because the rule for `StoreOp` stands in one place for 2D and 3D.
- Bad, because the graph would have to own the textures to choose their usage, and a scene's are kept across frames
  with the bind groups over them, not lent by the texture pool for an interval.
- Bad, because every scene pays for a compile whose answer has four forms.

### 2. The scenes on the frame graph

- Good, because one graph sees the whole frame.
- Bad, because a shared graph is worth its order where passes of different owners alias one texture, and little would here:
  no 2D stage has a depth, a four-sample target or a weight of one half float, and what could be shared is shared by the
  attachment cache already.
- Bad, because the frame graph is lowered before the scenes are prepared, so it would have to be told first what a
  scene's preparation finds: the samples, whether the ledger admits them, whether its image is kept.

### 3. A plan

- Good, because the passes read from top to bottom, and the tests walk every shape there is.
- Good, because Bevy found the same of its render graph: its slots for the resources passes hand on went unused, and
  systems in an order replaced it
  ([bevyengine/bevy#22144](https://github.com/bevyengine/bevy/pull/22144)).
- Bad, because nothing culls or orders a pass that is added wrongly but the tests.

### 4. The opaque and the translucent draws in one pass

- Good, because the depth too would need no memory, and a tile-based GPU would load it no second time.
- Bad, because every pipeline of the opaque draws would state three colour targets in a scene with translucent draws and
  one in a scene without, which doubles them, and the warm-up builds them all.
- Bad, because what it gains has to be measured on such a GPU first. The targets already say which pass reads the depth, so the
  step stays open.
