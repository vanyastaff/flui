//! Ordered backdrop reads belong to the current attachment, including nested groups.
//!
//! A backdrop filter runs any image filter chain a layer filter runs, over one
//! copy of the backdrop (ADR-0468): the chain is lowered to device passes at
//! record, and its reads and frames are planned in [`backdrop_plan`](crate::record::backdrop_plan) at lowering and
//! replay against the attachment's live backing.
use flui_foundation::geometry::Rect;
use flui_painting::paint::{BlendMode, ImageFilter};
use smallvec::SmallVec;

use super::FramePainter;
use crate::{
    error::{Error, Result},
    record::clip_chain::ClipOp,
    record::clip_geometry::{ValidatedAffine, ValidatedClip},
    record::command_ir::{BackdropOp, DrawItem, ImageFilterPass, RecordError},
    record::filter_chain,
};

impl FramePainter {
    /// Record a backdrop read at this position, before recording its children.
    pub(crate) fn record_backdrop_filter(
        &mut self,
        bounds: Rect<f64>,
        filter: &ImageFilter,
        blend: BlendMode,
        group: Option<&flui_layer::BackdropGroupKey>,
    ) -> Result<()> {
        self.current_segment.recording_result()?;
        let result = self.record_backdrop_filter_impl(bounds, filter, blend, group);
        if let Err(error) = &result {
            // Recorded where it is raised, as every recording error is: the
            // frame's latch takes a limit, and inside the entry's scope a
            // refusal of the backdrop's own goes to the scope's fault slot
            // and never to the latch (ADR-0463 §1).
            let fault = match error {
                Error::InvalidGeometry(error) => Some(RecordError::Geometry(error.clone())),
                Error::UnsupportedBackdropFilter { reason } => Some(RecordError::Backdrop(reason)),
                Error::PreparedResourceLimit {
                    resource,
                    requested,
                    limit,
                } => Some(RecordError::Limit {
                    resource,
                    requested: *requested,
                    limit: *limit,
                }),
                _ => None,
            };
            if let Some(fault) = fault {
                self.current_segment.budget.record_error(fault);
            }
        }
        result
    }

    fn record_backdrop_filter_impl(
        &mut self,
        bounds: Rect<f64>,
        filter: &ImageFilter,
        blend: BlendMode,
        group: Option<&flui_layer::BackdropGroupKey>,
    ) -> Result<()> {
        let matrix = self.current_transform_matrix().m;
        let affine = ValidatedAffine::try_new(glam::DMat4::from_cols_array(&matrix))?;
        let bounds = self.state.fit_rect_bounds(bounds);
        let shape = ValidatedClip::rect(bounds)?;
        let Some(output_bounds) = affine.map_bounds(bounds)? else {
            return Ok(());
        };
        let domain = self
            .filter_desired_output()
            .unwrap_or_else(|_| self.viewport_bounds());
        if output_bounds.is_empty() || !output_bounds.intersects(&domain) {
            return Ok(());
        }
        if !matches!(
            self.surface_format,
            wgpu::TextureFormat::Rgba8Unorm
                | wgpu::TextureFormat::Bgra8Unorm
                | wgpu::TextureFormat::Rgba16Float
        ) {
            return Err(Error::UnsupportedBackdropFilter {
                reason: "a backdrop filter requires RGBA8/BGRA8 Unorm or Rgba16Float",
            });
        }
        // A backdrop's lengths are its layer's, so they map to the device
        // through the transform's linear part (ADR-0468 §1). The rect each
        // step reads is planned at lowering and replay, against the backing.
        let lengths = glam::DMat2::from_cols_array(&[matrix[0], matrix[1], matrix[4], matrix[5]]);
        let mut steps: SmallVec<[ImageFilterPass; 1]> = SmallVec::new();
        filter_chain::lower(filter, lengths, &matrix, &mut steps)
            .map_err(filter_chain::Refusal::into_backdrop_error)?;
        for step in &steps {
            step.support_radius()?;
        }
        let layer_clip_bounds = self.compositor.composite_clip_bounds()?;
        let mut clip = self.captured_group_clip();
        clip.chain = match clip.chain.append_pooled(
            shape,
            affine,
            ClipOp::Intersect,
            true,
            &mut self.current_segment.budget,
            self.state.clip_pool_mut(),
        ) {
            Ok(clips) => clips,
            Err(error) => {
                self.current_segment.budget.record_error(error);
                return self.current_segment.recording_result();
            }
        };
        if !self
            .current_segment
            .budget
            .charge(std::mem::size_of::<BackdropOp>(), 1)
        {
            return self.current_segment.recording_result();
        }
        // Reserve the ordering slot before sealing/mutating the draw stream.
        if self.draw_order.try_reserve(2).is_err() {
            self.current_segment
                .budget
                .release(std::mem::size_of::<BackdropOp>(), 1);
            return Err(Error::PreparedResourceLimit {
                resource: "backdrop ordering allocation",
                requested: usize::MAX,
                limit: 128 * 1024 * 1024,
            });
        }
        let op = BackdropOp {
            attachment_to_root: self.current_segment.attachment_to_root,
            clip,
            scissor: self.state.current_scissor(),
            output_bounds,
            layer_clip_bounds,
            chain: steps,
            blend,
            group: group.cloned(),
            region_pass: self.region_pass,
            stage: None,
        };
        self.finish_current_segment();
        self.draw_order.push(DrawItem::Backdrop(op));
        Ok(())
    }
}
