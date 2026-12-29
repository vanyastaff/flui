//! An Android `AHardwareBuffer` imported on Vulkan (ADR-0444 §7).

use std::ffi::c_void;
use std::ptr;

use flui_layer::{AndroidHardwareBuffer, SurfaceAccess, SurfaceFormat, SurfaceRefusal};

use super::SurfacePlanes;
use super::plane::PlaneLayout;
use super::shape::AndroidBufferShape;

mod abi;

use abi::{
    AHardwareBuffer_describe, AHardwareBufferDesc, VkAndroidHardwareBufferProperties, VkExtent3D,
    VkExternalMemoryImageCreateInfo, VkImageCreateInfo, VkImportAndroidHardwareBufferInfo,
    VkMemoryAllocateInfo, VkMemoryDedicatedAllocateInfo,
};

const LABEL: &str = "AHardwareBuffer external surface";

/// Imports an `AHardwareBuffer` of an RGBA or BGRA format on a Vulkan device
/// with `VK_ANDROID_external_memory_android_hardware_buffer` enabled.
///
/// Opaque Y'CbCr buffers require `VkSamplerYcbcrConversion`, which wgpu
/// does not expose, and are refused with [`SurfaceRefusal::Unsupported`].
#[expect(
    unsafe_code,
    reason = "an AHardwareBuffer becomes a texture only through wgpu's hal, whose device and hand-over are `unsafe fn`s"
)]
pub(super) fn import(
    device: &wgpu::Device,
    access: &SurfaceAccess,
    buffer: AndroidHardwareBuffer,
) -> Result<SurfacePlanes, SurfaceRefusal> {
    let (format, vk_format) = match access.format() {
        SurfaceFormat::Rgba8(_) => (
            wgpu::TextureFormat::Rgba8Unorm,
            abi::VK_FORMAT_R8G8B8A8_UNORM,
        ),
        SurfaceFormat::Bgra8(_) => (
            wgpu::TextureFormat::Bgra8Unorm,
            abi::VK_FORMAT_B8G8R8A8_UNORM,
        ),
        _ => return Err(SurfaceRefusal::Unsupported),
    };
    let layout = PlaneLayout {
        format,
        size: access.size(),
    };
    // SAFETY: `as_hal` guard is held only for the Vulkan import calls and
    // dropped before `device` is used again.
    let Some(hal_device) = (unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() }) else {
        return Err(SurfaceRefusal::Unsupported);
    };
    if !hal_device
        .enabled_device_extensions()
        .contains(&c"VK_ANDROID_external_memory_android_hardware_buffer")
    {
        return Err(SurfaceRefusal::Unsupported);
    }
    if !shape_of(buffer).is_sampled_as(layout.format, layout.size) {
        return Err(SurfaceRefusal::Layout);
    }
    let texture = bind(&hal_device, buffer, layout, vk_format)?;
    drop(hal_device);
    // SAFETY: `bind` made the image on this Vulkan device, one level of one
    // layer of one sample in the layout's format and size, for sampling, in
    // `VK_IMAGE_LAYOUT_UNDEFINED`, the state `adopt` names, over memory whose
    // producer finished its writes before it lent the surface.
    let first = unsafe { layout.adopt::<wgpu::hal::api::Vulkan>(device, texture, LABEL) };
    Ok(SurfacePlanes {
        first,
        chroma: None,
    })
}

/// The `AHardwareBuffer*` of `buffer`.
fn pointer(buffer: AndroidHardwareBuffer) -> *mut c_void {
    buffer.raw_addr().get() as *mut c_void
}

/// What the buffer says of itself.
#[expect(
    unsafe_code,
    reason = "AHardwareBuffer_describe is a C entry point of the NDK"
)]
fn shape_of(buffer: AndroidHardwareBuffer) -> AndroidBufferShape {
    let mut desc = AHardwareBufferDesc {
        width: 0,
        height: 0,
        layers: 0,
        format: 0,
        usage: 0,
        stride: 0,
        rfu0: 0,
        rfu1: 0,
    };
    // SAFETY: the pointer is a live `AHardwareBuffer*` whose reference the
    // producer holds until `ExternalSurface::ended` runs, as the caller of
    // the `unsafe` `AndroidHardwareBuffer::from_raw_addr` vouched.
    unsafe { AHardwareBuffer_describe(pointer(buffer).cast_const(), &raw mut desc) };
    AndroidBufferShape {
        width: desc.width,
        height: desc.height,
        layers: desc.layers,
        format: desc.format,
        usage: desc.usage,
    }
}

/// The size and the memory types Vulkan imports `buffer` with. A device without
/// the extension has no such entry point and refuses.
#[expect(
    unsafe_code,
    reason = "vkGetAndroidHardwareBufferPropertiesANDROID is loaded and called through its C signature"
)]
fn memory_of(
    device: &wgpu::hal::vulkan::Device,
    buffer: AndroidHardwareBuffer,
) -> Result<VkAndroidHardwareBufferProperties, SurfaceRefusal> {
    type GetProperties = unsafe extern "system" fn(
        usize,
        *const c_void,
        *mut VkAndroidHardwareBufferProperties,
    ) -> i32;

    let vk_dev = device.raw_device().handle();
    // SAFETY: `vk_dev` is the live device of `device`, and the name is a C
    // string. An entry point of an extension it did not enable is null.
    let entry = unsafe {
        device
            .shared_instance()
            .raw_instance()
            .get_device_proc_addr(
                vk_dev,
                c"vkGetAndroidHardwareBufferPropertiesANDROID".as_ptr(),
            )
    };
    let entry = entry.ok_or(SurfaceRefusal::Unsupported)?;
    // SAFETY: `entry` is the `PFN_vkGetAndroidHardwareBufferPropertiesANDROID`
    // function pointer returned by `vkGetDeviceProcAddr`.
    let get_properties =
        unsafe { std::mem::transmute::<unsafe extern "system" fn(), GetProperties>(entry) };

    let mut properties = VkAndroidHardwareBufferProperties {
        s_type: abi::VK_STRUCTURE_TYPE_ANDROID_HARDWARE_BUFFER_PROPERTIES_ANDROID,
        p_next: ptr::null_mut(),
        allocation_size: 0,
        memory_type_bits: 0,
    };
    // SAFETY: `vk_dev` is a dispatchable `VkDevice` handle (pointer-sized).
    let vk_dev: usize = unsafe { std::mem::transmute_copy(&vk_dev) };
    // SAFETY: `vk_dev` and the buffer are live Vulkan and NDK handles and
    // `properties` is initialized with the required `sType`.
    let result =
        unsafe { get_properties(vk_dev, pointer(buffer).cast_const(), &raw mut properties) };
    if result != 0 || properties.memory_type_bits == 0 {
        return Err(SurfaceRefusal::Driver);
    }
    Ok(properties)
}

/// A Vulkan image of `layout` bound to `buffer`'s memory, as wgpu-hal's
/// texture, which owns both.
#[expect(
    unsafe_code,
    reason = "the image and its imported memory are made by Vulkan calls and wrapped by wgpu::hal::vulkan::Device::texture_from_raw"
)]
#[expect(
    clippy::default_trait_access,
    reason = "`vk::Image` and `vk::DeviceMemory` are wgpu-hal's `ash` types, which this crate does not name"
)]
fn bind(
    device: &wgpu::hal::vulkan::Device,
    buffer: AndroidHardwareBuffer,
    layout: PlaneLayout,
    vk_format: i32,
) -> Result<wgpu::hal::vulkan::Texture, SurfaceRefusal> {
    let memory = memory_of(device, buffer)?;
    let (width, height) = layout.size;
    let vk_dev = device.raw_device().handle();
    let fp = device.raw_device().fp_v1_0();
    let ext_info = VkExternalMemoryImageCreateInfo {
        s_type: abi::VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_IMAGE_CREATE_INFO,
        p_next: ptr::null(),
        handle_types: abi::VK_EXTERNAL_MEMORY_HANDLE_TYPE_ANDROID_HARDWARE_BUFFER_BIT_ANDROID,
    };
    let img_info = VkImageCreateInfo {
        s_type: abi::VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
        p_next: (&raw const ext_info).cast(),
        flags: 0,
        image_type: abi::VK_IMAGE_TYPE_2D,
        format: vk_format,
        extent: VkExtent3D {
            width,
            height,
            depth: 1,
        },
        mip_levels: 1,
        array_layers: 1,
        samples: abi::VK_SAMPLE_COUNT_1_BIT,
        tiling: abi::VK_IMAGE_TILING_OPTIMAL,
        usage: abi::VK_IMAGE_USAGE_SAMPLED_BIT,
        sharing_mode: abi::VK_SHARING_MODE_EXCLUSIVE,
        queue_family_index_count: 0,
        p_queue_family_indices: ptr::null(),
        initial_layout: abi::VK_IMAGE_LAYOUT_UNDEFINED,
    };

    let mut vk_image = Default::default();
    // SAFETY: `img_info` matches the Vulkan C ABI layout of `VkImageCreateInfo`.
    let created = unsafe {
        (fp.create_image)(
            vk_dev,
            (&raw const img_info).cast(),
            ptr::null(),
            &raw mut vk_image,
        )
    };
    if created.as_raw() != 0 {
        return Err(SurfaceRefusal::Driver);
    }
    // SAFETY: `vk::Image` is a `#[repr(transparent)]` non-dispatchable `u64` handle.
    let vk_image_u64: u64 = unsafe { std::mem::transmute_copy(&vk_image) };

    let import_info = VkImportAndroidHardwareBufferInfo {
        s_type: abi::VK_STRUCTURE_TYPE_IMPORT_ANDROID_HARDWARE_BUFFER_INFO_ANDROID,
        p_next: ptr::null(),
        buffer: pointer(buffer),
    };
    let dedicated_info = VkMemoryDedicatedAllocateInfo {
        s_type: abi::VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO,
        p_next: (&raw const import_info).cast(),
        image: vk_image_u64,
        buffer: 0,
    };
    let alloc_info = VkMemoryAllocateInfo {
        s_type: abi::VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
        p_next: (&raw const dedicated_info).cast(),
        allocation_size: memory.allocation_size,
        memory_type_index: memory.memory_type_bits.trailing_zeros(),
    };

    let mut vk_memory = Default::default();
    // SAFETY: `alloc_info` matches `VkMemoryAllocateInfo` with dedicated
    // AHardwareBuffer import chained via `pNext`.
    let allocated = unsafe {
        (fp.allocate_memory)(
            vk_dev,
            (&raw const alloc_info).cast(),
            ptr::null(),
            &raw mut vk_memory,
        )
    };
    if allocated.as_raw() != 0 {
        // SAFETY: `vk_image` was created on `vk_dev` above and has not been bound or wrapped.
        unsafe { (fp.destroy_image)(vk_dev, vk_image, ptr::null()) };
        return Err(SurfaceRefusal::Driver);
    }

    // SAFETY: `vk_image` and `vk_memory` were just created on `vk_dev`.
    let bound = unsafe { (fp.bind_image_memory)(vk_dev, vk_image, vk_memory, 0) };
    if bound.as_raw() != 0 {
        // SAFETY: `vk_image` and `vk_memory` were created on `vk_dev` above and have not been wrapped.
        unsafe {
            (fp.destroy_image)(vk_dev, vk_image, ptr::null());
            (fp.free_memory)(vk_dev, vk_memory, ptr::null());
        }
        return Err(SurfaceRefusal::Driver);
    }

    // SAFETY: `vk_image` and `vk_memory` were created and bound on this
    // device matching the descriptor; wgpu-hal takes ownership of both.
    Ok(unsafe {
        device.texture_from_raw(
            vk_image,
            &layout.hal_descriptor(LABEL),
            None,
            wgpu::hal::vulkan::TextureMemory::Dedicated(vk_memory),
        )
    })
}
