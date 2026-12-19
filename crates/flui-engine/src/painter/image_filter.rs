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

/// The tile mode of `pass` when it is a blur that tiles its input (`Repeat`
/// or `Mirror`).
fn periodic_blur_mode(pass: &ImageFilterPass) -> Option<TileMode> {
    match pass {
        ImageFilterPass::Blur {
            tile_mode: mode @ (TileMode::Repeat | TileMode::Mirror),
            ..
        } => Some(*mode),
        _ => None,
    }
}

/// The span of `period` along one axis that a periodic blur's taps read
/// once they leave it, given the span `demand` they cover, or `None` when no
/// tap leaves it.
///
/// A `Repeat` tap past one end reads the other end; a `Mirror` tap reads
/// its reflection, beside the end it crossed.
fn wrapped_span(mode: TileMode, demand: (f64, f64), period: (f64, f64)) -> Option<(f64, f64)> {
    let (d0, d1) = demand;
    let (p0, p1) = period;
    let before = (d0 < p0).then_some(p0 - d0);
    let after = (d1 > p1).then_some(d1 - p1);
    let spans = match mode {
        TileMode::Mirror => [
            before.map(|over| (p0, p1.min(p0 + over))),
            after.map(|over| (p0.max(p1 - over), p1)),
        ],
        _ => [
            before.map(|over| (p0.max(p1 - over), p1)),
            after.map(|over| (p0, p1.min(p0 + over))),
        ],
    };
    spans
        .into_iter()
        .flatten()
        .reduce(|(a0, a1), (b0, b1)| (a0.min(b0), a1.max(b1)))
}

/// `ceiling` widened, along each axis, to hold the part of `period` that a
/// periodic blur of `mode` reads past it over `demand`.
///
/// An axis is widened only while the frame stays within twice the demand's
/// extent along it: a `Repeat` period longer than that would put the whole
/// period, which may be any length, in the frame. Along such an axis the
/// blur wraps at the frame's edge.
fn hold_period(
    ceiling: Rect<f64>,
    demand: Rect<f64>,
    period: Rect<f64>,
    mode: TileMode,
) -> Rect<f64> {
    if period.is_empty() {
        return ceiling;
    }
    let widen = |ceiling: (f64, f64), demand: (f64, f64), period: (f64, f64)| {
        let Some((lo, hi)) = wrapped_span(mode, demand, period) else {
            return ceiling;
        };
        let widened = (ceiling.0.min(lo), ceiling.1.max(hi));
        if widened.1 - widened.0 <= 2.0 * (demand.1 - demand.0) {
            widened
        } else {
            ceiling
        }
    };
    let (left, right) = widen(
        (ceiling.left(), ceiling.right()),
        (demand.left(), demand.right()),
        (period.left(), period.right()),
    );
    let (top, bottom) = widen(
        (ceiling.top(), ceiling.bottom()),
        (demand.top(), demand.bottom()),
        (period.top(), period.bottom()),
    );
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

    /// Refuse a layer filter that cannot be recorded: inside an open
    /// [`super::ChunkScope`] its layer is left out, outside one the frame
    /// fails (ADR-0463 §2).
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
            let has_periodic_blur = passes.iter().any(|pass| periodic_blur_mode(pass).is_some());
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
            // `stage_supports[i]` is what pass `i` reads inside its demand;
            // `periods[i]` is its whole input, which a periodic blur tiles
            // whatever the demand of the passes before it.
            let mut stage_supports: SmallVec<[Rect<f64>; 5]> = SmallVec::new();
            let mut periods: SmallVec<[Rect<f64>; 5]> = SmallVec::new();
            let mut support = input_support;
            let mut period = input_support;
            stage_supports.push(support);
            periods.push(period);
            for (pass, demand) in passes.iter().zip(&demands[1..]) {
                let fills_its_demand = matches!(pass, ImageFilterPass::ColorMatrix(matrix) if matrix[19] > 0.0)
                    || matches!(pass, ImageFilterPass::Lut(lut) if lut.modifies_transparent_black())
                    || matches!(
                        pass,
                        ImageFilterPass::Blur { tile_mode, .. }
                            if *tile_mode != flui_painting::paint::TileMode::Decal
                    );
                let output = |support: Rect<f64>| -> Result<Rect<f64>, RecordError> {
                    if fills_its_demand {
                        Ok(*demand)
                    } else if support.is_empty() {
                        Ok(Rect::ZERO)
                    } else {
                        pass.output_support(support).map_err(RecordError::Geometry)
                    }
                };
                support = output(support)?.intersect(demand).unwrap_or(Rect::ZERO);
                if support.is_empty() && !creates_alpha {
                    return Ok(None);
                }
                stage_supports.push(support);
                period = output(period)?;
                periods.push(period);
            }
            let output_support = support;
            if output_support.is_empty() {
                return Ok(None);
            }

            let epoch_fb = |start: usize, end: usize| -> Result<Option<FilterFrame>, RecordError> {
                let periodic = || {
                    (start..end).filter_map(|index| {
                        periodic_blur_mode(&passes[index]).map(|mode| (index, mode))
                    })
                };
                let mut union_rect: Option<Rect<f64>> = None;
                let held_inputs = periodic().map(|(index, _)| &periods[index]);
                for s in stage_supports[start..=end].iter().chain(held_inputs) {
                    if !s.is_empty() {
                        union_rect = Some(union_rect.map_or(*s, |u| u.union(s)));
                    }
                }
                // A periodic blur tiles its whole input. Along an axis where
                // its demand leaves that input, the frame holds the part a
                // wrapped or reflected tap reads, so the tap reads the input
                // and not the frame's edge.
                let ceiling =
                    periodic().fold(demands[start].expand_to_int(), |ceiling, (index, mode)| {
                        hold_period(ceiling, demands[index], periods[index], mode)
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

#[cfg(test)]
mod period_tests {
    use flui_foundation::geometry::Rect;
    use flui_painting::paint::TileMode;

    use super::{hold_period, wrapped_span};

    /// Each tile mode reads its own end of the period past each side: a
    /// `Repeat` tap the far end, a `Mirror` tap its reflection; a demand
    /// inside the period reads nothing past it.
    #[test]
    fn a_wrapped_tap_reads_the_end_its_tile_mode_names() {
        let period = (0.0, 100.0);
        let rows = [
            (TileMode::Repeat, (-10.0, 50.0), Some((90.0, 100.0))),
            (TileMode::Repeat, (50.0, 120.0), Some((0.0, 20.0))),
            (TileMode::Repeat, (-10.0, 120.0), Some((0.0, 100.0))),
            (TileMode::Mirror, (-10.0, 50.0), Some((0.0, 10.0))),
            (TileMode::Mirror, (50.0, 120.0), Some((80.0, 100.0))),
            (TileMode::Mirror, (-300.0, 50.0), Some((0.0, 100.0))),
            (TileMode::Repeat, (10.0, 90.0), None),
        ];
        for (mode, demand, read) in rows {
            assert_eq!(
                wrapped_span(mode, demand, period),
                read,
                "{mode:?} over {demand:?}"
            );
        }
    }

    /// The frame holds what a wrapped tap reads while it stays within twice
    /// the demand along that axis, and an empty period widens nothing.
    #[test]
    fn the_frame_holds_a_period_only_within_twice_its_demand() {
        let demand = Rect::from_ltrb(-10.0, -10.0, 90.0, 90.0);
        let held = hold_period(
            demand,
            demand,
            Rect::from_ltrb(-100.0, 0.0, 80.0, 80.0),
            TileMode::Repeat,
        );
        assert_eq!(held, Rect::from_ltrb(-100.0, -10.0, 90.0, 90.0));
        let too_long = hold_period(
            demand,
            demand,
            Rect::from_ltrb(-150.0, 0.0, 80.0, 80.0),
            TileMode::Repeat,
        );
        assert_eq!(too_long, demand);
        assert_eq!(
            hold_period(
                demand,
                demand,
                Rect::from_ltrb(150.0, 0.0, 150.0, 80.0),
                TileMode::Mirror
            ),
            demand
        );
    }
}
