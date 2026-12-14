//! What a backend hands the OS of a window's input regions (ADR-0217 §5).
//!
//! The framework passes each composited frame's [`InputRegion`]s, in
//! window-logical coordinates, to
//! [`PlatformWindow::set_input_regions`](flui_platform::PlatformWindow::set_input_regions).
//! The backend projects them to device pixels once, with the window's current
//! scale, and updates the OS only when the projection changed;
//! [`ProjectedInputRegions`] is that projection and comparison, shared by every
//! backend; the projection of one region is the contract's
//! ([`DeviceInputRegion::project`]).

use flui_foundation::geometry::DevicePixelRatio;
use flui_platform::DisplayId;
use flui_platform::input::regions::{DeviceInputRegion, InputRegion, NotProjected};

/// The device-pixel regions a backend last handed the OS for one window, and the scale and
/// display they were projected for.
///
/// [`update`](Self::update) projects a frame's logical regions and answers whether the OS
/// needs them: the comparison key is the projected device-pixel set together with the scale
/// and the window's display, so a scale or display change re-sends an otherwise equal
/// logical set, and a logical change too small to move a pixel sends nothing. A window
/// starts with nothing claimed, so an empty first set sends nothing either. Storage is a
/// `Vec` scanned linearly: the OS takes a handful of rectangles.
#[derive(Debug, Default)]
pub(crate) struct ProjectedInputRegions {
    sent: Vec<DeviceInputRegion>,
    /// The scale (`f64::to_bits`) and display `sent` was projected for; `None` until the
    /// first projection.
    key: Option<(u64, Option<DisplayId>)>,
    /// Reused for each projection.
    scratch: Vec<DeviceInputRegion>,
}

impl ProjectedInputRegions {
    /// Projects `regions` (window-logical) to device pixels at `scale` for a window on
    /// `display`, and returns the set to hand the OS when it differs from the last one, or
    /// `None` when the OS already holds it.
    ///
    /// Each rectangle rounds outward (floor of the minima, ceiling of the maxima), so a thin
    /// region at a fractional scale keeps at least one pixel. A region whose device edges
    /// are not finite, or whose rounded edges or width and height are not representable as
    /// `i32`, is dropped with a diagnostic rather than saturated or wrapped; an empty one is
    /// dropped silently.
    pub(crate) fn update(
        &mut self,
        regions: &[InputRegion],
        ratio: DevicePixelRatio,
        display: Option<DisplayId>,
    ) -> Option<&[DeviceInputRegion]> {
        let mut projected = self.take_buffer();
        Self::project_into(&mut projected, regions, ratio);
        self.commit(projected, ratio, display)
    }

    /// [`update`](Self::update) the projection that `projection` picks out of
    /// `cell`, with `cell` not borrowed while a dropped region is reported
    /// through `tracing` (a subscriber is the application's code, and may
    /// reach the same cell): what was last sent stays in place meanwhile, so
    /// a call made from there projects against it, and the commit after is
    /// one step, the last word. `true` when the OS is to be handed the set
    /// now ([`sent`](Self::sent)).
    #[cfg(any(test, target_os = "macos", target_os = "ios", target_os = "android"))]
    pub(crate) fn update_in<S>(
        cell: &std::cell::RefCell<S>,
        projection: impl Fn(&mut S) -> &mut Self,
        regions: &[InputRegion],
        ratio: DevicePixelRatio,
        display: Option<DisplayId>,
    ) -> bool {
        let mut projected = projection(&mut cell.borrow_mut()).take_buffer();
        Self::project_into(&mut projected, regions, ratio);
        projection(&mut cell.borrow_mut())
            .commit(projected, ratio, display)
            .is_some()
    }

    /// The buffer a projection is made in, taken out so that
    /// [`project_into`](Self::project_into), which reports a dropped region
    /// through `tracing` (the application's code), runs with the projection
    /// not borrowed; [`commit`](Self::commit) gives it back. A projection made
    /// meanwhile finds what was last sent, and an empty buffer.
    fn take_buffer(&mut self) -> Vec<DeviceInputRegion> {
        std::mem::take(&mut self.scratch)
    }

    /// `regions` (window-logical) projected to device pixels at `ratio` into
    /// `buffer`, as [`update`](Self::update) describes.
    fn project_into(
        buffer: &mut Vec<DeviceInputRegion>,
        regions: &[InputRegion],
        ratio: DevicePixelRatio,
    ) {
        buffer.clear();
        buffer.extend(regions.iter().filter_map(|region| project(*region, ratio)));
    }

    /// Take `projected`, made at `ratio` for a window on `display`, as the
    /// set the OS holds: the set to hand it when it differs from the last
    /// one, `None` when the OS already holds it. Runs no code but its own.
    fn commit(
        &mut self,
        projected: Vec<DeviceInputRegion>,
        ratio: DevicePixelRatio,
        display: Option<DisplayId>,
    ) -> Option<&[DeviceInputRegion]> {
        self.scratch = projected;
        let key = Some((ratio.get().to_bits(), display));
        let unchanged = if self.key.is_none() {
            self.scratch.is_empty()
        } else {
            self.key == key && self.scratch == self.sent
        };
        self.key = key;
        if unchanged {
            return None;
        }
        std::mem::swap(&mut self.sent, &mut self.scratch);
        Some(&self.sent)
    }

    /// The device-pixel regions the OS was last handed: what the Win32 window
    /// answers its hit test from, the AppKit, X11 and Wayland windows a
    /// press, and the Android window the exclusion rectangles it posts.
    #[cfg(any(
        test,
        windows,
        target_os = "macos",
        target_os = "ios",
        x11_host,
        wayland_host,
        target_os = "android"
    ))]
    #[must_use]
    pub(crate) fn sent(&self) -> &[DeviceInputRegion] {
        &self.sent
    }
}

/// `region` in device pixels, or `None` when it is empty (dropped silently) or not
/// representable (dropped with a diagnostic).
fn project(region: InputRegion, ratio: DevicePixelRatio) -> Option<DeviceInputRegion> {
    match DeviceInputRegion::project(region, ratio) {
        Ok(projected) => Some(projected),
        Err(NotProjected::Empty) => None,
        Err(reason) => {
            tracing::warn!(
                kind = ?region.kind(),
                rect = ?region.rect(),
                scale = ratio.get(),
                "input region dropped: {reason}"
            );
            None
        }
    }
}

#[cfg(any(test, x11_host, wayland_host))]
pub(crate) mod presses;

#[cfg(test)]
mod tests;
