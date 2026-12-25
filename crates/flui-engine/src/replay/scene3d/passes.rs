//! The passes of a 3D scene and what each draws into (ADR-0542).
//!
//! A scene's passes follow from what it holds: a shadow pass where a light
//! casts one, the opaque pass always, and, where something is translucent, the
//! accumulation pass and the composite of its two targets over the image. They
//! run in that order. [`SceneTargets`] holds what the last three draw into and
//! says for each of them what it clears, keeps and resolves, for a `Scene3d`
//! and a `CardScene3d` alike.

use smallvec::{SmallVec, smallvec};

use crate::{
    device::{
        encoder::{CountedPass, FrameEncoder},
        samples::Samples,
        timestamps::PassStamp,
    },
    resources::{GpuResources, sample_attachments::AttachmentRefused},
};

use super::{
    DEPTH_FORMAT, WBOIT_ACCUM_FORMAT, WBOIT_CLEAR, WBOIT_WEIGHT_FORMAT, resources::Scene3dResources,
};

/// A colour attachment of a pass: the four-sample target when `resolve` is
/// set, the single-sampled one otherwise.
struct ColorTarget {
    view: wgpu::TextureView,
    resolve: Option<wgpu::TextureView>,
    ops: wgpu::Operations<wgpu::Color>,
}

impl ColorTarget {
    /// `into`, cleared to `clear` and kept for a later reader; drawn through
    /// `four` where the pass has four samples, which then drops them.
    fn cleared(
        into: &wgpu::TextureView,
        four: Option<&wgpu::TextureView>,
        clear: wgpu::Color,
    ) -> Self {
        let load = wgpu::LoadOp::Clear(clear);
        match four {
            Some(four) => Self {
                view: four.clone(),
                resolve: Some(into.clone()),
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Discard,
                },
            },
            None => Self {
                view: into.clone(),
                resolve: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            },
        }
    }

    fn attachment(&self) -> wgpu::RenderPassColorAttachment<'_> {
        wgpu::RenderPassColorAttachment {
            view: &self.view,
            resolve_target: self.resolve.as_ref(),
            depth_slice: None,
            ops: self.ops,
        }
    }
}

/// The depth attachment of a pass.
struct DepthTarget {
    view: wgpu::TextureView,
    ops: wgpu::Operations<f32>,
}

/// The depth a pass starts from: nothing drawn yet.
const DEPTH_CLEAR: wgpu::LoadOp<f32> = wgpu::LoadOp::Clear(1.0);

/// A pass of a scene, ready to begin.
pub(super) struct ScenePass {
    label: &'static str,
    color: SmallVec<[ColorTarget; 2]>,
    depth: Option<DepthTarget>,
}

impl ScenePass {
    /// The depth-only pass of a light's shadow map, which the scene's draws
    /// then sample.
    pub(super) fn shadow(label: &'static str, map: wgpu::TextureView) -> Self {
        Self {
            label,
            color: SmallVec::new(),
            depth: Some(DepthTarget {
                view: map,
                ops: wgpu::Operations {
                    load: DEPTH_CLEAR,
                    store: wgpu::StoreOp::Store,
                },
            }),
        }
    }

    /// The pass that draws the accumulated colour of the translucent draws over
    /// `image`.
    pub(super) fn composite(label: &'static str, image: &wgpu::TextureView) -> Self {
        Self {
            label,
            color: smallvec![ColorTarget {
                view: image.clone(),
                resolve: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            }],
            depth: None,
        }
    }

    pub(super) fn label(&self) -> &'static str {
        self.label
    }

    /// Begins the pass on `encoder`.
    pub(super) fn begin<'e>(&self, encoder: &'e mut FrameEncoder) -> CountedPass<'e> {
        let stamp = encoder.reserve_pass(self.label);
        self.begin_reserved(stamp, encoder)
    }

    /// [`Self::begin`] with the stamp [`FrameEncoder::reserve_pass`] took for
    /// it.
    pub(super) fn begin_reserved<'e>(
        &self,
        stamp: Option<PassStamp>,
        encoder: &'e mut FrameEncoder,
    ) -> CountedPass<'e> {
        let color: SmallVec<[_; 2]> = self
            .color
            .iter()
            .map(|target| Some(target.attachment()))
            .collect();
        encoder.begin_reserved_pass(
            stamp,
            &wgpu::RenderPassDescriptor {
                label: Some(self.label),
                color_attachments: &color,
                depth_stencil_attachment: self.depth.as_ref().map(|depth| {
                    wgpu::RenderPassDepthStencilAttachment {
                        view: &depth.view,
                        depth_ops: Some(depth.ops),
                        stencil_ops: None,
                    }
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            },
        )
    }
}

/// What decides the targets of a scene's passes.
#[derive(Clone, Copy)]
pub(super) struct SceneShape {
    /// The size of the scene's image.
    pub(super) px: (u32, u32),
    /// The format of the scene's image.
    pub(super) format: wgpu::TextureFormat,
    /// The samples the scene asks for.
    pub(super) samples: Samples,
    /// Whether anything in the scene composites through WBOIT.
    pub(super) translucent: bool,
}

/// What the passes of a scene draw into beside its image.
///
/// A target one pass alone touches comes from the painter's
/// [`SampleAttachments`](crate::resources::sample_attachments), which hold no
/// memory on a tile-based GPU; a target a later pass reads is one of the
/// scenes' own, kept across frames. The depth is of the first kind until
/// something translucent tests against it in a second pass.
pub(super) struct SceneTargets {
    /// The four-sample colour that resolves into the scene's image; `None`
    /// where the scene draws at one sample.
    color: Option<wgpu::TextureView>,
    depth: wgpu::TextureView,
    translucent: Option<TranslucentTargets>,
}

impl SceneTargets {
    /// The targets of a scene of `shape`. It draws at the samples it asks for
    /// unless the memory ledger's hard limit refuses its four-sample
    /// attachments; then at one, as a refused 2D pass does (ADR-0454 §3), and
    /// the frame counts a sample downgrade.
    pub(super) fn take(
        shape: SceneShape,
        device: &wgpu::Device,
        resources: &mut GpuResources,
        scenes: &mut Scene3dResources,
        encoder: &mut FrameEncoder,
    ) -> Self {
        if shape.samples == Samples::Four {
            match Self::four_samples(shape, device, resources, scenes) {
                Ok(targets) => return targets,
                Err(refused) => {
                    encoder.count_sample_downgrade();
                    tracing::debug!(
                        requested = refused.requested,
                        limit = refused.limit,
                        "the memory ledger's hard limit refused a 3D scene's multisample attachments"
                    );
                }
            }
        }
        if shape.translucent {
            let depth = scenes.kept_depth(device, shape.px, Samples::One);
            let [accum, weight] = scenes.wboit_targets(device, shape.px);
            return Self {
                color: None,
                depth: depth.clone(),
                translucent: Some(TranslucentTargets {
                    accum,
                    weight,
                    four: None,
                    depth,
                }),
            };
        }
        let (width, height) = shape.px;
        let depth = resources.take_sample_attachments(width, height, [DEPTH_FORMAT], Samples::One);
        Self {
            color: None,
            depth: match depth {
                Ok([depth]) => depth,
                // A scene cannot draw without a depth, so it takes one of the
                // scenes' own, which ask for no admission.
                Err(_refused) => scenes.kept_depth(device, shape.px, Samples::One),
            },
            translucent: None,
        }
    }

    /// The targets of a scene drawn at four samples, refused where the ledger
    /// refuses the attachments one pass alone touches.
    fn four_samples(
        shape: SceneShape,
        device: &wgpu::Device,
        resources: &mut GpuResources,
        scenes: &mut Scene3dResources,
    ) -> Result<Self, AttachmentRefused> {
        let (width, height) = shape.px;
        if !shape.translucent {
            let formats = [shape.format, DEPTH_FORMAT];
            let [color, depth] =
                resources.take_sample_attachments(width, height, formats, Samples::Four)?;
            return Ok(Self {
                color: Some(color),
                depth,
                translucent: None,
            });
        }
        // The opaque pass is over before the accumulation pass begins, so a
        // colour of the accumulation format is the same texture.
        let formats = [shape.format, WBOIT_ACCUM_FORMAT, WBOIT_WEIGHT_FORMAT];
        let [color, accum_4x, weight_4x] =
            resources.take_sample_attachments(width, height, formats, Samples::Four)?;
        let depth = scenes.kept_depth(device, shape.px, Samples::Four);
        let [accum, weight] = scenes.wboit_targets(device, shape.px);
        Ok(Self {
            color: Some(color),
            depth: depth.clone(),
            translucent: Some(TranslucentTargets {
                accum,
                weight,
                four: Some([accum_4x, weight_4x]),
                depth,
            }),
        })
    }

    /// The samples the scene's pipelines draw at.
    pub(super) fn samples(&self) -> Samples {
        if self.color.is_some() {
            Samples::Four
        } else {
            Samples::One
        }
    }

    /// The pass of the opaque draws: `image` starts from `clear`, and the depth
    /// is kept only for translucent draws to test against.
    pub(super) fn opaque(
        &self,
        label: &'static str,
        image: &wgpu::TextureView,
        clear: wgpu::Color,
    ) -> ScenePass {
        ScenePass {
            label,
            color: smallvec![ColorTarget::cleared(image, self.color.as_ref(), clear)],
            depth: Some(DepthTarget {
                view: self.depth.clone(),
                ops: wgpu::Operations {
                    load: DEPTH_CLEAR,
                    store: if self.translucent.is_some() {
                        wgpu::StoreOp::Store
                    } else {
                        wgpu::StoreOp::Discard
                    },
                },
            }),
        }
    }

    /// The targets of the translucent draws; `None` in a scene without any.
    pub(super) fn translucent(&self) -> Option<&TranslucentTargets> {
        self.translucent.as_ref()
    }
}

/// What the translucent draws accumulate into and the composite reads.
pub(super) struct TranslucentTargets {
    accum: wgpu::TextureView,
    weight: wgpu::TextureView,
    /// The four-sample pair that resolves into the two, in a scene of four.
    four: Option<[wgpu::TextureView; 2]>,
    /// The depth the opaque pass left.
    depth: wgpu::TextureView,
}

impl TranslucentTargets {
    /// The accumulation and the weight, for the composite to sample.
    pub(super) fn accumulated(&self) -> [&wgpu::TextureView; 2] {
        [&self.accum, &self.weight]
    }

    /// The pass of the translucent draws, which test the opaque depth and
    /// write none.
    pub(super) fn accumulation(&self, label: &'static str) -> ScenePass {
        let [accum, weight] = match &self.four {
            Some([accum, weight]) => [Some(accum), Some(weight)],
            None => [None, None],
        };
        ScenePass {
            label,
            color: smallvec![
                ColorTarget::cleared(&self.accum, accum, WBOIT_CLEAR),
                ColorTarget::cleared(&self.weight, weight, WBOIT_CLEAR),
            ],
            depth: Some(DepthTarget {
                view: self.depth.clone(),
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Discard,
                },
            }),
        }
    }
}

/// Draws the accumulated colour, bound in `group`, over the pass's image.
pub(super) fn draw_composite(
    pass: &mut CountedPass<'_>,
    pipeline: &wgpu::RenderPipeline,
    group: &wgpu::BindGroup,
) {
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, group, &[]);
    pass.draw(0..3, 0..1);
}
