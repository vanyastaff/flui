//! [`Settled::golden`] and [`Settled::screenshot`]: the held frame drawn by the product renderer
//! (ADR-0400 §6).

use super::{Headless, Settled, Target};
use crate::golden::{Goldens, Held, HoldFailure, Rasterize, Screenshot};

impl<S> Settled<'_, Headless<S>>
where
    Headless<S>: Target,
{
    /// Holds the frame against the reference named `name` in `goldens`: exactly, on the adapter
    /// its `goldens.toml` names, once. A frame drawn on another adapter, or with no renderer,
    /// skips unless the run requires goldens (`FLUI_REQUIRE_GOLDENS`); `FLUI_BLESS` writes the
    /// frame as the reference instead, on the named adapter only.
    ///
    /// # Panics
    ///
    /// As [`Self::try_golden`] fails, with the actual, expected and diff images written.
    #[track_caller]
    pub fn golden(&mut self, goldens: &Goldens, name: &str) -> Held {
        let held = self
            .try_golden(goldens, name)
            .unwrap_or_else(|failure| panic!("{failure}"));
        // A frame the run did not verify, or wrote, is said where the test's output is read.
        match &held {
            Held::Skipped(report) => eprintln!("golden not verified: {report}"),
            Held::Blessed(path) => eprintln!("{name}: blessed {}", path.display()),
            _ => {}
        }
        held
    }

    /// [`Self::golden`], returning its failure.
    ///
    /// # Errors
    ///
    /// When the frame differs from its reference, cannot be drawn, or cannot be verified in a
    /// run that requires goldens or blesses, and when the name is not 1 to 96 bytes of
    /// `[a-z0-9_]`.
    pub fn try_golden(&mut self, goldens: &Goldens, name: &str) -> Result<Held, HoldFailure> {
        let renderer = match goldens.renderer_for(name) {
            Ok(renderer) => renderer,
            Err(held) => return held,
        };
        let shot = self
            .draw(renderer)
            .map_err(|reason| HoldFailure::new(format!("{name}: {reason}")))?;
        goldens.hold(
            name,
            renderer.adapter(),
            (shot.width(), shot.height()),
            shot.rgba(),
        )
    }

    /// The frame drawn by `renderer`, at the window's size in device pixels: a picture for a
    /// document or a page, compared with nothing.
    ///
    /// # Panics
    ///
    /// As [`Self::try_screenshot`] fails.
    #[track_caller]
    #[must_use]
    pub fn screenshot(&self, renderer: &dyn Rasterize) -> Screenshot {
        self.try_screenshot(renderer)
            .unwrap_or_else(|reason| panic!("the frame does not draw: {reason}"))
    }

    /// [`Self::screenshot`], returning why the frame was not drawn.
    ///
    /// # Errors
    ///
    /// When the window has presented no frame, the test has ended, or the renderer refuses the
    /// size or fails to draw.
    pub fn try_screenshot(&self, renderer: &dyn Rasterize) -> Result<Screenshot, String> {
        self.draw(renderer)
    }

    fn draw(&self, renderer: &dyn Rasterize) -> Result<Screenshot, String> {
        let host = self
            .held()
            .connection()
            .host()
            .ok_or("the test has ended and its window is closed")?;
        let tree = host
            .sink()
            .layer_tree()
            .ok_or("the window has presented no frame")?;
        let device = host.window().physical_size_i32();
        let size = (
            u32::try_from(device.width).map_err(|_| "the window has a negative width")?,
            u32::try_from(device.height).map_err(|_| "the window has a negative height")?,
        );
        let rgba = renderer
            .rasterize(tree, size)
            .map_err(|error| error.to_string())?;
        Ok(Screenshot::new(size, rgba))
    }
}
