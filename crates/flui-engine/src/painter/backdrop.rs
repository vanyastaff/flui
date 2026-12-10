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
    record::clip_chain::ClipOp,
    record::clip_geometry::{ValidatedAffine, ValidatedClip},
    record::command_ir::{BackdropEffect, BackdropOp, DrawItem, RecordError},
    replay::GpuReplay,
    resources::GpuResources,
    resources::texture_pool::PooledTexture,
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
/// fails the frame rather than drawing the backdrop untransformed.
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

impl GpuReplay {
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
        snapshots: &mut BackdropSnapshots,
    ) -> Result<()> {
        let (root_x, root_y) = (
            self.attachment_origin.x as f64,
            self.attachment_origin.y as f64,
        );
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
            return Ok(());
        };
        if let Some(bound) = op.clip.chain.root_bounds()? {
            let Some(cropped) = output.intersect(&bound).filter(|rect| !rect.is_empty()) else {
                return Ok(());
            };
            output = cropped;
        }
        // The enclosing layers' composite clips hide the rest, and a filter
        // that wrote nothing there captures nothing (ADR-0230).
        if let Some(bound) = op.layer_clip_bounds {
            let Some(cropped) = output.intersect(&bound).filter(|rect| !rect.is_empty()) else {
                return Ok(());
            };
            output = cropped;
        }
        if let Some(scissor) = op.scissor {
            let writes = scissor.bounds();
            let Some(cropped) = output.intersect(&writes).filter(|rect| !rect.is_empty()) else {
                return Ok(());
            };
            output = cropped;
        }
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
        let attachment_size = (backing.width(), backing.height());
        // During resize the acquired image can still have the preceding extent.
        // Copy and output use attachment texels; never stretch their correspondence
        // through the painter's newer viewport uniform.
        let attachment = Rect::from_xywh(
            root_x,
            root_y,
            f64::from(viewport_size.0.min(attachment_size.0)),
            f64::from(viewport_size.1.min(attachment_size.1)),
        );
        // A layer's children draw into it unclipped, and the scene's cull
        // skips a node its composite clip hides: past that clip the filter
        // reads transparency, as past the attachment.
        let Some(readable) = (match op.layer_clip_bounds {
            Some(bound) => attachment.intersect(&bound),
            None => Some(attachment),
        })
        .filter(|rect| !rect.is_empty()) else {
            return Ok(());
        };
        // A grouped filter reads the backdrop its group captured on this
        // surface; the first member that writes captures the whole readable
        // attachment; one that writes nothing has returned above. A partial
        // frame captures where a full one does because the damage closure
        // keeps every member of a group it meets inside one rect (ADR-0230).
        let snapshot = match &op.group {
            Some(group) => Some(snapshots.capture(
                group,
                op.region_pass,
                backing,
                (
                    viewport_size.0.min(attachment_size.0),
                    viewport_size.1.min(attachment_size.1),
                ),
                surface_format,
                resources,
                encoder,
            )?),
            None => None,
        };
        let Some(cropped) = output.intersect(&readable).filter(|rect| !rect.is_empty()) else {
            return Ok(());
        };
        output = cropped;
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
                    return Ok(());
                };
                let back = mapped_bounds(map.inverse(), source);
                let Some(cropped) = output.intersect(&back).filter(|rect| !rect.is_empty()) else {
                    return Ok(());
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
            return Ok(());
        }
        let left = (read.left() - root_x) as u32;
        let top = (read.top() - root_y) as u32;
        let right = (read.right() - root_x) as u32;
        let bottom = (read.bottom() - root_y) as u32;
        let dimensions = (right - left, bottom - top);
        if dimensions.0 == 0 || dimensions.1 == 0 {
            return Ok(());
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
        let limit = device.limits().max_texture_dimension_2d;
        let longest = texture_size.0.max(texture_size.1);
        if longest > limit {
            return Err(Error::PreparedResourceLimit {
                resource: "backdrop copy dimension",
                requested: longest as usize,
                limit: limit as usize,
            });
        }
        let pixels = (texture_size.0 as usize)
            .checked_mul(texture_size.1 as usize)
            .ok_or(Error::PreparedResourceOverflow)?;
        // A resample draws into a texture over the whole pixels the output
        // touches, which a magnifier has far more of than texels it copies;
        // its taps run per pixel of that texture.
        let out_box = Rect::from_ltrb(
            output.left().floor(),
            output.top().floor(),
            output.right().ceil(),
            output.bottom().ceil(),
        );
        let out_size = (out_box.width() as u32, out_box.height() as u32);
        if matches!(op.effect, BackdropEffect::Resample { .. }) {
            let longest = out_size.0.max(out_size.1);
            if longest > limit {
                return Err(Error::PreparedResourceLimit {
                    resource: "backdrop resample dimension",
                    requested: longest as usize,
                    limit: limit as usize,
                });
            }
        }
        let covered = (out_size.0 as usize)
            .checked_mul(out_size.1 as usize)
            .ok_or(Error::PreparedResourceOverflow)?;
        let (effect_work, textures, objects) = match op.effect {
            // Source, H and V textures (or Dual Kawase mips within the same cap).
            BackdropEffect::Blur { sigma, tile_mode } => {
                let (blur_work, subpasses) = crate::filters::blur::blur_sampling_work(
                    sigma[0],
                    sigma[1],
                    tile_mode,
                    texture_size,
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
                    .checked_mul(taps)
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
        // Pool reuse is charged conservatively per operation; the legacy idle pool is excluded.
        resources.reserve_prepared(PreparedCost {
            gpu_bytes: bytes,
            cpu_bytes: 0,
            objects,
        })?;
        let source = resources.layer_texture_pool_mut().acquire(
            texture_size.0,
            texture_size.1,
            surface_format,
        );
        if pad.iter().any(|&texels| texels > 0) {
            // A pooled texture holds an earlier frame's texels: clear the
            // halo to transparent before the copy fills the rest.
            let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("FLUI Backdrop Resample Halo Clear"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: source.view(),
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        }
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: snapshot.unwrap_or(backing),
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: left,
                    y: top,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: source.texture(),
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
        // The filtered texture, its device origin and its size: the composite
        // shows it texel for texel over the output.
        // The filtered textures, the device origin and size of the last: the
        // composite shows it texel for texel over the output. The backdrop
        // binds pooled targets until it is lowered onto the frame graph.
        let (targets, origin, size): (SmallVec<[PooledTexture; 10]>, _, _) = match op.effect {
            BackdropEffect::Blur { sigma, tile_mode } => {
                let targets = crate::filters::blur::blur_target_sizes(
                    sigma[0], sigma[1], tile_mode, dimensions,
                )
                .into_iter()
                .map(|(width, height)| {
                    resources
                        .layer_texture_pool_mut()
                        .acquire(width, height, surface_format)
                })
                .collect::<SmallVec<[PooledTexture; 10]>>();
                let bound = targets
                    .iter()
                    .map(PassTarget::pooled)
                    .collect::<SmallVec<[PassTarget; 10]>>();
                let (_, uniform_pool, profiler) = resources.frame_graph_parts_mut();
                crate::filters::blur::apply_blur(
                    sigma[0],
                    sigma[1],
                    tile_mode,
                    source.view(),
                    read_bounds,
                    self.attachment_origin
                        .offset(i64::from(left), i64::from(top)),
                    dimensions,
                    &bound,
                    crate::filters::blur::BlurEncoder {
                        pipeline: &pipelines.blur,
                        uniform_pool,
                        profiler,
                        device,
                        encoder,
                    },
                );
                (targets, copy_origin, texture_size)
            }
            BackdropEffect::Resample { map, filter } => {
                // From a texel of the output box to the device pixel it
                // covers, through the map, to a texel of the copy.
                let out_origin = glam::DVec2::new(out_box.left(), out_box.top());
                let texel_map = glam::DAffine2::from_translation(-copy_origin)
                    * map
                    * glam::DAffine2::from_translation(out_origin);
                let output = resources.layer_texture_pool_mut().acquire(
                    out_size.0,
                    out_size.1,
                    surface_format,
                );
                crate::filters::resample::apply_resample(
                    texel_map,
                    filter,
                    source.view(),
                    texture_size,
                    // The pad already reads transparent past the attachment.
                    Rect::from_xywh(
                        0.0,
                        0.0,
                        f64::from(texture_size.0),
                        f64::from(texture_size.1),
                    ),
                    &PassTarget::pooled(&output),
                    &pipelines.resample,
                    resources.uniform_pool_mut(),
                    device,
                    encoder,
                );
                (
                    std::iter::once(output).collect::<SmallVec<[PooledTexture; 10]>>(),
                    out_origin,
                    out_size,
                )
            }
        };
        resources.layer_texture_pool_mut().release(source);
        let uv = [
            ((output.left() - origin.x) / f64::from(size.0)) as f32,
            ((output.top() - origin.y) / f64::from(size.1)) as f32,
            ((output.right() - origin.x) / f64::from(size.0)) as f32,
            ((output.bottom() - origin.y) / f64::from(size.1)) as f32,
        ];
        let composited = self.composite_group_texture_mapped(
            targets
                .last()
                .expect("BUG: every backdrop effect writes at least one target")
                .view(),
            crate::replay::GroupCompositeSpec {
                bounds: output,
                uv,
                foreground_sampling: wgpu::FilterMode::Nearest,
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
        );
        for texture in targets {
            resources.layer_texture_pool_mut().release(texture);
        }
        composited
    }
}

/// Backdrops captured for grouped filters within one ordered item list, i.e.
/// one attachment, and one pass of a partial frame. Dropped with the list, so
/// a group never reads another surface's pixels or a later reuse of the same
/// pooled attachment; keyed by pass, because a later pass clears and redraws
/// its own rect after an earlier pass's capture.
#[derive(Default)]
pub(crate) struct BackdropSnapshots {
    captured: Vec<((flui_layer::BackdropGroupKey, u32), PooledTexture)>,
}

impl BackdropSnapshots {
    /// The snapshot of `backing` for `group` in pass `pass`, capturing the
    /// readable attachment (texels `0..extent`) on the group's first read in
    /// that pass.
    #[expect(
        clippy::too_many_arguments,
        reason = "one capture's attachment, extent and format, and the frame resources it is charged to"
    )]
    fn capture(
        &mut self,
        group: &flui_layer::BackdropGroupKey,
        pass: u32,
        backing: &wgpu::Texture,
        extent: (u32, u32),
        format: wgpu::TextureFormat,
        resources: &mut GpuResources,
        encoder: &mut crate::frame::encoder::FrameEncoder,
    ) -> Result<&wgpu::Texture> {
        if let Some(index) = self
            .captured
            .iter()
            .position(|((key, at), _)| key == group && *at == pass)
        {
            return Ok(self.captured[index].1.texture());
        }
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
        let snapshot = resources
            .layer_texture_pool_mut()
            .acquire(extent.0, extent.1, format);
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: backing,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: snapshot.texture(),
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
        let index = self.captured.len();
        self.captured.push(((group.clone(), pass), snapshot));
        Ok(self.captured[index].1.texture())
    }

    pub(crate) fn release(&mut self, pool: &mut crate::resources::texture_pool::TexturePool) {
        for (_, tex) in self.captured.drain(..) {
            pool.release(tex);
        }
    }
}
