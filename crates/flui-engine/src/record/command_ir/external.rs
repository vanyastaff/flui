//! The quads of a segment that show a whole texture made outside it: an application's, or the
//! blurred backdrop a pane of glass shows.

use flui_foundation::geometry::Rect;

use super::{BackdropOp, BlendMode, DrawRun, DrawSegment, RecordedRun, ScissorRect, SealedSegment};
use crate::{
    record::{
        clip_chain::{ClipChain, ClipForm},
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
}

/// The part of a run of a backdrop chain that one read shows.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ShownBackdrop {
    /// The run, among the frame's.
    pub(crate) run: u32,
    /// The root pixels the read writes.
    pub(crate) output: Rect<f64>,
}

impl ShownBackdrop {
    /// The whole pixels whose centres the read writes, which a pass of four samples covers as one
    /// of a single sample does.
    pub(crate) fn pixels(self) -> Rect<f64> {
        let first_from = |edge: f64| (edge - 0.5).ceil();
        Rect::from_ltrb(
            first_from(self.output.left()),
            first_from(self.output.top()),
            first_from(self.output.right()),
            first_from(self.output.bottom()),
        )
    }
}

impl SealedSegment {
    /// Takes back the panes [`Self::show_beneath`] gave the segment when its frame was lowered
    /// before.
    pub(crate) fn take_back_panes(&mut self) {
        let segment = &mut *self.0;
        let panes = std::mem::take(&mut segment.panes_beneath);
        if panes > 0 {
            segment.runs.rotate_left(1);
            let (runs, images) = (segment.runs.len(), segment.external_images.len());
            segment.runs.truncate(&mut segment.budget, runs - 1);
            (segment.external_images).truncate(&mut segment.budget, images - panes);
        }
    }

    /// Has the segment draw the panes `beneath` lists, last to first, under its own draws, and
    /// answers how many of them it took: it stops at one that needs a pass of its own.
    pub(crate) fn show_beneath<'a>(
        &mut self,
        beneath: impl Iterator<Item = (&'a BackdropOp, ShownBackdrop)>,
    ) -> usize {
        debug_assert_eq!(
            self.0.panes_beneath, 0,
            "BUG: a segment is given panes once"
        );
        let segment = &mut *self.0;
        let first = segment.external_images.len();
        let mut run = None::<RecordedRun>;
        for (op, shown) in beneath {
            let Some((instance, form)) = segment.pane(op, shown) else {
                break;
            };
            let ink = PixelBox::of(shown.pixels());
            let image = ExternalImage {
                texture: ExternalSource::Backdrop(shown),
                instance,
                scissor: op.scissor,
            };
            (segment.external_images).push(&mut segment.budget, image);
            let run = run.get_or_insert_with(|| RecordedRun {
                kind: DrawRun::ExternalImage(first..first),
                clip: ClipChain::default(),
                single_coverage_steps: 0,
                ink: Some(ink),
                form: ClipForm::Scissor,
            });
            run.reach_further(Some(ink));
            // One that is cut smoothly speaks for them all.
            if form == ClipForm::Slot && !run.is_cut_smoothly() {
                (run.form, run.clip) = (form, op.clip.chain.clone());
            }
        }
        let panes = segment.external_images.len() - first;
        let Some(mut run) = run else {
            return 0;
        };
        segment.external_images[first..].reverse();
        run.kind = DrawRun::ExternalImage(first..first + panes);
        segment.runs.push(&mut segment.budget, run);
        segment.runs.rotate_right(1);
        segment.panes_beneath = panes;
        panes
    }
}

impl DrawSegment {
    /// The quad `op` shows its part of the filtered backdrop by and how its clip cuts it; `None`
    /// where a mask cuts it, the table of clips has no room for the shape that does, or it is
    /// mixed otherwise than over what is there.
    fn pane(
        &mut self,
        op: &BackdropOp,
        shown: ShownBackdrop,
    ) -> Option<(TextureInstance, ClipForm)> {
        if op.blend != BlendMode::SrcOver {
            return None;
        }
        let (form, slot) = op.clip.chain.cut_over(shown.pixels());
        let clip = match (form, slot) {
            (ClipForm::Mask, _) => return None,
            (_, Some(slot)) => self.clip_table.intern(slot)?,
            (_, None) => 0,
        };
        let instance = TextureInstance::new(shown.pixels(), [0.0; 4], [1.0; 4])
            .with_read(TexelRead::WHOLE.blended(op.blend))
            .with_clip_id(clip);
        Some((instance, form))
    }
}
