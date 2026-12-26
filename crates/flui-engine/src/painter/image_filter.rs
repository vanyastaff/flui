//! Bounds-growing image-filter demand propagation and epoch framebuffer
//! partitioning for [`FramePainter`].

use flui_foundation::geometry::Rect;
use flui_painting::paint::TileMode;
use smallvec::SmallVec;

use super::{
    FramePainter,
    bounds::{
        ContentBounds, backdrop_reads, layer_content_bounds, layer_geometric_bounds,
        unclipped_geometric_bounds,
    },
    filter_demand::FilterDemand,
};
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

/// Widens `ceiling` along each axis to include `target` while the resulting
/// span stays within `(max_w, max_h)`.
fn widen_within_cap(ceiling: Rect<f64>, target: Rect<f64>, max_w: f64, max_h: f64) -> Rect<f64> {
    if target.is_empty() {
        return ceiling;
    }
    if ceiling.is_empty() {
        return target.expand_to_int();
    }
    let union_l = ceiling.left().min(target.left());
    let union_r = ceiling.right().max(target.right());
    let (left, right) = if union_r - union_l <= max_w {
        (union_l, union_r)
    } else {
        (ceiling.left(), ceiling.right())
    };
    let union_t = ceiling.top().min(target.top());
    let union_b = ceiling.bottom().max(target.bottom());
    let (top, bottom) = if union_b - union_t <= max_h {
        (union_t, union_b)
    } else {
        (ceiling.top(), ceiling.bottom())
    };
    Rect::from_ltrb(left, top, right, bottom).expand_to_int()
}

/// Cuts `desired` by the root-space bounds of `clip`, expanding by one pixel
/// when any link of `clip` is antialiased.
fn intersect_composite_clip(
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
    /// Integer device-pixel frame, including required input outside the
    /// viewport. Its corner lies on even pixels, so a quad of 2x2 pixels
    /// shares its derivatives with the root's.
    fn filter_fb_rect(&self, bounds: Rect<f64>) -> Result<FilterFramebuffer, RecordError> {
        let edges = [
            (bounds.left() / 2.0).floor() * 2.0,
            (bounds.top() / 2.0).floor() * 2.0,
            bounds.right().ceil(),
            bounds.bottom().ceil(),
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

    /// What can show of a nested effect's output: [`Self::nested_demand`], or nothing.
    pub(super) fn filter_desired_output(&self) -> Result<Rect<f64>, RecordError> {
        Ok(self
            .nested_demand()?
            .map_or(Rect::ZERO, |demand| demand.shown))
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
                            let base = match pass {
                                ImageFilterPass::Blur { tile_mode, .. }
                                    if *tile_mode != TileMode::Decal =>
                                {
                                    demand.with(viewport)
                                }
                                _ => demand,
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

    pub(super) fn queue_image_filter(
        &mut self,
        spec: ImageFilterSpec,
        input: Box<DrawSegment>,
        items: Vec<DrawItem>,
        composite_clip: Option<GroupClip>,
    ) {
        let planned = (|| {
            let passes = spec.into_passes();
            let Some(mut demand) = self.nested_demand()? else {
                return Ok(None);
            };
            if let Some(clip) = &composite_clip {
                let region = intersect_composite_clip(demand.shown, clip)?;
                let Some(within) = demand.within(region) else {
                    return Ok(None);
                };
                demand = within;
            }
            let mut demands: SmallVec<[FilterDemand; 5]> = SmallVec::new();
            demands.push(demand);
            for pass in passes.iter().rev() {
                demand = demand.before(pass).map_err(RecordError::Geometry)?;
                demands.push(demand);
            }
            demands.reverse();
            let required = demands[0].shown.expand_to_int();
            let last_tiled_blur = passes.iter().rposition(|pass| {
                matches!(
                    pass,
                    ImageFilterPass::Blur { tile_mode, .. }
                        if *tile_mode != flui_painting::paint::TileMode::Decal
                )
            });
            let has_tiled_blur = last_tiled_blur.is_some();
            let resampled = passes.iter().any(|pass| {
                matches!(
                    pass,
                    ImageFilterPass::Resample { .. } | ImageFilterPass::Projective(_)
                )
            });
            let creates_alpha = passes
                .iter()
                .any(ImageFilterPass::modifies_transparent_black);
            let content = if has_tiled_blur {
                layer_geometric_bounds(&input, &items)
            } else {
                layer_content_bounds(&input, &items)
            };
            let source = match content {
                ContentBounds::Empty if !creates_alpha => return Ok(None),
                ContentBounds::Empty | ContentBounds::Unbounded => None,
                ContentBounds::Bounded(bounds) => Some(if has_tiled_blur {
                    bounds
                } else if resampled {
                    // Transparent texels around the content, for an edge read
                    // between them to fade over.
                    bounds.expand(2.0).expand_to_int()
                } else {
                    bounds.expand_to_int()
                }),
            };
            let fallback_input = if has_tiled_blur {
                required.union(&self.viewport_bounds()).expand_to_int()
            } else {
                required
            };
            let input_support = if creates_alpha {
                fallback_input
            } else {
                source.map_or(fallback_input, |bounds| {
                    if has_tiled_blur {
                        bounds
                    } else {
                        bounds.intersect(&required).unwrap_or(Rect::ZERO)
                    }
                })
            };
            // The frame of the input is as large as what a backdrop filter in it reads, and
            // nothing of the content is there.
            let read_inside = match backdrop_reads(&items) {
                ContentBounds::Empty => Rect::ZERO,
                ContentBounds::Bounded(read) => (read.expand_to_int())
                    .intersect(&required)
                    .unwrap_or(Rect::ZERO),
                ContentBounds::Unbounded => fallback_input,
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
            for (idx, (pass, demand)) in passes.iter().zip(&demands[1..]).enumerate() {
                let demand = demand.shown;
                let fills_its_demand = pass.modifies_transparent_black()
                    || matches!(
                        pass,
                        ImageFilterPass::Blur { tile_mode, .. }
                            if *tile_mode != flui_painting::paint::TileMode::Decal
                    );
                let output = |support: Rect<f64>| {
                    if fills_its_demand {
                        Ok(demand)
                    } else if support.is_empty() {
                        Ok(Rect::ZERO)
                    } else {
                        pass.output_support(support).map_err(RecordError::Geometry)
                    }
                };
                let next_support = output(support)?;
                support = if last_tiled_blur.is_some_and(|tiled_idx| idx < tiled_idx) {
                    next_support
                } else {
                    next_support.intersect(&demand).unwrap_or(Rect::ZERO)
                };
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

            let viewport = self.viewport_bounds();
            let max_extent = self.device.limits().max_texture_dimension_2d;
            let tex_cap = (f64::from(max_extent) - 16.0).max(256.0);
            let epoch_fb = |start: usize, end: usize| -> Result<Option<FilterFrame>, RecordError> {
                let periodic = || {
                    (start..end).filter_map(|index| {
                        periodic_blur_mode(&passes[index]).map(|mode| (index, mode))
                    })
                };
                let mut union_rect: Option<Rect<f64>> = None;
                let held_inputs = || periodic().map(|(index, _)| &periods[index]);
                let read_inside = (start == 0).then_some(&read_inside);
                let held = stage_supports[start..=end].iter().chain(held_inputs());
                for s in held.chain(read_inside) {
                    if !s.is_empty() {
                        union_rect = Some(union_rect.map_or(*s, |u| u.union(s)));
                    }
                }
                // A periodic or clamped blur reads its source domain even when
                // enclosing clips restrict the visible output to a disjoint
                // region. Keep the source domain inside the epoch frame while
                // the combined span stays within twice `max(demand, viewport)`
                // and the device texture dimension limit.
                let mut ceiling = periodic().fold(
                    demands[start].shown.expand_to_int(),
                    |ceiling, (index, mode)| {
                        hold_period(ceiling, demands[index].shown, periods[index], mode)
                    },
                );
                if last_tiled_blur.is_some_and(|tiled_idx| tiled_idx >= start) {
                    let max_w =
                        (2.0 * demands[start].shown.width().max(viewport.width())).min(tex_cap);
                    let max_h =
                        (2.0 * demands[start].shown.height().max(viewport.height())).min(tex_cap);
                    for &s in stage_supports[start..=end].iter().chain(held_inputs()) {
                        ceiling = widen_within_cap(ceiling, s, max_w, max_h);
                    }
                }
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
                // Every demand of the epoch has one core, since a map ends an epoch: around it the
                // frame is cut where a texture could not hold it.
                bounded = demands[start].held_to_a_texture(bounded, max_extent);
                if bounded.is_empty() {
                    return Ok(None);
                }
                let (origin, dim) = self.filter_fb_rect(bounded)?;
                Ok(Some(FilterFrame { origin, dim }))
            };

            let mut pass_frames: SmallVec<[FilterFrame; 4]> = SmallVec::new();
            // A first blur that carries the edges of its content on reads the part of it nearest to
            // what it writes, so its input has a frame of its own, as the one of a transform: one
            // frame over both is past any texture where they are far apart.
            let mut first_fb = if let Some(content) = source
                && !creates_alpha
                && let blur @ ImageFilterPass::Blur {
                    tile_mode: flui_painting::paint::TileMode::Clamp,
                    ..
                } = &passes[0]
            {
                let reach = blur.support_radius().map_err(RecordError::Geometry)?;
                let read = nearest_part(content, demands[0].shown, reach.into());
                let read = [stage_supports[0].intersect(&read), Some(read_inside)]
                    .into_iter()
                    .flatten()
                    .filter(|part| !part.is_empty())
                    .reduce(|held, part| held.union(&part))
                    .map(|read| demands[0].held_to_a_texture(read, max_extent))
                    .filter(|read| !read.is_empty());
                let Some(read) = read else {
                    return Ok(None);
                };
                let (origin, dim) = match self.filter_fb_rect(read) {
                    Ok(frame) => frame,
                    // Content the transforms do not ask for lies past every pixel a frame can be
                    // placed at: where its edge is, is not known.
                    Err(RecordError::Geometry(GeometryError::Unrepresentable { .. }))
                        if !demands[0].asks_for(read) =>
                    {
                        return Ok(None);
                    }
                    Err(error) => return Err(error),
                };
                Some(FilterFrame { origin, dim })
            } else {
                None
            };
            let mut epoch_start = usize::from(first_fb.is_some());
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
            // A frame cut to a texture holds less than its supports. A tiled
            // blur addresses its frame's edges, whatever its input's support.
            let output_support = output_support
                .intersect(&pass_frames.last().unwrap_or(&initial_fb).bounds())
                .unwrap_or(Rect::ZERO);
            let input_support = if has_tiled_blur {
                input_support
            } else {
                input_support
                    .intersect(&initial_fb.bounds())
                    .unwrap_or(Rect::ZERO)
            };
            if output_support.is_empty() {
                return Ok(None);
            }
            let (fb_origin, fb_dim) = (initial_fb.origin, initial_fb.dim);
            let content_bounds = match unclipped_geometric_bounds(&input, &items) {
                ContentBounds::Bounded(bounds) => bounds,
                ContentBounds::Empty | ContentBounds::Unbounded => self.viewport_bounds(),
            };
            // The op takes what the filter draws once its plan stands, so what no plan takes is
            // still there to go back to the pool.
            Ok(Some(move |input: Box<DrawSegment>, items| FilterOp {
                composite_clip,
                input: input.seal_boxed(),
                items,
                passes,
                pass_frames,
                input_support,
                source_support: source,
                content_bounds,
                required_input_bounds: required,
                output_support,
                fb_origin,
                fb_dim,
                stage: None,
            }))
        })();
        match planned {
            Ok(Some(op_over)) => {
                let op = op_over(input, items);
                self.note_composited_layer_bounds(op.output_support);
                self.draw_order.push(DrawItem::Filter(Box::new(op)));
            }
            unplanned => {
                if let Err(error) = unplanned {
                    self.current_segment.budget.record_error(error);
                }
                self.segment_pool.recycle_draw_items(items);
                self.segment_pool.park_segment(input);
            }
        }
    }
}

/// The part of `content` a blur that carries its edges on reads for what shows in `demand`, which
/// holds the reach of the kernel already: what lies in it, and no less than a reach along an axis
/// from the edge nearest to it, nor than a pixel, past which every read is of that edge.
fn nearest_part(content: Rect<f64>, demand: Rect<f64>, reach: [u32; 2]) -> Rect<f64> {
    let along = |content: (f64, f64), demand: (f64, f64), reach: u32| {
        let least = f64::from(reach.max(1)).min(content.1 - content.0);
        (
            demand.0.min(content.1 - least).max(content.0),
            demand.1.max(content.0 + least).min(content.1),
        )
    };
    let (left, right) = along(
        (content.left(), content.right()),
        (demand.left(), demand.right()),
        reach[0],
    );
    let (top, bottom) = along(
        (content.top(), content.bottom()),
        (demand.top(), demand.bottom()),
        reach[1],
    );
    Rect::from_ltrb(left, top, right, bottom)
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
                TileMode::Mirror,
            ),
            demand
        );
    }
}
