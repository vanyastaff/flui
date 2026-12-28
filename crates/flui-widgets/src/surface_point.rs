//! A pointer's position in the coordinates the widgets measure in.

use flui_foundation::RenderId;
use flui_foundation::geometry::Offset;
use flui_objects::SubtreeAnchor;
use flui_rendering::pipeline::PipelineCell;

/// `at`, where a pointer is on the surface that shows `shown`, in the render root's coordinates:
/// a popup's surface has an origin of its own, and the committed layout is measured from the
/// window's. `None` while `shown` is out of the tree or in a popup with no committed place, and while
/// a frame phase holds the pipeline.
pub(crate) fn surface_point_in_root(
    owner: &PipelineCell,
    shown: &SubtreeAnchor,
    at: Offset<f64>,
) -> Option<Offset<f64>> {
    let node = shown.get()?;
    let to_root = owner
        .try_with_layout(|owner| owner.surface_to_root(node))
        .flatten()?;
    let (x, y) = to_root.transform_point(at.dx, at.dy);
    Some(Offset::new(x, y))
}

/// `at`, where a pointer is on the surface that shows `shown`, where the window's content shows it:
/// a drag is over that point whatever surface its contact began on. `None` as
/// [`surface_point_in_root`] answers it.
pub(crate) fn surface_point_in_window(
    owner: &PipelineCell,
    shown: RenderId,
    at: Offset<f64>,
) -> Option<Offset<f64>> {
    let corner = owner
        .try_with_layout(|owner| owner.surface_corner(shown))
        .flatten()?;
    Some(at + corner)
}
