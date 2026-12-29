//! The C structures of the NDK and of Vulkan's `AHardwareBuffer` extension
//! that the import fills. wgpu-hal's `ash` has the Vulkan ones, but this crate
//! does not name it (ADR-0444 §7).

use std::ffi::c_void;

pub(super) const VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO: i32 = 14;
pub(super) const VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO: i32 = 5;
pub(super) const VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO: i32 = 1_000_127_001;
pub(super) const VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_IMAGE_CREATE_INFO: i32 = 1_000_072_001;
pub(super) const VK_STRUCTURE_TYPE_ANDROID_HARDWARE_BUFFER_PROPERTIES_ANDROID: i32 = 1_000_129_001;
pub(super) const VK_STRUCTURE_TYPE_IMPORT_ANDROID_HARDWARE_BUFFER_INFO_ANDROID: i32 = 1_000_129_003;
pub(super) const VK_EXTERNAL_MEMORY_HANDLE_TYPE_ANDROID_HARDWARE_BUFFER_BIT_ANDROID: u32 =
    0x0000_0400;
pub(super) const VK_FORMAT_R8G8B8A8_UNORM: i32 = 37;
pub(super) const VK_FORMAT_B8G8R8A8_UNORM: i32 = 44;
pub(super) const VK_IMAGE_TYPE_2D: i32 = 1;
pub(super) const VK_IMAGE_TILING_OPTIMAL: i32 = 0;
pub(super) const VK_IMAGE_USAGE_SAMPLED_BIT: u32 = 0x0000_0004;
pub(super) const VK_SHARING_MODE_EXCLUSIVE: i32 = 0;
pub(super) const VK_SAMPLE_COUNT_1_BIT: u32 = 1;
pub(super) const VK_IMAGE_LAYOUT_UNDEFINED: i32 = 0;

#[repr(C)]
pub(super) struct AHardwareBufferDesc {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) layers: u32,
    pub(super) format: u32,
    pub(super) usage: u64,
    pub(super) stride: u32,
    pub(super) rfu0: u32,
    pub(super) rfu1: u64,
}

#[repr(C)]
pub(super) struct VkExtent3D {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) depth: u32,
}

#[repr(C)]
pub(super) struct VkExternalMemoryImageCreateInfo {
    pub(super) s_type: i32,
    pub(super) p_next: *const c_void,
    pub(super) handle_types: u32,
}

#[repr(C)]
pub(super) struct VkImageCreateInfo {
    pub(super) s_type: i32,
    pub(super) p_next: *const c_void,
    pub(super) flags: u32,
    pub(super) image_type: i32,
    pub(super) format: i32,
    pub(super) extent: VkExtent3D,
    pub(super) mip_levels: u32,
    pub(super) array_layers: u32,
    pub(super) samples: u32,
    pub(super) tiling: i32,
    pub(super) usage: u32,
    pub(super) sharing_mode: i32,
    pub(super) queue_family_index_count: u32,
    pub(super) p_queue_family_indices: *const u32,
    pub(super) initial_layout: i32,
}

#[repr(C)]
pub(super) struct VkAndroidHardwareBufferProperties {
    pub(super) s_type: i32,
    pub(super) p_next: *mut c_void,
    pub(super) allocation_size: u64,
    pub(super) memory_type_bits: u32,
}

#[repr(C)]
pub(super) struct VkImportAndroidHardwareBufferInfo {
    pub(super) s_type: i32,
    pub(super) p_next: *const c_void,
    pub(super) buffer: *mut c_void,
}

#[repr(C)]
pub(super) struct VkMemoryDedicatedAllocateInfo {
    pub(super) s_type: i32,
    pub(super) p_next: *const c_void,
    pub(super) image: u64,
    pub(super) buffer: u64,
}

#[repr(C)]
pub(super) struct VkMemoryAllocateInfo {
    pub(super) s_type: i32,
    pub(super) p_next: *const c_void,
    pub(super) allocation_size: u64,
    pub(super) memory_type_index: u32,
}

#[expect(
    unsafe_code,
    reason = "Android NDK AHardwareBuffer_describe C entry point for buffer metadata validation"
)]
#[link(name = "android", kind = "dylib")]
unsafe extern "C" {
    pub(super) fn AHardwareBuffer_describe(
        buffer: *const c_void,
        out_desc: *mut AHardwareBufferDesc,
    );
}
