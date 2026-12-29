//! An Apple `IOSurface` imported on Metal (ADR-0444 §7).

use std::ffi::{CStr, c_void};
use std::ptr::NonNull;

use flui_layer::{IoSurface, SurfaceAccess, SurfaceRefusal};

use super::SurfacePlanes;
use super::plane::{PlaneLayout, separate_planes};
use super::shape::IoSurfaceShape;

const MTL_TEXTURE_USAGE_SHADER_READ: usize = 1;
const MTL_TEXTURE_TYPE_2D: usize = 2;

#[expect(
    unsafe_code,
    reason = "IOSurface framework C entry points for Mach port lookup and plane metadata"
)]
#[link(name = "IOSurface", kind = "framework")]
unsafe extern "C" {
    fn IOSurfaceLookupFromMachPort(port: u32) -> *mut c_void;
    fn IOSurfaceGetWidth(buffer: *mut c_void) -> usize;
    fn IOSurfaceGetHeight(buffer: *mut c_void) -> usize;
    fn IOSurfaceGetPlaneCount(buffer: *mut c_void) -> usize;
    fn IOSurfaceGetWidthOfPlane(buffer: *mut c_void, plane_index: usize) -> usize;
    fn IOSurfaceGetHeightOfPlane(buffer: *mut c_void, plane_index: usize) -> usize;
    fn IOSurfaceGetPixelFormat(buffer: *mut c_void) -> u32;
}

#[expect(
    unsafe_code,
    reason = "CoreFoundation CFRelease to release the owned IOSurfaceRef"
)]
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: *const c_void);
}

#[expect(
    unsafe_code,
    reason = "Objective-C runtime entry points to build MTLTextureDescriptor and call MTLDevice"
)]
#[link(name = "objc", kind = "dylib")]
unsafe extern "C" {
    fn objc_getClass(name: *const std::ffi::c_char) -> *mut c_void;
    fn sel_registerName(name: *const std::ffi::c_char) -> *mut c_void;
    fn objc_release(obj: *mut c_void);
    fn objc_msgSend();
}

/// An `IOSurfaceRef` this import owns a reference to.
struct LiveIoSurface(NonNull<c_void>);

impl Drop for LiveIoSurface {
    #[expect(
        unsafe_code,
        reason = "releasing the CoreFoundation IOSurfaceRef acquired from IOSurfaceLookupFromMachPort"
    )]
    fn drop(&mut self) {
        // SAFETY: `self.0` is an owned +1 `IOSurfaceRef` returned by
        // `IOSurfaceLookupFromMachPort`.
        unsafe { CFRelease(self.0.as_ptr().cast_const()) };
    }
}

impl Drop for LiveIoSurface {
    #[expect(
        unsafe_code,
        reason = "releasing the CoreFoundation IOSurfaceRef acquired from IOSurfaceLookupFromMachPort"
    )]
    fn drop(&mut self) {
        // SAFETY: `self.0` is an owned +1 `IOSurfaceRef` returned by
        // `IOSurfaceLookupFromMachPort`.
        unsafe { CFRelease(self.0.as_ptr().cast_const()) };
    }
}

impl LiveIoSurface {
    /// The surface `surface`'s Mach port names.
    #[expect(
        unsafe_code,
        reason = "IOSurfaceLookupFromMachPort is a C entry point of the IOSurface framework"
    )]
    fn look_up(surface: IoSurface) -> Result<Self, SurfaceRefusal> {
        if surface.mach_port() == 0 {
            return Err(SurfaceRefusal::Driver);
        }
        // SAFETY: `IOSurfaceLookupFromMachPort` validates the Mach port and
        // returns a +1 `IOSurfaceRef` or null.
        NonNull::new(unsafe { IOSurfaceLookupFromMachPort(surface.mach_port()) })
            .map(Self)
            .ok_or(SurfaceRefusal::Driver)
    }

    /// What the surface says of itself.
    #[expect(
        unsafe_code,
        reason = "an IOSurface is described by C entry points of the IOSurface framework"
    )]
    fn shape(&self) -> IoSurfaceShape {
        let ptr = self.0.as_ptr();
        // SAFETY: `ptr` is a live `IOSurfaceRef`, whose reference `self`
        // holds, and only the planes it counts are asked for.
        unsafe {
            let plane_count = IOSurfaceGetPlaneCount(ptr);
            let (plane0_size, plane1_size) = if plane_count >= 2 {
                (
                    (
                        IOSurfaceGetWidthOfPlane(ptr, 0),
                        IOSurfaceGetHeightOfPlane(ptr, 0),
                    ),
                    Some((
                        IOSurfaceGetWidthOfPlane(ptr, 1),
                        IOSurfaceGetHeightOfPlane(ptr, 1),
                    )),
                )
            } else {
                ((IOSurfaceGetWidth(ptr), IOSurfaceGetHeight(ptr)), None)
            };
            IoSurfaceShape {
                width: IOSurfaceGetWidth(ptr),
                height: IOSurfaceGetHeight(ptr),
                plane_count,
                pixel_format: IOSurfaceGetPixelFormat(ptr),
                plane0_size,
                plane1_size,
            }
        }
    }
}

/// An `MTLTextureDescriptor` this import owns a reference to.
struct TextureDescriptor(NonNull<c_void>);

impl Drop for TextureDescriptor {
    #[expect(
        unsafe_code,
        reason = "releasing an owned +1 Objective-C object created via alloc/init"
    )]
    fn drop(&mut self) {
        // SAFETY: `self.0` is an owned +1 Objective-C object created via
        // `[[MTLTextureDescriptor alloc] init]`.
        unsafe { objc_release(self.0.as_ptr()) };
    }
}

impl TextureDescriptor {
    /// A sampled 2D texture of `layout`, one level of one layer.
    ///
    /// The descriptor is allocated and initialized, not an autoreleased
    /// convenience object: a raster thread has no autorelease pool to free it.
    #[expect(
        unsafe_code,
        reason = "MTLTextureDescriptor is made and filled by Objective-C messages"
    )]
    fn new(layout: PlaneLayout) -> Result<Self, SurfaceRefusal> {
        let pixel_format = metal_format(layout.format)?;
        let (width, height) = layout.size;
        // SAFETY: `MTLTextureDescriptor` is a valid NUL-terminated class name.
        let class = unsafe { objc_getClass(c"MTLTextureDescriptor".as_ptr()) };
        if class.is_null() {
            return Err(SurfaceRefusal::Driver);
        }
        // SAFETY: casting `objc_msgSend` to exact non-variadic selector
        // signatures follows the Apple Objective-C ABI on arm64 and x86_64.
        let made = unsafe {
            type MsgObj = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
            let msg_obj = std::mem::transmute::<*const (), MsgObj>(objc_msgSend as *const ());
            let allocated = msg_obj(class, selector(c"alloc"));
            if allocated.is_null() {
                return Err(SurfaceRefusal::Driver);
            }
            msg_obj(allocated, selector(c"init"))
        };
        let descriptor = Self(NonNull::new(made).ok_or(SurfaceRefusal::Driver)?);
        // SAFETY: `descriptor` is a live `MTLTextureDescriptor`; each setter
        // takes a single `NSUInteger` (`usize`) argument.
        unsafe {
            type SetUsize = unsafe extern "C" fn(*mut c_void, *mut c_void, usize);
            let set_usize = std::mem::transmute::<*const (), SetUsize>(objc_msgSend as *const ());
            let ptr = descriptor.0.as_ptr();
            set_usize(ptr, selector(c"setTextureType:"), MTL_TEXTURE_TYPE_2D);
            set_usize(ptr, selector(c"setPixelFormat:"), pixel_format);
            set_usize(ptr, selector(c"setWidth:"), width as usize);
            set_usize(ptr, selector(c"setHeight:"), height as usize);
            set_usize(ptr, selector(c"setMipmapLevelCount:"), 1);
            set_usize(ptr, selector(c"setUsage:"), MTL_TEXTURE_USAGE_SHADER_READ);
        }
        Ok(descriptor)
    }
}

/// The `MTLPixelFormat` a plane of `format` is read in.
fn metal_format(format: wgpu::TextureFormat) -> Result<usize, SurfaceRefusal> {
    match format {
        wgpu::TextureFormat::R8Unorm => Ok(10),
        wgpu::TextureFormat::R16Unorm => Ok(20),
        wgpu::TextureFormat::Rg8Unorm => Ok(30),
        wgpu::TextureFormat::Rg16Unorm => Ok(60),
        wgpu::TextureFormat::Rgba8Unorm => Ok(70),
        wgpu::TextureFormat::Bgra8Unorm => Ok(80),
        _ => Err(SurfaceRefusal::Unsupported),
    }
}

#[expect(
    unsafe_code,
    reason = "a selector is registered by a C entry point of the Objective-C runtime"
)]
fn selector(name: &CStr) -> *mut c_void {
    // SAFETY: `name` is a NUL-terminated C string.
    unsafe { sel_registerName(name.as_ptr()) }
}

/// Imports the `IOSurface` a Mach port send right names: each plane is a
/// Metal texture over the surface's own memory.
pub(super) fn import(
    device: &wgpu::Device,
    access: &SurfaceAccess,
    surface: IoSurface,
) -> Result<SurfacePlanes, SurfaceRefusal> {
    let layouts = separate_planes(device, access)?;
    // The backend is asked before the Mach port is looked up.
    let metal = metal_device(device)?;
    let surface = LiveIoSurface::look_up(surface)?;
    if !surface
        .shape()
        .is_sampled_as(access.format(), access.size())
    {
        return Err(SurfaceRefusal::Layout);
    }
    let import = |index, layout| import_plane(device, metal, &surface, index, layout);
    Ok(SurfacePlanes {
        first: import(0, layouts.first)?,
        chroma: layouts.chroma.map(|layout| import(1, layout)).transpose()?,
    })
}

/// The `id<MTLDevice>` behind `device`, borrowed: `device` keeps it alive.
#[expect(
    unsafe_code,
    reason = "a device's `id<MTLDevice>` is read only through wgpu's hal, whose `as_hal` is an `unsafe fn`"
)]
fn metal_device(device: &wgpu::Device) -> Result<*mut c_void, SurfaceRefusal> {
    // SAFETY: `as_hal` guard is used only to borrow the raw `MTLDevice`
    // pointer for texture creation and dropped before any `wgpu::Device` call.
    let Some(hal_device) = (unsafe { device.as_hal::<wgpu::hal::api::Metal>() }) else {
        return Err(SurfaceRefusal::Unsupported);
    };
    let raw_device: *mut c_void = {
        let raw_ref = hal_device.raw_device();
        // SAFETY: `objc2::rc::Retained<ProtocolObject<dyn MTLDevice>>` is a
        // `#[repr(transparent)]` wrapper around `NonNull<MTLDevice>`.
        unsafe { *std::ptr::from_ref(raw_ref).cast::<*mut c_void>() }
    };
    drop(hal_device);
    Ok(raw_device)
}

/// The texture of `surface`'s plane `index`.
#[expect(
    unsafe_code,
    reason = "wraps a +1 id<MTLTexture> created from IOSurface into wgpu::hal::metal::Texture without adding objc2-metal to Cargo.toml"
)]
fn import_plane(
    device: &wgpu::Device,
    metal: *mut c_void,
    surface: &LiveIoSurface,
    index: usize,
    layout: PlaneLayout,
) -> Result<wgpu::Texture, SurfaceRefusal> {
    let descriptor = TextureDescriptor::new(layout)?;
    // `newTextureWithDescriptor:iosurface:plane:` returns an owned (+1) `id<MTLTexture>`.
    // SAFETY: `metal`, `descriptor` and `surface` are live Metal/CF objects
    // for the duration of this message send.
    let raw = unsafe {
        type NewTex = unsafe extern "C" fn(
            *mut c_void,
            *mut c_void,
            *mut c_void,
            *mut c_void,
            usize,
        ) -> *mut c_void;
        let new_tex = std::mem::transmute::<*const (), NewTex>(objc_msgSend as *const ());
        new_tex(
            metal,
            selector(c"newTextureWithDescriptor:iosurface:plane:"),
            descriptor.0.as_ptr(),
            surface.0.as_ptr(),
            index,
        )
    };
    let raw = NonNull::new(raw).ok_or(SurfaceRefusal::Driver)?;
    // SAFETY: `raw` is an owned +1 2D `MTLTexture` created on this device for
    // the plane, in the layout's format and size.
    let texture = unsafe { wrap(raw, layout, wgpu::hal::metal::Device::texture_from_raw) };
    // SAFETY: `texture` wraps the IOSurface plane on this Metal device: one
    // level of one layer in the layout's format and size, made for sampling.
    Ok(unsafe {
        layout.adopt::<wgpu::hal::api::Metal>(device, texture, "IOSurface external plane")
    })
}

/// `raw` as wgpu-hal's texture. `R` and `T` are the `objc2` types of
/// `constructor`'s signature, which this crate does not name.
///
/// # Safety
/// `raw` is an owned +1 2D `MTLTexture` of `layout`, whose reference passes to
/// the result, and `constructor` is `wgpu::hal::metal::Device::texture_from_raw`.
#[expect(
    unsafe_code,
    reason = "an `objc2` type is made from its pointer without the crate that names it"
)]
unsafe fn wrap<R, T>(
    raw: NonNull<c_void>,
    layout: PlaneLayout,
    constructor: unsafe fn(
        R,
        wgpu::TextureFormat,
        T,
        u32,
        u32,
        wgpu::hal::CopyExtent,
        Option<wgpu::hal::DropCallback>,
    ) -> wgpu::hal::metal::Texture,
) -> wgpu::hal::metal::Texture {
    let (width, height) = layout.size;
    let copy_size = wgpu::hal::CopyExtent {
        width,
        height,
        depth: 1,
    };
    // SAFETY: `Retained<ProtocolObject<dyn MTLTexture>>` is
    // `#[repr(transparent)]` around `NonNull<MTLTexture>` and owns the
    // +1 reference returned by `newTextureWithDescriptor:iosurface:plane:`.
    let raw: R = unsafe { std::mem::transmute_copy(&raw) };
    // SAFETY: `MTLTextureType` is `#[repr(transparent)]` around `usize` (`NSUInteger`).
    let raw_type: T = unsafe { std::mem::transmute_copy(&MTL_TEXTURE_TYPE_2D) };
    // SAFETY: `raw` is a live +1 2D `MTLTexture` matching the format and `copy_size`.
    unsafe { constructor(raw, layout.format, raw_type, 1, 1, copy_size, None) }
}
