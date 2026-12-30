//! A style for tiles of the [Shortbread](https://shortbread-tiles.org/schema/1.0/) schema.

use flui_sdk::painting::styling::Color;

use crate::palette::MapPalette;
use crate::style::{MapLayer, MapStyle, MapWidth};

/// The kinds of `land` in each colour.
const TOWN: [&str; 6] = [
    "residential",
    "industrial",
    "commercial",
    "retail",
    "railway",
    "garages",
];
const GREEN: [&str; 19] = [
    "forest",
    "grass",
    "meadow",
    "wet_meadow",
    "grassland",
    "park",
    "garden",
    "scrub",
    "heath",
    "orchard",
    "vineyard",
    "allotments",
    "cemetery",
    "village_green",
    "recreation_ground",
    "golf_course",
    "playground",
    "plant_nursery",
    "swamp",
];
const SAND: [&str; 5] = ["sand", "beach", "scree", "bare_rock", "shingle"];

/// One class of street, from the least to the greatest.
struct Class {
    kinds: &'static [&'static str],
    /// How wide it is, by the zoom.
    width: &'static [(f64, f64)],
    /// From which zoom on it has an edge.
    edge_from: f64,
}

const PATHS: [&str; 6] = ["footway", "path", "steps", "cycleway", "bridleway", "track"];
const RAILS: [&str; 7] = [
    "rail",
    "light_rail",
    "subway",
    "tram",
    "narrow_gauge",
    "monorail",
    "funicular",
];

const CLASSES: [Class; 5] = [
    Class {
        kinds: &["service", "pedestrian", "busway", "taxiway"],
        width: &[(14.0, 0.0), (15.0, 1.0), (17.0, 5.0), (20.0, 32.0)],
        edge_from: 16.0,
    },
    Class {
        kinds: &["unclassified", "residential", "living_street"],
        width: &[
            (12.0, 0.0),
            (13.0, 0.6),
            (15.0, 2.5),
            (17.0, 9.0),
            (20.0, 56.0),
        ],
        edge_from: 14.0,
    },
    Class {
        kinds: &["secondary", "tertiary"],
        width: &[
            (9.0, 0.0),
            (10.0, 0.6),
            (13.0, 2.0),
            (15.0, 5.0),
            (17.0, 13.0),
            (20.0, 72.0),
        ],
        edge_from: 11.0,
    },
    Class {
        kinds: &["trunk", "primary"],
        width: &[
            (6.0, 0.0),
            (7.0, 0.6),
            (11.0, 1.8),
            (13.0, 3.2),
            (15.0, 7.0),
            (17.0, 16.0),
            (20.0, 84.0),
        ],
        edge_from: 8.0,
    },
    Class {
        kinds: &["motorway"],
        width: &[
            (5.0, 0.0),
            (6.0, 0.8),
            (11.0, 2.4),
            (13.0, 4.0),
            (15.0, 8.0),
            (17.0, 18.0),
            (20.0, 92.0),
        ],
        edge_from: 9.0,
    },
];

pub(crate) fn style(palette: &MapPalette) -> MapStyle {
    let p = palette;
    let water_ways = |kinds: &[&'static str], width: &[(f64, f64)]| {
        MapLayer::lines(
            "water_lines",
            MapWidth::by_zoom(width.iter().copied()),
            p.water,
        )
        .only("kind", kinds.iter().copied())
        .but_not("tunnel", [true])
    };
    let mut layers = vec![
        MapLayer::areas("land", p.town).only("kind", TOWN),
        MapLayer::areas("land", p.green).only("kind", GREEN),
        MapLayer::areas("land", p.sand).only("kind", SAND),
        MapLayer::areas("ocean", p.water),
        MapLayer::areas("water_polygons", p.water),
        water_ways(
            &["river", "canal"],
            &[(9.0, 0.6), (13.0, 2.0), (17.0, 9.0), (20.0, 40.0)],
        ),
        water_ways(
            &["stream", "ditch"],
            &[(13.0, 0.0), (14.0, 0.7), (17.0, 2.5), (20.0, 9.0)],
        ),
        MapLayer::areas("dam_polygons", p.ground),
        MapLayer::areas("pier_polygons", p.ground),
        MapLayer::lines(
            "pier_lines",
            MapWidth::by_zoom([(14.0, 0.6), (17.0, 3.0), (20.0, 16.0)]),
            p.ground,
        ),
        MapLayer::areas("street_polygons", p.street).but_not("tunnel", [true]),
        MapLayer::areas("buildings", p.building),
        MapLayer::lines("buildings", 1.0, p.building_edge).from_zoom(16.0),
    ];

    let streets = |kinds: &[&'static str], width: MapWidth, color| {
        MapLayer::lines("streets", width, color)
            .only("kind", kinds.iter().copied())
            .but_not("tunnel", [true])
    };
    layers.push(
        streets(
            &PATHS,
            MapWidth::by_zoom([(14.0, 0.0), (15.0, 0.7), (17.0, 1.6), (20.0, 6.0)]),
            p.path,
        )
        .from_zoom(14.0),
    );
    // A road under the ground is a faint band, so that it does not end at a tunnel's mouth.
    layers.push(
        MapLayer::lines(
            "streets",
            MapWidth::by_zoom([
                (9.0, 0.0),
                (10.0, 0.6),
                (15.0, 4.0),
                (17.0, 9.0),
                (20.0, 48.0),
            ]),
            Color::lerp(p.ground, p.street_edge, 0.6),
        )
        .only("kind", ["motorway", "trunk", "primary", "secondary"])
        .only("tunnel", [true]),
    );
    // All edges lie under all streets, so where two meet there is no edge across.
    let width = |class: &Class| MapWidth::by_zoom(class.width.iter().copied());
    let edges = [
        p.street_edge,
        p.street_edge,
        p.street_edge,
        p.road_edge,
        p.motorway_edge,
    ];
    for (class, color) in CLASSES.iter().zip(edges) {
        layers.push(streets(class.kinds, width(class).and(1.6), color).from_zoom(class.edge_from));
    }
    let colors = [p.street, p.street, p.street, p.road, p.motorway];
    for (class, color) in CLASSES.iter().zip(colors) {
        layers.push(streets(class.kinds, width(class), color));
    }
    layers.push(streets(
        &RAILS,
        MapWidth::by_zoom([
            (9.0, 0.0),
            (10.0, 0.5),
            (14.0, 1.0),
            (17.0, 2.0),
            (20.0, 5.0),
        ]),
        p.rail,
    ));
    layers.push(
        MapLayer::lines(
            "boundaries",
            MapWidth::by_zoom([(2.0, 0.6), (8.0, 1.4), (14.0, 2.4)]),
            p.border,
        )
        .only("admin_level", [2.0])
        .but_not("maritime", [true]),
    );
    MapStyle::new(p.ground).layers(layers)
}
