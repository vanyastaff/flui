//! What Edge does by itself, switched off (ADR-0597 §3).

use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND, COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SEPARATOR,
    COREWEBVIEW2_PDF_TOOLBAR_ITEMS_FULL_SCREEN, COREWEBVIEW2_PDF_TOOLBAR_ITEMS_MORE_SETTINGS,
    COREWEBVIEW2_PDF_TOOLBAR_ITEMS_PRINT, COREWEBVIEW2_PDF_TOOLBAR_ITEMS_SAVE,
    COREWEBVIEW2_PDF_TOOLBAR_ITEMS_SAVE_AS, COREWEBVIEW2_PERMISSION_STATE_DENY,
    COREWEBVIEW2_SCRIPT_DIALOG_KIND, COREWEBVIEW2_SCRIPT_DIALOG_KIND_BEFOREUNLOAD,
    COREWEBVIEW2_SERVER_CERTIFICATE_ERROR_ACTION_CANCEL, ICoreWebView2, ICoreWebView2_4,
    ICoreWebView2_5, ICoreWebView2_10, ICoreWebView2_11, ICoreWebView2_14, ICoreWebView2_18,
    ICoreWebView2_27, ICoreWebView2ContextMenuItemCollection,
    ICoreWebView2ContextMenuRequestedEventHandler, ICoreWebView2Controller,
    ICoreWebView2Controller4, ICoreWebView2PermissionRequestedEventHandler,
    ICoreWebView2ScriptDialogOpeningEventHandler, ICoreWebView2Settings7,
};
use webview2_com::{
    BasicAuthenticationRequestedEventHandler, ClientCertificateRequestedEventHandler,
    ContextMenuRequestedEventHandler, DownloadStartingEventHandler,
    LaunchingExternalUriSchemeEventHandler, PermissionRequestedEventHandler,
    ScreenCaptureStartingEventHandler, ScriptDialogOpeningEventHandler,
    ServerCertificateErrorDetectedEventHandler,
};
use windows::core::{Interface as _, Result};

use super::entry::handler;
use super::{navigation, text};

/// What runs in every frame of the page before a script of it.
pub(super) const BEFORE_THE_PAGE: &str = include_str!("../before_the_page.js");

/// Leaves the page nothing that opens a window, saves, prints or asks the user for the
/// application. `is_no_page` hears of a navigation that turned out to be a download.
pub(super) fn set(
    controller: &ICoreWebView2Controller,
    web: &ICoreWebView2,
    is_no_page: impl Fn() + 'static,
) -> Result<()> {
    let mut token = 0;
    // SAFETY: calls on objects of this thread, whose handlers own what they hold; `token` is a
    // stack local, and no handler is taken away before its web view.
    unsafe {
        (controller.cast::<ICoreWebView2Controller4>()?).SetAllowExternalDrop(false)?;
        let settings = web.Settings()?.cast::<ICoreWebView2Settings7>()?;
        // Opened with each document whose origin is heard.
        settings.SetIsWebMessageEnabled(false)?;
        settings.SetAreDefaultScriptDialogsEnabled(false)?;
        settings.SetAreDevToolsEnabled(false)?;
        settings.SetAreHostObjectsAllowed(false)?;
        settings.SetIsStatusBarEnabled(false)?;
        settings.SetIsZoomControlEnabled(false)?;
        settings.SetAreBrowserAcceleratorKeysEnabled(false)?;
        settings.SetIsPasswordAutosaveEnabled(false)?;
        settings.SetIsGeneralAutofillEnabled(false)?;
        settings.SetIsSwipeNavigationEnabled(false)?;
        settings.SetHiddenPdfToolbarItems(
            COREWEBVIEW2_PDF_TOOLBAR_ITEMS_SAVE
                | COREWEBVIEW2_PDF_TOOLBAR_ITEMS_SAVE_AS
                | COREWEBVIEW2_PDF_TOOLBAR_ITEMS_PRINT
                | COREWEBVIEW2_PDF_TOOLBAR_ITEMS_FULL_SCREEN
                | COREWEBVIEW2_PDF_TOOLBAR_ITEMS_MORE_SETTINGS,
        )?;

        web.add_ScriptDialogOpening(&dialogs(), &raw mut token)?;
        web.add_PermissionRequested(&permissions(), &raw mut token)?;
        let downloads = handler!(DownloadStartingEventHandler, |_, asked| {
            let Some(asked) = asked else { return Ok(()) };
            asked.SetHandled(true)?;
            asked.SetCancel(true)?;
            is_no_page();
            Ok(())
        });
        (web.cast::<ICoreWebView2_4>()?).add_DownloadStarting(&downloads, &raw mut token)?;
        let certificates = handler!(ClientCertificateRequestedEventHandler, |_, asked| {
            let Some(asked) = asked else { return Ok(()) };
            asked.SetHandled(true)?;
            asked.SetCancel(true)
        });
        (web.cast::<ICoreWebView2_5>()?)
            .add_ClientCertificateRequested(&certificates, &raw mut token)?;
        let names = handler!(BasicAuthenticationRequestedEventHandler, |_, asked| asked
            .map_or(Ok(()), |asked| asked.SetCancel(true)));
        (web.cast::<ICoreWebView2_10>()?)
            .add_BasicAuthenticationRequested(&names, &raw mut token)?;
        (web.cast::<ICoreWebView2_11>()?).add_ContextMenuRequested(&menus(), &raw mut token)?;
        let untrusted = handler!(ServerCertificateErrorDetectedEventHandler, |_, asked| {
            let cancel = COREWEBVIEW2_SERVER_CERTIFICATE_ERROR_ACTION_CANCEL;
            asked.map_or(Ok(()), |asked| asked.SetAction(cancel))
        });
        (web.cast::<ICoreWebView2_14>()?)
            .add_ServerCertificateErrorDetected(&untrusted, &raw mut token)?;
        let programs = handler!(LaunchingExternalUriSchemeEventHandler, |_, asked| asked
            .map_or(Ok(()), |asked| asked.SetCancel(true)));
        (web.cast::<ICoreWebView2_18>()?)
            .add_LaunchingExternalUriScheme(&programs, &raw mut token)?;
        // An Edge without it asks the user itself which window to show the page.
        if let Ok(web) = web.cast::<ICoreWebView2_27>() {
            let captures = handler!(ScreenCaptureStartingEventHandler, |_, asked| asked
                .map_or(Ok(()), |asked| asked.SetCancel(true)));
            web.add_ScreenCaptureStarting(&captures, &raw mut token)?;
        }
    }
    Ok(())
}

/// A dialog nobody accepts is dismissed, but for the one that would keep the application from
/// leaving the page.
fn dialogs() -> ICoreWebView2ScriptDialogOpeningEventHandler {
    handler!(ScriptDialogOpeningEventHandler, |_, asked| {
        let Some(asked) = asked else { return Ok(()) };
        let mut kind = COREWEBVIEW2_SCRIPT_DIALOG_KIND::default();
        // SAFETY: `kind` is a stack local out-parameter of a call on this thread's object.
        unsafe {
            asked.Kind(&raw mut kind)?;
            if kind == COREWEBVIEW2_SCRIPT_DIALOG_KIND_BEFOREUNLOAD {
                asked.Accept()?;
            }
        }
        Ok(())
    })
}

fn permissions() -> ICoreWebView2PermissionRequestedEventHandler {
    handler!(PermissionRequestedEventHandler, |_, asked| {
        let Some(asked) = asked else { return Ok(()) };
        // SAFETY: a call on an object of this thread, with a plain value.
        unsafe { asked.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY) }
    })
}

fn menus() -> ICoreWebView2ContextMenuRequestedEventHandler {
    handler!(ContextMenuRequestedEventHandler, |_, asked| {
        let Some(asked) = asked else { return Ok(()) };
        // SAFETY: calls on objects of this thread, with plain values.
        unsafe {
            // No menu is shown but one that was gone through.
            asked.SetHandled(true)?;
            if keep_only_reading(&asked.MenuItems()?)? {
                asked.SetHandled(false)?;
            }
        }
        Ok(())
    })
}

/// Takes everything else out of `menu`, and answers whether something is left.
fn keep_only_reading(menu: &ICoreWebView2ContextMenuItemCollection) -> Result<bool> {
    let mut count = 0;
    // A separator is the menu's own between two entries: none first, last or beside another.
    let mut follows_an_entry = false;
    // SAFETY: calls on objects of this thread, whose out-parameters are stack locals; each index is
    // below the count read last.
    unsafe {
        menu.Count(&raw mut count)?;
        let mut at = 0;
        while at < count {
            let item = menu.GetValueAtIndex(at)?;
            let mut kind = COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND::default();
            item.Kind(&raw mut kind)?;
            let is_separator = kind == COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SEPARATOR;
            let stays = if is_separator {
                follows_an_entry
            } else {
                navigation::stays_in_the_menu(&text(|name| item.Name(name))?)
            };
            if stays {
                follows_an_entry = !is_separator;
                at += 1;
            } else {
                menu.RemoveValueAtIndex(at)?;
                count -= 1;
            }
        }
        if count > 0 && !follows_an_entry {
            menu.RemoveValueAtIndex(count - 1)?;
            count -= 1;
        }
    }
    Ok(count > 0)
}
