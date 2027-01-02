//! What shows of an image filter, and the operation its layer is recorded as.

use flui_foundation::geometry::Rect;

use super::{
    FramePainter,
    bounds::{
        ContentBounds, backdrop_reads, layer_content_bounds, layer_geometric_bounds,
        undamaged_geometric_bounds,
    },
    filter_demand::FilterDemand,
    filter_plan::{FilterPlan, FrameLimits, LayerReads, NoFilterReason},
};
use crate::{
    error::GeometryError,
    record::command_ir::{
        DrawItem, DrawSegment, FilterOp, GroupClip, ImageFilterPass, ImageFilterSpec, RecordError,
    },
};

/// Cuts `desired` by the root-space bounds of `clip`, expanding by one pixel
/// when any link of `clip` is antialiased.
pub(super) fn intersect_composite_clip(
    desired: Rect<f64>,
    clip: &GroupClip,
) -> Result<Rect<f64>, RecordError> {
    match clip.chain.root_bounds() {
        Ok(Some(bounds)) => {
            let bounds = if clip.chain.has_antialias() {
                bounds.expand(1.0)
            } else {
                bounds
            };
            Ok(desired.intersect(&bounds).unwrap_or(Rect::ZERO))
        }
        Ok(None) => Ok(desired),
        Err(crate::Error::InvalidGeometry(error)) => Err(RecordError::Geometry(error)),
        Err(_) => Err(RecordError::Geometry(GeometryError::Unrepresentable {
            context: "filter output clip",
        })),
    }
}

impl FramePainter {
    /// Refuse a layer filter that cannot be recorded: inside an open
    /// [`super::ChunkScope`] its layer is left out, outside one the frame
    /// fails (ADR-0463 §2).
    pub(crate) fn reject_image_filter(&mut self, error: RecordError) {
        self.current_segment.budget.record_error(error);
    }

    /// What can show of a nested effect's output: [`Self::nested_demand`], or nothing.
    pub(super) fn filter_desired_output(&self) -> Result<Rect<f64>, RecordError> {
        Ok(self
            .nested_demand()?
            .map_or(Rect::ZERO, |demand| demand.shown))
    }

    /// Where the transforms alone put the whole viewport in the innermost open layer: what may be
    /// asked of it whatever clips and damage leave, so what is sized by it is the same in a partial
    /// frame as in a full one. Nothing where nothing can show.
    pub(super) fn whole_demand(&self) -> Result<Rect<f64>, RecordError> {
        Ok(self
            .nested_demand()?
            .map_or(Rect::ZERO, FilterDemand::whole))
    }

    /// Bound a nested effect's desired output by all enclosing layers' regions,
    /// composite clips and filter preimages, from outermost to innermost: each
    /// layer cuts what can show to its own region and clip, then an image
    /// filter maps that output demand backwards through its passes. `None`
    /// where nothing can show.
    fn nested_demand(&self) -> Result<Option<FilterDemand>, RecordError> {
        let viewport = self.viewport_bounds();
        let mut demand = FilterDemand::of_viewport(viewport);
        for layer in self.compositor.layers() {
            let mut region = demand.shown;
            if let Some([x, y, w, h]) = layer.bounds {
                let layer_rect = Rect::from_ltrb(
                    f64::from(x),
                    f64::from(y),
                    f64::from(x + w),
                    f64::from(y + h),
                );
                region = region.intersect(&layer_rect).unwrap_or(Rect::ZERO);
            }
            if let Some(clip) = &layer.composite_clip {
                region = intersect_composite_clip(region, clip)?;
            }
            let Some(within) = demand.within(region) else {
                return Ok(None);
            };
            demand = within;
            if let Some(filter) = &layer.image_filter {
                demand = filter
                    .with_passes(|passes| {
                        passes.iter().rev().try_fold(demand, |demand, pass| {
                            let base = if pass.tiles_its_input() {
                                demand.with(viewport)
                            } else {
                                demand
                            };
                            base.before(pass)
                        })
                    })
                    .map_err(RecordError::Geometry)?;
                if demand.shown.is_empty() {
                    return Ok(None);
                }
            }
        }
        Ok(Some(demand))
    }

    /// Draw what the layer `input` and `items` hold through `spec`, or give both back to the pool
    /// where nothing of it shows or the frame cannot record it. Answers whether it draws.
    pub(super) fn queue_image_filter(
        &mut self,
        spec: ImageFilterSpec,
        input: Box<DrawSegment>,
        items: Vec<DrawItem>,
        composite_clip: Option<GroupClip>,
    ) -> bool {
        let passes = spec.into_passes();
        let plan = match self.image_filter_plan(&passes, &input, &items, composite_clip.as_ref()) {
            Ok(plan) => plan,
            Err(no_filter_reason) => {
                if let NoFilterReason::Refused(error) = no_filter_reason {
                    self.current_segment.budget.record_error(error);
                }
                self.segment_pool.recycle_draw_items(items);
                self.segment_pool.park_segment(input);
                return false;
            }
        };
        let content_bounds = match undamaged_geometric_bounds(&input, &items) {
            ContentBounds::Bounded(bounds) => bounds,
            ContentBounds::Empty | ContentBounds::Unbounded => self.viewport_bounds(),
        };
        self.note_composited_layer_bounds(plan.output_support);
        self.recording()
            .target
            .push_apart(DrawItem::Filter(Box::new(FilterOp {
                composite_clip,
                input: input.seal_boxed(),
                items,
                passes,
                pass_frames: plan.pass_frames,
                input_support: plan.input_support,
                source_support: plan.source,
                content_bounds,
                required_input_bounds: plan.required,
                output_support: plan.output_support,
                fb_origin: plan.input.origin,
                fb_dim: plan.input.dim,
                shown_as: None,
                picture: None,
                shared: None,
                stage: None,
            })));
        true
    }

    /// The plan of `passes` over a layer of `input` and `items`, cut to `composite_clip`.
    fn image_filter_plan(
        &self,
        passes: &[ImageFilterPass],
        input: &DrawSegment,
        items: &[DrawItem],
        composite_clip: Option<&GroupClip>,
    ) -> Result<FilterPlan, NoFilterReason> {
        let mut demand = self.nested_demand()?.ok_or(NoFilterReason::Unseen)?;
        if let Some(clip) = composite_clip {
            let region = intersect_composite_clip(demand.shown, clip)?;
            demand = demand.within(region).ok_or(NoFilterReason::Unseen)?;
        }
        let content = if passes.iter().any(ImageFilterPass::tiles_its_input) {
            layer_geometric_bounds(input, items)
        } else {
            layer_content_bounds(input, items)
        };
        let layer = LayerReads {
            content,
            backdrops: backdrop_reads(items),
        };
        let limits = FrameLimits {
            viewport: self.viewport_bounds(),
            texture: self.device.limits().max_texture_dimension_2d,
        };
        FilterPlan::of(passes, demand, layer, limits)
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use flui_foundation::geometry::Point;
    use flui_painting::{
        paint::{Paint, TileMode},
        styling::Color,
    };

    use crate::{
        painter::FramePainter,
        record::command_ir::{DrawItem, ImageFilterSpec},
    };

    fn filter_fb_dim_for_rotated_primitive(angle_rad: f32, draw_arc: bool) -> (u32, u32) {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let mut painter = FramePainter::with_shared_device(
            device,
            queue,
            wgpu::TextureFormat::Rgba8Unorm,
            (512, 512),
        );
        painter.begin_frame().expect("begin_frame");
        painter.save_layer_with_image_filter(ImageFilterSpec::Blur {
            sigma_x: 4.0,
            sigma_y: 4.0,
            correlation: 0.0,
            tile_mode: TileMode::Decal,
        });
        painter.save();
        painter.translate(flui_foundation::geometry::Offset::new(256.0, 256.0));
        painter.rotate(angle_rad);
        if draw_arc {
            painter.draw_arc(
                flui_foundation::geometry::Rect::from_xywh(-60.0, -60.0, 120.0, 120.0),
                0.0,
                std::f32::consts::PI,
                true,
                &Paint::fill(Color::WHITE),
            );
        } else {
            painter.draw_circle(Point::ZERO, 60.0, &Paint::fill(Color::WHITE));
        }
        painter.restore();
        painter.restore_layer();

        painter
            .draw_order
            .iter()
            .find_map(|item| match item {
                DrawItem::Filter(op) => Some(op.fb_dim),
                _ => None,
            })
            .expect("queued FilterOp")
    }

    #[test]
    fn rotated_blurred_circle_matches_unrotated_filter_framebuffer_size() {
        let unrotated_circle = filter_fb_dim_for_rotated_primitive(0.0, false);
        let rotated_circle =
            filter_fb_dim_for_rotated_primitive(std::f32::consts::FRAC_PI_4, false);
        assert_eq!(
            rotated_circle, unrotated_circle,
            "a rotation-invariant circle must not bloat its filter framebuffer under 45-degree CTM"
        );

        let unrotated_arc = filter_fb_dim_for_rotated_primitive(0.0, true);
        let rotated_arc = filter_fb_dim_for_rotated_primitive(std::f32::consts::FRAC_PI_4, true);
        assert_eq!(
            rotated_arc, unrotated_arc,
            "an arc's bounding circle is rotation-invariant and must not bloat its filter framebuffer"
        );
    }
}
