//! The address ranges of an image's code, which tell which image an element's code is in
//! (ADR-0394 §2: "the loader knows each image's address range").
//!
//! An image is found by an address inside it, the address of a symbol the loader resolved, and
//! its ranges are the executable segments the platform's loader mapped for it: an ELF object's
//! executable `PT_LOAD` segments, a Mach-O image's executable `LC_SEGMENT_64` segments, a PE
//! module's executable sections. Another host reads none: there [`code_ranges`] answers `None`,
//! and the hook refuses the image with `LoadError::Unmapped`, so its version is never loaded and
//! `flui run` restarts the process.

use std::ops::Range;

/// The executable ranges of the mapped object that contains `address`; `None` when no mapped
/// object contains it, or on a host whose ranges are not read yet.
///
/// # Safety
///
/// The object that contains `address`, if one does, stays mapped until this returns: the caller
/// holds it open (an image's `DynLib`), or it is never unloaded (the executable, the C library).
/// macOS and Windows read the object's headers from its mapping, which their loaders can unmap
/// on another thread between the lookup and the read.
#[expect(
    unsafe_code,
    reason = "the precondition is the caller's hold on the mapping"
)]
pub(crate) unsafe fn code_ranges(address: usize) -> Option<Vec<Range<usize>>> {
    // SAFETY: this function's own precondition.
    unsafe { platform::code_ranges(address) }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::ffi::c_int;
    use std::ops::Range;

    /// What the walk looks for and what it found.
    struct Search {
        address: usize,
        found: Option<Vec<Range<usize>>>,
    }

    #[expect(
        unsafe_code,
        reason = "one signature on every host: `super::code_ranges`' precondition"
    )]
    pub(super) unsafe fn code_ranges(address: usize) -> Option<Vec<Range<usize>>> {
        let mut search = Search {
            address,
            found: None,
        };
        #[expect(
            unsafe_code,
            reason = "the walk over the mapped objects is the loader's C API"
        )]
        // SAFETY: `visit` reads only the `dl_phdr_info` the loader lends for the call and the
        // `Search` passed through `data`, which outlives the walk; it does not unwind.
        unsafe {
            libc::dl_iterate_phdr(Some(visit), std::ptr::from_mut(&mut search).cast());
        }
        search.found
    }

    /// One mapped object: its executable `PT_LOAD` segments, kept when one holds the address.
    #[expect(
        unsafe_code,
        reason = "a callback of the loader's walk, reading what it lends"
    )]
    unsafe extern "C" fn visit(
        info: *mut libc::dl_phdr_info,
        _size: libc::size_t,
        data: *mut std::ffi::c_void,
    ) -> c_int {
        // SAFETY: `data` is the `Search` `code_ranges` passed, borrowed by nothing else while
        // the walk runs, and `info` is valid for this call.
        let (search, info) = unsafe { (&mut *data.cast::<Search>(), &*info) };
        if info.dlpi_phdr.is_null() {
            return 0;
        }
        // SAFETY: the loader states `dlpi_phnum` headers at `dlpi_phdr` for this object.
        let headers = unsafe { std::slice::from_raw_parts(info.dlpi_phdr, info.dlpi_phnum.into()) };
        let base = usize::try_from(info.dlpi_addr).unwrap_or(usize::MAX);
        let ranges: Vec<Range<usize>> = headers
            .iter()
            .filter(|header| header.p_type == libc::PT_LOAD && header.p_flags & libc::PF_X != 0)
            .filter_map(|header| {
                let start = base.checked_add(usize::try_from(header.p_vaddr).ok()?)?;
                let end = start.checked_add(usize::try_from(header.p_memsz).ok()?)?;
                Some(start..end)
            })
            .collect();
        if ranges.iter().any(|range| range.contains(&search.address)) {
            search.found = Some(ranges);
            // A non-zero answer ends the walk.
            return 1;
        }
        0
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::ffi::c_void;
    use std::ops::Range;

    /// `MH_MAGIC_64`: the header of a 64-bit Mach-O image.
    const MAGIC_64: u32 = 0xfeed_facf;
    /// `LC_SEGMENT_64`: a load command that maps a segment.
    const SEGMENT_64: u32 = 0x19;
    /// `VM_PROT_EXECUTE`.
    const EXECUTES: u32 = 0x4;
    /// The segment whose address the image's header is mapped at, as dyld computes an image's
    /// slide from it; in the dyld shared cache its file offset is the cache's, not 0.
    const TEXT: &[u8; 16] = b"__TEXT\0\0\0\0\0\0\0\0\0\0";

    /// One `LC_SEGMENT_64`, as far as the ranges need it.
    struct Segment {
        name: [u8; 16],
        vmaddr: u64,
        vmsize: u64,
        initprot: u32,
    }

    /// The image that holds `address`, with the base of its mapped header.
    fn image_of(address: usize) -> Option<libc::Dl_info> {
        let mut info = std::mem::MaybeUninit::<libc::Dl_info>::zeroed();
        #[expect(
            unsafe_code,
            reason = "the loader's C API names the image of an address"
        )]
        // SAFETY: `dladdr` reads only `address` as a number and fills `info`, which outlives the
        // call; a zero answer means no image holds the address and leaves `info` zeroed.
        let found = unsafe { libc::dladdr(address as *const c_void, info.as_mut_ptr()) };
        #[expect(unsafe_code, reason = "the record is zeroed or filled by dladdr")]
        // SAFETY: `info` was zeroed, a valid `Dl_info`, and `dladdr` only fills it.
        let info = unsafe { info.assume_init() };
        (found != 0 && !info.dli_fbase.is_null()).then_some(info)
    }

    /// The executable segments of the Mach-O image that holds `address`. `dladdr` names the
    /// image's header; each `LC_SEGMENT_64` whose initial protection allows execution is mapped
    /// at its address in the file moved by the image's slide, the distance from `__TEXT`'s
    /// address to the header.
    ///
    /// # Safety
    ///
    /// The image that holds `address` stays mapped until this returns (`super::code_ranges`).
    #[expect(
        unsafe_code,
        reason = "reads the headers of a mapping the caller holds"
    )]
    pub(super) unsafe fn code_ranges(address: usize) -> Option<Vec<Range<usize>>> {
        let base = image_of(address)?.dli_fbase as usize;
        #[expect(
            unsafe_code,
            reason = "reading the header the loader mapped for the image"
        )]
        // SAFETY: `base` is the mapped header of the image that holds `address`, which the
        // caller keeps mapped until this returns, and dyld checked its header and load commands
        // when it mapped the image: the `ncmds` commands, each `cmdsize` long, lie inside the
        // mapped header. A 64-bit header is 32 bytes (`magic` at 0, `ncmds` at 16), each command
        // has `cmd` at 0 and `cmdsize` at 4, and a segment command holds `segname` at 8, `vmaddr`
        // at 24, `vmsize` at 32 and `initprot` at 60.
        let segments = unsafe {
            let u32_at = |at: usize| (at as *const u32).read_unaligned();
            let u64_at = |at: usize| (at as *const u64).read_unaligned();
            if u32_at(base) != MAGIC_64 {
                return None;
            }
            let mut command = base + 32;
            let mut segments = Vec::new();
            for _ in 0..u32_at(base + 16) {
                if u32_at(command) == SEGMENT_64 {
                    segments.push(Segment {
                        name: ((command + 8) as *const [u8; 16]).read_unaligned(),
                        vmaddr: u64_at(command + 24),
                        vmsize: u64_at(command + 32),
                        initprot: u32_at(command + 60),
                    });
                }
                command = command.checked_add(usize::try_from(u32_at(command + 4)).ok()?)?;
            }
            segments
        };
        let text = segments.iter().find(|segment| &segment.name == TEXT)?;
        let slide = base.checked_sub(usize::try_from(text.vmaddr).ok()?)?;
        let ranges: Vec<Range<usize>> = segments
            .iter()
            .filter(|segment| segment.initprot & EXECUTES != 0)
            .filter_map(|segment| {
                let start = slide.checked_add(usize::try_from(segment.vmaddr).ok()?)?;
                let end = start.checked_add(usize::try_from(segment.vmsize).ok()?)?;
                Some(start..end)
            })
            .collect();
        ranges
            .iter()
            .any(|range| range.contains(&address))
            .then_some(ranges)
    }
}

#[cfg(windows)]
mod platform {
    use std::ops::Range;

    use windows::Win32::Foundation::{FreeLibrary, HMODULE};
    use windows::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GetModuleHandleExW,
    };

    /// `IMAGE_SCN_MEM_EXECUTE`: a section the loader maps executable.
    const SECTION_EXECUTES: u32 = 0x2000_0000;

    /// A counted reference to a loaded module, so that it stays mapped while its headers are
    /// read; dropping it gives the reference back.
    struct ModuleRef(HMODULE);

    impl Drop for ModuleRef {
        fn drop(&mut self) {
            #[expect(unsafe_code, reason = "gives back the reference the loader counted")]
            // SAFETY: `self.0` is a module `GetModuleHandleExW` counted a reference to for this
            // value, and nothing else frees it.
            let _ = unsafe { FreeLibrary(self.0) };
        }
    }

    /// The executable sections of the PE module that holds `address`: the loader names the
    /// module by an address in it and counts a reference that holds it while its headers are
    /// read, the module's base is its mapped DOS header, and each section header gives the
    /// section's address relative to that base.
    #[expect(
        unsafe_code,
        reason = "one signature on every host: `super::code_ranges`' precondition"
    )]
    pub(super) unsafe fn code_ranges(address: usize) -> Option<Vec<Range<usize>>> {
        let mut module = HMODULE::default();
        #[expect(
            unsafe_code,
            reason = "the loader's API names the module of an address"
        )]
        // SAFETY: with `FROM_ADDRESS` the name is read as an address, not a string; without
        // `UNCHANGED_REFCOUNT` the loader counts a reference, which `ModuleRef` gives back.
        unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
                windows::core::PCWSTR(address as *const u16),
                &raw mut module,
            )
            .ok()?;
        }
        let _held = ModuleRef(module);
        let base = module.0 as usize;
        if base == 0 {
            return None;
        }
        #[expect(
            unsafe_code,
            reason = "reading the headers the loader mapped for the module"
        )]
        // SAFETY: `base` is the mapped DOS header of a module `_held` keeps loaded until this
        // returns, and the loader checked its headers when it mapped it: `e_lfanew` (offset
        // 0x3c) names the NT headers inside the mapped headers, and the `NumberOfSections`
        // section headers follow the optional header there. The NT headers are a 4-byte
        // signature, the 20-byte file header (`NumberOfSections` at 2, `SizeOfOptionalHeader` at
        // 16) and the optional header; a section header is 40 bytes (`VirtualSize` at 8,
        // `VirtualAddress` at 12, `Characteristics` at 36).
        unsafe {
            let at = |offset: usize| (base as *const u8).add(offset);
            let u16_at = |offset: usize| at(offset).cast::<u16>().read_unaligned();
            let u32_at = |offset: usize| at(offset).cast::<u32>().read_unaligned();
            if u16_at(0) != 0x5A4D {
                return None;
            }
            let nt = usize::try_from(u32_at(0x3c)).ok()?;
            if u32_at(nt) != 0x0000_4550 {
                return None;
            }
            let file_header = nt + 4;
            let sections = usize::from(u16_at(file_header + 2));
            let first = file_header + 20 + usize::from(u16_at(file_header + 16));
            let ranges: Vec<Range<usize>> = (0..sections)
                .map(|index| first + index * 40)
                .filter(|&section| u32_at(section + 36) & SECTION_EXECUTES != 0)
                .filter_map(|section| {
                    let start = base.checked_add(usize::try_from(u32_at(section + 12)).ok()?)?;
                    let end = start.checked_add(usize::try_from(u32_at(section + 8)).ok()?)?;
                    Some(start..end)
                })
                .collect();
            ranges
                .iter()
                .any(|range| range.contains(&address))
                .then_some(ranges)
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod platform {
    use std::ops::Range;

    #[expect(
        unsafe_code,
        reason = "one signature on every host: `super::code_ranges`' precondition"
    )]
    pub(super) unsafe fn code_ranges(_address: usize) -> Option<Vec<Range<usize>>> {
        None
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos", windows)))]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    /// Writable data of this test's binary, which its loader maps without execute permission.
    static DATA: AtomicU64 = AtomicU64::new(1);

    /// [`super::code_ranges`] of an address in this test's binary, its heap or the C library,
    /// none of which is unloaded while the test runs.
    fn code_ranges(address: usize) -> Option<Vec<std::ops::Range<usize>>> {
        #[expect(unsafe_code, reason = "the objects the test asks about stay mapped")]
        // SAFETY: the test binary and the C library are never unloaded, and no object holds the
        // heap.
        unsafe {
            super::code_ranges(address)
        }
    }

    #[test]
    fn the_ranges_of_this_binary_hold_its_own_code_and_no_data() {
        let here = the_ranges_of_this_binary_hold_its_own_code_and_no_data as fn() as usize;
        let ranges = code_ranges(here).expect("this test's binary is mapped");
        assert!(ranges.iter().any(|range| range.contains(&here)));
        DATA.fetch_add(1, Ordering::Relaxed);
        let data = std::ptr::from_ref(&DATA) as usize;
        assert!(
            !ranges.iter().any(|range| range.contains(&data)),
            "the binary's writable data is not its code"
        );
        assert_eq!(code_ranges(data), None, "no object's code holds the data");
        let heap = Box::new(0_u64);
        let heap = std::ptr::from_ref(heap.as_ref()) as usize;
        assert!(
            !ranges.iter().any(|range| range.contains(&heap)),
            "the heap is no object's code"
        );
        assert_eq!(code_ranges(heap), None, "no object's code holds the heap");
    }

    /// A function of the C library, a shared object of its own: on macOS one in the dyld shared
    /// cache, whose `__TEXT` does not start at file offset 0.
    #[cfg(unix)]
    #[test]
    fn the_ranges_of_a_shared_library_hold_its_code() {
        let malloc =
            libc::malloc as unsafe extern "C" fn(libc::size_t) -> *mut libc::c_void as usize;
        let ranges = code_ranges(malloc).expect("the C library is mapped");
        assert!(ranges.iter().any(|range| range.contains(&malloc)));
        let here = the_ranges_of_a_shared_library_hold_its_code as fn() as usize;
        assert!(
            !ranges.iter().any(|range| range.contains(&here)),
            "the C library's ranges are not this binary's"
        );
    }
}
