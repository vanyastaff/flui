//! Rows of `RenderImage` (`crates/flui-objects/src/image/render_image.rs`) that hold what it
//! answers before its image resolves. Its colour, blend mode and opacity are held by pixels:
//! the facade's `image_paint_readback` rows rasterize them.

use flui_foundation::geometry::Size;
use flui_objects::RenderImage;
use flui_painting::{Alignment, BoxFit, ImagePlacement};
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
