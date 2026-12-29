//! The quads of a segment that show a whole texture made outside it: an application's, the blurred
//! backdrop a pane of glass shows, or the content of a layer.

use flui_foundation::geometry::Rect;

use super::{
    BackdropOp, BlendMode, DrawRun, DrawSegment, LayerQuad, PendingOpacityLayer, RecordedRun,
    ScissorRect, SealedSegment, StageId,
};
use crate::{
    record::{
        clip_chain::{ClipChain, ClipForm, pixels_centred_in},
        ink::PixelBox,
        instancing::TextureInstance,
        texel_read::TexelRead,
    },
    resources::external_textures::{ExternalAllocationLease, ExternalSampling},
};

/// A quad that shows a texture made outside its segment.
#[derive(Debug, Clone)]
pub(crate) struct ExternalImage {
    pub(crate) texture: ExternalSource,
    /// Of a pane of glass without the texels it reads, which replay knows once the backdrop is
    /// filtered.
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
    /// The last texture of the layer lowered as this stage.
    Layer(StageId),
}

/// The part of a run of a backdrop chain that one read shows.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ShownBackdrop {
    /// The run, among the frame's.
    pub(crate) run: u32,
    /// The root pixels the read writes, whole ones, so four samples cover them as one does.
    pub(crate) output: Rect<f64>,
}

/// What a segment draws under its own draws in place of a pass of its own.
pub(crate) enum Beneath<'a> {
    /// A pane of glass and what it shows.
    Pane(&'a BackdropOp, ShownBackdrop),
    /// A layer whose content is drawn already.
    Layer {
        layer: &'a PendingOpacityLayer,
        stage: StageId,
        /// The root pixels its texture holds.
        held: Rect<f64>,
    },
}

/// A quad under a segment's own draws.
struct Quad<'a> {
    texture: ExternalSource,
    output: Rect<f64>,
    /// Where `output` lies in the texture, as parts of its sides.
    texels: [f32; 4],
    opacity: f32,
    blend: BlendMode,
    chain: Option<&'a ClipChain>,
    scissor: ScissorRect,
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

    /// Has the segment draw what `beneath` lists, last to first, under its own draws, and answers
    /// how much of it it took: it stops at what needs a pass of its own.
    pub(crate) fn show_beneath<'a>(&mut self, beneath: impl Iterator<Item = Beneath<'a>>) -> usize {
        debug_assert_eq!(
            self.0.shown_beneath, 0,
            "BUG: a segment is given what is beneath it once"
        );
        let segment = &mut *self.0;
        let first = segment.external_images.len();
        let mut run = RecordedRun {
            kind: DrawRun::ExternalImage(first..first),
            clip: ClipChain::default(),
            single_coverage_steps: 0,
            ink: Some(PixelBox::EMPTY),
            form: ClipForm::Scissor,
        };
        let mut taken = 0;
        for shown in beneath {
            let before = (
                segment.external_images.len(),
                segment.clip_table.len(),
                run.clone(),
            );
            let is_taken = match shown {
                Beneath::Pane(op, shown) => segment.push_quad(
                    Quad {
                        texture: ExternalSource::Backdrop(shown),
                        output: shown.output,
                        // Replay knows them once the backdrop is filtered.
                        texels: [0.0; 4],
                        opacity: 1.0,
                        blend: op.blend,
                        chain: Some(&op.clip.chain),
                        scissor: op.scissor,
                    },
                    &mut run,
                ),
                Beneath::Layer { layer, stage, held } => layer.quads().all(|part| {
                    // Replay is to report a clip whose bounds are refused.
                    let Ok(output) = part.shown_of(held) else {
                        return false;
                    };
                    let Some(output) = output else {
                        return true;
                    };
                    let quad = Quad {
                        texture: ExternalSource::Layer(stage),
                        output,
                        texels: texels_of(output, held),
                        opacity: part.opacity.clamp(0.0, 1.0),
                        blend: layer.blend,
                        chain: part.clip.map(|clip| &clip.chain),
                        scissor: None,
                    };
                    segment.push_quad(quad, &mut run)
                }),
            };
            if !is_taken {
                segment.external_images.truncate_unbounded(before.0);
                segment.clip_table.truncate(before.1);
                run = before.2;
                break;
            }
            taken += 1;
        }
        let quads = segment.external_images.len() - first;
        if quads > 0 {
            segment.external_images[first..].reverse();
            run.kind = DrawRun::ExternalImage(first..first + quads);
            segment.runs.push_unbounded(run);
            segment.runs.rotate_right(1);
            segment.shown_beneath = quads;
        }
        taken
    }
}

impl LayerQuad<'_> {
    /// Whether the quad takes an entry in the table of clips of the segment that draws it.
    pub(crate) fn takes_a_slot(&self) -> bool {
        (self.clip).is_some_and(|clip| clip.chain.cut_over(self.bounds).0 == ClipForm::Slot)
    }

    /// The pixels the part writes of a target that holds the root pixels `held`, `None` where there
    /// are none.
    fn shown_of(&self, held: Rect<f64>) -> crate::error::Result<Option<Rect<f64>>> {
        let cut = match self.clip {
            Some(clip) => clip.chain.root_pixels()?,
            None => None,
        };
        let shown = (std::iter::once(held).chain(cut))
            .try_fold(self.bounds, |shown, cut| shown.intersect(&cut));
        Ok(shown
            .map(pixels_centred_in)
            .filter(|shown| !shown.is_empty()))
    }
}

impl DrawSegment {
    /// Adds `quad` to the ones `run` draws, and answers whether it did: not where a mask cuts it, the
    /// table of clips has no room for the shape that does, or it is mixed otherwise than over what
    /// is there.
    fn push_quad(&mut self, quad: Quad<'_>, run: &mut RecordedRun) -> bool {
        if quad.blend != BlendMode::SrcOver {
            return false;
        }
        let (form, slot) = (quad.chain).map_or((ClipForm::Scissor, None), |chain| {
            chain.cut_over(quad.output)
        });
        let clip = match (form, slot) {
            (ClipForm::Mask, _) => None,
            (_, Some(slot)) => self.clip_table.intern(slot),
            (_, None) => Some(0),
        };
        let Some(clip) = clip else {
            return false;
        };
        self.external_images.push_unbounded(ExternalImage {
            texture: quad.texture,
            instance: TextureInstance::new(quad.output, quad.texels, [quad.opacity; 4])
                .with_read(TexelRead::WHOLE.blended(quad.blend))
                .with_clip_id(clip),
            scissor: quad.scissor,
        });
        run.reach_further(Some(PixelBox::of(quad.output)));
        // Replay reads the clip of each quad. The run tells that one of them is cut smoothly, by
        // the first such.
        if form == ClipForm::Slot
            && !run.is_cut_smoothly()
            && let Some(chain) = quad.chain
        {
            (run.form, run.clip) = (form, chain.clone());
        }
        true
    }
}

/// Where `output` lies in a texture that holds the root pixels `held`, as parts of its sides.
fn texels_of(output: Rect<f64>, held: Rect<f64>) -> [f32; 4] {
    let across = |x: f64| ((x - held.left()) / held.width()) as f32;
    let down = |y: f64| ((y - held.top()) / held.height()) as f32;
    [
        across(output.left()),
        down(output.top()),
        across(output.right()),
        down(output.bottom()),
    ]
}
