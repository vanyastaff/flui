//! Build-gated small-icon sizing above the Windows 10 1507 floor (build 10240).
//!
//! `GetDpiForWindow` and `GetSystemMetricsForDpi` arrived in Windows 10 1607 (build 14393).
//! Linking them directly through `windows-rs` emits static `raw-dylib` PE imports that prevent
//! starting on builds 10240 and 10586. This module resolves them dynamically from `System32` on
//! build 14393 and later, and falls back to `GetDpiForMonitor` and scaled `GetSystemMetrics` on
//! earlier Windows 10 builds.

use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::Foundation::{FreeLibrary, HMODULE, HWND};
use windows::Win32::Graphics::Gdi::{
    GetDC, GetDeviceCaps, LOGPIXELSX, MONITOR_DEFAULTTONEAREST, MonitorFromWindow, ReleaseDC,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, IsWindow, SM_CXSMICON};
use windows::core::{PCSTR, w};

/// First Windows 10 build exporting `GetDpiForWindow` and `GetSystemMetricsForDpi` (1607).
const DPI_1607_BUILD: u32 = 14_393;

/// `USER_DEFAULT_SCREEN_DPI` (`96`).
const BASE_DPI: u32 = 96;

struct LoadedModule(HMODULE);

impl Drop for LoadedModule {
    fn drop(&mut self) {
        // SAFETY: `self.0` was returned by `LoadLibraryExW` and is freed once after all function
        // pointers derived from it have finished executing.
        let _ = unsafe { FreeLibrary(self.0) };
    }
}

fn running_build() -> u32 {
    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: u32::try_from(std::mem::size_of::<OSVERSIONINFOW>())
            .expect("BUG: OSVERSIONINFOW size fits in u32"),
        ..Default::default()
    };
    // SAFETY: `info` is a stack local whose size field matches `OSVERSIONINFOW`.
    if unsafe { RtlGetVersion(&raw mut info) }.is_err() {
        return 0;
    }
    info.dwBuildNumber
}

/// The `SM_CXSMICON` pixel extent at `hwnd`'s effective DPI (`0` when `hwnd` is invalid).
pub(super) fn small_icon_side(hwnd: HWND) -> i32 {
    small_icon_side_at_build(hwnd, running_build())
}

fn small_icon_side_at_build(hwnd: HWND, build: u32) -> i32 {
    if build >= DPI_1607_BUILD
        && let Some(side) = try_modern_small_icon_side(hwnd)
    {
        return side;
    }
    fallback_small_icon_side(hwnd)
}

fn try_modern_small_icon_side(hwnd: HWND) -> Option<i32> {
    type RawFn = unsafe extern "system" fn() -> isize;
    type GetDpiForWindowFn = unsafe extern "system" fn(HWND) -> u32;
    type GetSystemMetricsForDpiFn = unsafe extern "system" fn(i32, u32) -> i32;

    // SAFETY: loads `user32.dll` from `%SystemRoot%\System32` only and resolves the two 1607 entry
    // points by exact ASCII name and WinUser.h ABI before `LoadedModule` drops.
    unsafe {
        let handle = LoadLibraryExW(w!("user32.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
            .ok()
            .filter(|handle| !handle.is_invalid())?;
        let module = LoadedModule(handle);
        let get_dpi = GetProcAddress(module.0, PCSTR(c"GetDpiForWindow".as_ptr().cast::<u8>()))?;
        let get_metrics = GetProcAddress(
            module.0,
            PCSTR(c"GetSystemMetricsForDpi".as_ptr().cast::<u8>()),
        )?;
        let get_dpi = std::mem::transmute_copy::<RawFn, GetDpiForWindowFn>(&get_dpi);
        let get_metrics = std::mem::transmute_copy::<RawFn, GetSystemMetricsForDpiFn>(&get_metrics);
        let dpi = get_dpi(hwnd);
        if dpi == 0 {
            return Some(0);
        }
        Some(get_metrics(SM_CXSMICON.0, dpi))
    }
}

fn fallback_small_icon_side(hwnd: HWND) -> i32 {
    // SAFETY: `IsWindow` validates `hwnd` without dereferencing it.
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return 0;
    }
    let sys_dpi = system_dpi().max(1);
    let (mut dpi_x, mut dpi_y) = (0_u32, 0_u32);
    // SAFETY: `MonitorFromWindow` accepts any live `HWND`; `dpi_x` and `dpi_y` are stack locals.
    let queried = unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut dpi_x, &raw mut dpi_y)
    };
    let target_dpi = if queried.is_ok() && dpi_x > 0 {
        dpi_x
    } else {
        sys_dpi
    };
    // SAFETY: scalar metric query taking `SM_CXSMICON` by value.
    let base = unsafe { GetSystemMetrics(SM_CXSMICON) };
    if base <= 0 {
        return 0;
    }
    let denom = i64::from(sys_dpi);
    let numerator = i64::from(base) * i64::from(target_dpi);
    i32::try_from((numerator + denom / 2) / denom).unwrap_or(base)
}

fn system_dpi() -> u32 {
    // SAFETY: acquires a shared screen DC and releases it before returning.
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

#[cfg(test)]
#[forbid(unsafe_code)]
mod pe_imports {
    #[derive(Clone)]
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
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CW_USEDEFAULT, CreateWindowExW, DestroyWindow, WS_EX_APPWINDOW, WS_OVERLAPPEDWINDOW,
    };
    use windows::core::w;

    use super::{pe_imports, small_icon_side, small_icon_side_at_build};

    #[test]
    fn flui_system_pe_import_table_contains_no_symbol_above_build_10240_floor() {
        const FORBIDDEN_ABOVE_10240: &[(&str, u32)] = &[
            ("GetDpiForSystem", 14_393),
            ("GetDpiForWindow", 14_393),
            ("GetSystemMetricsForDpi", 14_393),
            ("AdjustWindowRectExForDpi", 14_393),
            ("EnableNonClientDpiScaling", 14_393),
            ("SetThreadDpiAwarenessContext", 14_393),
            ("SetProcessDpiAwarenessContext", 15_063),
            // `TaskDialogIndirect` requires ComCtl32 v6 and must be resolved dynamically so
            // processes without a v6 manifest still start cleanly and fall back to `MessageBoxW`.
            ("TaskDialogIndirect", 0),
        ];

        let exe = std::env::current_exe().expect("current test executable");
        let bytes = std::fs::read(&exe).expect("read current test executable");
        let imports = pe_imports::imported_symbols(&bytes).expect("parse PE imports");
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
    fn small_icon_side_answers_live_and_invalid_windows_at_modern_and_floor_builds() {
        assert_eq!(small_icon_side(HWND::default()), 0);
        assert_eq!(small_icon_side_at_build(HWND::default(), 10_240), 0);

        // SAFETY: creates and destroys a hidden test window owned by this thread.
        let hwnd = unsafe {
            let hinstance = GetModuleHandleW(None).expect("module handle");
            CreateWindowExW(
                WS_EX_APPWINDOW,
                w!("STATIC"),
                w!("flui-system-dpi"),
                WS_OVERLAPPEDWINDOW,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                200,
                120,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("create hidden HWND")
        };
        let modern = small_icon_side(hwnd);
        let floor = small_icon_side_at_build(hwnd, 10_240);
        assert!(modern >= 16, "modern icon side: {modern}");
        assert!(floor >= 16, "floor fallback icon side: {floor}");
        // SAFETY: destroys the test window created above on this thread.
        unsafe { DestroyWindow(hwnd) }.expect("destroy hidden HWND");
    }
}
