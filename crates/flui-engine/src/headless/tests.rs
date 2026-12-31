//! What the tests read and change of a headless renderer, and the
//! renderer's own tests.

use std::cell::RefMut;

use flui_layer::LayerTree;

use super::{Capture, HeadlessRenderer};
use crate::{
    error::{Error, Result},
    frame::protocol::RasterCounters,
    gpu_context::GpuContext,
};

impl HeadlessRenderer {
    /// A second renderer on this one's adapter, with
    /// [`wgpu::Features::DUAL_SOURCE_BLENDING`] withheld from its device even
    /// where the adapter exposes it.
    ///
    /// This is how a test reaches the folded fallback on hardware that has the
    /// feature. Every adapter this workspace's CI and dev machines run on has
    /// it (DX12 exposes it unconditionally), so without this the fallback
    /// would ship untested on every device able to exercise it, and the
    /// feathered result would have nothing to be compared against.
    ///
    /// The twin shares this renderer's adapter, and with it the `wgpu::Instance`.
    /// A twin built from an instance of its own left two instances' devices on
    /// one adapter, and tearing the pair down blocked inside the driver on a
    /// Windows host, intermittently, for the full nextest timeout
    /// (`twin_renderers_tear_down_without_blocking`).
    ///
    /// # Errors
    /// Returns [`Error`] when no GPU adapter or device is available.
    pub(crate) async fn without_dual_source_blending(&self) -> Result<Self> {
        let twin = self.context().twin(wgpu::Features::empty());
        Ok(Self::over(twin.await?))
    }

    /// Whether this renderer's device can feather a coverage-destructive
    /// blend's clip edge, the question
    /// `GpuCapabilities::supports_dual_source_blending` answers for a
    /// windowed renderer.
    #[must_use]
    pub(crate) fn supports_dual_source_blending(&self) -> bool {
        self.context()
            .features()
            .contains(wgpu::Features::DUAL_SOURCE_BLENDING)
    }

    /// The device's largest 2D texture side, the largest target it captures.
    #[must_use]
    pub(crate) fn max_texture_dimension(&self) -> u32 {
        self.context().max_texture_dimension()
    }

    /// Detaches the renderer's slot, as a closed window's is: the next
    /// capture attaches a new one.
    pub(crate) fn detach_slot(&self) {
        let mut capture = self
            .capture
            .try_borrow_mut()
            .expect("BUG: a test detaches between captures");
        let Capture {
            context,
            slot,
            hdr_slot,
            ..
        } = &mut *capture;
        if let Some(slot) = slot.take() {
            assert!(context.detach(slot), "the slot was attached");
        }
        if let Some(hdr) = hdr_slot.take() {
            assert!(context.detach(hdr), "the HDR slot was attached");
        }
        #[cfg(feature = "testing")]
        {
            capture.last_slot = None;
        }
    }

    /// The context the captures render through, outside any capture.
    pub(crate) fn context(&self) -> RefMut<'_, GpuContext> {
        RefMut::map(
            self.capture
                .try_borrow_mut()
                .expect("BUG: a test reads the context between captures"),
            |capture| &mut capture.context,
        )
    }

    /// What the last SDR capture's walk and recording did: zero before the
    /// first capture and after one that failed.
    pub(crate) fn last_counters(&self) -> RasterCounters {
        let capture = self.capture.borrow();
        capture
            .slot
            .map_or_else(Default::default, |slot| capture.context.slot_counters(slot))
    }
}

/// A capture of a size no target has is a `Result`, not a panic.
///
/// wgpu rejects a zero-byte `MAP_READ` buffer by panicking inside `wgpu-core`
/// (`BufferSize::new(..).unwrap()`), so without the guard a caller that took
/// the size from user input, a screenshot request, aborts the process.
fn zero_sized_capture_is_a_typed_error() {
    let Ok(renderer) = pollster::block_on(HeadlessRenderer::try_new()) else {
        // No adapter on this host, so no renderer to ask.
        return;
    };
    let tree = LayerTree::default();

    // `2^30` is the case that matters most: it is NOT zero, so it passes a
    // naive zero-check, and `width * 4` in `u32` wraps to exactly zero,
    // which would size the staging buffer at zero bytes and re-enter the
    // panic this guard exists to prevent.
    for size in [(0, 760), (900, 0), (0, 0), (1 << 30, 1), (65536, 65536)] {
        match renderer.render_layer_tree(&tree, size) {
            Err(Error::InvalidTargetSize { width, height }) => {
                assert_eq!((width, height), size, "the error carries the request");
            }
            other => panic!("expected InvalidTargetSize for {size:?}, got {other:?}"),
        }
    }
}

fn repeated_capture_resizes_and_recovers_after_invalid_geometry() {
    use flui_foundation::geometry::Rect;
    use flui_layer::{Layer, LayerNode, PictureLayer};
    use flui_painting::{Canvas, paint::Paint, styling::Color};

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let picture = |size: u32, invalid: bool, clipped: bool| {
        let mut canvas = Canvas::new();
        if invalid {
            // Finite but inverted: the engine refuses it as a fault of
            // the list.
            canvas.clip_rect(Rect::from_xywh(1.0, 0.0, -1.0, 1.0));
        } else if clipped {
            canvas.clip_rect(Rect::from_xywh(
                0.0,
                0.0,
                f64::from(size) / 2.0,
                f64::from(size),
            ));
        }
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, f64::from(size), f64::from(size)),
            &Paint::fill(if clipped { Color::RED } else { Color::BLUE }).with_anti_alias(false),
        );
        LayerTree::new(LayerNode::new(Layer::from(PictureLayer::new(
            canvas.finish(),
        ))))
    };
    for size in [8, 16, 4] {
        let pixels = renderer
            .render_layer_tree(&picture(size, false, true), (size, size))
            .expect("cached capture resizes its viewport and clip");
        for y in 0..size {
            for x in 0..size {
                let index = ((y * size + x) * 4) as usize;
                let expected = if x < size / 2 {
                    [255, 0, 0, 255]
                } else {
                    [255, 255, 255, 255]
                };
                assert_eq!(
                    &pixels[index..index + 4],
                    &expected,
                    "clipped capture size={size} pixel=({x},{y})"
                );
            }
        }
        let pixels = renderer
            .render_layer_tree(&picture(size, false, false), (size, size))
            .expect("the next capture has no stale clip");
        for (index, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
            assert_eq!(
                *pixel,
                [0, 0, 255, 255],
                "unclipped capture size={size} pixel=({},{})",
                index % size as usize,
                index / size as usize
            );
        }
    }
    // The inverted clip is a fault of its list, which is left out
    // (ADR-0463 §1): the capture presents without it.
    let pixels = renderer
        .render_layer_tree(&picture(8, true, false), (8, 8))
        .expect("a list with an inverted clip is left out of its capture");
    assert!(
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| *pixel == [255, 255, 255, 255]),
        "nothing of the left-out list is drawn"
    );
    let pixels = renderer
        .render_layer_tree(&picture(8, false, false), (8, 8))
        .expect("the capture after a left-out list draws");
    assert!(
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| *pixel == [0, 0, 255, 255])
    );
}

/// A capture returns once its work has retired, so one refused partway
/// leaves nothing in flight that holds the budget: the next capture of a
/// frame that does not fit is refused for good, as when nothing came
/// before it, not held back with `GpuBackpressure`.
///
/// A capture of a frame refused partway, then the whole budget reserved
/// at once.
fn a_refused_capture_returns_with_its_work_retired() {
    use flui_foundation::geometry::Rect;
    use flui_layer::{BackdropFilterLayer, Layer, PictureLayer};
    use flui_painting::paint::{BlendMode, ImageFilter, ImageSampling, ImageTransform};

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // On a target as wide as the device allows, a shifted backdrop's
    // halo takes its copy past the texture limit, after the picture
    // under it was prepared.
    let widest = renderer.max_texture_dimension();
    let span = f64::from(widest);
    let mut canvas = flui_painting::Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, span, 4.0),
        &flui_painting::paint::Paint::fill(flui_painting::styling::Color::WHITE),
    );
    let mut tree = LayerTree::new(Layer::from(PictureLayer::new(canvas.finish())));
    tree.push_child(
        tree.root(),
        Layer::from(BackdropFilterLayer::new(
            ImageFilter::Transform {
                transform: ImageTransform::try_new(1.0, 0.0, 0.0, 1.0, 0.25, 0.0)
                    .expect("a translation"),
                sampling: ImageSampling::Linear,
            },
            BlendMode::Src,
            Rect::from_xywh(0.0, 0.0, span, 4.0),
        )),
    );
    // Refused partway: its encoder is discarded unsubmitted, and the
    // frame's permits wait for the next poll.
    let outcome = renderer.render_layer_tree(&tree, (widest, 4));
    assert!(
        matches!(
            outcome,
            Err(Error::PreparedResourceLimit {
                resource: "backdrop copy dimension",
                ..
            })
        ),
        "{:?}",
        outcome.map(|bytes| bytes.len())
    );
    let domain = std::sync::Arc::clone(renderer.context().domain());
    let whole = crate::device::domain::PreparedIrLimits::default().cost;
    let reserved = domain.reserve(whole).map(drop);
    assert!(
        reserved.is_ok(),
        "the refused capture's work still holds the budget: {reserved:?}"
    );
}

/// A capture that unwinds in the middle of its frame costs the next one a
/// fresh painter over the same pipelines, not a failure: the painter is
/// taken for the frame, so the unwound frame's half-recorded state never
/// reaches the next one, and the device domain's frame scope ends with
/// the unwind.
fn an_unwound_capture_leaves_the_next_capture_drawing() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    renderer
        .render_layer_tree(&LayerTree::default(), (8, 8))
        .expect("an empty tree captures");
    let built = renderer.context().builds();
    renderer.context().panic_in_next_frame();
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _pixels = renderer.render_layer_tree(&LayerTree::default(), (8, 8));
    }));
    assert!(failed.is_err(), "the injected panic unwinds the capture");
    let pixels = renderer
        .render_layer_tree(&LayerTree::default(), (4, 4))
        .expect("the capture after an unwound one draws");
    assert!(
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| *pixel == [255, 255, 255, 255])
    );
    assert_eq!(
        renderer.context().builds().glyph_atlases,
        built.glyph_atlases + 1,
        "the unwound frame's painter is discarded and the next frame builds one"
    );
    assert_eq!(
        renderer.context().builds().pipelines,
        built.pipelines,
        "the unwound frame's pipelines are kept for the next painter"
    );
}

/// A twin from a `wgpu::Instance` of its own would leave two instances' devices
/// on one adapter, and on a Windows host tearing such a pair down blocked inside
/// the driver about once in eight, until nextest killed the test after ten
/// minutes. Twelve cycles make a regression near-certain to show there.
///
/// The instance count is the deterministic half: the hang only shows on
/// some hosts and some runs, but a twin built from a fresh instance makes
/// the pair cost two instances every time. (`wgpu::Adapter` equality cannot
/// say this: an adapter from a fresh instance compares equal.)
///
/// A twin built with `HeadlessRenderer::acquire` (a fresh instance) instead of from
/// the first renderer's adapter counts two instances.
///
/// Red-check: drop the drain after the capture in `render_content`, and the reserve
/// after a refused capture answers `Backpressure`.
/// ```diff
/// src/headless.rs
///          // reports.
/// -        let drained = drain(context.domain());
/// +        let drained: Result<()> = Ok(());
/// ```
#[test]
fn twin_renderers_tear_down_without_blocking() {
    // Also here, so the one headless GPU test carries both contracts: a
    // zero-sized or overflowing capture is a typed error, not a panic.
    zero_sized_capture_is_a_typed_error();
    an_unwound_capture_leaves_the_next_capture_drawing();
    a_refused_capture_returns_with_its_work_retired();
    repeated_capture_resizes_and_recovers_after_invalid_geometry();
    let instances = || crate::gpu_context::INSTANCES_CREATED.with(std::cell::Cell::get);
    for _ in 0..12 {
        let before = instances();
        let Some(renderer) = crate::tests::support::renderer_or_skip() else {
            return;
        };
        let twin = pollster::block_on(renderer.without_dual_source_blending())
            .expect("an adapter that answered once must answer again with fewer features");
        let created = instances() - before;
        if created != 1 {
            // Leaked, not dropped: dropping two instances' devices is the
            // teardown that blocks, and the failure should report at once.
            #[expect(
                clippy::mem_forget,
                reason = "leaked so a failing check reports before the blocking device teardown"
            )]
            std::mem::forget(twin);
            #[expect(
                clippy::mem_forget,
                reason = "leaked so a failing check reports before the blocking device teardown"
            )]
            std::mem::forget(renderer);
            panic!("a renderer and its twin must share one wgpu::Instance; created {created}");
        }
        let tree = LayerTree::default();
        for capture in [&renderer, &twin] {
            let pixels = capture
                .render_layer_tree(&tree, (8, 8))
                .expect("an empty tree captures");
            assert_eq!(pixels.len(), 8 * 8 * 4);
        }
        drop(twin);
        drop(renderer);
    }
}
