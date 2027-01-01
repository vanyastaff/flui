//! Drag and drop: the OS transport behind the data-transfer contract
//! (ADR-0312, ADR-0211, ADR-0151 §10).
//!
//! The model is `offers`: the offer table every source mints its ids in, the
//! producer half of a delivery, the URI list the hosts that read paths or
//! URIs share, and what a drag that names its representations by media type
//! offers and the payload their bytes carry, which the Android and Web files
//! share, with the representations the types of an X selection or a Wayland
//! data offer give and what their bytes are read as (`offers::Kind`), which
//! the X11 and Wayland files share. `reads` holds the reads of a drop's data
//! that another application serves on threads of their own, which the Android,
//! Windows and Apple files share, and `file_drop` the form files take on Windows, its clipboard
//! included. Beside them, one file per platform holds the
//! host's one `DragTransport` (the drag position of its table) and what
//! a window needs to take and start drags:
//!
//! - `windows`: OLE;
//! - `apple`: drops on AppKit windows and their popups (`NSDraggingDestination`), the sessions
//!   they start (`NSDraggingSource`), drops on UIKit windows (`UIDropInteraction`) and the
//!   drags UIKit lifts out of them (`UIDragInteraction`);
//! - `android`: `FluiView`'s drag events and system drags;
//! - `web`: HTML drag and drop;
//! - `linux::wayland`: drops on the native Wayland host's windows through the seats'
//!   data devices, and the sessions they start;
//! - `linux::x11`: XDND drops on the native X11 host's windows, and the sessions they
//!   start;
//! - `headless`: a double that plays the operating system's side.
//!
//! What the Windows, Apple, Android and Web files decide with no OS call (what
//! crosses OLE, how a drag over the AppKit views is offered and answered and one out of
//! them ends, which lifts of UIKit are drags, what a clip offers and holds, how
//! `DataTransfer` types map) is a module of the
//! file under `forbid(unsafe_code)`, and the file is compiled under
//! `cfg(any(<os>, test))` with its OS side under `cfg(<os>)`, so every host
//! checks it. The Windows file is also compiled under the `testing`
//! feature on every target, for the fuzz target of its parser of foreign
//! bytes (`testing::foreign_bytes`).

#[cfg(any(target_os = "android", test))]
pub(crate) mod android;
#[cfg(any(apple_host, test))]
pub(crate) mod apple;
#[cfg(any(windows, test, feature = "testing"))]
pub(crate) mod file_drop;
pub(crate) mod headless;
#[cfg(linux_host)]
pub(crate) mod linux {
    //! The Linux drags: the native Wayland host's (`wayland`) and the native
    //! X11 host's (`x11`).

    #[cfg(wayland_host)]
    pub(crate) mod wayland;
    #[cfg(x11_host)]
    pub(crate) mod x11;
}
pub(crate) mod offers;
#[cfg(any(windows, apple_host, target_os = "android", test))]
#[cfg_attr(
    all(test, target_arch = "wasm32"),
    expect(
        dead_code,
        reason = "its tests need threads, which the web does not have"
    )
)]
mod reads;
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) mod web;
// With the `testing` feature off Windows: the pure part alone, whose parser of
// what another process put in a clipboard format a fuzz target holds.
#[cfg(any(windows, test, feature = "testing"))]
pub(crate) mod windows;
