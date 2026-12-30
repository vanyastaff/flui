//! Pixels of the focus ring `RenderInteractive` paints inside the control it marks.
//!
//! A control fills a 24 by 24 surface, the least target size of WCAG 2.2's 2.5.8, with one
//! colour. A row reads every pixel of the surface without a ring, gives the control the ring a
//! visible focus sets, reads again, then takes the ring off, as a blur does, and reads a third
//! time. Its middle row and middle column cross all four sides of the ring and the middle it
//! leaves alone: with one logical pixel to a device pixel and bands of whole pixels, each of their
//! pixels is one band's colour or the control's, the outer band within its width of an edge, the
//! inner band within the next pixels, and the control's own colour inside both.
//!
//! The ring must meet WCAG 2.2's focus appearance (success criterion 2.4.13) on what it marks:
//! the pixels whose colour changes between the unfocused and the focused state by a contrast of
//! 3:1 or more cover at least the area of a 2 px band along the control's edge, counted over the
//! whole surface read back.
//!
//! It lives in the facade for the reason `composited_layer_update_readback` does: it needs both
//! the render pipeline and `flui_engine::HeadlessRenderer`.

use flui_engine::HeadlessRenderer;
use flui_foundation::RenderId;
use flui_foundation::geometry::Size;
use flui_interaction::pointer::HitTestBehavior;
use flui_objects::{
    FocusRingStyle, RenderColoredBox, RenderInteractive, RenderListener, SurfaceOutline,
};
use flui_painting::styling::Color;
use flui_rendering::{
    RenderUpdateImpact,
    constraints::BoxConstraints,
    layout::Mounted,
    pipeline::PipelineOwner,
    testing::{SceneHost, box_node, tree},
};

/// The surface's side, in device pixels; one logical pixel is one device pixel.
const SIDE: usize = 24;
/// How far a channel may stray from its expected value: an 8-bit colour through floating point
/// rounds either way.
const TOLERANCE: u8 = 2;
/// The least contrast between a pixel's focused and unfocused colour (WCAG 2.2, 2.4.13).
const FOCUS_CONTRAST: f64 = 3.0;
/// The pixels of a 2 px band along the surface's edge: the least area of changed pixels WCAG 2.2's
/// focus appearance (2.4.13) asks of a focus indicator.
const PERIMETER_AREA: usize = SIDE * SIDE - (SIDE - 4) * (SIDE - 4);

type Pixel = [u8; 4];

/// The pixels of the middle row, left to right, then of the middle column, top to bottom.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Cross {
    row: [Pixel; SIDE],
    column: [Pixel; SIDE],
}

impl Cross {
    /// A cross whose pixel at distance `d` from the nearer edge is `at(d)`, on both lines.
    fn from_edge_distance(at: impl Fn(usize) -> Pixel) -> Self {
        let line = std::array::from_fn(|p| at(p.min(SIDE - 1 - p)));
        Self {
            row: line,
            column: line,
        }
    }

    fn pixels(&self) -> impl Iterator<Item = Pixel> + '_ {
        self.row.iter().chain(&self.column).copied()
    }
}

/// Every pixel of the surface, row by row.
#[derive(Debug, Clone, PartialEq)]
struct Surface(Vec<Pixel>);

impl Surface {
    /// The middle row and the middle column.
    fn cross(&self) -> Cross {
        let pixel = |x: usize, y: usize| self.0[y * SIDE + x];
        Cross {
            row: std::array::from_fn(|x| pixel(x, SIDE / 2)),
            column: std::array::from_fn(|y| pixel(SIDE / 2, y)),
        }
    }
}

/// What a control with no ring is configured with.
fn plain() -> RenderInteractive {
    RenderInteractive::new(RenderListener::new(HitTestBehavior::Opaque))
}

/// A control of one colour filling the surface, its renderer and its scene.
struct Screen {
    owner: PipelineOwner,
    scene: SceneHost,
    control: RenderId,
    renderer: HeadlessRenderer,
}

impl Screen {
    /// Mounts a control with no ring over a box of `fill`.
    fn new(fill: Pixel) -> Self {
        // No skip without an adapter: a readback that passes without one proves nothing.
        let renderer =
            pollster::block_on(HeadlessRenderer::try_new()).expect("a GPU adapter for readback");
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let side = SIDE as f64;
        let (root, registry) = tree::mount(
            &mut owner,
            box_node(Mounted::new(plain()))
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

    /// Runs a frame and reads every pixel of the surface, row by row.
    fn sample(&mut self) -> Surface {
        let layers = self
            .scene
            .run_frame(&mut self.owner)
            .expect("a control frame")
            .expect("the frame paints");
        let side = u32::try_from(SIDE).expect("the surface side fits a u32");
        let pixels = self
            .renderer
            .render_layer_tree(&layers, (side, side))
            .expect("the control readback");
        let (pixels, rest) = pixels.as_chunks::<4>();
        assert!(rest.is_empty(), "the readback is whole RGBA pixels");
        let pixels: Vec<Pixel> = pixels.to_vec();
        assert_eq!(pixels.len(), SIDE * SIDE, "one pixel per device pixel");
        Surface(pixels)
    }

    /// Sets the control's ring, which marks paint and nothing else.
    fn set_ring(&mut self, ring: Option<FocusRingStyle>) {
        let impact = self
            .owner
            .update_render_object::<Mounted<RenderInteractive>>(self.control, |control| {
                control.update(
                    &mut plain()
                        .with_focus_ring(ring.map(|ring| (ring, SurfaceOutline::RECTANGLE))),
                )
            });
        assert_eq!(
            impact,
            Some(RenderUpdateImpact::PAINT),
            "the labelled RenderInteractive marks paint only"
        );
    }
}

/// Whether `actual` is `expected` within `TOLERANCE` on every channel.
fn near(actual: Pixel, expected: Pixel) -> bool {
    actual
        .iter()
        .zip(expected)
        .all(|(actual, expected)| actual.abs_diff(expected) <= TOLERANCE)
}

fn assert_cross(actual: &Surface, expected: &Cross, case: &str) {
    let actual = actual.cross();
    assert!(
        actual
            .pixels()
            .zip(expected.pixels())
            .all(|(actual, expected)| near(actual, expected)),
        "{case}: read {actual:?}, expected {expected:?}"
    );
}

/// The WCAG contrast ratio of two opaque pixels: `(L1 + 0.05) / (L2 + 0.05)` of their relative
/// luminances, the lighter over the darker.
fn contrast(a: Pixel, b: Pixel) -> f64 {
    let luminance =
        |pixel: Pixel| f64::from(Color::rgba(pixel[0], pixel[1], pixel[2], 255).luminance());
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// One control: what it is, its fill, the ring a focus gives it and the colours the two bands
/// paint.
struct Case {
    name: String,
    fill: Pixel,
    ring: FocusRingStyle,
    outer: Pixel,
    inner: Pixel,
}

impl Case {
    /// The cross the focused control shows: the outer band along each edge, the inner band
    /// within it, the fill inside both.
    fn focused(&self) -> Cross {
        let outer = band_pixels(self.ring.outer_band());
        let inner = band_pixels(self.ring.inner_band());
        Cross::from_edge_distance(|d| {
            if d < outer {
                self.outer
            } else if d < outer + inner {
                self.inner
            } else {
                self.fill
            }
        })
    }
}

/// A band's width in whole device pixels, at one device pixel to a logical pixel.
fn band_pixels(width: f64) -> usize {
    assert!(
        width.fract() == 0.0 && (0.0..=4.0).contains(&width),
        "a band of {width} logical pixels does not cover whole pixels of the surface"
    );
    width as usize
}

/// The ring paints its outer and inner band along all four sides and leaves the middle alone;
/// the pixels whose colour it changes by the focus contrast cover a 2 px band along the edge; a
/// blur takes the whole ring off.
fn the_ring_marks_the_focused_control(case: &Case) {
    let mut mounted = Screen::new(case.fill);
    let unfocused = mounted.sample();
    assert_cross(
        &unfocused,
        &Cross::from_edge_distance(|_| case.fill),
        &format!("{}, without a ring", case.name),
    );

    mounted.set_ring(Some(case.ring));
    let focused = mounted.sample();
    assert_cross(
        &focused,
        &case.focused(),
        &format!("{}, with the ring", case.name),
    );
    let changed = unfocused
        .0
        .iter()
        .zip(&focused.0)
        .filter(|&(&before, &after)| contrast(before, after) >= FOCUS_CONTRAST)
        .count();
    assert!(
        changed >= PERIMETER_AREA,
        "{}: {changed} pixels change by {FOCUS_CONTRAST}:1 or more, fewer than the \
         {PERIMETER_AREA} of a 2 px band along the control's edge",
        case.name
    );

    mounted.set_ring(None);
    assert_cross(
        &mounted.sample(),
        &unfocused.cross(),
        &format!("{}, after the blur", case.name),
    );
}

const WHITE: Pixel = [255, 255, 255, 255];
const BLACK: Pixel = [0, 0, 0, 255];
/// A mid grey, between the built-in ring's two bands.
const GREY: Pixel = [128, 128, 128, 255];

/// The built-in ring over a light, a dark and a mid-grey control: its black band shows on the
/// light one, its white band on the dark one, and both on the grey one.
fn the_built_in_ring_shows_on_light_dark_and_grey_controls() {
    for (shade, fill) in [("white", WHITE), ("black", BLACK), ("grey", GREY)] {
        the_ring_marks_the_focused_control(&Case {
            name: format!("the built-in ring on a {shade} control"),
            fill,
            ring: FocusRingStyle::BUILT_IN,
            outer: BLACK,
            inner: WHITE,
        });
    }
}

/// A ring in two colours of its own and bands of other widths, as a theme sets one: a 3 px outer
/// band and a 2 px inner band.
fn a_themed_ring_paints_its_own_colours_and_widths() {
    let outer = [103, 80, 164, 255];
    let inner = [255, 251, 254, 255];
    the_ring_marks_the_focused_control(&Case {
        name: "a themed ring".to_owned(),
        fill: [234, 221, 255, 255],
        ring: FocusRingStyle {
            outer: Color::rgba(outer[0], outer[1], outer[2], outer[3]),
            inner: Color::rgba(inner[0], inner[1], inner[2], inner[3]),
            outer_width: 3.0,
            inner_width: 2.0,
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
                "a_themed_ring_paints_its_own_colours_and_widths",
                a_themed_ring_paints_its_own_colours_and_widths,
            ),
        ],
    );
}
