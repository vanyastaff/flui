//! Build-gated `user32.dll` DPI functions above the Windows 10 1507 floor (build 10240).
//!
//! `windows-rs` links Win32 C functions through `raw-dylib`, which writes each called function into
//! the executable's PE Import Address Table. Calling a function added after build 10240 directly
//! makes the Windows loader abort the process before `main` on Windows 10 1507, 1511 and 1607.
//!
//! [`Win32Dpi`] resolves the post-10240 `user32.dll` functions at runtime with `LoadLibraryExW`
//! (`LOAD_LIBRARY_SEARCH_SYSTEM32`) and `GetProcAddress`, gated by [`Dpi1607`] (build 14393) and
//! [`Dpi1703`] (build 15063), and stores the resolved pointers on the platform instance rather than
//! in a process-wide `static` (ADR-0097). On builds below a gate, or when `WindowsPlatform::at_build`
//! runs at the floor in a test, each method falls back to baseline Win32 and `shcore.dll` APIs
//! present at build 10240.

use std::ffi::{CStr, c_void};
use std::sync::Arc;

use windows::Win32::Foundation::{
    ERROR_INVALID_PARAMETER, FreeLibrary, HMODULE, HWND, RECT, SetLastError,
};
use windows::Win32::Graphics::Gdi::{
    GetDC, GetDeviceCaps, LOGPIXELSX, MONITOR_DEFAULTTONEAREST, MonitorFromWindow, ReleaseDC,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, MDT_EFFECTIVE_DPI, PROCESS_PER_MONITOR_DPI_AWARE, SetProcessDpiAwareness,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, GetSystemMetrics, IsWindow, SYSTEM_METRICS_INDEX, WINDOW_EX_STYLE,
    WINDOW_STYLE,
};
use windows::core::{PCSTR, PCWSTR, w};

use crate::version::gate::windows::{CompositorClock, Dpi1607, Dpi1703, WindowsBuild};

/// `USER_DEFAULT_SCREEN_DPI` (`96`).
const BASE_DPI: u32 = 96;

/// `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE` (`(DPI_AWARENESS_CONTEXT)-3`), valid from build 14393.
const PER_MONITOR_AWARE_CONTEXT: isize = -3;

/// `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2` (`(DPI_AWARENESS_CONTEXT)-4`), valid from build 15063.
const PER_MONITOR_AWARE_V2_CONTEXT: isize = -4;

/// Untyped Win32 function pointer returned by `GetProcAddress`.
pub(crate) type RawFn = unsafe extern "system" fn() -> isize;

/// Where exported functions are looked up by name.
pub(crate) trait SymbolSource: Send + Sync {
    /// The address of `name`, if exported by the underlying module.
    fn symbol(&self, name: &CStr) -> Option<RawFn>;
}

/// A module loaded from `%SystemRoot%\System32` and freed when the last handle drops.
pub(crate) struct System32Library {
    /// Non-zero `HMODULE` stored as `isize` so the handle is `Send + Sync` without `unsafe impl`.
    module: isize,
}

impl System32Library {
    /// Open `dll` from `System32` only (`LOAD_LIBRARY_SEARCH_SYSTEM32`).
    fn open(dll: PCWSTR) -> Option<Arc<Self>> {
        // SAFETY: callers pass a static NUL-terminated UTF-16 DLL name and
        // `LOAD_LIBRARY_SEARCH_SYSTEM32` restricts resolution to `%SystemRoot%\System32`.
        let handle = unsafe { LoadLibraryExW(dll, None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
            .ok()
            .filter(|handle| !handle.is_invalid())?;
        Some(Arc::new(Self {
            module: handle.0 as isize,
        }))
    }

    /// Open `user32.dll` from `System32` only.
    fn open_user32() -> Option<Arc<Self>> {
        Self::open(w!("user32.dll"))
    }

    /// Open `dcomp.dll` from `System32` only.
    fn open_dcomp() -> Option<Arc<Self>> {
        Self::open(w!("dcomp.dll"))
    }
}

impl std::fmt::Debug for System32Library {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("System32Library")
            .field("loaded", &(self.module != 0))
            .finish()
    }
}

impl SymbolSource for System32Library {
    fn symbol(&self, name: &CStr) -> Option<RawFn> {
        // SAFETY: `self.module` is a live `HMODULE` returned by `LoadLibraryExW` and freed only in
        // `Drop`; `name` is NUL-terminated.
        unsafe {
            GetProcAddress(
                HMODULE(self.module as *mut c_void),
                PCSTR(name.as_ptr().cast::<u8>()),
            )
        }
    }
}

impl Drop for System32Library {
    fn drop(&mut self) {
        // SAFETY: `self.module` came from `LoadLibraryExW` in `open`, and every resolved function
        // pointer holds an `Arc<System32Library>` keeping the module loaded.
        let _ = unsafe { FreeLibrary(HMODULE(self.module as *mut c_void)) };
    }
}

type GetDpiForSystemFn = unsafe extern "system" fn() -> u32;
type GetDpiForWindowFn = unsafe extern "system" fn(HWND) -> u32;
type GetSystemMetricsForDpiFn = unsafe extern "system" fn(i32, u32) -> i32;
type AdjustWindowRectExForDpiFn = unsafe extern "system" fn(*mut RECT, u32, i32, u32, u32) -> i32;
type SetThreadDpiAwarenessContextFn = unsafe extern "system" fn(isize) -> isize;
type SetProcessDpiAwarenessContextFn = unsafe extern "system" fn(isize) -> i32;
type BoostCompositorClockFn = unsafe extern "system" fn(i32) -> i32;

/// Cast a `GetProcAddress` pointer to its declared Win32 signature `F`.
///
/// # Safety
/// `F` must be a function pointer type matching the exact Win32 ABI of `name`.
unsafe fn bind<F: Copy>(source: &dyn SymbolSource, name: &'static CStr) -> Option<F> {
    const {
        assert!(size_of::<F>() == size_of::<RawFn>());
    }
    let raw = source.symbol(name)?;
    // SAFETY: `F` and `RawFn` are both `extern "system"` function pointers of identical size, and
    // the caller guarantees `F` matches the exported ABI of `name`.
    Some(unsafe { std::mem::transmute_copy::<RawFn, F>(&raw) })
}

/// Build-gated `user32.dll` DPI entry points and their build-10240 fallbacks, owned by a platform
/// instance (`WindowSet`, `WindowContext`, `WindowsReads`).
#[derive(Clone)]
pub(crate) struct Win32Dpi {
    library: Option<Arc<System32Library>>,
    has_per_monitor_v2: bool,
    get_dpi_for_system: Option<GetDpiForSystemFn>,
    get_dpi_for_window: Option<GetDpiForWindowFn>,
    get_system_metrics_for_dpi: Option<GetSystemMetricsForDpiFn>,
    adjust_window_rect_for_dpi: Option<AdjustWindowRectExForDpiFn>,
    set_thread_dpi_awareness_context: Option<SetThreadDpiAwarenessContextFn>,
    set_process_dpi_awareness_context: Option<SetProcessDpiAwarenessContextFn>,
}

impl std::fmt::Debug for Win32Dpi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Win32Dpi")
            .field("loaded", &self.library.is_some())
            .field("dpi_1607", &self.get_dpi_for_window.is_some())
            .field(
                "dpi_1703",
                &self.set_process_dpi_awareness_context.is_some(),
            )
            .finish_non_exhaustive()
    }
}

impl Win32Dpi {
    /// Resolve the `user32.dll` DPI entry points allowed by `build`.
    pub(crate) fn for_build(build: WindowsBuild) -> Self {
        if build.since::<Dpi1607>().is_none() {
            return Self::empty();
        }
        let Some(library) = System32Library::open_user32() else {
            return Self::empty();
        };
        let mut resolved = Self::from_source(build, library.as_ref());
        resolved.library = Some(library);
        resolved
    }

    /// Resolve the DPI entry points allowed by `build` from `source`.
    pub(crate) fn from_source(build: WindowsBuild, source: &dyn SymbolSource) -> Self {
        if build.since::<Dpi1607>().is_none() {
            return Self::empty();
        }
        let has_per_monitor_v2 = build.since::<Dpi1703>().is_some();
        // SAFETY: each `bind` pairs the exact `user32.dll` symbol name with its WinUser.h ABI.
        unsafe {
            Self {
                library: None,
                has_per_monitor_v2,
                get_dpi_for_system: bind::<GetDpiForSystemFn>(source, c"GetDpiForSystem"),
                get_dpi_for_window: bind::<GetDpiForWindowFn>(source, c"GetDpiForWindow"),
                get_system_metrics_for_dpi: bind::<GetSystemMetricsForDpiFn>(
                    source,
                    c"GetSystemMetricsForDpi",
                ),
                adjust_window_rect_for_dpi: bind::<AdjustWindowRectExForDpiFn>(
                    source,
                    c"AdjustWindowRectExForDpi",
                ),
                set_thread_dpi_awareness_context: bind::<SetThreadDpiAwarenessContextFn>(
                    source,
                    c"SetThreadDpiAwarenessContext",
                ),
                set_process_dpi_awareness_context: if has_per_monitor_v2 {
                    bind::<SetProcessDpiAwarenessContextFn>(
                        source,
                        c"SetProcessDpiAwarenessContext",
                    )
                } else {
                    None
                },
            }
        }
    }

    const fn empty() -> Self {
        Self {
            library: None,
            has_per_monitor_v2: false,
            get_dpi_for_system: None,
            get_dpi_for_window: None,
            get_system_metrics_for_dpi: None,
            adjust_window_rect_for_dpi: None,
            set_thread_dpi_awareness_context: None,
            set_process_dpi_awareness_context: None,
        }
    }

    /// Ask for Per-Monitor v2 DPI awareness on builds from 15063 on, or `shcore.dll` Per-Monitor
    /// DPI awareness on earlier builds. Failure when awareness was already set by the host process
    /// or its manifest is expected and ignored.
    pub(crate) fn enable_process_per_monitor_dpi(&self) {
        if let Some(set_context) = self.set_process_dpi_awareness_context {
            // SAFETY: passes the constant `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2` handle value
            // with no pointers; failure when already set is non-fatal.
            let _ = unsafe { set_context(PER_MONITOR_AWARE_V2_CONTEXT) };
            return;
        }
        // SAFETY: `SetProcessDpiAwareness` (`shcore.dll`, Windows 8.1+) takes an enum value by
        // value; `E_ACCESSDENIED` when already locked is ignored.
        let _ = unsafe { SetProcessDpiAwareness(PROCESS_PER_MONITOR_DPI_AWARE) };
    }

    /// Put the calling worker thread into per-monitor physical-pixel coordinates where the OS
    /// supports thread-scoped DPI contexts (v2 on 15063+, v1 on 14393..15063). Below 14393 all
    /// threads share the process DPI awareness set at admission.
    pub(crate) fn enable_thread_per_monitor_dpi(&self) {
        let Some(set_thread) = self.set_thread_dpi_awareness_context else {
            return;
        };
        let context = if self.has_per_monitor_v2 {
            PER_MONITOR_AWARE_V2_CONTEXT
        } else {
            PER_MONITOR_AWARE_CONTEXT
        };
        // SAFETY: sets only the calling thread's DPI awareness context using a constant pseudo-handle
        // valid on the gated build (`-4` on 15063+, `-3` on 14393+).
        let _ = unsafe { set_thread(context) };
    }

    /// The system DPI (`GetDpiForSystem` on 14393+, or `GetDeviceCaps(LOGPIXELSX)` on the screen
    /// DC at the floor).
    pub(crate) fn system_dpi(&self) -> u32 {
        if let Some(get_system) = self.get_dpi_for_system {
            // SAFETY: `GetDpiForSystem` takes no arguments and reads thread/process state.
            return unsafe { get_system() };
        }
        // SAFETY: `GetDC(None)` acquires a shared screen DC released immediately via `ReleaseDC`;
        // `GetDeviceCaps` reads `LOGPIXELSX` by value.
        unsafe {
            let hdc = GetDC(None);
            if hdc.is_invalid() {
                return BASE_DPI;
            }
            let pixels = GetDeviceCaps(Some(hdc), LOGPIXELSX);
            let _ = ReleaseDC(None, hdc);
            u32::try_from(pixels)
                .ok()
                .filter(|dpi| *dpi > 0)
                .unwrap_or(BASE_DPI)
        }
    }

    /// The effective DPI of `hwnd`, or `0` when `hwnd` is not a live window (matching
    /// `GetDpiForWindow`). On builds below 14393, reads `GetDpiForMonitor(MDT_EFFECTIVE_DPI)` for
    /// `hwnd`'s monitor and falls back to [`Self::system_dpi`].
    pub(crate) fn window_dpi(&self, hwnd: HWND) -> u32 {
        if let Some(get_window) = self.get_dpi_for_window {
            // SAFETY: `GetDpiForWindow` validates `hwnd` in Win32 and returns `0` for a stale or
            // null handle.
            return unsafe { get_window(hwnd) };
        }
        // SAFETY: `IsWindow` validates `hwnd` without dereferencing it.
        if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
            return 0;
        }
        let (mut dpi_x, mut dpi_y) = (0_u32, 0_u32);
        // SAFETY: `MonitorFromWindow` accepts any `HWND` and returns the nearest monitor handle;
        // `dpi_x` and `dpi_y` are stack out-parameters.
        let queried = unsafe {
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut dpi_x, &raw mut dpi_y)
        };
        if queried.is_ok() && dpi_x > 0 {
            dpi_x
        } else {
            self.system_dpi()
        }
    }

    /// Query a system metric scaled to `dpi` (`GetSystemMetricsForDpi` on 14393+, or
    /// `GetSystemMetrics` scaled from [`Self::system_dpi`] at the floor).
    pub(crate) fn system_metrics(&self, index: SYSTEM_METRICS_INDEX, dpi: u32) -> i32 {
        if let Some(get_metrics) = self.get_system_metrics_for_dpi {
            // SAFETY: scalar metric query taking plain integers.
            return unsafe { get_metrics(index.0, dpi) };
        }
        if dpi == 0 {
            // SAFETY: sets only the calling thread's Win32 last-error slot, matching
            // `GetSystemMetricsForDpi` when `dpi == 0`.
            unsafe { SetLastError(ERROR_INVALID_PARAMETER) };
            return 0;
        }
        // SAFETY: scalar metric query taking the index by value.
        let base = unsafe { GetSystemMetrics(index) };
        if base == 0 {
            return 0;
        }
        scale_signed_saturated(base, dpi, self.system_dpi().max(1))
    }

    /// Expand client `rect` to include the non-client frame of `style`/`ex_style` at `dpi`
    /// (`AdjustWindowRectExForDpi` on 14393+, or `AdjustWindowRectEx`'s frame deltas scaled from
    /// [`Self::system_dpi`] at the floor).
    pub(crate) fn adjust_window_rect(
        &self,
        rect: &mut RECT,
        style: WINDOW_STYLE,
        has_menu: bool,
        ex_style: WINDOW_EX_STYLE,
        dpi: u32,
    ) -> windows::core::Result<()> {
        if let Some(adjust) = self.adjust_window_rect_for_dpi {
            // SAFETY: `rect` is a valid mutable `RECT` reference outliving the call; the remaining
            // arguments are plain integer flags.
            let ok = unsafe {
                adjust(
                    &raw mut *rect,
                    style.0,
                    i32::from(has_menu),
                    ex_style.0,
                    dpi,
                )
            };
            if ok == 0 {
                return Err(windows::core::Error::from_thread());
            }
            return Ok(());
        }
        if dpi == 0 {
            return Err(windows::Win32::Foundation::E_INVALIDARG.into());
        }
        let mut frame = RECT::default();
        // SAFETY: `frame` is a stack `RECT` passed as an in/out parameter; `AdjustWindowRectEx`
        // has been exported by `user32.dll` since Windows 2000.
        unsafe { AdjustWindowRectEx(&raw mut frame, style, has_menu, ex_style) }?;
        let base_dpi = self.system_dpi().max(1);
        let invalid = || windows::core::Error::from(windows::Win32::Foundation::E_INVALIDARG);
        let left = rect
            .left
            .checked_add(scale_signed_checked(frame.left, dpi, base_dpi).ok_or_else(invalid)?)
            .ok_or_else(invalid)?;
        let top = rect
            .top
            .checked_add(scale_signed_checked(frame.top, dpi, base_dpi).ok_or_else(invalid)?)
            .ok_or_else(invalid)?;
        let right = rect
            .right
            .checked_add(scale_signed_checked(frame.right, dpi, base_dpi).ok_or_else(invalid)?)
            .ok_or_else(invalid)?;
        let bottom = rect
            .bottom
            .checked_add(scale_signed_checked(frame.bottom, dpi, base_dpi).ok_or_else(invalid)?)
            .ok_or_else(invalid)?;
        *rect = RECT {
            left,
            top,
            right,
            bottom,
        };
        Ok(())
    }
}

/// Scale `value` by `target_dpi / base_dpi` in `i64` with half-away-from-zero rounding, returning
/// `None` if the result overflows `i32`.
fn scale_signed_checked(value: i32, target_dpi: u32, base_dpi: u32) -> Option<i32> {
    let denom = i64::from(base_dpi.max(1));
    let numerator = i64::from(value) * i64::from(target_dpi);
    let rounded = if numerator >= 0 {
        (numerator + denom / 2) / denom
    } else {
        (numerator - denom / 2) / denom
    };
    i32::try_from(rounded).ok()
}

/// [`scale_signed_checked`] saturating to `i32::MIN..=i32::MAX`.
fn scale_signed_saturated(value: i32, target_dpi: u32, base_dpi: u32) -> i32 {
    let denom = i64::from(base_dpi.max(1));
    let numerator = i64::from(value) * i64::from(target_dpi);
    let rounded = if numerator >= 0 {
        (numerator + denom / 2) / denom
    } else {
        (numerator - denom / 2) / denom
    };
    i32::try_from(rounded).unwrap_or(if rounded >= 0 { i32::MAX } else { i32::MIN })
}

/// Build-gated Windows 11 `dcomp.dll` compositor clock boost entry point (`DCompositionBoostCompositorClock`).
///
/// Resolved dynamically from `%SystemRoot%\System32\dcomp.dll` behind [`CompositorClock`] (build
/// 22000) so the executable carries no static `dcomp.dll` import above the build 10240 floor.
#[derive(Clone)]
pub(crate) struct Win32CompositorClock {
    library: Option<Arc<System32Library>>,
    boost_compositor_clock: Option<BoostCompositorClockFn>,
}

impl std::fmt::Debug for Win32CompositorClock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Win32CompositorClock")
            .field("loaded", &self.library.is_some())
            .field("boost", &self.boost_compositor_clock.is_some())
            .finish()
    }
}

impl Win32CompositorClock {
    /// Resolve `DCompositionBoostCompositorClock` when `build` reaches [`CompositorClock`].
    pub(crate) fn for_build(build: WindowsBuild) -> Self {
        if build.since::<CompositorClock>().is_none() {
            return Self::empty();
        }
        let Some(library) = System32Library::open_dcomp() else {
            return Self::empty();
        };
        let mut api = Self::from_source(build, library.as_ref());
        api.library = Some(library);
        api
    }

    /// Resolve compositor clock entry points from `source` according to `build`.
    pub(crate) fn from_source(build: WindowsBuild, source: &dyn SymbolSource) -> Self {
        if build.since::<CompositorClock>().is_none() {
            return Self::empty();
        }
        // SAFETY: `DCompositionBoostCompositorClock` has C signature `HRESULT (BOOL enable)`.
        let boost_compositor_clock =
            unsafe { bind::<BoostCompositorClockFn>(source, c"DCompositionBoostCompositorClock") };
        Self {
            library: None,
            boost_compositor_clock,
        }
    }

    const fn empty() -> Self {
        Self {
            library: None,
            boost_compositor_clock: None,
        }
    }

    /// Request or release Dynamic Refresh Rate boost. Returns `true` when the OS call succeeds.
    pub(crate) fn set_boost(&self, enable: bool) -> bool {
        let Some(boost) = self.boost_compositor_clock else {
            return false;
        };
        // SAFETY: `boost` was bound to `DCompositionBoostCompositorClock` and `self.library` keeps
        // `dcomp.dll` loaded for the lifetime of `self`.
        unsafe { boost(i32::from(enable)) >= 0 }
    }
}

/// Safe PE32 / PE32+ Import Directory reader pinning `flui-native` to zero static imports above
/// `WINDOWS_BUILD` (`10240`).
#[cfg(test)]
#[forbid(unsafe_code)]
mod pe_imports {
    #[derive(Debug, Clone)]
    struct Section {
        virtual_address: u32,
        virtual_size: u32,
        raw_offset: u32,
        raw_size: u32,
    }

    fn u16_le(bytes: &[u8], at: usize) -> Option<u16> {
        let slice = bytes.get(at..at.checked_add(2)?)?;
        Some(u16::from_le_bytes([slice[0], slice[1]]))
    }

    fn u32_le(bytes: &[u8], at: usize) -> Option<u32> {
        let slice = bytes.get(at..at.checked_add(4)?)?;
        Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
    }

    fn u64_le(bytes: &[u8], at: usize) -> Option<u64> {
        let slice = bytes.get(at..at.checked_add(8)?)?;
        Some(u64::from_le_bytes([
            slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
        ]))
    }

    fn rva_to_offset(sections: &[Section], rva: u32) -> Option<usize> {
        for section in sections {
            let span = section.virtual_size.max(section.raw_size);
            if rva >= section.virtual_address
                && let Some(delta) = rva.checked_sub(section.virtual_address)
                && delta < span
                && delta < section.raw_size
            {
                return usize::try_from(section.raw_offset.checked_add(delta)?).ok();
            }
        }
        None
    }

    fn c_string_at(bytes: &[u8], offset: usize) -> Option<&str> {
        let tail = bytes.get(offset..)?;
        let end = tail.iter().position(|&b| b == 0)?;
        std::str::from_utf8(&tail[..end]).ok()
    }

    /// Return every `(dll_lowercase, symbol_name)` statically imported by the PE image `bytes`.
    pub(super) fn imported_symbols(bytes: &[u8]) -> Result<Vec<(String, String)>, String> {
        if bytes.get(0..2) != Some(b"MZ") {
            return Err("missing MZ header".into());
        }
        let pe_offset = usize::try_from(u32_le(bytes, 0x3C).ok_or("truncated DOS header")?)
            .map_err(|_| "PE offset overflow")?;
        if bytes.get(pe_offset..pe_offset + 4) != Some(b"PE\0\0") {
            return Err("missing PE signature".into());
        }
        let coff = pe_offset + 4;
        let section_count = usize::from(u16_le(bytes, coff + 2).ok_or("truncated COFF header")?);
        let optional_size = usize::from(u16_le(bytes, coff + 16).ok_or("truncated COFF header")?);
        let optional = coff + 20;
        let magic = u16_le(bytes, optional).ok_or("truncated optional header")?;
        let (is_pe64, data_dir_offset) = match magic {
            0x10B => (false, optional + 96),
            0x20B => (true, optional + 112),
            other => return Err(format!("unrecognized PE optional magic {other:#x}")),
        };
        let rva_count =
            u32_le(bytes, data_dir_offset - 4).ok_or("truncated data directory count")?;
        if rva_count < 2 {
            return Ok(Vec::new());
        }
        // Data directory index 1 is `IMAGE_DIRECTORY_ENTRY_IMPORT` (8 bytes per entry).
        let import_dir_rva = u32_le(bytes, data_dir_offset + 8).ok_or("truncated import dir")?;
        let import_dir_size = u32_le(bytes, data_dir_offset + 12).ok_or("truncated import dir")?;
        if import_dir_rva == 0 || import_dir_size == 0 {
            return Ok(Vec::new());
        }

        let sections_base = optional + optional_size;
        let mut sections = Vec::with_capacity(section_count);
        for index in 0..section_count {
            let base = sections_base + index * 40;
            sections.push(Section {
                virtual_size: u32_le(bytes, base + 8).ok_or("truncated section header")?,
                virtual_address: u32_le(bytes, base + 12).ok_or("truncated section header")?,
                raw_size: u32_le(bytes, base + 16).ok_or("truncated section header")?,
                raw_offset: u32_le(bytes, base + 20).ok_or("truncated section header")?,
            });
        }

        let mut descriptor_offset =
            rva_to_offset(&sections, import_dir_rva).ok_or("unmapped import directory RVA")?;
        let mut imports = Vec::new();
        loop {
            let original_thunk =
                u32_le(bytes, descriptor_offset).ok_or("truncated import descriptor")?;
            let name_rva =
                u32_le(bytes, descriptor_offset + 12).ok_or("truncated import descriptor")?;
            let first_thunk =
                u32_le(bytes, descriptor_offset + 16).ok_or("truncated import descriptor")?;
            if original_thunk == 0 && name_rva == 0 && first_thunk == 0 {
                break;
            }
            descriptor_offset += 20;

            let dll_offset = rva_to_offset(&sections, name_rva).ok_or("unmapped DLL name RVA")?;
            let dll = c_string_at(bytes, dll_offset)
                .ok_or("invalid DLL name")?
                .to_ascii_lowercase();
            let thunk_rva = if original_thunk != 0 {
                original_thunk
            } else {
                first_thunk
            };
            if thunk_rva == 0 {
                continue;
            }
            let mut thunk_offset =
                rva_to_offset(&sections, thunk_rva).ok_or("unmapped thunk RVA")?;
            loop {
                let entry = if is_pe64 {
                    let raw = u64_le(bytes, thunk_offset).ok_or("truncated 64-bit thunk")?;
                    thunk_offset += 8;
                    if raw == 0 {
                        break;
                    }
                    if raw & (1_u64 << 63) != 0 {
                        continue;
                    }
                    u32::try_from(raw & 0x7FFF_FFFF).ok()
                } else {
                    let raw = u32_le(bytes, thunk_offset).ok_or("truncated 32-bit thunk")?;
                    thunk_offset += 4;
                    if raw == 0 {
                        break;
                    }
                    if raw & (1_u32 << 31) != 0 {
                        continue;
                    }
                    Some(raw & 0x7FFF_FFFF)
                };
                // `IMAGE_IMPORT_BY_NAME` starts with a 2-byte `Hint`, followed by the ASCII symbol.
                if let Some(hint_name_rva) = entry
                    && let Some(hint_offset) = rva_to_offset(&sections, hint_name_rva)
                    && let Some(symbol) = c_string_at(bytes, hint_offset + 2)
                {
                    imports.push((dll.clone(), symbol.to_owned()));
                }
            }
        }
        Ok(imports)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicIsize, Ordering};

    use flui_foundation::geometry::Size;
    use flui_platform::{IconImage, WindowCommand, WindowExtent, WindowIcon, WindowOptions};
    use flui_testing::window_commands::AdmitAndApply as _;
    use rustc_hash::FxHashMap;
    use windows::Win32::UI::WindowsAndMessaging::{SM_CXDOUBLECLK, SM_CXICON, WS_OVERLAPPEDWINDOW};

    use super::*;
    use crate::WindowsPlatform;
    use crate::os::windows::WindowsWindowExt;
    use crate::platform::Platform;
    use crate::window::windows::WindowsWindow;

    #[derive(Default)]
    struct FakeSymbols(FxHashMap<&'static CStr, RawFn>);

    impl FakeSymbols {
        fn with<F: Copy>(mut self, name: &'static CStr, f: F) -> Self {
            const {
                assert!(size_of::<F>() == size_of::<RawFn>());
            }
            // SAFETY: test stub function pointers share the pointer size and `extern "system"` ABI.
            let raw = unsafe { std::mem::transmute_copy::<F, RawFn>(&f) };
            self.0.insert(name, raw);
            self
        }
    }

    impl SymbolSource for FakeSymbols {
        fn symbol(&self, name: &CStr) -> Option<RawFn> {
            self.0.get(name).copied()
        }
    }

    static RECORDED_THREAD_CONTEXT: AtomicIsize = AtomicIsize::new(0);
    static RECORDED_PROCESS_CONTEXT: AtomicIsize = AtomicIsize::new(0);
    static RECORDED_BOOST_CALLS: AtomicIsize = AtomicIsize::new(0);
    static RECORDED_BOOST_LAST: AtomicIsize = AtomicIsize::new(-1);

    unsafe extern "system" fn stub_boost_compositor_clock(enable: i32) -> i32 {
        RECORDED_BOOST_CALLS.fetch_add(1, Ordering::SeqCst);
        RECORDED_BOOST_LAST.store(enable as isize, Ordering::SeqCst);
        0
    }

    unsafe extern "system" fn stub_system_dpi() -> u32 {
        144
    }

    unsafe extern "system" fn stub_window_dpi(_: HWND) -> u32 {
        192
    }

    unsafe extern "system" fn stub_metrics(_: i32, dpi: u32) -> i32 {
        (dpi / 6) as i32
    }

    unsafe extern "system" fn stub_adjust(rect: *mut RECT, _: u32, _: i32, _: u32, _: u32) -> i32 {
        // SAFETY: test passes a stack `RECT`.
        unsafe {
            (*rect).left -= 10;
            (*rect).top -= 30;
            (*rect).right += 10;
            (*rect).bottom += 10;
        }
        1
    }

    unsafe extern "system" fn stub_thread_context(context: isize) -> isize {
        RECORDED_THREAD_CONTEXT.store(context, Ordering::SeqCst);
        context
    }

    unsafe extern "system" fn stub_process_context(context: isize) -> i32 {
        RECORDED_PROCESS_CONTEXT.store(context, Ordering::SeqCst);
        1
    }

    fn all_fake_symbols() -> FakeSymbols {
        FakeSymbols::default()
            .with::<GetDpiForSystemFn>(c"GetDpiForSystem", stub_system_dpi)
            .with::<GetDpiForWindowFn>(c"GetDpiForWindow", stub_window_dpi)
            .with::<GetSystemMetricsForDpiFn>(c"GetSystemMetricsForDpi", stub_metrics)
            .with::<AdjustWindowRectExForDpiFn>(c"AdjustWindowRectExForDpi", stub_adjust)
            .with::<SetThreadDpiAwarenessContextFn>(
                c"SetThreadDpiAwarenessContext",
                stub_thread_context,
            )
            .with::<SetProcessDpiAwarenessContextFn>(
                c"SetProcessDpiAwarenessContext",
                stub_process_context,
            )
    }

    /// The executable's PE Import Directory contains no Win32 symbol added after Windows 10 1507
    /// (build 10240), so the loader starts cleanly on 1507, 1511 and 1607 before `refuse_below_floor`
    /// or any build gate runs.
    #[test]
    fn pe_import_table_contains_no_symbol_above_build_10240_floor() {
        const FORBIDDEN_ABOVE_10240: &[(&str, u32)] = &[
            ("GetDpiForSystem", 14_393),
            ("GetDpiForWindow", 14_393),
            ("GetSystemMetricsForDpi", 14_393),
            ("AdjustWindowRectExForDpi", 14_393),
            ("EnableNonClientDpiScaling", 14_393),
            ("SetThreadDpiAwarenessContext", 14_393),
            ("GetThreadDpiAwarenessContext", 14_393),
            ("GetWindowDpiAwarenessContext", 14_393),
            ("GetAwarenessFromDpiAwarenessContext", 14_393),
            ("AreDpiAwarenessContextsEqual", 14_393),
            ("IsValidDpiAwarenessContext", 14_393),
            ("SetProcessDpiAwarenessContext", 15_063),
            ("GetDpiFromDpiAwarenessContext", 17_134),
            ("SetThreadCursorCreationScaling", 19_043),
            ("DCompositionWaitForCompositorClock", 22_000),
            ("DCompositionBoostCompositorClock", 22_000),
            ("DCompositionGetTargetStatistics", 22_000),
            ("DCompositionGetStatistics", 22_000),
            ("DCompositionGetFrameId", 22_000),
        ];

        let exe = std::env::current_exe().expect("current test executable path");
        let bytes = std::fs::read(&exe).expect("read current test executable");
        let imports = pe_imports::imported_symbols(&bytes).expect("parse PE import directory");
        assert!(
            imports
                .iter()
                .any(|(dll, sym)| dll == "user32.dll" && sym == "CreateWindowExW"),
            "PE import parser must see baseline user32.dll!CreateWindowExW in {exe:?}"
        );

        let violations: Vec<String> = imports
            .iter()
            .filter_map(|(dll, sym)| {
                FORBIDDEN_ABOVE_10240
                    .iter()
                    .find(|(forbidden, _)| *forbidden == sym)
                    .map(|(_, since)| format!("{dll}!{sym} (requires build {since} > 10240)"))
            })
            .collect();
        assert!(
            violations.is_empty(),
            "static PE imports above Windows 10 build 10240 floor found in {exe:?}: {violations:#?}"
        );
    }

    #[test]
    fn gates_bind_dpi_functions_only_from_their_introducing_builds() {
        let source = all_fake_symbols();
        for build in [
            WindowsBuild::UNKNOWN,
            WindowsBuild::from_number(10_240),
            WindowsBuild::from_number(14_392),
        ] {
            let api = Win32Dpi::from_source(build, &source);
            assert!(api.get_dpi_for_window.is_none(), "{build}");
            assert!(api.get_dpi_for_system.is_none(), "{build}");
            assert!(api.get_system_metrics_for_dpi.is_none(), "{build}");
            assert!(api.adjust_window_rect_for_dpi.is_none(), "{build}");
            assert!(api.set_thread_dpi_awareness_context.is_none(), "{build}");
            assert!(api.set_process_dpi_awareness_context.is_none(), "{build}");
        }

        // Build 14393 (1607) unlocks the five 1607 queries and uses Per-Monitor v1 (-3) on threads,
        // while keeping 1703's `SetProcessDpiAwarenessContext` closed.
        RECORDED_THREAD_CONTEXT.store(0, Ordering::SeqCst);
        let at_1607 = Win32Dpi::from_source(WindowsBuild::from_number(14_393), &source);
        assert!(at_1607.get_dpi_for_window.is_some());
        assert!(at_1607.set_process_dpi_awareness_context.is_none());
        assert_eq!(at_1607.system_dpi(), 144);
        assert_eq!(at_1607.window_dpi(HWND::default()), 192);
        assert_eq!(at_1607.system_metrics(SM_CXICON, 120), 20);
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 400,
            bottom: 300,
        };
        at_1607
            .adjust_window_rect(
                &mut rect,
                WS_OVERLAPPEDWINDOW,
                false,
                WINDOW_EX_STYLE(0),
                144,
            )
            .expect("stub adjust succeeds");
        assert_eq!(
            (rect.left, rect.top, rect.right, rect.bottom),
            (-10, -30, 410, 310)
        );
        at_1607.enable_thread_per_monitor_dpi();
        assert_eq!(
            RECORDED_THREAD_CONTEXT.load(Ordering::SeqCst),
            PER_MONITOR_AWARE_CONTEXT
        );

        // Build 15063 (1703) unlocks `SetProcessDpiAwarenessContext` and Per-Monitor v2 (-4).
        RECORDED_THREAD_CONTEXT.store(0, Ordering::SeqCst);
        RECORDED_PROCESS_CONTEXT.store(0, Ordering::SeqCst);
        let at_1703 = Win32Dpi::from_source(WindowsBuild::from_number(15_063), &source);
        assert!(at_1703.set_process_dpi_awareness_context.is_some());
        at_1703.enable_process_per_monitor_dpi();
        at_1703.enable_thread_per_monitor_dpi();
        assert_eq!(
            RECORDED_PROCESS_CONTEXT.load(Ordering::SeqCst),
            PER_MONITOR_AWARE_V2_CONTEXT
        );
        assert_eq!(
            RECORDED_THREAD_CONTEXT.load(Ordering::SeqCst),
            PER_MONITOR_AWARE_V2_CONTEXT
        );
    }

    #[test]
    fn floor_build_fallbacks_measure_live_hwnd_metrics_and_frame_deltas_without_dwm() {
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CW_USEDEFAULT, CreateWindowExW, DestroyWindow, SM_CXICON, SM_CXSMICON, WS_EX_APPWINDOW,
        };
        use windows::core::w;

        let floor = Win32Dpi::for_build(WindowsBuild::from_number(10_240));
        let modern = Win32Dpi::for_build(WindowsBuild::read());

        let sys_dpi = floor.system_dpi();
        assert!(
            sys_dpi >= 96,
            "fallback system DPI must be at least 96, got {sys_dpi}"
        );
        assert_eq!(floor.window_dpi(HWND::default()), 0);
        assert_eq!(floor.system_metrics(SM_CXDOUBLECLK, 0), 0);

        // SAFETY: creates and destroys a hidden `STATIC` control window owned by this test thread
        // without calling `dwmapi.dll`.
        let hwnd = unsafe {
            let hinstance = GetModuleHandleW(None).expect("module handle");
            CreateWindowExW(
                WS_EX_APPWINDOW,
                w!("STATIC"),
                w!("flui-dpi-fallback"),
                WS_OVERLAPPEDWINDOW,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                320,
                200,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("create hidden test HWND")
        };
        let hwnd_dpi = floor.window_dpi(hwnd);
        assert!(
            hwnd_dpi >= 96,
            "fallback window DPI on live HWND: {hwnd_dpi}"
        );
        assert_eq!(
            hwnd_dpi,
            modern.window_dpi(hwnd),
            "fallback monitor DPI matches GetDpiForWindow on the primary monitor"
        );

        let small_96 = floor.system_metrics(SM_CXSMICON, 96);
        let small_192 = floor.system_metrics(SM_CXSMICON, 192);
        let big_96 = floor.system_metrics(SM_CXICON, 96);
        assert!(small_96 > 0 && big_96 > small_96);
        assert_eq!(small_192, small_96 * 2);

        let mut rect = RECT {
            left: 10,
            top: 20,
            right: 410,
            bottom: 320,
        };
        floor
            .adjust_window_rect(
                &mut rect,
                WS_OVERLAPPEDWINDOW,
                false,
                WS_EX_APPWINDOW,
                sys_dpi,
            )
            .expect("fallback adjust_window_rect at system DPI");
        assert!(rect.left < 10 && rect.top < 20 && rect.right > 410 && rect.bottom > 320);

        let mut overflow = RECT {
            left: i32::MIN,
            top: 0,
            right: i32::MAX,
            bottom: 100,
        };
        assert!(
            floor
                .adjust_window_rect(
                    &mut overflow,
                    WS_OVERLAPPEDWINDOW,
                    false,
                    WS_EX_APPWINDOW,
                    288,
                )
                .is_err(),
            "overflowing client coordinates refuse instead of wrapping"
        );

        // SAFETY: destroys the test window created above on this thread.
        unsafe { DestroyWindow(hwnd) }.expect("destroy test HWND");
        assert_eq!(
            floor.window_dpi(hwnd),
            0,
            "destroyed HWND reports 0 DPI on the fallback path"
        );
    }

    #[test]
    fn floor_build_fallbacks_open_and_drive_a_live_window_at_build_10240() {
        let floor = WindowsBuild::from_number(10_240);
        let platform = WindowsPlatform::at_build(floor, None).expect("platform starts at 10240");
        let extent = |w, h| WindowExtent::try_new(Size::new(w, h)).expect("valid extent");
        let window = platform
            .open_window(
                WindowOptions::default()
                    .visible(false)
                    .size(extent(320.0, 200.0)),
                flui_platform::testing::RecordingWindowHandler::new(),
            )
            .expect("hidden window opens over build-10240 DPI fallbacks");

        assert!(window.win32().expect("Win32 view").dpi().expect("live DPI") >= 96);
        assert!(
            window
                .gesture_geometry()
                .expect("gesture geometry over fallback metrics")
                .is_some()
        );
        window
            .admit_and_apply(WindowCommand::SetSize(extent(360.0, 240.0)))
            .expect("resize over fallback AdjustWindowRectEx");
        let icon = WindowIcon::try_new([IconImage::try_new(16, vec![255; 16 * 16 * 4]).unwrap()])
            .expect("16x16 icon");
        window
            .admit_and_apply(WindowCommand::SetIcon(Some(icon)))
            .expect("icon over fallback GetSystemMetrics");

        let api = Win32Dpi::for_build(floor);
        assert_eq!(
            api.window_dpi(HWND::default()),
            0,
            "an invalid handle still reports 0 DPI on the fallback path"
        );
        assert_eq!(
            api.system_metrics(SM_CXDOUBLECLK, 0),
            0,
            "zero DPI refuses metrics on the fallback path"
        );
        let hwnd = (&*window as &dyn std::any::Any)
            .downcast_ref::<WindowsWindow>()
            .expect("Win32 window")
            .hwnd();
        assert!(api.window_dpi(hwnd) >= 96);
        window.close_now();
    }

    #[test]
    fn compositor_clock_gate_binds_boost_only_from_windows_11_build_22000() {
        let source = FakeSymbols::default().with::<BoostCompositorClockFn>(
            c"DCompositionBoostCompositorClock",
            stub_boost_compositor_clock,
        );

        RECORDED_BOOST_CALLS.store(0, Ordering::SeqCst);
        RECORDED_BOOST_LAST.store(-1, Ordering::SeqCst);

        for build in [
            WindowsBuild::UNKNOWN,
            WindowsBuild::from_number(10_240),
            WindowsBuild::from_number(19_045),
            WindowsBuild::from_number(21_999),
        ] {
            let clock = Win32CompositorClock::from_source(build, &source);
            assert!(clock.boost_compositor_clock.is_none(), "{build}");
            assert!(!clock.set_boost(true), "{build}");
        }
        assert_eq!(RECORDED_BOOST_CALLS.load(Ordering::SeqCst), 0);

        let win11 = Win32CompositorClock::from_source(WindowsBuild::from_number(22_000), &source);
        assert!(win11.boost_compositor_clock.is_some());
        assert!(win11.set_boost(true));
        assert_eq!(RECORDED_BOOST_CALLS.load(Ordering::SeqCst), 1);
        assert_eq!(RECORDED_BOOST_LAST.load(Ordering::SeqCst), 1);
        assert!(win11.set_boost(false));
        assert_eq!(RECORDED_BOOST_CALLS.load(Ordering::SeqCst), 2);
        assert_eq!(RECORDED_BOOST_LAST.load(Ordering::SeqCst), 0);
    }
}
