//! The identity presentation path: a retained intermediate image reaches a
//! surface texture by a direct copy when format and extent match, and
//! otherwise through one fullscreen blit pipeline per swapchain format
//! (`encode_presentation`, `blit_to_surface`). A surface whose colour is not
//! plain sRGB goes through `blit::transform` instead.

use super::{PreparedCost, Result};

use std::sync::Arc;

use super::{BlitPipeline, SurfaceBlitter};
use crate::frame::clear::ClearColor;
use crate::surface::color::OutputEncoding;

impl SurfaceBlitter {
    /// Presents a retained image into the allocation backing its default view.
    /// Equal color formats and extents can copy their bytes directly; the
    /// shader route retains format conversion and scaling for other targets.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn present_to_surface(
        &mut self,
        retained: &wgpu::Texture,
        surface: &wgpu::Texture,
        view: &wgpu::TextureView,
        output: OutputEncoding,
    ) -> Result<()> {
        let mut encoder = crate::frame::encoder::FrameEncoder::new(&self.device, None);
        let permit = self.encode_presentation(
            retained,
            surface,
            view,
            (output, ClearColor::default()),
            &mut encoder,
        )?;
        self.domain
            .submit(self.domain.prepare(encoder.finish(), vec![permit])?)?;
        Ok(())
    }

    /// Writes `retained` to the surface, converting its colours when `output`
    /// asks for it, inside the frame's presentation debug group. A blit
    /// clears the surface to `clear`, the frame's clear colour, before it
    /// draws (ADR-0469 §2).
    pub(crate) fn encode_presentation(
        &mut self,
        retained: &wgpu::Texture,
        surface: &wgpu::Texture,
        view: &wgpu::TextureView,
        (output, clear): (OutputEncoding, ClearColor),
        encoder: &mut crate::frame::encoder::FrameEncoder,
    ) -> Result<Arc<crate::device::domain::PreparedPermit>> {
        encoder.with_debug_group("FLUI Present", |encoder| {
            self.encode_presentation_in_group(retained, surface, view, (output, clear), encoder)
        })
    }

    fn encode_presentation_in_group(
        &mut self,
        retained: &wgpu::Texture,
        surface: &wgpu::Texture,
        view: &wgpu::TextureView,
        (output, clear): (OutputEncoding, ClearColor),
        encoder: &mut crate::frame::encoder::FrameEncoder,
    ) -> Result<Arc<crate::device::domain::PreparedPermit>> {
        if let OutputEncoding::Transform(transform) = output {
            return self.encode_transform_blit(
                retained,
                view,
                (surface.format(), clear),
                transform,
                encoder,
            );
        }
        let can_copy = retained.format() == surface.format()
            && retained.size() == surface.size()
            && retained.dimension() == wgpu::TextureDimension::D2
            && surface.dimension() == wgpu::TextureDimension::D2
            && retained.sample_count() == 1
            && surface.sample_count() == 1
            && retained.usage().contains(wgpu::TextureUsages::COPY_SRC)
            && surface.usage().contains(wgpu::TextureUsages::COPY_DST);
        if !can_copy {
            return self.encode_blit(retained, view, (surface.format(), clear), encoder);
        }
        self.domain.poll()?;
        let permit = self.domain.reserve(PreparedCost {
            objects: 1,
            ..PreparedCost::default()
        })?;
        encoder.copy_texture_to_texture(
            retained.as_image_copy(),
            surface.as_image_copy(),
            surface.size(),
        );
        Ok(permit)
    }

    /// Lazily create (and cache) the fullscreen blit pipeline.
    ///
    /// The pipeline samples the intermediate texture with nearest-neighbour
    /// filtering and overwrites the surface with no blend equation.  Calling
    /// this more than once is a no-op after the first build.
    pub(super) fn blit_pipeline(
        &mut self,
        surface_format: wgpu::TextureFormat,
        asked: super::Asked,
    ) -> &mut BlitPipeline {
        if !self.blit_pipelines.contains_key(&surface_format) {
            tracing::debug!("Creating intermediate-blit pipeline");

            let bind_group_layout =
                self.device
                    .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                        label: Some("Blit Bind Group Layout"),
                        entries: &[
                            // @group(0) @binding(0) — intermediate texture.
                            // `filterable: false` matches the NonFiltering sampler
                            // at binding 1; the blit uses Nearest and must not
                            // over-declare the sampling contract.
                            wgpu::BindGroupLayoutEntry {
                                binding: 0,
                                visibility: wgpu::ShaderStages::FRAGMENT,
                                ty: wgpu::BindingType::Texture {
                                    sample_type: wgpu::TextureSampleType::Float {
                                        filterable: false,
                                    },
                                    view_dimension: wgpu::TextureViewDimension::D2,
                                    multisampled: false,
                                },
                                count: None,
                            },
                            // @group(0) @binding(1) — nearest-neighbour sampler.
                            // NonFiltering matches the Nearest FilterMode used in
                            // `blit_to_surface` and mirrors `advanced_blend/pipeline.rs`.
                            wgpu::BindGroupLayoutEntry {
                                binding: 1,
                                visibility: wgpu::ShaderStages::FRAGMENT,
                                ty: wgpu::BindingType::Sampler(
                                    wgpu::SamplerBindingType::NonFiltering,
                                ),
                                count: None,
                            },
                        ],
                    });

            let pipeline_layout =
                self.device
                    .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some("Blit Pipeline Layout"),
                        bind_group_layouts: &[Some(&bind_group_layout)],
                        immediate_size: 0,
                    });

            let shader_module = self
                .device
                .create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("Blit Shader"),
                    source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(
                        crate::shaders::BLIT,
                    )),
                });

            let pipeline = super::creator(
                &self.device,
                self.driver_cache.as_ref(),
                &self.demanded,
                asked,
            )
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Intermediate Blit Pipeline"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader_module,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader_module,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: surface_format,
                        // No blend: every surface texel is replaced by the
                        // intermediate. Any blend
                        // equation would composite over the cleared surface
                        // and would not be pixel-identical to a direct render.
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: None,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    unclipped_depth: false,
                    conservative: false,
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            });

            let _ = self.blit_pipelines.insert(
                surface_format,
                BlitPipeline {
                    pipeline,
                    bind_group_layout,
                    cached_bind_groups: crate::resources::small_lru::SmallLru::new(),
                },
            );
        }
        self.blit_pipelines
            .get_mut(&surface_format)
            .expect("BUG: the pipeline of this format was inserted above")
    }

    /// Blit the intermediate texture 1:1 onto the swapchain surface view.
    ///
    /// Used by every retained frame (a partial one, and every frame on a
    /// surface without COPY_SRC): after all frame passes have rendered into
    /// the retained target, this method copies it onto the real surface
    /// without any blend equation (Replace/Copy semantics).
    ///
    /// # Arguments
    ///
    /// * `intermediate_texture` — the retained target holding the
    ///   fully-rendered frame.
    /// * `surface_view` — the swapchain view to write into.
    /// * `surface_format` — the swapchain surface format.
    // `pub` under `testing`: the `render_throughput` bench measures the
    // retained-target blit. Private otherwise.
    #[cfg_attr(
        not(feature = "testing"),
        expect(
            unreachable_pub,
            reason = "`flui_engine::testing` re-exports it only under `testing`, for the benches"
        )
    )]
    /// # Errors
    /// Returns admission, submission-backpressure or device-progress failures.
    #[cfg(feature = "testing")]
    pub fn blit_to_surface(
        &mut self,
        intermediate_texture: &wgpu::Texture,
        surface_view: &wgpu::TextureView,
        surface_format: wgpu::TextureFormat,
    ) -> Result<()> {
        let mut encoder = crate::frame::encoder::FrameEncoder::new(
            &self.device,
            Some("Intermediate Blit Encoder"),
        );
        let permit = self.encode_blit(
            intermediate_texture,
            surface_view,
            (surface_format, ClearColor::default()),
            &mut encoder,
        )?;
        self.domain
            .submit(self.domain.prepare(encoder.finish(), vec![permit])?)?;
        Ok(())
    }

    fn encode_blit(
        &mut self,
        intermediate_texture: &wgpu::Texture,
        surface_view: &wgpu::TextureView,
        (surface_format, clear): (wgpu::TextureFormat, ClearColor),
        encoder: &mut crate::frame::encoder::FrameEncoder,
    ) -> Result<Arc<crate::device::domain::PreparedPermit>> {
        self.domain.poll()?;
        let permit = self.domain.reserve(PreparedCost {
            objects: 1,
            ..PreparedCost::default()
        })?;
        let device = Arc::clone(&self.device);
        let sampler = self.nearest_sampler();
        let blit = self.blit_pipeline(surface_format, super::Asked::ByFrame);
        let pipeline = blit.pipeline.clone();
        let bind_group_layout = &blit.bind_group_layout;

        let bind_group = blit
            .cached_bind_groups
            .get_or_insert_with(
                intermediate_texture,
                || intermediate_texture.clone(),
                || {
                    let intermediate_view =
                        intermediate_texture.create_view(&wgpu::TextureViewDescriptor::default());
                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("Blit Bind Group"),
                        layout: bind_group_layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: wgpu::BindingResource::TextureView(&intermediate_view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::Sampler(&sampler),
                            },
                        ],
                    })
                },
            )
            .clone();

        {
            let mut blit_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Intermediate Blit Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: surface_view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        // Clear the swapchain surface before writing, to the
                        // frame's clear colour: a pixel outside the
                        // intermediate's viewport (a resize race) shows the
                        // window's background, not black and not stale
                        // content (ADR-0469 §2).
                        load: wgpu::LoadOp::Clear(clear.wgpu()),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            blit_pass.set_pipeline(&pipeline);
            blit_pass.set_bind_group(0, &bind_group, &[]);
            blit_pass.draw(0..3, 0..1);
        }
        Ok(permit)
    }
}
