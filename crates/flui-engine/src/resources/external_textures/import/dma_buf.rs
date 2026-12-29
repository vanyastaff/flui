//! A Linux DMA-BUF imported on Vulkan (ADR-0444 §7).

use flui_layer::{DmaBuf, DmaBufPlane, SurfaceAccess, SurfaceRefusal};

use super::SurfacePlanes;
use super::plane::{PlaneLayout, separate_planes};

/// Imports each plane of `buffer` as a single-plane Vulkan image: the
/// only plane of an RGB surface in its own format, the planes of NV12 as
/// `R8` and `RG8` images over the same memory, which is how its luma and
/// chroma are laid out.
pub(super) fn import(
    device: &wgpu::Device,
    access: &SurfaceAccess,
    buffer: &DmaBuf,
) -> Result<SurfacePlanes, SurfaceRefusal> {
    if !imports_dma_buf(device) {
        return Err(SurfaceRefusal::Unsupported);
    }
    if buffer.planes().len() != access.format().plane_count() {
        return Err(SurfaceRefusal::Layout);
    }
    let layouts = separate_planes(device, access)?;
    let import = |plane, layout| import_plane(device, plane, buffer.modifier(), layout);
    match (layouts.chroma, buffer.planes()) {
        (None, [only]) => Ok(SurfacePlanes {
            first: import(only, layouts.first)?,
            chroma: None,
        }),
        (Some(chroma_layout), [luma, chroma]) => Ok(SurfacePlanes {
            first: import(luma, layouts.first)?,
            chroma: Some(import(chroma, chroma_layout)?),
        }),
        _ => Err(SurfaceRefusal::Layout),
    }
}

const PLANE_LABEL: &str = "external surface plane";

/// The device extensions wgpu-hal's DMA-BUF import needs. wgpu-hal enables
/// each on a device wherever the adapter offers it.
const DMA_BUF_EXTENSIONS: [&std::ffi::CStr; 3] = [
    c"VK_KHR_external_memory_fd",
    c"VK_EXT_external_memory_dma_buf",
    c"VK_EXT_image_drm_format_modifier",
];

/// Whether `device` is a Vulkan device with every extension of
/// [`DMA_BUF_EXTENSIONS`] enabled.
#[expect(
    unsafe_code,
    reason = "a device's Vulkan extensions are read only through wgpu's hal, whose `as_hal` is an `unsafe fn`"
)]
pub(crate) fn imports_dma_buf(device: &wgpu::Device) -> bool {
    // SAFETY: `as_hal` asks that the device it hands out is not destroyed
    // through the guard and that wgpu-hal's rules hold. The guard is read
    // for its list of enabled extensions and dropped; nothing is created
    // or destroyed through it.
    let Some(hal_device) = (unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() }) else {
        return false;
    };
    let enabled = hal_device.enabled_device_extensions();
    DMA_BUF_EXTENSIONS
        .iter()
        .all(|needed| enabled.contains(needed))
}

#[expect(
    unsafe_code,
    reason = "a DMA-BUF becomes a texture only through wgpu's hal, whose import and wrap are `unsafe fn`s"
)]
fn import_plane(
    device: &wgpu::Device,
    plane: &DmaBufPlane,
    modifier: u64,
    layout: PlaneLayout,
) -> Result<wgpu::Texture, SurfaceRefusal> {
    let texel_bytes = u64::from(layout.format.block_copy_size(None).unwrap_or(4));
    if u64::from(plane.stride) < u64::from(layout.size.0) * texel_bytes {
        return Err(SurfaceRefusal::Layout);
    }
    // Vulkan takes the descriptor it imports, so it gets a duplicate and
    // the surface keeps its own for a later device.
    let fd = plane.fd.try_clone().map_err(|error| {
        tracing::debug!(target: "flui.gpu", %error, "a DMA-BUF descriptor could not be duplicated");
        SurfaceRefusal::Driver
    })?;
    let hal_descriptor = layout.hal_descriptor(PLANE_LABEL);
    // SAFETY: `as_hal` asks that the device it hands out is not destroyed
    // through the guard and that wgpu-hal's rules hold. The guard is used
    // for one image creation and dropped before `device` is used again;
    // nothing is destroyed through it.
    let Some(hal_device) = (unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() }) else {
        return Err(SurfaceRefusal::Unsupported);
    };
    // SAFETY: the device has every extension of `DMA_BUF_EXTENSIONS`
    // enabled, checked by the caller. `fd` is a DMA-BUF, and the modifier,
    // the stride and the offset are its exporter's layout of the plane, whose
    // rows lie inside the buffer at this size and format: the producer
    // promised so to `DmaBuf::new`. The planes of NV12 and P010 are
    // imported in the formats and at the sizes their halves are laid out
    // in. The call closes `fd` on every failure, and `hal_descriptor`
    // describes the image created here, one mip level of one layer.
    let imported = unsafe {
        hal_device.texture_from_dmabuf_fd(
            fd,
            &hal_descriptor,
            modifier,
            u64::from(plane.stride),
            u64::from(plane.offset),
        )
    };
    drop(hal_device);
    let hal_texture = imported.map_err(|error| {
        tracing::debug!(target: "flui.gpu", %error, "the Vulkan driver refused a DMA-BUF plane");
        SurfaceRefusal::Driver
    })?;
    // SAFETY: `hal_texture` was created just above from this device's hal
    // device in the layout's format and size, one level of one layer of one
    // sample, for sampling; wgpu-hal owns its image and memory. The image was
    // created in `VK_IMAGE_LAYOUT_UNDEFINED`, the state `adopt` names, over
    // memory whose producer finished its writes before it lent the surface.
    Ok(unsafe { layout.adopt::<wgpu::hal::api::Vulkan>(device, hal_texture, PLANE_LABEL) })
}
