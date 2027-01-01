//! Goldens: a held frame drawn by the product renderer and compared exactly with its reference
//! on the one adapter the crate's `goldens.toml` names (feature `golden`, ADR-0400 §6).
//!
//! A test reaches a frame that does not move through [`Tester::settle`] or
//! [`Tester::freeze_at`], and holds it with [`StillFrame::golden`]:
//!
//! ```ignore
//! let goldens = flui::testing::golden::goldens!();
//! let mut t = Tester::mount(counter());
//! t.tap(&find::button("Increment"));
//! t.settle().golden(&goldens, "counter_one");
//! ```
//!
//! The kit sits above the engine and may not name it, so the renderer comes through
//! [`Rasterize`], declared in `flui_layer::testing`: the facade's `golden` feature hands the
//! engine's `HeadlessRenderer` to [`Goldens::new`], and a crate below the facade names
//! `flui-engine` with its `testing` feature as a dev-dependency and does the same. The run's
//! policy (`FLUI_BLESS`, `FLUI_REQUIRE_GOLDENS`, `FLUI_READBACK_DUMP_DIR`, `LP_NUM_THREADS`) is
//! [`GoldenRun`]'s, the same for every holder.
//!
//! [`StillFrame::screenshot`] draws the same frame without holding it: the picture a document or
//! a page shows, never a check.
//!
//! [`Tester::settle`]: crate::scenario::Tester::settle
//! [`Tester::freeze_at`]: crate::scenario::Tester::freeze_at
//! [`StillFrame::golden`]: crate::scenario::StillFrame::golden
//! [`StillFrame::screenshot`]: crate::scenario::StillFrame::screenshot

use std::path::{Path, PathBuf};

use flui_painting::pixels::{GoldenFrame, GoldenRun, write_png};

pub use flui_layer::testing::{RasterAdapter, Rasterize, RasterizeError};
pub use flui_painting::pixels::{GoldenError, GoldenMatch, GoldenStore, HoldFailure};

/// A crate's reference frames and the renderer that draws the frames held against them.
pub struct Goldens {
    store: PathBuf,
    renderer: Result<Box<dyn Rasterize>, String>,
    run: GoldenRun,
}

impl std::fmt::Debug for Goldens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Goldens")
            .field("store", &self.store)
            .field(
                "adapter",
                &self
                    .renderer
                    .as_ref()
                    .map(|renderer| renderer.adapter().name),
            )
            .field("run", &self.run)
            .finish()
    }
}

impl Goldens {
    /// The references in `store` (the directory of its `goldens.toml`), drawn by `renderer`; a
    /// failure's images go to `failures` unless the run names `FLUI_READBACK_DUMP_DIR`.
    #[must_use]
    pub fn new(
        store: impl Into<PathBuf>,
        failures: impl Into<PathBuf>,
        renderer: impl Rasterize + 'static,
    ) -> Self {
        Self {
            store: store.into(),
            renderer: Ok(Box::new(renderer)),
            run: GoldenRun::from_env(failures),
        }
    }

    /// The references in `store` with no renderer to draw them, for `reason` (a host without a
    /// usable GPU): every hold skips, and fails a run that requires goldens or blesses.
    #[must_use]
    pub fn without_renderer(
        store: impl Into<PathBuf>,
        failures: impl Into<PathBuf>,
        reason: impl std::fmt::Display,
    ) -> Self {
        Self {
            store: store.into(),
            renderer: Err(reason.to_string()),
            run: GoldenRun::from_env(failures),
        }
    }

    /// The renderer, `None` when there is none.
    #[must_use]
    pub fn renderer(&self) -> Option<&dyn Rasterize> {
        self.renderer.as_deref().ok()
    }

    /// The renderer the frame named `name` is drawn by, or, with none, what its hold comes to:
    /// a skip, or the failure of a run that requires goldens or blesses.
    pub(crate) fn renderer_for(
        &self,
        name: &str,
    ) -> Result<&dyn Rasterize, Result<GoldenMatch, HoldFailure>> {
        match &self.renderer {
            Ok(renderer) => Ok(renderer.as_ref()),
            Err(reason) => Err(self.run.without_renderer(&self.store, name, reason)),
        }
    }

    /// Holds `rgba`, `size` device pixels of the frame named `name` that `adapter` drew, against
    /// its reference.
    pub(crate) fn hold(
        &self,
        name: &str,
        adapter: RasterAdapter<'_>,
        size: (u32, u32),
        rgba: &[u8],
    ) -> Result<GoldenMatch, HoldFailure> {
        let fail = |error: GoldenError| HoldFailure::new(format!("{name}: {error}"));
        let frame = GoldenFrame::try_new(name, size.0, size.1, rgba).map_err(fail)?;
        let adapter = self
            .run
            .adapter(adapter.name, adapter.driver_info, adapter.backend);
        let store = self.run.store(&self.store, &adapter).map_err(fail)?;
        self.run.hold(&store, &adapter, &frame)
    }
}

/// A frame drawn by the product renderer: tightly packed RGBA8, top row first.
#[derive(Clone, PartialEq, Eq)]
pub struct Screenshot {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl std::fmt::Debug for Screenshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Screenshot")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

impl Screenshot {
    pub(crate) fn new(size: (u32, u32), rgba: Vec<u8>) -> Self {
        Self {
            width: size.0,
            height: size.1,
            rgba,
        }
    }

    /// The width in device pixels.
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// The height in device pixels.
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// The pixels: `width * height * 4` bytes of RGBA8, top row first.
    #[must_use]
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    /// Writes the frame as a lossless PNG at `path`.
    ///
    /// # Errors
    ///
    /// [`GoldenError::Write`] when the file cannot be written; [`GoldenError::FrameSize`] for a
    /// side above 4096 pixels.
    pub fn save_png(&self, path: impl AsRef<Path>) -> Result<(), GoldenError> {
        write_png(path.as_ref(), &self.rgba, self.width, self.height)
    }
}
