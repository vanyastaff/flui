//! Holds a frame the engine drew against its reference in `tests/goldens/`
//! (ADR-0400 §6). The store compares and blesses; this file is the run's
//! policy around it, read from the environment:
//!
//! - `FLUI_BLESS` set: the frame becomes the reference, on the canonical
//!   adapter only;
//! - `FLUI_REQUIRE_GOLDENS` set: a frame drawn on another adapter, or no
//!   adapter at all, fails the test instead of skipping it;
//! - `FLUI_READBACK_DUMP_DIR`: where a frame that differs writes its actual,
//!   expected and diff images, and a frame that cannot be verified its
//!   actual; `CARGO_TARGET_TMPDIR/goldens` when unset.
//!
//! The canonical adapter is lavapipe with one rasteriser thread, so a run
//! that verifies sets `LP_NUM_THREADS=1`; the thread count is part of the
//! adapter's identity.

use std::path::PathBuf;

use flui_engine::HeadlessRenderer;
use flui_painting::pixels::{AdapterIdentity, GoldenFrame, GoldenOutcome, GoldenStore};

/// The reference images and the record that names their adapter.
const STORE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/goldens");

fn is_set(variable: &str) -> bool {
    std::env::var_os(variable).is_some()
}

/// The headless renderer, or `None` (after saying why) when this host has no
/// usable GPU and the run demands neither a GPU nor verified goldens.
pub(crate) fn renderer_or_skip() -> Option<HeadlessRenderer> {
    match pollster::block_on(HeadlessRenderer::try_new()) {
        Ok(renderer) => Some(renderer),
        Err(error) => {
            assert!(
                !is_set("FLUI_REQUIRE_GPU") && !is_set("FLUI_REQUIRE_GOLDENS"),
                "the run requires goldens or a GPU, and no renderer could be made: {error}"
            );
            eprintln!("skipping: no usable GPU ({error})");
            None
        }
    }
}

/// The adapter `renderer` draws on, with the rasteriser thread count the run
/// fixed (`LP_NUM_THREADS`).
fn adapter_of(renderer: &HeadlessRenderer) -> AdapterIdentity {
    let info = renderer.adapter_info();
    let threads = std::env::var("LP_NUM_THREADS")
        .ok()
        .and_then(|value| value.parse::<u32>().ok());
    AdapterIdentity::new(&info.name, &info.driver_info, info.backend.to_str())
        .rasterizer_threads(threads)
}

fn failures_dir() -> PathBuf {
    std::env::var_os("FLUI_READBACK_DUMP_DIR").map_or_else(
        || PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("goldens"),
        PathBuf::from,
    )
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
    let frame = GoldenFrame::try_new(name, size.0, size.1, &rgba)
        .unwrap_or_else(|error| panic!("{name}: {error}"));
    let store = GoldenStore::open(STORE).unwrap_or_else(|error| panic!("{error}"));
    let run = adapter_of(renderer);
    let bless = is_set("FLUI_BLESS");
    let outcome = if bless {
        store.bless(&run, &frame)
    } else {
        store.compare(&run, &frame)
    }
    .unwrap_or_else(|error| panic!("{name}: {error}"));
    match outcome {
        GoldenOutcome::Matches { .. } | GoldenOutcome::Unchanged => {}
        GoldenOutcome::Blessed { path } => eprintln!("{name}: blessed {}", path.display()),
        GoldenOutcome::Differs(mismatch) => {
            let written = mismatch
                .write_images(&failures_dir())
                .map_or_else(|error| error.to_string(), |paths| format!("{paths:#?}"));
            panic!(
                "{mismatch}\nimages: {written}\nIf the new frame is right, bless it on the \
                 canonical adapter (docs/testing.md, \"Engine goldens\")."
            );
        }
        GoldenOutcome::CannotVerify { named, run } => {
            let written = frame
                .write_actual(&failures_dir())
                .map_or_else(|error| error.to_string(), |path| path.display().to_string());
            let report = format!(
                "{name}: drawn on an adapter other than the one tests/goldens/goldens.toml \
                 names, so it cannot be verified.\nnamed:\n{named}\nthis run:\n{run}\n\
                 candidate: {written}"
            );
            assert!(
                !bless,
                "{report}\nA bless writes nothing off the named adapter."
            );
            assert!(!is_set("FLUI_REQUIRE_GOLDENS"), "{report}");
            eprintln!("skipping: {report}");
        }
        other => panic!("{name}: an outcome this holder does not know: {other:?}"),
    }
}
