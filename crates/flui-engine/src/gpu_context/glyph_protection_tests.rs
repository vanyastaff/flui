//! Each shown slot keeps the glyphs its latest submitted frame drew while
//! another slot draws on the shared atlas (ADR-0305 §1, ADR-0067).
//!
//! The glyphs are drawn above the mask size, so each lands on the colour page
//! as a distance field at one canonical size: the page starts 256 texels on a
//! side and holds about 33 of them, so 20 fit alone and two sets of 20 do not.

use flui_foundation::TextDirection;
use flui_foundation::geometry::Offset;
use flui_layer::{DamageRegion, Scene, SceneBuilder};
use flui_painting::{
    Canvas, FontCollection, TextContext, TextPainter,
    styling::Color,
    typography::{TextSpan, TextStyle},
};

use super::GpuContext;
use super::tests::{context_or_skip, drawn_frame};
use crate::executor::{RasterBackend, SlotId, SlotMint};

/// A font size past the mask route, so every glyph is a field on the colour page.
const FIELD_SIZE: f64 = 96.0;

/// Twenty glyphs, which fit the colour page alone and overflow it beside
/// [`LOWER`].
const UPPER: &str = "ABCDEFGHIJKLMNOPQRST";
const LOWER: &str = "abcdefghijklmnopqrst";

/// A scene that draws each glyph of `text` at the origin, one over the
/// other, so all of them stand inside a small slot's target.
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
            .layout(&mut text_context, 0.0, 256.0)
            .expect("the fixture's layout inputs are valid");
        painter.paint(&mut canvas, Offset::ZERO);
    }
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

/// Two offscreen slots on one context, sharing its glyph atlas, and the
/// fonts their scenes are shaped with: one collection, so a glyph drawn
/// twice has one key.
struct TwoSlots {
    context: GpuContext,
    fonts: FontCollection,
    a: SlotId,
    b: SlotId,
}

impl TwoSlots {
    fn new() -> Option<Self> {
        let mut context = context_or_skip()?;
        let mut mint = SlotMint::default();
        let [a, b] = [(); 2].map(|()| mint.mint().expect("a slot id"));
        for slot in [a, b] {
            context
                .attach_offscreen(slot, (128, 128), wgpu::TextureFormat::Rgba8Unorm)
                .expect("the slot attaches");
        }
        Some(Self {
            context,
            fonts: FontCollection::new(),
            a,
            b,
        })
    }

    fn scene(&self, text: &str) -> Scene {
        glyphs(&self.fonts, text)
    }

    /// Draws `scene` in `slot` and answers how many glyphs the frame
    /// rasterized.
    fn misses_drawing(&mut self, slot: SlotId, scene: &Scene) -> u64 {
        let before = self.churn().misses;
        self.context
            .render(
                slot,
                drawn_frame(),
                scene,
                DamageRegion::Full(flui_layer::FullReason::FirstFrame),
                flui_layer::TrackTime::REST,
            )
            .expect("the slot draws");
        self.churn().misses - before
    }

    fn churn(&self) -> crate::resources::glyph_atlas::GlyphChurn {
        self.context.glyph_churn().unwrap_or_default()
    }
}

/// Two slots alternate frames whose glyphs overflow the page together and
/// fit it apart. Each keeps what its latest frame drew while the other
/// draws, so the page grows once and no glyph is rasterized a second time.
///
/// Red-check: protect only the frame being drawn, as a single counter does,
/// and B's first frame evicts A's glyphs instead of growing the page; every
/// later frame of either slot rasterizes again.
#[test]
fn a_glyph_another_slot_drew_in_its_latest_frame_survives_and_is_rasterized_once() {
    let Some(mut slots) = TwoSlots::new() else {
        return;
    };
    let (a, b) = (slots.a, slots.b);
    let upper = slots.scene(UPPER);
    let lower = slots.scene(LOWER);

    assert_eq!(slots.misses_drawing(a, &upper), 20);
    assert_eq!(
        slots.churn().color_grows,
        0,
        "A's glyphs fit the page alone"
    );
    assert_eq!(slots.misses_drawing(b, &lower), 20);
    for round in 0..8 {
        assert_eq!(
            slots.misses_drawing(a, &upper),
            0,
            "round {round}: A's glyphs survived B's frame"
        );
        assert_eq!(
            slots.misses_drawing(b, &lower),
            0,
            "round {round}: B's glyphs survived A's frame"
        );
    }
    let churn = slots.churn();
    assert_eq!(churn.color_grows, 1, "the page grew once to hold both");
    assert_eq!(churn.evictions, 0, "no slot evicted the other's glyphs");
}

/// A slot's list holds each glyph its latest submitted frame drew once, and
/// its next frame replaces it: a glyph A stopped drawing is evicted by B's
/// frame rather than kept by the page growing.
///
/// Red-check: list a glyph each time a frame draws it and the first count is
/// 40; append each frame's list to the slot's instead of replacing it and A's
/// first glyphs stay protected, so B's frame grows the page.
#[test]
fn a_glyph_becomes_evictable_once_its_slot_submits_a_frame_without_it() {
    let Some(mut slots) = TwoSlots::new() else {
        return;
    };
    let (a, b) = (slots.a, slots.b);
    let upper_twice = slots.scene(&UPPER.repeat(2));
    let nothing = slots.scene("");
    let lower = slots.scene(LOWER);

    assert_eq!(slots.misses_drawing(a, &upper_twice), 20);
    assert_eq!(
        slots.context.slot_glyph_count(a),
        Some(20),
        "a glyph drawn twice is listed once"
    );
    assert_eq!(slots.misses_drawing(a, &nothing), 0);
    assert_eq!(
        slots.context.slot_glyph_count(a),
        Some(0),
        "the next frame replaces the list"
    );

    assert_eq!(slots.misses_drawing(b, &lower), 20);
    let churn = slots.churn();
    assert_eq!(churn.color_grows, 0, "B's glyphs took the room of A's");
    assert!(
        churn.evictions > 0,
        "B's frame evicted glyphs A no longer draws"
    );
    let upper = slots.scene(UPPER);
    assert!(
        slots.misses_drawing(a, &upper) > 0,
        "A rasterizes the glyphs it drew again"
    );
}

/// How a slot stops presenting.
#[derive(Debug, Clone, Copy)]
enum Leaving {
    Hidden,
    Detached,
}

/// A slot that is hidden or detached keeps nothing placed: the next frame of
/// another slot evicts its glyphs rather than growing the page.
///
/// Red-check: protect the lists of hidden slots too and the hidden case
/// grows the page.
#[test]
fn a_slot_that_stops_presenting_protects_no_glyph() {
    use crate::executor::SlotVisibility;

    for leaving in [Leaving::Hidden, Leaving::Detached] {
        let Some(mut slots) = TwoSlots::new() else {
            return;
        };
        let (a, b) = (slots.a, slots.b);
        let upper = slots.scene(UPPER);
        let lower = slots.scene(LOWER);

        assert_eq!(slots.misses_drawing(a, &upper), 20, "{leaving:?}");
        match leaving {
            Leaving::Hidden => slots.context.set_visibility(a, SlotVisibility::Hidden),
            Leaving::Detached => RasterBackend::detach(&mut slots.context, a),
        }
        assert_eq!(slots.misses_drawing(b, &lower), 20, "{leaving:?}");
        let churn = slots.churn();
        assert_eq!(
            churn.color_grows, 0,
            "{leaving:?}: B's glyphs took the room of A's"
        );
        assert!(
            churn.evictions > 0,
            "{leaving:?}: B's frame evicted A's glyphs"
        );
        if matches!(leaving, Leaving::Hidden) {
            slots.context.set_visibility(a, SlotVisibility::Shown);
            assert!(
                slots.misses_drawing(a, &upper) > 0,
                "A shown again rasterizes what B evicted"
            );
        }
    }
}

/// A frame that fails before its submit leaves its slot's list as the last
/// submitted frame left it: the slot still shows that frame, whose glyphs
/// another slot's frame keeps.
///
/// Red-check: take the failed frame's list, which draws nothing, and B's
/// frame evicts A's glyphs instead of growing the page.
#[test]
fn a_frame_that_fails_before_its_submit_keeps_the_list_of_the_last_submitted_frame() {
    let Some(mut slots) = TwoSlots::new() else {
        return;
    };
    let (a, b) = (slots.a, slots.b);
    let upper = slots.scene(UPPER);
    let nothing = slots.scene("");
    let lower = slots.scene(LOWER);

    assert_eq!(slots.misses_drawing(a, &upper), 20);
    slots.context.fail_next_frame();
    let failed = slots.context.render(
        a,
        drawn_frame(),
        &nothing,
        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
        flui_layer::TrackTime::REST,
    );
    assert!(failed.is_err(), "the injected fault fails the frame");
    assert_eq!(slots.context.slot_glyph_count(a), Some(20));

    assert_eq!(slots.misses_drawing(b, &lower), 20);
    assert_eq!(slots.churn().color_grows, 1, "A's glyphs stayed placed");
    assert_eq!(slots.misses_drawing(a, &upper), 0);
}

/// A list names each glyph by its node and the key the node held. Once the
/// atlas is reset and its nodes hold other glyphs, the list protects none of
/// them.
///
/// Red-check: stamp a listed node whatever key it holds now, and A's stale
/// list keeps B's previous glyphs, so B's next frame grows the page.
#[test]
fn a_list_protects_no_node_placed_again_under_another_key() {
    use flui_foundation::memory::MemoryPressureLevel;

    let Some(mut slots) = TwoSlots::new() else {
        return;
    };
    let (a, b) = (slots.a, slots.b);
    let upper = slots.scene(UPPER);
    let lower = slots.scene(LOWER);
    let others = slots.scene("uvwxyz0123456789#$%&");

    assert_eq!(slots.misses_drawing(a, &upper), 20);
    RasterBackend::reclaim(&mut slots.context, MemoryPressureLevel::Critical);
    assert_eq!(
        slots.misses_drawing(b, &lower),
        20,
        "the reset dropped every glyph and B's take A's nodes"
    );
    assert_eq!(slots.misses_drawing(b, &others), 20);
    let churn = slots.churn();
    assert_eq!(
        churn.color_grows, 0,
        "B's new glyphs took its old ones' room"
    );
}
