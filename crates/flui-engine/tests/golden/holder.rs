//! Holds a frame the engine drew against its reference in `tests/goldens/`
//! (ADR-0400 §6). The store compares and blesses, and
//! `flui_painting::pixels::GoldenRun` reads the run's policy from its
//! environment (`FLUI_BLESS`, `FLUI_REQUIRE_GOLDENS`,
//! `FLUI_READBACK_DUMP_DIR`, `LP_NUM_THREADS`) as every holder of goldens
//! does; a failure's images go to `CARGO_TARGET_TMPDIR/goldens` when the run
//! names no directory.
//!
//! The canonical adapter is lavapipe with one rasteriser thread, so a run
//! that verifies sets `LP_NUM_THREADS=1`; the thread count is part of the
//! adapter's identity.

use flui_engine::HeadlessRenderer;
use flui_painting::pixels::{GoldenFrame, GoldenRun, GoldenStore, Held};

/// The reference images and the record that names their adapter.
pub(crate) const STORE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/goldens");

fn run() -> GoldenRun {
    GoldenRun::from_env(concat!(env!("CARGO_TARGET_TMPDIR"), "/goldens"))
}

/// The headless renderer, or `None` (after saying why) when this host has no
/// usable GPU and the run demands neither a GPU nor verified goldens.
pub(crate) fn renderer_or_skip() -> Option<HeadlessRenderer> {
    match pollster::block_on(HeadlessRenderer::try_new()) {
        Ok(renderer) => Some(renderer),
        Err(error) => {
            assert!(
                std::env::var_os("FLUI_REQUIRE_GPU").is_none(),
                "the run requires a GPU, and no renderer could be made: {error}"
            );
            match run().without_renderer(STORE.as_ref(), "the engine's goldens", &error.to_string())
            {
                Ok(held) => eprintln!("skipping: {held:?}"),
                Err(failure) => panic!("{failure}"),
            }
            None
        }
    }
}

/// Draws `scene` at `size` and holds the frame against the reference named
/// `name`. Panics with the images written when it differs, and when the run
/// cannot verify it but requires goldens or blesses.
pub(crate) fn hold(
    renderer: &HeadlessRenderer,
    name: &str,
    size: (u32, u32),
    scene: &flui_layer::Scene,
) {
    let rgba = renderer
        .render_scene(scene, size)
        .unwrap_or_else(|error| panic!("{name}: the scene does not render: {error}"));
    hold_rgba(renderer, name, size, &rgba);
}

/// Holds already-captured tightly-packed `rgba` pixels (such as from a
/// [`ScriptedWindowSlot`](flui_engine::testing::ScriptedWindowSlot)) against
/// the reference named `name`.
pub(crate) fn hold_rgba(renderer: &HeadlessRenderer, name: &str, size: (u32, u32), rgba: &[u8]) {
    let frame = GoldenFrame::try_new(name, size.0, size.1, rgba)
        .unwrap_or_else(|error| panic!("{name}: {error}"));
    let store = GoldenStore::open(STORE).unwrap_or_else(|error| panic!("{error}"));
    let info = renderer.adapter_info();
    let run = run();
    let adapter = run.adapter(&info.name, &info.driver_info, info.backend.to_str());
    match run.hold(&store, &adapter, &frame) {
        Ok(Held::Blessed(path)) => eprintln!("{name}: blessed {}", path.display()),
        Ok(Held::Alike(report)) => eprintln!("{report}"),
        Ok(Held::Skipped(report)) => eprintln!("skipping: {report}"),
        Ok(_) => {}
        Err(failure) => panic!("{failure}"),
    }
}
