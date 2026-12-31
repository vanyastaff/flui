//! A context's frames the device refused (ADR-0460 §2): each frame path
//! returns `Error::Gpu`, the painter and the slot's external textures are let
//! go, and a frame out of memory gives back what `Critical` pressure does,
//! on every exit, a panic of the cleanup included.

use std::sync::Arc;

use flui_foundation::{
    GpuFault,
    panic::{FirstPanic, discard_payload},
};
use flui_layer::{DamageRegion, FullReason, Scene, TextureRegistry, TextureUpdates};
use flui_painting::paint::Image;

use super::GpuContext;
use super::tests::{
    configures_refused, frame_after, noop_context_with_a_scripted_window, square_and_glyph,
    texture_scene, window_frame,
};
use crate::error::Error;
use crate::executor::{PresentOutcome, RasterBackend, SlotId};
use crate::testing::{RefusedCalls, ScriptedAcquire};

pub(super) fn fault_of<T: std::fmt::Debug>(answered: &crate::error::Result<T>) -> Option<GpuFault> {
    match answered {
        Err(Error::Gpu { fault, .. }) => Some(*fault),
        _ => None,
    }
}

/// Which of a context's frame paths a row drives.
#[derive(Clone, Copy, Debug)]
pub(super) enum Path {
    Window,
    Offscreen,
}

/// A no-op context with a window slot and an offscreen slot of 32 by 32,
/// each of which drew one frame of one external texture: the painter is
/// back and the presentation blitter is in place.
pub(super) struct Rig {
    pub(super) context: GpuContext,
    pub(super) window: SlotId,
    pub(super) offscreen: SlotId,
    refused: RefusedCalls,
    textures: TextureRegistry,
    texture: flui_layer::TextureRegistration,
    pub(super) scene: Scene,
    frame: flui_foundation::FrameStamp,
}

impl Rig {
    pub(super) fn new() -> Self {
        let (mut context, window, _shown, refused) =
            noop_context_with_a_scripted_window(ScriptedAcquire::Success);
        // The window's id is a fresh mint's first.
        let offscreen = SlotId::new_gen(
            window.index() + 1,
            flui_foundation::generation::Generation::FIRST,
        );
        context
            .attach_offscreen(offscreen, (32, 32), wgpu::TextureFormat::Rgba8Unorm)
            .expect("the slot attaches");
        let textures = TextureRegistry::new(Arc::new(|| {}));
        let texture = textures.register().expect("an id is left");
        let scene = texture_scene(texture.id(), 8.0);
        let mut rig = Self {
            context,
            window,
            offscreen,
            refused,
            textures,
            texture,
            scene,
            frame: super::tests::drawn_frame(),
        };
        for path in [Path::Window, Path::Offscreen] {
            rig.submit_image(10);
            rig.frame(path).expect("a clean frame");
        }
        assert!(
            rig.context.kept_recordings().is_some(),
            "the painter is back"
        );
        assert!(rig.context.blit.is_some(), "the window drew through it");
        assert_eq!(rig.device_refusals(), 0, "the clean frames refuse nothing");
        rig
    }

    pub(super) fn slot(&self, path: Path) -> SlotId {
        match path {
            Path::Window => self.window,
            Path::Offscreen => self.offscreen,
        }
    }

    /// Gives both slots a new image of the texture, waiting for the device.
    pub(super) fn submit_image(&mut self, shade: u8) {
        self.texture
            .submit_frame(Image::from_rgba8(2, 2, [shade, 0, 0, 255].repeat(4)));
        let updates: TextureUpdates = self.textures.take_updates();
        for slot in [self.window, self.offscreen] {
            let given = TextureUpdates::from_frames(updates.frames.clone());
            self.context
                .apply_slot_textures(slot, given)
                .expect("the update applies");
        }
    }

    pub(super) fn frame(&mut self, path: Path) -> crate::error::Result<PresentOutcome> {
        self.reported_frame(path).0
    }

    /// A frame on `path`: what it answered, and the counters it left for the
    /// executor.
    pub(super) fn reported_frame(
        &mut self,
        path: Path,
    ) -> (
        crate::error::Result<PresentOutcome>,
        Option<crate::frame::protocol::RasterCounters>,
    ) {
        self.damaged_frame(path, DamageRegion::Full(FullReason::FirstFrame))
    }

    /// A frame on `path` that owes `damage`: what it answered, and the
    /// counters it left for the executor.
    pub(super) fn damaged_frame(
        &mut self,
        path: Path,
        damage: DamageRegion,
    ) -> (
        crate::error::Result<PresentOutcome>,
        Option<crate::frame::protocol::RasterCounters>,
    ) {
        self.frame = frame_after(self.frame);
        let slot = self.slot(path);
        let answered = self.context.render(
            slot,
            self.frame,
            &self.scene,
            damage,
            flui_layer::TrackTime::REST,
        );
        (answered, self.context.take_last_counters(slot))
    }

    /// A frame of the window whose scene says nothing changed: its region
    /// passes and how many entries it left out, or `None` when none was drawn.
    pub(super) fn unchanged_window_frame(&mut self) -> Option<(u64, u64)> {
        let (answered, counters) = self.damaged_frame(Path::Window, DamageRegion::Unchanged);
        let answered = answered.expect("the frame is answered");
        if answered == PresentOutcome::NoDamage {
            return None;
        }
        assert_eq!(answered, PresentOutcome::Presented);
        let counters = counters.expect("a shown frame counts");
        Some((counters.region_passes, counters.chunks_left_out))
    }

    /// Whether the slot's textures are on the device, so its next frame
    /// writes no image.
    pub(super) fn textures_on_device(&self, path: Path) -> bool {
        let kept = self
            .context
            .slots
            .get(self.slot(path))
            .and_then(|record| record.textures.as_ref())
            .expect("the slot keeps its textures");
        !kept.has_pending_writes(&self.context.domain)
    }

    /// The refusals wgpu logged that were not the no-op surface's
    /// configures.
    fn device_refusals(&self) -> usize {
        self.refused
            .take()
            .into_iter()
            .filter(|refusal| !refusal.contains("In Surface::configure"))
            .count()
    }

    /// Runs a frame on `path` that unwinds, and answers its panic's text.
    pub(super) fn unwound_frame(&mut self, path: Path) -> String {
        let mut unwound = FirstPanic::new();
        let returned = unwound.contain(|| self.frame(path));
        assert!(returned.is_none(), "the frame unwound: {returned:?}");
        let caught = unwound.into_caught().expect("the panic is held");
        let text = caught.text().unwrap_or_default().to_owned();
        discard_payload(caught.into_payload());
        text
    }
}

/// An upload wgpu refuses fails its frame with the refusal: a slot's
/// uploads run under an error window of their own, before the frame
/// protocol opens the frame's, on either kind of slot. The slot's textures
/// leave the device and the next frame uploads them again.
///
/// Red-check: put `prepare_textures` ahead of the window `open` in
/// `GpuContext::prepare_frame` and both rows present.
/// ```diff
/// src/gpu_context/refusal.rs
/// -        let window = self.domain.frame_errors().open();
/// +        let early = self.prepare_textures(slot, size);
/// +        let window = self.domain.frame_errors().open();
/// @@
/// -            let wrote = self.prepare_textures(slot, size);
/// +            let wrote = early;
/// ```
#[test]
fn an_upload_the_device_refuses_fails_its_frame_on_each_path() {
    let mut rig = Rig::new();
    for path in [Path::Window, Path::Offscreen] {
        rig.submit_image(20);
        rig.context.fault_next_upload(GpuFault::Validation);
        let answered = rig.frame(path);
        assert_eq!(
            fault_of(&answered),
            Some(GpuFault::Validation),
            "{path:?}: {answered:?}"
        );
        assert!(
            rig.device_refusals() > 0,
            "{path:?}: wgpu refused the upload"
        );
        assert!(!rig.textures_on_device(path), "{path:?}: the textures left");
        assert_eq!(rig.context.kept_recordings(), None, "{path:?}: let go");

        let answered = rig.frame(path);
        assert!(
            matches!(answered, Ok(PresentOutcome::Presented)),
            "{path:?}: the next frame draws: {answered:?}"
        );
        assert!(rig.textures_on_device(path), "{path:?}: uploaded again");
        assert_eq!(rig.device_refusals(), 0, "{path:?}");
    }
}

/// A painter built for a frame (its atlas and pipelines) can be refused as
/// an upload can: a window frame's setup runs under the same error window
/// as its uploads, so the frame fails with the refusal before it draws.
///
/// Red-check: divert the painter setup's errors out of the window of
/// `GpuContext::prepare_frame`, as a setup taken outside it would raise them, and
/// the frame presents.
/// ```diff
/// src/gpu_context/refusal.rs
/// -                let painter = this.take_painter(format, size);
/// +                let errors = std::sync::Arc::clone(this.domain.frame_errors());
/// +                let diverted = errors.divert();
/// +                let painter = this.take_painter(format, size);
/// +                let _ = diverted.close();
/// ```
#[test]
fn a_painter_setup_the_device_refuses_fails_the_window_frame() {
    let mut rig = Rig::new();
    rig.context.fault_next_frame(GpuFault::Validation);
    let answered = rig.frame(Path::Window);
    assert_eq!(fault_of(&answered), Some(GpuFault::Validation));
    assert_eq!(rig.context.kept_recordings(), None, "the painter is let go");

    rig.context.refuse_in_next_setup();
    let answered = rig.frame(Path::Window);
    assert_eq!(
        fault_of(&answered),
        Some(GpuFault::Validation),
        "{answered:?}"
    );
    assert_eq!(rig.device_refusals(), 1, "the setup's refusal");
    assert_eq!(rig.context.kept_recordings(), None, "the painter is let go");

    let answered = rig.frame(Path::Window);
    assert!(
        matches!(answered, Ok(PresentOutcome::Presented)),
        "{answered:?}"
    );
}

/// An upload out of memory fails a window frame before it draws, and it is
/// not shown; the next frame presents.
#[test]
fn an_upload_that_runs_out_of_memory_settles_as_out_of_memory() {
    let mut rig = Rig::new();
    rig.submit_image(20);
    rig.context.fault_next_upload(GpuFault::OutOfMemory);
    let answered = rig.frame(Path::Window);
    assert_eq!(
        fault_of(&answered),
        Some(GpuFault::OutOfMemory),
        "{answered:?}"
    );
    assert!(!rig.textures_on_device(Path::Window), "the textures left");
    let answered = rig.frame(Path::Window);
    assert!(
        matches!(answered, Ok(PresentOutcome::Presented)),
        "{answered:?}"
    );
}

/// A `KTX2` image decoded for its upload (the no-op device has no block
/// compression) is uploaded while the frame records, on the frame's thread
/// inside its error window, so an error its allocation raises fails the
/// frame on each path. The painter goes with its texture cache, and the
/// next frame uploads the image again and presents.
///
/// The fault is raised inside `TextureCache::upload_ktx2_texture`: an upload
/// made off the frame's thread, or outside its window, would leave the window
/// without it and both rows would present.
#[test]
fn a_decoded_ktx2_upload_the_device_refuses_fails_its_frame_on_each_path() {
    use flui_painting::paint::Ktx2Format;

    use crate::tests::support::{BC1_BLACK, two_level_ktx2};

    let mut rig = Rig::new();
    for path in [Path::Window, Path::Offscreen] {
        // A new image, so the frame uploads it rather than finding it cached.
        let image = two_level_ktx2(Ktx2Format::Bc1RgbUnorm, &BC1_BLACK);
        let mut canvas = flui_painting::Canvas::new();
        canvas.draw_image(
            image,
            flui_foundation::geometry::Rect::from_xywh(0.0, 0.0, 8.0, 8.0),
            None,
        );
        let mut builder = flui_layer::SceneBuilder::new();
        builder.add_picture(canvas.finish());
        rig.scene = builder.build();
        let errors = Arc::clone(rig.context.domain.frame_errors());
        rig.context
            .painter
            .as_mut()
            .expect("the painter is kept between frames")
            .texture_cache_mut()
            .fault_next_decoded_upload(errors, GpuFault::Validation);

        let answered = rig.frame(path);
        assert_eq!(
            fault_of(&answered),
            Some(GpuFault::Validation),
            "{path:?}: {answered:?}"
        );
        assert_eq!(rig.context.kept_recordings(), None, "{path:?}: let go");

        let answered = rig.frame(path);
        assert!(
            matches!(answered, Ok(PresentOutcome::Presented)),
            "{path:?}: the next frame draws: {answered:?}"
        );
        assert_eq!(rig.device_refusals(), 0, "{path:?}");
    }
}

/// A presentation pipeline the device refused is drawn with by no later frame: the frame that
/// built it fails with the fault, whether it returns it or unwinds after it, the blitter that
/// holds the pipeline goes with the frame, and the device's table keeps no such pipeline. The
/// next frame builds it again.
///
/// Red-check: leave the blitter in place in `GpuContext::after_fault` and the next frame builds
/// nothing; keep a build that raised an error in `BuiltOnce::get_or_build` and it does the same.
/// ```diff
/// src/gpu_context/refusal.rs
/// -        self.blit = None;
/// ```
/// ```diff
/// src/device/built_once.rs
/// -        if frame_errors::raised_on_this_thread() == raised {
/// +        if true {
/// ```
#[test]
fn a_presentation_pipeline_the_device_refused_does_not_outlive_its_frame() {
    const BLIT: &str = "Intermediate Blit Pipeline";
    let mut rig = Rig::new();
    // No worker builds the pipeline before the frame does.
    rig.context.refuse_warmup_threads();
    rig.context.warmup = None;
    rig.context.blit = None;
    let table = rig.context.domain.pipeline_table().clone();
    table.forget();
    table.watch.refuse(BLIT);
    let answered = rig.frame(Path::Window);
    assert_eq!(fault_of(&answered), Some(GpuFault::Validation));
    assert!(rig.context.blit.is_none());

    let built = || {
        let begun = table.watch.begun();
        begun.iter().filter(|label| *label == BLIT).count()
    };
    let before = built();
    rig.frame(Path::Window).expect("the window draws again");
    assert_eq!(built(), before + 1);

    rig.context.fault_next_frame(GpuFault::Validation);
    rig.context.panic_in_next_frame();
    let _text = rig.unwound_frame(Path::Window);
    assert_eq!(rig.context.take_unwound_fault(), Some(GpuFault::Validation));
    assert!(rig.context.blit.is_none(), "nor one that unwound");
}

/// A frame another fault failed takes no pipeline from the device's table: what was built stays,
/// out of memory or not, and the next frame waits for none.
///
/// Red-check: forget the table in `GpuContext::after_fault` for every device and the frame
/// builds its pipelines again.
/// ```diff
/// src/gpu_context/refusal.rs
/// -        if self.domain.uses_error_scopes() {
/// +        if true {
/// ```
#[test]
fn a_fault_of_a_native_frame_leaves_the_built_pipelines() {
    let mut rig = Rig::new();
    rig.context.finish_warmup();
    for fault in [GpuFault::Validation, GpuFault::OutOfMemory] {
        let built = rig.context.builds().pipelines;
        rig.context.fault_next_frame(fault);
        let answered = rig.frame(Path::Offscreen);
        assert_eq!(fault_of(&answered), Some(fault));
        for path in [Path::Window, Path::Offscreen] {
            rig.frame(path).expect("the next frame draws");
        }
        assert_eq!(rig.context.builds().pipelines, built, "{fault:?}");
    }
}

/// A frame the device refused keeps its fault when its cleanup panics: the
/// frame unwinds with the cleanup's panic, and the fault, read before it,
/// stays for the executor, whose verdict it decides. Where the frame itself
/// panicked first, that panic is the one resumed.
///
/// Red-check: resume `caught` in place of `GpuContext::resume_refused` in
/// `draw_once` and the rows whose frame returned its fault take none.
/// ```diff
/// src/gpu_context/draw.rs
/// -            self.resume_refused(caught, fault);
/// +            caught.resume();
/// ```
#[test]
fn a_fault_read_before_a_panic_in_its_cleanup_is_kept() {
    const CLEANUP: &str = "injected panic dropping a torn painter";
    const FRAME: &str = "injected panic between a slot's encoding and its submission";
    let mut rig = Rig::new();
    for (path, frame_panics, first) in [
        (Path::Window, false, CLEANUP),
        (Path::Offscreen, false, CLEANUP),
        (Path::Window, true, FRAME),
        (Path::Offscreen, true, FRAME),
    ] {
        rig.context.fault_next_frame(GpuFault::Validation);
        if frame_panics {
            rig.context.panic_in_next_frame();
        }
        rig.context.panic_in_next_cleanup();
        let text = rig.unwound_frame(path);
        assert_eq!(text, first, "{path:?}");
        assert_eq!(
            rig.context.take_unwound_fault(),
            Some(GpuFault::Validation),
            "{path:?}: the fault is kept"
        );
        assert!(!rig.textures_on_device(path), "{path:?}: the textures left");
        rig.frame(path).expect("the next frame draws");
    }
}

/// An upload that panics after the device refused it still lets the slot's
/// textures go, and its fault stays for the executor, on each path.
///
/// Red-check: drop `after_unwound_fault` from the unwound branch of
/// `GpuContext::prepare_frame` and the textures of both paths stay on the
/// device.
/// ```diff
/// src/gpu_context/refusal.rs
///              window.close_unwound();
/// -            self.after_unwound_fault(slot, &mut caught);
/// ```
#[test]
fn an_upload_that_panics_after_its_refusal_lets_the_textures_go() {
    let mut rig = Rig::new();
    for path in [Path::Window, Path::Offscreen] {
        rig.submit_image(30);
        rig.context.fault_next_upload(GpuFault::Validation);
        rig.context.panic_after_next_uploads();
        let text = rig.unwound_frame(path);
        assert_eq!(text, "injected panic after a slot's uploads", "{path:?}");
        assert_eq!(
            rig.context.take_unwound_fault(),
            Some(GpuFault::Validation),
            "{path:?}: the fault is kept"
        );
        assert!(!rig.textures_on_device(path), "{path:?}: the textures left");
        let _logged = rig.device_refusals();
        rig.frame(path).expect("the next frame draws");
    }
}

/// A window frame whose window caught a fault is neither presented nor
/// committed: the painter is let go, and the next frame, though its scene
/// is unchanged, repaints the whole window with a new painter.
///
/// Red-check: put the painter back after `Error::Gpu` in
/// `GpuContext::draw_once` and it keeps its recordings; announce the present of a
/// frame that failed in `WindowSlot::draw_lent` and the window shows it.
/// ```diff
/// src/gpu_context/draw.rs
/// -            self.reset_faulted_painter(slot, painter, &mut caught, fault);
/// +            self.painter = Some(painter);
/// ```
/// ```diff
/// src/surface/slot/draw.rs
///                  clock: &mut *draw.clock,
///              },
/// -        )?;
/// +        )
/// +        .inspect_err(|_| {
/// +            self.target
/// +                .pre_present_notify(frame, swap_chain_statistics(held.surface(), 0));
/// +        })?;
/// ```
#[test]
fn a_faulted_window_frame_is_neither_presented_nor_committed() {
    let (mut context, slot, shown, refused) =
        noop_context_with_a_scripted_window(ScriptedAcquire::Success);
    let scene = square_and_glyph();
    let first = super::tests::drawn_frame();
    let (answered, _) = window_frame(
        &mut context,
        slot,
        first,
        &scene,
        DamageRegion::Full(FullReason::FirstFrame),
    );
    assert!(
        matches!(answered, Ok(PresentOutcome::Presented)),
        "{answered:?}"
    );
    assert!(context.kept_recordings().is_some());

    context.fault_next_frame(GpuFault::Validation);
    let second = frame_after(first);
    let (answered, counters) = window_frame(
        &mut context,
        slot,
        second,
        &scene,
        DamageRegion::Full(FullReason::FirstFrame),
    );
    assert_eq!(
        fault_of(&answered),
        Some(GpuFault::Validation),
        "{answered:?}"
    );
    assert_eq!(shown.announced_presents(), [Some(first)], "not presented");
    assert_eq!(counters, None, "a faulted frame reports nothing");
    assert_eq!(context.kept_recordings(), None, "the painter is let go");

    // The scene is unchanged: only the debt the faulted frame gave back
    // makes this frame draw.
    let third = frame_after(second);
    let (answered, counters) =
        window_frame(&mut context, slot, third, &scene, DamageRegion::Unchanged);
    assert!(
        matches!(answered, Ok(PresentOutcome::Presented)),
        "the frame after the fault repaints: {answered:?}"
    );
    assert_eq!(shown.announced_presents(), [Some(first), Some(third)]);
    assert_eq!(
        counters.map(|counters| counters.region_passes),
        Some(0),
        "in full"
    );
    // The frame that failed had an image of the window's and did not present it.
    assert_eq!(configures_refused(&refused), 1);
}

/// The kit's `RefusedCalls` reads the log the domain's handler keeps and
/// installs no handler of its own, so with it in place a refused call is
/// both in its log and in the window open on the thread.
///
/// Red-check: have `RefusedCalls::of` install its own handler through
/// `on_uncaptured_error` and the window keeps no fault.
/// ```diff
/// src/testing/windows.rs
/// -        let _earlier = errors.take_log();
/// +        domain.device().on_uncaptured_error(Arc::new(|_: wgpu::Error| {}));
/// +        let _earlier = errors.take_log();
/// ```
#[test]
fn refused_calls_read_the_window_log_and_keep_the_frame_errors_writer() {
    let (context, _slot, _shown, refused) =
        noop_context_with_a_scripted_window(ScriptedAcquire::Success);
    let _ = refused.take();
    let errors = context.domain.frame_errors();
    let window = errors.open();
    crate::tests::support::refused_allocation(context.domain.device());
    let kept = window.close();
    assert_eq!(
        kept.map(|captured| captured.fault),
        Some(GpuFault::Validation)
    );
    assert_eq!(refused.take().len(), 1, "the log has the refusal");
}

/// A headless capture's frame, which runs through the context's offscreen
/// path, returns the device's refusal as `Error::Gpu`.
#[test]
fn a_headless_capture_returns_the_frames_gpu_fault() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    renderer.context().fault_next_frame(GpuFault::Internal);
    let answered = renderer.render_scene(&square_and_glyph(), (32, 32));
    assert_eq!(fault_of(&answered), Some(GpuFault::Internal));
    renderer
        .render_scene(&square_and_glyph(), (32, 32))
        .expect("the next capture draws");
}

/// With browser-WebGPU error scopes forced on a native context, a clean frame
/// defers its three scope futures and retires as `CleanPresented` without
/// waking; a late fault on a settled frame resets the painter, drops the
/// slot's retained target, marks full-surface damage debt, and
/// detaching the slot drops any pending scope answers without waking
/// (ADR-0460 §1, §3).
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn deferred_error_scopes_deliver_late_fault_and_reset_retained_damage() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::executor::{ScopeEvent, SlotFrameWaker};

    let mut rig = Rig::new();
    let slot = rig.window;
    let wakes = Arc::new(AtomicUsize::new(0));
    let woken = Arc::clone(&wakes);
    rig.context.set_slot_waker(
        slot,
        SlotFrameWaker::new(Arc::new(move || {
            woken.fetch_add(1, Ordering::SeqCst);
        })),
    );
    rig.context.force_error_scopes(true);

    assert_eq!(
        rig.frame(Path::Window)
            .expect("clean scoped frame presents optimistically"),
        PresentOutcome::Presented
    );
    assert!(
        rig.context.has_pending_frame_errors(slot),
        "scope futures stay pending until driven"
    );
    rig.context.resolve_deferred_error_scopes();
    assert_eq!(wakes.load(Ordering::SeqCst), 0, "clean scopes do not wake");
    assert_eq!(
        rig.context.poll_scope_event(slot),
        Some(ScopeEvent::CleanPresented)
    );
    assert!(!rig.context.has_pending_frame_errors(slot));

    // A late fault on the slot resets the shared painter, drops the slot's
    // retained image, and marks full-surface damage owed for the next draw.
    assert!(
        rig.context.painter.is_some(),
        "warm painter is checked back in"
    );
    rig.context.apply_late_fault(slot, GpuFault::OutOfMemory);
    assert!(
        rig.context.painter.is_none(),
        "late fault lets the shared painter go"
    );
    assert_eq!(
        rig.frame(Path::Window)
            .expect("recovery frame redraws after late fault"),
        PresentOutcome::Presented
    );
    // Detaching the slot closes its pending scope answers so driving the
    // deferred futures afterward neither wakes nor queues events.
    assert!(rig.context.has_pending_frame_errors(slot));
    assert!(rig.context.detach(slot));
    rig.context.resolve_deferred_error_scopes();
    assert_eq!(wakes.load(Ordering::SeqCst), 0);
    assert_eq!(rig.context.poll_scope_event(slot), None);
}

/// A browser says after the frame that it refused something, and not what: any object of the
/// device may be it. So nothing built stays, and the window is ordered its pipelines anew.
///
/// Red-check: leave out the `forget` call or `order_again` in `GpuContext::after_fault` and
/// no pipeline is built after the fault; keep the old warm-up, whose orders were given, and the
/// same.
/// ```diff
/// src/gpu_context/refusal.rs
/// -            self.domain.pipeline_table().forget();
/// ```
/// ```diff
/// src/gpu_context/refusal.rs
/// -            self.order_again();
/// ```
/// ```diff
/// src/gpu_context/refusal.rs
/// -            self.warmup = None;
/// ```
#[test]
fn a_fault_a_browser_reports_late_has_every_pipeline_built_anew() {
    let mut rig = Rig::new();
    rig.context.finish_warmup();
    rig.context.force_error_scopes(true);
    let table = rig.context.domain.pipeline_table().clone();
    let (built, kept) = (table.watch.begun().len(), table.pipelines());
    assert!(kept > 100, "the window was ordered its key space: {kept}");

    rig.context
        .apply_late_fault(rig.window, GpuFault::Validation);
    rig.context.finish_warmup();
    let begun = table.watch.begun().len() - built;
    assert_eq!(begun, table.pipelines(), "nothing built before is left");
    assert!(begun > 100, "the window was ordered its key space: {begun}");
    let (answered, counters) = rig.reported_frame(Path::Window);
    answered.expect("the window draws");
    assert_eq!(counters.map(|counters| counters.pipeline_builds), Some(0));
}
