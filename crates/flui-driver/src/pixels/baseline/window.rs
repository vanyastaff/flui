//! [`Window::expect_baseline`]: a stable capture held to its baseline.

use std::time::Duration;

use flui_protocol::geometry::LogicalRect;
use flui_protocol::locator::{LocateParams, Locator};
use flui_protocol::method;
use flui_protocol::tree::{Rect, WindowId};
use flui_protocol::window::CaptureSource;

use super::{Baselines, Comparison};
use crate::driver::Driver;
use crate::error::{Error, Result};
use crate::pixels::capture::{CaptureCommand, millis, stable};
use crate::pixels::{DeviceRect, Tolerance};
use crate::window::Window;

/// What a comparison paints over before it compares: see the [module docs](crate::pixels).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Mask {
    /// Every element the locator matches in the captured window, by its bounds.
    Locator(Locator),
    /// A region of the window's surface, in logical pixels.
    Region(LogicalRect),
}

impl From<Locator> for Mask {
    fn from(locator: Locator) -> Self {
        Self::Locator(locator)
    }
}

impl From<LogicalRect> for Mask {
    fn from(region: LogicalRect) -> Self {
        Self::Region(region)
    }
}

/// How a baseline comparison captures and compares: see [`Window::expect_baseline`].
#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub struct BaselineOptions {
    source: CaptureSource,
    masks: Vec<Mask>,
    tolerance: Tolerance,
    timeout: Option<Duration>,
}

impl BaselineOptions {
    /// Capturing from `source`, masking nothing, with the default tolerance and the session's
    /// timeout for a stable capture.
    pub fn new(source: CaptureSource) -> Self {
        Self {
            source,
            masks: Vec::new(),
            tolerance: Tolerance::default(),
            timeout: None,
        }
    }

    /// Masking `mask` too.
    pub fn mask(mut self, mask: impl Into<Mask>) -> Self {
        self.masks.push(mask.into());
        self
    }

    /// Comparing within `tolerance`.
    pub fn tolerance(mut self, tolerance: Tolerance) -> Self {
        self.tolerance = tolerance;
        self
    }

    /// Giving the capture `timeout` to become stable.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }
}

/// The command, until its row joins the protocol's table.
const EXPECT_BASELINE: &str = "pixels.expect_baseline";

impl Window<'_> {
    /// Compare a stable capture of the window with the baseline `name` in `baselines`, after
    /// painting `options`' masks over both: see [`Baselines`] for what it writes.
    ///
    /// # Errors
    ///
    /// [`Error::Expectation`] naming the baseline and what came out instead (missing, another
    /// size, differing pixels) for a comparison that did not pass; as
    /// [`Self::capture_stable`] and [`Baselines::compare`]; [`Error::NotFound`] for a mask whose
    /// locator matches nothing.
    pub fn expect_baseline(
        &mut self,
        baselines: &Baselines,
        name: &str,
        options: &BaselineOptions,
    ) -> Result<Comparison> {
        let id = self.id;
        let timeout = options.timeout.unwrap_or(self.driver.timeout);
        let command = CaptureCommand {
            window: id,
            source: Some(options.source),
            stable_ms: Some(millis(timeout)),
            frames: None,
            baseline: Some(name),
        };
        let mut kept = None;
        self.driver.command(EXPECT_BASELINE, command, |driver, _| {
            let scale = driver.window(id).placement()?.scale;
            let masks = mask_rects(driver, id, &options.masks, scale)?;
            let capture = stable(driver, id, options.source, timeout, &masks)?;
            let comparison = baselines.compare(name, &capture, &masks, &options.tolerance)?;
            driver.trace_evidence(capture.image());
            let summary = comparison.to_string();
            let passed = comparison.passed();
            kept = Some(comparison);
            if passed {
                Ok(summary)
            } else {
                Err(Error::Expectation {
                    expected: format!("the capture to match the baseline `{name}`"),
                    actual: summary,
                })
            }
        })?;
        kept.ok_or_else(|| Error::Protocol {
            message: "a baseline comparison answered nothing".into(),
        })
    }
}

/// The device rectangles `masks` cover in window `id`, captured at `scale`.
fn mask_rects(
    driver: &mut Driver,
    id: WindowId,
    masks: &[Mask],
    scale: f64,
) -> Result<Vec<DeviceRect>> {
    let mut rects = Vec::new();
    for mask in masks {
        match mask {
            Mask::Locator(locator) => {
                let found = driver.agent::<method::ElementLocate>(
                    LocateParams::new(locator.clone().in_window(id)),
                    Duration::ZERO,
                )?;
                if found.omitted > 0 {
                    return Err(Error::invalid_argument(format!(
                        "a mask's locator matches more elements than one read returns ({} left \
                         out): narrow it",
                        found.omitted
                    )));
                }
                if found.matches.is_empty() {
                    return Err(Error::not_found(format!(
                        "a mask's locator matches nothing: {locator}"
                    )));
                }
                for matched in &found.matches {
                    let bounds = matched.node.surface_rect.ok_or_else(|| {
                        Error::invalid_argument(format!(
                            "{} has no bounds on the window's surface to mask",
                            matched.element
                        ))
                    })?;
                    rects.push(device_rect(bounds));
                }
            }
            Mask::Region(region) => rects.push(DeviceRect::of_logical(*region, scale)?),
        }
    }
    Ok(rects)
}

/// `bounds` on the surface, the part left of or above it cut off.
fn device_rect(bounds: Rect) -> DeviceRect {
    let cut = |edge: i32, size: u32| -> (u32, u32) {
        if edge >= 0 {
            (edge.unsigned_abs(), size)
        } else {
            (0, size.saturating_sub(edge.unsigned_abs()))
        }
    };
    let (x, width) = cut(bounds.x, bounds.width);
    let (y, height) = cut(bounds.y, bounds.height);
    DeviceRect::new(x, y, width, height)
}
