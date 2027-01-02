//! Per-window `System.AppUserModel.ID` (`PKEY_AppUserModel_ID`) stamping and teardown for
//! unpackaged Win32 top-level windows.
//!
//! When a process runs without an MSIX package identity, stamping `PKEY_AppUserModel_ID` through
//! `SHGetPropertyStoreForWindow` binds each unowned top-level `HWND` to the application's taskbar
//! button, Jump List and toast notifications even when launched through a shortcut or host runner.
//! Microsoft's `SHGetPropertyStoreForWindow` contract requires clearing any property set on an
//! `HWND` before the window is destroyed so shell property storage does not leak.

use std::mem::ManuallyDrop;

use flui_foundation::AppId;
use windows::Win32::Foundation::{HWND, PROPERTYKEY};
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0, PropVariantClear,
};
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::SHStrDupW;
use windows::core::{GUID, HSTRING, PWSTR};

/// `PKEY_AppUserModel_ID` (`{9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3}, 5`).
const PKEY_APP_USER_MODEL_ID: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x9F4C2855_9F79_4B39_A8D0_E1D42DE1D5F3),
    pid: 5,
};

/// Explicit RAII guard calling `PropVariantClear` on drop so `CoTaskMemAlloc` payloads do not rely
/// on `PROPVARIANT` implementing `Drop` across `windows-rs` generations (`0.62` vs `0.101+`).
struct OwnedPropVariant(PROPVARIANT);

impl Drop for OwnedPropVariant {
    fn drop(&mut self) {
        // SAFETY: `PropVariantClear` frees any owned buffer and resets `vt` to `VT_EMPTY` (`0`), so
        // any subsequent `Drop` of the inner `PROPVARIANT` is an idempotent no-op.
        let _ = unsafe { PropVariantClear(&raw mut self.0) };
    }
}

/// Stamp `app_id` onto `hwnd`'s window property store when running unpackaged; returns `true` when
/// the property was written and must be cleared during window retirement.
pub(super) fn set_window_app_id(hwnd: HWND, app_id: &AppId) -> bool {
    if crate::owner::windows::runs_packaged() {
        return false;
    }
    let wide = HSTRING::from(app_id.as_str());
    // SAFETY: `hwnd` is a live window on the calling owner thread; `SHStrDupW` copies `wide` into a
    // `CoTaskMemAlloc` buffer owned by `prop` and freed by `OwnedPropVariant`'s `PropVariantClear`,
    // while `IPropertyStore::SetValue` copies the value into the window's property store.
    let wrote = unsafe {
        (|| -> windows::core::Result<()> {
            let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd)?;
            let owned: PWSTR = SHStrDupW(&wide)?;
            let prop = OwnedPropVariant(PROPVARIANT {
                Anonymous: PROPVARIANT_0 {
                    Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                        vt: VT_LPWSTR,
                        Anonymous: PROPVARIANT_0_0_0 { pwszVal: owned },
                        ..Default::default()
                    }),
                },
            });
            let key = PKEY_APP_USER_MODEL_ID;
            store.SetValue(&raw const key, &raw const prop.0)?;
            store.Commit()
        })()
    };
    if let Err(error) = &wrote {
        tracing::debug!(handle = ?hwnd, %error, "window AppUserModelID property was not set");
    }
    wrote.is_ok()
}

/// Clear `PKEY_AppUserModel_ID` from `hwnd`'s property store (`VT_EMPTY` + `Commit`) before the
/// window is destroyed or kept hidden past retirement.
pub(super) fn clear_window_app_id(hwnd: HWND) {
    // SAFETY: `hwnd` is still a live window handle on its owner thread during `WindowContext::retire`;
    // `PROPVARIANT::default()` is `VT_EMPTY`, which removes the key from the window property store.
    let cleared = unsafe {
        (|| -> windows::core::Result<()> {
            let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd)?;
            let empty = PROPVARIANT::default();
            let key = PKEY_APP_USER_MODEL_ID;
            store.SetValue(&raw const key, &raw const empty)?;
            store.Commit()
        })()
    };
    if let Err(error) = cleared {
        tracing::debug!(handle = ?hwnd, %error, "window AppUserModelID property was not cleared");
    }
}

#[cfg(test)]
fn read_window_app_id(hwnd: HWND) -> Option<String> {
    use windows::Win32::System::Variant::VT_EMPTY;

    // SAFETY: `hwnd` is a live window on this test thread; `GetValue` fills a fresh `PROPVARIANT`
    // whose `Drop` calls `PropVariantClear` after copying out any `VT_LPWSTR` string.
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd).ok()?;
        let key = PKEY_APP_USER_MODEL_ID;
        let value = OwnedPropVariant(store.GetValue(&raw const key).ok()?);
        let inner = &value.0.Anonymous.Anonymous;
        if inner.vt == VT_EMPTY {
            return None;
        }
        if inner.vt != VT_LPWSTR {
            return None;
        }
        let ptr = inner.Anonymous.pwszVal;
        if ptr.is_null() {
            return None;
        }
        ptr.to_string().ok().filter(|s| !s.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::AppId;
    use flui_platform::WindowOptions;
    use flui_platform::testing::RecordingWindowHandler;
    use flui_testing::window_commands::AdmitAndApply as _;

    use super::{clear_window_app_id, read_window_app_id, set_window_app_id};
    use crate::WindowsPlatform;
    use crate::platform::Platform as _;
    use crate::version::gate::windows::WindowsBuild;
    use crate::window::windows::WindowsWindow;

    #[test]
    fn property_store_stamps_and_clears_app_user_model_id_on_live_hwnd() {
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CW_USEDEFAULT, CreateWindowExW, DestroyWindow, WS_EX_APPWINDOW, WS_OVERLAPPEDWINDOW,
        };
        use windows::core::w;

        if crate::owner::windows::runs_packaged() {
            return;
        }
        let app_id = AppId::try_new("dev.flui.aumid").expect("valid AppId");
        // SAFETY: creates a hidden Win32 window on this thread without calling `dwmapi.dll`.
        let hwnd = unsafe {
            let hinstance = GetModuleHandleW(None).expect("module handle");
            CreateWindowExW(
                WS_EX_APPWINDOW,
                w!("STATIC"),
                w!("flui-aumid-store"),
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
        assert_eq!(read_window_app_id(hwnd), None);
        assert!(set_window_app_id(hwnd, &app_id));
        assert_eq!(read_window_app_id(hwnd).as_deref(), Some("dev.flui.aumid"));
        clear_window_app_id(hwnd);
        assert_eq!(read_window_app_id(hwnd), None);
        // SAFETY: destroys the window created above on this thread.
        unsafe { DestroyWindow(hwnd) }.expect("destroy hidden HWND");
    }

    #[test]
    fn an_unpackaged_window_carries_its_application_id_and_clears_it_before_destroy() {
        if crate::owner::windows::runs_packaged() {
            return;
        }
        let app_id = AppId::try_new("dev.flui.aumid").expect("valid AppId");
        let platform = WindowsPlatform::at_build_for(WindowsBuild::read(), None, Some(&app_id))
            .expect("platform");

        let main_window = platform
            .open_window(
                WindowOptions::default().visible(false).title("main"),
                RecordingWindowHandler::new(),
            )
            .expect("top-level window");
        let main_hwnd = (&*main_window as &dyn std::any::Any)
            .downcast_ref::<WindowsWindow>()
            .expect("Win32 window")
            .hwnd();
        assert_eq!(
            read_window_app_id(main_hwnd).as_deref(),
            Some("dev.flui.aumid"),
            "an unowned top-level window carries the platform's AppId"
        );

        let owned_window = platform
            .open_window(
                WindowOptions::default()
                    .visible(false)
                    .owner(Some(main_window.id()))
                    .title("owned"),
                RecordingWindowHandler::new(),
            )
            .expect("owned dialog window");
        let owned_hwnd = (&*owned_window as &dyn std::any::Any)
            .downcast_ref::<WindowsWindow>()
            .expect("Win32 window")
            .hwnd();
        assert_eq!(
            read_window_app_id(owned_hwnd),
            None,
            "an owned dialog window inherits taskbar grouping from its owner without a separate AUMID"
        );

        // Verify explicit clearing removes the property while the HWND is still live, and closing
        // with a kept surface leaves the hidden retired HWND clean as well.
        main_window.surface_target().keep_past_close();
        owned_window.close_now();
        main_window.close_now();
        assert_eq!(
            read_window_app_id(main_hwnd),
            None,
            "retirement clears PKEY_AppUserModel_ID before the native window is destroyed or kept"
        );
        clear_window_app_id(main_hwnd);
    }
}
