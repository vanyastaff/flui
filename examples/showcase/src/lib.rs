//! The screens the README shows: three small applications built with FLUI's catalogs, and the
//! hero picture that sets them side by side.
//!
//! Each screen is an ordinary view an application could ship. The suite in `tests/` draws each
//! one with the engine's headless renderer and holds it as a golden (ADR-0400 §6), so the
//! pictures the README links are the frames the current code draws on the canonical adapter.
//!
//! - [`pulse::Pulse`]: a dark desktop dashboard (Material 3 dark, painted rings and bars, a
//!   `DataTable`).
//! - [`trips::Trips`]: a Material phone screen (chips, painted landscapes, a list, a
//!   `NavigationBar`).
//! - [`home::Home`]: a Cupertino phone screen with a lit 3D speaker in a `Scene3dView`.
//! - [`hero::Hero`]: the three on one gradient, in a window frame and two phone frames.

pub mod pulse;

pub mod hero;
pub mod home;
pub mod trips;

mod ink;

/// A screen's logical size, the size its window or phone has.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenSize {
    /// Logical width.
    pub width: u32,
    /// Logical height.
    pub height: u32,
}
