//! A style for tiles of the [Shortbread](https://shortbread-tiles.org/schema/1.0/) schema.

use flui_sdk::painting::LinePattern;
use flui_sdk::painting::styling::Color;
use flui_sdk::painting::typography::{FontStyle, FontWeight, TextStyle};

use crate::palette::MapPalette;
use crate::style::{ByZoom, MapLayer, MapStyle};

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

/// `places` lie over the ground and under the names of streets and places.
pub(crate) fn style(palette: &MapPalette, places: Vec<MapLayer>) -> MapStyle {
    let p = palette;
    let water_ways = |kinds: &[&'static str], width: &[(f64, f64)]| {
        MapLayer::lines("water_lines", ByZoom::new(width.iter().copied()), p.water)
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
            ByZoom::new([(14.0, 0.6), (17.0, 3.0), (20.0, 16.0)]),
            p.ground,
        ),
        MapLayer::areas("street_polygons", p.street).but_not("tunnel", [true]),
        MapLayer::areas("buildings", p.building),
        MapLayer::lines("buildings", 1.0, p.building_edge).from_zoom(16.0),
    ];

    let streets = |kinds: &[&'static str], width: ByZoom, color| {
        MapLayer::lines("streets", width, color)
            .only("kind", kinds.iter().copied())
            .but_not("tunnel", [true])
    };
    layers.push(
        streets(
            &PATHS,
            ByZoom::new([(14.0, 0.0), (15.0, 0.7), (17.0, 1.6), (20.0, 6.0)]),
            p.path,
        )
        .pattern(dashes(3.0, 1.5))
        .from_zoom(14.0),
    );
    // A road under the ground is a faint band, so that it does not end at a tunnel's mouth.
    layers.push(
        MapLayer::lines(
            "streets",
            ByZoom::new([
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
    let width = |class: &Class| ByZoom::new(class.width.iter().copied());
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
        ByZoom::new([
            (9.0, 0.0),
            (10.0, 0.5),
            (14.0, 1.0),
            (17.0, 2.0),
            (20.0, 5.0),
        ]),
        p.rail,
    ));
    layers.extend(one_ways(p));
    layers.extend(borders(p));
    layers.extend(places);
    layers.extend(words(p));
    MapStyle::new(p.ground).layers(layers)
}

fn dashes(on: f64, off: f64) -> LinePattern {
    LinePattern::dashes(on, off).expect("two lengths above zero")
}

/// Arrows on the streets that are driven one way. `oneway` is true of those too that go against their line,
/// which `oneway_reverse` tells.
fn one_ways(p: &MapPalette) -> [MapLayer; 2] {
    let arrows = LinePattern::arrows(26.0).expect("room for an arrow");
    let layer = |pattern| {
        let kinds = (CLASSES.iter()).flat_map(|class| class.kinds.iter().copied());
        MapLayer::lines(
            "streets",
            ByZoom::new([(16.0, 4.5), (18.0, 6.0), (20.0, 11.0)]),
            Color::lerp(p.street, p.words, 0.45),
        )
        .pattern(pattern)
        .only("kind", kinds)
        .but_not("tunnel", [true])
        .from_zoom(16.0)
    };
    [
        layer(arrows)
            .only("oneway", [true])
            .but_not("oneway_reverse", [true]),
        layer(arrows.backwards()).only("oneway_reverse", [true]),
    ]
}

/// Between countries a whole line, or a dashed one where they do not agree, and between the parts of a
/// country a faint dashed one.
fn borders(p: &MapPalette) -> [MapLayer; 3] {
    let layer = |level: f64, width: &[(f64, f64)], color| {
        MapLayer::lines("boundaries", ByZoom::new(width.iter().copied()), color)
            .only("admin_level", [level])
            .but_not("maritime", [true])
    };
    let countries = || layer(2.0, &[(2.0, 0.6), (8.0, 1.4), (14.0, 2.4)], p.border);
    [
        layer(
            4.0,
            &[(7.0, 0.6), (10.0, 1.0), (14.0, 1.4)],
            Color::lerp(p.ground, p.border, 0.6),
        )
        .pattern(dashes(5.0, 3.0))
        .from_zoom(7.0),
        countries().but_not("disputed", [true]),
        countries()
            .only("disputed", [true])
            .pattern(dashes(4.0, 3.0)),
    ]
}

/// The names, the least first: a greater one is given room before it.
fn words(p: &MapPalette) -> Vec<MapLayer> {
    let halo = p.halo.with_opacity(0.9);
    let words = |source: &'static str, sizes: &[(f64, f64)], ink| {
        MapLayer::words(source, ByZoom::new(sizes.iter().copied()), ink).halo(halo, 1.5)
    };
    let water = |source, sizes: &[(f64, f64)]| {
        words(source, sizes, p.water_words)
            .set_in(TextStyle::new().with_font_style(FontStyle::Italic))
    };
    let faint = Color::lerp(p.ground, p.words, 0.72);
    let streets = |kinds: &[&'static str], sizes: &[(f64, f64)]| {
        words("street_labels", sizes, p.words).only("kind", kinds.iter().copied())
    };
    // A name is let go of once its place is larger than the view.
    let places = |kinds: &[&'static str], sizes: &[(f64, f64)], ink, weight| {
        words("place_labels", sizes, ink)
            .only("kind", kinds.iter().copied())
            .set_in(TextStyle::new().with_font_weight(weight))
            .greatest_first("population")
    };
    vec![
        words("addresses", &[(17.5, 9.5), (20.0, 12.0)], faint)
            .saying("housenumber")
            .from_zoom(17.5),
        water(
            "water_polygons_labels",
            &[(6.0, 10.0), (12.0, 11.0), (17.0, 14.0)],
        )
        .as_large_as(24.0, "way_area"),
        water("water_lines_labels", &[(11.0, 10.0), (17.0, 13.0)])
            .only("kind", ["river", "canal", "stream"])
            .from_zoom(12.0),
        streets(
            &[
                "service",
                "pedestrian",
                "footway",
                "path",
                "cycleway",
                "track",
            ],
            &[(16.0, 9.5), (19.0, 13.0)],
        )
        .from_zoom(16.0),
        streets(
            &["unclassified", "residential", "living_street"],
            &[(15.0, 9.5), (17.0, 11.5), (19.0, 14.0)],
        )
        .from_zoom(15.0),
        streets(
            &["secondary", "tertiary"],
            &[(13.5, 9.5), (17.0, 12.5), (19.0, 15.0)],
        )
        .from_zoom(13.5),
        streets(
            &["motorway", "trunk", "primary"],
            &[(12.0, 9.5), (17.0, 13.0), (19.0, 16.0)],
        )
        .from_zoom(12.0),
        places(
            &["neighbourhood", "quarter"],
            &[(13.5, 10.5), (16.0, 13.0), (16.5, 0.0)],
            faint,
            FontWeight::W500,
        )
        .from_zoom(13.5),
        places(
            &["hamlet", "locality", "isolated_dwelling", "farm"],
            &[(13.0, 10.0), (16.0, 12.5), (17.5, 0.0)],
            faint,
            FontWeight::NORMAL,
        )
        .from_zoom(13.0),
        places(
            &["village", "suburb"],
            &[(10.5, 10.0), (15.0, 14.0), (16.0, 0.0)],
            p.words,
            FontWeight::W500,
        )
        .from_zoom(10.5),
        places(
            &["town"],
            &[(8.0, 10.5), (14.0, 17.0), (15.5, 0.0)],
            p.words,
            FontWeight::W500,
        )
        .from_zoom(8.0),
        places(
            &["city"],
            &[(5.0, 11.0), (12.0, 20.0), (14.0, 22.0), (15.0, 0.0)],
            p.words,
            FontWeight::W600,
        )
        .from_zoom(5.0),
        places(
            &["capital", "state_capital"],
            &[(3.0, 11.0), (12.0, 22.0), (14.0, 24.0), (15.0, 0.0)],
            p.words,
            FontWeight::W700,
        ),
    ]
}
