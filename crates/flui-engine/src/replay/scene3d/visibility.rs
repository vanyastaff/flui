//! Which live surfaces of a scene its camera sees.
//!
//! A surface costs a pass for its texels and one for each of its levels, so one that every instance
//! naming it turns away, or that stands beside the view, is not drawn. [`Scene3d::may_show`] errs
//! towards shown: what it calls hidden covers no pixel of the scene.

use flui_painting::scene3d::Scene3d;
use smallvec::SmallVec;

/// Whether each of `count` surfaces is seen: an instance that names it in `instance_surfaces` may
/// be shown by `scene` in a view `aspect` wide for its height.
pub(super) fn surfaces_seen(
    scene: &Scene3d,
    instance_surfaces: &[Option<u16>],
    count: usize,
    aspect: f64,
) -> SmallVec<[bool; 16]> {
    let mut seen: SmallVec<[bool; 16]> = smallvec::smallvec![false; count];
    for (instance, surface) in instance_surfaces.iter().enumerate() {
        if let Some(seen) = surface.and_then(|surface| seen.get_mut(usize::from(surface))) {
            *seen = *seen || scene.may_show(instance, aspect);
        }
    }
    seen
}

#[cfg(test)]
mod tests {
    use std::f64::consts::PI;

    use flui_foundation::geometry::Matrix4;
    use flui_painting::scene3d::{Camera3d, Mesh3d, MeshInstance3d, PbrMaterial};

    use super::*;

    /// A surface two instances share is seen if either is, and one no instance names is not.
    #[test]
    fn a_shared_surface_is_seen_by_any_of_its_instances() {
        let quad = |turn| {
            MeshInstance3d::new(
                Mesh3d::quad(1.0, 1.0),
                PbrMaterial::default(),
                Matrix4::rotation_y(turn),
            )
        };
        let scene = Scene3d::new(Camera3d::perspective([0.0, 0.0, 3.0], [0.0; 3], 0.6))
            .with_instance(quad(PI))
            .with_instance(quad(0.0))
            .with_instance(quad(PI));
        let seen = surfaces_seen(&scene, &[Some(0), Some(0), Some(1)], 3, 1.0);
        assert_eq!(seen[..], [true, false, false]);
    }
}
