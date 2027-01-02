//! One frame of a window: what it draws, presents and reports, and what a refused or failed
//! one leaves for the next.

use flui_foundation::{
    SurfaceGeneration,
    geometry::{DeviceSize, Rect},
};
use flui_layer::{DamageRegion, Scene};

use super::{
    WindowUnderTest, configures_refused, drawn_frame, frame_after, noop_context,
    noop_context_with_a_scripted_wide_gamut_window, noop_context_with_a_scripted_window,
    noop_context_with_a_window, ran_phases, square_and_glyph, texture_scene, window_frame,
};
use crate::{
    error::Error,
    executor::{RasterBackend, RasterExecutor, SlotConfig, SlotTarget},
};

/// A window frame that fails before it records (the no-op surface never
/// hands out a texture) puts the shared painter back: the next frame, of
/// this window or any other slot, builds no glyph atlas and no pipelines.
///
/// Red-check: keep the painter only after a frame that succeeded, and the
/// second frame builds a second atlas.
/// ```diff
/// src/gpu_context/draw.rs
/// -        self.painter = Some(painter);
/// +        if drawn.is_ok() {
/// +            self.painter = Some(painter);
/// +        }
/// ```
#[test]
fn a_failed_window_frame_keeps_the_shared_caches() {
    use std::sync::Arc;

    use crate::{surface::slot::WindowSlot, testing::ScriptedAcquire};

    let (mut context, factory) = noop_context();
    let surface = factory
        .create(Arc::new(crate::testing::FakeWindow::new(7)))
        .expect("the no-op backend makes a surface for any window");
    let window =
        WindowSlot::configured_without_capabilities(surface, (32, 16), ScriptedAcquire::Timeout);
    let (_executor, sender) = RasterExecutor::new(
        crate::testing::ScriptedSlots::new(),
        std::rc::Rc::new(flui_foundation::SystemClock),
        || {},
        || {},
    );
    let slot = sender.mint_slot().expect("a slot id is left");
    context
        .insert(slot, super::super::ContextSlot::Window(Box::new(window)))
        .expect("the slot's index is free");
    let scene = square_and_glyph();
    for _ in 0..2 {
        assert!(
            context
                .render(
                    slot,
                    drawn_frame(),
                    &scene,
                    DamageRegion::Full(flui_layer::FullReason::FirstFrame),
                    flui_layer::TrackTime::REST,
                )
                .is_err(),
            "the no-op surface hands out no texture"
        );
    }
    assert_eq!(
        context.builds().glyph_atlases,
        1,
        "the failed frame left the painter for the next one"
    );
}

/// A frame the submission ledger refuses writes no texture image, on a
/// window slot as on an offscreen one: a flush of those writes would be
/// refused by the same ledger, so each refused frame of a streaming
/// texture would hold one more batch of staging memory.
///
/// Red-check: drop the `admits_frame` check from
/// `GpuContext::draw_once` and both rows count a write and a refused
/// flush on every frame.
/// ```diff
/// src/gpu_context/draw.rs
/// -        self.admit_texture_writes(slot)?;
/// ```
#[test]
fn a_frame_the_ledger_refuses_writes_no_texture_image() {
    use std::sync::Arc;

    use flui_layer::TextureRegistry;
    use flui_painting::paint::Image;

    use crate::executor::RasterBackend;
    use crate::{surface::slot::WindowSlot, testing::ScriptedAcquire};

    for window in [true, false] {
        let (mut context, factory) = noop_context();
        context.limit_submissions(0);
        let (_executor, sender) = RasterExecutor::new(
            crate::testing::ScriptedSlots::new(),
            std::rc::Rc::new(flui_foundation::SystemClock),
            || {},
            || {},
        );
        let slot = sender.mint_slot().expect("a slot id is left");
        if window {
            let surface = factory
                .create(Arc::new(crate::testing::FakeWindow::new(7)))
                .expect("the no-op backend makes a surface for any window");
            let window = WindowSlot::configured_without_capabilities(
                surface,
                (8, 8),
                ScriptedAcquire::Timeout,
            );
            context
                .insert(slot, super::super::ContextSlot::Window(Box::new(window)))
                .expect("the slot's index is free");
        } else {
            context
                .attach(
                    slot,
                    SlotTarget::Offscreen {
                        size: DeviceSize::new(8, 8),
                        format: wgpu::TextureFormat::Rgba8Unorm,
                    },
                    SlotConfig::new(),
                )
                .expect("an offscreen slot attaches");
        }
        let registry = TextureRegistry::new(Arc::new(|| {}));
        let texture = registry.register().expect("an id is left");
        let scene = texture_scene(texture.id(), 8.0);
        for shade in [10, 20, 30] {
            texture.submit_frame(Image::from_rgba8(2, 2, [shade, 0, 0, 255].repeat(4)));
            context
                .apply_slot_textures(slot, registry.take_updates())
                .expect("the update applies");
            let refused = if window {
                context
                    .render(
                        slot,
                        drawn_frame(),
                        &scene,
                        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
                        flui_layer::TrackTime::REST,
                    )
                    .map(|_| ())
            } else {
                context.render_slot(slot, &scene, flui_layer::TrackTime::REST)
            };
            assert_eq!(
                (context.texture_writes(), context.texture_flushes()),
                (0, 0),
                "window {window}: a refused frame writes nothing to flush"
            );
            assert!(
                refused.is_err(),
                "window {window}: the ledger refuses the frame"
            );
        }
    }
}

/// A window frame with no image to upload keeps the verdict its frame
/// protocol gives while the ledger refuses frames: an idle window is not
/// turned into a failed frame that owes a full redraw.
///
/// Red-check: ask `admits_frame` for every window frame in
/// `GpuContext::draw_once` and the frame answers the ledger's refusal
/// instead of `NotShown`.
/// ```diff
/// src/gpu_context/draw.rs
/// -        if pending {
/// +        if pending | true {
/// ```
#[test]
fn a_window_frame_with_nothing_to_upload_keeps_its_verdict_under_a_refusing_ledger() {
    use std::sync::Arc;

    use crate::{surface::slot::WindowSlot, testing::ScriptedAcquire};

    let verdict = |refusing: bool| {
        let (mut context, factory) = noop_context();
        if refusing {
            context.limit_submissions(0);
        }
        let surface = factory
            .create(Arc::new(crate::testing::FakeWindow::new(7)))
            .expect("the no-op backend makes a surface for any window");
        let window =
            WindowSlot::configured_without_capabilities(surface, (8, 8), ScriptedAcquire::Timeout);
        let (_executor, sender) = RasterExecutor::new(
            crate::testing::ScriptedSlots::new(),
            std::rc::Rc::new(flui_foundation::SystemClock),
            || {},
            || {},
        );
        let slot = sender.mint_slot().expect("a slot id is left");
        context
            .insert(slot, super::super::ContextSlot::Window(Box::new(window)))
            .expect("the slot's index is free");
        let scene = square_and_glyph();
        format!(
            "{:?}",
            context.render(
                slot,
                drawn_frame(),
                &scene,
                DamageRegion::Full(flui_layer::FullReason::FirstFrame),
                flui_layer::TrackTime::REST,
            )
        )
    };
    assert_eq!(
        verdict(true),
        verdict(false),
        "the refusing ledger leaves the frame's own answer (the acquire's timeout)"
    );
}

/// What a window frame answers when its acquisition hands out no texture,
/// and what becomes of the slot's surface. The answer is the acquire seam's.
/// The slot drops only a surface still lost after its reconfigure, and makes
/// none: the executor may not be on the thread the window system serves, so
/// the owner makes the replacement with its factory and the slot's next frame
/// finds it released (ADR-0305 §2, §8). Every other surface is kept and asked
/// again. An occluded window's frame owed the screen its damage, so it is
/// `NotShown`, never `NoDamage`, and the caller keeps the frame owed
/// (ADR-0068 §1).
///
/// Red-check: drop the surface for every error in `WindowSlot::acquire` and
/// the timeout, outdated and validation rows find their slot released; keep
/// it for every error and the lost row's second frame asks the lost surface
/// again; forget the configuration in `WindowSlot::release` and keep the
/// lease, and the lost row's slot still holds its surface; answer
/// `Acquired::Occluded` as `Ok(NoDamage)` and the occluded row's frame
/// reports nothing owed; skip `frames_settled_notify` in
/// `GpuContext::frame_not_presented` and no row's notice reaches its window.
/// ```diff
/// src/surface/slot/draw.rs
/// -                if matches!(error, Error::SurfaceReplacementNeeded) {
/// +                if matches!(error, Error::SurfaceReplacementNeeded) | true {
/// ```
/// ```diff
/// src/surface/slot/draw.rs
/// -                if matches!(error, Error::SurfaceReplacementNeeded) {
/// +                if matches!(error, Error::SurfaceReplacementNeeded) && false {
/// ```
/// ```diff
/// src/surface/slot.rs
/// -        if self.lease.has_surface() {
/// -            self.lease.release();
/// -        }
///          self.layers = None;
/// ```
/// ```diff
/// src/surface/slot/draw.rs
///          let Some(after_present) = self.acquire(&mut underway.image, draw)? else {
/// -            return Ok(PresentOutcome::NotShown);
/// +            return Ok(PresentOutcome::NoDamage);
/// ```
/// ```diff
/// src/gpu_context.rs
/// -            window.surface_target().frames_settled_notify(settled);
/// +            let _ = (window, settled);
/// ```
#[test]
fn a_window_frame_without_a_texture_answers_its_acquisition() {
    use std::sync::Arc;

    use crate::{executor::PresentOutcome, surface::slot::WindowSlot, testing::ScriptedAcquire};

    /// What a frame answered, with each error named, since `Error` does not
    /// compare.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Answer {
        NotShown,
        Timeout,
        SurfaceLost,
        SurfaceValidation,
        SurfaceReplacementNeeded,
    }

    for (acquire, answer, keeps_surface) in [
        (ScriptedAcquire::Timeout, Answer::Timeout, true),
        (ScriptedAcquire::Occluded, Answer::NotShown, true),
        (ScriptedAcquire::Outdated, Answer::SurfaceLost, true),
        (ScriptedAcquire::Validation, Answer::SurfaceValidation, true),
        (
            ScriptedAcquire::Lost,
            Answer::SurfaceReplacementNeeded,
            false,
        ),
    ] {
        let (mut context, factory) = noop_context();
        let target = Arc::new(crate::testing::FakeWindow::new(7));
        let surface = factory
            .create(Arc::clone(&target) as _)
            .expect("the no-op backend makes a surface for any window");
        let window = WindowSlot::configured_without_capabilities(surface, (32, 16), acquire);
        let slot = crate::executor::SlotMint::default()
            .mint()
            .expect("a slot id");
        context
            .insert(slot, super::super::ContextSlot::Window(Box::new(window)))
            .expect("the slot's index is free");
        let scene = square_and_glyph();
        let mut frame = || {
            let rendered = context.render(
                slot,
                drawn_frame(),
                &scene,
                DamageRegion::Full(flui_layer::FullReason::FirstFrame),
                flui_layer::TrackTime::REST,
            );
            let answered = match rendered {
                Ok(PresentOutcome::NotShown) => Answer::NotShown,
                Err(Error::Timeout) => Answer::Timeout,
                Err(Error::SurfaceLost) => Answer::SurfaceLost,
                Err(Error::SurfaceValidation) => Answer::SurfaceValidation,
                Err(Error::SurfaceReplacementNeeded) => Answer::SurfaceReplacementNeeded,
                other => panic!("{acquire:?}: a frame without a texture answered {other:?}"),
            };
            let holds_surface = match context.slots.get(slot).map(|record| &record.target) {
                Some(super::super::ContextSlot::Window(window)) => window.surface().is_some(),
                Some(
                    super::super::ContextSlot::Offscreen(_)
                    | super::super::ContextSlot::Standing(_),
                )
                | None => {
                    panic!("{acquire:?}: the frame left no window in its slot")
                }
            };
            (answered, holds_surface)
        };
        assert_eq!(
            frame(),
            (answer, keeps_surface),
            "{acquire:?}: the first frame's answer, and whether the slot still holds its surface"
        );
        // A kept surface is asked again and answers the same; a slot without
        // one shows nothing until its owner restores a surface.
        let next = if keeps_surface {
            answer
        } else {
            Answer::NotShown
        };
        assert_eq!(
            frame(),
            (next, keeps_surface),
            "{acquire:?}: the second frame"
        );
        assert_eq!(
            target.frames_settled(),
            [],
            "{acquire:?}: a render tells nothing"
        );
        crate::executor::RasterBackend::frame_not_presented(
            &mut context,
            slot,
            flui_platform::SettledFrames::Undrawn(drawn_frame()),
        );
        assert_eq!(
            target.frames_settled(),
            [flui_platform::SettledFrames::Undrawn(drawn_frame())],
            "{acquire:?}: the executor's notice reaches the window's target"
        );
        let interval = std::time::Duration::from_millis(16);
        for room in [true, false] {
            target.answer_ticks(room);
            assert_eq!(
                crate::executor::RasterBackend::tick_has_room(&mut context, slot, interval),
                room,
                "{acquire:?}: and so does its question before a tick"
            );
        }
        crate::executor::RasterBackend::tick_not_presented(&mut context, slot);
        assert_eq!(target.ticks_settled(), 1, "{acquire:?}: and its end");
    }
}

/// A window frame reports each step it ran, and only those: a frame drawn
/// into the retained target and blitted to the surface plans, records,
/// lowers, replays, blits, submits and presents, draws no overlay, and its
/// steps add up to no more than the render call.
///
/// Red-check: drop the `RasterStep::Blit` time in `encode_frame` and the frame
/// reports no blit.
/// ```diff
/// src/frame/protocol.rs
///              permits.push(steps.blit(texture, output.texture, output.view, encoder)?);
/// -            clock.since(RasterStep::Blit, blit_started);
/// ```
#[test]
fn a_window_frame_reports_the_phases_it_ran() {
    use crate::testing::ScriptedAcquire;

    let (mut context, slot, _shown, _refused) =
        noop_context_with_a_scripted_window(ScriptedAcquire::Success);
    let started = std::time::Instant::now();
    let (answered, counters) = window_frame(
        &mut context,
        slot,
        drawn_frame(),
        &square_and_glyph(),
        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
    );
    let wall = started.elapsed();
    answered.expect("the frame presents");
    let phases = counters.expect("a presented frame reports").phases;
    assert_eq!(
        ran_phases(phases),
        [
            "plan", "record", "lower", "replay", "blit", "submit", "present"
        ],
        "{phases:?}"
    );
    assert!(
        u128::from(phases.total_micros()) <= wall.as_micros(),
        "the steps ran inside the render call: {phases:?} against {wall:?}"
    );
}

/// A frame the owner lent leaves nothing in the next frame's record: the
/// window's frame after a lent one far heavier than it, which records again
/// since a lent frame owes it a full repaint, reports steps that fit inside
/// its own render call, shorter than the lent one.
///
/// Red-check: keep one `PhaseClock` across draws in `GpuContext::draw_once`
/// and the frame after the lent one reports the lent frame's steps too.
/// ```diff
/// src/gpu_context/draw.rs
/// -        let mut clock = PhaseClock::default();
/// +        thread_local!(static KEPT: std::cell::RefCell<PhaseClock> = Default::default());
/// +        let mut clock = KEPT.take();
/// @@
/// +        KEPT.set(clock);
///          Ok(Some(outcome))
/// ```
#[test]
fn a_lent_frames_phases_do_not_reach_the_next_report() {
    use crate::{executor::RasterBackend, testing::ScriptedAcquire};

    let (mut context, slot, _shown, _refused) =
        noop_context_with_a_scripted_window(ScriptedAcquire::Success);
    let scene = square_and_glyph();
    let first = drawn_frame();
    let (answered, _) = window_frame(
        &mut context,
        slot,
        first,
        &scene,
        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
    );
    answered.expect("the first frame presents");
    let heavy = {
        let mut canvas = flui_painting::Canvas::new();
        for i in 0..20_000_u32 {
            canvas.draw_rect(
                flui_foundation::geometry::Rect::from_xywh(f64::from(i % 32), 0.0, 1.0, 1.0),
                &flui_painting::paint::Paint::fill(flui_painting::styling::Color::rgb(
                    0,
                    u8::try_from(i % 255).expect("below 255"),
                    0,
                )),
            );
        }
        let mut builder = flui_layer::SceneBuilder::new();
        builder.add_picture(canvas.finish());
        builder.build()
    };
    let mut stamp = first;
    for _ in 0..5 {
        let lent_started = std::time::Instant::now();
        context
            .render_immediate(slot, &heavy, crate::executor::FontReset::Keep)
            .expect("the lent frame draws");
        let lent_wall = lent_started.elapsed();
        stamp = frame_after(stamp);
        let started = std::time::Instant::now();
        let (answered, counters) =
            window_frame(&mut context, slot, stamp, &scene, DamageRegion::Unchanged);
        let wall = started.elapsed();
        answered.expect("the frame after the lent one answers");
        let phases = counters.expect("the frame reports").phases;
        assert!(
            u128::from(phases.total_micros()) <= wall.as_micros(),
            "the lent frame's steps are not this frame's: {phases:?} against {wall:?}"
        );
        if wall < lent_wall {
            return;
        }
    }
    panic!("no attempt of 5 ran the window's frame faster than the 20 000-rect lent frame");
}

/// A window frame whose acquisition hands out a texture walks and draws the
/// scene in one full pass, tells its window once that a present follows,
/// naming the frame, and pays the damage it covered: the next frame, owing
/// nothing, asks its surface for nothing. wgpu refuses no call of either.
///
/// Red-check: drop the `pre_present_notify` call from `WindowSlot::draw_lent`
/// and no present is announced; pass it `None` and the present names no
/// frame; drop `owed.paid()` and the frame owing nothing presents again.
/// ```diff
/// src/surface/slot/draw.rs
/// -        self.target
/// -            .pre_present_notify(frame, swap_chain_statistics(surface, chain.presents));
/// ```
/// ```diff
/// src/surface/slot/draw.rs
/// -            .pre_present_notify(frame, swap_chain_statistics(surface, chain.presents));
/// +            .pre_present_notify(None, swap_chain_statistics(surface, chain.presents));
/// ```
/// ```diff
/// src/surface/slot/draw.rs
/// -        owed.paid();
/// +        drop(owed);
/// ```
#[test]
fn a_window_frame_with_a_texture_presents_once_and_pays_its_damage() {
    use crate::{executor::PresentOutcome, testing::ScriptedAcquire};

    let (mut context, slot, shown, refused) =
        noop_context_with_a_scripted_window(ScriptedAcquire::Success);
    let scene = square_and_glyph();
    let first = drawn_frame();
    let (answered, counters) = window_frame(
        &mut context,
        slot,
        first,
        &scene,
        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
    );
    assert!(
        matches!(answered, Ok(PresentOutcome::Presented)),
        "{answered:?}"
    );
    assert_eq!(
        shown.announced_presents(),
        [Some(first)],
        "one pass, one present, of this frame"
    );
    let counters = counters.expect("a presented frame committed a pass");
    assert!(
        counters.nodes_entered > 0 && counters.gpu.draws > 0,
        "the pass walked the scene and drew it: {counters:?}"
    );
    assert_eq!(
        counters.region_passes, 0,
        "the first frame paints in full: {counters:?}"
    );

    let (answered, counters) = window_frame(
        &mut context,
        slot,
        frame_after(first),
        &scene,
        DamageRegion::Unchanged,
    );
    assert!(
        matches!(answered, Ok(PresentOutcome::NoDamage)),
        "{answered:?}"
    );
    assert_eq!(
        shown.announced_presents(),
        [Some(first)],
        "a frame owing nothing presents nothing"
    );
    let counters = counters.expect("a frame with no damage still reports");
    assert_ne!(
        counters.memory,
        flui_foundation::EngineMemory::default(),
        "it carries what the ledger holds"
    );
    assert_eq!(
        ran_phases(counters.phases),
        ["plan"],
        "it planned and ran no other step: {:?}",
        counters.phases
    );
    let mut drew = counters;
    drew.memory = flui_foundation::EngineMemory::default();
    drew.phases = flui_foundation::RasterPhases::default();
    assert_eq!(
        drew,
        crate::frame::protocol::RasterCounters::default(),
        "and reports that it drew nothing"
    );
    assert_eq!(
        configures_refused(&refused),
        0,
        "no configure, and no other refusal"
    );
}

/// A window whose surface offers `COPY_SRC` and shows what the painter
/// draws unconverted has no intermediate target: a frame painted in full
/// draws straight into the surface's texture, in one render pass fewer than
/// the same frame of a window that reaches its texture through the
/// presentation blit. The direct frame warms no retained target, so the
/// first frame owing a region paints in full into one, and the one after
/// draws its region alone. wgpu refuses no call of either window.
///
/// Red-check: answer `true` from `SurfaceSettings::needs_intermediate` and the
/// two first frames count the same render passes; answer `false` and the
/// window without `COPY_SRC` paints its first corner in full; drop the blit
/// from `FrameProtocol::run` and the two first frames count the same.
/// ```diff
/// src/surface/configuration.rs
/// -        !self.chain.can_be_copied_from()
/// -            || self.color.output() != OutputEncoding::Identity
/// -            || self.extent != self.chain.size()
/// +        true
/// ```
/// ```diff
/// src/surface/configuration.rs
/// -        !self.chain.can_be_copied_from()
/// -            || self.color.output() != OutputEncoding::Identity
/// -            || self.extent != self.chain.size()
/// +        false
/// ```
/// ```diff
/// src/frame/protocol.rs
/// -            permits.push(steps.blit(texture, output.texture, output.view, encoder)?);
/// ```
#[test]
fn a_window_that_offers_copy_src_draws_a_full_frame_straight_into_its_texture() {
    use crate::{executor::PresentOutcome, surface::slot::WindowSlot, testing::ScriptedAcquire};

    let scene = square_and_glyph();
    let corner = || {
        DamageRegion::Region(flui_layer::Region::new(
            flui_layer::DamageRect::try_enclosing(Rect::from_ltrb(0.0, 0.0, 4.0, 4.0), (32, 16))
                .expect("a finite rect")
                .expect("a rect on the surface"),
        ))
    };
    // The render passes of the first, full frame, then the region passes of
    // the two frames after it, each owing one corner.
    let frames = |(mut context, slot, shown, refused): WindowUnderTest| {
        let mut frame = drawn_frame();
        let mut counters = |damage| {
            let (answered, counters) = window_frame(&mut context, slot, frame, &scene, damage);
            assert!(
                matches!(answered, Ok(PresentOutcome::Presented)),
                "{answered:?}"
            );
            frame = frame_after(frame);
            counters.expect("a presented frame committed a pass")
        };
        let full = counters(DamageRegion::Full(flui_layer::FullReason::FirstFrame));
        let read = (
            full.gpu.render_passes,
            [
                counters(corner()).region_passes,
                counters(corner()).region_passes,
            ],
        );
        assert_eq!(shown.announced_presents().len(), 3, "one present each");
        assert_eq!(
            configures_refused(&refused),
            0,
            "no configure, and no other refusal"
        );
        read
    };

    let (through_the_blit, regions) = frames(noop_context_with_a_scripted_window(
        ScriptedAcquire::Success,
    ));
    assert_eq!(
        regions,
        [1, 1],
        "the full frame warmed the retained target, so each corner is drawn alone"
    );
    let (direct, regions) = frames(noop_context_with_a_window(|surface| {
        WindowSlot::configured_without_capabilities(surface, (32, 16), ScriptedAcquire::Success)
            .offering_copy_src()
    }));
    assert_eq!(
        direct + 1,
        through_the_blit,
        "the direct frame has no presentation blit"
    );
    assert_eq!(
        regions,
        [0, 1],
        "the direct frame warmed no retained target, so the first corner paints in full"
    );
}

/// A wide-gamut window draws in a working format its swapchain's is
/// converted from, so its frame reaches the surface's texture through the
/// conversion blit, whether or not its surface offers `COPY_SRC`: one render
/// pass more than the same frame drawn straight
/// into a texture, and wgpu refuses no call of that frame, whose blit
/// pipeline and passes are made for two formats.
///
/// Red-check: make the conversion blit's pipeline for the working format in
/// place of the swapchain's and wgpu refuses the pass that draws with it;
/// drop the blit from `FrameProtocol::run` and the frame counts the direct
/// window's passes; answer for the surface's `COPY_SRC` alone in
/// `SurfaceSettings::needs_intermediate` and the row that offers it draws straight
/// into its texture, one pass short.
/// ```diff
/// src/blit/transform.rs
/// -        let blit = self.transform(surface_format);
/// +        let blit = self.transform(working.format());
/// ```
/// ```diff
/// src/frame/protocol.rs
/// -            permits.push(steps.blit(texture, output.texture, output.view, encoder)?);
/// ```
/// ```diff
/// src/surface/configuration.rs
///          !self.chain.can_be_copied_from()
/// -            || self.color.output() != OutputEncoding::Identity
/// -            || self.extent != self.chain.size()
/// ```
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_wide_gamut_window_frame_reaches_its_texture_through_the_conversion_blit() {
    use crate::{
        executor::{PresentOutcome, RasterBackend},
        surface::slot::WindowSlot,
        testing::ScriptedAcquire,
    };

    // The passes the same frame takes in a window that draws straight into
    // its texture, with no blit of either kind.
    let direct_passes = {
        let (mut context, slot, _shown, refused) = noop_context_with_a_window(|surface| {
            WindowSlot::configured_without_capabilities(surface, (32, 16), ScriptedAcquire::Success)
                .offering_copy_src()
        });
        let counters = window_frame(
            &mut context,
            slot,
            drawn_frame(),
            &square_and_glyph(),
            DamageRegion::Full(flui_layer::FullReason::FirstFrame),
        )
        .1
        .expect("a presented frame committed a pass");
        assert_eq!(configures_refused(&refused), 0, "wgpu refused no call");
        counters.gpu.render_passes
    };

    // Offering `COPY_SRC` changes nothing: a frame its swapchain's format is
    // converted from never draws straight into the texture.
    for usages in [
        wgpu::TextureUsages::RENDER_ATTACHMENT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    ] {
        let ((mut context, slot, shown, refused), wide) =
            noop_context_with_a_scripted_wide_gamut_window(
                (32, 16),
                usages,
                ScriptedAcquire::Success,
            );
        RasterBackend::set_display_color(&mut context, slot, wide)
            .expect("the surface offers the display's gamut");
        assert_eq!(
            configures_refused(&refused),
            1,
            "{usages:?}: the colour change configured the surface"
        );
        let formats = context
            .window_slot(slot)
            .and_then(|(window, gpu)| window.expected_formats(&gpu))
            .expect("the window holds a surface");
        assert_ne!(
            formats.working, formats.presented,
            "{usages:?}: the frame draws in one format and presents in another"
        );

        let first = drawn_frame();
        let (answered, counters) = window_frame(
            &mut context,
            slot,
            first,
            &square_and_glyph(),
            DamageRegion::Full(flui_layer::FullReason::FirstFrame),
        );
        assert!(
            matches!(answered, Ok(PresentOutcome::Presented)),
            "{usages:?}: {answered:?}"
        );
        assert_eq!(shown.announced_presents(), [Some(first)], "{usages:?}");
        let counters = counters.expect("a presented frame committed a pass");
        assert!(
            counters.gpu.draws > 0,
            "{usages:?}: the frame drew: {counters:?}"
        );
        assert_eq!(
            counters.gpu.render_passes,
            direct_passes + 1,
            "{usages:?}: the frame's own passes, then the conversion blit's"
        );
        assert_eq!(
            configures_refused(&refused),
            0,
            "{usages:?}: no configure, and no other refusal"
        );
    }
}

/// A window frame the submission ledger refuses after its acquisition handed
/// out a texture answers the refusal: the texture is dropped unpresented, no
/// present is announced and no counters are delivered.
///
/// Red-check: unwrap what `FrameProtocol::run` answers in
/// `WindowSlot::draw_lent` and the frame panics where it answered the refusal.
/// ```diff
/// src/surface/slot/draw.rs
///                  clock: &mut *draw.clock,
///              },
/// -        )?;
/// +        )
/// +        .expect("the frame runs");
/// ```
#[test]
fn a_window_frame_refused_after_its_acquisition_announces_no_present() {
    use crate::testing::ScriptedAcquire;

    let (mut context, slot, shown, refused) =
        noop_context_with_a_scripted_window(ScriptedAcquire::Success);
    context.limit_submissions(0);
    let (answered, counters) = window_frame(
        &mut context,
        slot,
        drawn_frame(),
        &square_and_glyph(),
        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
    );
    assert!(
        matches!(answered, Err(crate::error::Error::GpuBackpressure)),
        "{answered:?}"
    );
    assert_eq!(shown.announced_presents(), []);
    assert_eq!(counters, None);
    assert_eq!(configures_refused(&refused), 0, "wgpu refused no call");
}

/// A suboptimal texture is presented, then its surface is configured again
/// and the same scene presented once more in full: two passes of one frame,
/// which name it to the window twice and whose counters add. A surface that
/// stays suboptimal is configured once, so the frames after it present once
/// (ADR-0068 §1). wgpu refuses no call of them.
///
/// Red-check: drop `self.frame.surface_changed()` from `Acquire::reconfigure`
/// and the second pass finds nothing owed, so the frame answers `NoDamage`
/// after one present; answer `Presented` in place of the second
/// `self.present` and the frame presents once; give each frame a new
/// `OwedConfigures` and the second frame presents twice.
/// ```diff
/// src/surface/acquire.rs
///          *self.swap = swap;
/// -        self.frame.surface_changed();
/// ```
/// ```diff
/// src/surface/slot/draw.rs
/// -            return self.present(draw, frame);
/// +            return Ok(PresentOutcome::Presented);
/// ```
/// ```diff
/// src/surface/slot/draw.rs
///          self.frame.apply_damage(damage);
/// +        if let Some(configured) = self.configured.as_mut() {
/// +            let backend = draw.gpu.adapter.get_info().backend;
/// +            configured.owed_configures = crate::surface::present::OwedConfigures::on(backend);
/// +        }
/// ```
#[test]
fn a_suboptimal_window_frame_presents_configures_and_presents_once_more() {
    use crate::{executor::PresentOutcome, testing::ScriptedAcquire};

    let scene = square_and_glyph();
    let full = || DamageRegion::Full(flui_layer::FullReason::FirstFrame);
    let first = drawn_frame();
    let second = frame_after(first);
    let one_pass = {
        let (mut context, slot, _shown, refused) =
            noop_context_with_a_scripted_window(ScriptedAcquire::Success);
        let counters = window_frame(&mut context, slot, first, &scene, full())
            .1
            .expect("a presented frame committed a pass");
        assert_eq!(configures_refused(&refused), 0, "wgpu refused no call");
        counters
    };

    let (mut context, slot, shown, refused) =
        noop_context_with_a_scripted_window(ScriptedAcquire::Suboptimal);
    let (answered, counters) = window_frame(&mut context, slot, first, &scene, full());
    assert!(
        matches!(answered, Ok(PresentOutcome::Presented)),
        "{answered:?}"
    );
    assert_eq!(
        shown.announced_presents(),
        [Some(first); 2],
        "the suboptimal texture, then the one after the configure, both of this frame"
    );
    assert_eq!(
        configures_refused(&refused),
        1,
        "one configure, after the suboptimal present"
    );
    let counters = counters.expect("a presented frame committed its passes");
    // Both passes repaint the whole scene under the frame's one cache policy,
    // so the second walks what the first did.
    assert_eq!(
        counters.nodes_entered,
        2 * one_pass.nodes_entered,
        "the second pass walks the scene again, and its counters add"
    );
    assert_eq!(
        counters.region_passes, 0,
        "both passes paint in full: {counters:?}"
    );

    let (answered, counters) = window_frame(&mut context, slot, second, &scene, full());
    assert!(
        matches!(answered, Ok(PresentOutcome::Presented)),
        "{answered:?}"
    );
    assert_eq!(
        shown.announced_presents(),
        [Some(first), Some(first), Some(second)],
        "a surface that stays suboptimal is configured once"
    );
    assert_eq!(
        counters.map(|counters| counters.nodes_entered),
        Some(one_pass.nodes_entered),
        "one pass"
    );
    assert_eq!(
        configures_refused(&refused),
        0,
        "the answered episode configures no more"
    );
}

/// The second pass of a frame whose surface was configured after a present
/// answers for the frame: without a texture the frame is not shown, or ends
/// in that acquisition's error, although its first pass presented. The
/// repaint the configure owed stays owed, so the next frame presents in full
/// though nothing else changed.
///
/// Red-check: answer `Presented` once `settle` configured, without the
/// second `self.present`, and both rows' first frames answer `Presented`;
/// drop `self.frame.surface_changed()` from `Acquire::reconfigure` and the
/// second pass owes nothing, so the first frame answers `NoDamage` and the
/// one after it presents nothing.
/// ```diff
/// src/surface/slot/draw.rs
/// -            return self.present(draw, frame);
/// +            return Ok(PresentOutcome::Presented);
/// ```
/// ```diff
/// src/surface/acquire.rs
///          *self.swap = swap;
/// -        self.frame.surface_changed();
/// ```
#[test]
fn a_second_pass_without_a_texture_answers_for_its_frame() {
    use crate::{
        executor::PresentOutcome,
        testing::{AcquireScript, ScriptedAcquire},
    };

    /// What the frame answered, with the error named, since `Error` does not
    /// compare.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Answer {
        Presented,
        NotShown,
        Timeout,
    }

    let scene = square_and_glyph();
    let first = drawn_frame();
    let second = frame_after(first);
    for (second_pass, answer) in [
        (ScriptedAcquire::Occluded, Answer::NotShown),
        (ScriptedAcquire::Timeout, Answer::Timeout),
    ] {
        let (mut context, slot, shown, refused) =
            noop_context_with_a_scripted_window(AcquireScript::new(
                [ScriptedAcquire::Suboptimal, second_pass],
                ScriptedAcquire::Success,
            ));
        let mut frame = |frame, damage| {
            let (answered, counters) = window_frame(&mut context, slot, frame, &scene, damage);
            let answered = match answered {
                Ok(PresentOutcome::Presented) => Answer::Presented,
                Ok(PresentOutcome::NotShown) => Answer::NotShown,
                Err(Error::Timeout) => Answer::Timeout,
                other => panic!("{second_pass:?}: the frame answered {other:?}"),
            };
            (answered, shown.announced_presents(), counters)
        };
        let (answered, presents, _counters) = frame(
            first,
            DamageRegion::Full(flui_layer::FullReason::FirstFrame),
        );
        assert_eq!(
            (answered, presents),
            (answer, vec![Some(first)]),
            "{second_pass:?}: the frame's answer after its one present"
        );
        assert_eq!(
            configures_refused(&refused),
            1,
            "{second_pass:?}: the configure the suboptimal texture was owed"
        );
        let (answered, presents, counters) = frame(second, DamageRegion::Unchanged);
        assert_eq!(
            (answered, presents),
            (Answer::Presented, vec![Some(first), Some(second)]),
            "{second_pass:?}: the repaint the configure owed"
        );
        assert_eq!(
            counters.map(|counters| (counters.nodes_entered > 0, counters.region_passes)),
            Some((true, 0)),
            "{second_pass:?}: a full pass over the scene"
        );
        assert_eq!(
            configures_refused(&refused),
            0,
            "{second_pass:?}: no further configure"
        );
    }
}

/// A frame whose acquisition configured its surface again paints in full,
/// whatever region it owed: a configured surface is owed every pixel. The
/// same frame on a surface that hands out its texture at once draws the
/// region alone.
///
/// Red-check: drop `self.frame.surface_changed()` from `Acquire::reconfigure`
/// and the frame after the outdated answer draws its region alone.
/// ```diff
/// src/surface/acquire.rs
///          *self.swap = swap;
/// -        self.frame.surface_changed();
/// ```
#[test]
fn a_window_frame_whose_acquisition_configured_its_surface_paints_in_full() {
    use crate::{
        executor::PresentOutcome,
        testing::{AcquireScript, ScriptedAcquire},
    };

    let scene = square_and_glyph();
    let first = drawn_frame();
    let second = frame_after(first);
    let corner = || {
        DamageRegion::Region(flui_layer::Region::new(
            flui_layer::DamageRect::try_enclosing(Rect::from_ltrb(0.0, 0.0, 4.0, 4.0), (32, 16))
                .expect("a finite rect")
                .expect("a rect on the surface"),
        ))
    };
    for (answers, configures, region_passes) in [
        (AcquireScript::from(ScriptedAcquire::Success), 0, 1),
        (
            AcquireScript::new(
                [ScriptedAcquire::Success, ScriptedAcquire::Outdated],
                ScriptedAcquire::Success,
            ),
            1,
            0,
        ),
    ] {
        let script = format!("{answers:?}");
        let (mut context, slot, shown, refused) = noop_context_with_a_scripted_window(answers);
        let (answered, _counters) = window_frame(
            &mut context,
            slot,
            first,
            &scene,
            DamageRegion::Full(flui_layer::FullReason::FirstFrame),
        );
        assert!(
            matches!(answered, Ok(PresentOutcome::Presented)),
            "{script}: the first frame answered {answered:?}"
        );

        let (answered, counters) = window_frame(&mut context, slot, second, &scene, corner());
        assert!(
            matches!(answered, Ok(PresentOutcome::Presented)),
            "{script}: the frame owing a region answered {answered:?}"
        );
        assert_eq!(
            shown.announced_presents(),
            [Some(first), Some(second)],
            "{script}: one present each"
        );
        assert_eq!(
            counters.map(|counters| counters.region_passes),
            Some(region_passes),
            "{script}: the passes the frame owing a region drew"
        );
        assert_eq!(
            configures_refused(&refused),
            configures,
            "{script}: the configures made"
        );
    }
}

/// Each present of a window frame hands its surface the damage the frame's
/// plan redrew: a partial frame its region's rects in device pixels, clamped
/// to the surface, or their bounding box where the frame redrew that; a full
/// frame, the first after a resize and one whose
/// acquisition configured the surface again (an outdated or lost answer), no
/// rect, which wgpu reads as the whole image; and so does a partial frame
/// none of whose rects falls on the surface.
///
/// Red-check: hand every present `PresentDamage::FULL` and every partial row
/// presents no rect; answer the plan's rects unclamped and the rows past the
/// edge present them whole; drop `self.frame.surface_changed()` from
/// `WindowSlot::resize` or `Acquire::reconfigure` and those rows present the
/// corner alone.
/// ```diff
/// src/frame/protocol.rs
/// -            PresentDamage::of_frame(&plan, &owed.old_overlay(), &drawn_overlay, target.size);
/// +            PresentDamage::FULL;
/// ```
/// ```diff
/// src/frame/present_damage.rs
/// -            let right = rect.right().min(width);
/// -            let bottom = rect.bottom().min(height);
/// +            let right = rect.right();
/// +            let bottom = rect.bottom();
/// ```
/// ```diff
/// src/surface/slot.rs
///              surface_settings.settling = Settling::from_now();
///          }
/// -        self.frame.surface_changed();
/// @@
///              surface_settings.owed_configures.configured();
///          }
/// -        self.frame.surface_changed();
/// ```
/// ```diff
/// src/surface/acquire.rs
///          *self.swap = swap;
/// -        self.frame.surface_changed();
/// ```
#[test]
fn a_window_frame_presents_the_damage_its_plan_redrew() {
    use crate::{
        executor::{PresentOutcome, RasterBackend},
        testing::{AcquireScript, ScriptedAcquire},
    };

    /// One step of a row: a frame owing the damage, or a resize.
    enum Step {
        Frame(DamageRegion),
        Resize(i32, i32),
    }

    /// The region of `rects`, each the whole pixels its rect touches on a
    /// surface of `surface`.
    fn region(surface: (u32, u32), rects: &[(f64, f64, f64, f64)]) -> DamageRegion {
        let mut rects = rects.iter().map(|&(l, t, r, b)| {
            flui_layer::DamageRect::try_enclosing(Rect::from_ltrb(l, t, r, b), surface)
                .expect("a finite rect")
                .expect("a rect on its surface")
        });
        let mut region = flui_layer::Region::new(rects.next().expect("a region has a rect"));
        for rect in rects {
            region.insert(rect);
        }
        DamageRegion::Region(region)
    }

    /// The rect wgpu takes for `x, y, w, h`.
    fn rect(x: u32, y: u32, w: u32, h: u32) -> wgpu::Rect<u32> {
        wgpu::Rect { x, y, w, h }
    }

    const SURFACE: (u32, u32) = (32, 16);
    let first = || Step::Frame(DamageRegion::Full(flui_layer::FullReason::FirstFrame));
    let corner = || Step::Frame(region(SURFACE, &[(0.0, 0.0, 4.0, 4.0)]));
    // A producer's damage under a device pixel ratio of 1.5: a logical rect
    // from (3, 2) to (9, 7) covers (4.5, 3) to (13.5, 10.5) device pixels,
    // which grow by the anti-aliasing margin to whole pixels from (3, 2) to
    // (15, 12).
    let scaled = || {
        let ratio = 1.5;
        let logical = Rect::from_ltrb(3.0, 2.0, 9.0, 7.0);
        Step::Frame(DamageRegion::Region(flui_layer::Region::new(
            flui_layer::DamageRect::try_covering(
                Rect::from_ltrb(
                    logical.left() * ratio,
                    logical.top() * ratio,
                    logical.right() * ratio,
                    logical.bottom() * ratio,
                ),
                SURFACE,
            )
            .expect("a finite rect")
            .expect("a rect on the surface"),
        )))
    };
    let full = Vec::<wgpu::Rect<u32>>::new;
    let success = || AcquireScript::from(ScriptedAcquire::Success);
    let second_answers =
        |answer| AcquireScript::new([ScriptedAcquire::Success, answer], ScriptedAcquire::Success);

    // A surface wide enough that two rects in opposite corners redraw
    // cheaper than their bounding box (`region_cost::shape`).
    const WIDE: (u32, u32) = (1024, 1024);

    // (row, surface, acquisitions, steps, the damage of each present)
    type Row = (
        &'static str,
        (u32, u32),
        AcquireScript,
        Vec<Step>,
        Vec<Vec<wgpu::Rect<u32>>>,
    );
    let rows: [Row; 10] = [
        (
            "a partial frame",
            SURFACE,
            success(),
            vec![first(), corner()],
            vec![full(), vec![rect(0, 0, 4, 4)]],
        ),
        (
            "a partial frame under a ratio of 1.5",
            SURFACE,
            success(),
            vec![first(), scaled()],
            vec![full(), vec![rect(3, 2, 12, 10)]],
        ),
        (
            "two distant rects",
            WIDE,
            success(),
            vec![
                first(),
                Step::Frame(region(
                    WIDE,
                    &[(0.0, 0.0, 4.0, 4.0), (1020.0, 1020.0, 1024.0, 1024.0)],
                )),
            ],
            vec![full(), vec![rect(0, 0, 4, 4), rect(1020, 1020, 4, 4)]],
        ),
        (
            "two rects redrawn under their bounding box",
            SURFACE,
            success(),
            vec![
                first(),
                Step::Frame(region(
                    SURFACE,
                    &[(0.0, 0.0, 4.0, 4.0), (28.0, 12.0, 32.0, 16.0)],
                )),
            ],
            vec![full(), vec![rect(0, 0, 32, 16)]],
        ),
        (
            "a rect past the surface's edge",
            SURFACE,
            success(),
            vec![
                first(),
                Step::Frame(region((64, 64), &[(24.0, 8.0, 40.0, 24.0)])),
            ],
            vec![full(), vec![rect(24, 8, 8, 8)]],
        ),
        (
            "a rect off the surface",
            SURFACE,
            success(),
            vec![
                first(),
                Step::Frame(region((64, 64), &[(40.0, 20.0, 48.0, 28.0)])),
            ],
            vec![full(), full()],
        ),
        (
            "a full frame",
            SURFACE,
            success(),
            vec![
                first(),
                Step::Frame(DamageRegion::Full(flui_layer::FullReason::AboveThreshold)),
            ],
            vec![full(), full()],
        ),
        (
            "the frames after a resize",
            SURFACE,
            success(),
            vec![first(), Step::Resize(24, 12), corner(), corner()],
            vec![full(), full(), vec![rect(0, 0, 4, 4)]],
        ),
        (
            "an outdated acquisition",
            SURFACE,
            second_answers(ScriptedAcquire::Outdated),
            vec![first(), corner(), corner()],
            vec![full(), full(), vec![rect(0, 0, 4, 4)]],
        ),
        (
            "a lost acquisition",
            SURFACE,
            second_answers(ScriptedAcquire::Lost),
            vec![first(), corner(), corner()],
            vec![full(), full(), vec![rect(0, 0, 4, 4)]],
        ),
    ];
    let scene = square_and_glyph();
    for (row, size, answers, steps, expected) in rows {
        let (mut context, slot, _shown, refused) = noop_context_with_a_window(|surface| {
            crate::surface::slot::WindowSlot::configured_without_capabilities(
                surface, size, answers,
            )
        });
        let mut frame = drawn_frame();
        for step in steps {
            match step {
                Step::Frame(damage) => {
                    let (answered, _counters) =
                        window_frame(&mut context, slot, frame, &scene, damage);
                    assert!(
                        matches!(answered, Ok(PresentOutcome::Presented)),
                        "{row}: a frame answered {answered:?}"
                    );
                    frame = frame_after(frame);
                }
                Step::Resize(width, height) => {
                    RasterBackend::resize(&mut context, slot, DeviceSize::new(width, height))
                        .expect("the size fits the device");
                }
            }
        }
        let presented = match context.slots.get_mut(slot).map(|record| &mut record.target) {
            Some(super::super::ContextSlot::Window(window)) => window.take_presented_damage(),
            Some(
                super::super::ContextSlot::Offscreen(_) | super::super::ContextSlot::Standing(_),
            )
            | None => {
                panic!("{row}: no window in its slot")
            }
        };
        assert_eq!(
            presented
                .iter()
                .map(|damage| damage.rects().to_vec())
                .collect::<Vec<Vec<wgpu::Rect<u32>>>>(),
            expected,
            "{row}: the damage each present was handed"
        );
        // Only the configures each row asks for: no pass or binding of a
        // frame is refused.
        let _configures = configures_refused(&refused);
    }
}

/// A window's frames clear to its scene's background as its surface can
/// show it (ADR-0469 §2, §3): a slot attached for a material asks its surface
/// for premultiplied alpha and clears a transparent background to alpha 0;
/// a slot that cannot show one clears to the fallback colour and logs
/// `background_downgraded` once per attached surface, again after a release.
///
/// Red-check: pass `false` for the material in `WindowSlot::configure`, or
/// the default background in `WindowSlot::draw_and_present`, and the material
/// window clears to white; drop the reset of the warning in
/// `WindowSlot::release` and the surface attached again stays silent.
/// ```diff
/// src/surface/slot.rs
/// -            self.may_show_material || self.native_views.is_some(),
/// +            self.native_views.is_some(),
/// ```
/// ```diff
/// src/surface/slot/draw.rs
/// -        let clear = self.clear_of(draw.scene.background());
/// +        let clear = self.clear_of(SceneBackground::default());
/// ```
/// ```diff
/// src/surface/slot.rs
/// -        self.background_downgrade_warned = false;
/// ```
#[test]
fn a_window_clears_its_frames_to_the_background_its_surface_can_show() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use flui_layer::{SceneBackground, SceneOwner, SurfaceKey};
    use flui_painting::styling::OpaqueColor;
    use wgpu::CompositeAlphaMode::{Opaque, PreMultiplied};

    use crate::surface::{configuration::SurfaceOffer, slot::WindowSlot};
    use crate::testing::{FakeWindow, ScriptedAcquire};

    let offer = |alpha_modes: Vec<wgpu::CompositeAlphaMode>| {
        let format = wgpu::TextureFormat::Bgra8Unorm;
        Some(Arc::new(SurfaceOffer {
            capabilities: wgpu::SurfaceCapabilities {
                formats: vec![format],
                format_capabilities: vec![wgpu::SurfaceFormatCapabilities {
                    format,
                    color_spaces: wgpu::SurfaceColorSpaces::SRGB,
                }],
                present_modes: vec![wgpu::PresentMode::Fifo],
                alpha_modes,
                usages: wgpu::TextureUsages::RENDER_ATTACHMENT,
            },
            hdr: wgpu::DisplayHdrInfo::default(),
            working_renderable: true,
        }))
    };
    let transparent = {
        let mut owner = SceneOwner::new();
        owner
            .writer()
            .set_background(SceneBackground::for_window(OpaqueColor::BLACK, true));
        owner
            .apply(SurfaceKey::new((32, 16), SurfaceGeneration::ZERO))
            .expect("a background is a patch");
        Scene::from_version(owner.current().clone())
    };

    // The page of a popup lies on nothing, whatever its window clears to.
    let page = flui_foundation::IdMint::new().next().expect("an id");
    let ratio = flui_foundation::geometry::DevicePixelRatio::ONE;
    let opaque = SceneOwner::new();
    let popup = Scene::of_popup(
        opaque.current().clone(),
        flui_layer::PopupView::new(page, ratio),
    );

    for (material, alpha_modes, chosen, cleared, warnings, scene) in [
        (
            true,
            vec![Opaque, PreMultiplied],
            PreMultiplied,
            [0.0; 4],
            0,
            &transparent,
        ),
        (
            false,
            vec![Opaque, PreMultiplied],
            Opaque,
            [0.0, 0.0, 0.0, 1.0],
            2,
            &transparent,
        ),
        (
            true,
            vec![Opaque, PreMultiplied],
            PreMultiplied,
            [0.0; 4],
            0,
            &popup,
        ),
    ] {
        let (mut context, factory) = noop_context();
        let shown = Arc::new(FakeWindow::new(7));
        let window = WindowSlot::configured_without_capabilities(
            factory
                .create(Arc::<FakeWindow>::clone(&shown))
                .expect("the no-op backend makes a surface for any window"),
            (32, 16),
            ScriptedAcquire::Success,
        );
        let mut window = if material {
            window.showing_material()
        } else {
            window
        };
        window.doubles.offered = offer(alpha_modes);
        let slot = crate::executor::SlotMint::default()
            .mint()
            .expect("a slot id");
        context
            .insert(slot, super::super::ContextSlot::Window(Box::new(window)))
            .expect("the slot's index is free");

        let count = Arc::new(AtomicUsize::new(0));
        let subscriber =
            crate::tests::support::EventCounter::new("background_downgraded", Arc::clone(&count));
        let mut frame = drawn_frame();
        let clears = tracing::subscriber::with_default(subscriber, || {
            let mut clears = Vec::new();
            for _surface in 0..2 {
                // Attaching a surface configures it for the slot.
                let surface = factory
                    .create(Arc::<FakeWindow>::clone(&shown))
                    .expect("a surface");
                let (window, gpu) = context.window_slot(slot).expect("the window slot");
                window
                    .restore_unchecked(&gpu, surface)
                    .expect("the surface configures");
                assert_eq!(
                    window.configured_alpha_mode(),
                    Some(chosen),
                    "material: {material}"
                );
                for _ in 0..2 {
                    let (answered, _) = window_frame(
                        &mut context,
                        slot,
                        frame,
                        scene,
                        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
                    );
                    assert!(answered.is_ok(), "{answered:?}");
                    frame = frame_after(frame);
                }
                let (window, _) = context.window_slot(slot).expect("the window slot");
                clears.extend(window.take_presented_clears());
            }
            clears
        });
        assert_eq!(
            clears
                .iter()
                .map(|clear| clear.rgba())
                .collect::<Vec<[f32; 4]>>(),
            vec![cleared; 4],
            "material: {material}"
        );
        assert_eq!(
            count.load(Ordering::Relaxed),
            warnings,
            "material: {material}: once per attached surface"
        );
    }
}
