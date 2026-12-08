//! Device-pixel-ratio contract: the framework paints LOGICAL pixels,
//! the paint root's transform maps them to the physical surface.
//!
//! Before this, the whole pipeline ran in physical pixels with an
//! implicit DPR of 1.0 — on a 1.6× display the "200 logical" red box
//! occupied 200 PHYSICAL pixels (visually 125 logical) in the corner
//! of the window, and pointer hits drifted by the scale factor.

use flui_foundation::geometry::{Point, Rect, Size};
use flui_layer::Layer;
use flui_objects::RenderColoredBox;
use flui_rendering::{constraints::BoxConstraints, pipeline::PipelineOwner, testing::SceneHost};

use crate::common::BoxedRenderObject;

pub(crate) fn paint_root_carries_the_dpr_scale_and_ops_stay_logical() {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    owner.set_device_pixel_ratio(
        flui_foundation::geometry::DevicePixelRatio::try_new(2.0).expect("a ratio in range"),
    );

    let root = owner.insert(Box::new(RenderColoredBox::red(40.0, 40.0)) as BoxedRenderObject);
    owner.set_root_id(Some(root));
    // LOGICAL constraints (a 100×100-logical window at DPR 2 has a
    // 200×200-physical surface).
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(100.0, 100.0))));

    owner.layout_pass().run_layout().expect("layout");
    owner.layout_pass().into_compositing().run_compositing();
    let mut scene = SceneHost::new();
    let (painted, tree) = scene.drive(&mut owner, |owner, writer| {
        owner
            .layout_pass()
            .into_compositing()
            .into_paint()
            .run_paint(writer)
    });
    painted.expect("paint");

    let tree = tree.expect("layer tree");
    let root_id = tree.root();
    let root_node = tree.get(root_id).expect("root node");

    // The root layer is the ONE place logical meets physical.
    let Layer::Transform(transform) = root_node.layer() else {
        panic!(
            "at DPR != 1 the paint root must be a TransformLayer carrying \
             the scale; got {:?}",
            root_node.layer(),
        );
    };
    let (sx, sy) = {
        let m = transform.transform();
        (m[0], m[5])
    };
    assert!(
        (sx - 2.0).abs() < f64::EPSILON && (sy - 2.0).abs() < f64::EPSILON,
        "root transform must scale by the DPR (got sx={sx}, sy={sy})",
    );

    // Picture ops stay LOGICAL — the scale lives on the layer, not in
    // every command.
    let picture_id = root_node.children()[0];
    let Layer::Picture(picture) = tree.get(picture_id).expect("picture node").layer() else {
        panic!("expected the merged picture under the root transform");
    };
    assert_eq!(
        picture.bounds(),
        Some(Rect::from_origin_size(Point::ZERO, Size::new(100.0, 100.0))),
        "draw commands must remain in logical pixels",
    );
}

/// An owner replaced through `PipelineCell::with_mut` takes the cell's ratio
/// store at its current value (ADR-0415 §3): the cell, the new owner, its
/// semantics and a holder of the store keep one ratio, before and after a
/// later write.
pub(crate) fn a_replaced_owner_keeps_the_cells_ratio() {
    use flui_foundation::geometry::DevicePixelRatio;
    use flui_rendering::pipeline::PipelineCell;

    let ratio = |value: f64| DevicePixelRatio::try_new(value).expect("a ratio in range");
    let cell = PipelineCell::new(PipelineOwner::new(
        flui_rendering::TextContextHandle::standalone(),
    ));
    cell.with_mut(|owner| owner.set_device_pixel_ratio(ratio(3.0)));
    let store = cell.shared_device_pixel_ratio();

    cell.with_mut(|owner| {
        // The replacement brings a semantics owner made at its own ratio, 1.
        let mut replacement = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        replacement.set_semantics_enabled(true);
        *owner = replacement;
    });
    assert_eq!(
        cell.with(|owner| owner
            .semantics_owner()
            .map(flui_semantics::SemanticsOwner::device_pixel_ratio)),
        Some(3.0),
        "the replacement's semantics publish at the cell's ratio"
    );
    assert_eq!(cell.device_pixel_ratio(), ratio(3.0), "the cell");
    assert_eq!(
        cell.with(PipelineOwner::device_pixel_ratio),
        ratio(3.0),
        "the new owner takes the cell's ratio"
    );

    cell.with_mut(|owner| owner.set_device_pixel_ratio(ratio(1.5)));
    assert_eq!(
        cell.device_pixel_ratio(),
        ratio(1.5),
        "the cell after a write"
    );
    assert_eq!(store.get(), ratio(1.5), "the store a vsync driver holds");
}

/// A semantics owner installed with `set_semantics_owner` publishes at the
/// pipeline's ratio, like one the pipeline creates when semantics turn on: a
/// ratio-3 pipeline gives an owner made at ratio 1 its 3.
pub(crate) fn an_installed_semantics_owner_takes_the_pipelines_ratio() {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    owner.set_device_pixel_ratio(
        flui_foundation::geometry::DevicePixelRatio::try_new(3.0).expect("a ratio in range"),
    );
    let installed = flui_semantics::SemanticsOwner::new_without_callback();
    assert_eq!(installed.device_pixel_ratio(), 1.0, "made at ratio 1");
    owner.set_semantics_owner(Some(installed));
    assert_eq!(
        owner
            .semantics_owner()
            .map(flui_semantics::SemanticsOwner::device_pixel_ratio),
        Some(3.0)
    );
}
