//! The Apple hosts' input: AppKit's events at the window's content view
//! (`macos`) and UIKit's touches, Pencil, trackpad and keys (`ios`), each
//! copied into plain readings for the pointer assembly. The rest is pure, and
//! its tests run on every host.
//!
//! AppKit's:
//!
//! - `macos`: each content view's input (the owner's content view is the
//!   responder its window's input arrives at), and the translation of its
//!   `NSEvent`s (`macos::events`);
//! - [`keys`]: the keyboard tables; public and hidden from the documentation
//!   for the backend conformance table in `tests/`;
//! - `force`: a Force Touch trackpad's pressure across one click;
//! - `held`: the mouse presses held on a view, and the last event of each;
//! - `tablet`: a tablet's proximity and pen-point readings;
//! - `resting`: fingers that rest on a trackpad before a scroll;
//! - `title_bar`: where a left press on a title bar the application draws
//!   goes, and what a double-click on it does.
//!
//! UIKit's:
//!
//! - `ios`: the translation of a view's `UITouch`es, of the gestures of a
//!   trackpad or a mouse and of its key presses;
//! - `ios_keys`: a hardware keyboard's usages and modifiers;
//! - `indirect`: a gesture recognizer's cumulative values as the changes the
//!   assembly takes;
//! - `samples`: a move with its coalesced and predicted touches as one batch.
//!
//! `wheel`, the step a scroll makes, is both hosts'.

#[cfg(any(target_os = "macos", test))]
pub(crate) mod force;
#[cfg(any(target_os = "macos", test))]
pub(crate) mod held;
#[cfg(any(target_os = "ios", test))]
pub(crate) mod indirect;
#[cfg(target_os = "ios")]
pub(crate) mod ios;
#[cfg(any(target_os = "ios", test))]
pub(crate) mod ios_keys;
#[doc(hidden)]
pub mod keys;
#[cfg(target_os = "macos")]
pub(crate) mod macos;
#[cfg(any(target_os = "macos", test))]
pub(crate) mod resting;
#[cfg(any(target_os = "ios", test))]
pub(crate) mod samples;
#[cfg(any(target_os = "macos", test))]
pub(crate) mod tablet;
#[cfg(any(target_os = "macos", test))]
pub(crate) mod title_bar;
#[cfg(any(apple_host, test))]
pub(crate) mod wheel;
