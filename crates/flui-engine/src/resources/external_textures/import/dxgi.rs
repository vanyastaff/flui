//! A Windows DXGI shared handle imported on Direct3D 12 (ADR-0444 §7).

use std::os::windows::io::AsRawHandle;

use flui_layer::{DxgiSharedHandle, SurfaceAccess, SurfaceFormat, SurfaceRefusal};

use super::SurfacePlanes;
use super::plane::PlaneLayout;
use super::shape::SharedResource;

/// Imports a DXGI shared NT handle as one texture: NV12 and P010 are one
/// resource of two planes, which wgpu reads through a view of each.
#[expect(
    unsafe_code,
    reason = "a D3D12 resource becomes a wgpu texture only through wgpu's hal, whose hand-over is an `unsafe fn`"
)]
pub(super) fn import(
    device: &wgpu::Device,
    access: &SurfaceAccess,
    shared: &DxgiSharedHandle,
) -> Result<SurfacePlanes, SurfaceRefusal> {
    let layout = PlaneLayout {
        format: texture_format(device, access.format())?,
        size: access.size(),
    };
    let texture = open_shared(device, shared, layout)?;
    // SAFETY: `open_shared` opened the resource on `device` and checked that
    // it is one 2D level and layer of one sample in the layout's format and
    // size, not denied to shader resources. `UNINITIALIZED` lets wgpu emit
    // its first barrier from COMMON, the state a shared resource is opened in.
    // The producer finished its writes before it lent the surface.
    let first = unsafe {
        layout.adopt::<wgpu::hal::api::Dx12>(device, texture, "DXGI shared external surface")
    };
    Ok(SurfacePlanes {
        first,
        chroma: None,
    })
}

/// The one format wgpu reads a whole surface of `format` in.
fn texture_format(
    device: &wgpu::Device,
    format: SurfaceFormat,
) -> Result<wgpu::TextureFormat, SurfaceRefusal> {
    let (format, needed) = match format {
        SurfaceFormat::Rgba8(_) => (wgpu::TextureFormat::Rgba8Unorm, wgpu::Features::empty()),
        SurfaceFormat::Bgra8(_) => (wgpu::TextureFormat::Bgra8Unorm, wgpu::Features::empty()),
        SurfaceFormat::Nv12(_) => (
            wgpu::TextureFormat::NV12,
            wgpu::Features::TEXTURE_FORMAT_NV12,
        ),
        SurfaceFormat::P010(_) => (
            wgpu::TextureFormat::P010,
            wgpu::Features::TEXTURE_FORMAT_P010,
        ),
        _ => return Err(SurfaceRefusal::Unsupported),
    };
    if device.features().contains(needed) {
        Ok(format)
    } else {
        Err(SurfaceRefusal::Unsupported)
    }
}

/// Opens `shared` through `ID3D12Device::OpenSharedHandle` and wraps the
/// resource, once its own description says that it is `layout`.
#[expect(
    unsafe_code,
    reason = "DXGI shared handles are opened through D3D12 COM and wrapped via wgpu::hal::dx12"
)]
fn open_shared(
    device: &wgpu::Device,
    shared: &DxgiSharedHandle,
    layout: PlaneLayout,
) -> Result<wgpu::hal::dx12::Texture, SurfaceRefusal> {
    let raw_handle = shared.as_handle().as_raw_handle();
    if raw_handle.is_null() {
        return Err(SurfaceRefusal::Driver);
    }

    // SAFETY: `as_hal` is read only to call `OpenSharedHandle` on the
    // underlying `ID3D12Device` and dropped before any `wgpu::Device` call.
    let Some(hal_device) = (unsafe { device.as_hal::<wgpu::hal::api::Dx12>() }) else {
        return Err(SurfaceRefusal::Unsupported);
    };
    // Names the resource type, which only wgpu-hal's signature does here.
    fn constrain_d3d12_resource<R>(
        _: Option<&R>,
        _: unsafe fn(
            R,
            wgpu::TextureFormat,
            wgpu::TextureDimension,
            wgpu::Extent3d,
            u32,
            u32,
            Option<wgpu::hal::DropCallback>,
        ) -> wgpu::hal::dx12::Texture,
    ) {
    }

    let mut resource = None;
    constrain_d3d12_resource(resource.as_ref(), wgpu::hal::dx12::Device::texture_from_raw);
    // SAFETY: `windows::Win32::Foundation::HANDLE` is a `#[repr(transparent)]`
    // wrapper around `*mut c_void`, inferred from `OpenSharedHandle`'s first
    // parameter; `raw_handle` is a borrowed valid NT handle for the duration
    // of this call. D3D12 validates the handle and returns an error for any
    // handle that does not name a compatible shared D3D12 resource.
    let opened = unsafe {
        #[expect(
            clippy::missing_transmute_annotations,
            reason = "`HANDLE` is wgpu-hal's `windows` type, which this crate does not name (ADR-0444 §7)"
        )]
        let nt_handle = std::mem::transmute(raw_handle);
        hal_device
            .raw_device()
            .OpenSharedHandle(nt_handle, &raw mut resource)
    };
    drop(hal_device);
    if let Err(error) = opened {
        tracing::debug!(target: "flui.gpu", %error, "D3D12 refused a DXGI shared handle");
        return Err(SurfaceRefusal::Driver);
    }
    let Some(resource) = resource else {
        return Err(SurfaceRefusal::Driver);
    };

    // SAFETY: `resource` is a live `ID3D12Resource` returned by `OpenSharedHandle`.
    let desc = unsafe { resource.GetDesc() };
    let shape = SharedResource {
        dimension: desc.Dimension.0,
        width: desc.Width,
        height: desc.Height,
        layers: desc.DepthOrArraySize,
        levels: desc.MipLevels,
        samples: desc.SampleDesc.Count,
        format: desc.Format.0,
        layout: desc.Layout.0,
        flags: desc.Flags.0,
    };
    if !shape.is_sampled_as(layout.format, layout.size) {
        return Err(SurfaceRefusal::Layout);
    }

    // SAFETY: `resource` was opened on this D3D12 device with the validated
    // 2D dimension, extent, single level and layer, sample count and format
    // checked above, and ownership of this COM reference
    // transfers into the texture.
    Ok(unsafe {
        wgpu::hal::dx12::Device::texture_from_raw(
            resource,
            layout.format,
            wgpu::TextureDimension::D2,
            layout.extent(),
            1,
            1,
            None,
        )
    })
}
