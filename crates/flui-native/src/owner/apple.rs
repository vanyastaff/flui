//! The Apple owner thread: AppKit's run loop and delegate on macOS,
//! `UIApplicationMain` with its application and scene delegates on iOS.
//!
//! - `macos`: the `NSApplication` loop, the owner lane work reaches it by from
//!   elsewhere or on a later turn, and the wake pump;
//! - `opened_urls`: what AppKit and UIKit hand an application to open, links
//!   and documents, as a pure rule;
//! - `terminate_gate`: how the macOS loop answers `applicationShouldTerminate:`
//!   while the user's session is ending, as a pure rule every host checks;
//! - `ios`: the UIKit loop, its delegates and the scene sessions they connect;
//! - `native_owner`: a value only the main thread may touch or release, held
//!   by a loop that other threads share.
//!
//! On both, the owner thread is the process's main thread, which the operating
//! system's application loop runs on.

// This module (and its submodules) is one of the workspace's sanctioned
// `unsafe` FFI islands — direct AppKit and UIKit Objective-C calls have no
// safe wrapper. The workspace lint `unsafe_code = "warn"` is opted out here, at
// the module boundary, rather than for the whole crate (see `lib.rs`). On
// another host only the pure rule is compiled, for its tests.
#![cfg_attr(
    apple_host,
    expect(unsafe_code, reason = "the run loop is driven through Objective-C FFI")
)]

#[cfg(target_os = "ios")]
pub(crate) mod ios;
#[cfg(any(target_os = "macos", test))]
pub(crate) mod joined_menus;
#[cfg(any(target_os = "macos", test))]
pub(crate) mod key_route;
#[cfg(any(target_os = "macos", test))]
pub(crate) mod layer_frames;
#[cfg(any(target_os = "macos", test))]
pub(crate) mod loop_state;
#[cfg(any(target_os = "macos", test))]
pub(crate) mod low_power;
#[cfg(target_os = "macos")]
pub(crate) mod macos;
#[cfg(target_os = "macos")]
pub(crate) mod metal_layer;
#[cfg(apple_host)]
mod native_owner;
#[cfg(any(apple_host, test))]
pub(crate) mod opened_urls;
#[cfg(any(target_os = "macos", all(test, not(target_arch = "wasm32"))))]
pub(crate) mod pump_delivery;
#[cfg(any(target_os = "macos", test))]
mod server_depth;
#[cfg(any(target_os = "macos", test))]
pub(crate) mod standard_menus;
#[cfg(any(target_os = "macos", test))]
pub(crate) mod terminate_gate;
#[cfg(target_os = "macos")]
pub(crate) use crate::owner::timed_frame;

#[cfg(apple_host)]
pub(crate) use native_owner::NativeOwner;

#[cfg(target_os = "ios")]
pub(crate) use ios::IOSLoop;
#[cfg(target_os = "macos")]
pub(crate) use macos::MacOSLoop;
