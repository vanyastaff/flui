//! The quads of a segment that show a whole texture made outside it: an application's, the blurred
//! backdrop a pane of glass shows, or a layer, a filter, a path shadow or a 3D scene drawn before.

use flui_foundation::geometry::Rect;
use smallvec::SmallVec;

use super::{
    BackdropOp, BlendMode, DrawRun, DrawSegment, FilterOp, GroupClip, PathShadowOp,
    PendingOpacityLayer, PicturePart, RecordedRun, ScissorRect, SealedSegment,
};
use crate::{
    error::Result,
    record::{
        clip_chain::{ClipChain, ClipForm, pixels_centred_in},
        clip_slot::ClipSlot,
        image_quad::ImageQuad,
        image_source::{ImageColoring, QuadFilter},
        ink::PixelBox,
        instancing::TextureInstance,
        lens::PaneLens,
        run_order::{cut_alike, extend},
        spatial::{PicturePlace, SpatialOp},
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
    pub(crate) filter: Option<QuadFilter>,
}

impl ExternalImage {
    /// The root pixels the quad of a content or of a pane writes, whole ones.
    pub(crate) fn pixels(&self) -> PixelBox {
        if let ExternalSource::Content(_, output) = self.texture {
            return PixelBox::of(output);
        }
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
    /// Whether it, and so the target of a layer it shows, may hold colours past 1.0.
    pub(crate) past_one: bool,
}

/// A quad of a content as a segment is to draw it.
#[derive(Debug)]
pub(crate) struct PlacedQuad {
    /// The root pixels it writes, whole ones.
    pub(crate) output: Rect<f64>,
    blend: BlendMode,
    /// Whether it is mixed with a copy of what is under it, not by the blender.
    reads_beneath: bool,
    /// [`ContentBlend::is_coverage`].
    is_coverage: bool,
    /// What becomes of the texels it shows.
    coloring: ImageColoring<QuadFilter>,
    /// The one shape that cuts it, or none where only a mask can, and the chain it is of.
    clip: Option<(Option<ClipSlot>, ClipChain)>,
    /// The quad its picture is drawn over where that is not the pixels of `output`, which cut it then.
    between: Option<ImageQuad>,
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
            let images = segment.external_images.len() - quads;
            let of_panes = |run: &&RecordedRun| matches!(&run.kind, DrawRun::ExternalImage(range) if range.start >= images);
            let runs = segment.runs.iter().take_while(of_panes).count();
            segment.runs.rotate_left(runs);
            let left = segment.runs.len() - runs;
            segment.runs.truncate_unbounded(left);
            segment.external_images.truncate_unbounded(images);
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
        let (first, own) = (segment.external_images.len(), segment.runs.len());
        for (op, shown) in beneath {
            if op.blend != BlendMode::SrcOver {
                break;
            }
            let chain = &op.clip.chain;
            let quad = Quad {
                texture: ExternalSource::Backdrop(shown),
                output: shown.output,
                blend: BlendMode::SrcOver,
                reads_beneath: false,
                is_coverage: false,
                coloring: op.coloring(),
                clip: cut_by(chain, shown.output),
                lens: op.lens.as_ref(),
                between: None,
                scissor: op.scissor,
            };
            let mut run = segment.run_of_quads(false);
            if !segment.push_quad(quad, &mut run) {
                break;
            }
            let ink = PixelBox::of(shown.output);
            segment.runs.push_unbounded(run);
            let at = segment.runs.len() - 1;
            if at > own && cut_alike(&segment.runs[at - 1], &segment.runs[at]) {
                extend(&mut segment.runs, at - 1, at, ink);
                segment.runs.truncate_unbounded(at);
            }
        }
        let end = segment.external_images.len();
        // The last of the panes was added first.
        segment.external_images[first..].reverse();
        let panes = &mut segment.runs[own..];
        panes.reverse();
        for run in panes {
            let range = run.kind.range();
            run.kind = DrawRun::ExternalImage(first + end - range.end..first + end - range.start);
        }
        let runs = segment.runs.len() - own;
        segment.runs.rotate_right(runs);
        segment.shown_beneath = end - first;
        segment.shown_beneath
    }

    /// [`DrawSegment::show_contents`], once nothing is recorded into the segment any more.
    pub(crate) fn show_contents(&mut self, contents: &[ShownQuads], first: bool) -> bool {
        self.0.show_contents(contents, first)
    }
}

impl BackdropOp {
    fn coloring(&self) -> ImageColoring<QuadFilter> {
        (self.coloring.as_deref())
            .cloned()
            .unwrap_or(ImageColoring::PLAIN)
    }
}

impl DrawSegment {
    /// Has the segment, an empty one, hold a pane of glass that no segment after it draws.
    pub(crate) fn hold_a_pane(
        &mut self,
        op: &BackdropOp,
        shown: ShownBackdrop,
        on: Onto,
    ) -> Result<()> {
        op.clip.chain.root_pixels()?;
        let on = Onto {
            pixels: on.pixels.within(op.scissor),
            ..on
        };
        let over = ContentBlend::by(op.blend, Some(&op.clip));
        let quads = PlacedQuad::of(shown.output, over, op.coloring(), on)
            .expect("BUG: the clip has bounds");
        for placed in &quads {
            let output = placed.output;
            let quad = Quad {
                lens: op.lens.as_ref(),
                ..placed.showing(ExternalSource::Backdrop(ShownBackdrop { output, ..shown }))
            };
            let mut run = self.run_of_quads(placed.reads_beneath);
            let is_shown = self.push_quad(quad, &mut run);
            debug_assert!(is_shown, "BUG: an empty table of clips has room for a pane");
            self.runs.push_unbounded(run);
        }
        Ok(())
    }
}

impl PendingOpacityLayer {
    /// The quad that composites the layer placed `on` an attachment, none where it
    /// writes no pixel; `None` where the clip has no bounds.
    pub(crate) fn placed_quads(&self, on: Onto) -> Option<PlacedQuads> {
        self.quads_through(ImageColoring::of_layer(&self.filters, on.past_one), on)
    }

    /// Whether [`Self::placed_quads`] has an answer.
    pub(crate) fn has_quads(&self, on: Onto) -> bool {
        self.quads_through(ImageColoring::PLAIN, on).is_some()
    }

    fn quads_through(&self, coloring: ImageColoring<QuadFilter>, on: Onto) -> Option<PlacedQuads> {
        let over = ContentBlend {
            never_clamps: self.half.is_some(),
            ..ContentBlend::by(self.blend, self.composite_clip.as_ref())
        };
        PlacedQuad::of(self.bounds, over, coloring.faded(self.opacity), on)
    }
}

impl FilterOp {
    /// The quad that composites what the filter makes, cut to the pixels it is placed `on`; `None` where the
    /// clip has no bounds.
    pub(crate) fn placed_quads(&self, on: Onto) -> Option<PlacedQuads> {
        let over = ContentBlend::by(BlendMode::SrcOver, self.composite_clip.as_ref());
        PlacedQuad::of(self.output_support, over, ImageColoring::PLAIN, on)
    }

    /// Leaves the last steps of the chain to `quads`, the ones that show what it makes, where they are
    /// matrices of colours: they apply them to the pixels they write, and what the step before made is
    /// all they need. One that colours transparency reads past what that holds.
    pub(crate) fn color_in_its_quad(&mut self, quads: &mut PlacedQuads, past_one: bool) {
        let Some(coloring) = ImageColoring::take_matrices_of(&mut self.passes, past_one) else {
            return;
        };
        self.pass_frames.truncate(self.passes.len());
        for quad in quads {
            quad.coloring = coloring.clone();
        }
    }
}

impl PicturePart {
    /// The quad that shows the part, cut to the pixels it is placed `on`; `None` where the clip has no bounds.
    pub(crate) fn placed_quads(&self, on: Onto) -> Option<PlacedQuads> {
        let content_blend = ContentBlend::by(BlendMode::SrcOver, self.clip.as_ref());
        PlacedQuad::of(self.output, content_blend, ImageColoring::PLAIN, on)
    }
}

impl PathShadowOp {
    /// The quad that composites the shadow, cut to the pixels it is placed `on`; `None` where the clip has no
    /// bounds.
    pub(crate) fn placed_quads(&self, on: Onto) -> Option<PlacedQuads> {
        let [red, green, blue, alpha] = self.color;
        let alpha = alpha.clamp(0.0, 1.0);
        let tint = [red * alpha, green * alpha, blue * alpha, alpha];
        let on = Onto {
            pixels: on.pixels.within(self.scissor),
            ..on
        };
        let reached = ShadowTile::reached(self.device_bounds, self.blur, self.offset);
        let over = ContentBlend {
            is_coverage: true,
            ..ContentBlend::by(self.blend_mode, self.clip.as_ref())
        };
        match reached {
            Some(reached) => PlacedQuad::of(reached, over, ImageColoring::tinted(tint), on),
            None => Some(PlacedQuads::new()),
        }
    }
}

impl SpatialOp {
    /// The quad that shows the picture, cut to the pixels it is placed `on`; `None` where the clip has no bounds.
    pub(crate) fn placed_quads(&self, on: Onto) -> Option<PlacedQuads> {
        if !self.draws_anything() {
            return Some(PlacedQuads::new());
        }
        let on = Onto {
            pixels: on.pixels.within(self.scissor),
            ..on
        };
        let over = ContentBlend::by(BlendMode::SrcOver, self.clip.as_ref());
        let mut quads = PlacedQuad::of(self.place.reach(), over, ImageColoring::PLAIN, on)?;
        if let PicturePlace::Between(quad) = self.place {
            for placed in &mut quads {
                placed.between = Some(quad);
            }
        }
        Some(quads)
    }
}

/// How the quad of a content is mixed with what is under it, and what cuts it.
#[derive(Clone, Copy, Debug)]
struct ContentBlend<'a> {
    blend: BlendMode,
    /// Whether the sum with what is under it stays below one at every coverage, as that of the second half of a
    /// layer with a native view does ([`GroupHalf`](crate::record::compositor::GroupHalf)): the blender may add it then.
    never_clamps: bool,
    /// Whether the alpha of what it shows is the part of each pixel a shape covers, tinted by one colour. Where
    /// the mode does not fold it into the source, it chooses between what is there and the mixture, as the
    /// coverage of a clip does.
    is_coverage: bool,
    clip: Option<&'a GroupClip>,
}

impl<'a> ContentBlend<'a> {
    const fn by(blend: BlendMode, clip: Option<&'a GroupClip>) -> Self {
        Self {
            blend,
            never_clamps: false,
            is_coverage: false,
            clip,
        }
    }
}

impl PlacedQuad {
    /// The quad that shows its part of `texture`.
    fn showing(&self, texture: ExternalSource) -> Quad<'_> {
        Quad {
            texture,
            output: self.output,
            blend: self.blend,
            reads_beneath: self.reads_beneath,
            is_coverage: self.is_coverage,
            coloring: self.coloring.clone(),
            clip: self.clip.as_ref().map(|(slot, chain)| (*slot, chain)),
            lens: None,
            between: self.between,
            scissor: (self.between).and_then(|_| PixelBox::of(self.output).scissor()),
        }
    }

    /// The quad over `bounds` of a content mixed and cut as `over` says, cut to the pixels of `on`: none where it
    /// writes no pixel. `None` where the clip has no finite bounds, which replay reports.
    fn of(
        bounds: Rect<f64>,
        over: ContentBlend<'_>,
        coloring: ImageColoring<QuadFilter>,
        on: Onto,
    ) -> Option<PlacedQuads> {
        let ContentBlend {
            blend,
            never_clamps,
            is_coverage,
            clip,
        } = over;
        let chain = clip.map(|clip| &clip.chain);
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
        let cut = chain.and_then(|chain| cut_by(chain, output));
        let is_cut_smoothly = cut.is_some_and(|(_, chain)| chain.has_antialias());
        let is_coverage = is_coverage && coverage_must_not_fold(blend);
        let reads_beneath = is_coverage
            || !on.sources.draws_in_place(blend)
            || (is_cut_smoothly && !never_clamps && on.sources.needs_portable(blend));
        assert!(
            !reads_beneath || coloring.filter.is_none(),
            "BUG: a content has a colour filter or a mode of its own"
        );
        Some(PlacedQuads::from_iter([Self {
            output,
            blend,
            reads_beneath,
            is_coverage,
            coloring,
            clip: cut.map(|(slot, chain)| (slot, chain.clone())),
            between: None,
        }]))
    }
}

/// The one shape of `chain` that cuts a quad over `output`, or none where only a mask can, and the chain; `None` where
/// a scissor is all that cuts it.
fn cut_by(chain: &ClipChain, output: Rect<f64>) -> Option<(Option<ClipSlot>, &ClipChain)> {
    let (form, slot) = chain.cut_over(output);
    matches!(form, ClipForm::Slot | ClipForm::Mask).then_some((slot, chain))
}

/// A quad over a texture made in the frame, read texel by texel but where it lies between the pixels.
struct Quad<'a> {
    texture: ExternalSource,
    output: Rect<f64>,
    blend: BlendMode,
    reads_beneath: bool,
    /// [`ContentBlend::is_coverage`].
    is_coverage: bool,
    /// What becomes of the texels it shows.
    coloring: ImageColoring<QuadFilter>,
    /// As [`PlacedQuad::clip`].
    clip: Option<(Option<ClipSlot>, &'a ClipChain)>,
    lens: Option<&'a PaneLens>,
    /// As [`PlacedQuad::between`].
    between: Option<ImageQuad>,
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
                let quad = placed.showing(ExternalSource::Content(*content, placed.output));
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
            TexelRead::WHOLE.mixed_with_a_copy(quad.blend, quad.is_coverage)
        } else {
            TexelRead::WHOLE.blended(quad.blend)
        };
        let (read, tint) = (read.of_alpha(quad.coloring.alpha_only), quad.coloring.tint);
        let mut instance = match quad.between {
            Some(between) => between.showing([0.0, 0.0, 1.0, 1.0], tint, read),
            // Replay knows the texels once the texture is made.
            None => TextureInstance::new(quad.output, [0.0; 4], tint).with_read(read),
        }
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
