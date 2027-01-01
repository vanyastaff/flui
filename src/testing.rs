//! Deterministic application tests, available with the `testing` feature.
//!
//! Enable `flui/testing` in a consumer's development dependency. The optional
//! test driver is absent from ordinary application dependency graphs.
//!
//! [`Tester`] mounts an application as `run_app` does, on a manual
//! clock, and drives it the way the driver and an agent do (ADR-0400):
//! [`find`] builds the [`Find`]s it looks with, over the window's
//! semantics tree, an action goes through the window's own input path, a
//! read runs no frame, and [`Tester::expect`] waits while the
//! application works for a [`matcher`] to hold. [`gesture`]
//! builds multi-pointer, keyed and timed input that [`Tester::perform`] sends, and [`frame`]
//! reads the presented frame in process, through types: a render object's
//! geometry or field, the draw commands under an element, the layer outline.
//! A [`WindowSpec`] fixes the window a test mounts in, and a
//! [`fixture::Constrain`] written around a view lays it out under constraints
//! other than the window's.
//!
//! ```
//! use flui::prelude::*;
//! use flui::testing::{Tester, find, matcher::exists};
//!
//! let mut t = Tester::mount(Center::new().child(Text::new("Hello")));
//! t.expect(&find::text("Hello"), exists());
//! ```
//!
//! A test of the application itself, with its plugins, its windows and its end, attaches the same
//! tester to an `app::AppRun`.
//!
//! The `scenario` module re-exports the same items for existing imports.

pub use flui_platform::testing::{CommitBarrier, CopyHold, MemoryStorage, ReadHold, WriteHold};
pub use flui_testing::drop_ledger::{DropLedger, DropSentinel};
pub use flui_testing::fixture;
pub use flui_testing::frame;
pub use flui_testing::host::{DestructorPanicSeen, HostClock, PaintPanicSeen};
pub use flui_testing::perf::Cost;
pub use flui_testing::scenario;
pub use flui_testing::scenario::{
    ActionName, Advanced, ArgumentValue, ArgumentValues, AuditRule, Checks, CommandCall,
    Connection, DevicePixelRatio, Diagnosis, Direction, Emulated, FRAME, Find, Gesture, Headless,
    HeldPointer, InspectField, InspectHandle, InspectLevel, InspectNode, InspectReading,
    InspectValue, Locator, LogicalPoint, LogicalRect, Match, Matcher, MissingName, Motion, Node,
    Observed, Pick, Preorder, Role, ScriptedActivity, ScriptedAnswer, Settled, SettledAt,
    StateFilter, StepCapture, Target, TestError, TestPlatform, TestReport, TestWindow, Tester,
    TextMatch, Tree, TypeMode, Unobserved, VirtualClock, WindowSpec, find, gesture, matcher, tree,
};
pub use flui_testing::scenarios;

/// A whole [`Application`](crate::Application) under test (ADR-0400 §1): run as
/// `Application::run` runs it, on a platform with no display and a clock the test moves.
///
/// ```
/// use std::time::Duration;
///
/// use flui::Application;
/// use flui::prelude::*;
/// use flui::testing::app::AppRun;
/// use flui::testing::{Tester, find, matcher::exists};
///
/// let run = AppRun::start(Application::new(), Center::new().child(Text::new("Hello")));
/// let mut t = Tester::attach_any(run);
/// t.expect(&find::text("Hello"), exists());
/// // A minute of the application's clock, and next to none of the test's.
/// t.pump_for(Duration::from_mins(1));
/// t.finish();
/// ```
#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
pub mod app {
    pub use flui_app::testing::{AppRun, HeadlessHostWindow, HeadlessPlatform, HeadlessRunHandle};
}

/// Render-object tests that drive layout and queries without a widget tree,
/// for the author of a render object of their own.
/// A run's typed reads ([`RenderReads`](rendering::RenderReads)) select render objects by type,
/// and [`FrameRun::draw_list`](rendering::FrameRun::draw_list) is what a frame drew, each
/// command placed in the root. The list does not evaluate clipping, opacity or GPU pixels; it
/// tells painted content from a render object that drew nothing.
pub mod rendering {
    pub use flui_rendering::testing::{
        BoxMisprediction, BoxQueryRun, Coverage, DrawList, FrameRun, LayoutRun, Misprediction,
        Mispredictions, PaintRun, Probe, Question, RenderGeometry, RenderObjectCount, RenderReads,
        RenderTester, TreeNode, box_node, sliver_node,
    };
}

/// Goldens and screenshots of a held frame, drawn by the engine an application presents
/// through (ADR-0400 §6). Requires the `golden` feature.
///
/// A test holds a frame that does not move against its reference in the crate's
/// `tests/goldens/`, exactly and on the one adapter that directory's `goldens.toml` names:
///
/// ```no_run
/// use flui::prelude::*;
/// use flui::testing::Tester;
///
/// let goldens = flui::testing::golden::goldens!();
/// let mut t = Tester::mount(Center::new().child(Text::new("Hello")));
/// t.settle().golden(&goldens, "hello");
/// ```
///
/// `flui test --bless` takes the references that are missing or differ, and the first of a crate
/// writes that file; `flui test --goldens` fails a frame that differs or cannot be verified. The
/// frames are drawn on the adapter the file names where the machine has it, else on the one that
/// draws in software (Mesa's lavapipe, Direct3D's WARP), or the only one there is.
///
/// [`Settled::screenshot`](scenario::Settled::screenshot) draws the same frame for a page or
/// a document with [`Goldens::renderer`](golden::Goldens::renderer), and
/// [`window_renderer`](golden::window_renderer) draws every frame of a test's window. Not on
/// wasm32, where the browser's one thread cannot wait for the adapter.
#[cfg(all(feature = "golden", not(target_arch = "wasm32")))]
pub mod golden {
    use std::path::PathBuf;

    use flui_engine::HeadlessRenderer;
    use flui_engine::testing::WindowRenderers;
    use flui_testing::frame::Present;
    pub use flui_testing::golden::{
        GoldenError, GoldenStore, Goldens, Held, HoldFailure, RasterAdapter, Rasterize,
        RasterizeError, Screenshot,
    };

    /// The goldens of the crate under test: the references in its `tests/goldens/`, drawn by
    /// the engine's headless renderer, a failure's images under the test target's temporary
    /// directory.
    #[macro_export]
    #[doc(hidden)]
    macro_rules! __flui_goldens {
        () => {
            $crate::testing::golden::open(
                concat!(env!("CARGO_MANIFEST_DIR"), "/tests/goldens"),
                option_env!("CARGO_TARGET_TMPDIR"),
            )
        };
    }

    /// The goldens of the crate under test: the references in its `tests/goldens/`, drawn by
    /// the engine's headless renderer; a failure's images go under the test target's temporary
    /// directory (`CARGO_TARGET_TMPDIR`), or `FLUI_READBACK_DUMP_DIR`.
    pub use crate::__flui_goldens as goldens;

    /// The goldens in `store`, drawn by the engine's headless renderer on the adapter the store
    /// names, or with no renderer when this host has none; a failure's images go to `goldens/` under
    /// `target_tmpdir`, or under the system's temporary directory. [`goldens!`] names the
    /// crate's own.
    #[must_use]
    pub fn open(store: impl Into<PathBuf>, target_tmpdir: Option<&str>) -> Goldens {
        let failures = target_tmpdir
            .map_or_else(std::env::temp_dir, PathBuf::from)
            .join("goldens");
        let store = store.into();
        let record = GoldenStore::open(&store).ok();
        match renderer(record.as_ref().map(|record| record.adapter().name())) {
            Ok(renderer) => Goldens::new(store, failures, renderer),
            Err(error) => Goldens::without_renderer(store, failures, error),
        }
    }

    /// A renderer of a window, opened or refused.
    type Opened = Result<Box<dyn Present>, RasterizeError>;

    /// What [`TestWindow::drawn_by`](super::scenario::TestWindow::drawn_by) takes to draw a
    /// test's window by the engine: each call opens a renderer that has kept nothing, on one
    /// device, the machine's software adapter where it has one (ADR-0406 §5), and builds the
    /// pipelines its frames draw with.
    ///
    /// The window then keeps an image between its frames, and
    /// [`Tester::recompute`](super::scenario::Tester::recompute) holds it to the scene drawn
    /// whole:
    ///
    /// ```no_run
    /// use flui::prelude::*;
    /// use flui::testing::golden;
    /// use flui::testing::{TestWindow, Tester, WindowSpec};
    ///
    /// let renderer = golden::window_renderer().expect("this machine draws");
    /// let window = TestWindow::new(WindowSpec::new(160, 100)).drawn_by(renderer);
    /// let mut t = Tester::mount_in(Center::new().child(Text::new("Hello")), window);
    /// t.recompute();
    /// ```
    ///
    /// # Errors
    ///
    /// When the machine has no usable GPU adapter, a software one included.
    pub fn window_renderer() -> Result<impl Fn((u32, u32)) -> Opened + 'static, RasterizeError> {
        let renderers = pollster::block_on(async {
            match WindowRenderers::try_new_in_software().await {
                Ok(renderers) => Ok(renderers),
                Err(_) => WindowRenderers::try_new().await,
            }
        })?;
        Ok(move |size: (u32, u32)| -> Opened { Ok(Box::new(renderers.open(size)?)) })
    }

    /// The renderer on the adapter of the machine that is `named`, else on its software one,
    /// which a crate's first golden is best taken on: another machine has it too.
    fn renderer(named: Option<&str>) -> flui_engine::Result<HeadlessRenderer> {
        let is_named = |renderer: &HeadlessRenderer| {
            named.is_some_and(|named| renderer.adapter_info().name == named)
        };
        let software = pollster::block_on(HeadlessRenderer::try_new_in_software());
        if matches!(&software, Ok(software) if named.is_none() || is_named(software)) {
            return software;
        }
        // The card costs a device of its own, so it is asked for only where it may be the one.
        match (software, pollster::block_on(HeadlessRenderer::try_new())) {
            (Ok(software), Ok(card)) if !is_named(&card) => Ok(software),
            (Ok(software), Err(_)) => Ok(software),
            (_, card) => card,
        }
    }
}
