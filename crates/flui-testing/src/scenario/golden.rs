//! [`StillFrame::golden`] and [`StillFrame::screenshot`]: the held frame drawn by the product
//! renderer (ADR-0400 §6).

use std::panic::Location;

use flui_layer::{LayerTree, TrackTime};
use flui_painting::pixels::GoldenFrame;

use super::{Headless, StillFrame, Target, TestError};
use crate::golden::{GoldenMatch, Goldens, Rasterize, Screenshot};

impl<S> StillFrame<'_, Headless<S>>
where
    Headless<S>: Target,
{
    /// Holds the frame against the reference named `name` in `goldens`: exactly, on the adapter
    /// its `goldens.toml` names, once. A frame drawn on another adapter, or with no renderer,
    /// is not verified: the test goes on and says so on its standard error, and fails instead
    /// when the frame does not look like its reference and the record has a `[likeness]` table
    /// (ADR-0598), or when the run requires goldens (`FLUI_REQUIRE_GOLDENS`). `FLUI_BLESS` writes the frame as
    /// the reference, on the named adapter only.
    ///
    /// # Panics
    ///
    /// As [`Self::try_golden`] fails, with the actual, expected and diff images written and the
    /// step's capture named, as every verb of the tester raises.
    #[track_caller]
    pub fn golden(&mut self, goldens: &Goldens, name: &str) -> GoldenMatch {
        let result = self.hold(goldens, name, Location::caller());
        let golden_match = self.held_mut().raised(result);
        // A frame the run did not verify, or wrote, is said where the test's output is read.
        match &golden_match {
            GoldenMatch::Skipped(report) => eprintln!("golden not verified: {report}"),
            GoldenMatch::Alike(report) => eprintln!("{report}"),
            GoldenMatch::Blessed(path) => eprintln!("{name}: blessed {}", path.display()),
            _ => {}
        }
        golden_match
    }

    /// [`Self::golden`], returning its failure.
    ///
    /// # Errors
    ///
    /// [`TestError::Golden`] when the name is not 1 to 96 bytes of `[a-z0-9_]`, the window has
    /// presented no frame, the frame differs from its reference, or on another adapter does not look
    /// like it as the record's `[likeness]` asks, it cannot be drawn, or the run
    /// cannot verify it and requires goldens or blesses. The name and the frame are checked
    /// before the renderer is, so a host without a GPU refuses what one with a GPU refuses.
    #[track_caller]
    pub fn try_golden(&mut self, goldens: &Goldens, name: &str) -> Result<GoldenMatch, TestError> {
        self.hold(goldens, name, Location::caller())
    }

    fn hold(
        &mut self,
        goldens: &Goldens,
        name: &str,
        caller: &'static Location<'static>,
    ) -> Result<GoldenMatch, TestError> {
        // The step begins before the frame is drawn, so a renderer that panics poisons the
        // tester as any verb's does.
        let (step, _running) = self.held_mut().begin("golden", caller);
        let outcome = self.drawn_and_held(goldens, name);
        let tester = self.held_mut();
        match outcome {
            Ok(golden_match) => Ok(tester.returned(&step, golden_match)),
            Err(reason) => Err(TestError::Golden {
                reason,
                diagnosis: Box::new(tester.diagnosis(&step, Vec::new(), Vec::new())),
            }),
        }
    }

    fn drawn_and_held(&self, goldens: &Goldens, name: &str) -> Result<GoldenMatch, String> {
        GoldenFrame::check_name(name).map_err(|error| error.to_string())?;
        let (tree, size, at) = self
            .held_frame()
            .map_err(|reason| format!("{name}: {reason}"))?;
        let renderer = match goldens.renderer_for(name) {
            Ok(renderer) => renderer,
            Err(golden_match) => return golden_match.map_err(|failure| failure.to_string()),
        };
        let rgba = renderer
            .rasterize(tree, size, at)
            .map_err(|error| format!("{name}: the frame does not draw: {error}"))?;
        goldens
            .hold(name, renderer.adapter(), size, &rgba)
            .map_err(|failure| failure.to_string())
    }

    /// The frame drawn by `renderer`, at the size in device pixels of the surface it was
    /// presented into: a picture for a document or a page, compared with nothing.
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
        let (tree, size, at) = self.held_frame()?;
        let rgba = renderer
            .rasterize(tree, size, at)
            .map_err(|error| error.to_string())?;
        Ok(Screenshot::new(size, rgba))
    }

    /// The layer tree the window presented last, the size in device pixels of the surface it was
    /// presented into, which its device-pixel-ratio layer was painted for, and the time the
    /// raster side draws its tracks at now.
    fn held_frame(&self) -> Result<(&LayerTree, (u32, u32), TrackTime), String> {
        let host = self
            .held()
            .connection()
            .host()
            .ok_or("the test has ended and its window is closed")?;
        let sink = host.sink();
        let tree = sink
            .layer_tree()
            .ok_or("the window has presented no frame")?;
        let at = host.shown_at().unwrap_or(TrackTime::REST);
        Ok((tree, sink.device_size(), at))
    }
}
