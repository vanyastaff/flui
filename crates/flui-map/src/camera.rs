//! The camera of a map, what a view may show of it, and where a place of the earth is in a view.

use flui_sdk::geometry::{EdgeInsets, Offset, Size};

use crate::geo::{GeoBounds, GeoPoint, World};

/// The side of the whole world at zoom 0, in points of the interface.
pub(crate) const WORLD_SIDE: f64 = 256.0;

/// How near a map is looked at: at zoom 0 the world is 256 points wide, and each whole step
/// doubles it. A country is seen at about 5, a city at 11, a house at 18.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Default)]
pub struct Zoom(f64);

impl Zoom {
    /// The whole world, 256 points wide.
    pub const LEAST: Self = Self(0.0);
    /// The nearest there is: a point of the interface is two tenths of a millimetre.
    pub const GREATEST: Self = Self(30.0);

    /// `level`, held to what there is. A value that is not a number is [`Self::LEAST`].
    #[must_use]
    pub const fn new(level: f64) -> Self {
        // `max` first: it takes the other of a value that is not a number.
        Self(level.max(Self::LEAST.0).min(Self::GREATEST.0))
    }

    /// The number of the zoom.
    #[must_use]
    pub const fn get(self) -> f64 {
        self.0
    }

    /// The zoom at which the world is `side` points wide.
    fn of_side(side: f64) -> Self {
        Self::new((side / WORLD_SIDE).log2())
    }

    /// How wide the world is, in points.
    pub(crate) fn side(self) -> f64 {
        WORLD_SIDE * self.0.exp2()
    }
}

/// What a map is looked at from: the place in the middle, how near it is, and which way is up.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MapCamera {
    centre: World,
    zoom: Zoom,
    /// Degrees from 0 to below 360.
    bearing: f64,
}

impl MapCamera {
    /// Looks at `centre` from `zoom`, with the north up.
    #[must_use]
    pub fn at(centre: GeoPoint, zoom: Zoom) -> Self {
        Self {
            centre: World::from(centre),
            zoom,
            bearing: 0.0,
        }
    }

    /// The same with `bearing` up, in degrees clockwise from the north: at 90 the east is up. A
    /// value that is not finite leaves the north up.
    #[must_use]
    pub fn facing(mut self, bearing: f64) -> Self {
        self.bearing = once_round(bearing);
        self
    }

    /// The place in the middle of the view.
    #[must_use]
    pub fn centre(self) -> GeoPoint {
        GeoPoint::from(self.centre)
    }

    /// How near the map is looked at.
    #[must_use]
    pub const fn zoom(self) -> Zoom {
        self.zoom
    }

    /// The direction that is up, in degrees clockwise from the north, from 0 to below 360.
    #[must_use]
    pub const fn bearing(self) -> f64 {
        self.bearing
    }

    pub(crate) const fn world_centre(self) -> World {
        self.centre
    }

    /// The camera that has `place` at `focal` in a view of `view`, from `zoom` and with `bearing`
    /// up. The centre may be past the edge of the world.
    pub(crate) fn with_place_at(
        place: World,
        focal: Offset<f64>,
        view: Size<f64>,
        zoom: Zoom,
        bearing: f64,
    ) -> Self {
        let camera = Self {
            centre: place,
            zoom,
            bearing: once_round(bearing),
        };
        let from_middle = camera.turned_to_world(focal - middle(view)) / zoom.side();
        camera.centred(World {
            x: place.x - from_middle.dx,
            y: place.y - from_middle.dy,
        })
    }

    /// Looks at `centre`, whichever copy of the world it is in, with `bearing` up.
    pub(crate) fn centred_on(centre: World, zoom: Zoom, bearing: f64) -> Self {
        Self {
            centre: World::MIDDLE,
            zoom,
            bearing: once_round(bearing),
        }
        .centred(centre)
    }

    fn centred(self, centre: World) -> Self {
        Self {
            centre: World {
                x: centre.x - centre.x.floor(),
                y: centre.y,
            },
            ..self
        }
    }

    /// The camera after the picture has moved by `pan`.
    pub(crate) fn panned(self, pan: Offset<f64>) -> Self {
        let moved = self.turned_to_world(pan) / self.zoom.side();
        self.centred(World {
            x: self.centre.x - moved.dx,
            y: self.centre.y - moved.dy,
        })
    }

    /// Where `place` is in a view of `view`, in the copy of the world nearest to the middle.
    pub(crate) fn to_view(self, place: World, view: Size<f64>) -> Offset<f64> {
        self.to_view_as_is(place.beside(self.centre.x), view)
    }

    /// The same in the copy of the world that `place` is in.
    pub(crate) fn to_view_as_is(self, place: World, view: Size<f64>) -> Offset<f64> {
        let from_middle = Offset::new(place.x - self.centre.x, place.y - self.centre.y);
        self.turned_to_view(from_middle * self.zoom.side()) + middle(view)
    }

    /// The place at `point` of a view of `view`. Its `x` says which copy of the world it is in.
    pub(crate) fn to_world(self, point: Offset<f64>, view: Size<f64>) -> World {
        let from_middle = self.turned_to_world(point - middle(view)) / self.zoom.side();
        World {
            x: self.centre.x + from_middle.dx,
            y: self.centre.y + from_middle.dy,
        }
    }

    /// `offset` of a view along the axes of the world.
    pub(crate) fn turned_to_world(self, offset: Offset<f64>) -> Offset<f64> {
        turned(offset, self.bearing)
    }

    /// `offset` along the axes of the world as it is in a view.
    fn turned_to_view(self, offset: Offset<f64>) -> Offset<f64> {
        turned(offset, -self.bearing)
    }
}

fn middle(view: Size<f64>) -> Offset<f64> {
    Offset::new(view.width / 2.0, view.height / 2.0)
}

/// `degrees` from 0 to below 360; 0 for a value that is not finite.
fn once_round(degrees: f64) -> f64 {
    let once = degrees.rem_euclid(360.0);
    // A tiny negative one is rounded up to the whole circle.
    if once < 360.0 { once } else { 0.0 }
}

/// `offset` turned clockwise by `degrees`. By no turn it is the same to its last bit, and by a
/// quarter it stays on the grid.
fn turned(offset: Offset<f64>, degrees: f64) -> Offset<f64> {
    let Offset { dx, dy, .. } = offset;
    let quarters = degrees / 90.0;
    let (sin, cos) = if quarters.fract() == 0.0 {
        match quarters.rem_euclid(4.0) {
            1.0 => (1.0, 0.0),
            2.0 => (0.0, -1.0),
            3.0 => (-1.0, 0.0),
            _ => return offset,
        }
    } else {
        degrees.to_radians().sin_cos()
    };
    Offset::new(dx * cos - dy * sin, dx * sin + dy * cos)
}

/// The zooms a map goes between.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ZoomRange {
    pub(crate) least: Zoom,
    pub(crate) greatest: Zoom,
}

impl ZoomRange {
    /// The nearest camera to `camera` whose view shows no more than there is: no zoom outside the
    /// range, no world smaller than the view is high, and nothing past a pole.
    pub(crate) fn held(self, camera: MapCamera, view: Size<f64>) -> MapCamera {
        let zoom = self.zoom(camera.zoom, camera, view);
        // Half of what the view shows from the north to the south, in units of the world.
        let half = (height_along_the_world(camera, view) / zoom.side() / 2.0).min(0.5);
        MapCamera {
            centre: World {
                x: camera.centre.x,
                y: camera.centre.y.clamp(half, 1.0 - half),
            },
            zoom,
            ..camera
        }
    }

    /// `zoom` as a view of `view` that is turned as `camera` may have it.
    pub(crate) fn zoom(self, zoom: Zoom, camera: MapCamera, view: Size<f64>) -> Zoom {
        let (least, greatest) = self.of_view(camera, view);
        Zoom(zoom.0.clamp(least.0, greatest.0))
    }

    /// The least and the greatest zoom of such a view. The world fills it where the range lets it.
    pub(crate) fn of_view(self, camera: MapCamera, view: Size<f64>) -> (Zoom, Zoom) {
        let filled = Zoom::of_side(height_along_the_world(camera, view));
        let least = self.least.0.max(filled.0).min(self.greatest.0);
        (Zoom(least), self.greatest)
    }

    /// The nearest camera from which all of `bounds` is seen within `insets` of a view of `view`,
    /// with the bearing of `camera`.
    pub(crate) fn showing(
        self,
        bounds: GeoBounds,
        insets: EdgeInsets,
        camera: MapCamera,
        view: Size<f64>,
    ) -> MapCamera {
        let (south_west, north_east) = (
            World::from(bounds.south_west()),
            World::from(bounds.north_east()),
        );
        let wide = north_east.x - south_west.x;
        let wide = if wide < 0.0 { wide + 1.0 } else { wide };
        let high = south_west.y - north_east.y;
        let middle = World {
            x: south_west.x + wide / 2.0,
            y: north_east.y + high / 2.0,
        };
        // The box around the turned bounds, at a world one point wide.
        let (across, along) = (
            camera.turned_to_view(Offset::new(wide, high)),
            camera.turned_to_view(Offset::new(wide, -high)),
        );
        let needs = Size::new(
            across.dx.abs().max(along.dx.abs()),
            across.dy.abs().max(along.dy.abs()),
        );
        let room = Size::new(
            (view.width - insets.left - insets.right).max(1.0),
            (view.height - insets.top - insets.bottom).max(1.0),
        );
        let side = (room.width / needs.width).min(room.height / needs.height);
        // One place alone asks for no size, and is shown from as near as the map goes.
        let zoom = self.zoom(Zoom::of_side(side), camera, view);
        let focal = Offset::new(
            insets.left + room.width / 2.0,
            insets.top + room.height / 2.0,
        );
        self.held(
            MapCamera::with_place_at(middle, focal, view, zoom, camera.bearing),
            view,
        )
    }
}

/// How much of the world's north to south a view of `view` spans, in points.
fn height_along_the_world(camera: MapCamera, view: Size<f64>) -> f64 {
    let across = camera.turned_to_world(Offset::new(view.width, 0.0));
    let along = camera.turned_to_world(Offset::new(0.0, view.height));
    across.dy.abs() + along.dy.abs()
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: Size<f64> = Size::new(400.0, 300.0);
    const RANGE: ZoomRange = ZoomRange {
        least: Zoom::new(0.0),
        greatest: Zoom::new(19.0),
    };

    fn at(latitude: f64, longitude: f64) -> GeoPoint {
        GeoPoint::try_new(latitude, longitude).expect("a place")
    }

    fn near(a: Offset<f64>, b: Offset<f64>) -> bool {
        (a - b).distance() < 1e-6
    }

    #[test]
    fn a_zoom_is_held_to_what_there_is() {
        for (given, kept) in [
            (12.5, 12.5),
            (-3.0, 0.0),
            (99.0, 30.0),
            (f64::NAN, 0.0),
            (f64::INFINITY, 30.0),
        ] {
            assert_eq!(Zoom::new(given).get(), kept);
        }
    }

    #[test]
    fn the_bearing_is_what_is_up() {
        let here = at(10.0, 20.0);
        let east = World::from(at(10.0, 21.0));
        let camera = MapCamera::at(here, Zoom::new(6.0));
        let middle = Offset::new(200.0, 150.0);
        let ahead = camera.to_view(east, VIEW) - middle;
        assert!(ahead.dx > 40.0 && ahead.dy.abs() < 1e-6, "{ahead:?}");
        let up = camera.facing(90.0).to_view(east, VIEW) - middle;
        assert!(up.dy < -40.0 && up.dx.abs() < 1e-6, "{up:?}");
        assert_eq!(camera.facing(-90.0).bearing(), 270.0);
        assert_eq!(camera.facing(-1e-300).bearing(), 0.0);
        assert_eq!(camera.facing(f64::NAN).bearing(), 0.0);
    }

    #[test]
    fn a_place_stays_under_the_point_it_is_held_at() {
        let camera = MapCamera::at(at(48.0, 179.99), Zoom::new(14.3)).facing(33.0);
        let focal = Offset::new(31.0, 270.0);
        let held = camera.to_world(focal, VIEW);
        for (zoom, bearing) in [(14.3, 33.0), (3.0, 200.0), (22.0, 359.0)] {
            let moved = MapCamera::with_place_at(held, focal, VIEW, Zoom::new(zoom), bearing);
            assert!(near(moved.to_view(held, VIEW), focal), "{zoom} {bearing}");
        }
    }

    #[test]
    fn a_pan_moves_the_picture_whatever_is_up() {
        let place = World::from(at(48.0, 2.0));
        for bearing in [0.0, 90.0, 217.0] {
            let camera = MapCamera::at(at(48.0, 2.0), Zoom::new(10.0)).facing(bearing);
            let pan = Offset::new(17.0, -5.0);
            let was = camera.to_view(place, VIEW);
            assert!(near(camera.panned(pan).to_view(place, VIEW), was + pan));
        }
    }

    #[test]
    fn a_view_shows_nothing_past_a_pole() {
        let shows = |camera: MapCamera| {
            let corners = [(0.0, 0.0), (400.0, 0.0), (0.0, 300.0), (400.0, 300.0)]
                .map(|(x, y)| camera.to_world(Offset::new(x, y), VIEW).y);
            (
                corners.iter().copied().fold(f64::INFINITY, f64::min),
                corners.iter().copied().fold(f64::NEG_INFINITY, f64::max),
            )
        };
        for bearing in [0.0, 30.0, 90.0] {
            for zoom in [0.0, 2.0, 7.7] {
                for latitude in [-85.0, 0.0, 85.0] {
                    let camera = MapCamera::at(at(latitude, 0.0), Zoom::new(zoom)).facing(bearing);
                    let (north, south) = shows(RANGE.held(camera, VIEW));
                    assert!(north > -1e-9 && south < 1.0 + 1e-9, "{north} {south}");
                }
            }
        }
        let inside = MapCamera::at(at(50.0, 7.0), Zoom::new(11.0)).facing(12.0);
        assert_eq!(RANGE.held(inside, VIEW), inside);
        assert_eq!(
            RANGE
                .held(MapCamera::at(at(0.0, 0.0), Zoom::new(25.0)), VIEW)
                .zoom(),
            Zoom::new(19.0)
        );
    }

    #[test]
    fn bounds_are_shown_as_near_as_all_of_them_is_seen() {
        let insets = EdgeInsets::new(10.0, 20.0, 30.0, 40.0);
        for (west, east) in [(5.0, 9.0), (178.0, -177.0)] {
            for bearing in [0.0, 40.0] {
                let bounds = GeoBounds::try_new(at(47.0, west), at(49.0, east)).expect("bounds");
                let turned = MapCamera::at(at(0.0, 0.0), Zoom::LEAST).facing(bearing);
                let camera = RANGE.showing(bounds, insets, turned, VIEW);
                let corners = [(47.0, west), (47.0, east), (49.0, west), (49.0, east)]
                    .map(|(lat, lon)| camera.to_view(World::from(at(lat, lon)), VIEW));
                let left = corners.iter().map(|c| c.dx).fold(f64::INFINITY, f64::min);
                let right = corners.iter().map(|c| c.dx).fold(0.0, f64::max);
                let top = corners.iter().map(|c| c.dy).fold(f64::INFINITY, f64::min);
                let bottom = corners.iter().map(|c| c.dy).fold(0.0, f64::max);
                let gaps = [
                    left - insets.left,
                    VIEW.width - insets.right - right,
                    top - insets.top,
                    VIEW.height - insets.bottom - bottom,
                ];
                assert!(gaps.iter().all(|&gap| gap > -1e-6), "{gaps:?}");
                assert!(gaps.iter().any(|&gap| gap < 1e-6), "no nearer: {gaps:?}");
            }
        }
        let all = GeoBounds::try_new(at(-10.0, -180.0), at(10.0, 180.0)).expect("bounds");
        let from = MapCamera::at(at(0.0, 90.0), Zoom::new(3.0));
        let camera = RANGE.showing(all, EdgeInsets::ZERO, from, VIEW);
        assert!(camera.centre().longitude().abs() < 1e-9, "{camera:?}");
        assert!((camera.zoom().side() - VIEW.width).abs() < 1e-6 || camera.zoom() == RANGE.least);
        let place = at(47.0, 5.0);
        let alone = GeoBounds::around([place]).expect("a place");
        let camera = RANGE.showing(
            alone,
            EdgeInsets::ZERO,
            MapCamera::at(place, Zoom::LEAST),
            VIEW,
        );
        assert_eq!(camera.zoom(), Zoom::new(19.0));
    }
}
