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

/// Bounds-checked, provenance-preserving 64-bit Mach-O header reader, compiled on macOS and in
/// unit tests on every platform (including Miri).
#[cfg(any(target_os = "macos", test))]
mod macho {
    use std::ops::Range;

    /// `MH_MAGIC_64`: the header of a 64-bit Mach-O image (native endian).
    pub(super) const MAGIC_64: u32 = 0xfeed_facf;
    /// `LC_SEGMENT_64`: a load command that maps a 64-bit segment.
    pub(super) const SEGMENT_64: u32 = 0x19;
    /// `VM_PROT_EXECUTE`.
    pub(super) const EXECUTES: u32 = 0x4;
    /// Size of `mach_header_64` in bytes.
    const HEADER_LEN: usize = 32;
    /// Minimum size of any Mach-O `load_command` (`cmd` + `cmdsize`).
    const MIN_CMD_LEN: usize = 8;
    /// Minimum size of `segment_command_64` (`initprot` ends at byte 64, `flags` at 72).
    const SEGMENT_64_CMD_LEN: usize = 72;
    /// Guard ceiling on `sizeofcmds` (16 MiB) before forming a slice over mapped headers.
    const MAX_CMDS_BYTES: usize = 16 * 1024 * 1024;
    /// The segment whose address the image's header is mapped at, as dyld computes an image's
    /// slide from it; in the dyld shared cache its file offset is the cache's, not 0.
    const TEXT: &[u8; 16] = b"__TEXT\0\0\0\0\0\0\0\0\0\0";

    struct Segment {
        name: [u8; 16],
        vmaddr: u64,
        vmsize: u64,
        initprot: u32,
    }

    fn read_u32_ne(bytes: &[u8], at: usize) -> Option<u32> {
        let slice = bytes.get(at..at.checked_add(4)?)?;
        Some(u32::from_ne_bytes(slice.try_into().ok()?))
    }

    fn read_u64_ne(bytes: &[u8], at: usize) -> Option<u64> {
        let slice = bytes.get(at..at.checked_add(8)?)?;
        Some(u64::from_ne_bytes(slice.try_into().ok()?))
    }

    /// Reads the executable segment ranges from a mapped 64-bit Mach-O header at `base_ptr`
    /// without integer-to-pointer casts. When `max_mapped` is `Some(bound)`, refuses any header
    /// whose declared load commands extend past `bound`.
    ///
    /// # Safety
    ///
    /// `base_ptr` must point to a mapped allocation of at least `max_mapped` bytes (when `Some`),
    /// or to a live dyld-mapped Mach-O header whose `HEADER_LEN + sizeofcmds` bytes are readable.
    #[expect(
        unsafe_code,
        reason = "forms a bounded byte slice from the mapped image pointer while keeping its provenance"
    )]
    pub(super) unsafe fn parse_mapped(
        base_ptr: *const u8,
        max_mapped: Option<usize>,
        address: usize,
    ) -> Option<Vec<Range<usize>>> {
        if base_ptr.is_null() || max_mapped.is_some_and(|len| len < HEADER_LEN) {
            return None;
        }
        let base_addr = base_ptr.addr();
        // SAFETY: `base_ptr` is non-null and holds at least `HEADER_LEN` (32) readable bytes.
        let header_prefix = unsafe { std::slice::from_raw_parts(base_ptr, HEADER_LEN) };
        if read_u32_ne(header_prefix, 0)? != MAGIC_64 {
            return None;
        }
        let ncmds = read_u32_ne(header_prefix, 16)?;
        let sizeofcmds = usize::try_from(read_u32_ne(header_prefix, 20)?).ok()?;
        if sizeofcmds > MAX_CMDS_BYTES {
            return None;
        }
        let total_len = HEADER_LEN.checked_add(sizeofcmds)?;
        if max_mapped.is_some_and(|len| total_len > len) {
            return None;
        }
        // SAFETY: `total_len` lies within the mapped Mach-O header (`max_mapped` when bounded, or
        // dyld's validated `HEADER_LEN + sizeofcmds` mapping), preserving `base_ptr` provenance.
        let bytes = unsafe { std::slice::from_raw_parts(base_ptr, total_len) };
        parse_bytes(bytes, base_addr, ncmds, address)
    }

    fn parse_bytes(
        bytes: &[u8],
        base_addr: usize,
        ncmds: u32,
        address: usize,
    ) -> Option<Vec<Range<usize>>> {
        let mut cursor = HEADER_LEN;
        let mut segments = Vec::new();
        for _ in 0..ncmds {
            let cmd = read_u32_ne(bytes, cursor)?;
            let cmdsize = usize::try_from(read_u32_ne(bytes, cursor.checked_add(4)?)?).ok()?;
            if cmdsize < MIN_CMD_LEN {
                return None;
            }
            let next = cursor.checked_add(cmdsize)?;
            let cmd_bytes = bytes.get(cursor..next)?;
            if cmd == SEGMENT_64 {
                if cmdsize < SEGMENT_64_CMD_LEN {
                    return None;
                }
                let name: [u8; 16] = cmd_bytes.get(8..24)?.try_into().ok()?;
                let vmaddr = read_u64_ne(cmd_bytes, 24)?;
                let vmsize = read_u64_ne(cmd_bytes, 32)?;
                let initprot = read_u32_ne(cmd_bytes, 60)?;
                segments.push(Segment {
                    name,
                    vmaddr,
                    vmsize,
                    initprot,
                });
            }
            cursor = next;
        }
        let text = segments.iter().find(|segment| &segment.name == TEXT)?;
        let slide = base_addr.checked_sub(usize::try_from(text.vmaddr).ok()?)?;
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

/// Bounds-checked, provenance-preserving PE header reader, compiled on Windows and in unit tests
/// on every platform (including Miri).
#[cfg(any(windows, test))]
mod pe {
    use std::ops::Range;

    /// `IMAGE_DOS_SIGNATURE` (`"MZ"`).
    pub(super) const DOS_MAGIC: u16 = 0x5A4D;
    /// `IMAGE_NT_SIGNATURE` (`"PE\0\0"`).
    pub(super) const NT_MAGIC: u32 = 0x0000_4550;
    /// `IMAGE_SCN_MEM_EXECUTE`: a section the loader maps executable.
    pub(super) const SECTION_EXECUTES: u32 = 0x2000_0000;
    /// Minimum DOS header bytes needed to read `e_lfanew` at `0x3c..0x40`.
    const DOS_HEADER_MIN: usize = 0x40;
    /// Size of `IMAGE_FILE_HEADER` following the 4-byte NT signature.
    const FILE_HEADER_LEN: usize = 20;
    /// End of `SizeOfHeaders` (`u32` at offset 60) inside `IMAGE_OPTIONAL_HEADER` (PE32 and PE32+).
    const OPT_SIZE_OF_HEADERS_END: usize = 64;
    /// Size of one `IMAGE_SECTION_HEADER`.
    const SECTION_HEADER_LEN: usize = 40;
    /// Guard ceiling on `SizeOfHeaders` (16 MiB) before forming a slice over mapped headers.
    const MAX_HEADERS_BYTES: usize = 16 * 1024 * 1024;

    fn read_u16_le(bytes: &[u8], at: usize) -> Option<u16> {
        let slice = bytes.get(at..at.checked_add(2)?)?;
        Some(u16::from_le_bytes(slice.try_into().ok()?))
    }

    fn read_u32_le(bytes: &[u8], at: usize) -> Option<u32> {
        let slice = bytes.get(at..at.checked_add(4)?)?;
        Some(u32::from_le_bytes(slice.try_into().ok()?))
    }

    /// Reads the executable section ranges from a mapped PE module at `base_ptr` without
    /// integer-to-pointer casts. When `max_mapped` is `Some(bound)`, refuses any header whose
    /// offsets or `SizeOfHeaders` exceed `bound`.
    ///
    /// # Safety
    ///
    /// `base_ptr` must point to a mapped allocation of at least `max_mapped` bytes (when `Some`),
    /// or (when `None`) to a live OS-loader-validated PE image mapping whose header span
    /// (`e_lfanew + 88 <= SizeOfHeaders`) is mapped and readable.
    #[expect(
        unsafe_code,
        reason = "reads bounded PE headers from the mapped module pointer while keeping its provenance"
    )]
    pub(super) unsafe fn parse_mapped(
        base_ptr: *const u8,
        max_mapped: Option<usize>,
        address: usize,
    ) -> Option<Vec<Range<usize>>> {
        if base_ptr.is_null() || max_mapped.is_some_and(|len| len < DOS_HEADER_MIN) {
            return None;
        }
        let base_addr = base_ptr.addr();
        // SAFETY: `base_ptr` is non-null and holds at least `DOS_HEADER_MIN` (64) readable bytes.
        let dos = unsafe { std::slice::from_raw_parts(base_ptr, DOS_HEADER_MIN) };
        if read_u16_le(dos, 0)? != DOS_MAGIC {
            return None;
        }
        let nt = usize::try_from(read_u32_le(dos, 0x3c)?).ok()?;
        if nt > MAX_HEADERS_BYTES {
            return None;
        }
        let file_header = nt.checked_add(4)?;
        let opt_header = file_header.checked_add(FILE_HEADER_LEN)?;
        let probe_len = opt_header.checked_add(OPT_SIZE_OF_HEADERS_END)?;
        if probe_len > MAX_HEADERS_BYTES || max_mapped.is_some_and(|len| probe_len > len) {
            return None;
        }
        // SAFETY: `probe_len` lies within the mapped PE headers, preserving `base_ptr` provenance.
        let prefix = unsafe { std::slice::from_raw_parts(base_ptr, probe_len) };
        if read_u32_le(prefix, nt)? != NT_MAGIC {
            return None;
        }
        let sections = usize::from(read_u16_le(prefix, file_header.checked_add(2)?)?);
        let opt_size = usize::from(read_u16_le(prefix, file_header.checked_add(16)?)?);
        if opt_size < OPT_SIZE_OF_HEADERS_END {
            return None;
        }
        let size_of_headers = usize::try_from(read_u32_le(prefix, opt_header.checked_add(60)?)?)
            .ok()
            .filter(|&size| size <= MAX_HEADERS_BYTES)?;
        let first_section = opt_header.checked_add(opt_size)?;
        let sections_end = first_section.checked_add(sections.checked_mul(SECTION_HEADER_LEN)?)?;
        if sections_end > size_of_headers || max_mapped.is_some_and(|len| size_of_headers > len) {
            return None;
        }
        // SAFETY: `size_of_headers >= sections_end` lies inside the mapped PE header allocation.
        let bytes = unsafe { std::slice::from_raw_parts(base_ptr, size_of_headers) };
        parse_sections(bytes, base_addr, first_section, sections, address)
    }

    fn parse_sections(
        bytes: &[u8],
        base_addr: usize,
        first_section: usize,
        sections: usize,
        address: usize,
    ) -> Option<Vec<Range<usize>>> {
        let mut ranges = Vec::new();
        for index in 0..sections {
            let offset = first_section.checked_add(index.checked_mul(SECTION_HEADER_LEN)?)?;
            let section = bytes.get(offset..offset.checked_add(SECTION_HEADER_LEN)?)?;
            let characteristics = read_u32_le(section, 36)?;
            if characteristics & SECTION_EXECUTES == 0 {
                continue;
            }
            let virtual_size = usize::try_from(read_u32_le(section, 8)?).ok()?;
            let virtual_addr = usize::try_from(read_u32_le(section, 12)?).ok()?;
            let start = base_addr.checked_add(virtual_addr)?;
            let end = start.checked_add(virtual_size)?;
            ranges.push(start..end);
        }
        ranges
            .iter()
            .any(|range| range.contains(&address))
            .then_some(ranges)
    }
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

    /// The image that holds `address`, with the base pointer of its mapped header.
    fn image_of(address: usize) -> Option<libc::Dl_info> {
        let mut info = std::mem::MaybeUninit::<libc::Dl_info>::zeroed();
        #[expect(
            unsafe_code,
            reason = "the loader's C API names the image of an address"
        )]
        // SAFETY: `dladdr` reads only `address` as a number and fills `info`, which outlives the
        // call; a zero answer means no image holds the address and leaves `info` zeroed.
        let found = unsafe {
            libc::dladdr(
                std::ptr::without_provenance::<c_void>(address),
                info.as_mut_ptr(),
            )
        };
        #[expect(unsafe_code, reason = "the record is zeroed or filled by dladdr")]
        // SAFETY: `info` was zeroed, a valid `Dl_info`, and `dladdr` only fills it.
        let info = unsafe { info.assume_init() };
        (found != 0 && !info.dli_fbase.is_null()).then_some(info)
    }

    #[expect(
        unsafe_code,
        reason = "reads the headers of a mapping the caller holds"
    )]
    pub(super) unsafe fn code_ranges(address: usize) -> Option<Vec<Range<usize>>> {
        let base_ptr = image_of(address)?.dli_fbase.cast_const().cast::<u8>();
        // SAFETY: `base_ptr` is the dyld-mapped Mach-O header of the image containing `address`,
        // kept mapped by the caller until this returns.
        unsafe { super::macho::parse_mapped(base_ptr, None, address) }
    }
}

#[cfg(windows)]
mod platform {
    use std::ops::Range;

    use windows::Win32::Foundation::{FreeLibrary, HMODULE};
    use windows::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GetModuleHandleExW,
    };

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
                windows::core::PCWSTR(std::ptr::without_provenance::<u16>(address)),
                &raw mut module,
            )
            .ok()?;
        }
        let _held = ModuleRef(module);
        let base_ptr = module.0.cast_const().cast::<u8>();
        if base_ptr.is_null() {
            return None;
        }
        // SAFETY: `base_ptr` is the mapped DOS/PE header of a module `_held` keeps loaded until
        // this returns, with its pointer provenance intact.
        unsafe { super::pe::parse_mapped(base_ptr, None, address) }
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

#[cfg(test)]
mod tests {
    use std::ops::Range;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::{macho, pe};

    /// Writable data of this test's binary, which its loader maps without execute permission.
    static DATA: AtomicU64 = AtomicU64::new(1);

    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    fn code_ranges(address: usize) -> Option<Vec<Range<usize>>> {
        #[expect(unsafe_code, reason = "the objects the test asks about stay mapped")]
        // SAFETY: the test binary and the C library are never unloaded, and no object holds the
        // heap.
        unsafe {
            super::code_ranges(address)
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    #[test]
    #[cfg_attr(miri, ignore = "queries the host dynamic loader")]
    fn the_ranges_of_this_binary_hold_its_own_code_and_no_data() {
        let here = the_ranges_of_this_binary_hold_its_own_code_and_no_data as fn() as usize;
        let ranges = code_ranges(here).expect("this test's binary is mapped");
        assert!(ranges.iter().any(|range| range.contains(&here)));
        DATA.fetch_add(1, Ordering::Relaxed);
        let data = std::ptr::from_ref(&DATA).addr();
        assert!(
            !ranges.iter().any(|range| range.contains(&data)),
            "the binary's writable data is not its code"
        );
        assert_eq!(code_ranges(data), None, "no object's code holds the data");
        let heap = Box::new(0_u64);
        let heap = std::ptr::from_ref(heap.as_ref()).addr();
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
    #[cfg_attr(miri, ignore = "queries the host dynamic loader")]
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

    fn parse_macho_buf(buf: &[u8], offset_in_image: usize) -> Option<Vec<Range<usize>>> {
        let target = buf.as_ptr().addr().wrapping_add(offset_in_image);
        #[expect(unsafe_code, reason = "passes `buf`'s exact length as `max_mapped`")]
        // SAFETY: `buf` is live for `buf.len()` bytes.
        unsafe {
            macho::parse_mapped(buf.as_ptr(), Some(buf.len()), target)
        }
    }

    fn parse_pe_buf(buf: &[u8], offset_in_image: usize) -> Option<Vec<Range<usize>>> {
        let target = buf.as_ptr().addr().wrapping_add(offset_in_image);
        #[expect(unsafe_code, reason = "passes `buf`'s exact length as `max_mapped`")]
        // SAFETY: `buf` is live for `buf.len()` bytes.
        unsafe {
            pe::parse_mapped(buf.as_ptr(), Some(buf.len()), target)
        }
    }

    #[test]
    fn macho_64_parser_accepts_valid_segments_and_refuses_truncated_commands() {
        let mut buf = vec![0_u8; 32 + 72];
        buf[0..4].copy_from_slice(&macho::MAGIC_64.to_ne_bytes());
        buf[16..20].copy_from_slice(&1_u32.to_ne_bytes()); // ncmds = 1
        buf[20..24].copy_from_slice(&72_u32.to_ne_bytes()); // sizeofcmds = 72
        let cmd = &mut buf[32..104];
        cmd[0..4].copy_from_slice(&macho::SEGMENT_64.to_ne_bytes());
        cmd[4..8].copy_from_slice(&72_u32.to_ne_bytes()); // cmdsize = 72
        cmd[8..15].copy_from_slice(b"__TEXT\0");
        cmd[24..32].copy_from_slice(&0x1000_u64.to_ne_bytes()); // vmaddr
        cmd[32..40].copy_from_slice(&0x2000_u64.to_ne_bytes()); // vmsize
        cmd[60..64].copy_from_slice(&macho::EXECUTES.to_ne_bytes());

        let base = buf.as_ptr().addr();
        assert_eq!(
            parse_macho_buf(&buf, 0x100).as_deref(),
            Some(std::slice::from_ref(&(base..base + 0x2000)))
        );
        assert_eq!(parse_macho_buf(&buf, 0x2500), None);

        // Truncated LC_SEGMENT_64 (`cmdsize = 64 < 72`) must be refused before reading offset 60.
        let mut short_seg = buf.clone();
        short_seg[20..24].copy_from_slice(&64_u32.to_ne_bytes());
        short_seg[36..40].copy_from_slice(&64_u32.to_ne_bytes());
        short_seg.truncate(32 + 64);
        assert_eq!(parse_macho_buf(&short_seg, 0x100), None);

        // Zero-length `cmdsize = 0` must terminate instead of spinning or reading out of bounds.
        let mut zero_cmd = buf.clone();
        zero_cmd[36..40].copy_from_slice(&0_u32.to_ne_bytes());
        assert_eq!(parse_macho_buf(&zero_cmd, 0x100), None);

        // `sizeofcmds` larger than the mapped buffer must be refused.
        let mut over = buf;
        over[20..24].copy_from_slice(&4096_u32.to_ne_bytes());
        assert_eq!(parse_macho_buf(&over, 0x100), None);
    }

    #[test]
    fn pe_parser_accepts_valid_sections_and_refuses_malformed_offsets() {
        // DOS (0x40) + NT sig (4) + FileHeader (20) + OptHeader (0x70) + 1 SectionHeader (40) = 240
        let mut buf = vec![0_u8; 240];
        buf[0..2].copy_from_slice(&pe::DOS_MAGIC.to_le_bytes());
        buf[0x3c..0x40].copy_from_slice(&0x40_u32.to_le_bytes()); // e_lfanew = 0x40
        buf[0x40..0x44].copy_from_slice(&pe::NT_MAGIC.to_le_bytes());
        buf[0x46..0x48].copy_from_slice(&1_u16.to_le_bytes()); // NumberOfSections = 1
        buf[0x54..0x56].copy_from_slice(&0x70_u16.to_le_bytes()); // SizeOfOptionalHeader = 0x70
        // OptionalHeader starts at 0x58; SizeOfHeaders at +60 (0x94)
        buf[0x94..0x98].copy_from_slice(&240_u32.to_le_bytes());
        // SectionHeader starts at 0x58 + 0x70 = 0xc8 (200)
        let sec = &mut buf[200..240];
        sec[8..12].copy_from_slice(&0x3000_u32.to_le_bytes()); // VirtualSize
        sec[12..16].copy_from_slice(&0x1000_u32.to_le_bytes()); // VirtualAddress
        sec[36..40].copy_from_slice(&pe::SECTION_EXECUTES.to_le_bytes());

        let base = buf.as_ptr().addr();
        assert_eq!(
            parse_pe_buf(&buf, 0x1500).as_deref(),
            Some(std::slice::from_ref(&(base + 0x1000..base + 0x4000)))
        );
        assert_eq!(parse_pe_buf(&buf, 0x500), None);

        // Section count exceeding `SizeOfHeaders` must be refused without out-of-bounds read.
        let mut too_many_sections = buf.clone();
        too_many_sections[0x46..0x48].copy_from_slice(&5_u16.to_le_bytes());
        assert_eq!(parse_pe_buf(&too_many_sections, 0x1500), None);

        // Overflowing `e_lfanew` must be refused cleanly.
        let mut bad_nt = buf;
        bad_nt[0x3c..0x40].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(parse_pe_buf(&bad_nt, 0x1500), None);
    }
}
