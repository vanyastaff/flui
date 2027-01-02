//! A transform as the plane under it is mapped (ADR-0437).
//!
//! An affine map of the plane (a planar matrix, or one whose depth terms only
//! move points off the plane) concatenates onto the transform in force. A
//! transform layer with a perspective row records its subtree into an
//! image-filter group, drawn under the transform outside the layer, and the
//! group composites through a [`ImageFilterPass::Projective`] pass: each output
//! pixel shows the mean of the input the inverse projection sends it to, divided by
//! its camera depth, and nothing at or behind the camera plane. A canvas
//! refuses an op recorded under a matrix with a perspective row (ADR-0465 §2),
//! so no command of a display list carries one.

use flui_foundation::geometry::{Matrix4, Point, Rect};
use flui_layer::TransformMotion;
use glam::{DMat3, DVec2};

use super::FramePainter;
use crate::{
    filters::resample::{Homography, ResampleFilter},
    record::{
        clip_geometry::ValidatedAffine,
        command_ir::{ImageFilterPass, ImageFilterSpec, ProjectivePass},
        plane_map::PlaneMap,
    },
};

/// The most a projective layer's subtree is supersampled: the factor its input
/// is drawn at over the transform outside the layer, chosen from the largest
/// magnification the projection shows. Past it the near edge of a card turned
/// steeply toward the camera is upsampled bilinearly.
pub(crate) const MAX_SUPERSAMPLE: f64 = 2.0;

/// The scales the input is drawn at lie this far apart, so that a card in a turn keeps the sizes
/// of its text, and what is kept of its paths and shadows, over many frames.
const SUPERSAMPLE_STEP: f64 = 0.0625;

/// The part of a step a magnification goes over without the next one: less than two pixels in a
/// hundred, which the filter reads between texels as it does past the largest.
const STEP_SLACK: f64 = 0.25;

/// The scale the input of a layer is drawn at whose content shows magnified by `magnification`.
fn input_scale(magnification: f64) -> f64 {
    let steps = ((magnification - 1.0) / SUPERSAMPLE_STEP - STEP_SLACK).ceil();
    (1.0 + steps * SUPERSAMPLE_STEP).clamp(1.0, MAX_SUPERSAMPLE)
}

/// What opening a transform layer did, which closing it undoes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TransformScope {
    /// A save, closed by a restore.
    Saved,
    /// A save and an image-filter group, closed by the group's restore and
    /// then the restore.
    Projected,
}

/// A matrix that maps the plane onto a point: what draws under it is empty.
fn collapse() -> Matrix4 {
    Matrix4::scaling(0.0, 0.0, 1.0)
}

/// The 3x3 homogeneous form of a planar 4x4 matrix.
fn planar(matrix: glam::DMat4) -> DMat3 {
    let m = matrix.to_cols_array();
    DMat3::from_cols(
        glam::DVec3::new(m[0], m[1], 0.0),
        glam::DVec3::new(m[4], m[5], 0.0),
        glam::DVec3::new(m[12], m[13], 1.0),
    )
}

/// The planar 4x4 matrix of an affine 3x3 one.
fn spatial(matrix: DMat3) -> Matrix4 {
    let [x_x, x_y, _, y_x, y_y, _, t_x, t_y, _] = matrix.to_cols_array();
    Matrix4 {
        m: [
            x_x, x_y, 0.0, 0.0, y_x, y_y, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, t_x, t_y, 0.0, 1.0,
        ],
    }
}

impl FramePainter {
    /// Concatenate a command's matrix at rest onto the current transform, as
    /// `Canvas::transform` states it: the plane's affine map, so skew and a
    /// turn about X or Y without a camera are kept and a non-finite result is
    /// refused through the frame recording error.
    ///
    /// A command's matrix never has a perspective row: the canvas, the only
    /// recorder of a display list, refuses every op under one and records its
    /// replacements under the identity (ADR-0465 §2), and a subtree drawn
    /// under a camera is a `Transform3d` layer ([`Self::open_transform_layer`]).
    /// A matrix that has one here is a recording defect: a debug build stops
    /// on it, and a release build goes on through [`Self::concat_command`].
    pub(crate) fn transform(&mut self, matrix: &Matrix4) {
        debug_assert!(
            !matrix.has_perspective_row(),
            "BUG: a command matrix has a perspective row, which the canvas refuses at record (ADR-0465 §2)"
        );
        self.concat_command(matrix);
    }

    /// What [`Self::transform`] does past its debug check: concatenate the
    /// plane's affine map, or, for a matrix with a perspective row, collapse
    /// the transform, so the draws under it are empty and the rest of the
    /// frame records.
    pub(super) fn concat_command(&mut self, matrix: &Matrix4) {
        match PlaneMap::of(matrix) {
            PlaneMap::Affine(planar) => self.state.concat(&planar, TransformMotion::AtRest),
            PlaneMap::Projective(_) => self.state.concat(&collapse(), TransformMotion::AtRest),
        }
        self.validate_current_transform();
    }

    /// Open what a transform layer's matrix asks for, with the motion it
    /// states (ADR-0425 §3), and answer what [`Self::close_transform_layer`]
    /// closes.
    pub(crate) fn open_transform_layer(
        &mut self,
        layer: &flui_layer::TransformLayer,
    ) -> TransformScope {
        self.save();
        // The matrix and the motion the layer shows at this frame's tick: a tracked layer's
        // sample, any other layer's own (ADR-0439 §2).
        let (matrix, motion) = layer.sample(self.track_time());
        match PlaneMap::of(&matrix) {
            PlaneMap::Affine(planar) => {
                self.state.concat(&planar, motion);
                self.validate_current_transform();
                TransformScope::Saved
            }
            PlaneMap::Projective(plane) => self.open_projection(plane, layer.extent()),
        }
    }

    /// Close what [`Self::open_transform_layer`] opened.
    pub(crate) fn close_transform_layer(&mut self, scope: TransformScope) {
        if scope == TransformScope::Projected {
            self.restore_layer();
        }
        self.restore();
    }

    /// Open the image-filter group a layer whose plane map `plane` has a
    /// perspective row lowers to, and draw its subtree under the transform
    /// outside the layer, supersampled and moved to about where the layer shows. `held` is the box
    /// of what the layer holds, where it states one.
    fn open_projection(&mut self, plane: DMat3, held: Option<Rect>) -> TransformScope {
        let ctm = glam::DMat4::from_cols_array(&self.state.current_transform_matrix().m);
        let parent = match ValidatedAffine::try_new(ctm) {
            Ok(parent) => parent,
            Err(error) => {
                self.current_segment
                    .budget
                    .record_error(crate::record::command_ir::RecordError::Geometry(error));
                return TransformScope::Saved;
            }
        };
        // Nothing under a singular transform draws, projected or not.
        if parent.is_empty() {
            return TransformScope::Saved;
        }
        let device = planar(parent.matrix());
        // From the subtree as the parent draws it to where the camera shows it.
        let Some(projection) = Homography::try_new(device * plane * device.inverse()) else {
            // The plane folds onto a line (a card seen edge on): nothing shows.
            self.state.concat(&collapse(), TransformMotion::AtRest);
            return TransformScope::Saved;
        };
        // Judged over all the window shows of the box the layer states, or of its plane without one.
        // A scale that followed the clip would redraw a damaged part of the layer at another one than
        // the pixels beside it; the box is of the layer, so a change of it damages the whole layer.
        let viewport = match self.whole_demand() {
            Ok(viewport) => viewport,
            Err(error) => {
                self.current_segment.budget.record_error(error);
                return TransformScope::Saved;
            }
        };
        // Half a filter frame of the device's texture limit at most, with room for the frame's grid
        // alignment.
        let half = f64::from(self.device.limits().max_texture_dimension_2d) / 2.0 - 8.0;
        // A box of which the window shows nothing says nothing of what shows past it.
        let boxed = held.and_then(|held| {
            let part = projection.shown_part(viewport, Some((device, held)))?;
            (!held.is_empty()).then_some((DVec2::new(held.left(), held.top()), part))
        });
        let shows = (boxed.map(|(_, part)| part)).or_else(|| projection.shown_part(viewport, None));
        let scale = input_scale(shows.map_or(1.0, |part| part.largest_scale));
        let pivot = device.transform_point2(boxed.map_or(DVec2::ZERO, |(corner, _)| corner));
        // The input lies about where the layer shows the corner of its box, or its origin without one, an
        // even number of pixels off where its parent draws that, so that the derivatives of a shader are
        // taken over the same quads of pixels. The inputs of cards that lie apart on the screen lie apart
        // too, though a matrix alone puts the cards there, and share a texture (`record::filter_sheet`):
        // the window is magnified by the scale, and by no less for the smaller ones, whose neighbours take
        // the step above.
        let spread = scale.max(1.0 + SUPERSAMPLE_STEP);
        let shown = (projection.map_to_output(pivot))
            .filter(|shown| {
                viewport
                    .inflate(half, half)
                    .contains(Point::new(shown.x, shown.y))
            })
            .map_or(pivot, |shown| shown * spread);
        let origin = pivot + 2.0 * ((shown - pivot) / 2.0).round();
        let supersample = DMat3::from_translation(origin)
            * DMat3::from_scale(DVec2::splat(scale))
            * DMat3::from_translation(-pivot);
        let Some(map) = Homography::try_new(projection.to_output() * supersample.inverse()) else {
            self.state.concat(&collapse(), TransformMotion::AtRest);
            return TransformScope::Saved;
        };
        // About the middle of what shows of the box, whose corner may lie far from it, or as near to the
        // middle as leaves the corner that shows largest where the texture does not hold all: what is
        // lost is far away then.
        let middle = boxed.map_or(origin, |(_, part)| {
            let placed = |point| supersample.transform_point2(point);
            let middle = part.bounds.center();
            let (middle, nearest) = (placed(DVec2::new(middle.x, middle.y)), placed(part.nearest));
            let reach = DVec2::splat(half - 8.0);
            middle.clamp(nearest - reach, nearest + reach)
        });
        let input_limit = Rect::from_ltrb(
            middle.x - half,
            middle.y - half,
            middle.x + half,
            middle.y + half,
        );
        self.save_layer_with_image_filter(ImageFilterSpec::Chain(smallvec::smallvec![
            ImageFilterPass::Projective(Box::new(ProjectivePass {
                map,
                filter: ResampleFilter::Mean,
                input_limit,
            }))
        ]));
        if scale > 1.0 || origin != pivot {
            // The subtree draws under `supersample · parent`, the parent's
            // transform followed by the scale and the move.
            self.state.concat(
                &spatial(device.inverse() * supersample * device),
                TransformMotion::AtRest,
            );
            self.validate_current_transform();
        }
        TransformScope::Projected
    }
}
