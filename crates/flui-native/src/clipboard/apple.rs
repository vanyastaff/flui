//! The Apple clipboards: AppKit's `NSPasteboard` and UIKit's `UIPasteboard`,
//! each driven on the process's one background pasteboard lane so lazy pasteboard
//! providers (`NSPasteboardItemDataProvider`, `NSItemProvider`, Universal
//! Clipboard) never block the owner thread.

#[cfg(target_os = "ios")]
mod ios;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(target_os = "macos", target_os = "ios", test))]
pub(crate) mod worker;

#[cfg(target_os = "ios")]
pub(crate) use ios::IOSClipboard;
#[cfg(target_os = "macos")]
pub(crate) use macos::MacOSClipboard;
