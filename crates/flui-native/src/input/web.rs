//! The web host's input: the DOM's pointer, keyboard, wheel and gesture
//! events on the canvas, converted into FLUI's owned `PlatformInput`.
//!
//! - [`keys`]: which key belongs to the input method; built on every target
//!   and public, hidden from the documentation, for the backend conformance
//!   table in `tests/`;
//! - `wheel`: the step a `WheelEvent` makes, by its `deltaMode`; pure, built
//!   for the web and for tests on every host;
//! - `pinch`: the browser's trackpad pinch, decoded from what each engine
//!   dispatches for it; pure, built for the web and for tests on every host;
//! - `events`: the listeners on the canvas, which the window registers through
//!   the loop's input hook, and the conversion of the DOM's events, which
//!   read the DOM.

#[cfg(target_arch = "wasm32")]
pub(crate) mod events;
#[doc(hidden)]
pub mod keys;
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) mod pinch;
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) mod wheel;
