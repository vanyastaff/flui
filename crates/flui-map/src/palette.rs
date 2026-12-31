//! The colours of a map, made from those of the application.

use flui_sdk::painting::styling::Color;

/// The colours [`MapStyle::streets`](crate::MapStyle::streets) draws in.
///
/// [`MapPalette::of`] makes all of them from the two colours an interface is made of, light or
/// dark, and any can be set to another after it.
///
/// ```
/// use flui_map::{MapPalette, MapStyle};
/// use flui_sdk::painting::styling::Color;
///
/// // What the application's theme has for its surface and for the words on it.
/// let mut palette = MapPalette::of(Color::rgb(0x14, 0x13, 0x18), Color::rgb(0xE6, 0xE1, 0xE5));
/// palette.water = Color::rgb(0x20, 0x30, 0x44);
/// let style = MapStyle::streets(&palette);
/// # let _ = style;
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct MapPalette {
    /// Where nothing else is.
    pub ground: Color,
    /// Where people live and work.
    pub town: Color,
    /// Woods, parks and meadows.
    pub green: Color,
    /// Beaches and bare ground.
    pub sand: Color,
    /// Seas, lakes, rivers and brooks.
    pub water: Color,
    /// Houses.
    pub building: Color,
    /// The edge of a house.
    pub building_edge: Color,
    /// Streets of a town.
    pub street: Color,
    /// The edge of a street of a town.
    pub street_edge: Color,
    /// Roads from town to town.
    pub road: Color,
    /// Their edge.
    pub road_edge: Color,
    /// Motorways.
    pub motorway: Color,
    /// Their edge.
    pub motorway_edge: Color,
    /// Ways on foot and by bicycle.
    pub path: Color,
    /// Rails.
    pub rail: Color,
    /// Between two countries, and fainter between the parts of one.
    pub border: Color,
    /// The names of places and streets.
    pub words: Color,
    /// The icons of stops, shops and cafes, and their names.
    pub places: Color,
    /// The names of waters.
    pub water_words: Color,
    /// Around all names, so that they are read over anything.
    pub halo: Color,
}

impl MapPalette {
    /// The colours for an interface whose surfaces are `surface` with words in `ink`. Water is blue
    /// and woods are green in either; how bright they are is the surface's.
    #[must_use]
    pub fn of(surface: Color, ink: Color) -> Self {
        const BLUE: Color = Color::rgb(0x3D, 0x8F, 0xD6);
        const GREEN: Color = Color::rgb(0x4C, 0xA0, 0x4A);
        const SAND: Color = Color::rgb(0xD9, 0xB6, 0x5A);
        const AMBER: Color = Color::rgb(0xF0, 0x9A, 0x2E);
        let mix = |hue, share| Color::lerp(surface, hue, share);
        let ground = mix(ink, 0.05);
        let over = |hue, share| Color::lerp(ground, hue, share);
        // A street is brighter than the ground on a light map and on a dark one.
        let (street, building) = if surface.is_dark() {
            (mix(ink, 0.24), mix(ink, 0.15))
        } else {
            (surface, mix(ink, 0.11))
        };
        Self {
            ground,
            town: over(ink, 0.03),
            green: over(GREEN, 0.22),
            sand: over(SAND, 0.25),
            water: over(BLUE, 0.4),
            building,
            building_edge: Color::lerp(building, ink, 0.12),
            street,
            street_edge: over(ink, 0.16),
            road: Color::lerp(street, AMBER, 0.28),
            road_edge: Color::lerp(over(ink, 0.22), AMBER, 0.25),
            motorway: Color::lerp(street, AMBER, 0.5),
            motorway_edge: Color::lerp(over(ink, 0.25), AMBER, 0.6),
            path: over(ink, 0.2),
            rail: over(ink, 0.38),
            border: over(ink, 0.55),
            words: over(ink, 0.88),
            places: Color::lerp(over(ink, 0.8), AMBER, 0.3),
            water_words: Color::lerp(over(BLUE, 0.8), ink, 0.35),
            halo: if surface.is_dark() { ground } else { surface },
        }
    }
}
