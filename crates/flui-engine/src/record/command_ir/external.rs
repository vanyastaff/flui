//! The quads of a segment that show a whole texture made outside it: an application's, the blurred
//! backdrop a pane of glass shows, or a layer, a filter, a path shadow or a 3D scene drawn before.

use flui_foundation::geometry::Rect;
use smallvec::SmallVec;

use super::{
    BackdropOp, BlendMode, DrawRun, DrawSegment, FilterOp, GroupClip, ImageFilterPass,
    PathShadowOp, PendingOpacityLayer, RecordedRun, ScissorRect, SealedSegment,
};
use crate::{
    record::{
        clip_chain::{ClipChain, ClipForm, pixels_centred_in},
        clip_slot::ClipSlot,
        image_source::{ImageColoring, ImageSourceFilter},
        ink::PixelBox,
        instancing::TextureInstance,
        lens::PaneLens,
        spatial::SpatialOp,
        stage_geometry::ShadowTile,
        texel_read::TexelRead,
    },
    resources::external_textures::{ExternalAllocationLease, ExternalSampling},
    shaders::keys::{BlendSources, coverage_must_not_fold},
};

/// A quad that shows a texture made outside its segment.
#[derive(Debug, Clone)]
pub(crate) struct ExternalImage {
    pub(crate) texture: ExternalSource,
    /// Without the texels it reads where the frame graph makes the texture: replay knows them then.
    pub(crate) instance: TextureInstance,
    pub(crate) scissor: ScissorRect,
    /// How it is mixed with what is under it.
    pub(crate) blend: BlendMode,
    /// Whether it is mixed with a copy of what is under it ([`DrawRun::ReadingImage`]), not by the blender.
    pub(crate) reads_beneath: bool,
    /// The filter its texels pass through before the tint of its instance.
    pub(crate) filter: Option<ImageSourceFilter>,
}

impl ExternalImage {
    /// The root pixels an upright quad on whole pixels writes, as every one of a content is.
    pub(crate) fn pixels(&self) -> PixelBox {
        let [first, _, last, _] = self.instance.corners();
        PixelBox::from([first[0], first[1], last[0], last[1]])
    }
}

/// Where the texture of an [`ExternalImage`] comes from.
#[derive(Debug, Clone)]
pub(crate) enum ExternalSource {
    /// An application's, its allocation, alpha and sampling frozen at recording.
    Application(ExternalAllocationLease, ExternalSampling),
    /// The frame's run of a backdrop chain a pane shows its part of.
    Backdrop(ShownBackdrop),
    /// The last texture of a content drawn before the segment, and the root pixels the quad writes, whole ones.
    Content(ShownContent, Rect<f64>),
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

/// A layer, a filter, a path shadow or a 3D scene whose quads a segment draws, by its number among those of its frame
/// ([`crate::record::content_place`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ShownContent(pub(crate) u32);

/// The attachment a segment draws quads into.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Onto {
    /// The root pixels it holds, or those of them that may change.
    pub(crate) pixels: PixelBox,
    /// What the device blends from.
    pub(crate) sources: BlendSources,
}

/// A quad of a content as a segment is to draw it.
#[derive(Debug)]
pub(crate) struct PlacedQuad {
    /// The root pixels it writes, whole ones.
    pub(crate) output: Rect<f64>,
    blend: BlendMode,
    /// Whether it is mixed with a copy of what is under it, not by the blender.
    reads_beneath: bool,
    /// What becomes of the texels it shows.
    coloring: ImageColoring,
    /// The one shape that cuts it, or none where only a mask can, and the chain it is of.
    clip: Option<(Option<ClipSlot>, ClipChain)>,
}

pub(crate) type PlacedQuads = SmallVec<[PlacedQuad; 1]>;

/// The quads of one content, in their order.
#[derive(Debug)]
pub(crate) struct ShownQuads {
    pub(crate) content: ShownContent,
    pub(crate) quads: PlacedQuads,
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
        let mut run = segment.run_of_quads(false);
        for (op, shown) in beneath {
            let chain = &op.clip.chain;
            let (form, slot) = chain.cut_over(shown.output);
            if form == ClipForm::Mask || op.blend != BlendMode::SrcOver {
                break;
            }
            let quad = Quad {
                texture: ExternalSource::Backdrop(shown),
                output: shown.output,
                blend: BlendMode::SrcOver,
                reads_beneath: false,
                coloring: ImageColoring::PLAIN,
                clip: slot.map(|slot| (Some(slot), chain)),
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

    /// [`DrawSegment::show_contents`], once nothing is recorded into the segment any more.
    pub(crate) fn show_contents(&mut self, contents: &[ShownQuads], first: bool) -> bool {
        self.0.show_contents(contents, first)
    }
}

impl PendingOpacityLayer {
    /// The quad that composites the layer placed `on` an attachment, none where it
    /// writes no pixel; `None` where it takes a pass of its own.
    pub(crate) fn placed_quads(&self, on: Onto) -> Option<PlacedQuads> {
        let over = Mixed {
            blend: self.blend,
            never_clamps: self.half.is_some(),
            clip: self.composite_clip.as_ref(),
        };
        let coloring = self.coloring.as_deref().unwrap_or(&ImageColoring::PLAIN);
        PlacedQuad::of(self.bounds, over, coloring.faded(self.opacity), on)
    }
}

impl PendingOpacityLayer {
    /// Leaves the last filters of the layer to the quad that shows it, where a segment draws that quad
    /// over the attachment `on`.
    pub(crate) fn color_in_its_quad(&mut self, on: Onto) {
        if !self.filters.is_empty() && self.placed_quads(on).is_some() {
            self.coloring = Some(Box::new(ImageColoring::take_last_of(&mut self.filters)));
        }
    }
}

impl FilterOp {
    /// The quad that composites what the filter makes, cut to the pixels it is placed `on`; `None` where it
    /// takes a pass of its own.
    pub(crate) fn placed_quads(&self, on: Onto) -> Option<PlacedQuads> {
        let over = Mixed::by(BlendMode::SrcOver, self.composite_clip.as_ref());
        PlacedQuad::of(self.output_support, over, ImageColoring::PLAIN, on)
    }

    /// Leaves the last step of the chain to `quads`, the ones that show what it makes, where it is a
    /// matrix of colours: they apply it to the pixels they write, and what the step before made is
    /// all they need. One that colours transparency reads past what that holds.
    pub(crate) fn color_in_its_quad(&mut self, quads: &mut PlacedQuads) {
        let [_, .., ImageFilterPass::ColorMatrix(matrix)] = self.passes.as_slice() else {
            return;
        };
        if matrix.modifies_transparent_black() {
            return;
        }
        let coloring = ImageColoring::through_matrix(matrix);
        self.passes.pop();
        self.pass_frames.truncate(self.passes.len());
        for quad in quads {
            quad.coloring = coloring;
        }
    }
}

impl PathShadowOp {
    /// The quad that composites the shadow, cut to the pixels it is placed `on`; `None` where it takes a pass
    /// of its own: its texture is coverage, which not every mode mixes as a colour.
    pub(crate) fn placed_quads(&self, on: Onto) -> Option<PlacedQuads> {
        if coverage_must_not_fold(self.blend_mode) {
            return None;
        }
        let [red, green, blue, alpha] = self.color;
        let alpha = alpha.clamp(0.0, 1.0);
        let tint = [red * alpha, green * alpha, blue * alpha, alpha];
        let on = Onto {
            pixels: on.pixels.within(self.scissor),
            ..on
        };
        let reached = ShadowTile::reached(self.device_bounds, self.blur, self.offset);
        let over = Mixed::by(self.blend_mode, self.clip.as_ref());
        match reached {
            Some(reached) => PlacedQuad::of(reached, over, ImageColoring::tinted(tint), on),
            None => Some(PlacedQuads::new()),
        }
    }
}

impl SpatialOp {
    /// The quad that shows the picture, cut to the pixels it is placed `on`; `None` where it takes a pass of its
    /// own: between pixels the picture is resampled.
    pub(crate) fn placed_quads(&self, on: Onto) -> Option<PlacedQuads> {
        let bounds =
            (self.upright_bounds()).filter(|_| self.pixel_exact && self.draws_anything())?;
        let on = Onto {
            pixels: on.pixels.within(self.scissor),
            ..on
        };
        let over = Mixed::by(BlendMode::SrcOver, self.clip.as_ref());
        PlacedQuad::of(bounds, over, ImageColoring::PLAIN, on)
    }
}

/// How the quad of a content is mixed with what is under it, and what cuts it.
#[derive(Clone, Copy, Debug)]
struct Mixed<'a> {
    blend: BlendMode,
    /// Whether the sum with what is under it stays below one at every coverage, as that of the second half of a
    /// layer with a native view does ([`GroupHalf`](crate::record::compositor::GroupHalf)): the blender may add it then.
    never_clamps: bool,
    clip: Option<&'a GroupClip>,
}

impl<'a> Mixed<'a> {
    const fn by(blend: BlendMode, clip: Option<&'a GroupClip>) -> Self {
        Self {
            blend,
            never_clamps: false,
            clip,
        }
    }
}

impl PlacedQuad {
    /// The quad over `bounds` of a content mixed and cut as `over` says, cut to the pixels of `on`: none where it
    /// writes no pixel. `None` where the clip has no finite bounds, which replay reports, and where a filter would
    /// colour what a copy is mixed with.
    fn of(
        bounds: Rect<f64>,
        over: Mixed<'_>,
        coloring: ImageColoring,
        on: Onto,
    ) -> Option<PlacedQuads> {
        let Mixed {
            blend,
            never_clamps,
            clip,
        } = over;
        let chain = clip.map(|clip| &clip.chain);
        // Replay is to report a clip whose bounds are refused.
        let cut = chain.map_or(Ok(None), ClipChain::root_pixels).ok()?;
        let shown = (cut.iter()).try_fold(bounds, |shown, cut| shown.intersect(cut));
        let output = shown.and_then(|shown| {
            PixelBox::of(pixels_centred_in(shown))
                .cut_to(on.pixels)
                .rect()
        });
        let Some(output) = output else {
            return Some(PlacedQuads::new());
        };
        let (form, slot) = chain.map_or((ClipForm::Scissor, None), |chain| chain.cut_over(output));
        let is_cut = matches!(form, ClipForm::Slot | ClipForm::Mask);
        let is_cut_smoothly = is_cut && chain.is_some_and(ClipChain::has_antialias);
        let reads_beneath = !on.sources.draws_in_place(blend)
            || (is_cut_smoothly && !never_clamps && on.sources.needs_portable(blend));
        // A layer has a colour filter or a mode of its own, and the shader that mixes reads no filter.
        if reads_beneath && coloring.filter.is_some() {
            return None;
        }
        Some(PlacedQuads::from_iter([Self {
            output,
            blend,
            reads_beneath,
            coloring,
            clip: (chain.filter(|_| is_cut)).map(|chain| (slot, chain.clone())),
        }]))
    }
}

/// A quad over a texture made in the frame, read texel by texel.
struct Quad<'a> {
    texture: ExternalSource,
    output: Rect<f64>,
    blend: BlendMode,
    reads_beneath: bool,
    /// What becomes of the texels it shows.
    coloring: ImageColoring,
    /// As [`PlacedQuad::clip`].
    clip: Option<(Option<ClipSlot>, &'a ClipChain)>,
    lens: Option<&'a PaneLens>,
    scissor: ScissorRect,
}

impl DrawSegment {
    /// Draws the quads of `contents`, in their order, before what the segment holds where `first`, else
    /// after it, and answers whether it does: not where its table of clips has no room for the shapes
    /// that cut them, and then the segment is as it was.
    pub(crate) fn show_contents(&mut self, contents: &[ShownQuads], first: bool) -> bool {
        let held = (
            self.external_images.len(),
            self.clip_table.len(),
            self.runs.len(),
        );
        for ShownQuads { content, quads } in contents {
            for placed in quads {
                let quad = Quad {
                    texture: ExternalSource::Content(*content, placed.output),
                    output: placed.output,
                    blend: placed.blend,
                    reads_beneath: placed.reads_beneath,
                    coloring: placed.coloring,
                    clip: (placed.clip.as_ref()).map(|(slot, chain)| (*slot, chain)),
                    lens: None,
                    scissor: None,
                };
                // Each in a run of its own, which has one clip until runs are joined.
                let mut run = self.run_of_quads(placed.reads_beneath);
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

    /// An empty run of the quads that come next, which read what is beneath them or do not.
    fn run_of_quads(&self, reads_beneath: bool) -> RecordedRun {
        let first = self.external_images.len();
        RecordedRun {
            kind: if reads_beneath {
                DrawRun::ReadingImage(first..first)
            } else {
                DrawRun::ExternalImage(first..first)
            },
            clip: ClipChain::default(),
            single_coverage_steps: 0,
            ink: Some(PixelBox::EMPTY),
            form: ClipForm::Scissor,
            shares_copy: false,
        }
    }

    /// Adds `quad` to the ones `run` draws, and answers whether it did: not where the table of clips
    /// has no room for the shape that cuts it.
    fn push_quad(&mut self, quad: Quad<'_>, run: &mut RecordedRun) -> bool {
        let slot = quad.clip.and_then(|(slot, _)| slot);
        let Some(clip) = slot.map_or(Some(0), |slot| self.clip_table.intern(slot)) else {
            return false;
        };
        let read = if quad.reads_beneath {
            TexelRead::WHOLE.mixed_with_a_copy(quad.blend)
        } else {
            TexelRead::WHOLE.blended(quad.blend)
        };
        // Replay knows the texels once the texture is made.
        let mut instance = TextureInstance::new(quad.output, [0.0; 4], quad.coloring.tint)
            .with_read(read.of_alpha(quad.coloring.alpha_only))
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
            blend: quad.blend,
            reads_beneath: quad.reads_beneath,
            filter: quad.coloring.filter,
        });
        let quads = run.kind.range().start..self.external_images.len();
        run.kind = run.kind.with_range(quads);
        run.reach_further(Some(PixelBox::of(quad.output)));
        // Replay reads the clip of each quad. The run tells that one of them is cut smoothly, by
        // the first such. One that a mask cuts is a run of its own.
        if let Some((slot, chain)) = quad.clip
            && !run.is_cut_smoothly()
        {
            let form = slot.map_or(ClipForm::Mask, |_| ClipForm::Slot);
            (run.form, run.clip) = (form, chain.clone());
        }
        true
    }
}
