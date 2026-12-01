//! Rows of `RenderImage` (`crates/flui-objects/src/image/render_image.rs`): what it answers
//! before its image resolves, and what its colour, blend mode and opacity setters mark. The
//! pixels those properties paint are held by the facade's `image_paint_readback` rows.

use flui_foundation::geometry::Size;
use flui_objects::RenderImage;
use flui_painting::paint::BlendMode;
use flui_painting::styling::Color;
use flui_painting::{Alignment, BoxFit, ImagePlacement};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::testing::{BoxQueryRun, Probe, RenderTester, box_node};

/// A `RenderImage` with no image yet answers finite intrinsics, a finite dry layout and a
/// finite size under unbounded constraints, whether it reserves no space (what the `Image`
/// widget mounts while its provider loads), reserves its natural size, has one extent forced,
/// or has a scale small enough that its natural size passes `f64::MAX`.
pub(super) fn harness_image_intrinsics_are_finite_before_the_image_resolves() {
    let placement = ImagePlacement::fitted(BoxFit::Contain, Alignment::CENTER);
    let unbounded = BoxConstraints::new(0.0, f64::INFINITY, 0.0, f64::INFINITY);
    let placeholder = || RenderImage::new(Size::ZERO, placement);
    let reserved = || RenderImage::new(Size::new(40.0, 20.0), placement);
    let cases: [(&str, RenderImage, Size); 5] = [
        ("no space reserved", placeholder(), Size::ZERO),
        (
            "its natural size reserved",
            reserved(),
            Size::new(40.0, 20.0),
        ),
        (
            "its width forced",
            {
                let mut image = reserved();
                let _ = image.set_width(Some(60.0));
                image
            },
            Size::new(60.0, 30.0),
        ),
        (
            "its height forced, no space reserved",
            {
                let mut image = placeholder();
                let _ = image.set_height(Some(25.0));
                image
            },
            Size::new(0.0, 25.0),
        ),
        (
            "a scale that overflows its natural size",
            {
                let mut image = reserved();
                let _ = image.set_scale(f64::from_bits(1));
                image
            },
            Size::new(f64::MAX, f64::MAX / 2.0),
        ),
    ];
    for (case, image, laid_out) in cases {
        let mut run = RenderTester::mount(box_node(image))
            .with_constraints(unbounded)
            .run_layout();
        let root = run.root();
        assert_eq!(run.box_geometry(root), laid_out, "{case}: laid out");
        assert_eq!(
            run.dry_layout(root, unbounded),
            laid_out,
            "{case}: the dry layout is the layout"
        );
        for extent in [0.0, 50.0, f64::INFINITY] {
            for (query, value) in [
                ("min width", run.min_intrinsic_width(root, extent)),
                ("max width", run.max_intrinsic_width(root, extent)),
                ("min height", run.min_intrinsic_height(root, extent)),
                ("max height", run.max_intrinsic_height(root, extent)),
            ] {
                assert!(
                    value.is_finite() && value >= 0.0,
                    "{case}: {query} at a cross extent of {extent} is {value}"
                );
            }
        }
        assert_eq!(
            run.max_intrinsic_width(root, f64::INFINITY),
            laid_out.width,
            "{case}: the max intrinsic width at an unbounded height is the laid-out width"
        );
        assert_eq!(
            run.max_intrinsic_height(root, f64::INFINITY),
            laid_out.height,
            "{case}: the max intrinsic height at an unbounded width is the laid-out height"
        );
    }
}

/// The colour, its blend mode and the opacity each mark paint and nothing else when they
/// change, and nothing when set to the value already held: the opacity compares after it is
/// clamped, so an out-of-range or NaN opacity that clamps to the held one is no change.
pub(super) fn harness_image_paint_properties_mark_paint_only_on_a_change() {
    let mut image = RenderImage::new(
        Size::new(40.0, 20.0),
        ImagePlacement::fitted(BoxFit::Contain, Alignment::CENTER),
    );
    let paint = RenderUpdateImpact::PAINT;
    let none = RenderUpdateImpact::NONE;
    /// One setter call on the image, returning the impact it marks.
    type Set = fn(&mut RenderImage) -> RenderUpdateImpact;
    let steps: [(&str, Set, RenderUpdateImpact); 14] = [
        ("no colour, as held", |image| image.set_color(None), none),
        (
            "a colour",
            |image| image.set_color(Some(Color::GREEN)),
            paint,
        ),
        (
            "the same colour",
            |image| image.set_color(Some(Color::GREEN)),
            none,
        ),
        (
            "another colour",
            |image| image.set_color(Some(Color::RED)),
            paint,
        ),
        ("no colour", |image| image.set_color(None), paint),
        (
            "the default mode, as held",
            |image| image.set_color_blend_mode(BlendMode::SrcIn),
            none,
        ),
        (
            "another mode",
            |image| image.set_color_blend_mode(BlendMode::Modulate),
            paint,
        ),
        (
            "the same mode",
            |image| image.set_color_blend_mode(BlendMode::Modulate),
            none,
        ),
        (
            "full opacity, as held",
            |image| image.set_opacity(1.0),
            none,
        ),
        (
            "an opacity above one, clamped to the held one",
            |image| image.set_opacity(2.0),
            none,
        ),
        ("half opacity", |image| image.set_opacity(0.5), paint),
        ("the same opacity", |image| image.set_opacity(0.5), none),
        ("zero opacity", |image| image.set_opacity(0.0), paint),
        (
            "NaN, which is zero",
            |image| image.set_opacity(f64::NAN),
            none,
        ),
    ];
    for (step, set, expected) in steps {
        assert_eq!(set(&mut image), expected, "{step}");
    }
}
