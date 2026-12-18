//! Ordered backdrop reads belong to the current attachment, including nested groups.
use std::sync::Arc;

use flui_foundation::geometry::Rect;
use flui_painting::paint::{BlendMode, ImageFilter, ImageSampling, ImageTransform};
use smallvec::SmallVec;

use super::FramePainter;
use crate::{
    device::domain::PreparedCost,
    error::{Error, GeometryError, Result},
    filters::resample::{ResampleFilter, mapped_bounds},
    frame::RenderTarget,
    graph::PassTarget,
    pipelines::set::PipelineSet,
    pixel_space::AttachmentOrigin,
    record::clip_chain::ClipOp,
    record::clip_geometry::{ValidatedAffine, ValidatedClip},
    record::command_ir::{BackdropEffect, BackdropOp, DrawItem, RecordError},
    replay::GpuReplay,
    resources::GpuResources,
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
        let shape = ValidatedClip::rect(bounds)?;
        let Some(output_bounds) = affine.map_bounds(bounds)? else {
            return Ok(());
        };
        if output_bounds.is_empty() || !output_bounds.intersects(&self.viewport_bounds()) {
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
        let effect = match filter {
            ImageFilter::Blur {
                sigma_x,
                sigma_y,
                tile_mode,
            } => blur_effect(*sigma_x, *sigma_y, *tile_mode, &matrix)?,
            ImageFilter::Transform {
                transform,
                sampling,
            } => resample_effect(transform, *sampling, &matrix)?,
            _ => {
                return Err(Error::UnsupportedBackdropFilter {
                    reason: "a backdrop filter is a Gaussian blur or a transform",
                });
            }
        };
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
            Ok(chain) => chain,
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
            effect,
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

/// A Gaussian backdrop blur under the 4x4 column-major `matrix`, as device
/// sigmas.
fn blur_effect(
    sigma_x: f64,
    sigma_y: f64,
    tile_mode: flui_painting::paint::TileMode,
    matrix: &[f64; 16],
) -> Result<BackdropEffect> {
    if !sigma_x.is_finite() || !sigma_y.is_finite() || sigma_x < 0.0 || sigma_y < 0.0 {
        return Err(Error::UnsupportedBackdropFilter {
            reason: "Gaussian sigma must be finite and nonnegative",
        });
    }
    // Covariance remains diagonal only for these axis-preserving transforms.
    // General rotation/shear requires directional kernels, not AABB sigma.
    // Public rotation matrices retain sin/cos roundoff at quarter turns.
    // Compare within each column so an unrelated large scale cannot hide
    // meaningful shear in the other column.
    let sigma = if axis_roundoff(matrix[1], matrix[0]) && axis_roundoff(matrix[4], matrix[5]) {
        [sigma_x * matrix[0].abs(), sigma_y * matrix[5].abs()]
    } else if axis_roundoff(matrix[0], matrix[1]) && axis_roundoff(matrix[5], matrix[4]) {
        [sigma_y * matrix[4].abs(), sigma_x * matrix[1].abs()]
    } else {
        return Err(Error::UnsupportedBackdropFilter {
            reason: "Gaussian backdrop blur requires an axis-preserving transform",
        });
    };
    let packed_sigma = sigma.map(|value| value as f32);
    if sigma.iter().zip(packed_sigma).any(|(original, value)| {
        !value.is_finite() || value > 1_048_576.0 || (*original != 0.0 && value == 0.0)
    }) {
        return Err(GeometryError::Unrepresentable {
            context: "backdrop Gaussian sigma",
        }
        .into());
    }
    Ok(BackdropEffect::Blur {
        sigma: packed_sigma,
        tile_mode,
    })
}

/// A backdrop seen through `transform` (in the layer's local space) under
/// the 4x4 column-major `matrix`, as a map from a device output pixel to
/// the device backdrop pixel it shows.
///
/// The device map is `matrix · transform⁻¹ · matrix⁻¹`, any affine map:
/// rotation and shear resample like scale. A sampling without a lowering
/// is refused, which leaves the backdrop layer and its subtree out of the
/// frame (ADR-0463 §2) rather than drawing the backdrop untransformed.
fn resample_effect(
    transform: &ImageTransform,
    sampling: ImageSampling,
    matrix: &[f64; 16],
) -> Result<BackdropEffect> {
    let filter =
        ResampleFilter::from_sampling(sampling).ok_or(Error::UnsupportedBackdropFilter {
            reason: "a backdrop transform has no lowering for this sampling",
        })?;
    let map = crate::filters::resample::device_map(transform, matrix)?;
    Ok(BackdropEffect::Resample { map, filter })
}

/// Whether `off_axis` is only rounding beside `on_axis`.
fn axis_roundoff(off_axis: f64, on_axis: f64) -> bool {
    off_axis.abs() <= 8.0 * f64::EPSILON * on_axis.abs()
}

/// The attachment a backdrop read copies from: single-sample, in the frame
/// format and copyable. A view without its texture cannot back one.
pub(crate) fn backdrop_backing(
    target: RenderTarget<'_>,
    surface_format: wgpu::TextureFormat,
) -> Result<&wgpu::Texture> {
    let backing = target.texture.ok_or(Error::CompositeBackdropUnavailable)?;
    if backing.dimension() != wgpu::TextureDimension::D2
        || backing.depth_or_array_layers() != 1
        || backing.sample_count() != 1
        || backing.format() != surface_format
        || !backing.usage().contains(wgpu::TextureUsages::COPY_SRC)
    {
        return Err(Error::InvalidRenderTarget {
            reason: "backdrop requires a matching single-sample COPY_SRC attachment",
        });
    }
    Ok(backing)
}

/// What a backdrop read does on its attachment. The frame lowering and replay
/// both decide it through [`BackdropGeometry::plan`], so the textures the one
/// declares are the ones the other encodes into (ADR-0429).
pub(crate) enum BackdropPlan {
    /// The read writes nothing and captures no group snapshot.
    Skip,
    /// The read would write pixels, but its attachment cannot back a copy.
    Unbacked,
    /// The read captures its group's snapshot, and writes when `draw` is set.
    Planned(BackdropGeometry),
}

/// Where a backdrop read captures and writes, in texels of its attachment.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BackdropGeometry {
    /// The texels `0..extent` of the attachment a group snapshot holds.
    pub(crate) snapshot_extent: (u32, u32),
    /// What the read writes; `None` when it only captures its group's
    /// snapshot.
    pub(crate) draw: Option<BackdropDraw>,
}

/// The copy, effect and composite of a backdrop read that writes pixels.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BackdropDraw {
    /// Device pixels the composite writes.
    pub(crate) output: Rect<f64>,
    /// The first attachment texel the copy reads.
    pub(crate) read_origin: (u32, u32),
    /// Texels the copy reads.
    pub(crate) dimensions: (u32, u32),
    /// Transparent texels the copy keeps past the attachment: left, top,
    /// right, bottom.
    pub(crate) pad: [u32; 4],
    /// The copy's texture: the read and its pad.
    pub(crate) texture_size: (u32, u32),
    /// Texture taps per output pixel.
    pub(crate) taps: usize,
    /// The whole device pixels the output touches, which a resample draws.
    pub(crate) out_box: Rect<f64>,
}

impl BackdropDraw {
    /// The size of the texture a resample draws: the output's whole pixels.
    pub(crate) fn out_size(&self) -> (u32, u32) {
        (self.out_box.width() as u32, self.out_box.height() as u32)
    }

    /// The sizes of the textures `effect` writes after the copy, in order;
    /// the composite reads the last.
    pub(crate) fn target_sizes(&self, effect: BackdropEffect) -> SmallVec<[(u32, u32); 10]> {
        match effect {
            BackdropEffect::Blur { sigma, tile_mode } => {
                crate::filters::blur::blur_target_sizes_with_terminal(
                    sigma[0],
                    sigma[1],
                    tile_mode,
                    self.dimensions,
                    crate::filters::blur::BlurTerminal::Reduced,
                )
            }
            BackdropEffect::Resample { .. } => std::iter::once(self.out_size()).collect(),
        }
    }
}

impl BackdropGeometry {
    /// Plans `op` on an attachment of `viewport_size` at `origin`, whose
    /// texture is `backing` texels (`None` when it cannot back a copy), on a
    /// device whose textures are at most `max_extent` texels on a side.
    pub(crate) fn plan(
        op: &BackdropOp,
        origin: AttachmentOrigin,
        viewport_size: (u32, u32),
        backing: Option<(u32, u32)>,
        max_extent: u32,
    ) -> Result<BackdropPlan> {
        let (root_x, root_y) = (origin.x as f64, origin.y as f64);
        let viewport = Rect::from_xywh(
            root_x,
            root_y,
            f64::from(viewport_size.0),
            f64::from(viewport_size.1),
        );
        let Some(mut output) = op
            .output_bounds
            .intersect(&viewport)
            .filter(|rect| !rect.is_empty())
        else {
            return Ok(BackdropPlan::Skip);
        };
        if let Some(bound) = op.clip.chain.root_bounds()? {
            let Some(cropped) = output.intersect(&bound).filter(|rect| !rect.is_empty()) else {
                return Ok(BackdropPlan::Skip);
            };
            output = cropped;
        }
        // The enclosing layers' composite clips hide the rest, and a filter
        // that wrote nothing there captures nothing (ADR-0230).
        if let Some(bound) = op.layer_clip_bounds {
            let Some(cropped) = output.intersect(&bound).filter(|rect| !rect.is_empty()) else {
                return Ok(BackdropPlan::Skip);
            };
            output = cropped;
        }
        if let Some(scissor) = op.scissor {
            let writes = scissor.bounds();
            let Some(cropped) = output.intersect(&writes).filter(|rect| !rect.is_empty()) else {
                return Ok(BackdropPlan::Skip);
            };
            output = cropped;
        }
        let Some(attachment_size) = backing else {
            return Ok(BackdropPlan::Unbacked);
        };
        // During resize the acquired image can still have the preceding extent.
        // Copy and output use attachment texels; never stretch their correspondence
        // through the painter's newer viewport uniform.
        let snapshot_extent = (
            viewport_size.0.min(attachment_size.0),
            viewport_size.1.min(attachment_size.1),
        );
        let attachment = Rect::from_xywh(
            root_x,
            root_y,
            f64::from(snapshot_extent.0),
            f64::from(snapshot_extent.1),
        );
        // A layer's children draw into it unclipped, and the scene's cull
        // skips a node its composite clip hides: past that clip the filter
        // reads transparency, as past the attachment.
        let Some(readable) = (match op.layer_clip_bounds {
            Some(bound) => attachment.intersect(&bound),
            None => Some(attachment),
        })
        .filter(|rect| !rect.is_empty()) else {
            return Ok(BackdropPlan::Skip);
        };
        // A grouped filter reads the backdrop its group captured on this
        // surface; the first member that gets here captures the whole
        // readable attachment, whether or not it then writes. A partial frame
        // captures where a full one does because the damage closure keeps
        // every member of a group it meets inside one rect (ADR-0230).
        let draw = Self::draw(op, output, readable, (root_x, root_y), max_extent)?;
        Ok(BackdropPlan::Planned(Self {
            snapshot_extent,
            draw,
        }))
    }

    /// The copy and output of `op` past its capture point: `output` already
    /// cut to the attachment, the clips and the scissor, `readable` the
    /// attachment pixels a copy may read, `root` the attachment origin.
    fn draw(
        op: &BackdropOp,
        output: Rect<f64>,
        readable: Rect<f64>,
        (root_x, root_y): (f64, f64),
        max_extent: u32,
    ) -> Result<Option<BackdropDraw>> {
        let Some(mut output) = output.intersect(&readable).filter(|rect| !rect.is_empty()) else {
            return Ok(None);
        };
        // The backdrop rect each effect reads, its taps per pixel, and the
        // transparent texels its copy keeps past the attachment edge (left,
        // top, right, bottom). A blur reads its kernel halo even outside the
        // output/damage clip; a resample reads the box its map sends the
        // output to, and its pad makes a tap past the attachment read
        // transparency instead of repeating the edge.
        let (read, taps, pad) = match op.effect {
            BackdropEffect::Blur { sigma, tile_mode } => {
                let (rx, ry) = flui_painting::paint::ImageFilter::blur_renderer_reach(
                    f64::from(sigma[0]),
                    f64::from(sigma[1]),
                    tile_mode,
                );
                let read = Rect::from_ltrb(
                    (output.left() - rx).floor().max(readable.left()),
                    (output.top() - ry).floor().max(readable.top()),
                    (output.right() + rx).ceil().min(readable.right()),
                    (output.bottom() + ry).ceil().min(readable.bottom()),
                );
                let taps = (rx as usize)
                    .checked_add(ry as usize)
                    .and_then(|radii| radii.checked_mul(2))
                    .and_then(|taps| taps.checked_add(2))
                    .ok_or(Error::PreparedResourceOverflow)?;
                (read, taps, [0_u32; 4])
            }
            BackdropEffect::Resample { map, filter } => {
                let reach = filter.reach();
                // Output whose source lies past the readable attachment shows
                // nothing: crop the output to the box the inverse sends the
                // source it can show to, keeping the `reach` past the edge
                // where a sample still reads the edge texel.
                let support = Rect::from_ltrb(
                    readable.left() - reach,
                    readable.top() - reach,
                    readable.right() + reach,
                    readable.bottom() + reach,
                );
                let Some(source) = mapped_bounds(map, output)
                    .intersect(&support)
                    .filter(|rect| !rect.is_empty())
                else {
                    return Ok(None);
                };
                let back = mapped_bounds(map.inverse(), source);
                let Some(cropped) = output.intersect(&back).filter(|rect| !rect.is_empty()) else {
                    return Ok(None);
                };
                output = cropped;
                let shown = mapped_bounds(map, output);
                // A sample at the shown box's edge reads texels `reach` past
                // it, so the copy takes that halo too. Past the attachment the
                // halo carries `ceil(reach)` transparent texels (at least 1) so
                // every tap of the kernel stays inside `decal` over transparent
                // padding rather than clipping early at 1.0 texel.
                let pad_reach = reach.ceil().max(1.0);
                let halo = Rect::from_ltrb(
                    (shown.left() - reach)
                        .floor()
                        .max(readable.left() - pad_reach),
                    (shown.top() - reach)
                        .floor()
                        .max(readable.top() - pad_reach),
                    (shown.right() + reach)
                        .ceil()
                        .min(readable.right() + pad_reach),
                    (shown.bottom() + reach)
                        .ceil()
                        .min(readable.bottom() + pad_reach),
                );
                let read = Rect::from_ltrb(
                    halo.left().max(readable.left()),
                    halo.top().max(readable.top()),
                    halo.right().min(readable.right()),
                    halo.bottom().min(readable.bottom()),
                );
                let pad = [
                    read.left() - halo.left(),
                    read.top() - halo.top(),
                    halo.right() - read.right(),
                    halo.bottom() - read.bottom(),
                ]
                .map(|texels| texels.max(0.0) as u32);
                // Each output pixel reads its filter's taps.
                (read, filter.taps(), pad)
            }
        };
        if read.is_empty() {
            return Ok(None);
        }
        let left = (read.left() - root_x) as u32;
        let top = (read.top() - root_y) as u32;
        let right = (read.right() - root_x) as u32;
        let bottom = (read.bottom() - root_y) as u32;
        let dimensions = (right - left, bottom - top);
        if dimensions.0 == 0 || dimensions.1 == 0 {
            return Ok(None);
        }
        // The copy, with a resample's transparent halo around it.
        let texture_size = (
            dimensions
                .0
                .checked_add(pad[0] + pad[2])
                .ok_or(Error::PreparedResourceOverflow)?,
            dimensions
                .1
                .checked_add(pad[1] + pad[3])
                .ok_or(Error::PreparedResourceOverflow)?,
        );
        // The halo can take a copy of a full-size attachment past the
        // device's texture limit.
        let longest = texture_size.0.max(texture_size.1);
        if longest > max_extent {
            return Err(Error::PreparedResourceLimit {
                resource: "backdrop copy dimension",
                requested: longest as usize,
                limit: max_extent as usize,
            });
        }
        // A resample draws into a texture over the whole pixels the output
        // touches, which a magnifier has far more of than texels it copies;
        // its taps run per pixel of that texture.
        let out_box = Rect::from_ltrb(
            output.left().floor(),
            output.top().floor(),
            output.right().ceil(),
            output.bottom().ceil(),
        );
        let draw = BackdropDraw {
            output,
            read_origin: (left, top),
            dimensions,
            pad,
            texture_size,
            taps,
            out_box,
        };
        if matches!(op.effect, BackdropEffect::Resample { .. }) {
            let (width, height) = draw.out_size();
            let longest = width.max(height);
            if longest > max_extent {
                return Err(Error::PreparedResourceLimit {
                    resource: "backdrop resample dimension",
                    requested: longest as usize,
                    limit: max_extent as usize,
                });
            }
        }
        Ok(Some(draw))
    }
}

impl GpuReplay {
    /// Replays `op` onto `target`, an attachment of `viewport_size`: the
    /// group snapshot it captures, the copy of the rect it reads, its blur or
    /// resample and the composite, each into the texture the frame graph
    /// bound to its stage.
    #[expect(
        clippy::too_many_arguments,
        reason = "device, queue, pipelines, resources and encoder are independent borrows of the frame's GPU state that the caller holds as separate locals"
    )]
    pub(crate) fn replay_backdrop(
        &mut self,
        op: &BackdropOp,
        viewport_size: (u32, u32),
        surface_format: wgpu::TextureFormat,
        device: &Arc<wgpu::Device>,
        queue: &Arc<wgpu::Queue>,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
        encoder: &mut crate::frame::encoder::FrameEncoder,
        target: RenderTarget<'_>,
    ) -> Result<()> {
        let backing = backdrop_backing(target, surface_format);
        let geometry = match BackdropGeometry::plan(
            op,
            self.attachment_origin,
            viewport_size,
            backing
                .as_ref()
                .ok()
                .map(|texture| (texture.width(), texture.height())),
            device.limits().max_texture_dimension_2d,
        )? {
            BackdropPlan::Skip => return Ok(()),
            BackdropPlan::Unbacked => return backing.map(|_| ()),
            BackdropPlan::Planned(geometry) => geometry,
        };
        let backing = backing?;
        let attachment_size = (backing.width(), backing.height());
        let (snapshot, steps) = resources.frame_graph().backdrop(op.stage);
        let snapshot = match snapshot {
            Some((step, captures)) if resources.frame_graph().is_scheduled(step) => {
                let snapshot = resources.frame_graph().target(step);
                if captures {
                    capture_snapshot(
                        backing,
                        &snapshot,
                        geometry.snapshot_extent,
                        surface_format,
                        resources,
                        encoder,
                    )?;
                }
                Some(snapshot)
            }
            Some(_) | None => None,
        };
        let Some(draw) = geometry.draw else {
            return Ok(());
        };
        Self::admit_backdrop(op, &draw, surface_format, resources)?;

        let (root_x, root_y) = (
            self.attachment_origin.x as f64,
            self.attachment_origin.y as f64,
        );
        let (left, top) = draw.read_origin;
        let (dimensions, pad, texture_size) = (draw.dimensions, draw.pad, draw.texture_size);
        let steps =
            steps.expect("BUG: the frame lowering declares the copy of a backdrop that writes");
        let source = resources.frame_graph().target(steps.copy);
        if pad.iter().any(|&texels| texels > 0) {
            // The halo outside the copied rect reads transparent: the copy's
            // first write clears it before the copy fills the rest.
            let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("FLUI Backdrop Resample Halo Clear"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &source.view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: source.ops,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        }
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: snapshot
                    .as_ref()
                    .map_or(backing, |snapshot| &snapshot.texture),
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: left,
                    y: top,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: &source.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: pad[0],
                    y: pad[1],
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width: dimensions.0,
                height: dimensions.1,
                depth_or_array_layers: 1,
            },
        );
        let read_bounds = Rect::from_xywh(
            f64::from(left) + root_x,
            f64::from(top) + root_y,
            f64::from(dimensions.0),
            f64::from(dimensions.1),
        );
        // The copy's origin sits `pad` texels before the copied rect.
        let copy_origin = glam::DVec2::new(
            root_x + f64::from(left) - f64::from(pad[0]),
            root_y + f64::from(top) - f64::from(pad[1]),
        );
        let frame_graph = resources.frame_graph();
        let targets: SmallVec<[PassTarget; 10]> = frame_graph
            .backdrop_effect(steps)
            .iter()
            .map(|&step| frame_graph.target(step))
            .collect();
        // The device origin and size of the last filtered texture: the
        // composite shows it texel for texel over the output.
        let (origin, size, foreground_sampling) = match op.effect {
            BackdropEffect::Blur { sigma, tile_mode } => {
                let (_, uniform_pool, profiler) = resources.frame_graph_parts_mut();
                let ends_reduced = crate::filters::blur::blur_ends_reduced(
                    sigma[0],
                    sigma[1],
                    tile_mode,
                    dimensions,
                    crate::filters::blur::BlurTerminal::Reduced,
                );
                crate::filters::blur::apply_blur_with_terminal(
                    sigma[0],
                    sigma[1],
                    tile_mode,
                    &source.view,
                    read_bounds,
                    self.attachment_origin
                        .offset(i64::from(left), i64::from(top)),
                    dimensions,
                    &targets,
                    crate::filters::blur::BlurTerminal::Reduced,
                    crate::filters::blur::BlurEncoder {
                        pipeline: &pipelines.blur,
                        uniform_pool,
                        profiler,
                        device,
                        encoder,
                    },
                );
                let sampling = if ends_reduced {
                    wgpu::FilterMode::Linear
                } else {
                    wgpu::FilterMode::Nearest
                };
                (copy_origin, texture_size, sampling)
            }
            BackdropEffect::Resample { map, filter } => {
                // From a texel of the output box to the device pixel it
                // covers, through the map, to a texel of the copy.
                let out_origin = glam::DVec2::new(draw.out_box.left(), draw.out_box.top());
                let texel_map = glam::DAffine2::from_translation(-copy_origin)
                    * map
                    * glam::DAffine2::from_translation(out_origin);
                crate::filters::resample::apply_resample(
                    glam::DMat3::from(texel_map),
                    filter,
                    &source.view,
                    texture_size,
                    // The pad already reads transparent past the attachment.
                    Rect::from_xywh(
                        0.0,
                        0.0,
                        f64::from(texture_size.0),
                        f64::from(texture_size.1),
                    ),
                    &targets[0],
                    &pipelines.resample,
                    resources.uniform_pool_mut(),
                    device,
                    encoder,
                );
                (out_origin, draw.out_size(), wgpu::FilterMode::Nearest)
            }
        };
        let output = draw.output;
        let uv = [
            ((output.left() - origin.x) / f64::from(size.0)) as f32,
            ((output.top() - origin.y) / f64::from(size.1)) as f32,
            ((output.right() - origin.x) / f64::from(size.0)) as f32,
            ((output.bottom() - origin.y) / f64::from(size.1)) as f32,
        ];
        self.composite_group_texture_mapped(
            &targets
                .last()
                .expect("BUG: every backdrop effect writes at least one target")
                .view,
            crate::replay::GroupCompositeSpec {
                bounds: output,
                uv,
                foreground_sampling,
                opacity: 1.0,
                tint: [1.0; 3],
                mode: op.blend,
                clip: Some(&op.clip),
                attachment_to_root: op.attachment_to_root,
                scissor: op.scissor,
            },
            &mut crate::replay::ReplayContext {
                viewport_size: attachment_size,
                surface_format,
                device,
                queue,
                pipelines,
                resources,
                encoder,
            },
            target,
        )
    }

    /// Charges the effect work and the textures of `draw` to the frame.
    fn admit_backdrop(
        op: &BackdropOp,
        draw: &BackdropDraw,
        surface_format: wgpu::TextureFormat,
        resources: &mut GpuResources,
    ) -> Result<()> {
        let texture_size = draw.texture_size;
        let pixels = (texture_size.0 as usize)
            .checked_mul(texture_size.1 as usize)
            .ok_or(Error::PreparedResourceOverflow)?;
        let out_size = draw.out_size();
        let covered = (out_size.0 as usize)
            .checked_mul(out_size.1 as usize)
            .ok_or(Error::PreparedResourceOverflow)?;
        let (effect_work, textures, objects) = match op.effect {
            // Source, H and V textures (or Dual Kawase mips within the same cap).
            BackdropEffect::Blur { sigma, tile_mode } => {
                let (blur_work, subpasses) =
                    crate::filters::blur::blur_sampling_work_with_terminal(
                        sigma[0],
                        sigma[1],
                        tile_mode,
                        texture_size,
                        crate::filters::blur::BlurTerminal::Reduced,
                    )
                    .ok_or(Error::PreparedResourceOverflow)?;
                let objects = subpasses
                    .checked_mul(6)
                    .and_then(|n| n.checked_add(4))
                    .ok_or(Error::PreparedResourceOverflow)?;
                (blur_work, pixels.checked_mul(3), objects.max(14))
            }
            // The copy and the resampled output.
            BackdropEffect::Resample { .. } => (
                covered
                    .checked_mul(draw.taps)
                    .ok_or(Error::PreparedResourceOverflow)?,
                pixels.checked_add(covered),
                14,
            ),
        };
        resources.admit_effect_work(effect_work)?;
        let bpp = surface_format.block_copy_size(None).unwrap_or(4) as usize;
        let bytes = textures
            .and_then(|texels| texels.checked_mul(bpp))
            .and_then(|bytes| bytes.checked_add(64))
            .ok_or(Error::PreparedResourceOverflow)?;
        // Textures and views, the immutable uniforms, samplers, bindings and
        // the generated per-pass bind-group layouts.
        resources.reserve_prepared(PreparedCost {
            gpu_bytes: bytes,
            cpu_bytes: 0,
            objects,
        })
    }
}

/// Copies the texels `0..extent` of `backing` into a group's `snapshot`,
/// which every later member of the group in the attachment reads in place of
/// the attachment.
fn capture_snapshot(
    backing: &wgpu::Texture,
    snapshot: &PassTarget,
    extent: (u32, u32),
    format: wgpu::TextureFormat,
    resources: &mut GpuResources,
    encoder: &mut crate::frame::encoder::FrameEncoder,
) -> Result<()> {
    let bpp = format.block_copy_size(None).unwrap_or(4) as usize;
    let bytes = (extent.0 as usize)
        .checked_mul(extent.1 as usize)
        .and_then(|pixels| pixels.checked_mul(bpp))
        .and_then(|bytes| bytes.checked_add(64))
        .ok_or(Error::PreparedResourceOverflow)?;
    resources.reserve_prepared(PreparedCost {
        gpu_bytes: bytes,
        cpu_bytes: 0,
        objects: 2,
    })?;
    encoder.copy_texture_to_texture(
        wgpu::TexelCopyTextureInfo {
            texture: backing,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyTextureInfo {
            texture: &snapshot.texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::Extent3d {
            width: extent.0,
            height: extent.1,
            depth_or_array_layers: 1,
        },
    );
    Ok(())
}
