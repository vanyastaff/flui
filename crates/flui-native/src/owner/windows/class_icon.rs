//! The icon FLUI's window class has: what a window shows until its application
//! gives it one ([`WindowIcon`](flui_platform::WindowIcon)).

use windows::Win32::{
    Foundation::{HINSTANCE, HMODULE},
    System::LibraryLoader::EnumResourceNamesW,
    UI::WindowsAndMessaging::{HICON, LoadIconW, RT_GROUP_ICON},
};
use windows_core::{BOOL, PCWSTR};

use crate::owner::panic_boundary::{AfterPanic, os_entry};

/// The icon of `module`'s resources that Explorer shows for its file, the
/// first group in the order of their names; the null handle of a module that
/// has none, for which Win32 shows its own. The system owns the handle, and
/// finds the group's other sizes from it.
pub(crate) fn executable_icon(module: HMODULE) -> HICON {
    unsafe extern "system" fn first(
        module: HMODULE,
        _kind: PCWSTR,
        name: PCWSTR,
        found: isize,
    ) -> BOOL {
        os_entry(
            "icon EnumResourceNamesW callback",
            (),
            AfterPanic::Answer(|()| BOOL(0)),
            || {
                // SAFETY: `name` is the enumeration's, an ordinal or a string
                // live for this call, and `found` is the address of the local
                // `executable_icon` passed below on this same stack.
                unsafe {
                    if let Ok(icon) = LoadIconW(Some(HINSTANCE(module.0)), name) {
                        *(found as *mut HICON) = icon;
                        return BOOL(0);
                    }
                }
                // One Win32 cannot load is no icon to show: ask for the next.
                BOOL(1)
            },
        )
    }

    let mut found = HICON::default();
    // SAFETY: the enumeration is synchronous, and `found` outlives it. Its
    // answer says only whether the callback stopped it.
    let _ = unsafe {
        EnumResourceNamesW(
            Some(module),
            RT_GROUP_ICON,
            Some(first),
            (&raw mut found) as isize,
        )
    };
    found
}

#[cfg(test)]
mod tests {
    use windows::Win32::{Foundation::HMODULE, System::LibraryLoader::GetModuleHandleW};
    use windows_core::{PCWSTR, w};

    use super::executable_icon;

    fn module(name: PCWSTR) -> HMODULE {
        // SAFETY: a static string; the module is loaded in every process.
        unsafe { GetModuleHandleW(name) }.expect("a module every process loads")
    }

    /// The class icon is the module's first, and none of a module without
    /// icons: `user32.dll` holds the system's, `ntdll.dll` holds none.
    #[test]
    fn a_modules_icon_is_the_first_of_its_resources() {
        assert!(!executable_icon(module(w!("user32.dll"))).is_invalid());
        assert!(executable_icon(module(w!("ntdll.dll"))).is_invalid());
    }
}
