//! Post-composition debug overlay pass on [`SurfaceBlitter`] (ADR-0459 §4).
//!
//! Draws `DAMAGE`, `RECORDED` and `LAYER_BOUNDS` marks in one untallied render
//! pass after the frame's closing GPU timestamp, directly into the presented or
//! read-back target in that target's [`OutputEncoding`], never into
//! [`RetainedTarget`](crate::frame::retained_target::RetainedTarget). Any
//! pipeline, reservation or GPU validation failure inside this step is logged on
//! `flui.gpu` and drops the overlay alone, leaving the frame to commit and
//! present.

use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use flui_foundation::DebugOverlays;
use flui_foundation::geometry::Rect;
use flui_layer::DamageRect;

use super::{Asked, PreparedCost, SurfaceBlitter};
use crate::device::domain::PreparedPermit;
use crate::error::{Error, Result};
use crate::frame::damage::OverlayCover;
use crate::frame::encoder::FrameEncoder;
use crate::surface::color::OutputEncoding;

/// Inset border thickness in device pixels for hollow overlay outlines.
const OUTLINE_BORDER_PX: f32 = 2.0;

/// Initial capacity of the persistent overlay instance buffer (32 quads).
const MIN_OVERLAY_BUFFER_QUADS: usize = 32;

/// Upper bound on overlay quads drawn in one frame (768 KiB).
pub(crate) const MAX_OVERLAY_QUADS: usize = 16_384;

const fn srgb_premul(r: u8, g: u8, b: u8, a: u8) -> [f32; 4] {
    let alpha = a as f32 / 255.0;
    [
        (r as f32 / 255.0) * alpha,
        (g as f32 / 255.0) * alpha,
        (b as f32 / 255.0) * alpha,
        alpha,
    ]
}

/// Opaque bright red outline for `DebugOverlays::DAMAGE`.
pub(crate) const DAMAGE_SRGB_PREMUL: [f32; 4] = srgb_premul(255, 56, 56, 255);

/// Opaque sky-blue outline for `DebugOverlays::LAYER_BOUNDS`.
pub(crate) const LAYER_BOUNDS_SRGB_PREMUL: [f32; 4] = srgb_premul(32, 200, 255, 255);

/// Rotating translucent fills for `DebugOverlays::RECORDED` so re-recorded
/// chunks visibly shift colour across frames. Alpha `85` (`1 / 3`) and RGB
/// channels divisible by `3` yield exact `/ 255` premultiplied components.
pub(crate) const RECORDED_PALETTE_SRGB_PREMUL: [[f32; 4]; 6] = [
    srgb_premul(0, 210, 189, 85),
    srgb_premul(255, 180, 0, 85),
    srgb_premul(240, 69, 180, 85),
    srgb_premul(90, 219, 69, 85),
    srgb_premul(144, 99, 255, 85),
    srgb_premul(255, 111, 60, 85),
];

/// Instance payload matching `InstanceInput` in `shaders/effects/debug_overlay.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(super) struct OverlayQuad {
    rect_px: [f32; 4],
    color: [f32; 4],
    params: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<OverlayQuad>() == 48);

/// Cached render pipeline for one output texture format.
pub(super) struct OverlayPipeline {
    pipeline: wgpu::RenderPipeline,
}

/// Which damage rectangles `DebugOverlays::DAMAGE` outlines on this frame.
#[derive(Debug, Clone, Copy)]
pub(crate) enum OverlayDamage<'a> {
    /// No scene damage (an idle overlay toggle).
    None,
    /// The whole target repainted.
    Whole,
    /// Partial damage rectangles.
    Region(&'a [DamageRect]),
}

/// Inputs to one frame's post-composition debug overlay pass.
#[derive(Clone, Copy)]
pub(crate) struct OverlayPass<'a> {
    pub(crate) overlays: DebugOverlays,
    pub(crate) recorded_tint_phase: u8,
    pub(crate) damage: OverlayDamage<'a>,
    pub(crate) recorded: &'a [DamageRect],
    pub(crate) layer_bounds: &'a [DamageRect],
    pub(crate) surface_view: &'a wgpu::TextureView,
    pub(crate) surface_format: wgpu::TextureFormat,
    pub(crate) size: (u32, u32),
    pub(crate) output: OutputEncoding,
}

/// Outcome of encoding the post-composition overlay pass: never an error,
/// because overlay failures drop only the overlay (ADR-0459 §4).
pub(crate) struct OverlayEncoded {
    pub(crate) permit: Option<Arc<PreparedPermit>>,
    pub(crate) cover: OverlayCover,
    pub(crate) drew_recorded: bool,
}

impl SurfaceBlitter {
    /// Prebuilds the debug-overlay pipeline for `format` outside any frame so
    /// enabling overlays on a slot does not count as an on-frame pipeline build.
    pub(crate) fn warm_overlay_format(&mut self, format: wgpu::TextureFormat) {
        let domain = Arc::clone(&self.domain);
        let _ = scoped_gpu_step(&domain, || self.try_overlay_pipeline(format, Asked::Ahead));
    }

    /// Evicts cached overlay pipelines and arms a one-shot GPU validation
    /// failure on the next debug-overlay draw so a test can prove the frame's
    /// error scope and commit survive (ADR-0459 §4, ADR-0460 §1).
    #[cfg(feature = "testing")]
    pub(crate) fn refuse_next_overlay_pipeline(&mut self) {
        self.overlay_pipelines.clear();
        self.refuse_next_overlay = true;
    }

    /// Encodes the active debug overlays onto `pass_input.surface_view` in one
    /// untallied render pass. Any failure logs to `flui.gpu` and drops the
    /// overlay alone.
    pub(crate) fn encode_debug_overlay(
        &mut self,
        pass_input: OverlayPass<'_>,
        encoder: &mut FrameEncoder,
    ) -> OverlayEncoded {
        match self.try_encode_debug_overlay(pass_input, encoder) {
            Ok(encoded) => encoded,
            Err(error) => {
                tracing::warn!(
                    target: "flui.gpu",
                    event = "debug_overlay_dropped",
                    %error,
                    "debug overlay failed to draw; presenting the frame without it"
                );
                OverlayEncoded {
                    permit: None,
                    cover: OverlayCover::None,
                    drew_recorded: false,
                }
            }
        }
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "texture dimensions are bounded by wgpu's 2D texture limit (<= 16384), exact in f32"
    )]
    fn try_encode_debug_overlay(
        &mut self,
        pass_input: OverlayPass<'_>,
        encoder: &mut FrameEncoder,
    ) -> Result<OverlayEncoded> {
        let (width, height) = pass_input.size;
        if width == 0 || height == 0 || pass_input.overlays.is_empty() {
            return Ok(OverlayEncoded {
                permit: None,
                cover: OverlayCover::None,
                drew_recorded: false,
            });
        }

        let inv_w = 1.0 / (width as f32);
        let inv_h = 1.0 / (height as f32);
        self.overlay_scratch.clear();
        let mut cover = OverlayCover::None;
        let mut drew_recorded = false;

        let push_quad = |scratch: &mut Vec<OverlayQuad>,
                         rect: DamageRect,
                         color: [f32; 4],
                         border_px: f32|
         -> Result<()> {
            if scratch.len() >= MAX_OVERLAY_QUADS {
                return Err(Error::PreparedResourceLimit {
                    resource: "debug overlay quads",
                    requested: scratch.len().saturating_add(1),
                    limit: MAX_OVERLAY_QUADS,
                });
            }
            scratch
                .try_reserve(1)
                .map_err(|source| Error::PreparedResourceAllocation {
                    resource: "debug overlay quads",
                    source,
                })?;
            scratch.push(OverlayQuad {
                rect_px: [
                    rect.left() as f32,
                    rect.top() as f32,
                    rect.right() as f32,
                    rect.bottom() as f32,
                ],
                color,
                params: [border_px, inv_w, inv_h, 0.0],
            });
            Ok(())
        };

        if pass_input.overlays.contains(DebugOverlays::RECORDED) && !pass_input.recorded.is_empty()
        {
            let srgb = RECORDED_PALETTE_SRGB_PREMUL
                [usize::from(pass_input.recorded_tint_phase) % RECORDED_PALETTE_SRGB_PREMUL.len()];
            let tinted = pass_input.output.encode_premultiplied(srgb);
            for &rect in pass_input.recorded {
                push_quad(&mut self.overlay_scratch, rect, tinted, 0.0)?;
                cover.push(rect);
                drew_recorded = true;
            }
        }

        if pass_input.overlays.contains(DebugOverlays::LAYER_BOUNDS)
            && !pass_input.layer_bounds.is_empty()
        {
            let color = pass_input
                .output
                .encode_premultiplied(LAYER_BOUNDS_SRGB_PREMUL);
            for &rect in pass_input.layer_bounds {
                push_quad(&mut self.overlay_scratch, rect, color, OUTLINE_BORDER_PX)?;
                cover.push(rect);
            }
        }

        if pass_input.overlays.contains(DebugOverlays::DAMAGE) {
            let color = pass_input.output.encode_premultiplied(DAMAGE_SRGB_PREMUL);
            match pass_input.damage {
                OverlayDamage::None => {}
                OverlayDamage::Whole => {
                    let whole_rect = Rect::from_xywh(0.0, 0.0, f64::from(width), f64::from(height));
                    if let Ok(Some(rect)) = DamageRect::try_enclosing(whole_rect, (width, height)) {
                        push_quad(&mut self.overlay_scratch, rect, color, OUTLINE_BORDER_PX)?;
                        cover = OverlayCover::Full;
                    }
                }
                OverlayDamage::Region(rects) => {
                    for &rect in rects {
                        push_quad(&mut self.overlay_scratch, rect, color, OUTLINE_BORDER_PX)?;
                        cover.push(rect);
                    }
                }
            }
        }

        if self.overlay_scratch.is_empty() {
            return Ok(OverlayEncoded {
                permit: None,
                cover: OverlayCover::None,
                drew_recorded: false,
            });
        }

        let quad_count = self.overlay_scratch.len();
        let byte_len = quad_count
            .checked_mul(std::mem::size_of::<OverlayQuad>())
            .ok_or(Error::PreparedResourceOverflow)?;
        let byte_len_u64 = u64::try_from(byte_len).map_err(|_| Error::PreparedResourceOverflow)?;
        let instance_count =
            u32::try_from(quad_count).map_err(|_| Error::PreparedResourceOverflow)?;

        let permit = self.domain.reserve(PreparedCost::objects(1))?;
        let domain = Arc::clone(&self.domain);
        let surface_format = pass_input.surface_format;
        let surface_view = pass_input.surface_view;
        let had_buffer = self.overlay_buffer.as_ref().map(|(_, cap)| *cap);
        let had_pipeline = self.overlay_pipelines.contains_key(&surface_format);

        let (step_result, gpu_fault) =
            scoped_gpu_step(&domain, || -> Result<wgpu::CommandBuffer> {
                let buffer = self.ensure_overlay_buffer(quad_count)?;
                domain.queue().write_buffer(
                    &buffer,
                    0,
                    bytemuck::cast_slice(&self.overlay_scratch),
                );
                // `Asked::Ahead` keeps any fallback overlay pipeline build after a
                // critical memory trim out of `RasterCounters::pipeline_builds`
                // (ADR-0459 §4 non-perturbation).
                let pipeline = self
                    .try_overlay_pipeline(surface_format, Asked::Ahead)?
                    .pipeline
                    .clone();

                Ok(encoder.encode_isolated_untallied_pass(
                    "Debug Overlay Encoder",
                    &wgpu::RenderPassDescriptor {
                        label: Some("Debug Overlay Pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: surface_view,
                            resolve_target: None,
                            depth_slice: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Load,
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    },
                    |pass| {
                        pass.set_pipeline(&pipeline);
                        pass.set_vertex_buffer(0, buffer.slice(0..byte_len_u64));
                        pass.draw(0..6, 0..instance_count);
                    },
                ))
            });

        if let Some(reason) = gpu_fault {
            if self.overlay_buffer.as_ref().map(|(_, cap)| *cap) != had_buffer {
                self.overlay_buffer = None;
            }
            if !had_pipeline {
                self.overlay_pipelines.remove(&surface_format);
            }
            return Err(Error::InvalidRenderTarget { reason });
        }

        let overlay_cmd = step_result?;
        encoder.push_trailing_untallied(overlay_cmd);

        Ok(OverlayEncoded {
            permit: Some(permit),
            cover,
            drew_recorded,
        })
    }

    fn ensure_overlay_buffer(&mut self, quads: usize) -> Result<wgpu::Buffer> {
        let target_quads = quads
            .max(MIN_OVERLAY_BUFFER_QUADS)
            .checked_next_power_of_two()
            .ok_or(Error::PreparedResourceOverflow)?;
        let target_bytes = u64::try_from(
            target_quads
                .checked_mul(std::mem::size_of::<OverlayQuad>())
                .ok_or(Error::PreparedResourceOverflow)?,
        )
        .map_err(|_| Error::PreparedResourceOverflow)?;

        if let Some((buffer, capacity)) = &self.overlay_buffer
            && *capacity >= target_bytes
        {
            return Ok(buffer.clone());
        }

        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Debug Overlay Instance Buffer"),
            size: target_bytes,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.overlay_buffer = Some((buffer.clone(), target_bytes));
        Ok(buffer)
    }

    #[cfg_attr(
        not(feature = "testing"),
        expect(
            clippy::unnecessary_wraps,
            reason = "fault injection under `testing` returns `Err`; GPU creation faults are caught by `scoped_gpu_step`"
        )
    )]
    fn try_overlay_pipeline(
        &mut self,
        format: wgpu::TextureFormat,
        asked: Asked,
    ) -> Result<&mut OverlayPipeline> {
        #[cfg(feature = "testing")]
        if std::mem::take(&mut self.refuse_next_overlay) {
            let _faulty = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Injected Faulty Debug Overlay Buffer"),
                size: 0,
                usage: wgpu::BufferUsages::empty(),
                mapped_at_creation: false,
            });
            return Err(Error::InvalidRenderTarget {
                reason: "debug overlay pipeline refused",
            });
        }

        if !self.overlay_pipelines.contains_key(&format) {
            let device = &self.device;
            let gpu = super::creator(device, self.driver_cache.as_ref(), &self.demanded, asked);
            let built = build_overlay_pipeline(device, &gpu, format);
            self.overlay_pipelines.insert(format, built);
        }
        Ok(self
            .overlay_pipelines
            .get_mut(&format)
            .expect("BUG: overlay pipeline inserted above"))
    }
}

fn build_overlay_pipeline(
    device: &wgpu::Device,
    gpu: &crate::pipelines::PipelineDevice<'_>,
    format: wgpu::TextureFormat,
) -> OverlayPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("Debug Overlay Pipeline Layout"),
        bind_group_layouts: &[],
        immediate_size: 0,
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Debug Overlay Shader"),
        source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(crate::shaders::DEBUG_OVERLAY)),
    });
    let attributes = [
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x4,
            offset: 0,
            shader_location: 0,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x4,
            offset: 16,
            shader_location: 1,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x4,
            offset: 32,
            shader_location: 2,
        },
    ];
    let pipeline = gpu.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Debug Overlay Pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<OverlayQuad>() as wgpu::BufferAddress,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &attributes,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    });
    OverlayPipeline { pipeline }
}

/// Isolates every GPU call of an overlay draw (buffer allocation, `write_buffer`,
/// pipeline build and isolated command-buffer encoding) from the enclosing
/// frame's [`FrameSubmissionScope`](crate::device::domain::FrameSubmissionScope)
/// across both native (`push_error_scope` for all three `ErrorFilter`s plus
/// [`FrameErrors::divert`](crate::device::frame_errors::FrameErrors::divert))
/// and `wasm32` WebGL2 (`FrameErrors::divert`).
fn scoped_gpu_step<R>(
    domain: &crate::device::domain::DeviceDomain,
    call: impl FnOnce() -> R,
) -> (R, Option<&'static str>) {
    let diverted = domain.frame_errors().divert();
    #[cfg(not(target_arch = "wasm32"))]
    let scoped = {
        let device = domain.device();
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let out = call();
        let internal_err = pollster::block_on(internal.pop());
        let oom_err = pollster::block_on(oom.pop());
        let val_err = pollster::block_on(validation.pop());
        let reason = oom_err
            .or(val_err)
            .or(internal_err)
            .map(|error| match error {
                wgpu::Error::OutOfMemory { .. } => "debug overlay GPU out of memory",
                wgpu::Error::Validation { .. } => "debug overlay GPU validation failed",
                wgpu::Error::Internal { .. } => "debug overlay GPU internal error",
            });
        (out, reason)
    };
    #[cfg(target_arch = "wasm32")]
    let scoped = (call(), None);

    let diverted_reason = diverted.close().map(|captured| match captured.fault {
        flui_foundation::GpuFault::OutOfMemory => "debug overlay GPU out of memory",
        flui_foundation::GpuFault::Validation => "debug overlay GPU validation failed",
        _ => "debug overlay GPU internal error",
    });
    (scoped.0, scoped.1.or(diverted_reason))
}
