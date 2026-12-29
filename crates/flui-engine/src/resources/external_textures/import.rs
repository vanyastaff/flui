//! Platform memory imported as textures of the engine's device, without
//! copying a texel (ADR-0444).
//!
//! Each platform's import goes through `wgpu::hal`: the backend wraps the
//! producer's memory in its own texture object, and wgpu takes that object
//! as a `wgpu::Texture` the registry validates and samples like any other.
//! Linux DMA-BUFs on Vulkan, Windows DXGI shared handles on Direct3D 12,
//! macOS/iOS `IOSurface`s on Metal and Android `AHardwareBuffer`s on Vulkan
//! are built; a surface of any other memory, or on a device without the
//! import, is refused with a typed [`SurfaceRefusal`].
//!
//! A platform's module opens the producer's memory, checks that it is what the
//! surface declares and wraps it. What the platforms share is outside them: the
//! size is checked here, `shape` holds the checks of a buffer that describes
//! itself, and `plane` the textures a format is read through where each plane is
//! one, and their hand-over to wgpu.

use flui_layer::{SurfaceAccess, SurfaceRefusal};

#[cfg(target_os = "android")]
mod android_hardware_buffer;
#[cfg(target_os = "linux")]
mod dma_buf;
#[cfg(windows)]
mod dxgi;
#[cfg(any(target_os = "macos", target_os = "ios"))]
mod io_surface;
#[cfg(any(
    target_os = "linux",
    windows,
    target_os = "macos",
    target_os = "ios",
    target_os = "android",
    all(test, feature = "testing", not(target_arch = "wasm32"))
))]
mod plane;
#[cfg(any(
    windows,
    target_os = "macos",
    target_os = "ios",
    target_os = "android",
    test
))]
mod shape;

/// Whether a device imports DMA-BUFs, for a test that expects its refusal.
#[cfg(all(test, feature = "testing", target_os = "linux"))]
pub(crate) use dma_buf::imports_dma_buf;

/// What a surface has one of for each of its planes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Planes<T> {
    /// The only plane of an RGB surface, or the luma plane.
    pub(crate) first: T,
    /// The interleaved chroma plane of a two-plane Y'CbCr surface.
    pub(crate) chroma: Option<T>,
}

/// The textures a surface's planes were imported as. A resource of two planes
/// that wgpu reads as one texture is `first` alone.
pub(crate) type SurfacePlanes = Planes<wgpu::Texture>;

/// Imports a surface's memory on a device. A slot holds one, the platform's
/// ([`import_surface`]) outside tests.
pub(crate) type SurfaceImporter =
    fn(&wgpu::Device, &SurfaceAccess) -> Result<SurfacePlanes, SurfaceRefusal>;

/// Imports `access`'s memory on `device` through the backend that can.
///
/// # Errors
/// [`SurfaceRefusal::Size`] for a side that is zero or past the device's
/// largest texture, [`SurfaceRefusal::Unsupported`] where the device's backend
/// has no import for the memory, [`SurfaceRefusal::Layout`] for memory that
/// does not fit the format, [`SurfaceRefusal::Driver`] when the driver refuses.
pub(crate) fn import_surface(
    device: &wgpu::Device,
    access: &SurfaceAccess,
) -> Result<SurfacePlanes, SurfaceRefusal> {
    let (width, height) = access.size();
    let largest = device.limits().max_texture_dimension_2d;
    if !(1..=largest).contains(&width) || !(1..=largest).contains(&height) {
        return Err(SurfaceRefusal::Size);
    }
    match access.memory() {
        #[cfg(target_os = "linux")]
        flui_layer::SurfaceMemory::DmaBuf(buffer) => dma_buf::import(device, access, buffer),
        #[cfg(windows)]
        flui_layer::SurfaceMemory::DxgiSharedHandle(shared) => dxgi::import(device, access, shared),
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        flui_layer::SurfaceMemory::IoSurface(surface) => {
            io_surface::import(device, access, *surface)
        }
        #[cfg(target_os = "android")]
        flui_layer::SurfaceMemory::AndroidHardwareBuffer(buffer) => {
            android_hardware_buffer::import(device, access, *buffer)
        }
        _ => Err(SurfaceRefusal::Unsupported),
    }
}

/// Stands in for a platform import in a test: blank textures of the
/// surface's planes on `device`, made without a queue write.
///
/// # Errors
/// [`SurfaceRefusal::Unsupported`] for a format no texture reads and for P010
/// on a device without `TEXTURE_FORMAT_16BIT_NORM`.
#[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
pub(crate) fn blank_planes(
    device: &wgpu::Device,
    access: &SurfaceAccess,
) -> Result<SurfacePlanes, SurfaceRefusal> {
    let blank =
        |plane: plane::PlaneLayout| device.create_texture(&plane.descriptor("blank surface plane"));
    let planes = plane::separate_planes(device, access)?;
    Ok(SurfacePlanes {
        first: blank(planes.first),
        chroma: planes.chroma.map(blank),
    })
}
