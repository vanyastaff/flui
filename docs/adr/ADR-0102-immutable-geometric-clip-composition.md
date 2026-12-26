# ADR-0102: Immutable geometric clips and effect coverage ownership

- **Status:** Accepted (2026-11-03)
- **Superseded-by:** [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md) for the SSAA readbacks its Confirmation keeps green: the tile is deleted, and the transformed path readbacks draw in a four-sample pass, or at one sample where ADR-0454 §3 downgrades the pass
- **Date:** 2026-10-01
- **Superseded-by:** [ADR-0103](ADR-0103-portable-independent-primitive-coverage.md)
  for §5's direct-primitive capability admission only (the refusal of a direct destructive draw
  under an AA clip now applies to a view-only target, which has no destination to read,
  `crates/flui-engine/src/replay/flush/ordered.rs`; a device without the feature draws through
  ADR-0103's portable path); the other decisions remain in force.
- **Superseded-by:** [ADR-0489](ADR-0489-a-draw-under-one-rounded-clip-is-cut-by-the-slot-it-carries-in-every-pass.md)
  for §3's lattice as the coverage of a draw, or of a group's composite, under one leaf only.
- **Superseded-by:** [ADR-0499](ADR-0499-a-clip-mask-is-tiles-cut-on-the-cpu-along-its-contours.md)
  for how §3's lattice is evaluated and for the limits that evaluation set only.
- **Supersedes:** [ADR-0099](ADR-0099-save-layer-region-and-blend.md) §1–§4 (this record's §6
  restates the region, the whole-region blend, the damage and the shader-mask rule);
  [ADR-0057](ADR-0057-coverage-correct-blending-is-capability-gated.md) for its folded fallback
  on a device without `DUAL_SOURCE_BLENDING` only (this record's §5)
- **Related:** [ADR-0057](ADR-0057-coverage-correct-blending-is-capability-gated.md),
  [ADR-0098](ADR-0098-owned-f64-geometry-values.md),
  [ADR-0100](ADR-0100-prepared-gpu-work-and-retained-frame-commit.md)
- **Revised:** 2026-12-25: §3 states the lattice of an attachment by its origin, where it asked each
  draw for a mapping from the attachment to the root. The mapping every draw carried was the
  identity.

## Replaced capability decision

ADR-0057 previously allowed folded, incorrect destructive AA on a device without
DUAL_SOURCE_BLENDING. That fallback is superseded: independent clip coverage is
mandatory for accepted rendering. Direct unsupported Tess/Gradient draws under
an AA expression return `UnsupportedCoverageBlend` during ordered admission,
before that segment emits GPU work. The error is nonretryable; callers may change
the scene or choose an isolated group whose sampleable destination supports the
portable full-result mix. Group compositing uses the portable path; the portable
direct-primitive coverage plane is ADR-0103's.
`featureless_direct_aa_refusal_recovers` exercises the public painter refusal,
unchanged target and next valid frame. It passes in the required native GPU run; the merge gate remains separate.

## Context

Canvas commands, layer effects and GPU replay must agree on which samples a clip
admits and where its coverage applies. A single rounded-clip slot loses an
ancestor when a child installs another shape. Bounds alone cannot express paths,
rotated rectangles or Difference. Multiplying resolved parent and child masks
also changes coverage when an identical clip is repeated.

A group rendered through its inherited clip and then composited through the same
clip attenuates its edge twice. Applying an inherited scissor before a blur also
removes source pixels the effect could have brought into the visible region.

## Decision

1. **Owned expression.** Every recorded run owns an immutable geometric clip
   expression. Each leaf captures its finite f64 2D affine mapping at installation.
   Changing the current transform does not move an earlier leaf. Save/restore
   restores the expression head. Identity includes strong ownership; allocation
   addresses without that ownership are not durable clip identifiers.
2. **Geometry.** Rectangles, elliptical rounded rectangles, exponent-four rounded
   superellipses and filled paths support Intersect and Difference. Rounded radii
   are fitted with one common factor, preserving each rx/ry ratio. Path contours
   close for filling and preserve winding or even-odd rules. Singular transforms
   have empty geometric membership: an intersection empties the expression and
   a difference leaves it unchanged. Non-finite, projective and non-representable
   2D inputs return typed errors; perspective and 3D require their own explicit
   scene/projection contract rather than implicit narrowing into this 2D pass.
3. **Coverage.** A draw or a group's composite whose expression is upright rectangles that leave
   each pixel whole is cut by its scissor, and one with a single other leaf among them, rounded or a
   rectangle, by the slot it carries
   ([ADR-0489](ADR-0489-a-draw-under-one-rounded-clip-is-cut-by-the-slot-it-carries-in-every-pass.md)).
   Every other expression, and that of a composite that reads its destination, is a mask: Boolean
   membership is evaluated before coverage resolve, on one
   common 8 by 8 sample lattice per attachment pixel. Hard leaves evaluate the
   pixel centre. Repeating the same geometric AA clip is idempotent. R8 is the
   final coverage result, never an intermediate operand in geometric clipping.
   Hardware scissors are conservative culling bounds. An attachment is a cut, in
   whole pixels, of the target its draws are recorded for, so its mask reads the
   geometry on the lattice of that target, from the attachment's origin on. A
   group recorded at another scale, such as the supersampled input of a projected
   layer
   ([ADR-0437](ADR-0437-a-transform-layer-with-a-perspective-row-draws-its-subtree-offscreen-and-composites-it-through-a-per-fragment-projective-resample.md) §2),
   is a target of its own and holds the scale in the transforms of its draws and
   clips: sampling a mask resolved for another target is not equivalent.
4. **Effect boundary.** A group owns its inherited clip prefix at its composite.
   Its isolated input starts without that prefix, including its coarse scissor,
   and newly installed child clips form the input's suffix. Restore reinstates
   the parent prefix. This applies to opacity and filter groups, including empty
   layers whose blend changes the destination under a transparent source. A
   group that changes nothing where it composites (opacity 1, no tint,
   `SrcOver`, no filter, no clip of its own and an empty inherited prefix) is
   no isolation: its children draw into the parent and keep the coarse scissor,
   a partial frame's damage, which cuts them as it would cut the group.
5. **Blend.** The group result is `mix(destination, blend(source, destination),
   coverage)`. Destination-sensitive modes under fractional coverage use a
   backdrop read on the baseline GPU path; multiplying only source alpha is
   insufficient for Clear, Src and DstIn. Entirely hard coverage discards
   excluded fragments and uses exact fixed-function blending, including on
   view-only targets. Direct primitive draws still use ADR-0057's two-source
   path. If the
   device cannot carry the independent coverage channel, a direct destructive
   draw under an AA clip is rejected with `UnsupportedCoverageBlend`, rather than
   silently changing its edge. The portable direct-draw path, which needs independent
   geometric coverage including for transparent paint, is ADR-0103's.
6. **Region and damage.** A save layer's region is its local bounds mapped through
   the admitted transform and cut by its inherited clip; without bounds it is
   the clip. Its recorded blend operates over the entire region, including pixels
   its content left transparent. Rotated bounds constrain the geometric expression
   as well as its conservative region. Damage producers report at least this region
   for modes that change pixels under transparent source. Shader-mask blending
   remains between the shader and its child, with the finished result composited
   separately onto the parent.
7. **Admission.** CPU expression ownership is charged before allocation. Lowering,
   GPU masks and binding metadata are admitted before allocation. Membership work
   is cumulative across the frame and is not refunded by restore or dropping a
   mask. Exceeding a limit refuses the frame; it does not truncate a path, drop a
   leaf or substitute its bounds. Submission completion owns prepared charges.

## Implementation limits and follow-ups

An expression holds 64 leaves and a path leaf 65 536 commands, an attachment is at most 16384 a
side, and the work of a frame's masks is bounded (ADR-0499 §4).
Mask cropping and per-segment strong-key deduplication bound avoidable work. A
mask is cropped to the clip's bounds mapped into the attachment and to the
footprint of its consumers: the bounding box of the hardware scissors of the
draws that read it, clamped to the attachment. Scissors are conservative culling
bounds (§3), so no fragment outside the footprint reads the mask, and a partial
frame pays for its damage, not for the clip. A footprint no draw reaches fails
closed to the empty mask; a cached mask serves only crops it contains. A clip
that covers every pixel of a crop whole, where the crop is the whole footprint,
draws no mask: its draws are drawn unclipped, and the verdict is kept under the
clip's key, where it serves a later crop inside it only when that crop too is its
draws' whole footprint.
A frame-wide mask cache, an atlas and further fast paths need measured workload
and lifetime evidence. DrawItem container metadata is still outside the recording
arena allowance; this decision does not claim a complete CPU memory quota.

Public GPU readbacks in the existing clip family cover nested shapes, repeated
AA, elliptical radii, subpixel rectangles, path membership, Difference, transform
capture, group prefix ownership, destructive compositing and next-frame recovery
following invalid geometry or depth refusal. Existing transformed path/SSAA
readbacks must remain green. A green native run does not prove browser, mobile
or a platform event-translation path has executed.


## Capability and work-policy clarification

The [wgpu 30.0.1 feature documentation](https://docs.rs/wgpu/30.0.1/wgpu/struct.Features.html)
lists dual-source blending on both WebGPU and native backends. Backend name is
not sufficient admission evidence: use the requested device feature set. The
portable direct coverage path of ADR-0103 serves devices without that feature
(`needs_portable`, `crates/flui-engine/src/replay/flush/coverage.rs`).

How the samples of a mask are worked out, and what a frame is charged for them, is
ADR-0499's. A mask takes no uniform buffer to draw, so a device with two a fragment stage draws
under one (`a_device_of_two_fragment_uniforms_draws_under_a_clip_mask`).
