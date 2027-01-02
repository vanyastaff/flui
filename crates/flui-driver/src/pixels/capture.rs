//! A window's captures and stable captures, as [`Window`] methods.
//!
//! Each is a command of a trace: `os.screenshot` for a lane's capture, `pixels.capture` for the
//! app's own, `pixels.capture_stable`, and `pixels.check` for a watched
//! window. The trace keeps the pixels compared as its evidence when it keeps captures
//! (`TraceOptions::keep_captures`, `keep_text`), and counts them when it does not.

use std::time::Duration;

use flui_protocol::method::{self, Method as _};
use flui_protocol::tree::WindowId;
use flui_protocol::wait::Condition;
use flui_protocol::window::{CaptureSource, Screenshot, ScreenshotParams};
use serde::Serialize;

use super::{Capture, DeviceRect, Image, Tolerance};
use crate::driver::Driver;
use crate::error::{Error, Result};
use crate::window::Window;

/// The backend of a capture the app made itself: its own renderer.
const APP_BACKEND: &str = "app";

/// How long a stable capture waits for the window's next frame before it captures again: a
/// window that presents none is as stable as it gets.
const FRAME_WAIT: Duration = Duration::from_millis(250);

/// The most captures a stable capture takes before it gives up, whatever its timeout: a target
/// whose clock does not move (an app that serves no waits) still ends.
pub const MAX_STABLE_CAPTURES: u32 = 64;

/// The most frames [`Window::expect_stable_for`] watches.
pub const MAX_STABLE_FRAMES: u32 = 600;

/// A command's parameters as a trace writes them.
#[derive(Serialize)]
pub(super) struct CaptureCommand<'a> {
    pub(super) window: WindowId,
    /// Where the pixels come from; none for a capture of a lane, whose method is named for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) source: Option<CaptureSource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) stable_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) frames: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) baseline: Option<&'a str>,
}

impl Window<'_> {
    /// One capture of the window from `source`.
    ///
    /// # Errors
    ///
    /// For `os`: [`Error::NotSupported`] naming `os_capture` without a lane that captures, and
    /// the lane's failure. For `presented` and `rendered`: [`Error::NotSupported`] naming the
    /// method when the app's agent does not serve it, and [`Error::Protocol`] for a capture that
    /// is not the pixels its answer announced.
    pub fn capture(&mut self, source: CaptureSource) -> Result<Capture> {
        let id = self.id;
        let command = CaptureCommand {
            window: id,
            source: (source != CaptureSource::Os).then_some(source),
            stable_ms: None,
            frames: None,
            baseline: None,
        };
        let mut kept = None;
        self.driver
            .command(method_name::of_capture(source), command, |driver, _| {
                let capture = capture(driver, id, source)?;
                driver.trace_evidence(capture.image());
                let meta = Meta::of(&capture);
                kept = Some(capture);
                Ok(meta)
            })?;
        kept.ok_or_else(|| Error::Protocol {
            message: "a capture answered no capture".into(),
        })
    }

    /// A capture of the window from `source` once two consecutive captures, a frame apart, are
    /// equal: what a baseline is compared with (`toHaveScreenshot`).
    ///
    /// # Errors
    ///
    /// As [`Self::capture`]; [`Error::Timeout`] when the captures still changed after `timeout`
    /// on the session's clock, or after [`MAX_STABLE_CAPTURES`] captures.
    pub fn capture_stable(&mut self, source: CaptureSource, timeout: Duration) -> Result<Capture> {
        let id = self.id;
        let command = CaptureCommand {
            window: id,
            source: Some(source),
            stable_ms: Some(millis(timeout)),
            frames: None,
            baseline: None,
        };
        let mut kept = None;
        self.driver
            .command(method_name::CAPTURE_STABLE, command, |driver, _| {
                let capture = stable(driver, id, source, timeout, &[])?;
                driver.trace_evidence(capture.image());
                let meta = Meta::of(&capture);
                kept = Some(capture);
                Ok(meta)
            })?;
        kept.ok_or_else(|| Error::Protocol {
            message: "a stable capture answered no capture".into(),
        })
    }

    /// Whether the window's captures from `source` stay the same for `frames` presented frames:
    /// the last capture when they do.
    ///
    /// # Errors
    ///
    /// [`Error::Expectation`] naming the frame it changed after and by how much; as
    /// [`Self::capture`]; [`Error::InvalidArgument`] past [`MAX_STABLE_FRAMES`].
    pub fn expect_stable_for(&mut self, source: CaptureSource, frames: u32) -> Result<Capture> {
        if frames > MAX_STABLE_FRAMES {
            return Err(Error::invalid_argument(format!(
                "a window is watched for at most {MAX_STABLE_FRAMES} frames, not {frames}"
            )));
        }
        let id = self.id;
        let command = CaptureCommand {
            window: id,
            source: Some(source),
            stable_ms: None,
            frames: Some(frames),
            baseline: None,
        };
        let mut kept = None;
        self.driver
            .command(method_name::CHECK, command, |driver, _| {
                let first = capture(driver, id, source)?;
                let mut last = first.clone();
                for frame in 1..=frames {
                    next_frame(driver, id)?;
                    let now = capture(driver, id, source)?;
                    if now.image() != first.image() {
                        driver.trace_evidence(first.image());
                        driver.trace_evidence(now.image());
                        let difference =
                            super::metric::compare(first.image(), now.image(), &Tolerance::exact())
                                .map_or_else(
                                    |error| error.to_string(),
                                    |difference| difference.to_string(),
                                );
                        return Err(Error::Expectation {
                            expected: format!("the window unchanged for {frames} frames"),
                            actual: format!("it changed after {frame}: {difference}"),
                        });
                    }
                    last = now;
                }
                driver.trace_evidence(last.image());
                let meta = Meta::of(&last);
                kept = Some(last);
                Ok(meta)
            })?;
        kept.ok_or_else(|| Error::Protocol {
            message: "a stability check answered no capture".into(),
        })
    }
}

/// The names of the driver's pixel commands, until their rows join the protocol's table.
mod method_name {
    const OS: &str = "os.screenshot";
    const APP: &str = "pixels.capture";
    pub(super) const CHECK: &str = "pixels.check";
    pub(super) const CAPTURE_STABLE: &str = "pixels.capture_stable";

    /// A capture from `source`. The app's own is not named by the method that takes it: a stable
    /// one is several calls, and what is kept of it is no answer of that method, so a replay
    /// that sent the method would compare two different things.
    pub(super) fn of_capture(source: super::CaptureSource) -> &'static str {
        match source {
            super::CaptureSource::Presented | super::CaptureSource::Rendered => APP,
            _ => OS,
        }
    }
}

/// What a trace records of a capture beside its evidence.
#[derive(Serialize)]
struct Meta {
    source: CaptureSource,
    backend: String,
    width: u32,
    height: u32,
    scale: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    frame: Option<u64>,
}

impl Meta {
    fn of(capture: &Capture) -> Self {
        Self {
            source: capture.source(),
            backend: capture.backend().to_owned(),
            width: capture.image().width(),
            height: capture.image().height(),
            scale: capture.scale(),
            frame: capture.frame_id(),
        }
    }
}

pub(super) fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// One capture of window `id` from `source`.
pub(crate) fn capture(driver: &mut Driver, id: WindowId, source: CaptureSource) -> Result<Capture> {
    let params = ScreenshotParams::new(id);
    match source {
        CaptureSource::Presented => driver
            .agent::<method::WindowScreenshot>(params, Duration::ZERO)
            .and_then(by_the_app),
        CaptureSource::Rendered => driver
            .agent::<method::WindowRenderedScreenshot>(params, Duration::ZERO)
            .and_then(by_the_app),
        _ => {
            let no_lane = || Error::not_supported("os_capture", "the session has no OS lane");
            let backend = driver.lane().ok_or_else(no_lane)?.name().to_owned();
            let (image, scale) = driver.window(id).on_lane(no_lane, |lane, placement| {
                Ok((lane.capture_window(placement)?, placement.scale))
            })?;
            Ok(Capture::new(image, CaptureSource::Os, backend, scale))
        }
    }
}

/// The capture the app answered with.
fn by_the_app(shot: Screenshot) -> Result<Capture> {
    // The source is the one the app names: `rendered` where it could not read what it presented.
    let (source, scale, frame) = (shot.source, shot.scale, shot.frame);
    let capture = Capture::new(Image::of_screenshot(shot)?, source, APP_BACKEND, scale);
    Ok(match frame {
        Some(frame) => capture.frame(frame),
        None => capture,
    })
}

/// A capture of window `id` once two consecutive ones are equal outside `masks`, which hide what
/// is meant to move.
pub(super) fn stable(
    driver: &mut Driver,
    id: WindowId,
    source: CaptureSource,
    timeout: Duration,
    masks: &[DeviceRect],
) -> Result<Capture> {
    let masked = |capture: &Capture| {
        let mut image = capture.image().clone();
        for mask in masks {
            image.fill(*mask, super::MASK_COLOR);
        }
        image
    };
    let deadline = driver.clock().saturating_add(timeout);
    let mut last = capture(driver, id, source)?;
    for _ in 1..MAX_STABLE_CAPTURES {
        next_frame(driver, id)?;
        let now = capture(driver, id, source)?;
        if masked(&now) == masked(&last) {
            return Ok(now);
        }
        if driver.clock() >= deadline {
            break;
        }
        last = now;
    }
    Err(Error::Timeout {
        awaited: crate::error::AwaitedCondition::Host,
        effect: None,
        message: format!(
            "the window's captures still changed after {} ms or {MAX_STABLE_CAPTURES} captures; \
             mask what moves",
            timeout.as_millis()
        ),
        retry: flui_protocol::error::Retry::Soon,
    })
}

/// Wait for window `id`'s next frame where the app serves waits; a window that presents none
/// within [`FRAME_WAIT`] has nothing newer to show.
fn next_frame(driver: &mut Driver, id: WindowId) -> Result<()> {
    if driver.serves(method::WaitUntil::NAME) {
        crate::compose::wait_until(driver, id, Condition::Frames(1), FRAME_WAIT)?;
    }
    Ok(())
}
