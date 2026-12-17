//! Bounds-growing image-filter demand propagation and epoch framebuffer
//! partitioning for [`FramePainter`].

use flui_foundation::geometry::Rect;
use flui_painting::paint::TileMode;
use smallvec::SmallVec;

use super::{FramePainter, bounds::segment_content_aabb};
use crate::{
    error::GeometryError,
    pixel_space::AttachmentOrigin,
    record::command_ir::{
        DrawItem, DrawSegment, FilterFrame, FilterOp, GroupClip, ImageFilterPass, ImageFilterSpec,
        RecordError,
    },
};

/// Signed root origin and admitted attachment dimensions.
type FilterFramebuffer = (AttachmentOrigin, (u32, u32));

/// Whether `pass` is a blur that tiles its input (`Repeat` or `Mirror`).
fn is_periodic_blur(pass: &ImageFilterPass) -> bool {
    matches!(
        pass,
        ImageFilterPass::Blur {
            tile_mode: TileMode::Repeat | TileMode::Mirror,
            ..
        }
    )
}

/// `ceiling` widened to hold `period` along each axis on which `demand`
/// leaves it.
fn hold_period(ceiling: Rect<f64>, demand: Rect<f64>, period: Rect<f64>) -> Rect<f64> {
    if period.is_empty() {
        return ceiling;
    }
    let (left, right) = if demand.left() < period.left() || demand.right() > period.right() {
        (
            ceiling.left().min(period.left()),
            ceiling.right().max(period.right()),
        )
    } else {
        (ceiling.left(), ceiling.right())
    };
    let (top, bottom) = if demand.top() < period.top() || demand.bottom() > period.bottom() {
        (
            ceiling.top().min(period.top()),
            ceiling.bottom().max(period.bottom()),
        )
    } else {
        (ceiling.top(), ceiling.bottom())
    };
    Rect::from_ltrb(left, top, right, bottom).expand_to_int()
}

impl FramePainter {
    /// Integer device-pixel frame, including required input outside the viewport.
    fn filter_fb_rect(
        &self,
        bounds: Rect<f64>,
        grid: f64,
    ) -> Result<FilterFramebuffer, RecordError> {
        let step = grid.max(2.0);
        let (right, bottom) = if grid > 2.0 {
            (
                (bounds.right() / step).ceil() * step,
                (bounds.bottom() / step).ceil() * step,
            )
        } else {
            (bounds.right().ceil(), bounds.bottom().ceil())
        };
        let edges = [
            (bounds.left() / step).floor() * step,
            (bounds.top() / step).floor() * step,
            right,
            bottom,
        ];
        if edges
            .iter()
            .any(|edge| !edge.is_finite() || edge.abs() > 16_777_216.0)
        {
            return Err(RecordError::Geometry(GeometryError::Unrepresentable {
                context: "filter framebuffer origin",
            }));
        }
        let width = (edges[2] - edges[0]).max(1.0);
        let height = (edges[3] - edges[1]).max(1.0);
        let limit = self.device.limits().max_texture_dimension_2d;
        if width > f64::from(limit) || height > f64::from(limit) {
            return Err(RecordError::Limit {
                resource: "filter texture dimension",
                requested: width.max(height) as usize,
                limit: limit as usize,
            });
        }
        Ok((
            AttachmentOrigin::new(edges[0] as i64, edges[1] as i64),
            (width as u32, height as u32),
        ))
    }

    /// Fail the frame for a layer filter that cannot be recorded.
    pub(crate) fn reject_image_filter(&mut self, error: RecordError) {
        self.current_segment.budget.record_error(error);
    }

    pub(crate) fn reject_image_filter_parameter(&mut self, error: GeometryError) {
        self.current_segment
            .budget
            .record_error(RecordError::Geometry(error));
    }

    /// Bound a nested effect's desired output by all enclosing filters' input
    /// demand: what the outermost reads to cover the viewport, then what the
    /// next one in reads to draw that, and so on inwards.
    pub(super) fn filter_desired_output(&self) -> Result<Rect<f64>, RecordError> {
        self.compositor
            .image_filters()
            .try_fold(self.viewport_bounds(), |desired, filter| {
                filter.required_input(desired)
            })
            .map_err(RecordError::Geometry)
    }

    pub(super) fn queue_image_filter(
        &mut self,
        spec: ImageFilterSpec,
        input: Box<DrawSegment>,
        items: Vec<DrawItem>,
        composite_clip: Option<GroupClip>,
    ) {
        let planned = (|| {
            let passes = spec.into_passes();
            let mut desired = self.filter_desired_output()?;
            if let Some(clip) = &composite_clip {
                match clip.chain.root_bounds() {
                    Ok(Some(bounds)) => {
                        let bounds = if clip.chain.has_antialias() {
                            bounds.expand(1.0)
                        } else {
                            bounds
                        };
                        desired = desired.intersect(&bounds).unwrap_or(Rect::ZERO);
                    }
                    Ok(None) => {}
                    Err(crate::Error::InvalidGeometry(error)) => {
                        return Err(RecordError::Geometry(error));
                    }
                    Err(_) => {
                        return Err(RecordError::Geometry(GeometryError::Unrepresentable {
                            context: "filter output clip",
                        }));
                    }
                }
            }
            if desired.is_empty() {
                return Ok(None);
            }
            let mut demands: SmallVec<[Rect<f64>; 5]> = SmallVec::new();
            demands.push(desired);
            for pass in passes.iter().rev() {
                let next = pass
                    .required_input(*demands.last().expect("BUG: demands start with the output"))
                    .map_err(RecordError::Geometry)?;
                demands.push(next);
            }
            demands.reverse();
            let required = demands[0].expand_to_int();
            let has_tiled_blur = passes.iter().any(|pass| {
                matches!(
                    pass,
                    ImageFilterPass::Blur { tile_mode, .. }
                        if *tile_mode != flui_painting::paint::TileMode::Decal
                )
            });
            let source = if items.is_empty() {
                segment_content_aabb(&input).map(|bounds| {
                    if has_tiled_blur {
                        bounds
                    } else {
                        bounds.expand(3.0).expand_to_int()
                    }
                })
            } else {
                None
            };
            let creates_alpha = passes.iter().any(|pass| {
                matches!(pass, ImageFilterPass::ColorMatrix(matrix) if matrix[19] > 0.0)
                    || matches!(pass, ImageFilterPass::Lut(lut) if lut.modifies_transparent_black())
            });
            let has_periodic_blur = passes.iter().any(is_periodic_blur);
            let input_support = if creates_alpha {
                required
            } else {
                source.map_or(required, |bounds| {
                    if has_periodic_blur {
                        bounds
                    } else {
                        bounds.intersect(&required).unwrap_or(Rect::ZERO)
                    }
                })
            };
            if input_support.is_empty() && !creates_alpha {
                return Ok(None);
            }
            let mut stage_supports: SmallVec<[Rect<f64>; 5]> = SmallVec::new();
            let mut support = input_support;
            stage_supports.push(support);
            for (pass, demand) in passes.iter().zip(&demands[1..]) {
                support = if matches!(pass, ImageFilterPass::ColorMatrix(matrix) if matrix[19] > 0.0)
                    || matches!(pass, ImageFilterPass::Lut(lut) if lut.modifies_transparent_black())
                    || matches!(
                        pass,
                        ImageFilterPass::Blur { tile_mode, .. }
                            if *tile_mode != flui_painting::paint::TileMode::Decal
                    ) {
                    *demand
                } else if support.is_empty() {
                    Rect::ZERO
                } else {
                    pass.output_support(support)
                        .map_err(RecordError::Geometry)?
                };
                support = support.intersect(demand).unwrap_or(Rect::ZERO);
                if support.is_empty() && !creates_alpha {
                    return Ok(None);
                }
                stage_supports.push(support);
            }
            let output_support = support;
            if output_support.is_empty() {
                return Ok(None);
            }

            let epoch_fb = |start: usize, end: usize| -> Result<Option<FilterFrame>, RecordError> {
                let mut union_rect: Option<Rect<f64>> = None;
                for s in &stage_supports[start..=end] {
                    if !s.is_empty() {
                        union_rect = Some(union_rect.map_or(*s, |u| u.union(s)));
                    }
                }
                // A periodic blur tiles its input's support. Along an axis
                // where the blur's demand leaves that support, the frame
                // holds the whole period, so a wrapped tap reads the input
                // and not the frame's edge.
                let ceiling = (start..end)
                    .filter(|&index| is_periodic_blur(&passes[index]))
                    .fold(demands[start].expand_to_int(), |ceiling, index| {
                        hold_period(ceiling, demands[index], stage_supports[index])
                    });
                let mut bounded = union_rect
                    .and_then(|u| u.intersect(&ceiling))
                    .unwrap_or(Rect::ZERO);
                if bounded.is_empty() {
                    if creates_alpha {
                        bounded = ceiling;
                    } else {
                        return Ok(None);
                    }
                }
                let grid = passes[start..end]
                    .iter()
                    .fold(2.0_f64, |acc, pass| match pass {
                        ImageFilterPass::Blur {
                            sigma_x,
                            sigma_y,
                            tile_mode,
                        } => acc.max(crate::filters::blur::blur_grid_alignment(
                            *sigma_x, *sigma_y, *tile_mode,
                        )),
                        _ => acc,
                    });
                let (origin, dim) = self.filter_fb_rect(bounded, grid)?;
                Ok(Some(FilterFrame { origin, dim }))
            };

            let mut pass_frames: SmallVec<[FilterFrame; 4]> = SmallVec::new();
            let mut first_fb: Option<FilterFrame> = None;
            let mut epoch_start = 0usize;
            for (idx, pass) in passes.iter().enumerate() {
                if matches!(
                    pass,
                    ImageFilterPass::Resample { .. } | ImageFilterPass::Projective(_)
                ) {
                    let Some(fb) = epoch_fb(epoch_start, idx)? else {
                        return Ok(None);
                    };
                    if epoch_start == 0 {
                        first_fb = Some(fb);
                    } else {
                        pass_frames.push(fb);
                    }
                    for _ in epoch_start..idx {
                        pass_frames.push(fb);
                    }
                    epoch_start = idx + 1;
                }
            }
            let Some(tail_fb) = epoch_fb(epoch_start, passes.len())? else {
                return Ok(None);
            };
            let initial_fb = if epoch_start == 0 {
                tail_fb
            } else {
                pass_frames.push(tail_fb);
                first_fb.expect("BUG: non-zero epoch_start always sets first_fb")
            };
            for _ in epoch_start..passes.len() {
                pass_frames.push(tail_fb);
            }
            debug_assert_eq!(pass_frames.len(), passes.len());
            let (fb_origin, fb_dim) = (initial_fb.origin, initial_fb.dim);
            Ok(Some(FilterOp {
                composite_clip,
                input: input.seal_boxed(),
                items,
                passes,
                pass_frames,
                input_support,
                source_support: source,
                required_input_bounds: required,
                output_support,
                fb_origin,
                fb_dim,
                stage: None,
            }))
        })();
        match planned {
            Ok(Some(op)) => self.draw_order.push(DrawItem::Filter(Box::new(op))),
            Ok(None) => {}
            Err(error) => self.current_segment.budget.record_error(error),
        }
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
