//! Painter's-order Early-Z fast path for unclipped, single-scissor segments.
//!
//! Strictly opaque, pixel-aligned axis-aligned rectangles are assigned
//! monotonically decreasing depth values in `(0.0, 1.0)` and submitted
//! front-to-back in a single compact 36-byte instanced draw so hardware Hi-Z
//! rejects occluded fragments before running a fragment shader. Non-opaque
//! axis-aligned rounded/translucent rectangles (52-byte compact instances),
//! glyphs (48-byte compact instances), and SrcOver quad linear gradients follow
//! in depth-tested order whenever those non-opaque families do not interleave.

use super::{
    Arc, DrawRun, DrawSegment, GpuResources, PipelineSet, ScissorRect, clamp_scissor_to_attachment,
};

fn is_strictly_opaque_rect(inst: &crate::record::instancing::RectInstance) -> bool {
    inst.color[3] >= 1.0
        && inst.corner_radii == [0.0; 4]
        && inst.transform == [1.0, 0.0, 0.0, 1.0]
        && inst.transform_translate[0] == 0.0
        && inst.transform_translate[1] == 0.0
        && inst.clip_id == 0
        && inst.bounds[0].fract() == 0.0
        && inst.bounds[1].fract() == 0.0
        && inst.bounds[2].fract() == 0.0
        && inst.bounds[3].fract() == 0.0
        && inst.bounds[2] > 0.0
        && inst.bounds[3] > 0.0
}

fn is_compact_rounded_rect(inst: &crate::record::instancing::RectInstance) -> bool {
    inst.transform == [1.0, 0.0, 0.0, 1.0]
        && inst.transform_translate[0] == 0.0
        && inst.transform_translate[1] == 0.0
        && inst.clip_id == 0
        && inst.shape_flags == 0
}

fn is_compact_circle(inst: &crate::record::instancing::CircleInstance) -> bool {
    inst.clip_id == 0
        && inst.transform[1] == 0.0
        && inst.transform[2] == 0.0
        && inst.transform[0] > 0.0
        && inst.transform[3] > 0.0
        && (inst.center_radius[2] * (inst.transform[0] - inst.transform[3])).abs() <= 1e-3
        && inst.center_radius[0] == 0.0
        && inst.center_radius[1] == 0.0
}

const FAMILY_ROUNDED: u8 = 0;
const FAMILY_GLYPH: u8 = 1;
const FAMILY_LINEAR: u8 = 2;
const FAMILY_CIRCLE: u8 = 3;

impl super::GpuReplay {
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors flush_segment's disjoint GPU state borrows"
    )]
    pub(super) fn try_flush_segment_early_z(
        &mut self,
        segment: &DrawSegment,
        viewport_size: (u32, u32),
        device: &Arc<wgpu::Device>,
        queue: &Arc<wgpu::Queue>,
        pipelines: &PipelineSet,
        resources: &mut GpuResources,
        encoder: &mut crate::frame::encoder::FrameEncoder,
        view: &wgpu::TextureView,
        initial_load: wgpu::LoadOp<wgpu::Color>,
    ) -> crate::error::Result<bool> {
        if std::env::var_os("FLUI_DIAG_NO_EARLY_Z").is_some() {
            return Ok(false);
        }
        if segment.rect_batch.is_empty()
            || !segment.clip_table.is_unclipped_only()
            || (segment.rect_batch.len() < 4 && segment.runs.len() < 2)
        {
            return Ok(false);
        }
        // Must be all-unclipped, Rect (opaque sharp or compact rounded/translucent) +
        // non-interleaving Glyph / SrcOver quad LinearGradient, with a single uniform scissor.
        let mut common_scissor: Option<ScissorRect> = None;
        let mut has_linear = false;
        let mut family_order = [0u8; 4];
        let mut family_count = 0usize;
        let mut seen_family = [false; 4];
        let mut current_family: Option<u8> = None;

        let mut note_family = |family: u8| -> bool {
            if current_family != Some(family) {
                if seen_family[family as usize] {
                    return false;
                }
                seen_family[family as usize] = true;
                family_order[family_count] = family;
                family_count += 1;
                current_family = Some(family);
            }
            true
        };

        for run in &segment.runs {
            if !run.clip.is_empty() || super::coverage::run_needs_portable(device, segment, run) {
                return Ok(false);
            }
            match &run.kind {
                DrawRun::Rect(range) => {
                    let mut run_has_non_opaque = false;
                    for inst in &segment.rect_batch.instances[range.clone()] {
                        if is_strictly_opaque_rect(inst) {
                            continue;
                        }
                        if !is_compact_rounded_rect(inst) {
                            return Ok(false);
                        }
                        run_has_non_opaque = true;
                    }
                    if run_has_non_opaque && !note_family(FAMILY_ROUNDED) {
                        return Ok(false);
                    }
                }
                DrawRun::Circle(range) => {
                    if !segment.circle_batch.instances[range.clone()]
                        .iter()
                        .all(is_compact_circle)
                    {
                        return Ok(false);
                    }
                    if !note_family(FAMILY_CIRCLE) {
                        return Ok(false);
                    }
                }
                DrawRun::Glyph(_) => {
                    if !note_family(FAMILY_GLYPH) {
                        return Ok(false);
                    }
                }
                DrawRun::LinearGradient(_) => {
                    has_linear = true;
                    if !note_family(FAMILY_LINEAR) {
                        return Ok(false);
                    }
                }
                _ => return Ok(false),
            }
        }
        for run in &segment.linear_gradient_runs {
            if run.blend != flui_painting::paint::BlendMode::SrcOver || run.mesh.is_some() {
                return Ok(false);
            }
            match common_scissor {
                None => common_scissor = Some(run.scissor),
                Some(s) if s != run.scissor => return Ok(false),
                _ => {}
            }
        }
        for region in &segment.rect_scissors {
            match common_scissor {
                None => common_scissor = Some(region.scissor),
                Some(s) if s != region.scissor => return Ok(false),
                _ => {}
            }
        }
        for region in &segment.glyph_scissors {
            match common_scissor {
                None => common_scissor = Some(region.scissor),
                Some(s) if s != region.scissor => return Ok(false),
                _ => {}
            }
        }
        for region in &segment.circle_scissors {
            match common_scissor {
                None => common_scissor = Some(region.scissor),
                Some(s) if s != region.scissor => return Ok(false),
                _ => {}
            }
        }
        // Compact 48-byte glyph shader assumes axis-aligned unclipped glyphs
        // and standard 4-texel MSDF distance range (`atlas[3] == 4.0` when `page == 3`).
        if !segment.glyph_batch.instances.iter().all(|g| {
            g.clip_id == 0
                && g.transform == [1.0, 0.0, 0.0, 1.0]
                && g.origin[0] == 0.0
                && g.origin[1] == 0.0
                && (g.atlas[2] != 3.0 || (g.atlas[3] - 4.0).abs() < 1e-4)
        }) {
            return Ok(false);
        }
        let scissor = common_scissor.flatten();
        let (vp_w, vp_h) = viewport_size;
        let clamped = match scissor {
            Some((sx, sy, sw, sh)) => {
                clamp_scissor_to_attachment(sx, sy, sw, sh, vp_w, vp_h, self.attachment_origin)
            }
            None => Some((0, 0, vp_w, vp_h)),
        };
        let Some(scissor_rect) = clamped else {
            return Ok(false);
        };

        self.prepare_viewport_binding(device, pipelines, resources)?;

        let stop_binding = if has_linear {
            let stops = bytemuck::cast_slice(&segment.current_gradient_stops);
            if stops.is_empty() {
                None
            } else {
                let max_rows = device.limits().max_texture_dimension_2d;
                let Some(rows) = crate::pipelines::set::gradient_stop_rows(stops.len(), max_rows)
                else {
                    return Err(crate::error::Error::PreparedResourceLimit {
                        resource: "gradient stop bytes",
                        requested: stops.len(),
                        limit: max_rows as usize * crate::pipelines::set::GRADIENT_STOP_ROW_BYTES,
                    });
                };
                resources.reserve_prepared(crate::device::domain::PreparedCost {
                    gpu_bytes: rows as usize * crate::pipelines::set::GRADIENT_STOP_ROW_BYTES,
                    cpu_bytes: stops.len(),
                    objects: 2,
                })?;
                Some(self.prepare_pooled_gradient_bind_group(device, queue, pipelines, stops, rows))
            }
        } else {
            None
        };

        // Assign monotonic decreasing Z values in (0.0, 1.0) in painter's order.
        let total_steps = segment.rect_batch.len() + segment.runs.len();
        let denom = (total_steps + 2) as f32;
        self.z_opaque_rects.clear();
        self.z_rounded_rects.clear();
        self.z_circles.clear();
        self.z_glyphs.clear();
        self.z_linear_gradients.clear();
        let mut step = 0usize;
        for run in &segment.runs {
            match &run.kind {
                DrawRun::Rect(range) => {
                    for inst in &segment.rect_batch.instances[range.clone()] {
                        step += 1;
                        let z = 1.0 - (step as f32) / denom;
                        if is_strictly_opaque_rect(inst) {
                            self.z_opaque_rects.push(
                                crate::record::instancing::CompactOpaqueRectInstance {
                                    bounds: inst.bounds,
                                    color: inst.color,
                                    depth_z: z,
                                },
                            );
                        } else {
                            self.z_rounded_rects.push(
                                crate::record::instancing::CompactRoundedRectInstance {
                                    bounds: inst.bounds,
                                    color: inst.color,
                                    corner_radii: inst.corner_radii,
                                    depth_z: z,
                                },
                            );
                        }
                    }
                }
                DrawRun::Circle(range) => {
                    step += 1;
                    let z = 1.0 - (step as f32) / denom;
                    for inst in &segment.circle_batch.instances[range.clone()] {
                        self.z_circles
                            .push(crate::record::instancing::CompactCircleInstance {
                                center_radius_z: [
                                    inst.transform_translate[0],
                                    inst.transform_translate[1],
                                    inst.center_radius[2] * inst.transform[0],
                                    z,
                                ],
                                color: inst.color,
                            });
                    }
                }
                DrawRun::Glyph(range) => {
                    step += 1;
                    let z = 1.0 - (step as f32) / denom;
                    for inst in &segment.glyph_batch.instances[range.clone()] {
                        self.z_glyphs
                            .push(crate::record::instancing::CompactGlyphInstance {
                                dst_rect: inst.dst_rect,
                                atlas_z: [inst.atlas[0], inst.atlas[1], inst.atlas[2], z],
                                color: inst.color,
                            });
                    }
                }
                DrawRun::LinearGradient(range) => {
                    step += 1;
                    let z = 1.0 - (step as f32) / denom;
                    for inst in &segment.linear_gradient_batch.instances[range.clone()] {
                        let mut copy = *inst;
                        copy.transform_translate[2] = z;
                        self.z_linear_gradients.push(copy);
                    }
                }
                _ => unreachable!(),
            }
        }
        // Front-to-back order for strictly opaque rects: hardware Hi-Z rejects
        // all occluded fragments before running a single fragment shader.
        self.z_opaque_rects.reverse();

        let rect_buffer = (!self.z_opaque_rects.is_empty()).then(|| {
            resources
                .buffer_pool_mut()
                .acquire_vertex_buffer_with_belt(
                    device,
                    encoder.untallied(),
                    "Early-Z Opaque Rects",
                    bytemuck::cast_slice(&self.z_opaque_rects),
                )
                .clone()
        });
        let rounded_buffer = (!self.z_rounded_rects.is_empty()).then(|| {
            resources
                .buffer_pool_mut()
                .acquire_vertex_buffer_with_belt(
                    device,
                    encoder.untallied(),
                    "Early-Z Rounded Rects",
                    bytemuck::cast_slice(&self.z_rounded_rects),
                )
                .clone()
        });
        let circle_buffer = (!self.z_circles.is_empty()).then(|| {
            resources
                .buffer_pool_mut()
                .acquire_vertex_buffer_with_belt(
                    device,
                    encoder.untallied(),
                    "Early-Z Circles",
                    bytemuck::cast_slice(&self.z_circles),
                )
                .clone()
        });
        let glyph_buffer = (!self.z_glyphs.is_empty()).then(|| {
            resources
                .buffer_pool_mut()
                .acquire_vertex_buffer_with_belt(
                    device,
                    encoder.untallied(),
                    "Early-Z Glyphs",
                    bytemuck::cast_slice(&self.z_glyphs),
                )
                .clone()
        });
        let linear_buffer = (!self.z_linear_gradients.is_empty()).then(|| {
            resources
                .buffer_pool_mut()
                .acquire_vertex_buffer_with_belt(
                    device,
                    encoder.untallied(),
                    "Early-Z Linear Gradients",
                    bytemuck::cast_slice(&self.z_linear_gradients),
                )
                .clone()
        });

        let needs_depth = match &self.depth_texture {
            Some((size, _, _)) => *size != viewport_size,
            None => true,
        };
        if needs_depth {
            let depth_bytes = (vp_w.max(1) as usize)
                .saturating_mul(vp_h.max(1) as usize)
                .saturating_mul(4);
            if resources
                .reserve_prepared(crate::device::domain::PreparedCost {
                    gpu_bytes: depth_bytes,
                    cpu_bytes: 0,
                    objects: 2,
                })
                .is_err()
            {
                // Tight prepared budget cannot admit a depth attachment: fall
                // back cleanly to the non-depth ordered path.
                return Ok(false);
            }
            let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Early-Z Depth Buffer"),
                size: wgpu::Extent3d {
                    width: vp_w.max(1),
                    height: vp_h.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Depth32Float,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());
            self.depth_texture = Some((viewport_size, depth_tex, depth_view));
        }
        let (_, _, depth_view) = self
            .depth_texture
            .as_ref()
            .expect("BUG: depth texture initialized above");

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Ordered Geometry Runs (Early-Z)"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: initial_load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_viewport(0.0, 0.0, vp_w as f32, vp_h as f32, 0.0, 1.0);
        pass.set_scissor_rect(
            scissor_rect.0,
            scissor_rect.1,
            scissor_rect.2,
            scissor_rect.3,
        );
        pass.set_bind_group(0, &self.viewport_bind_group, &[]);
        pass.set_vertex_buffer(0, self.unit_quad_buffer.slice(..));
        pass.set_index_buffer(
            self.unit_quad_index_buffer.slice(..),
            wgpu::IndexFormat::Uint16,
        );

        // Pass 1: Front-to-back strictly opaque rects (depth writes enabled).
        if let Some(rect_buf) = &rect_buffer {
            pass.set_pipeline(&pipelines.instanced_rect_opaque_z);
            pass.set_vertex_buffer(1, rect_buf.slice(..));
            pass.draw_indexed(0..6, 0, 0..self.z_opaque_rects.len() as u32);
        }

        // Pass 2: Non-opaque families depth-tested against opaque rects, in their
        // relative painter's order.
        for &family in &family_order[..family_count] {
            match family {
                FAMILY_ROUNDED => {
                    if let Some(rounded_buf) = &rounded_buffer {
                        pass.set_pipeline(&pipelines.instanced_rrect_unclipped_z);
                        pass.set_vertex_buffer(1, rounded_buf.slice(..));
                        pass.draw_indexed(0..6, 0, 0..self.z_rounded_rects.len() as u32);
                    }
                }
                FAMILY_CIRCLE => {
                    if let Some(circle_buf) = &circle_buffer {
                        pass.set_pipeline(&pipelines.instanced_circle_unclipped_z);
                        pass.set_vertex_buffer(1, circle_buf.slice(..));
                        pass.draw_indexed(0..6, 0, 0..self.z_circles.len() as u32);
                    }
                }
                FAMILY_GLYPH => {
                    if let (Some(glyph_buf), Some(glyph_bg)) =
                        (&glyph_buffer, &self.glyph_bind_group)
                    {
                        pass.set_pipeline(&pipelines.instanced_glyph_unclipped_z);
                        pass.set_bind_group(1, glyph_bg, &[]);
                        pass.set_vertex_buffer(1, glyph_buf.slice(..));
                        pass.draw_indexed(0..6, 0, 0..self.z_glyphs.len() as u32);
                    }
                }
                FAMILY_LINEAR => {
                    if let (Some(linear_buf), Some(stops_bg)) = (&linear_buffer, &stop_binding) {
                        pass.set_pipeline(&pipelines.linear_gradient_unclipped_z);
                        pass.set_bind_group(1, stops_bg, &[]);
                        pass.set_vertex_buffer(1, linear_buf.slice(..));
                        pass.draw_indexed(0..6, 0, 0..self.z_linear_gradients.len() as u32);
                    }
                }
                _ => unreachable!(),
            }
        }
        Ok(true)
    }
}
