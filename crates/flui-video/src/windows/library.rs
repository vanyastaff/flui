//! What every player of a UI runtime shares: Media Foundation, and the device its pictures are
//! drawn by.

use std::cell::RefCell;
use std::ffi::c_void;
use std::rc::Rc;

use flui_platform::UnsupportedReason;
use windows::Win32::Foundation::{ERROR_PROC_NOT_FOUND, HMODULE};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_FLAG, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
    D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device, ID3D11Multithread,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Media::MediaFoundation::{
    CLSID_MFMediaEngineClassFactory, IMFAttributes, IMFDXGIDeviceManager,
    IMFMediaEngineClassFactory, MF_VERSION, MFSTARTUP_FULL,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::core::{HRESULT, Interface as _, PCSTR, s, w};

/// Made with the first video, and let go with the UI runtime and its last video.
#[derive(Default)]
pub(super) struct Shared(Rc<RefCell<Option<Rc<Library>>>>);

impl Shared {
    /// The library, begun if it is not, or if its graphics device is gone with its adapter or its
    /// driver.
    pub(super) fn library(&self) -> Result<Rc<Library>, UnsupportedReason> {
        if let Some(library) = &*self.0.borrow()
            && library.has_its_device()
        {
            return Ok(Rc::clone(library));
        }
        // An edition of Windows without its media features has no such files, or empty ones.
        let library = Library::begin().map_err(|_| UnsupportedReason::NotOnThisDevice)?;
        let library = Rc::new(library);
        self.0.replace(Some(Rc::clone(&library)));
        Ok(library)
    }
}

impl Clone for Shared {
    fn clone(&self) -> Self {
        Self(Rc::clone(&self.0))
    }
}

type Startup = unsafe extern "system" fn(u32, u32) -> HRESULT;
type Shutdown = unsafe extern "system" fn() -> HRESULT;
type CreateAttributes = unsafe extern "system" fn(*mut *mut c_void, u32) -> HRESULT;
type CreateDeviceManager = unsafe extern "system" fn(*mut u32, *mut *mut c_void) -> HRESULT;

/// Media Foundation, begun: it ends with this.
pub(super) struct Library {
    pub(super) factory: IMFMediaEngineClassFactory,
    pub(super) devices: IMFDXGIDeviceManager,
    device: ID3D11Device,
    create_attributes: CreateAttributes,
    /// The last one to go.
    _shutdown_on_drop: ShutdownOnDrop,
}

struct ShutdownOnDrop(Shutdown);

impl Drop for ShutdownOnDrop {
    fn drop(&mut self) {
        // SAFETY: the end of the one beginning this stands for; the module is never unloaded.
        let _ = unsafe { (self.0)() };
    }
}

impl Library {
    /// The functions are taken as the application runs: one that links them does not start on a
    /// Windows without them.
    fn begin() -> windows::core::Result<Self> {
        // SAFETY: a library of the system's, from the system's folder alone, never unloaded.
        let module =
            unsafe { LoadLibraryExW(w!("mfplat.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }?;
        let begins = function(module, s!("MFStartup"))?;
        let ends = function(module, s!("MFShutdown"))?;
        let attributes = function(module, s!("MFCreateAttributes"))?;
        let manager = function(module, s!("MFCreateDXGIDeviceManager"))?;
        // SAFETY: the signatures of `mfapi.h`.
        let (begins, ends, create_attributes, create_manager) = unsafe {
            (
                std::mem::transmute::<Function, Startup>(begins),
                std::mem::transmute::<Function, Shutdown>(ends),
                std::mem::transmute::<Function, CreateAttributes>(attributes),
                std::mem::transmute::<Function, CreateDeviceManager>(manager),
            )
        };
        // SAFETY: a call without pointers, ended once by `ShutdownOnDrop`.
        unsafe { begins(MF_VERSION, MFSTARTUP_FULL) }.ok()?;
        let shutdown_on_drop = ShutdownOnDrop(ends);
        let (devices, device) = devices(create_manager)?;
        Ok(Self {
            // SAFETY: a class of the system's, on a thread with an apartment.
            factory: unsafe {
                CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)
            }?,
            devices,
            device,
            create_attributes,
            _shutdown_on_drop: shutdown_on_drop,
        })
    }

    fn has_its_device(&self) -> bool {
        // SAFETY: a call on an object of this thread.
        unsafe { self.device.GetDeviceRemovedReason() }.is_ok()
    }

    /// An empty set of attributes, with room for `count`.
    pub(super) fn attributes(&self, count: u32) -> windows::core::Result<IMFAttributes> {
        let mut made = std::ptr::null_mut();
        // SAFETY: an out-parameter of this frame, which holds a reference of ours where the call
        // says that it is made.
        unsafe {
            (self.create_attributes)(&raw mut made, count).ok()?;
            Ok(IMFAttributes::from_raw(made))
        }
    }
}

type Function = unsafe extern "system" fn() -> isize;

fn function(module: HMODULE, name: PCSTR) -> windows::core::Result<Function> {
    // SAFETY: a module that is loaded and a name that ends with a zero.
    unsafe { GetProcAddress(module, name) }
        .ok_or_else(|| windows::core::Error::from_hresult(ERROR_PROC_NOT_FOUND.to_hresult()))
}

/// The device films are decoded on, in the hands of what lends it to the players' threads.
fn devices(
    create: CreateDeviceManager,
) -> windows::core::Result<(IMFDXGIDeviceManager, ID3D11Device)> {
    let (mut token, mut made) = (0, std::ptr::null_mut());
    let mut device: Option<ID3D11Device> = None;
    // SAFETY: calls whose out-parameters are of this frame; what they hold is a reference of ours
    // where the call says that it is made.
    unsafe {
        let mut create_on = |driver, decodes| {
            D3D11CreateDevice(
                None,
                driver,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | decodes,
                None,
                D3D11_SDK_VERSION,
                Some(&raw mut device),
                None,
                None,
            )
        };
        // Where no adapter decodes films, the engine does it on the processor.
        create_on(D3D_DRIVER_TYPE_HARDWARE, D3D11_CREATE_DEVICE_VIDEO_SUPPORT)
            .or_else(|_| create_on(D3D_DRIVER_TYPE_WARP, D3D11_CREATE_DEVICE_FLAG(0)))?;
        let device = device.ok_or_else(windows::core::Error::empty)?;
        // The players of several films draw by it, each on threads of its own.
        let _ = (device.cast::<ID3D11Multithread>()?).SetMultithreadProtected(true);
        create(&raw mut token, &raw mut made).ok()?;
        let devices = IMFDXGIDeviceManager::from_raw(made);
        devices.ResetDevice(&device.cast::<IDXGIDevice>()?, token)?;
        Ok((devices, device))
    }
}
