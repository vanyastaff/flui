//! One ordered draw isolated into independent paint and geometric coverage.
use crate::{
    device::domain::PreparedCost,
    error::{Error, Result},
    frame::RenderTarget,
    resources::GpuResources,
    resources::texture_pool::PooledTexture,
};
use flui_painting::paint::BlendMode;

fn limit(resource: &'static str, requested: usize, limit: usize) -> Error {
    Error::PreparedResourceLimit {
        resource,
        requested,
        limit,
    }
}

pub(crate) struct PortableCoveragePipeline {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    format: wgpu::TextureFormat,
}

pub(crate) struct PreparedCoverageBackdrop {
    snapshot: PooledTexture,
    origin: (u32, u32),
    extent: (u32, u32),
    target_size: (u32, u32),
    format: wgpu::TextureFormat,
}

impl PreparedCoverageBackdrop {
    pub(crate) fn prepare(
        device: &wgpu::Device,
        resources: &mut GpuResources,
        target: RenderTarget<'_>,
        origin: (u32, u32),
        extent: (u32, u32),
        format: wgpu::TextureFormat,
        encoder: &mut crate::frame::encoder::FrameEncoder,
    ) -> Result<Self> {
        PortableCoveragePipeline::validate_device_limits(device, format)?;
        let destination = target.texture.ok_or(Error::CompositeBackdropUnavailable)?;
        let target_size = (destination.width(), destination.height());
        if destination.format() != format
            || destination.dimension() != wgpu::TextureDimension::D2
            || destination.depth_or_array_layers() != 1
            || destination.sample_count() != 1
            || !destination
                .usage()
                .contains(wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::RENDER_ATTACHMENT)
            || extent.0 == 0
            || extent.1 == 0
            || origin
                .0
                .checked_add(extent.0)
                .is_none_or(|end| end > target_size.0)
            || origin
                .1
                .checked_add(extent.1)
                .is_none_or(|end| end > target_size.1)
        {
            return Err(Error::InvalidRenderTarget {
                reason: "invalid coverage tile destination or extent",
            });
        }
        let bpp = format.block_copy_size(None).unwrap_or(4) as usize;
        let bytes = (extent.0 as usize)
            .checked_mul(extent.1 as usize)
            .and_then(|pixels| pixels.checked_mul(bpp))
            .and_then(|bytes| bytes.checked_add(16))
            .ok_or_else(|| limit("coverage tile bytes", usize::MAX, usize::MAX - 1))?;
        resources.reserve_prepared(PreparedCost {
            gpu_bytes: bytes,
            cpu_bytes: std::mem::size_of::<PreparedCoverage>()
                + 16
                + 4 * std::mem::size_of::<wgpu::BindGroupEntry<'_>>(),
            objects: 4,
        })?;
        let snapshot = resources
            .layer_texture_pool_mut()
            .acquire(extent.0, extent.1, format);
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: destination,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: origin.0,
                    y: origin.1,
                    z: 0,
                },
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
        Ok(Self {
            snapshot,
            origin,
            extent,
            target_size,
            format,
        })
    }

    pub(crate) fn release(self, pool: &mut crate::resources::texture_pool::TexturePool) {
        pool.release(self.snapshot);
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Consumes the admitted backdrop with independent resolved tiles and frame-scoped GPU resources"
    )]
    pub(crate) fn composite(
        self,
        pipeline: &PortableCoveragePipeline,
        device: &wgpu::Device,
        resources: &mut GpuResources,
        encoder: &mut crate::frame::encoder::FrameEncoder,
        target: RenderTarget<'_>,
        foreground: &PooledTexture,
        coverage: &PooledTexture,
        mode: BlendMode,
        scissor: Option<(u32, u32, u32, u32)>,
    ) -> Result<()> {
        for tile in [foreground, coverage] {
            let texture = tile.texture();
            if texture.dimension() != wgpu::TextureDimension::D2
                || texture.depth_or_array_layers() != 1
                || texture.sample_count() != 1
                || texture.width() < self.extent.0
                || texture.height() < self.extent.1
                || !texture
                    .usage()
                    .contains(wgpu::TextureUsages::TEXTURE_BINDING)
                || !matches!(
                    texture.format(),
                    wgpu::TextureFormat::Rgba8Unorm
                        | wgpu::TextureFormat::Bgra8Unorm
                        | wgpu::TextureFormat::Rgba16Float
                        | wgpu::TextureFormat::R8Unorm
                )
            {
                self.release(resources.layer_texture_pool_mut());
                return Err(Error::InvalidRenderTarget {
                    reason: "invalid coverage tile source",
                });
            }
        }
        PreparedCoverage {
            source_tex: None,
            coverage_tex: None,
            source: foreground.view().clone(),
            coverage: coverage.view().clone(),
            destination: self.snapshot.view().clone(),
            destination_tex: self.snapshot,
            size: self.extent,
            origin: self.origin,
            target_size: self.target_size,
            format: self.format,
        }
        .composite(pipeline, device, resources, encoder, target, mode, scissor)
    }
}

impl PortableCoveragePipeline {
    pub(crate) fn validate_device_limits(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
    ) -> Result<()> {
        if !matches!(
            format,
            wgpu::TextureFormat::Rgba8Unorm
                | wgpu::TextureFormat::Bgra8Unorm
                | wgpu::TextureFormat::Rgba16Float
        ) {
            return Err(Error::CompositeBackdropUnavailable);
        }
        let attachment_cost = format
            .target_pixel_byte_cost()
            .and_then(|paint| {
                wgpu::TextureFormat::R8Unorm
                    .target_pixel_byte_cost()
                    .and_then(|coverage| paint.checked_add(coverage))
            })
            .ok_or(Error::InvalidRenderTarget {
                reason: "unsupported coverage attachment cost",
            })?;
        let limits = device.limits();
        for (name, requested, cap) in [
            (
                "coverage color attachments",
                2,
                u64::from(limits.max_color_attachments),
            ),
            (
                "coverage attachment bytes per sample",
                u64::from(attachment_cost),
                u64::from(limits.max_color_attachment_bytes_per_sample),
            ),
            (
                "coverage sampled textures",
                3,
                u64::from(limits.max_sampled_textures_per_shader_stage),
            ),
            ("coverage bind groups", 3, u64::from(limits.max_bind_groups)),
            (
                "coverage uniform buffers",
                4,
                u64::from(limits.max_uniform_buffers_per_shader_stage),
            ),
            (
                "coverage uniform binding bytes",
                80,
                limits.max_uniform_buffer_binding_size,
            ),
        ] {
            if cap < requested {
                return Err(limit(name, requested as usize, cap as usize));
            }
        }
        if limits.max_buffer_size < 80 {
            return Err(limit(
                "coverage uniform buffer bytes",
                80,
                limits.max_buffer_size as usize,
            ));
        }
        Ok(())
    }

    pub(crate) fn new(
        gpu: crate::pipelines::PipelineDevice<'_>,
        format: wgpu::TextureFormat,
    ) -> Self {
        let device = gpu.device();
        let mut entries = Vec::with_capacity(4);
        for binding in 0..3 {
            entries.push(wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            });
        }
        entries.push(wgpu::BindGroupLayoutEntry {
            binding: 3,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: wgpu::BufferSize::new(16),
            },
            count: None,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Portable Coverage Composite"),
            entries: &entries,
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Portable Coverage Composite"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Portable Coverage Composite"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(
                crate::shaders::PORTABLE_COVERAGE,
            )),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Portable Coverage Composite"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: &[(
                        "clamp_plus",
                        if format == wgpu::TextureFormat::Rgba16Float {
                            0.0
                        } else {
                            1.0
                        },
                    )],
                    ..Default::default()
                },
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: gpu.cache(),
        });
        Self {
            layout,
            pipeline,
            format,
        }
    }
}

pub(crate) struct PreparedCoverage {
    source_tex: Option<PooledTexture>,
    coverage_tex: Option<PooledTexture>,
    destination_tex: PooledTexture,
    source: wgpu::TextureView,
    coverage: wgpu::TextureView,
    destination: wgpu::TextureView,
    size: (u32, u32),
    origin: (u32, u32),
    target_size: (u32, u32),
    format: wgpu::TextureFormat,
}

impl PreparedCoverage {
    pub(crate) fn prepare(
        device: &wgpu::Device,
        resources: &mut GpuResources,
        target: RenderTarget<'_>,
        region: (u32, u32, u32, u32),
        encoder: &mut crate::frame::encoder::FrameEncoder,
    ) -> Result<Self> {
        let texture = target.texture.ok_or(Error::CompositeBackdropUnavailable)?;
        let format = texture.format();
        PortableCoveragePipeline::validate_device_limits(device, format)?;
        if texture.dimension() != wgpu::TextureDimension::D2
            || texture.depth_or_array_layers() != 1
            || texture.sample_count() != 1
            || !texture
                .usage()
                .contains(wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::RENDER_ATTACHMENT)
        {
            return Err(Error::InvalidRenderTarget {
                reason: "coverage requires a single-layer, single-sample D2 COPY_SRC render attachment",
            });
        }
        let size = (region.2, region.3);
        let origin = (region.0, region.1);
        let target_size = (texture.width(), texture.height());
        if origin
            .0
            .checked_add(size.0)
            .is_none_or(|end| end > target_size.0)
            || origin
                .1
                .checked_add(size.1)
                .is_none_or(|end| end > target_size.1)
        {
            return Err(Error::InvalidRenderTarget {
                reason: "coverage crop exceeds target extent",
            });
        }
        if size.0 == 0
            || size.1 == 0
            || size.0.max(size.1) > device.limits().max_texture_dimension_2d
        {
            return Err(Error::InvalidTargetSize {
                width: size.0,
                height: size.1,
            });
        }
        let bpp = format.block_copy_size(None).unwrap_or(4) as usize;
        let bytes_per_pixel = bpp.saturating_mul(2).saturating_add(1);
        let bytes = (size.0 as usize)
            .checked_mul(size.1 as usize)
            .and_then(|pixels| pixels.checked_mul(bytes_per_pixel))
            .and_then(|bytes| bytes.checked_add(48))
            .ok_or_else(|| limit("coverage prepared bytes", usize::MAX, usize::MAX - 1))?;
        resources.reserve_prepared(PreparedCost {
            gpu_bytes: bytes,
            cpu_bytes: std::mem::size_of::<Self>()
                + 48
                + 5 * std::mem::size_of::<wgpu::BindGroupEntry<'_>>(),
            objects: 10,
        })?;
        let pool = resources.layer_texture_pool_mut();
        let source = pool.acquire(size.0, size.1, format);
        let coverage = pool.acquire(size.0, size.1, wgpu::TextureFormat::R8Unorm);
        let destination = pool.acquire(size.0, size.1, format);
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: origin.0,
                    y: origin.1,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: destination.texture(),
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
        );
        Ok(Self {
            source: source.view().clone(),
            coverage: coverage.view().clone(),
            destination: destination.view().clone(),
            source_tex: Some(source),
            coverage_tex: Some(coverage),
            destination_tex: destination,
            size,
            origin,
            target_size,
            format,
        })
    }

    pub(crate) fn source_view(&self) -> &wgpu::TextureView {
        &self.source
    }
    pub(crate) fn coverage_view(&self) -> &wgpu::TextureView {
        &self.coverage
    }

    pub(crate) fn release(self, pool: &mut crate::resources::texture_pool::TexturePool) {
        if let Some(source) = self.source_tex {
            pool.release(source);
        }
        if let Some(coverage) = self.coverage_tex {
            pool.release(coverage);
        }
        pool.release(self.destination_tex);
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "disjoint borrows of pipeline, device, resources, encoder, and target"
    )]
    pub(crate) fn composite(
        self,
        pipeline: &PortableCoveragePipeline,
        device: &wgpu::Device,
        resources: &mut GpuResources,
        encoder: &mut crate::frame::encoder::FrameEncoder,
        target: RenderTarget<'_>,
        mode: BlendMode,
        scissor: Option<(u32, u32, u32, u32)>,
    ) -> Result<()> {
        let result = (|| -> Result<()> {
            let mode = mode_index(mode)?;
            if pipeline.format != self.format {
                return Err(Error::CompositeBackdropUnavailable);
            }
            let scissor = scissor.unwrap_or((0, 0, self.target_size.0, self.target_size.1));
            if scissor.2 == 0 || scissor.3 == 0 {
                return Ok(());
            }
            if scissor
                .0
                .checked_add(scissor.2)
                .is_none_or(|right| right > self.target_size.0)
                || scissor
                    .1
                    .checked_add(scissor.3)
                    .is_none_or(|bottom| bottom > self.target_size.1)
            {
                return Err(Error::InvalidTargetSize {
                    width: scissor.2,
                    height: scissor.3,
                });
            }
            let left = scissor.0.max(self.origin.0);
            let top = scissor.1.max(self.origin.1);
            let right = (scissor.0 + scissor.2).min(self.origin.0 + self.size.0);
            let bottom = (scissor.1 + scissor.3).min(self.origin.1 + self.size.1);
            if right <= left || bottom <= top {
                return Ok(());
            }
            let scissor = (left, top, right - left, bottom - top);
            let uniform_slice = resources.uniform_pool_mut().alloc(bytemuck::cast_slice(&[
                mode,
                self.origin.0,
                self.origin.1,
                0,
            ]));
            let binding = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Portable Coverage Composite"),
                layout: &pipeline.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&self.source),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&self.coverage),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&self.destination),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: uniform_slice.as_binding_resource(),
                    },
                ],
            });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Portable Coverage Composite"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target.view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&pipeline.pipeline);
            pass.set_bind_group(0, &binding, &[]);
            pass.set_scissor_rect(scissor.0, scissor.1, scissor.2, scissor.3);
            pass.draw(0..3, 0..1);
            Ok(())
        })();
        self.release(resources.layer_texture_pool_mut());
        result
    }
}

fn mode_index(mode: BlendMode) -> Result<u32> {
    Ok(match mode {
        BlendMode::Clear => 0,
        BlendMode::Src => 1,
        BlendMode::Dst => 2,
        BlendMode::SrcOver => 3,
        BlendMode::DstOver => 4,
        BlendMode::SrcIn => 5,
        BlendMode::DstIn => 6,
        BlendMode::SrcOut => 7,
        BlendMode::DstOut => 8,
        BlendMode::SrcAtop => 9,
        BlendMode::DstAtop => 10,
        BlendMode::Xor => 11,
        BlendMode::Plus => 12,
        BlendMode::Modulate => 13,
        BlendMode::Screen
        | BlendMode::Overlay
        | BlendMode::Darken
        | BlendMode::Lighten
        | BlendMode::ColorDodge
        | BlendMode::ColorBurn
        | BlendMode::HardLight
        | BlendMode::SoftLight
        | BlendMode::Difference
        | BlendMode::Exclusion
        | BlendMode::Multiply
        | BlendMode::Hue
        | BlendMode::Saturation
        | BlendMode::Color
        | BlendMode::Luminosity => return Err(Error::UnsupportedCoverageBlend { mode }),
    })
}
