//! Layer-filter and image-filter Command IR types and support-bounds math.

use crate::pixel_space::{AttachmentOrigin, RootRect};
use flui_foundation::geometry::Rect;
use flui_painting::paint::{BlurKernel, ColorMatrix};
use smallvec::SmallVec;

use super::{DrawItem, GroupClip, ScissorRect, SealedSegment, ShownContent, StageId};
use crate::record::filter_sheet::SharedPasses;
use crate::record::resample::{Homography, ResampleFilter};

/// Direction of the sRGB gamma transfer function.
///
/// Used by [`LayerFilter::Gamma`] to select which transfer direction the GPU
/// shader applies per RGB channel (alpha is always passed through unchanged).
///
/// The underlying transfer functions are the `pub` helpers
/// [`flui_painting::styling::srgb_to_linear`] and
/// [`flui_painting::styling::linear_to_srgb`], the same functions used by
/// the CPU oracle in the GPU readback tests, ensuring one authoritative home for
/// the IEC 61966-2-1 piecewise formula.
///
/// Constructed from the production `push_color_filter` path via
/// `ColorFilter::LinearToSrgbGamma` / `ColorFilter::SrgbToLinearGamma`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GammaDirection {
    /// sRGB -> linear light: apply the electro-optical transfer function
    /// (gamma-decode each channel). Corresponds to `srgb_to_linear`.
    SrgbToLinear,
    /// Linear light -> sRGB: apply the opto-electronic transfer function
    /// (gamma-encode each channel). Corresponds to `linear_to_srgb`.
    LinearToSrgb,
}

/// A pixel-level filter applied to the rendered content of an offscreen layer
/// before it is composited onto its parent surface.
///
/// The filter is applied during `flush_opacity_layer`, immediately after
/// `render_items_to_offscreen` completes, by a full-screen quad pass that reads
/// the layer offscreen and writes into a separate pooled texture (ping-pong
/// avoiding read/write aliasing). The filtered texture is then forwarded into
/// both composite arms in place of the raw offscreen.
///
/// ## Correctness invariant: premultiplied alpha
///
/// The layer offscreen is premultiplied RGBA. The `ColorMatrix` and `Mode`
/// variants operate on **straight** (un-premultiplied) RGBA: the GPU shader
/// MUST unpremultiply before the operation, clamp each output channel to
/// `[0, 1]`, and repremultiply before writing, producing a result that matches
/// the CPU oracle applied to the straight color.
///
/// The `Gamma` variant also unpremultiplies first, applies the transfer function
/// per RGB channel (alpha is untouched), clamps, and repremultiplies.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum LayerFilter {
    /// A 5×4 row-major color matrix applied per-pixel on un-premultiplied color.
    ColorMatrix(ColorMatrix),

    /// Porter-Duff / W3C blend of a solid filter color over each layer pixel,
    /// applied in straight sRGB space.
    ///
    /// `color` is the **filter** color in straight sRGB `[f32; 4]` (pre-converted
    /// from [`flui_painting::styling::Color`] via
    /// [`flui_painting::styling::Color::to_rgba_f32_array`] at the call site).
    /// The GPU shader unpremultiplies the layer pixel, computes
    /// `blend(src=color, dst=straight_pixel, mode)`, clamps to `[0, 1]`, and
    /// repremultiplies.
    ///
    /// Mirrors [`flui_painting::styling::Color::blend`] (`self` = filter color = src,
    /// `dst` = layer pixel): the CPU oracle for the GPU readback tests.
    ///
    /// Constructed from the production `push_color_filter` path via
    /// `ColorFilter::Mode { color, blend_mode }`.
    Mode {
        /// Filter color in straight sRGB `[r, g, b, a]` (values in `[0, 1]`).
        color: [f32; 4],
        /// Blend mode selecting the Porter-Duff or W3C blend function.
        blend_mode: flui_painting::paint::BlendMode,
    },

    /// Per-channel sRGB <-> linear-light transfer function, applied per RGB channel
    /// with alpha untouched.
    ///
    /// The direction is selected by [`GammaDirection`]; the underlying formula is
    /// the IEC 61966-2-1 piecewise function implemented in
    /// [`flui_painting::styling::srgb_to_linear`] /
    /// [`flui_painting::styling::linear_to_srgb`].
    ///
    /// The GPU shader unpremultiplies, applies the transfer per R/G/B, clamps to
    /// `[0, 1]`, and repremultiplies; alpha is left unchanged.
    ///
    /// Constructed from the production `push_color_filter` path via
    /// `ColorFilter::LinearToSrgbGamma` / `ColorFilter::SrgbToLinearGamma`.
    Gamma(GammaDirection),
}

impl LayerFilter {
    /// Returns `true` when applying this filter to transparent black
    /// `(0, 0, 0, 0)` can produce non-zero alpha.
    #[must_use]
    pub(crate) fn modifies_transparent_black(&self) -> bool {
        match self {
            Self::ColorMatrix(matrix) => matrix.modifies_transparent_black(),
            Self::Mode { color, blend_mode } => {
                color[3] > 0.0
                    && !matches!(
                        blend_mode,
                        flui_painting::paint::BlendMode::Clear
                            | flui_painting::paint::BlendMode::Dst
                            | flui_painting::paint::BlendMode::SrcIn
                            | flui_painting::paint::BlendMode::DstIn
                            | flui_painting::paint::BlendMode::DstOut
                            | flui_painting::paint::BlendMode::SrcAtop
                            | flui_painting::paint::BlendMode::Modulate
                    )
            }
            Self::Gamma(_) => false,
        }
    }
}

/// An inline-storage chain of [`LayerFilter`]s folded in `flush_opacity_layer`.
///
/// Inline capacity N=2 covers the overwhelmingly common cases:
/// - 1 filter (a single `ColorMatrix`), and
/// - 2 filters (a Mode+Gamma pair).
///
/// Image-filter Compose depth (where 4 is realistic) rides `FilterOp::passes`
/// (a different chain). `LayerFilter` stays `Copy`, so push/iterate are cheap.
///
/// `Default` = empty chain = the no-filter fast-path state.
pub(crate) type LayerFilterChain = SmallVec<[LayerFilter; 2]>;

/// Morphological operation: dilate (max) or erode (min).
///
/// Determines the per-channel accumulation init value and reduction function
/// in the morphology GPU shader:
/// - `Dilate`: init `vec4(0)`, accumulate `max`, expanding bright/opaque areas.
/// - `Erode`: init `vec4(1)`, accumulate `min`, contracting bright/opaque areas.
///
/// ## Premultiplied-direct invariant
///
/// The shader applies max/min directly to premultiplied RGBA. No unpremultiply
/// step is performed; this is the expected semantics for morphological filters
/// per Impeller `morphology_filter.frag`. The CPU oracle in the test module
/// follows the same premultiplied-direct contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MorphOp {
    /// Dilate: per-channel maximum, expanding bright/opaque regions.
    Dilate,
    /// Erode: per-channel minimum, contracting bright/opaque regions.
    Erode,
}

/// Specification of the image-filter to emit at `save_layer`/`restore_layer`
/// record time.
///
/// Stored in `SavedLayer::image_filter` so `restore_layer` can choose between
/// the `OpacityLayer` and `DrawItem::Filter` paths.
///
/// `Copy` is omitted because the `Chain` variant holds a
/// `SmallVec<[ImageFilterPass; 4]>` which is `Clone` rather than `Copy`.
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::large_enum_variant,
    reason = "a short-lived per-frame value dominated by one variant; boxing it would add an allocation on the frame path"
)]
pub(crate) enum ImageFilterSpec {
    /// Morphological dilate or erode with the given per-axis radius in physical
    /// pixels.
    #[cfg(all(test, feature = "testing"))]
    Morph {
        /// Kernel half-radius in physical pixels: the shader samples
        /// `[-ceil(radius)..=ceil(radius)]` texels in each direction, the
        /// radius cut at `MAX_MORPHOLOGY_RADIUS`.
        radius: f32,
        /// Whether to accumulate the per-channel maximum (dilate) or minimum
        /// (erode).
        op: MorphOp,
    },
    /// Separable Gaussian blur with independent horizontal and vertical sigma.
    ///
    /// ## Premultiplied-direct, sRGB-encoded
    ///
    /// The Gaussian kernel operates on premultiplied RGBA in sRGB-encoded space.
    /// No unpremultiply step, no linearise, matching Impeller
    /// `gaussian_blur_filter_contents.cc:935` (`apply_unpremultiply=false`).
    ///
    /// ## Kernel extent
    ///
    /// The support is `BlurKernel::reach` along each axis, what the passes of a
    /// `record::blur_plan::BlurPlan` read of their input.
    /// The sampling support expands independently along each physical axis.
    Blur {
        /// The deviation of the kernel along the device's x axis, in pixels.
        sigma_x: f32,
        /// The deviation of the kernel along the device's y axis, in pixels.
        sigma_y: f32,
        /// The covariance of the two device axes over the product of their sigmas:
        /// zero where the axes hold the kernel.
        correlation: f32,
        /// Boundary addressing mode for samples past the source support.
        tile_mode: flui_painting::paint::TileMode,
    },
    /// A pre-flattened ordered chain of [`ImageFilterPass`]es produced by
    /// `record::filter_chain::lower` for every `ImageFilter` layer.
    ///
    /// The passes are already in execution order (index 0 = innermost = applied
    /// first), and `restore_layer` emits a single `DrawItem::Filter` carrying
    /// the full chain. The painter sums per-axis sampling supports to bound required input.
    ///
    /// Inline capacity 4 covers realistic `Compose` depth; heap-spills beyond 4
    /// are supported.
    Chain(SmallVec<[ImageFilterPass; 4]>),
}

impl ImageFilterSpec {
    /// Returns `true` when applying this image filter to a transparent
    /// offscreen can produce non-zero alpha.
    #[must_use]
    pub(crate) fn modifies_transparent_black(&self) -> bool {
        match self {
            Self::Chain(passes) => passes
                .iter()
                .any(ImageFilterPass::modifies_transparent_black),
            Self::Blur { .. } => false,
            #[cfg(all(test, feature = "testing"))]
            Self::Morph { .. } => false,
        }
    }
}

/// A lowered, flattened image-filter pass.
///
/// Passes are bounds-growing (`Morph`, `Blur`), bounds-preserving (`ColorMatrix`)
/// or bounds-moving (`Resample`): [`ImageFilterPass::output_support`]
/// maps a pass's input support forward and
/// [`ImageFilterPass::required_input`] maps its output demand back.
///
/// Adding a new variant requires a match arm in `replay::filter_chain::apply`,
/// which encodes it, and in `pass_target_sizes` and `chain_cost`
/// (`graph/frame.rs`), which declare its targets and charge it; none has a
/// `_` arm.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ImageFilterPass {
    /// Morphological filter: the extreme of a window of the given radii.
    ///
    /// `record::morph_plan` splits it into device passes across, then down; a chain sees a
    /// single `Morph` pass. `radius` is in physical pixels, across then down;
    /// `op` selects dilate/erode. Grows `FilterOp::output_support` by
    /// `ceil(radius)` pixels along each axis, at most `MAX_MORPHOLOGY_RADIUS`,
    /// before clipping to the viewport.
    Morph {
        /// Kernel half-radius in physical pixels: across, then down.
        radius: [f32; 2],
        /// Dilate (max) or erode (min).
        op: MorphOp,
    },
    /// Separable Gaussian blur: H pass (`sigma_x`) then V pass (`sigma_y`).
    ///
    /// The two sub-passes are internal to `apply_blur`; callers see a single
    /// `Blur` pass. `sigma_x` / `sigma_y` are in physical pixels.
    ///
    /// ## Premultiplied-direct, sRGB-encoded
    ///
    /// The Gaussian kernel operates on premultiplied RGBA in sRGB-encoded space.
    /// No unpremultiply step, no linearise.
    ///
    /// ## Kernel extent
    ///
    /// The support is `BlurKernel::reach` along each axis, what the passes of a
    /// `record::blur_plan::BlurPlan` read of their input.
    /// Grows output independently by the horizontal and vertical sampling radii.
    Blur {
        /// The deviation of the kernel along the device's x axis, in pixels.
        sigma_x: f32,
        /// The deviation of the kernel along the device's y axis, in pixels.
        sigma_y: f32,
        /// The covariance of the two device axes over the product of their sigmas:
        /// zero where the axes hold the kernel.
        correlation: f32,
        /// Boundary addressing mode for samples past the source support.
        tile_mode: flui_painting::paint::TileMode,
    },
    /// 1D or 3D RGBA8 color lookup table pass.
    Lut(flui_painting::paint::ColorLut),
    /// 5×4 row-major color matrix applied per-pixel on un-premultiplied color.
    ///
    /// Bounds-preserving: grows `FilterOp::output_support` by **0** pixels.
    ///
    /// Reuses `apply_color_matrix`, the same function the
    /// `LayerFilter::ColorMatrix` fold arm uses. The matrix is applied
    /// full-viewport (replace semantics, `LoadOp::Clear(TRANSPARENT)`).
    ///
    /// ## Two-route rule
    ///
    /// A standalone `ImageFilter::Matrix`/`ColorAdjust` on a layer (not inside
    /// a `Compose`) still routes to the `LayerFilter::ColorMatrix` seam. A
    /// layer's `Compose` and every backdrop filter produce this variant: the
    /// lowering at record time (`record::filter_chain::lower`)
    /// promotes Matrix/ColorAdjust to `ImageFilterPass::ColorMatrix` so the
    /// ordered fold can interleave them with growing passes. Both routes call
    /// `apply_color_matrix` underneath, so the pixel output is identical.
    ColorMatrix(ColorMatrix),
    /// The input seen through an affine map: the output pixel centred at `p`
    /// shows the input at `map · p`, both in root device pixels, read through
    /// `filter`. Moves its support to where the map's inverse sends it.
    Resample {
        /// From an output point to the input point it shows.
        map: glam::DAffine2,
        /// How the input is read between texels.
        filter: ResampleFilter,
    },
    /// The input seen through a camera: a transform layer with a perspective
    /// row (ADR-0437). Moves its support as [`Self::Resample`] does, through a
    /// projective map whose bounds are cut at the camera plane.
    Projective(Box<ProjectivePass>),
    /// Custom WGSL fragment program pass (ADR-0467 §2).
    ///
    /// Reads `flui_input(offset)` with `offset` clamped to `reach` in device
    /// pixels; output is restricted to the input's content bounds.
    Program(Box<ProgramFilterPass>),
}

/// Lowered [`flui_painting::paint::ImageFilter::Program`] pass (ADR-0467 §2).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ProgramFilterPass {
    /// Bound fragment program, uniforms, and up to four image shader slots.
    pub(crate) shader: flui_painting::paint::FragmentShader,
    /// Per-axis reach mapped into device pixels (`[across, down]`), used by
    /// `flui_input` clamping and input-region expansion.
    pub(crate) reach: [f32; 2],
    /// Maps root device pixel coordinates to node-space `frag_coord`.
    pub(crate) device_to_node: glam::DAffine2,
}

impl ImageFilterPass {
    /// Returns `true` when applying this pass to transparent black can produce
    /// non-zero alpha. Exhaustive over all variants so new passes must declare
    /// their transparency behavior explicitly.
    #[must_use]
    pub(crate) fn modifies_transparent_black(&self) -> bool {
        match self {
            Self::ColorMatrix(matrix) => matrix.modifies_transparent_black(),
            Self::Lut(lut) => lut.modifies_transparent_black(),
            Self::Morph { .. }
            | Self::Blur { .. }
            | Self::Resample { .. }
            | Self::Projective(_)
            | Self::Program(_) => false,
        }
    }

    /// Whether the pass reads past the edge of its input, whose edges it then has to know: a blur
    /// that carries them on, repeats its input or mirrors it.
    #[must_use]
    pub(crate) fn tiles_its_input(&self) -> bool {
        match self {
            Self::Blur { tile_mode, .. } => *tile_mode != flui_painting::paint::TileMode::Decal,
            Self::Morph { .. }
            | Self::ColorMatrix(_)
            | Self::Lut(_)
            | Self::Resample { .. }
            | Self::Projective(_)
            | Self::Program(_) => false,
        }
    }

    /// Whether the pass draws over all of its output, wherever its input holds anything.
    #[must_use]
    pub(crate) fn fills_its_output(&self) -> bool {
        self.modifies_transparent_black() || self.tiles_its_input()
    }

    /// Whether the pass shows its input at another place: a map, whose input has a frame of its own.
    #[must_use]
    pub(crate) fn moves_its_input(&self) -> bool {
        match self {
            Self::Resample { .. } | Self::Projective(_) => true,
            Self::Morph { .. }
            | Self::Blur { .. }
            | Self::ColorMatrix(_)
            | Self::Lut(_)
            | Self::Program(_) => false,
        }
    }
}

/// The pass a transform layer with a perspective row lowers to (ADR-0437).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ProjectivePass {
    /// From an output point to the input point it shows, in root device
    /// pixels: the subtree as the transform outside the layer draws it, scaled
    /// by the supersampling the painter chose and moved to about where it shows.
    pub(crate) map: Homography,
    /// How the input is read between texels.
    pub(crate) filter: ResampleFilter,
    /// The input this pass may read, in root device pixels: a square of the
    /// device's texture limit that holds what shows of the layer's box, or its near part, or about its
    /// origin without one, so the preimage of an output near the plane's horizon never asks for a
    /// texture past it.
    pub(crate) input_limit: Rect<f64>,
}

impl ProjectivePass {
    /// About how many samples the pass takes of its input to write `output`: those of the pixels at
    /// the centres of eight parts of it each way, each for its part. The area of the input does not
    /// say it: a pixel that covers sixteen texels one way and a sixteenth of one the other takes
    /// sixteen samples over a texel's area.
    pub(crate) fn samples(&self, output: FilterFrame) -> usize {
        const PARTS: u32 = 8;
        let frame = output.bounds();
        let at = |low: f64, size: f64, part: u32| {
            low + size * (f64::from(part) + 0.5) / f64::from(PARTS)
        };
        let taken: usize = (0..PARTS * PARTS)
            .map(|part| {
                let point = glam::DVec2::new(
                    at(frame.left(), frame.width(), part % PARTS),
                    at(frame.top(), frame.height(), part / PARTS),
                );
                self.map
                    .footprint(point)
                    .map_or(1, |steps| self.filter.samples(steps))
            })
            .sum();
        let mean = taken as f64 / f64::from(PARTS * PARTS);
        (mean * frame.width() * frame.height()).ceil() as usize
    }
}

/// Root-space integer origin and texel dimensions of one working framebuffer stage
/// inside a [`FilterOp`] pass chain.
///
/// Stationary passes (`Blur`, `Morph`, `ColorMatrix`, `Lut`) share one
/// frame; each `Resample` pass transitions from the preceding stage frame to the
/// post-transform stage frame so distant translations never allocate a bounding union
/// spanning the empty gap between input and output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FilterFrame {
    pub(crate) origin: AttachmentOrigin,
    pub(crate) dim: (u32, u32),
}

impl FilterFrame {
    /// The root pixels the frame covers.
    pub(crate) fn bounds(self) -> Rect<f64> {
        Rect::from_xywh(
            self.origin.x as f64,
            self.origin.y as f64,
            f64::from(self.dim.0),
            f64::from(self.dim.1),
        )
    }
}

/// The resolution a blur's last pass writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BlurTerminal {
    /// The output's pixels.
    FullRes,
    /// Half of them along each axis the blur halved, for a composite that
    /// samples the result bilinearly to draw the last doubling itself.
    Reduced,
}

/// What one pass of a filter chain reads and writes, in root pixels.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ChainStep {
    /// Where the pass's input holds content: a kernel's tile mode addresses
    /// its edge, and a resample reads transparency past it.
    pub(crate) support: Rect<f64>,
    /// The frame the pass reads.
    pub(crate) input: FilterFrame,
    /// The frame the pass writes.
    pub(crate) output: FilterFrame,
    /// The resolution a blur's last pass writes: reduced only for the last
    /// step of a chain, whose texture the composite samples bilinearly.
    pub(crate) terminal: BlurTerminal,
}

#[cfg(feature = "testing")]
impl ChainStep {
    /// A pass over an attachment of `dim` at the root's origin, whose content
    /// fills it, that writes where it reads.
    pub(crate) fn in_place(dim: (u32, u32)) -> Self {
        let frame = FilterFrame {
            origin: AttachmentOrigin::ROOT,
            dim,
        };
        Self {
            support: frame.bounds(),
            input: frame,
            output: frame,
            terminal: BlurTerminal::FullRes,
        }
    }
}

/// An isolated foreground filter, recorded without owned GPU textures.
///
/// Bounds stay in root device pixels. Backwards required input limits the
/// dependency domain; each stationary epoch between `Resample` passes allocates
/// its own compact framebuffer intersected with conservative forward support.
/// Neither off-viewport input, a distant source AABB, nor a large resample translation
/// can enlarge allocation beyond that stage's visible demand plus kernel support.
/// Nested items replay in the same signed root-to-attachment coordinate system.
///
/// Each stage framebuffer has an integer origin and extent. The final composite uses
/// cropped UVs on the texels [`Self::makes`] names, independently of its visible
/// bounds and inherited composite membership. Textures and preparation permits are
/// acquired during replay and retain the existing completion ownership.
pub(crate) struct FilterOp {
    pub(crate) composite_clip: Option<GroupClip>,
    /// Foreground content the filter consumes, rendered to an offscreen
    /// intermediate at replay time.
    pub(crate) input: SealedSegment,
    /// Ordered draws flushed before the final input segment.
    pub(crate) items: Vec<DrawItem>,
    /// Flattened pass chain, applied left-to-right (index 0 = innermost pass).
    ///
    /// Inline capacity 4 covers realistic Compose depth.
    pub(crate) passes: SmallVec<[ImageFilterPass; 4]>,
    /// Target framebuffer `(origin, dim)` produced by each entry of [`Self::passes`].
    pub(crate) pass_frames: SmallVec<[FilterFrame; 4]>,
    /// Bounded device-space working domain obtained by expanding desired output
    /// backwards through the actual per-axis sampling supports.
    pub(crate) required_input_bounds: Rect<f64>,
    /// Conservative source support before required-input clipping, including AA.
    /// None means a primitive or ordered group has no reliable AABB.
    pub(crate) source_support: Option<Rect<f64>>,
    /// Unclipped node content bounds in root device pixels for `ImageFilter::Program`
    /// `uv` normalisation and output restriction (ADR-0467 §2).
    pub(crate) content_bounds: Rect<f64>,
    /// Source support admitted by backwards required input, before any pass.
    pub(crate) input_support: Rect<f64>,
    /// Conservative final output support intersected with visible composite demand.
    /// Intermediate support evolves through the pass chain at replay time.
    pub(crate) output_support: Rect<f64>,
    /// Signed, integer root-space origin of the initial input attachment pixel `(0, 0)`.
    /// Even coordinates preserve root-space 2x2 derivative quads.
    pub(crate) fb_origin: AttachmentOrigin,
    /// Exact initial input attachment dimensions, bounded and admitted before texture acquisition.
    pub(crate) fb_dim: (u32, u32),
    /// Its number where a segment draws its quad (`record::content_place`), so that its own turn draws
    /// what it makes alone.
    pub(crate) shown_as: Option<ShownContent>,
    /// How its passes are drawn with those of others (`record::filter_sheet`).
    pub(crate) shared: Option<SharedPasses>,
    /// The frame graph stages the lowering declared for this op (ADR-0429);
    /// `None` until the frame that replays it lowers it.
    pub(crate) stage: Option<StageId>,
}

impl FilterOp {
    /// What each pass reads and writes. The frame lowering declares the
    /// textures of these steps and replay encodes into them, so both walk
    /// the chain here.
    ///
    /// A pass that shows content past its input's (a blur that tiles, a
    /// colour step that colours transparency) fills its frame, and a later
    /// tile mode addresses the frame's edges.
    pub(crate) fn steps(&self) -> Result<SmallVec<[ChainStep; 4]>, crate::error::GeometryError> {
        let mut steps = SmallVec::with_capacity(self.passes.len());
        let mut input = FilterFrame {
            origin: self.fb_origin,
            dim: self.fb_dim,
        };
        let mut support = self.input_support;
        for (index, pass) in self.passes.iter().enumerate() {
            let output = self.pass_frames.get(index).copied().unwrap_or(input);
            steps.push(ChainStep {
                support,
                input,
                output,
                terminal: if index + 1 == self.passes.len() {
                    BlurTerminal::Reduced
                } else {
                    BlurTerminal::FullRes
                },
            });
            let frame = output.bounds();
            let shown = if support.is_empty() {
                Rect::ZERO
            } else {
                pass.output_support(support)?
                    .intersect(&frame)
                    .unwrap_or_default()
            };
            support = if pass.fills_its_output() {
                frame
            } else {
                shown
            };
            input = output;
        }
        Ok(steps)
    }

    /// Working framebuffer `(origin, dim)` holding the final pass output.
    #[inline]
    pub(crate) fn output_fb(&self) -> FilterFrame {
        self.pass_frames.last().copied().unwrap_or(FilterFrame {
            origin: self.fb_origin,
            dim: self.fb_dim,
        })
    }
}

/// How a blur pass of `sigma` device pixels along each axis is drawn, its two axes of this
/// `correlation`.
pub(crate) fn blur_kernel(sigma: [f32; 2], correlation: f32) -> BlurKernel {
    BlurKernel::of_sigma(sigma.map(f64::from), f64::from(correlation))
}

impl ImageFilterPass {
    /// Actual per-axis integer kernel support, after validating shader
    /// arithmetic. A resample has none: it moves its support, which
    /// [`Self::output_support`] and [`Self::required_input`] follow.
    pub(crate) fn support_radius(&self) -> Result<(u32, u32), crate::error::GeometryError> {
        use crate::error::GeometryError;
        let length = |value: f32| {
            if !value.is_finite() {
                return Err(GeometryError::NonFinite {
                    context: "image filter radius",
                });
            }
            if value < 0.0 {
                return Err(GeometryError::InvalidRadius);
            }
            Ok(value)
        };
        let radius_of = |value: f32| {
            let extent = length(value)?.ceil();
            // The signed WGSL loop increments once after its final positive tap.
            if extent >= i32::MAX as f32 {
                return Err(GeometryError::Unrepresentable {
                    context: "image filter sampling extent",
                });
            }
            Ok(extent as u32)
        };
        match self {
            Self::Blur {
                sigma_x,
                sigma_y,
                correlation,
                ..
            } => {
                let sigma = [length(*sigma_x)?, length(*sigma_y)?];
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "a whole number of pixels, at most eight of BlurAxis::MAX_SIGMA"
                )]
                let reach = blur_kernel(sigma, *correlation)
                    .reach()
                    .map(|reach| reach as u32);
                Ok(reach.into())
            }
            Self::Morph { radius, .. } => {
                // The renderer draws a larger radius as the limit.
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "MAX_MORPHOLOGY_RADIUS is a small whole number"
                )]
                let limit = flui_painting::paint::MAX_MORPHOLOGY_RADIUS as u32;
                Ok((
                    radius_of(radius[0])?.min(limit),
                    radius_of(radius[1])?.min(limit),
                ))
            }
            Self::Program(pass) => Ok((radius_of(pass.reach[0])?, radius_of(pass.reach[1])?)),
            // Each reads a pixel, or moves the content without a spatial kernel.
            Self::ColorMatrix(_) | Self::Resample { .. } | Self::Projective(_) | Self::Lut(_) => {
                Ok((0, 0))
            }
        }
    }

    /// The support this pass draws from input support `input`.
    pub(crate) fn output_support(
        &self,
        input: Rect<f64>,
    ) -> Result<Rect<f64>, crate::error::GeometryError> {
        if let Self::Projective(pass) = self {
            let reach = pass.filter.reach();
            let shown = pass.map.output_bounds(input.inflate(reach, reach));
            let spill = pass.filter.spill();
            return Ok(if shown.is_empty() {
                shown
            } else {
                shown.inflate(spill, spill)
            });
        }
        if let Self::Resample { map, filter } = self {
            let reach = filter.reach();
            return Ok(crate::record::resample::mapped_bounds(
                map.inverse(),
                input.inflate(reach, reach),
            ));
        }
        // A program filter restricts output to its input's content bounds
        // (ADR-0467 §2): its reach widens `required_input`, not `output_support`.
        if matches!(self, Self::Program(_)) {
            let _ = self.support_radius()?;
            return Ok(input);
        }
        let (x, y) = self.support_radius()?;
        Ok(input.inflate(f64::from(x), f64::from(y)))
    }

    /// The input this pass reads to draw `output`.
    pub(crate) fn required_input(
        &self,
        output: Rect<f64>,
    ) -> Result<Rect<f64>, crate::error::GeometryError> {
        if let Self::Projective(pass) = self {
            let spill = pass.filter.spill();
            let shown = pass
                .map
                .input_bounds(output.inflate(spill, spill))
                .intersect(&pass.input_limit)
                .filter(|shown| !shown.is_empty());
            let reach = pass.filter.reach();
            return Ok(shown.map_or(Rect::ZERO, |shown| shown.inflate(reach, reach)));
        }
        if let Self::Resample { map, filter } = self {
            let reach = filter.reach();
            return Ok(crate::record::resample::mapped_bounds(*map, output).inflate(reach, reach));
        }
        let (x, y) = self.support_radius()?;
        Ok(output.inflate(f64::from(x), f64::from(y)))
    }
}

impl ImageFilterSpec {
    /// The spec's passes, in execution order, handed to `f` without copying
    /// an owned chain.
    pub(crate) fn with_passes<R>(&self, f: impl FnOnce(&[ImageFilterPass]) -> R) -> R {
        match self {
            Self::Chain(passes) => f(passes),
            Self::Blur {
                sigma_x,
                sigma_y,
                correlation,
                tile_mode,
            } => f(&[ImageFilterPass::Blur {
                sigma_x: *sigma_x,
                sigma_y: *sigma_y,
                correlation: *correlation,
                tile_mode: *tile_mode,
            }]),
            #[cfg(all(test, feature = "testing"))]
            Self::Morph { radius, op } => f(&[ImageFilterPass::Morph {
                radius: [*radius; 2],
                op: *op,
            }]),
        }
    }

    /// Whether a pass warps the content by a projective map.
    pub(crate) fn is_projective(&self) -> bool {
        self.with_passes(|passes| {
            passes
                .iter()
                .any(|pass| matches!(pass, ImageFilterPass::Projective(_)))
        })
    }

    /// Validate every pass's shader arithmetic.
    pub(crate) fn validate(&self) -> Result<(), crate::error::GeometryError> {
        self.with_passes(|passes| {
            passes
                .iter()
                .try_for_each(|pass| pass.support_radius().map(drop))
        })
    }

    /// The input the chain reads to draw `output`: each pass's demand, from
    /// the last back to the first.
    pub(crate) fn required_input(
        &self,
        output: Rect<f64>,
        viewport: Rect<f64>,
    ) -> Result<Rect<f64>, crate::error::GeometryError> {
        self.with_passes(|passes| {
            passes.iter().rev().try_fold(output, |demand, pass| {
                pass.required_input(if pass.tiles_its_input() {
                    demand.union(&viewport)
                } else {
                    demand
                })
            })
        })
    }

    /// The pixels of its input the chain can read to draw `output`, or more. `None` where it goes
    /// by all the input there is, however little of it shows: a blur that carries on, repeats or
    /// mirrors the edges of its input, and a program, whose coordinates span it.
    pub(crate) fn reads(&self, output: RootRect) -> ScissorRect {
        /// The frame of an input begins on an even pixel and ends on a whole one, past what is
        /// asked of it.
        const PAST_WHAT_IS_ASKED: u32 = 2;
        let spans_its_input = self.with_passes(|passes| {
            passes
                .iter()
                .any(|pass| pass.tiles_its_input() || matches!(pass, ImageFilterPass::Program(_)))
        });
        if spans_its_input {
            return None;
        }
        let output = output.bounds();
        // A chain that is refused is reported where its layer opens.
        let asked = self.required_input(output, output).ok()?;
        let covering = RootRect::covering(asked)?;
        Some(covering.grown(PAST_WHAT_IS_ASKED, PAST_WHAT_IS_ASKED))
    }

    /// Move the recorded chain into its replay operation without another allocation.
    pub(crate) fn into_passes(self) -> SmallVec<[ImageFilterPass; 4]> {
        match self {
            Self::Blur {
                sigma_x,
                sigma_y,
                correlation,
                tile_mode,
            } => {
                smallvec::smallvec![ImageFilterPass::Blur {
                    sigma_x,
                    sigma_y,
                    correlation,
                    tile_mode,
                }]
            }
            #[cfg(all(test, feature = "testing"))]
            Self::Morph { radius, op } => {
                smallvec::smallvec![ImageFilterPass::Morph {
                    radius: [radius; 2],
                    op
                }]
            }
            Self::Chain(passes) => passes,
        }
    }
}

#[cfg(test)]
mod tests {
    use flui_painting::paint::TileMode;

    use super::*;

    /// A blur that carries the edges of its input on, or tiles it, shows all that the viewport holds of
    /// that input, however little of the blur is asked for.
    #[test]
    fn a_tiled_blur_asks_for_all_the_viewport_holds() {
        let viewport = Rect::from_ltrb(0.0, 0.0, 400.0, 300.0);
        let output = Rect::from_ltrb(10.0, 10.0, 20.0, 20.0);
        let asked = |tile_mode| {
            let blur = ImageFilterSpec::Blur {
                sigma_x: 2.0,
                sigma_y: 2.0,
                correlation: 0.0,
                tile_mode,
            };
            blur.required_input(output, viewport).expect("finite")
        };
        assert!(asked(TileMode::Repeat).contains_rect(&viewport));
        assert!(viewport.contains_rect(&asked(TileMode::Decal).inflate(-2.0, -2.0)));
        assert!(!asked(TileMode::Decal).contains_rect(&viewport));
    }

    /// The samples charged for a projective pass are those `mean_over_pixel` takes, on an axis the
    /// map shrinks while it enlarges the other included.
    ///
    /// Red-check: charge the area of the input.
    /// ```diff
    /// src/record/command_ir/filter.rs
    /// -        (mean * frame.width() * frame.height()).ceil() as usize
    /// +        let _ = mean;
    /// +        (self.input_limit.width() * self.input_limit.height()).ceil() as usize
    /// ```
    #[test]
    fn a_projective_pass_is_charged_the_samples_it_takes() {
        let output = FilterFrame {
            origin: AttachmentOrigin::ROOT,
            dim: (64, 32),
        };
        for (across, down, a_pixel) in [
            (1.0, 1.0, 1),
            (0.5, 0.5, 1),
            (4.0, 2.0, 8),
            (16.0, 1.0 / 16.0, 16),
            (100.0, 100.0, 256),
        ] {
            let to_output =
                glam::DMat3::from_diagonal(glam::DVec3::new(1.0 / across, 1.0 / down, 1.0));
            let pass = ProjectivePass {
                map: Homography::try_new(to_output).expect("a scale is invertible"),
                filter: ResampleFilter::Mean,
                input_limit: Rect::ZERO,
            };
            assert_eq!(
                pass.samples(output),
                a_pixel * 64 * 32,
                "{across} texels a pixel across and {down} down"
            );
        }
    }
}
