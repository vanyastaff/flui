//! The samplers the 2D replay binds (ADR-0457 §1). None filters anisotropically: an image
//! draw takes its own points along a stretched footprint, each at a level the host names
//! (`record::texel_read`), so what it reads does not depend on the adapter.

/// Bilinear, and trilinear between the levels a shader names: an image, a layer composited,
/// an offscreen read and a 3D card.
pub(crate) const LINEAR: wgpu::SamplerDescriptor<'static> = wgpu::SamplerDescriptor {
    label: Some("Default Texture Sampler"),
    address_mode_u: wgpu::AddressMode::ClampToEdge,
    address_mode_v: wgpu::AddressMode::ClampToEdge,
    address_mode_w: wgpu::AddressMode::ClampToEdge,
    mag_filter: wgpu::FilterMode::Linear,
    min_filter: wgpu::FilterMode::Linear,
    mipmap_filter: wgpu::MipmapFilterMode::Linear,
    lod_min_clamp: 0.0,
    lod_max_clamp: 100.0,
    compare: None,
    anisotropy_clamp: 1,
    border_color: None,
};

/// The nearest texel of level zero.
pub(crate) const NEAREST: wgpu::SamplerDescriptor<'static> = wgpu::SamplerDescriptor {
    label: Some("Nearest Sampler"),
    address_mode_u: wgpu::AddressMode::ClampToEdge,
    address_mode_v: wgpu::AddressMode::ClampToEdge,
    address_mode_w: wgpu::AddressMode::ClampToEdge,
    mag_filter: wgpu::FilterMode::Nearest,
    min_filter: wgpu::FilterMode::Nearest,
    mipmap_filter: wgpu::MipmapFilterMode::Nearest,
    lod_min_clamp: 0.0,
    lod_max_clamp: 0.0,
    compare: None,
    anisotropy_clamp: 1,
    border_color: None,
};

/// An external texture's bilinear read of level zero, which promises no
/// anisotropy (`resources::external_textures`).
pub(crate) const EXTERNAL_LINEAR: wgpu::SamplerDescriptor<'static> = wgpu::SamplerDescriptor {
    label: Some("External Linear Mip-zero Sampler"),
    address_mode_u: wgpu::AddressMode::ClampToEdge,
    address_mode_v: wgpu::AddressMode::ClampToEdge,
    address_mode_w: wgpu::AddressMode::ClampToEdge,
    mag_filter: wgpu::FilterMode::Linear,
    min_filter: wgpu::FilterMode::Linear,
    mipmap_filter: wgpu::MipmapFilterMode::Nearest,
    lod_min_clamp: 0.0,
    lod_max_clamp: 0.0,
    compare: None,
    anisotropy_clamp: 1,
    border_color: None,
};
