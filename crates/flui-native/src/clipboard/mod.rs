//! The clipboard: the system's text clipboard on each host (ADR-0151 §10).
//!
//! The model is `lane`, the queue of a clipboard that a thread of its own
//! serves (Win32's and the Apple hosts'), with `queued`, the bytes of the
//! writes waiting in it, `patience`, the schedule on which the Win32 clipboard
//! tries again to open a clipboard another process holds, `cf_html`, the form
//! HTML takes on Windows, its drags included, `page`, what the web
//! page itself holds of the clipboard, and `text`, the forms
//! text takes between the Linux desktops, which the Linux clipboards and the
//! X11 host's drops read. Beside them, one file per platform holds the host's
//! clipboard and fills the clipboard position of its table:
//!
//! - `windows`: `OpenClipboard` with an owner window, on a thread of its own
//!   that serves every read and write;
//! - `apple`: `NSPasteboard` on macOS, `UIPasteboard` on iOS;
//! - `android`: `ClipboardManager`, through JNI;
//! - `web`: `navigator.clipboard`, whose read answers when its promise
//!   settles;
//! - `linux`: the Wayland seats' selection through `wl_data_device`, X11's
//!   `CLIPBOARD` selection on a connection of its own;
//! - `headless`: a `MemoryClipboard`, one per loop.

#[cfg(any(target_os = "android", test))]
pub(crate) mod android;
#[cfg(any(target_os = "macos", target_os = "ios", test))]
pub(crate) mod apple;
#[cfg(any(windows, test, feature = "testing"))]
pub(crate) mod cf_html;
mod headless;
#[cfg(any(windows, target_os = "macos", target_os = "ios", test))]
mod lane;
#[cfg(any(wayland_host, x11_host))]
pub(crate) mod linux;
#[cfg(any(target_arch = "wasm32", test))]
mod page;
#[cfg(any(windows, test))]
mod patience;
#[cfg(any(windows, target_os = "macos", target_os = "ios", test))]
mod queued;
#[cfg(any(wayland_host, x11_host))]
pub(crate) mod text;
#[cfg(target_arch = "wasm32")]
pub(crate) mod web;
#[cfg(windows)]
pub(crate) mod windows;
