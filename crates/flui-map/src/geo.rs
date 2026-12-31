//! Places on the earth, and where the map puts them: the web's Mercator projection, as every
//! server of tiles draws it.

use std::f64::consts::{PI, TAU};

/// The latitude the map ends at: there the projection makes the world a square.
const EDGE: f64 = 85.051_128_779_806_6;

/// A place on the earth, in degrees.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GeoPoint {
    latitude: f64,
    longitude: f64,
}

/// Why two numbers are no place on the earth.
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum GeoError {
    /// A coordinate is not a number, or has no end.
    #[error("a coordinate is not finite: latitude {latitude}, longitude {longitude}")]
    NotFinite {
        /// The latitude given.
        latitude: f64,
        /// The longitude given.
        longitude: f64,
    },
    /// The latitude is past a pole. A latitude and a longitude given in the wrong order often end
    /// here.
    #[error("a latitude is at most 90 degrees from the equator, and this one is {0}")]
    PastThePole(f64),
    /// The southern corner of bounds is north of the northern one.
    #[error("the south of the bounds, {south}, is north of their north, {north}")]
    UpsideDown {
        /// The latitude of the southern corner.
        south: f64,
        /// The latitude of the northern corner.
        north: f64,
    },
}

impl GeoPoint {
    /// The place at `latitude`, north of the equator, and `longitude`, east of Greenwich, in
    /// degrees. A longitude goes round: 190° is 170° west. The 180th meridian is both -180° and
    /// 180°, as it was given: bounds between the two are the whole way round.
    ///
    /// The map ends at 85.05° north and south, and a place past that is shown at its edge.
    ///
    /// # Errors
    ///
    /// [`GeoError::NotFinite`], and [`GeoError::PastThePole`] for a latitude past 90° either way.
    pub fn try_new(latitude: f64, longitude: f64) -> Result<Self, GeoError> {
        if !latitude.is_finite() || !longitude.is_finite() {
            return Err(GeoError::NotFinite {
                latitude,
                longitude,
            });
        }
        if latitude.abs() > 90.0 {
            return Err(GeoError::PastThePole(latitude));
        }
        Ok(Self {
            latitude,
            longitude: around(longitude),
        })
    }

    /// Degrees north of the equator, from -90 to 90.
    #[must_use]
    pub const fn latitude(self) -> f64 {
        self.latitude
    }

    /// Degrees east of Greenwich, from -180 to 180.
    #[must_use]
    pub const fn longitude(self) -> f64 {
        self.longitude
    }
}

/// `longitude` as it is from -180 to 180. One that is there already is left as it is, to its
/// last bit.
fn around(longitude: f64) -> f64 {
    if (-180.0..=180.0).contains(&longitude) {
        longitude
    } else {
        // `rem_euclid` can round up to its divisor.
        let east = (longitude + 180.0).rem_euclid(360.0);
        if east >= 360.0 { -180.0 } else { east - 180.0 }
    }
}

/// A part of the earth between two parallels and two meridians.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeoBounds {
    south_west: GeoPoint,
    north_east: GeoPoint,
}

impl GeoBounds {
    /// What lies between two corners. Where the west is greater than the east, it goes across the
    /// 180th meridian.
    ///
    /// # Errors
    ///
    /// [`GeoError::UpsideDown`] where the south is north of the north.
    pub fn try_new(south_west: GeoPoint, north_east: GeoPoint) -> Result<Self, GeoError> {
        if south_west.latitude > north_east.latitude {
            return Err(GeoError::UpsideDown {
                south: south_west.latitude,
                north: north_east.latitude,
            });
        }
        Ok(Self {
            south_west,
            north_east,
        })
    }

    /// The least bounds that hold all of `places`, going whichever way round the earth is
    /// shorter; `None` without a place.
    #[must_use]
    pub fn around(places: impl IntoIterator<Item = GeoPoint>) -> Option<Self> {
        let mut longitudes = Vec::new();
        let (mut south, mut north) = (f64::INFINITY, f64::NEG_INFINITY);
        for place in places {
            longitudes.push(place.longitude);
            south = south.min(place.latitude);
            north = north.max(place.latitude);
        }
        longitudes.sort_by(f64::total_cmp);
        let (&first, &last) = (longitudes.first()?, longitudes.last()?);
        // The bounds are what is left of the circle without its widest gap between neighbours.
        let mut widest = (first + 360.0 - last, last, first);
        for pair in longitudes.windows(2) {
            let gap = pair[1] - pair[0];
            if gap > widest.0 {
                widest = (gap, pair[0], pair[1]);
            }
        }
        let (_, east, west) = widest;
        Some(Self {
            south_west: GeoPoint {
                latitude: south,
                longitude: west,
            },
            north_east: GeoPoint {
                latitude: north,
                longitude: east,
            },
        })
    }

    /// The corner with the least latitude, on the western side.
    #[must_use]
    pub const fn south_west(self) -> GeoPoint {
        self.south_west
    }

    /// The corner with the greatest latitude, on the eastern side.
    #[must_use]
    pub const fn north_east(self) -> GeoPoint {
        self.north_east
    }
}

/// A place on the flat map, in units of its side: `x` goes east from the 180th meridian, `y` south
/// from the northern edge. A place shown in another copy of the world has the `x` of that copy,
/// below 0 or from 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct World {
    pub(crate) x: f64,
    pub(crate) y: f64,
}

impl World {
    /// The middle of the map: no latitude and no longitude.
    pub(crate) const MIDDLE: Self = Self { x: 0.5, y: 0.5 };

    /// The same place in the copy of the world whose middle is nearest to `x`.
    pub(crate) fn beside(self, x: f64) -> Self {
        Self {
            x: self.x - (self.x - x).round(),
            y: self.y,
        }
    }
}

impl From<GeoPoint> for World {
    fn from(place: GeoPoint) -> Self {
        let latitude = place.latitude.clamp(-EDGE, EDGE).to_radians();
        Self {
            x: (place.longitude + 180.0) / 360.0,
            y: (0.5 - latitude.tan().asinh() / TAU).clamp(0.0, 1.0),
        }
    }
}

impl From<World> for GeoPoint {
    fn from(place: World) -> Self {
        Self {
            latitude: (PI * (1.0 - 2.0 * place.y))
                .sinh()
                .atan()
                .to_degrees()
                .clamp(-90.0, 90.0),
            longitude: around(place.x * 360.0 - 180.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(latitude: f64, longitude: f64) -> GeoPoint {
        GeoPoint::try_new(latitude, longitude).expect("a place")
    }

    #[test]
    fn a_longitude_goes_round_and_a_latitude_does_not() {
        for (given, kept) in [
            (0.0, 0.0),
            (180.0, 180.0),
            (-180.0, -180.0),
            (190.0, -170.0),
            (-190.0, 170.0),
            (720.5, 0.5),
            (-180.000_000_000_000_03, -180.0),
        ] {
            assert_eq!(at(1.0, given).longitude(), kept, "{given}");
        }
        assert_eq!(
            GeoPoint::try_new(90.5, 0.0),
            Err(GeoError::PastThePole(90.5))
        );
        assert!(matches!(
            GeoPoint::try_new(f64::NAN, 0.0),
            Err(GeoError::NotFinite { .. })
        ));
    }

    #[test]
    fn the_projection_puts_known_places_where_the_servers_do() {
        // The tile of Moscow's Kremlin at level 12, by the formula of the servers.
        let world = World::from(at(55.7522, 37.6156));
        let tiles = 4096.0;
        assert_eq!(
            ((world.x * tiles).floor(), (world.y * tiles).floor()),
            (2475.0, 1280.0)
        );
        assert_eq!(World::from(at(0.0, 0.0)), World::MIDDLE);
        assert_eq!(World::from(at(89.0, 0.0)).y, 0.0);
        assert_eq!(World::from(at(-89.0, 0.0)).y, 1.0);
    }

    /// There and back a place moves by less than a hundredth of a millimetre.
    #[test]
    fn a_place_comes_back_from_the_map() {
        for latitude in [-85.0, -60.25, -0.001, 0.0, 33.3, 55.7522, 85.0] {
            for longitude in [-180.0, -77.7, 0.0, 37.6156, 179.999_999] {
                let back = GeoPoint::from(World::from(at(latitude, longitude)));
                assert!((back.latitude() - latitude).abs() < 1e-10, "{back:?}");
                assert!((back.longitude() - longitude).abs() < 1e-10, "{back:?}");
            }
        }
    }

    #[test]
    fn bounds_go_the_shorter_way_round() {
        let around = |longitudes: &[f64]| {
            let bounds =
                GeoBounds::around(longitudes.iter().map(|&east| at(10.0, east))).expect("a place");
            (
                bounds.south_west().longitude(),
                bounds.north_east().longitude(),
            )
        };
        assert_eq!(around(&[10.0, 30.0, 20.0]), (10.0, 30.0));
        assert_eq!(around(&[170.0, -170.0]), (170.0, -170.0));
        assert_eq!(around(&[-179.0, 178.0, 100.0]), (100.0, -179.0));
        assert_eq!(around(&[5.0]), (5.0, 5.0));
        assert_eq!(GeoBounds::around([]), None);
    }
}
