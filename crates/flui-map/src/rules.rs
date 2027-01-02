//! What a map answers the gestures: where a step leads, and how far the world goes.

use flui_sdk::geometry::{EdgeInsets, Offset, Size};
use flui_sdk::widgets::scene::{
    AppliedStep, DoubleTap, SceneReading, SceneRules, SceneStep, SceneStretch,
};
use flui_sdk::widgets::{Messages, ZoomIntent};

use crate::camera::{MapCamera, Zoom, ZoomRange};
use crate::geo::GeoBounds;

/// Where a map is looked at from, as its controller holds it. What a view shows of it is said by
/// [`MapRules::camera`], since it depends on the size of the view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Place {
    /// A camera the application or a step gave; a view holds it to what there is.
    At(MapCamera),
    /// A camera past the bounds, as a gesture pulls it: shown as it is.
    Past(MapCamera),
    /// All of these bounds, as near as they are seen, whatever size the view has or comes to have.
    Showing {
        bounds: GeoBounds,
        insets: EdgeInsets,
        /// Whose bearing is kept.
        turned_as: MapCamera,
    },
}

/// The rules of a map of one source in a view of one size. Another size makes other rules, and so
/// ends a run.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MapRules {
    pub(crate) zooms: ZoomRange,
    /// The size of the view.
    pub(crate) view: Size<f64>,
}

impl MapRules {
    /// The camera the view shows `place` with.
    pub(crate) fn camera(&self, place: Place) -> MapCamera {
        let view = self.view;
        match place {
            Place::At(camera) => self.zooms.held(camera, view),
            Place::Past(camera) => camera,
            Place::Showing {
                bounds,
                insets,
                turned_as,
            } => self.zooms.showing(bounds, insets, turned_as, view),
        }
    }

    /// `to`, or `place` itself where a view shows it with that camera: a step that moves nothing
    /// leaves what the application asked for as it asked.
    fn moved(&self, place: Place, to: MapCamera) -> Place {
        if self.camera(place) == to {
            place
        } else {
            Place::At(to)
        }
    }

    /// `place` at another zoom and turned clockwise by `turn` degrees, with what is at `focal`
    /// less `pan` brought to `focal`. `None` for what is no number.
    fn scaled(
        &self,
        place: Place,
        focal: Offset<f64>,
        pan: Offset<f64>,
        zoom: f64,
        turn: f64,
    ) -> Option<AppliedStep<Place>> {
        let view = self.view;
        let from = self.camera(place);
        if !zoom.is_finite() || !turn.is_finite() || !focal.is_finite() || !pan.is_finite() {
            return None;
        }
        let zoom = self.zooms.zoom(Zoom::new(zoom), from, view);
        if zoom == from.zoom() && turn == 0.0 && pan == Offset::ZERO {
            return Some(AppliedStep {
                place,
                pan: Offset::ZERO,
                log_scale: 0.0,
            });
        }
        let held = from.to_world(focal - pan, view);
        // Fingers that turn clockwise bring what was to the left of the north up.
        let after = MapCamera::with_place_at(held, focal, view, zoom, from.bearing() - turn);
        let to = self.zooms.held(after, view);
        Some(AppliedStep {
            place: self.moved(place, to),
            pan: Offset::ZERO,
            log_scale: (to.zoom().get() - from.zoom().get()) * std::f64::consts::LN_2,
        })
    }
}

impl SceneRules for MapRules {
    type Place = Place;

    fn after(&self, at: Place, step: SceneStep, _view: Size<f64>) -> Option<AppliedStep<Place>> {
        let view = self.view;
        let from = self.camera(at);
        let zoom = from.zoom().get();
        match step {
            SceneStep::Pan(wanted) => {
                if !wanted.is_finite() {
                    return None;
                }
                let asked = from.panned(wanted);
                let place = self.zooms.held(asked, view);
                let pan = if place == asked {
                    wanted
                } else {
                    // How far the picture went, where the world ended before the step did.
                    let short = asked.to_view(place.world_centre(), view)
                        - Offset::new(view.width / 2.0, view.height / 2.0);
                    Offset::new(
                        toward(wanted.dx - short.dx, wanted.dx),
                        toward(wanted.dy - short.dy, wanted.dy),
                    )
                };
                Some(AppliedStep {
                    place: self.moved(at, place),
                    pan,
                    log_scale: 0.0,
                })
            }
            SceneStep::Pinch {
                focal,
                pan,
                log_scale,
                turn,
            } => self.scaled(
                at,
                focal,
                pan,
                zoom + log_scale / std::f64::consts::LN_2,
                turn.to_degrees(),
            ),
            SceneStep::Wheel { focal, log_scale } => self.scaled(
                at,
                focal,
                Offset::ZERO,
                zoom + log_scale / std::f64::consts::LN_2,
                0.0,
            ),
            // To the whole zoom nearest to one step on, where a tile has its own size.
            SceneStep::Notch { focal, way } => {
                let to = match way {
                    ZoomIntent::In => zoom + 1.0,
                    ZoomIntent::Out => zoom - 1.0,
                };
                self.scaled(at, focal, Offset::ZERO, to.round(), 0.0)
            }
            SceneStep::Reading { focal, value } => self.scaled(at, focal, Offset::ZERO, value, 0.0),
        }
    }

    fn stretched(&self, place: Place, stretch: SceneStretch) -> Option<Place> {
        // From what the view shows: a step that moves nothing leaves the place as it was asked for.
        let camera = self.camera(place);
        let zoom = camera.zoom().get() + stretch.log_scale / std::f64::consts::LN_2;
        let focal = stretch.focal;
        if !zoom.is_finite() || !focal.is_finite() || !stretch.pan.is_finite() {
            return None;
        }
        let held = camera.to_world(focal, self.view);
        let zoomed =
            MapCamera::with_place_at(held, focal, self.view, Zoom::new(zoom), camera.bearing());
        Some(Place::Past(zoomed.panned(stretch.pan)))
    }

    /// The first command brings the map a step nearer, and at the nearest does nothing.
    fn double_tap(&self, _place: Place) -> DoubleTap {
        DoubleTap::FirstCommand
    }

    fn reading(&self, place: Place) -> SceneReading {
        let camera = self.camera(place);
        let (least, greatest) = self.zooms.of_view(camera, self.view);
        SceneReading {
            value: camera.zoom().get(),
            bounds: (least.get(), greatest.get()),
            step: 1.0,
        }
    }

    fn words(&self, value: f64, _messages: &Messages) -> String {
        format!("{}", (value * 10.0).round() / 10.0)
    }
}

/// `moved` limited to what lies between nothing and `wanted`.
fn toward(moved: f64, wanted: f64) -> f64 {
    if wanted > 0.0 {
        moved.clamp(0.0, wanted)
    } else {
        moved.clamp(wanted, 0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geo::GeoPoint;

    const RULES: MapRules = MapRules {
        zooms: ZoomRange {
            least: Zoom::new(0.0),
            greatest: Zoom::new(19.0),
        },
        view: Size::new(400.0, 300.0),
    };

    /// At the greatest zoom a pinch is answered, with nothing taken of it: what it pulled past the
    /// bound is counted by that, and fingers that go back begin at once.
    ///
    /// Red-check: a pinch nobody answers leaves the count as it was.
    ///
    /// ```diff
    /// src/rules.rs
    ///          if zoom == from.zoom() && turn == 0.0 && pan == Offset::ZERO {
    /// -            return Some(AppliedStep {
    /// -                place,
    /// -                pan: Offset::ZERO,
    /// -                log_scale: 0.0,
    /// -            });
    /// +            return None;
    ///          }
    /// ```
    ///
    /// What is pulled past a bound is shown from the camera the view shows, whatever was asked for.
    ///
    /// Red-check: a place asked for past the bounds is where the pull begins.
    ///
    /// ```diff
    /// src/rules.rs
    /// -        let camera = self.camera(place);
    /// +        let (Place::At(camera) | Place::Past(camera)) = place else {
    /// +            return None;
    /// +        };
    ///          let zoom = camera.zoom().get() + stretch.log_scale / std::f64::consts::LN_2;
    /// ```
    ///
    /// What the application asked for stays asked for: bounds that are shown are fitted to another
    /// size after a step that moved nothing.
    ///
    /// Red-check: the same camera, written as one of its own.
    ///
    /// ```diff
    /// src/rules.rs
    /// -        if self.camera(place) == to {
    /// +        if place == Place::At(to) {
    /// ```
    #[test]
    fn a_step_that_moves_nothing_is_taken_as_none_of_it() {
        let place = GeoPoint::try_new(47.0, 5.0).expect("a place");
        let shown = Place::Showing {
            bounds: GeoBounds::around([place]).expect("a place"),
            insets: EdgeInsets::ZERO,
            turned_as: MapCamera::at(place, Zoom::new(3.0)),
        };
        assert_eq!(RULES.camera(shown).zoom(), Zoom::new(19.0));
        let focal = Offset::new(200.0, 150.0);
        let further = [
            SceneStep::Pinch {
                focal,
                pan: Offset::ZERO,
                log_scale: 0.1,
                turn: 0.0,
            },
            SceneStep::Wheel {
                focal,
                log_scale: 0.1,
            },
            SceneStep::Pan(Offset::ZERO),
        ];
        for step in further {
            let taken = RULES.after(shown, step, RULES.view).expect("an answer");
            assert_eq!((taken.place, taken.log_scale), (shown, 0.0), "{step:?}");
        }
        let pulled = SceneStretch {
            pan: Offset::new(0.0, 2.0),
            focal,
            ..SceneStretch::default()
        };
        // The world fills the height of the view only at a zoom past 0.
        for place in [shown, Place::At(MapCamera::at(place, Zoom::new(0.0)))] {
            let stretched = RULES.stretched(place, pulled).expect("a camera");
            let (was, is) = (RULES.camera(place), RULES.camera(stretched));
            assert_eq!(is, was.panned(pulled.pan));
        }
    }
}
