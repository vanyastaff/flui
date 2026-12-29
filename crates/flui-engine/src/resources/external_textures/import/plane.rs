//! The textures a surface is sampled through: which there are for its format,
//! and how wgpu takes one a backend made of a producer's memory.

#[cfg(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "ios",
    all(test, feature = "testing")
))]
use flui_layer::{SurfaceAccess, SurfaceFormat, SurfaceRefusal};

#[cfg(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "ios",
    all(test, feature = "testing")
))]
use super::Planes;

/// The format and the size of one texture a surface is sampled through.
#[derive(Clone, Copy, Debug)]
pub(super) struct PlaneLayout {
    pub(super) format: wgpu::TextureFormat,
    /// Width and height in texels.
    pub(super) size: (u32, u32),
}

/// The layout of `access`'s planes where each is a texture of its own, which
/// is how a DMA-BUF and an `IOSurface` hold them.
///
/// # Errors
/// [`SurfaceRefusal::Unsupported`] for a format no texture reads, and for
/// P010 on a device without `TEXTURE_FORMAT_16BIT_NORM`.
#[cfg(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "ios",
    all(test, feature = "testing")
))]
pub(super) fn separate_planes(
    device: &wgpu::Device,
    access: &SurfaceAccess,
) -> Result<Planes<PlaneLayout>, SurfaceRefusal> {
    let (width, height) = access.size();
    let whole = |format| PlaneLayout {
        format,
        size: (width, height),
    };
    // A chroma sample covers two texels a side, the last of an odd side one.
    let halved = |format| PlaneLayout {
        format,
        size: (width.div_ceil(2), height.div_ceil(2)),
    };
    match access.format() {
        SurfaceFormat::Rgba8(_) => Ok(Planes {
            first: whole(wgpu::TextureFormat::Rgba8Unorm),
            chroma: None,
        }),
        SurfaceFormat::Bgra8(_) => Ok(Planes {
            first: whole(wgpu::TextureFormat::Bgra8Unorm),
            chroma: None,
        }),
        SurfaceFormat::Nv12(_) => Ok(Planes {
            first: whole(wgpu::TextureFormat::R8Unorm),
            chroma: Some(halved(wgpu::TextureFormat::Rg8Unorm)),
        }),
        SurfaceFormat::P010(_)
            if device
                .features()
                .contains(wgpu::Features::TEXTURE_FORMAT_16BIT_NORM) =>
        {
            Ok(Planes {
                first: whole(wgpu::TextureFormat::R16Unorm),
                chroma: Some(halved(wgpu::TextureFormat::Rg16Unorm)),
            })
        }
        _ => Err(SurfaceRefusal::Unsupported),
    }
}

impl PlaneLayout {
    pub(super) fn extent(self) -> wgpu::Extent3d {
        let (width, height) = self.size;
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        }
    }

    /// A sampled 2D texture of the plane, one level of one layer.
    pub(super) fn descriptor(self, label: &'static str) -> wgpu::TextureDescriptor<'static> {
        wgpu::TextureDescriptor {
            label: Some(label),
            size: self.extent(),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2),
        }
    }

    /// [`Self::descriptor`] as wgpu-hal's Vulkan device asks for it.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub(super) fn hal_descriptor(
        self,
        label: &'static str,
    ) -> wgpu::hal::TextureDescriptor<'static> {
        wgpu::hal::TextureDescriptor {
            label: Some(label),
            size: self.extent(),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUses::RESOURCE,
            memory_flags: wgpu::hal::MemoryFlags::empty(),
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2),
            view_formats: Vec::new(),
        }
    }

    /// Hands `texture`, a producer's memory the backend wrapped, to wgpu.
    ///
    /// Its texels are the producer's, so wgpu takes it as cleared: a lazy
    /// clear would erase them. wgpu has recorded no use of it, which
    /// `UNINITIALIZED` states as the state its first barrier starts from.
    ///
    /// # Safety
    /// `texture` was made on `device`'s own hal device, and is a 2D texture of
    /// this format and size, one level of one layer of one sample, that a
    /// shader may sample. Its memory holds texels its producer wrote.
    #[expect(
        unsafe_code,
        reason = "a texture a backend made becomes wgpu's only through `create_texture_from_hal`, an `unsafe fn`"
    )]
    pub(super) unsafe fn adopt<A: wgpu::hal::Api>(
        self,
        device: &wgpu::Device,
        texture: A::Texture,
        label: &'static str,
    ) -> wgpu::Texture {
        // SAFETY: the caller promises that `texture` is of `device` and fits
        // the descriptor, and that its memory holds written texels.
        unsafe {
            device.create_texture_from_hal::<A>(
                texture,
                &self.descriptor(label),
                wgpu::TextureUses::UNINITIALIZED,
                true,
            )
        }
    }
}
