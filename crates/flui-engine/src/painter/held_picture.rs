//! A picture drawn once and shown in parts, each where it stands among the draws around it: a plane of a
//! 3D space that shows before another plane and after it (ADR-0591 §4).

use flui_foundation::geometry::Rect;
use flui_layer::{GroupComposite, Layer};

use super::{FramePainter, image_filter::intersect_composite_clip, layer::LayerFilters};
use crate::record::{
    command_ir::{DrawItem, FilterOp, LayerFilterChain, PictureId, PicturePart},
    plane_map::PlaneMap,
};

/// A picture between [`FramePainter::end_picture`], which made it, and [`FramePainter::forget_picture`].
pub(crate) struct HeldPicture {
    id: PictureId,
    /// What draws it, until the first part that shows takes it along.
    op: Option<Box<FilterOp>>,
    /// The pixels it can show on.
    output: Rect<f64>,
    /// [`FilterOp::content_bounds`].
    content: Rect<f64>,
}

impl FramePainter {
    /// Whether the subtree of `layer` is a picture of its own, drawn under no clip of what is around it: a
    /// plane seen through a camera.
    pub(crate) fn makes_a_picture(&self, layer: &Layer) -> bool {
        let Layer::Transform(layer) = layer else {
            return false;
        };
        let (matrix, _) = layer.sample(self.track_time());
        matches!(PlaneMap::of(&matrix), PlaneMap::Projective(_))
    }

    /// Records what follows, one layer that [`Self::makes_a_picture`], as a picture until [`Self::end_picture`]. No more
    /// than `shown` of it, in the space around it, is asked for, where that is given.
    pub(crate) fn begin_picture(&mut self, shown: Option<Rect<f64>>) {
        let region = self.composite_region(shown);
        let filters = LayerFilters::Color(LayerFilterChain::new());
        let whole = GroupComposite::IDENTITY.isolated();
        self.save_layer_impl(Some(region), whole, filters, None);
    }

    /// Ends the picture [`Self::begin_picture`] began, and answers it; `None` where nothing of it can show.
    pub(crate) fn end_picture(&mut self) -> Option<HeldPicture> {
        if !self.count_restore() {
            return None;
        }
        let (parent, _) = self
            .compositor
            .pop_layer(true)
            .expect("BUG: a counted restore has a layer open");
        self.state.end_clip_group();
        let content = self.return_to(parent);
        let (op, last) = match content.into_only_filter() {
            Ok(recorded) => recorded,
            Err(nothing) => {
                // What was refused is reported by the segment around it.
                let budget = nothing.budget().clone();
                self.current_segment.budget.adopt_error_from(&budget);
                self.discard(nothing);
                return None;
            }
        };
        self.current_segment
            .budget
            .set_charges(last.budget.charges());
        self.park_unused(last);
        self.pictures += 1;
        Some(HeldPicture {
            id: PictureId(self.pictures),
            output: op.output_support,
            content: op.content_bounds,
            op: Some(op),
        })
    }

    /// Shows what the clips in force leave of `picture`, over what is drawn so far.
    pub(crate) fn show_picture(&mut self, picture: &mut HeldPicture) {
        let clip = self.composite_clip(None);
        let clip = self.cut_by_the_scissor(clip, self.state.current_scissor());
        let shown = match &clip {
            Some(clip) => intersect_composite_clip(picture.output, clip),
            None => Ok(picture.output),
        };
        match shown {
            Ok(shown) if shown.is_empty() => return,
            Ok(_) => {}
            Err(error) => {
                self.current_segment.budget.record_error(error);
                return;
            }
        }
        let item = if let Some(mut op) = picture.op.take() {
            op.composite_clip = clip;
            op.picture = Some(picture.id);
            DrawItem::Filter(op)
        } else {
            DrawItem::PicturePart(PicturePart {
                of: picture.id,
                clip,
                output: picture.output,
                content: picture.content,
            })
        };
        self.recording().target.push_apart(item);
    }

    /// Gives back what draws `picture` where no part of it showed.
    pub(crate) fn forget_picture(&mut self, picture: HeldPicture) {
        let undrawn = picture.op.map(DrawItem::Filter);
        self.segment_pool.recycle_draw_items(undrawn);
    }
}
