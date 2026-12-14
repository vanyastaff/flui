//! Pixels of the focus ring `RenderInteractive` paints inside the control it marks.
//!
//! A control fills a 16 by 16 surface with one colour. A row samples three pixels of its middle
//! row: one in the outer band, one in the inner band and one in the middle, which the ring never
//! covers. It reads the control without a ring, gives it the ring a visible focus sets, reads
//! again, then takes the ring off, as a blur does, and reads a third time. With one logical pixel
//! to a device pixel and bands of whole pixels, each sample is one band's colour.
//!
//! The ring must be visible on what it marks: the pixels the ring changes reach a contrast of at
//! least 3:1 between the focused and the unfocused state in one band, the focus appearance WCAG
//! 2.2 asks for (success criterion 2.4.13), measured on the pixels read back.
//!
//! It lives in the facade for the reason `composited_layer_update_readback` does: it needs both
//! the render pipeline and `flui_engine::HeadlessRenderer`.

use flui_engine::HeadlessRenderer;
use flui_foundation::RenderId;
use flui_foundation::geometry::Size;
use flui_interaction::pointer::HitTestBehavior;
use flui_objects::{FocusRingStyle, RenderColoredBox, RenderInteractive, RenderListener};
use flui_painting::styling::Color;
use flui_rendering::{
    RenderUpdateImpact,
    constraints::BoxConstraints,
    pipeline::PipelineOwner,
    testing::{SceneHost, box_node, tree},
};

/// The surface's side, in device pixels; one logical pixel is one device pixel.
const SIDE: u32 = 16;
/// A pixel of the outer band, along the control's edge.
const OUTER: usize = 0;
/// A pixel of the inner band, inside the outer one.
const INNER: usize = 2;
/// A pixel in the middle of the control, which the ring leaves alone.
const MIDDLE: usize = 8;
/// How far a channel may stray from its expected value: an 8-bit colour through floating point
/// rounds either way.
const TOLERANCE: u8 = 2;
/// The least contrast between a band's focused and unfocused pixels (WCAG 2.2, 2.4.13).
const FOCUS_CONTRAST: f64 = 3.0;

/// The RGBA pixels at `OUTER`, `INNER` and `MIDDLE` of the middle row, in that order.
type Samples = [[u8; 4]; 3];

/// A control of one colour filling the surface, its renderer and its scene.
struct Mounted {
    owner: PipelineOwner,
    scene: SceneHost,
    control: RenderId,
    renderer: HeadlessRenderer,
}

impl Mounted {
    /// Mounts a control with no ring over a box of `fill`.
    fn new(fill: [u8; 4]) -> Self {
        // No skip without an adapter: a readback that passes without one proves nothing.
        let renderer =
            pollster::block_on(HeadlessRenderer::try_new()).expect("a GPU adapter for readback");
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let side = f64::from(SIDE);
        let (root, registry) = tree::mount(
            &mut owner,
            box_node(RenderInteractive::new(RenderListener::new(
                None,
                HitTestBehavior::Opaque,
            )))
            .label("control")
            .child(box_node(RenderColoredBox::new(
                fill.map(|channel| f32::from(channel) / 255.0),
                Size::new(side, side),
            ))),
        );
        owner.set_root_id(Some(root));
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(side, side))));
        let control = registry.get("control").expect("the control is labelled");
        Self {
            owner,
            scene: SceneHost::new(),
            control,
            renderer,
        }
    }

    /// Runs a frame and reads the pixels at `OUTER`, `INNER` and `MIDDLE` of the middle row.
    fn sample(&mut self) -> Samples {
        let layers = self
            .scene
            .run_frame(&mut self.owner)
            .expect("a control frame")
            .expect("the frame paints");
        let pixels = self
            .renderer
            .render_layer_tree(&layers, (SIDE, SIDE))
            .expect("the control readback");
        let row = (SIDE / 2) as usize * SIDE as usize;
        [OUTER, INNER, MIDDLE].map(|x| {
            let at = (row + x) * 4;
            <[u8; 4]>::try_from(&pixels[at..at + 4]).expect("an RGBA pixel")
        })
    }

    /// Sets the control's ring, which marks paint and nothing else.
    fn set_ring(&mut self, ring: Option<FocusRingStyle>) {
        let impact = self
            .owner
            .update_render_object::<RenderInteractive>(self.control, |control| {
                control.set_focus_ring(ring)
            });
        assert_eq!(
            impact,
            Some(RenderUpdateImpact::PAINT),
            "the labelled RenderInteractive marks paint only"
        );
    }
}

/// Whether `actual` is `expected` within `TOLERANCE` on every channel.
fn near(actual: [u8; 4], expected: [u8; 4]) -> bool {
    actual
        .iter()
        .zip(expected)
        .all(|(actual, expected)| actual.abs_diff(expected) <= TOLERANCE)
}

fn assert_pixels(actual: Samples, expected: Samples, case: &str) {
    assert!(
        actual
            .iter()
            .zip(expected)
            .all(|(&actual, expected)| near(actual, expected)),
        "{case}: the outer band, inner band and middle read {actual:?}, expected {expected:?}"
    );
}

/// The WCAG contrast ratio of two opaque pixels: `(L1 + 0.05) / (L2 + 0.05)` of their relative
/// luminances, the lighter over the darker.
fn contrast(a: [u8; 4], b: [u8; 4]) -> f64 {
    let luminance =
        |pixel: [u8; 4]| f64::from(Color::rgba(pixel[0], pixel[1], pixel[2], 255).luminance());
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// One control: its fill, the ring a focus gives it, and the colours the two bands paint.
struct Case {
    name: &'static str,
    fill: [u8; 4],
    ring: FocusRingStyle,
    outer: [u8; 4],
    inner: [u8; 4],
}

/// The ring paints its outer and inner band over the control and leaves its middle alone; the
/// pixels it changes reach the focus contrast in one band; a blur takes the whole ring off.
fn the_ring_marks_the_focused_control(case: &Case) {
    let mut mounted = Mounted::new(case.fill);
    let unfocused = mounted.sample();
    assert_pixels(
        unfocused,
        [case.fill; 3],
        &format!("{}, without a ring", case.name),
    );

    mounted.set_ring(Some(case.ring));
    let focused = mounted.sample();
    assert_pixels(
        focused,
        [case.outer, case.inner, case.fill],
        &format!("{}, with the ring", case.name),
    );
    let best = [0, 1]
        .map(|band| contrast(focused[band], unfocused[band]))
        .into_iter()
        .fold(0.0, f64::max);
    assert!(
        best >= FOCUS_CONTRAST,
        "{}: the ring's bands reach {best:.2}:1 against the unfocused control, under \
         {FOCUS_CONTRAST}:1",
        case.name
    );

    mounted.set_ring(None);
    assert_pixels(
        mounted.sample(),
        unfocused,
        &format!("{}, after the blur", case.name),
    );
}

const WHITE: [u8; 4] = [255, 255, 255, 255];
const BLACK: [u8; 4] = [0, 0, 0, 255];
/// A mid grey, between the built-in ring's two bands.
const GREY: [u8; 4] = [128, 128, 128, 255];

/// The built-in ring over a light, a dark and a mid-grey control: its black band shows on the
/// light one, its white band on the dark one, and both on the grey one.
fn the_built_in_ring_shows_on_light_dark_and_grey_controls() {
    for fill in [WHITE, BLACK, GREY] {
        the_ring_marks_the_focused_control(&Case {
            name: "the built-in ring",
            fill,
            ring: FocusRingStyle::BUILT_IN,
            outer: BLACK,
            inner: WHITE,
        });
    }
}

/// A ring in two colours of its own, as a theme sets one.
fn a_themed_ring_paints_its_own_colours() {
    let outer = [103, 80, 164, 255];
    let inner = [255, 251, 254, 255];
    the_ring_marks_the_focused_control(&Case {
        name: "a themed ring",
        fill: [234, 221, 255, 255],
        ring: FocusRingStyle {
            outer: Color::rgba(outer[0], outer[1], outer[2], outer[3]),
            inner: Color::rgba(inner[0], inner[1], inner[2], inner[3]),
            ..FocusRingStyle::BUILT_IN
        },
        outer,
        inner,
    });
}

#[test]
#[ignore = "needs a GPU adapter; CI's `test` job runs it with `--run-ignored all`"]
fn focus_indicator_is_painted() {
    crate::run_rows(
        "focus_indicator_is_painted",
        &[
            (
                "the_built_in_ring_shows_on_light_dark_and_grey_controls",
                the_built_in_ring_shows_on_light_dark_and_grey_controls,
            ),
            (
                "a_themed_ring_paints_its_own_colours",
                a_themed_ring_paints_its_own_colours,
            ),
        ],
    );
}
