//! Ordered backdrop reads belong to the current attachment, including nested groups.
//!
//! A backdrop filter runs any image filter chain a layer filter runs, over one
//! copy of the backdrop (ADR-0468): the chain is lowered to device passes at
//! record, and its reads and frames are planned in [`backdrop_plan`](crate::record::backdrop_plan) at lowering
//! against the attachment's live backing.
use flui_foundation::geometry::Rect;
use flui_painting::paint::{BlendMode, GlassLens, ImageFilter};
use smallvec::SmallVec;

use super::FramePainter;
use crate::{
    error::{Error, Result},
    pixel_space::AttachmentOrigin,
    record::backdrop_plan::{Attachment, Geometry, Plan},
    record::clip_chain::{ClipLinks, ClipOp},
    record::clip_geometry::{ValidatedAffine, ValidatedClip},
    record::command_ir::{BackdropOp, DrawItem, ImageFilterPass, RecordError},
    record::filter_chain::{self, DrawnKernels},
    record::image_source::ImageColoring,
    record::ink::PixelBox,
    record::lens::{self, PaneLens},
};

/// How many panes a later one in no group looks back over.
pub(super) const MOST_PANES: usize = 32;

impl FramePainter {
    /// Record a backdrop read at this position, before recording its children.
    /// Answers how its kernels are drawn, `None` for one that shows nothing
    /// on the target.
    pub(crate) fn record_backdrop_filter(
        &mut self,
        bounds: Rect<f64>,
        filter: &ImageFilter,
        blend: BlendMode,
        group: Option<&flui_layer::BackdropGroupKey>,
        glass: Option<&GlassLens>,
    ) -> Result<Option<DrawnKernels>> {
        self.current_segment.recording_result()?;
        let result = self.record_backdrop_filter_impl(bounds, filter, blend, group, glass);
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
        glass: Option<&GlassLens>,
    ) -> Result<Option<DrawnKernels>> {
        let matrix = self.current_transform_matrix().m;
        let transform = glam::DMat4::from_cols_array(&matrix);
        let affine = ValidatedAffine::try_new(transform)?;
        let bounds = self.state.fit_rect_bounds(bounds);
        let shape = match glass {
            Some(glass) => lens::clip_of(glass, bounds)?,
            None => ValidatedClip::rect(bounds)?,
        };
        let lens = glass.and_then(|glass| PaneLens::over(glass, bounds, &transform));
        let Some(output_bounds) = affine.map_bounds(bounds)? else {
            return Ok(None);
        };
        let domain = self
            .filter_desired_output()
            .unwrap_or_else(|_| self.viewport_bounds());
        if output_bounds.is_empty() || !output_bounds.intersects(&domain) {
            return Ok(None);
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
        // The rect each step reads is planned at lowering, against
        // the backing.
        let mut steps: SmallVec<[ImageFilterPass; 1]> = SmallVec::new();
        let kernels = filter_chain::lower(filter, &matrix, &mut steps)
            .map_err(filter_chain::Refusal::into_backdrop_error)?;
        for step in &steps {
            step.support_radius()?;
        }
        let coloring = (glass.is_none() && blend == BlendMode::SrcOver)
            .then(|| {
                let past_one = crate::shaders::is_extended_range(self.surface_format);
                ImageColoring::take_matrices_of_a_pane(&mut steps, past_one)
            })
            .flatten()
            .map(Box::new);
        let layer_clip_bounds = self
            .compositor
            .composite_clip_bounds(self.viewport_bounds())?;
        let mut clip = self.captured_group_clip();
        clip.chain = match clip.chain.append_pooled(
            shape,
            affine,
            ClipOp::Intersect,
            glass.is_none(),
            &mut self.current_segment.budget,
            ClipLinks {
                pool: self.state.clip_pool_mut(),
                moves: false,
            },
        ) {
            Ok(clips) => clips,
            Err(error) => {
                self.current_segment.budget.record_error(error);
                return self.current_segment.recording_result().map(|()| None);
            }
        };
        if !self
            .current_segment
            .budget
            .charge(std::mem::size_of::<BackdropOp>(), 1)
        {
            return self.current_segment.recording_result().map(|()| None);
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
        let mut op = BackdropOp {
            clip,
            scissor: self.state.current_scissor(),
            output_bounds,
            layer_clip_bounds,
            chain: steps,
            coloring,
            blend: if glass.is_some() {
                BlendMode::SrcOver
            } else {
                blend
            },
            lens,
            group: group.cloned(),
            is_group_given: group.is_some(),
            region_pass: self.region_pass,
            ends_a_rect: false,
            read: None,
            stage: None,
        };
        self.join_an_earlier_pane(&mut op, domain);
        if self.may_stand_under_the_open_segment(&op, domain) {
            self.draw_order.push(DrawItem::Backdrop(op));
        } else {
            self.recording().target.push_apart(DrawItem::Backdrop(op));
        }
        Ok(Some(kernels))
    }

    /// Whether `op`, of which `domain` can show, may be drawn before the open segment, which then goes
    /// on past it: `op` reads what stood under an earlier pane of its group and writes no pixel the
    /// segment draws.
    fn may_stand_under_the_open_segment(&mut self, op: &BackdropOp, domain: Rect<f64>) -> bool {
        let captures =
            |earlier: &BackdropOp| op.is_in_the_group_of(earlier) && earlier.captures_in(domain);
        let is_led = self.replay_resources.frame_graph().joins_composites()
            && op.group.is_some()
            && (self.draw_order.iter().rev())
                .any(|item| matches!(item, DrawItem::Backdrop(earlier) if captures(earlier)));
        if !is_led {
            return false;
        }
        self.current_segment.is_empty()
            || op.written().is_none_or(|written| {
                let pane = PixelBox::of(written).rounded_out();
                self.current_segment.is_apart_from(pane)
            })
    }

    /// Has `op`, a pane in no group, read what stood under an earlier one, where that is what it finds on
    /// the target: nothing drawn since touches a pixel it reads. The two are then a group, whose backdrop
    /// is copied once, and the open segment may go on past `op`.
    ///
    /// Not under an image filter: a layer it filters may reach past the target, and what is drawn out there
    /// would have to be compared too.
    fn join_an_earlier_pane(&mut self, op: &mut BackdropOp, domain: Rect<f64>) {
        if op.group.is_some()
            || !matches!(self.draw_order.last(), Some(DrawItem::Backdrop(_)))
            || (self.compositor.layers().iter()).any(|layer| layer.image_filter.is_some())
            || !self.replay_resources.frame_graph().joins_composites()
        {
            return;
        }
        let Some(read) = self.read_by(op) else {
            return;
        };
        let meets = |pane: &BackdropOp| {
            (pane.written()).is_some_and(|written| PixelBox::of(written).rounded_out().meets(read))
        };
        let since = (self.draw_order.iter().rev())
            .take(MOST_PANES)
            .take_while(|item| {
                matches!(item, DrawItem::Backdrop(pane)
                    if pane.region_pass == op.region_pass && !pane.ends_a_rect && !meets(pane))
            })
            .count();
        let first = self.draw_order.len() - since;
        // A layer that turns out to composite nothing puts its items after those of the list around it.
        let is_in_a_layer = self.compositor.depth() > 0;
        let leader = (first..self.draw_order.len()).rev().find(|&at| {
            let captures = |item: &DrawItem, of: &BackdropOp| {
                matches!(item, DrawItem::Backdrop(pane)
                    if pane.is_in_the_group_of(of) && pane.captures_in(domain))
            };
            let DrawItem::Backdrop(pane) = &self.draw_order[at] else {
                return false;
            };
            pane.captures_in(domain)
                && !(is_in_a_layer && pane.is_group_given)
                && (pane.group.is_none()
                    || !(self.draw_order[..at].iter().rev()).any(|item| captures(item, pane)))
        });
        let Some(leader) = leader else {
            return;
        };
        if !self.current_segment.is_empty() && !self.current_segment.is_apart_from(read) {
            return;
        }
        if let DrawItem::Backdrop(leader) = &mut self.draw_order[leader] {
            op.group = Some(leader.group.get_or_insert_default().clone());
        }
    }

    /// The pixels `op`, which is under no image filter, reads of the target, or more: a layer it is in may
    /// be cut to fewer.
    pub(super) fn read_by(&self, op: &BackdropOp) -> Option<PixelBox> {
        let target = Attachment {
            origin: AttachmentOrigin::ROOT,
            size: self.size,
            backing: Some(self.size),
            max_extent: self.device.limits().max_texture_dimension_2d,
        };
        let Ok(Plan::Planned(Geometry {
            draw: Some(draw), ..
        })) = Geometry::plan(op, target)
        else {
            return None;
        };
        Some(PixelBox::of(draw.copy.bounds().union(&draw.output)))
    }
}
