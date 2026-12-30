//! The Apple clipboards: AppKit's `NSPasteboard` and UIKit's `UIPasteboard`,
//! each driven on the process's one clipboard thread (`lane::thread`), so a lazy pasteboard
//! provider (`NSPasteboardItemDataProvider`, `NSItemProvider`, Universal
//! Clipboard) never blocks the owner thread.

#[cfg(target_os = "ios")]
mod ios;
#[cfg(target_os = "macos")]
mod macos;
pub(crate) mod markup;
mod uti;

#[cfg(target_os = "ios")]
pub(crate) use ios::IOSClipboard;
#[cfg(target_os = "macos")]
pub(crate) use macos::{DroppedBoard, MacOSClipboard};
#[cfg(any(target_os = "macos", test))]
pub(crate) use uti::item_type_of;
#[cfg(any(apple_host, test))]
pub(crate) use uti::media_type_of;
#[cfg(target_os = "macos")]
pub(crate) use uti::named_utis;
