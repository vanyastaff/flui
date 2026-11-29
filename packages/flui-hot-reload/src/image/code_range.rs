//! The address ranges of an image's code, which tell which image an element's code is in
//! (ADR-0394 §2: "the loader knows each image's address range").
//!
//! An image is found by an address inside it, the address of a symbol the loader resolved, and
//! its ranges are the executable segments the platform's loader mapped for it. Only Linux reads
//! them yet; on another host [`code_ranges`] answers `None`, and the hook refuses the image with
//! `LoadError::Unmapped`, so its version is never loaded and `flui run` restarts the process.

use std::ops::Range;

/// The executable ranges of the mapped object that contains `address`; `None` when no mapped
/// object contains it, or on a host whose ranges are not read yet.
pub(crate) fn code_ranges(address: usize) -> Option<Vec<Range<usize>>> {
    platform::code_ranges(address)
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

    pub(super) fn code_ranges(address: usize) -> Option<Vec<Range<usize>>> {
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

#[cfg(not(target_os = "linux"))]
mod platform {
    use std::ops::Range;

    pub(super) fn code_ranges(_address: usize) -> Option<Vec<Range<usize>>> {
        None
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::code_ranges;

    #[test]
    fn the_ranges_of_this_binary_hold_its_own_code_and_no_data() {
        let here = the_ranges_of_this_binary_hold_its_own_code_and_no_data as fn() as usize;
        let ranges = code_ranges(here).expect("this test's binary is mapped");
        assert!(ranges.iter().any(|range| range.contains(&here)));
        let heap = Box::new(0_u64);
        let heap = std::ptr::from_ref(heap.as_ref()) as usize;
        assert!(
            !ranges.iter().any(|range| range.contains(&heap)),
            "the heap is no object's code"
        );
        assert_eq!(code_ranges(heap), None, "no object's code holds the heap");
    }
}
