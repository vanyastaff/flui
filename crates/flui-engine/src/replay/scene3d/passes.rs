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
    /// The samples it draws at where the memory ledger allows them: those the
    /// scene asks for and its pipelines have on this device.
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
    /// The targets of a scene of `shape`. It draws at the samples of its shape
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
                Err(refused) => {
                    tracing::debug!(
                        requested = refused.requested,
                        limit = refused.limit,
                        "a 3D scene draws with a depth the memory ledger's hard limit refused"
                    );
                    scenes.kept_depth(device, shape.px, Samples::One)
                }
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

    /// The pass that draws the accumulated colour over `image`, and the
    /// accumulation and the weight it samples.
    pub(super) fn composite(
        &self,
        label: &'static str,
        image: &wgpu::TextureView,
    ) -> (ScenePass, [&wgpu::TextureView; 2]) {
        let pass = ScenePass {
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
        };
        (pass, [&self.accum, &self.weight])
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

#[cfg(all(test, feature = "testing"))]
mod tests {
    use std::sync::Arc;

    use flui_foundation::GpuWork;

    use super::*;
    use crate::device::domain::DeviceDomain;

    const PX: (u32, u32) = (64, 48);
    const TEXELS: u64 = 64 * 48;
    const SDR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
    /// The format of an HDR window, which the accumulation target has too.
    const HDR: wgpu::TextureFormat = WBOIT_ACCUM_FORMAT;
    /// The bytes of one sample of a texel; `COLOR` in `SDR`.
    const COLOR: u64 = 4;
    const DEPTH: u64 = 4;
    const ACCUM: u64 = 8;
    const WEIGHT: u64 = 2;

    /// A scene of `PX` whose image has `format`.
    fn shape(format: wgpu::TextureFormat, samples: Samples, translucent: bool) -> SceneShape {
        SceneShape {
            px: PX,
            format,
            samples,
            translucent,
        }
    }

    /// What a painter lends a scene on a device that validates every call and
    /// draws nothing.
    struct Painter {
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        resources: GpuResources,
        scenes: Scene3dResources,
    }

    impl Painter {
        fn new() -> Self {
            let (device, queue) = crate::tests::support::noop_device_and_queue();
            let domain = DeviceDomain::new(Arc::clone(&device), Arc::clone(&queue));
            Self {
                resources: GpuResources::new(domain),
                scenes: Scene3dResources::new(&device),
                device,
                queue,
            }
        }

        /// A painter whose memory ledger admits `limit` bytes and no more.
        fn admitting(limit: u64) -> Self {
            let mut painter = Self::new();
            painter
                .resources
                .memory_ledger_mut()
                .set_explicit_budget(Some(limit / 4));
            assert_eq!(painter.resources.memory_ledger_mut().hard_limit(), limit);
            painter
        }

        fn take(&mut self, shape: SceneShape) -> (SceneTargets, GpuWork) {
            let mut encoder = FrameEncoder::new(&self.device, Some("targets"));
            let targets = SceneTargets::take(
                shape,
                &self.device,
                &mut self.resources,
                &mut self.scenes,
                &mut encoder,
            );
            let work = encoder.work();
            self.queue.submit(encoder.finish());
            (targets, work)
        }

        /// The bytes of a texel the shared attachments and the scenes' own
        /// targets hold, every sample counted.
        fn texel_bytes(&self) -> (u64, u64) {
            let shared = self.resources.sample_attachments().held_bytes();
            let kept = self.scenes.kept_targets.bytes();
            assert_eq!((shared % TEXELS, kept % TEXELS), (0, 0));
            (shared / TEXELS, kept / TEXELS)
        }
    }

    /// A pass of a scene, and the textures its draws sample.
    struct Step {
        pass: ScenePass,
        sampled: Vec<wgpu::TextureView>,
    }

    impl Step {
        fn new(pass: ScenePass) -> Self {
            let sampled = Vec::new();
            Self { pass, sampled }
        }

        /// What it reads of the passes before it.
        fn reads(&self) -> Vec<wgpu::TextureView> {
            let color = self
                .pass
                .color
                .iter()
                .filter(|target| matches!(target.ops.load, wgpu::LoadOp::Load))
                .map(|target| &target.view);
            let depth = self
                .pass
                .depth
                .iter()
                .filter(|target| matches!(target.ops.load, wgpu::LoadOp::Load))
                .map(|target| &target.view);
            color.chain(depth).chain(&self.sampled).cloned().collect()
        }

        /// What it leaves for the passes after it.
        fn leaves(&self) -> Vec<wgpu::TextureView> {
            let color = self.pass.color.iter().filter_map(|target| {
                target
                    .resolve
                    .as_ref()
                    .or_else(|| (target.ops.store == wgpu::StoreOp::Store).then_some(&target.view))
            });
            let depth = self
                .pass
                .depth
                .iter()
                .filter(|target| target.ops.store == wgpu::StoreOp::Store)
                .map(|target| &target.view);
            color.chain(depth).cloned().collect()
        }
    }

    /// The passes of a scene with `targets` into `image`, in the order they
    /// run; its shadow map, which every scene shares, is not among them.
    fn steps_of(targets: &SceneTargets, image: &wgpu::TextureView) -> Vec<Step> {
        let mut steps = vec![Step::new(targets.opaque("opaque", image, wgpu::Color::RED))];
        if let Some(translucent) = targets.translucent() {
            steps.push(Step::new(translucent.accumulation("accumulation")));
            let (pass, sampled) = translucent.composite("composite", image);
            let sampled = sampled.map(Clone::clone).to_vec();
            steps.push(Step { pass, sampled });
        }
        steps
    }

    /// In each shape of scene a pass loads only what an earlier one stored,
    /// stores only what a later one reads or the image shows, and clears and
    /// drops whatever it alone touches, which is then backed by no memory on a
    /// tile-based GPU. The device validates the passes as they are begun.
    #[test]
    fn a_pass_loads_what_one_stored_and_drops_what_none_reads() {
        // The bytes of a texel in the shared attachments and in the scenes'
        // own targets.
        let kept_four = 4 * DEPTH + ACCUM + WEIGHT;
        let shapes = [
            (shape(SDR, Samples::One, false), DEPTH, 0),
            (shape(SDR, Samples::One, true), 0, DEPTH + ACCUM + WEIGHT),
            (shape(SDR, Samples::Four, false), 4 * (COLOR + DEPTH), 0),
            (
                shape(SDR, Samples::Four, true),
                4 * (COLOR + ACCUM + WEIGHT),
                kept_four,
            ),
            // The colour and the accumulation are one texture.
            (
                shape(HDR, Samples::Four, true),
                4 * (ACCUM + WEIGHT),
                kept_four,
            ),
        ];
        for (shape, shared, kept) in shapes {
            let case = format!(
                "{:?}, {:?}, translucent: {}",
                shape.format, shape.samples, shape.translucent
            );
            let mut painter = Painter::new();
            let (targets, work) = painter.take(shape);
            assert_eq!(targets.samples(), shape.samples, "{case}");
            assert_eq!(work.sample_downgrades, 0, "{case}");
            assert_eq!(painter.texel_bytes(), (shared, kept), "{case}");

            let image =
                painter
                    .resources
                    .layer_texture_pool_mut()
                    .acquire(PX.0, PX.1, shape.format);
            let steps = steps_of(&targets, image.view());
            let count = if shape.translucent { 3 } else { 1 };
            assert_eq!(steps.len(), count, "{case}");

            for (at, step) in steps.iter().enumerate() {
                let label = step.pass.label();
                let (reads, leaves) = (step.reads(), step.leaves());
                for read in &reads {
                    assert!(
                        steps[..at]
                            .iter()
                            .any(|before| before.leaves().contains(read)),
                        "{case}: the {label} pass reads what no pass left"
                    );
                }
                for left in &leaves {
                    assert!(
                        left == image.view()
                            || steps[at + 1..]
                                .iter()
                                .any(|after| after.reads().contains(left)),
                        "{case}: the {label} pass leaves what no pass reads"
                    );
                }
                let color = step.pass.color.iter().map(|target| &target.view);
                let depth = step.pass.depth.iter().map(|target| &target.view);
                for view in color.chain(depth) {
                    let is_memoryless = view
                        .texture()
                        .usage()
                        .contains(wgpu::TextureUsages::TRANSIENT_ATTACHMENT);
                    let is_its_own = !reads.contains(view) && !leaves.contains(view);
                    assert_eq!(is_memoryless, is_its_own, "{case}: the {label} pass");
                }
            }
            assert!(
                steps[count - 1].leaves().contains(image.view()),
                "{case}: the last pass leaves the image"
            );

            let mut encoder = FrameEncoder::new(&painter.device, Some("scene passes"));
            for step in &steps {
                drop(step.pass.begin(&mut encoder));
            }
            painter.queue.submit(encoder.finish());
        }
    }

    /// A scene the memory ledger refuses four samples draws at one and the
    /// frame counts it, once however much is refused; a scene of one sample is
    /// no downgrade. A depth it refuses too is one of the scenes' own, since a
    /// scene cannot draw without one.
    #[test]
    fn a_scene_refused_four_samples_draws_at_one() {
        let four = 4 * (COLOR + DEPTH);
        let translucent_four = 4 * (COLOR + ACCUM + WEIGHT);
        let kept_one = DEPTH + ACCUM + WEIGHT;
        // The bytes of a texel the ledger admits, what the scene asks for, and
        // what it draws with: its samples, the downgrades, and the bytes of a
        // texel shared and kept.
        let cases = [
            (four, Samples::Four, false, Samples::Four, 0, (four, 0)),
            (four - 1, Samples::Four, false, Samples::One, 1, (DEPTH, 0)),
            (DEPTH - 1, Samples::Four, false, Samples::One, 1, (0, DEPTH)),
            (DEPTH - 1, Samples::One, false, Samples::One, 0, (0, DEPTH)),
            (
                translucent_four,
                Samples::Four,
                true,
                Samples::Four,
                0,
                (translucent_four, 4 * DEPTH + ACCUM + WEIGHT),
            ),
            (
                translucent_four - 1,
                Samples::Four,
                true,
                Samples::One,
                1,
                (0, kept_one),
            ),
        ];
        for (admitted, asked, translucent, drawn, downgrades, held) in cases {
            let case = format!("{admitted} B a texel, {asked:?}, translucent: {translucent}");
            let mut painter = Painter::admitting(admitted * TEXELS);
            let (targets, work) = painter.take(shape(SDR, asked, translucent));
            assert_eq!(targets.samples(), drawn, "{case}");
            assert_eq!(targets.translucent().is_some(), translucent, "{case}");
            assert_eq!(work.sample_downgrades, downgrades, "{case}");
            assert_eq!(painter.texel_bytes(), held, "{case}");
        }
    }
}
