//! The window of a card by where it stands: facing the view, nearer, turned,
//! past an edge, behind the camera, at a bound.

use flui_foundation::geometry::Matrix4;
use flui_foundation::testing::goals::Goals;
use flui_layer::Motion;
use flui_painting::scene3d::CardScene3d;
use glam::DVec2;

use super::{CardView, CardWindow, ShownPart};

const SIDE: f64 = 4096.0;

/// A box of `width` × `height` logical units at `scale`, its camera 600 units
/// from the plane a card stands on.
fn view(width: u32, height: u32, scale: u32) -> CardView {
    CardView::of(
        &CardScene3d::new(),
        (f64::from(width), f64::from(height)),
        (width * scale, height * scale),
    )
}

fn window(size: (f64, f64), transform: &Matrix4, view: &CardView) -> Option<CardWindow> {
    let size = DVec2::new(size.0, size.1);
    let shown = ShownPart::of(size, transform, view)?;
    Some(CardWindow::over(shown, size, view, SIDE))
}

/// The texels of a logical unit on each axis.
fn density(window: &CardWindow, size: (f64, f64)) -> DVec2 {
    window.card / DVec2::new(size.0, size.1)
}

/// The largest length a unit along each axis is shown at, read by moving a
/// point of the card a thousandth of a unit over a grid of the whole card.
fn measured(size: (f64, f64), transform: &Matrix4, view: &CardView) -> DVec2 {
    const STEP: f64 = 1e-3;
    let to_clip = (view.clip_from_world * *transform).m;
    let shown = |u: f64, v: f64| {
        let (x, y) = (u - size.0 / 2.0, size.1 / 2.0 - v);
        let clip = |r: usize| to_clip[r] * x + to_clip[4 + r] * y + to_clip[12 + r];
        DVec2::new(clip(0), clip(1)) / clip(3) * view.px / 2.0
    };
    let mut most = DVec2::ZERO;
    for row in 0..=32 {
        for column in 0..=32 {
            let (u, v) = (
                size.0 * f64::from(column) / 32.0,
                size.1 * f64::from(row) / 32.0,
            );
            let at = shown(u, v);
            most = most.max(DVec2::new(
                (shown(u + STEP, v) - at).length(),
                (shown(u, v + STEP) - at).length(),
            ));
        }
    }
    most / STEP
}

#[test]
fn a_card_that_faces_the_view_has_the_scenes_own_scale() {
    for scale in 1..=3 {
        let view = view(400, 300, scale);
        let window = window((200.0, 100.0), &Matrix4::IDENTITY, &view).expect("shown");
        assert_eq!(window.texels(), (200 * scale, 100 * scale));
        assert_eq!(window.uv(), [1.0, 1.0, 0.0, 0.0]);
        assert_eq!(window.motion(), Motion::AtRest);
        assert!(!window.clamped);
    }
}

/// Every pose has a texel for each pixel of each axis and under 1.2 times that:
/// near, far, turned about one axis, about two, and rolled.
#[test]
fn a_card_has_a_texel_for_every_pixel_and_few_more() {
    let view = view(800, 600, 2);
    let size = (200.0, 120.0);
    let turn =
        |x: f64, y: f64| Matrix4::rotation_x(x.to_radians()) * Matrix4::rotation_y(y.to_radians());
    for (name, transform) in [
        ("near", Matrix4::translation(0.0, 0.0, 240.0)),
        ("far", Matrix4::translation(0.0, 0.0, -900.0)),
        ("about y", turn(0.0, 55.0)),
        ("about x", turn(-70.0, 0.0)),
        ("about both", turn(11.0, 58.0)),
        ("rolled", Matrix4::rotation_z(0.7) * turn(30.0, 0.0)),
        ("wide", Matrix4::scaling(1.7, 0.6, 1.0)),
    ] {
        let window = window(size, &transform, &view).expect("shown");
        let over = density(&window, size) / measured(size, &transform, &view);
        assert!(over.min_element() > 0.985, "{name}: {over}");
        assert!(over.max_element() < 1.21, "{name}: {over}");
        assert!(!window.clamped, "{name}");
        assert_eq!(window.motion(), Motion::Moving, "{name}");
    }
}

/// A camera close to a wide card shows a part of it: the window holds that part
/// at the density of the zoom, on multiples of 64 texels, and no more than the
/// view has room for.
#[test]
fn a_near_card_keeps_the_part_shown() {
    let view = view(400, 300, 1);
    let size = (2000.0, 1500.0);
    // Eight times nearer, and the point 700, 400 of the card in the middle.
    let transform = Matrix4::translation(300.0, -350.0, 525.0);
    let window = window(size, &transform, &view).expect("shown");
    let density = density(&window, size);
    assert!((density - 8.0).abs().max_element() < 1e-9, "{density}");
    let (left, top) = (700.0 * 8.0 - 200.0, 400.0 * 8.0 - 150.0);
    for (origin, texels, from, to) in [
        (window.origin.x, window.size.x, left, left + 400.0),
        (window.origin.y, window.size.y, top, top + 300.0),
    ] {
        assert_eq!(origin % 64.0, 0.0);
        assert!(origin < from && from - origin <= 65.0, "{origin}, {from}");
        let end = origin + texels;
        assert!(end > to && end - to <= 65.0, "{end}, {to}");
    }
}

/// The window's own map and the quad's `uv` agree: a point of the card lies at
/// the same place of the offscreen by either.
#[test]
fn the_uv_finds_the_texel_a_point_was_recorded_at() {
    let view = view(400, 300, 1);
    let size = (2000.0, 1500.0);
    let transform = Matrix4::translation(300.0, -350.0, 525.0);
    let window = window(size, &transform, &view).expect("shown");
    let point = (712.5, 391.25);
    let (x, y) = window
        .to_texels(DVec2::new(size.0, size.1))
        .transform_point(point.0, point.1);
    let [scale_x, scale_y, offset_x, offset_y] = window.uv().map(f64::from);
    let (width, height) = window.texels();
    let sampled = (
        (point.0 / size.0 * scale_x + offset_x) * f64::from(width),
        (point.1 / size.1 * scale_y + offset_y) * f64::from(height),
    );
    assert!((sampled.0 - x).abs() < 0.01, "{} and {x}", sampled.0);
    assert!((sampled.1 - y).abs() < 0.01, "{} and {y}", sampled.1);
    assert!(x > 0.0 && x < f64::from(width) && y > 0.0 && y < f64::from(height));
}

#[test]
fn a_camera_within_a_step_asks_for_one_size() {
    let view = view(400, 300, 1);
    let texels = |distance: f64| {
        window(
            (200.0, 100.0),
            &Matrix4::translation(0.0, 0.0, distance),
            &view,
        )
        .expect("shown")
        .texels()
    };
    // 600 / (600 - z): 1.05 to 1.18, within the first step.
    let near = texels(30.0);
    for distance in [40.0, 55.0, 70.0, 90.0] {
        assert_eq!(texels(distance), near);
    }
    assert_ne!(texels(120.0), near);
}

#[test]
fn a_card_outside_the_view_or_behind_the_camera_has_no_window() {
    let view = view(400, 300, 1);
    let none = |transform: Matrix4| window((200.0, 100.0), &transform, &view).is_none();
    assert!(none(Matrix4::translation(400.0, 0.0, 0.0)));
    assert!(none(Matrix4::translation(0.0, -300.0, 0.0)));
    assert!(none(Matrix4::translation(0.0, 0.0, 601.0)));
    assert!(none(Matrix4::translation(0.0, 0.0, 1e5)));
    assert!(none(Matrix4::translation(0.0, 0.0, -1e9)));
    // Products past every finite number.
    assert!(none(Matrix4::scaling(1e308, 1e308, 1.0)));
}

/// A floor from under the camera to far off crosses its plane: the part in
/// front has a window of finite texels, within every bound, and says it is short.
#[test]
fn a_floor_that_crosses_the_cameras_plane_stays_in_bounds() {
    let view = view(400, 300, 1);
    let size = (4000.0, 4000.0);
    let transform = Matrix4::translation(0.0, -20.0, 0.0) * Matrix4::rotation_x(-1.5);
    let window = window(size, &transform, &view).expect("its far part is shown");
    let (width, height) = window.texels();
    assert!(width <= 4096 && height <= 4096, "{width} x {height}");
    assert!(window.clamped);
    // The scene's own scale is what the bound on texels leaves at the least.
    assert!(density(&window, size).min_element() >= 0.999);
}

/// A side past the limit takes the density that fits it, not the step below.
#[test]
fn a_side_at_the_limit_keeps_what_fits() {
    let view = view(3840, 400, 1);
    let size = (3600.0, 100.0);
    let window = window(size, &Matrix4::translation(0.0, 0.0, 28.6), &view).expect("shown");
    // Shown at 1.05 times: 3 780 pixels of 4 096, where a step up asks for 4 281.
    assert_eq!(window.card.x, 4096.0);
    assert_eq!(window.texels().0, 4096);
    assert!(!window.clamped);
}

/// The length `|a + b·t| / (c + d·t)²` is the greatest wherever it lies on the
/// edge: at an end, or between the two at a value read by hand or by steps.
#[test]
fn the_most_an_edge_covers_may_lie_between_its_ends() {
    let edge = |unit: [(f64, f64); 2], depth: [f64; 2]| {
        let unit = unit.map(DVec2::from);
        let read = (0..=10_000)
            .map(|step| f64::from(step) / 10_000.0)
            .map(|t| {
                let depth = depth[0] + (depth[1] - depth[0]) * t;
                unit[0].lerp(unit[1], t).length() / (depth * depth)
            })
            .fold(0.0, f64::max);
        let longest = super::longest(unit, depth);
        assert!((longest - read).abs() < 1e-6 * read, "{longest} and {read}");
        longest
    };
    // (1 + 4t) / (1 + t)², whose peak is 3 / 1.5² at a half; its ends have 1
    // and 1.25.
    let peak = 4.0 / 3.0;
    assert!((edge([(1.0, 0.0), (5.0, 0.0)], [1.0, 2.0]) - peak).abs() < 1e-12);
    assert!((edge([(0.0, 5.0), (0.0, 1.0)], [2.0, 1.0]) - peak).abs() < 1e-12);
    // At an end, at one depth, and turning on the way, past both ends' 3.17 and
    // 3.905.
    assert_eq!(edge([(2.0, 0.0), (2.0, 0.0)], [1.0, 2.0]), 2.0);
    assert_eq!(edge([(1.0, 0.0), (3.0, 0.0)], [1.0, 1.0]), 3.0);
    let turning = edge([(3.0, 1.0), (4.0, 12.0)], [1.0, 1.8]);
    assert!(turning > 3.91, "{turning}");
}

/// Of a card in view all is shown, and its density is the greatest over all of
/// it: on one turned about two axes that is on an edge, a quarter past what any
/// corner shows.
#[test]
fn a_whole_cards_part_has_its_edges_and_their_greatest_density() {
    let view = view(800, 600, 1);
    let size = (400.0, 600.0);
    let transform = Matrix4::translation(0.0, 0.0, 150.0)
        * Matrix4::rotation_x(60.0_f64.to_radians())
        * Matrix4::rotation_y(-80.0_f64.to_radians());
    let part = ShownPart::of(DVec2::new(size.0, size.1), &transform, &view).expect("shown");
    assert_eq!((part.min, part.max), (DVec2::ZERO, DVec2::from(size)));
    let over = part.density / measured(size, &transform, &view);
    assert!((over - 1.0).abs().max_element() < 0.01, "{over}");
}

/// What the bound on texels allows is all given, down to no step: four for each
/// pixel of the box, or the scene's own scale where that is more.
#[test]
fn a_part_has_the_texels_its_bound_allows() {
    let view = view(800, 600, 1);
    let shown = |size: (f64, f64), transform: Matrix4| {
        let window = window(size, &transform, &view).expect("shown");
        let part = ShownPart::of(DVec2::new(size.0, size.1), &transform, &view).expect("shown");
        let density = density(&window, size);
        let texels = ((part.max - part.min) * density).element_product();
        (
            window,
            texels / view.px.element_product(),
            density / part.density,
        )
    };
    let turned = Matrix4::rotation_y(45.0_f64.to_radians());
    let (window, texels, share) = shown((1200.0, 800.0), turned);
    assert!((texels - 4.0).abs() < 0.01, "{texels}");
    assert!((share - 0.865).abs().max_element() < 0.02, "{share}");
    assert!(window.clamped);

    let floor = Matrix4::translation(0.0, -20.0, 0.0) * Matrix4::rotation_x(-1.5);
    let (window, texels, _) = shown((2000.0, 3000.0), floor);
    assert!(texels > 4.5, "{texels}");
    let density = density(&window, (2000.0, 3000.0));
    assert!((density - 1.0).abs().max_element() < 1e-9, "{density}");
}

/// A plane whose axes ask for unlike densities stays within its bound too: what
/// one axis keeps at the scene's own scale the other pays for.
#[test]
fn an_axis_at_the_scenes_scale_is_paid_for_by_the_other() {
    let view = view(400, 300, 1);
    let transform = Matrix4::translation(0.0, -20.0, 0.0) * Matrix4::rotation_x(-1.5);
    let goals = Goals::new();
    let uneven = goals.must("a plane is at its bound with one axis denser");
    for length in (200..=2000).step_by(100) {
        let size = (600.0, f64::from(length));
        let part = ShownPart::of(DVec2::new(size.0, size.1), &transform, &view).expect("shown");
        let density = density(&window(size, &transform, &view).expect("shown"), size);
        let extent = (part.max - part.min).element_product() / view.px.element_product();
        let texels = extent * density.element_product();
        assert!(
            texels < extent.max(4.0) + 0.02,
            "{length}: {texels} of {extent}"
        );
        uneven.reach_if(texels > 3.9 && density.max_element() > 1.1 * density.min_element());
    }
}

/// A card at rest shares no window with one that turns it into a moving one, and
/// one at the scene's scale none with a nearer one that shows the same part.
#[test]
fn a_card_at_rest_keeps_its_own_window() {
    let view = view(400, 300, 1);
    let size = DVec2::splat(100.0);
    let part = |transform: Matrix4| ShownPart::of(size, &transform, &view).expect("shown");
    let serves = |one, two| CardWindow::serves_both(one, two, size, &view, SIDE);
    let resting = part(Matrix4::translation(20.0, 0.0, 0.0));
    let rolled = part(Matrix4::rotation_z(90.0_f64.to_radians()));
    let near = part(Matrix4::translation(0.0, 0.0, 100.0));
    assert!(serves(resting, part(Matrix4::IDENTITY)));
    assert!(serves(rolled, near) && serves(near, rolled));
    for other in [rolled, near] {
        assert!(!serves(resting, other) && !serves(other, resting));
    }
}

/// Whatever part of a card is shown, its window holds each texel of it and one
/// for filtering on each side, up to the card's own edge, within the side's limit
/// and on multiples of 64; and all of it is held where the whole card fits.
#[test]
fn a_window_holds_the_part_and_a_texel_around_it() {
    const LIMIT: f64 = 512.0;
    let view = view(4000, 4000, 1);
    let size = DVec2::splat(1000.0);
    let mut cut = 0;
    for from in (0..1000).step_by(32) {
        for length in [1.0, 64.0, 130.0, 382.0, 512.0, 600.0] {
            for density in [0.3, 1.0, 1.6] {
                let min = f64::from(from);
                let max = (min + length).min(1000.0);
                let shown = ShownPart {
                    min: DVec2::new(min, 0.0),
                    max: DVec2::new(max, 100.0),
                    density: DVec2::splat(density),
                    upright: true,
                };
                let window = CardWindow::over(shown, size, &view, LIMIT);
                let real = window.card.x / 1000.0;
                let (start, end) = (window.origin.x, window.origin.x + window.size.x);
                let row = format!("{min} to {max} at {density}: {start} to {end}");
                assert!(window.size.x <= LIMIT, "{row}");
                assert!(start <= (min * real - 1.0).max(0.0), "{row}");
                assert!(end >= (max * real + 1.0).min(window.card.x), "{row}");
                assert_eq!(start % 64.0, 0.0, "{row}");
                if window.card.x > LIMIT {
                    let texels = (max - min) * real;
                    assert!(end - start <= texels + 130.0, "{row}");
                    assert!(window.clamped || real >= density * 0.99, "{row}");
                    // A bound takes no more than the room its edges need.
                    assert!(!window.clamped || texels > LIMIT - 134.0, "{row}");
                    cut += 1;
                }
            }
        }
    }
    assert!(cut > 100, "{cut} windows hold a part of their card");
}

/// Two parts of one card share a window where that costs no more texels than one
/// each and loses neither any density: not across what lies between them, and not
/// past the bound on texels.
#[test]
fn parts_far_apart_or_past_the_bound_have_windows_of_their_own() {
    let view = view(400, 300, 1);
    let size = DVec2::new(800.0, 300.0);
    let part = |from: f64, to: f64, density: f64| ShownPart {
        min: DVec2::new(from, 0.0),
        max: DVec2::new(to, 300.0),
        density: DVec2::splat(density),
        upright: false,
    };
    for (name, one, two, shared) in [
        (
            "side by side",
            part(0.0, 400.0, 1.2),
            part(400.0, 800.0, 1.2),
            true,
        ),
        (
            "far apart",
            part(0.0, 100.0, 1.2),
            part(700.0, 800.0, 1.2),
            false,
        ),
        // 2.6 texels a pixel each, 5.1 together.
        (
            "past the bound",
            part(0.0, 400.0, 1.6),
            part(400.0, 800.0, 1.6),
            false,
        ),
    ] {
        for (one, two) in [(one, two), (two, one)] {
            let serves = CardWindow::serves_both(one, two, size, &view, SIDE);
            assert_eq!(serves, shared, "{name}");
        }
    }
}

/// At the scene's own scale a card rests on the device's grid only as it lies in
/// the layer: rolled in its plane, upside down, mirrored or a little farther it
/// does not.
#[test]
fn a_card_rolled_in_its_plane_does_not_rest() {
    let view = view(400, 300, 1);
    let motion = |transform: Matrix4| {
        let window = window((200.0, 100.0), &transform, &view).expect("shown");
        assert_eq!(density(&window, (200.0, 100.0)), DVec2::ONE);
        window.motion()
    };
    assert_eq!(
        motion(Matrix4::translation(30.0, -20.0, 0.0)),
        Motion::AtRest
    );
    for (name, transform) in [
        ("rolled", Matrix4::rotation_z(0.3)),
        ("a quarter", Matrix4::rotation_z(90.0_f64.to_radians())),
        ("upside down", Matrix4::rotation_z(180.0_f64.to_radians())),
        ("mirrored", Matrix4::scaling(-1.0, 1.0, 1.0)),
        // Shown at 0.95, whose step is the scale itself.
        ("a little far", Matrix4::translation(0.0, 0.0, -30.0)),
    ] {
        assert_eq!(motion(transform), Motion::Moving, "{name}");
    }
}

/// What two cards show of one picture is one part at the greater density.
#[test]
fn a_union_holds_both_parts() {
    let view = view(400, 300, 1);
    let size = DVec2::new(800.0, 100.0);
    let part = |x: f64, z: f64| {
        ShownPart::of(size, &Matrix4::translation(x, 0.0, z), &view).expect("shown")
    };
    let (left, right) = (part(300.0, 0.0), part(-300.0, 300.0));
    let both = left.union(right);
    assert_eq!(both, right.union(left));
    assert_eq!(both.min.x, left.min.x.min(right.min.x));
    assert_eq!(both.max.x, left.max.x.max(right.max.x));
    assert!((both.density - 2.0).abs().max_element() < 1e-9);
}

/// A card seen edge on and one squeezed to nothing on an axis have a texel
/// there, not an empty offscreen or a number that is not finite.
#[test]
fn a_card_seen_edge_on_has_a_whole_texel() {
    let view = view(400, 300, 1);
    for transform in [
        Matrix4::rotation_y(89.9_f64.to_radians()),
        Matrix4::scaling(1e-9, 1.0, 1.0),
        Matrix4::scaling(0.0, 1.0, 1.0),
    ] {
        let window = window((200.0, 100.0), &transform, &view).expect("shown");
        let (width, height) = window.texels();
        assert!(width >= 1 && height >= 100, "{width} x {height}");
        assert!(window.uv().iter().all(|value| value.is_finite()));
    }
}

/// A camera a hair from a card asks for more texels than the quad's
/// coordinates tell apart: the whole card stops at 65 536 of them.
#[test]
fn a_whole_card_stays_within_its_coordinates() {
    let view = view(400, 300, 1);
    let size = (1000.0, 1000.0);
    let near = window(size, &Matrix4::translation(0.0, 0.0, 569.0), &view).expect("shown");
    assert!((density(&near, size) - 600.0 / 31.0).min_element() > 0.0);
    assert!(!near.clamped);
    let wide = (100_000.0, 100.0);
    let window = window(wide, &Matrix4::IDENTITY, &view).expect("shown");
    assert_eq!(window.card.x, 65_536.0);
    assert!(window.clamped);
}
