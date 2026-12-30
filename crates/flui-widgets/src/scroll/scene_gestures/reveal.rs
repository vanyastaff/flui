//! What takes the focus in a scene is brought into the view of it, as a list brings a row
//! (ADR-0168): a map goes to the marker a key or a screen reader is on.

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::RenderId;
use flui_foundation::geometry::{Offset, Point, Rect, Size, Vec2};

use super::mounted::MountedScene;
use super::rules::SceneRules;
use crate::interaction::focus_reveal::{
    RevealTarget, SharedRevealTarget, reveal_distance, reveal_distance_clear_by, room_under,
};
use crate::scroll::nested::Plane;

/// Pans a scene to what is focused in it, and hands the part that shows to the scope above.
pub(super) struct SceneReveal<R: SceneRules> {
    pub(super) core: Rc<MountedScene<R>>,
    /// The scope the scene is in, as of the last build.
    pub(super) parent: RefCell<Option<SharedRevealTarget>>,
}

impl<R: SceneRules> RevealTarget for SceneReveal<R> {
    fn reveal(&self, rect: Rect<f64>, clearance: f64, target: Option<RenderId>) {
        let shown = self.bring(rect, clearance).unwrap_or(rect);
        let parent = self.parent.borrow().clone();
        if let Some(parent) = parent {
            parent.reveal(shown, clearance, target);
        }
    }

    fn room(&self) -> Size<f64> {
        let above = self.parent.borrow().clone();
        room_under(self.core.view().unwrap_or(Size::ZERO), above.as_ref())
    }
}

impl<R: SceneRules> SceneReveal<R> {
    /// Pans as little as shows `rect`, in root coordinates, with `clearance` above and below, and says where the part of it that
    /// shows is then. `None` where the scene is not laid out or lies under no plain transform.
    fn bring(&self, rect: Rect<f64>, clearance: f64) -> Option<Rect<f64>> {
        let core = &self.core;
        let (plane, view) = (core.leaf.plane.sample()?, core.view()?);
        let shows = on_root(plane, view)?;
        let away = Vec2::new(
            reveal_distance(rect.left(), rect.right(), shows.left(), shows.right()),
            reveal_distance_clear_by(
                clearance,
                rect.top(),
                rect.bottom(),
                shows.top(),
                shows.bottom(),
            ),
        );
        let mut shown = rect;
        if away != Vec2::ZERO && core.input.get().pan_enabled {
            let focal = plane.centre()?;
            let wanted = plane.to_local_delta(away, focal)?;
            core.interrupt();
            let went = core.translate(core.lock(Offset::new(-wanted.x, -wanted.y)), true);
            let went = plane.to_root_delta(Vec2::new(went.dx, went.dy), focal)?;
            shown = rect.translate_offset(Offset::new(went.x, went.y));
        }
        Some(shown.intersect(&shows).unwrap_or(shows))
    }
}

/// The box around a view of `view` as the presentation shows it.
fn on_root(plane: Plane, view: Size) -> Option<Rect<f64>> {
    let mut corners = [
        Point::new(0.0, 0.0),
        Point::new(view.width, 0.0),
        Point::new(view.width, view.height),
        Point::new(0.0, view.height),
    ]
    .into_iter()
    .map(|corner| plane.to_root_point(corner));
    let first = corners.next()??;
    let mut around = Rect::from_ltrb(first.x, first.y, first.x, first.y);
    for corner in corners {
        let corner = corner?;
        around = Rect::from_ltrb(
            around.left().min(corner.x),
            around.top().min(corner.y),
            around.right().max(corner.x),
            around.bottom().max(corner.y),
        );
    }
    Some(around)
}
