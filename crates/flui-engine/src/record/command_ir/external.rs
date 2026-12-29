//! The quads of a segment that show a whole texture made outside it: an application's, the blurred
//! backdrop a pane of glass shows, or the content of a layer.

use flui_foundation::geometry::Rect;
use smallvec::SmallVec;

use super::{
    BackdropOp, BlendMode, DrawRun, DrawSegment, LayerQuad, PendingOpacityLayer, RecordedRun,
    ScissorRect, SealedSegment,
};
use crate::{
    record::{
        clip_chain::{ClipChain, ClipForm, pixels_centred_in},
        clip_slot::ClipSlot,
        ink::PixelBox,
        instancing::TextureInstance,
        lens::PaneLens,
        texel_read::TexelRead,
    },
    resources::external_textures::{ExternalAllocationLease, ExternalSampling},
};

/// A quad that shows a texture made outside its segment.
#[derive(Debug, Clone)]
pub(crate) struct ExternalImage {
    pub(crate) texture: ExternalSource,
    /// Without the texels it reads where the frame graph makes the texture: replay knows them then.
    pub(crate) instance: TextureInstance,
    pub(crate) scissor: ScissorRect,
}

/// Where the texture of an [`ExternalImage`] comes from.
#[derive(Debug, Clone)]
pub(crate) enum ExternalSource {
    /// An application's, its allocation, alpha and sampling frozen at recording.
    Application(ExternalAllocationLease, ExternalSampling),
    /// The frame's run of a backdrop chain a pane shows its part of.
    Backdrop(ShownBackdrop),
    /// The last texture of the layer, and the root pixels the quad writes, whole ones.
    Layer(ShownLayer, Rect<f64>),
}

/// The part of a run of a backdrop chain that one read shows.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ShownBackdrop {
    /// The run, among the frame's.
    pub(crate) run: u32,
    /// The root pixels the read writes, whole ones, so four samples cover them as one does.
    pub(crate) output: Rect<f64>,
    /// The root pixels a pane of glass may read, wherever its clips cut it; `None` of one that shows
    /// each pixel where it is.
    pub(crate) reads: Option<Rect<f64>>,
}

/// A layer whose quads a segment draws, by its number among those of its frame
/// ([`crate::record::layer_place`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ShownLayer(pub(crate) u32);

/// A quad of a layer as a segment is to draw it.
#[derive(Debug)]
pub(crate) struct PlacedQuad {
    /// The root pixels it writes, whole ones.
    pub(crate) output: Rect<f64>,
    opacity: f32,
    /// The one shape that cuts it, and the chain it is of.
    clip: Option<(ClipSlot, ClipChain)>,
}

/// The quads of one layer, in their order.
#[derive(Debug)]
pub(crate) struct ShownQuads {
    pub(crate) layer: ShownLayer,
    pub(crate) quads: SmallVec<[PlacedQuad; 1]>,
}

impl SealedSegment {
    /// Takes back what [`Self::show_beneath`] gave the segment when its frame was lowered before.
    pub(crate) fn take_back_beneath(&mut self) {
        let segment = &mut *self.0;
        let quads = std::mem::take(&mut segment.shown_beneath);
        if quads > 0 {
            segment.runs.rotate_left(1);
            let (runs, images) = (segment.runs.len(), segment.external_images.len());
            segment.runs.truncate_unbounded(runs - 1);
            segment.external_images.truncate_unbounded(images - quads);
        }
    }

    /// Has the segment draw what the panes in `beneath` show, last to first, under its own draws, and
    /// answers how many of them it took: it stops at one that needs a pass of its own.
    pub(crate) fn show_beneath<'a>(
        &mut self,
        beneath: impl Iterator<Item = (&'a BackdropOp, ShownBackdrop)>,
    ) -> usize {
        debug_assert_eq!(
            self.0.shown_beneath, 0,
            "BUG: a segment is given what is beneath it once"
        );
        let segment = &mut *self.0;
        let first = segment.external_images.len();
        let mut run = segment.run_of_quads();
        for (op, shown) in beneath {
            let chain = &op.clip.chain;
            let (form, slot) = chain.cut_over(shown.output);
            if form == ClipForm::Mask || op.blend != BlendMode::SrcOver {
                break;
            }
            let quad = Quad {
                texture: ExternalSource::Backdrop(shown),
                output: shown.output,
                opacity: 1.0,
                clip: slot.map(|slot| (slot, chain)),
                lens: op.lens.as_ref(),
                scissor: op.scissor,
            };
            if !segment.push_quad(quad, &mut run) {
                break;
            }
        }
        let quads = segment.external_images.len() - first;
        if quads > 0 {
            segment.external_images[first..].reverse();
            run.kind = DrawRun::ExternalImage(first..first + quads);
            segment.runs.push_unbounded(run);
            segment.runs.rotate_right(1);
            segment.shown_beneath = quads;
        }
        quads
    }

    /// [`DrawSegment::show_layers`], once nothing is recorded into the segment any more.
    pub(crate) fn show_layers(&mut self, layers: &[ShownQuads], first: bool) -> bool {
        self.0.show_layers(layers, first)
    }
}

impl PendingOpacityLayer {
    /// The quads that composite the layer from a target that holds the root pixels `held`, without
    /// those that write none; `None` where one takes a pass of its own: a mask cuts it, or it is mixed
    /// otherwise than over what is there.
    pub(crate) fn placed_quads(&self, held: PixelBox) -> Option<SmallVec<[PlacedQuad; 1]>> {
        if self.blend != BlendMode::SrcOver {
            return None;
        }
        let mut placed = SmallVec::new();
        for quad in self.quads() {
            let chain = quad.clip.map(|clip| &clip.chain);
            // Replay is to report a clip whose bounds are refused.
            let cut = chain.map_or(Ok(None), ClipChain::root_pixels).ok()?;
            let Some(shown) = (cut.iter()).try_fold(quad.bounds, |shown, cut| shown.intersect(cut))
            else {
                continue;
            };
            let Some(output) = PixelBox::of(pixels_centred_in(shown)).cut_to(held).rect() else {
                continue;
            };
            let clip = match chain.map(|chain| (chain, chain.cut_over(output))) {
                Some((_, (ClipForm::Mask, _))) => return None,
                Some((chain, (_, Some(slot)))) => Some((slot, chain.clone())),
                _ => None,
            };
            placed.push(PlacedQuad {
                output,
                opacity: quad.opacity.clamp(0.0, 1.0),
                clip,
            });
        }
        Some(placed)
    }
}

impl LayerQuad<'_> {
    /// Whether the quad takes an entry in the table of clips of the segment that draws it.
    pub(crate) fn takes_a_slot(&self) -> bool {
        (self.clip).is_some_and(|clip| clip.chain.cut_over(self.bounds).0 == ClipForm::Slot)
    }
}

/// A quad over a texture of the frame graph, read texel by texel.
struct Quad<'a> {
    texture: ExternalSource,
    output: Rect<f64>,
    opacity: f32,
    clip: Option<(ClipSlot, &'a ClipChain)>,
    lens: Option<&'a PaneLens>,
    scissor: ScissorRect,
}

impl DrawSegment {
    /// Draws the quads of `layers`, in their order, before what the segment holds where `first`, else
    /// after it, and answers whether it does: not where its table of clips has no room for the shapes
    /// that cut them, and then the segment is as it was.
    pub(crate) fn show_layers(&mut self, layers: &[ShownQuads], first: bool) -> bool {
        let held = (
            self.external_images.len(),
            self.clip_table.len(),
            self.runs.len(),
        );
        for ShownQuads { layer, quads } in layers {
            for placed in quads {
                let quad = Quad {
                    texture: ExternalSource::Layer(*layer, placed.output),
                    output: placed.output,
                    opacity: placed.opacity,
                    clip: (placed.clip.as_ref()).map(|(slot, chain)| (*slot, chain)),
                    lens: None,
                    scissor: None,
                };
                // Each in a run of its own, which has one clip until runs are joined.
                let mut run = self.run_of_quads();
                if !self.push_quad(quad, &mut run) {
                    self.external_images.truncate_unbounded(held.0);
                    self.clip_table.truncate(held.1);
                    self.runs.truncate_unbounded(held.2);
                    return false;
                }
                self.runs.push_unbounded(run);
            }
        }
        if first {
            let shown = self.runs.len() - held.2;
            self.runs.rotate_right(shown);
        }
        true
    }

    /// An empty run of the quads that come next.
    fn run_of_quads(&self) -> RecordedRun {
        let first = self.external_images.len();
        RecordedRun {
            kind: DrawRun::ExternalImage(first..first),
            clip: ClipChain::default(),
            single_coverage_steps: 0,
            ink: Some(PixelBox::EMPTY),
            form: ClipForm::Scissor,
        }
    }

    /// Adds `quad` to the ones `run` draws, and answers whether it did: not where the table of clips
    /// has no room for the shape that cuts it.
    fn push_quad(&mut self, quad: Quad<'_>, run: &mut RecordedRun) -> bool {
        let Some(clip) = (quad.clip).map_or(Some(0), |(slot, _)| self.clip_table.intern(slot))
        else {
            return false;
        };
        // Replay knows the texels once the texture is made.
        let mut instance = TextureInstance::new(quad.output, [0.0; 4], [quad.opacity; 4])
            .with_read(TexelRead::WHOLE.blended(BlendMode::SrcOver))
            .with_clip_id(clip);
        if let Some(lens) = quad.lens {
            let Some(shape) = self.clip_table.intern(lens.shape) else {
                return false;
            };
            instance = lens.on(instance, shape);
        }
        self.external_images.push_unbounded(ExternalImage {
            texture: quad.texture,
            instance,
            scissor: quad.scissor,
        });
        run.kind = DrawRun::ExternalImage(run.kind.range().start..self.external_images.len());
        run.reach_further(Some(PixelBox::of(quad.output)));
        // Replay reads the clip of each quad. The run tells that one of them is cut smoothly, by
        // the first such.
        if let Some((_, chain)) = quad.clip
            && !run.is_cut_smoothly()
        {
            (run.form, run.clip) = (ClipForm::Slot, chain.clone());
        }
        true
    }
}
