//! Windows that share one glyph atlas (ADR-0305 §1) and the order a page
//! makes room in (ADR-0480): free space, else a grown page, else at the
//! device limit the glyphs an earlier frame drew, least recently used first,
//! else the glyph is dropped for the frame.
//!
//! The glyphs are drawn above the mask size, so each lands on the colour page
//! as a distance field at one canonical size: the page starts 256 texels on a
//! side and holds about 33 of them, so 20 fit alone and two sets of 20 do not.
//! The windows run on wgpu's no-op backend, which validates every call and
//! executes none: the atlas does its own bookkeeping on the CPU.

use std::sync::Arc;

use flui_foundation::geometry::{Offset, Rect};
use flui_foundation::{FrameStamp, TextDirection};
use flui_layer::{DamageRegion, Scene, SceneBuilder};
use flui_painting::{
    Canvas, FontCollection, TextContext, TextPainter,
    paint::Paint,
    styling::Color,
    typography::{TextSpan, TextStyle},
};

use super::tests::drawn_frame;
use super::{DeviceRecipe, GpuContext};
use crate::executor::{PresentOutcome, RasterBackend, SlotId, SlotMint};
use crate::record::cache::admission::DRAWS_TO_ADMIT;
use crate::resources::glyph_atlas::GlyphChurn;
use crate::testing::{AcquireScript, FakeWindow, RefusedCalls, ScriptedAcquire};

/// A font size past the mask route, so every glyph is a field on the colour page.
const FIELD_SIZE: f64 = 96.0;

/// Twenty glyphs, which fit the colour page alone and overflow it beside
/// [`LOWER`].
const UPPER: &str = "ABCDEFGHIJKLMNOPQRST";
const LOWER: &str = "abcdefghijklmnopqrst";

/// Ten glyphs neither [`UPPER`] nor [`LOWER`] draws.
const DIGITS: &str = "0123456789";

/// Frames a window stays idle while the other draws: more than the 128
/// frames Skia lets an atlas go unused (`kAtlasRecentlyUsedCount`), an age
/// past which a rule of age-out eviction would take the idle window's glyphs.
const IDLE_FRAMES: u32 = 200;

/// The side of each window, in pixels.
const SIDE: u32 = 128;

/// A device whose pages grow to the atlas's own cap.
const GROWABLE: u32 = 8192;

/// A device whose colour page starts at its limit and cannot grow.
const COLOUR_PAGE_AT_ITS_LIMIT: u32 = 256;

/// Windows of one no-op context, sharing its glyph atlas, and the fonts their
/// scenes are shaped with: one collection, so a glyph drawn twice has one key.
struct SharedAtlas {
    context: GpuContext,
    factory: crate::SurfaceFactory,
    fonts: FontCollection,
    refused: RefusedCalls,
    mint: SlotMint,
    next_window_id: std::ffi::c_ulong,
}

/// A window slot of [`SharedAtlas`], and the stamp of its latest frame.
struct Window {
    slot: SlotId,
    frame: FrameStamp,
    shown: Arc<FakeWindow>,
}

impl SharedAtlas {
    fn new(max_texture_dimension_2d: u32) -> Self {
        let display: Arc<dyn flui_platform::DisplayConnection> =
            Arc::new(crate::testing::FakeDisplay);
        let instance = crate::testing::noop_instance(&display);
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .expect("the no-op backend has an adapter");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("Shared Glyph Atlas Test Device"),
            required_limits: wgpu::Limits {
                max_texture_dimension_2d,
                ..wgpu::Limits::default()
            },
            ..Default::default()
        }))
        .expect("the no-op adapter gives a device under these limits");
        let context = GpuContext::from_device(
            instance.clone(),
            adapter,
            device,
            queue,
            DeviceRecipe::Offscreen(wgpu::Features::empty()),
        );
        let refused = RefusedCalls::of(context.domain.device());
        Self {
            context,
            factory: crate::SurfaceFactory::new(instance, display),
            fonts: FontCollection::new(),
            refused,
            mint: SlotMint::default(),
            next_window_id: 1,
        }
    }

    /// A window slot whose acquisitions answer `answers`.
    fn window(&mut self, answers: impl Into<AcquireScript>) -> Window {
        let shown = Arc::new(FakeWindow::new(self.next_window_id));
        self.next_window_id += 1;
        let surface = self
            .factory
            .create(Arc::<FakeWindow>::clone(&shown))
            .expect("the no-op backend makes a surface for any window");
        let slot = self.mint.mint().expect("a slot id");
        self.context
            .insert(
                slot,
                super::ContextSlot::Window(Box::new(
                    crate::surface::slot::WindowSlot::configured_without_capabilities(
                        surface,
                        (SIDE, SIDE),
                        answers,
                    ),
                )),
            )
            .expect("the slot's index is free");
        Window {
            slot,
            frame: drawn_frame(),
            shown,
        }
    }

    /// A scene of [`glyphs`] over the fixture's fonts.
    fn glyphs(&self, text: &str) -> Scene {
        glyphs(&self.fonts, text)
    }

    /// Draws the next frame of `window` and answers what the atlas did
    /// during it.
    fn draw(&mut self, window: &mut Window, scene: &Scene, damage: DamageRegion) -> GlyphChurn {
        let before = self.churn();
        window.frame.epoch = window.frame.epoch.next();
        let answered = self.context.render_window(
            window.slot,
            window.frame,
            scene,
            damage,
            flui_layer::TrackTime::REST,
        );
        assert!(
            matches!(answered, Ok(PresentOutcome::Presented)),
            "{answered:?}"
        );
        // wgpu's no-op adapter presents to no surface, so it refuses each
        // configure; any other refusal is a call of the frame.
        let refused: Vec<String> = self
            .refused
            .take()
            .into_iter()
            .filter(|refusal| !refusal.contains("In Surface::configure"))
            .collect();
        assert_eq!(refused, Vec::<String>::new(), "wgpu refused a call");
        let after = self.churn();
        GlyphChurn {
            misses: after.misses - before.misses,
            evictions: after.evictions - before.evictions,
            mask_grows: after.mask_grows - before.mask_grows,
            color_grows: after.color_grows - before.color_grows,
            frames: after.frames - before.frames,
        }
    }

    /// Draws `scene` in `window` until its frame replays a recording the
    /// context keeps: the frames that admit it record it.
    fn keep_a_recording(&mut self, window: &mut Window, scene: &Scene) {
        for _ in 0..=DRAWS_TO_ADMIT {
            let _ = self.draw(window, scene, full());
            if self.recorded(window) == (0, 1) {
                return;
            }
        }
        panic!("the window's frame replays no recording");
    }

    /// The chunks `window`'s latest frame recorded, and the recordings it
    /// replayed.
    fn recorded(&self, window: &Window) -> (u64, u64) {
        let counters = self.context.slot_counters(window.slot);
        (counters.chunks_recorded, counters.recording_cache_hits)
    }

    fn churn(&self) -> GlyphChurn {
        self.context.glyph_churn().unwrap_or_default()
    }
}

/// A scene that draws each glyph of `text`, shaped over `fonts`, at the
/// origin, one over the other, so all of them stand inside the window.
fn glyphs(fonts: &FontCollection, text: &str) -> Scene {
    let mut text_context = TextContext::new(fonts);
    let mut canvas = Canvas::new();
    for glyph in text.chars() {
        let mut painter = TextPainter::new()
            .with_text(
                TextSpan::new(glyph.to_string()).with_style(
                    TextStyle::new()
                        .with_font_size(FIELD_SIZE)
                        .with_color(Color::BLACK),
                ),
            )
            .with_text_direction(TextDirection::Ltr);
        painter
            .layout(&mut text_context, 0.0, f64::from(SIDE))
            .expect("the fixture's layout inputs are valid");
        painter.paint(&mut canvas, Offset::ZERO);
    }
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

fn full() -> DamageRegion {
    DamageRegion::Full(flui_layer::FullReason::FirstFrame)
}

/// A square in the window's far corner, which no glyph reaches.
fn blank() -> Scene {
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(120.0, 120.0, 4.0, 4.0),
        &Paint::fill(Color::rgb(255, 0, 0)).with_anti_alias(false),
    );
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

/// The damage of a partial frame over [`blank`]'s square.
fn corner() -> DamageRegion {
    DamageRegion::Region(flui_layer::Region::new(
        flui_layer::DamageRect::try_enclosing(
            Rect::from_ltrb(120.0, 120.0, 124.0, 124.0),
            (SIDE, SIDE),
        )
        .expect("a finite rect")
        .expect("a rect on the surface"),
    ))
}

/// Two windows alternate frames whose glyphs overflow the page together and
/// fit it apart. The first frame that needs room grows the page, so no glyph
/// is evicted and none is rasterized a second time.
///
/// Red-check: evict every glyph the current frame has not used before
/// growing, and B's first frame evicts A's glyphs instead of growing the
/// page, and the later frames of either window rasterize the glyphs the
/// other's frame evicted.
#[test]
fn two_windows_whose_glyphs_overflow_a_page_together_grow_it_once_and_rasterize_each_glyph_once() {
    let mut atlas = SharedAtlas::new(GROWABLE);
    let mut a = atlas.window(ScriptedAcquire::Success);
    let mut b = atlas.window(ScriptedAcquire::Success);
    let upper = atlas.glyphs(UPPER);
    let lower = atlas.glyphs(LOWER);

    let first = atlas.draw(&mut a, &upper, full());
    assert_eq!(
        (first.misses, first.color_grows),
        (20, 0),
        "A's glyphs fit the page alone"
    );
    let second = atlas.draw(&mut b, &lower, full());
    assert_eq!(
        (second.misses, second.evictions, second.color_grows),
        (20, 0, 1),
        "B's frame grows the page and evicts none of A's glyphs"
    );
    for round in 0..8 {
        assert_eq!(
            atlas.draw(&mut a, &upper, full()).misses,
            0,
            "round {round}: A's glyphs survived B's frame"
        );
        assert_eq!(
            atlas.draw(&mut b, &lower, full()).misses,
            0,
            "round {round}: B's glyphs survived A's frame"
        );
    }
    let churn = atlas.churn();
    assert_eq!(
        (churn.misses, churn.evictions, churn.color_grows),
        (40, 0, 1),
        "each glyph rasterized once, and the page grew once"
    );
}

/// Each window keeps a recording of its glyphs, and the other window's
/// frames that rasterize glyphs of their own do not take it: below the page
/// limit a miss grows the page and evicts nothing, and only an eviction
/// retires the recordings the context keeps. Window A stays idle for many
/// of B's frames first, so a glyph's age plays no part either.
///
/// Red-check: evict before growing every glyph that went unused for 128
/// frames, and B's first frame of its own glyphs evicts A's, which retires
/// A's recording, so A records its frame again and rasterizes its glyphs;
/// evict every glyph the current frame has not used, and B's first frame
/// does the same.
#[test]
fn the_recordings_each_window_keeps_survive_the_other_windows_misses_below_the_page_limit() {
    let mut atlas = SharedAtlas::new(GROWABLE);
    let mut a = atlas.window(ScriptedAcquire::Success);
    let mut b = atlas.window(ScriptedAcquire::Success);
    let upper = atlas.glyphs(UPPER);
    let lower = atlas.glyphs(LOWER);
    let digits = atlas.glyphs(DIGITS);
    let blank = blank();

    atlas.keep_a_recording(&mut a, &upper);
    let _ = atlas.draw(&mut b, &blank, full());
    for _ in 0..IDLE_FRAMES {
        let _ = atlas.draw(&mut b, &blank, corner());
    }
    let overflow = atlas.draw(&mut b, &lower, full());
    let replayed = atlas.draw(&mut a, &upper, full());
    assert_eq!(
        (atlas.recorded(&a), replayed.misses),
        ((0, 1), 0),
        "A replays the recording it kept before B's misses"
    );
    assert_eq!(
        (overflow.misses, overflow.evictions, overflow.color_grows),
        (20, 0, 1),
        "B's glyphs grew the page and evicted none of A's"
    );

    atlas.keep_a_recording(&mut b, &lower);
    let missed = atlas.draw(&mut a, &digits, full());
    assert_eq!(
        (missed.misses, missed.evictions),
        (10, 0),
        "A's new glyphs evict none of B's"
    );
    let replayed = atlas.draw(&mut b, &lower, full());
    assert_eq!(
        (atlas.recorded(&b), replayed.misses),
        ((0, 1), 0),
        "B replays the recording it kept before A's misses"
    );
}

/// On a device whose colour page cannot grow, B's frame needs room that A's
/// glyphs hold: it evicts them, oldest first, and drops none of its own. A
/// frame whose own glyphs overflow the page evicts none of them: it drops
/// the glyphs that do not fit for that frame, and they are not cached.
///
/// Red-check: drop a glyph at the limit instead of evicting, and B's glyphs
/// are dropped, so its next frame rasterizes them again; evict the current
/// frame's glyphs too, and the overflowing frame evicts the glyphs it drew.
#[test]
fn at_the_page_limit_a_frame_evicts_older_glyphs_and_drops_only_what_its_own_glyphs_leave_no_room_for()
 {
    let mut atlas = SharedAtlas::new(COLOUR_PAGE_AT_ITS_LIMIT);
    let mut a = atlas.window(ScriptedAcquire::Success);
    let mut b = atlas.window(ScriptedAcquire::Success);
    let upper = atlas.glyphs(UPPER);
    let lower = atlas.glyphs(LOWER);

    let first = atlas.draw(&mut a, &upper, full());
    assert_eq!((first.misses, first.evictions), (20, 0));
    let second = atlas.draw(&mut b, &lower, full());
    assert_eq!(
        (second.misses, second.color_grows),
        (20, 0),
        "the page is at its limit"
    );
    assert!(second.evictions > 0, "B evicts A's glyphs: {second:?}");
    assert_eq!(
        atlas.draw(&mut b, &lower, full()).misses,
        0,
        "every glyph of B's frame was placed"
    );

    let mut atlas = SharedAtlas::new(COLOUR_PAGE_AT_ITS_LIMIT);
    let mut alone = atlas.window(ScriptedAcquire::Success);
    let both = atlas.glyphs(&format!("{UPPER}{LOWER}"));
    let overflow = atlas.draw(&mut alone, &both, full());
    assert_eq!(
        (overflow.misses, overflow.evictions, overflow.color_grows),
        (40, 0, 0),
        "a frame evicts none of the glyphs it drew"
    );
    assert!(
        atlas.draw(&mut alone, &both, full()).misses > 0,
        "the glyphs the page could not hold were dropped, not cached"
    );
}

/// A window frame whose suboptimal texture is presented, configured again
/// and presented once more runs two passes, each its own atlas frame, and
/// the second rasterizes nothing.
///
/// Red-check: close the atlas frame once per window frame instead of once
/// per pass, and the frame closes one atlas frame.
#[test]
fn a_window_frame_that_presents_twice_closes_an_atlas_frame_per_pass() {
    let mut atlas = SharedAtlas::new(GROWABLE);
    let mut a = atlas.window(AcquireScript::new(
        [ScriptedAcquire::Suboptimal],
        ScriptedAcquire::Success,
    ));
    let upper = atlas.glyphs(UPPER);

    let twice = atlas.draw(&mut a, &upper, full());
    assert_eq!(
        a.shown.announced_presents().len(),
        2,
        "the suboptimal texture, then the one after the configure"
    );
    assert_eq!(
        (twice.frames, twice.misses),
        (2, 20),
        "each pass closes an atlas frame, and the second rasterizes nothing"
    );
}

/// A context on the machine's adapter whose glyph pages cannot pass
/// `max_texture_dimension_2d` texels, or `None` where no adapter answers and
/// none is required.
fn adapter_context_or_skip(max_texture_dimension_2d: u32) -> Option<GpuContext> {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle().with_env());
    let recipe = DeviceRecipe::Offscreen(wgpu::Features::DUAL_SOURCE_BLENDING);
    let adapter = match pollster::block_on(recipe.adapter(&instance, None)) {
        Ok(adapter) => adapter,
        Err(error) => {
            crate::tests::support::resolve_unavailable_gpu(
                &error.to_string(),
                crate::tests::support::is_gpu_required(),
            );
            return None;
        }
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("Shared Glyph Atlas Readback Device"),
        required_features: adapter.features() & wgpu::Features::DUAL_SOURCE_BLENDING,
        required_limits: wgpu::Limits {
            max_texture_dimension_2d,
            ..wgpu::Limits::default()
        },
        ..Default::default()
    }))
    .expect("the adapter gives a device under a lower texture limit");
    Some(GpuContext::from_device(
        instance, adapter, device, queue, recipe,
    ))
}

/// Draws `scene` into offscreen `slot` of `context`, submitting the frame and
/// reading nothing back.
fn draw_offscreen(context: &mut GpuContext, slot: SlotId, scene: &Scene) {
    let answered = context.render(
        slot,
        drawn_frame(),
        scene,
        full(),
        flui_layer::TrackTime::REST,
    );
    assert!(
        matches!(answered, Ok(PresentOutcome::Presented)),
        "{answered:?}"
    );
}

/// At the page limit B's frame evicts the glyphs A's frame drew and writes
/// its own into their texels, before the GPU is known to have run A's
/// frame. wgpu runs that write at the next submit, after every earlier
/// submission, so A's frame samples the texels it was recorded against:
/// read back after B's frame, A's pixels equal A's frame drawn on a context
/// of its own.
///
/// Red-check: write an evicted slot's new glyph into the page before the
/// submission that read its old glyph has run, and A's pixels show B's
/// glyphs. No change to the engine can make wgpu do that: the test holds the
/// adapter it runs on to wgpu's queue order.
#[test]
fn at_the_page_limit_an_earlier_frames_pixels_keep_the_glyphs_a_later_frame_evicted() {
    let Some(mut alone) = adapter_context_or_skip(COLOUR_PAGE_AT_ITS_LIMIT) else {
        return;
    };
    let Some(mut shared) = adapter_context_or_skip(COLOUR_PAGE_AT_ITS_LIMIT) else {
        return;
    };
    let fonts = FontCollection::new();
    let upper = glyphs(&fonts, UPPER);
    let lower = glyphs(&fonts, LOWER);
    let mut mint = SlotMint::default();
    let a = mint.mint().expect("a slot id");
    let b = mint.mint().expect("a slot id");
    for (context, slots) in [(&mut alone, &[a][..]), (&mut shared, &[a, b][..])] {
        for &slot in slots {
            context
                .attach_offscreen(slot, (SIDE, SIDE), wgpu::TextureFormat::Rgba8Unorm)
                .expect("the slot attaches");
        }
    }

    draw_offscreen(&mut alone, a, &upper);
    let reference = alone.read_slot(a).expect("A reads back");
    assert!(
        reference
            .as_chunks::<4>()
            .0
            .iter()
            .any(|pixel| pixel[3] > 0),
        "precondition: A's frame draws its glyphs"
    );

    draw_offscreen(&mut shared, a, &upper);
    let before = shared.glyph_churn().unwrap_or_default();
    draw_offscreen(&mut shared, b, &lower);
    let after = shared.glyph_churn().unwrap_or_default();
    assert!(
        after.evictions > before.evictions,
        "precondition: B's frame evicts A's glyphs at the limit: {after:?}"
    );
    assert!(
        shared.read_slot(a).expect("A reads back") == reference,
        "A's frame sampled the glyphs it was recorded against"
    );
}
