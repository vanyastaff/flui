//! A map of shapes: what it draws of a tile, in what order, and what a change of colours costs.

use std::cell::Cell;
use std::rc::Rc;

use flui_map::{
    Attribution, ByZoom, MapCamera, MapLayer, MapPalette, MapStyle, MapView, VectorSource,
};
use flui_painting::{DrawOp, LineMesh};
use flui_platform::testing::{ScriptedHttp, ScriptedResponse};
use flui_sdk::geometry::{Point, Rect};
use flui_sdk::painting::styling::Color;
use flui_sdk::painting::{LineMark, LinePattern};
use flui_testing::scenario::{DevicePixelRatio, WindowSpec};

use crate::common::tile_writer::{Is, Says, tile};
use crate::common::{Tile, VIEW, World, camera};

const GROUND: Color = Color::rgb(0xF0, 0xF0, 0xF0);
const WATER: Color = Color::rgb(0x20, 0x60, 0xA0);
const EDGE: Color = Color::rgb(0x40, 0x40, 0x40);
const STREET: Color = Color::rgb(0xFF, 0xD0, 0x20);

fn address((level, x, y): Tile) -> String {
    format!("https://shapes.test/{level}/{x}/{y}.mvt")
}

/// A lake in the first quarter of the tile, and a street from side to side below the middle.
fn shapes() -> Vec<u8> {
    let lake = vec![vec![[0, 0], [2048, 0], [2048, 2048], [0, 2048]]];
    let street = vec![vec![[-64, 3072], [4160, 3072]]];
    let says = vec![("kind", Says::Text("primary"))];
    tile(&[
        ("water", 4096, vec![(Is::Area, vec![], lake)]),
        ("streets", 4096, vec![(Is::Line, says, street)]),
    ])
}

fn server() -> ScriptedHttp {
    let server = ScriptedHttp::new();
    for level in 0..3_u8 {
        for x in 0..1 << level {
            for y in 0..1 << level {
                server.respond(address((level, x, y)), ScriptedResponse::ok(shapes()));
            }
        }
    }
    server
}

fn style(street: Color) -> MapStyle {
    let width = |width| ByZoom::new([(2.0, width), (3.0, width * 2.0)]);
    MapStyle::new(GROUND).layers([
        MapLayer::areas("water", WATER),
        MapLayer::lines("streets", width(6.0), EDGE),
        MapLayer::lines("streets", width(4.0), street),
    ])
}

fn world(server: ScriptedHttp, camera: MapCamera, style: impl Fn() -> MapStyle + 'static) -> World {
    world_in(WindowSpec::new(VIEW, VIEW), server, camera, style)
}

fn world_in(
    window: WindowSpec,
    server: ScriptedHttp,
    camera: MapCamera,
    style: impl Fn() -> MapStyle + 'static,
) -> World {
    World::in_window(server, camera, window, move |map, _| {
        let words = Attribution::new("© nobody");
        let source = VectorSource::try_new("https://shapes.test/{z}/{x}/{y}.mvt", words, style())
            .and_then(|source| source.try_levels(0..=2));
        MapView::new(map, source.expect("a source"))
    })
}

/// One thing drawn of the map.
#[derive(Debug, Clone, PartialEq)]
enum MapDraw {
    Ground(Rect, Color),
    /// Where the box of the areas lies.
    Areas(Rect, Color),
    /// Where the first line begins, and how wide it is in pixels.
    Lines(Point<f64>, f64, Color, usize),
    Group,
    Ends,
}

fn map_draws(world: &mut World) -> Vec<MapDraw> {
    let commands = world.t.frame().shown_commands();
    (commands.iter())
        .filter_map(|shown| {
            let command = &shown.command;
            let transform = &command.transform;
            let scale = transform.m[0].hypot(transform.m[1]);
            Some(match &command.op {
                // The plates of the words and of the controls have edges that are smoothed.
                DrawOp::Rect { rect, paint } if !paint.anti_alias => {
                    let color = paint.color;
                    MapDraw::Ground(transform.transform_rect(rect), color)
                }
                DrawOp::AreaMesh { areas, color } => {
                    let areas = command.payload(*areas);
                    MapDraw::Areas(transform.transform_rect(&areas.bounds()), *color)
                }
                DrawOp::LineMesh { lines, color } => {
                    let lines = command.payload(*lines);
                    let [x, y] = first_point(&lines.mesh).map(f64::from);
                    let (x, y) = transform.transform_point(x, y);
                    let address = lines.mesh.address();
                    MapDraw::Lines(
                        Point::new(x, y),
                        lines.stroke.width.physical(scale),
                        *color,
                        address,
                    )
                }
                DrawOp::SaveLayer { .. } => MapDraw::Group,
                DrawOp::RestoreLayer => MapDraw::Ends,
                _ => return None,
            })
        })
        .collect()
}

fn first_point(mesh: &LineMesh) -> [f32; 2] {
    mesh.points()[1]
}

fn until_streets(world: &mut World, count: usize) {
    world.until("the streets are here", |world| {
        let lines = |it: &MapDraw| matches!(it, MapDraw::Lines(..));
        map_draws(world).into_iter().filter(lines).count() == count
    });
}

fn near(a: Rect, b: Rect) -> bool {
    let sides = |of: Rect| [of.left(), of.top(), of.right(), of.bottom()];
    (sides(a).iter().zip(sides(b))).all(|(a, b)| (a - b).abs() < 0.04)
}

/// The edges of all streets lie under all streets, over the edges of tiles too, and the widths are
/// the camera's.
#[test]
fn each_layer_lies_over_all_tiles() {
    // Half a level nearer than the size the tiles of level 1 are made for.
    let mut world = world(server(), camera(0.0, 0.0, 2.5), || style(STREET));
    until_streets(&mut world, 8);
    let map_draws = map_draws(&mut world);
    let side = 512.0 * 0.5_f64.exp2();
    let corners = [(-1.0, -1.0), (0.0, -1.0), (-1.0, 0.0), (0.0, 0.0)];
    assert_eq!(map_draws.len(), 16, "{map_draws:#?}");
    for (at, (column, row)) in corners.into_iter().enumerate() {
        let (left, top) = (256.0 + column * side, 256.0 + row * side);
        let MapDraw::Ground(place, GROUND) = map_draws[at] else {
            panic!("{:?} is no ground", map_draws[at]);
        };
        assert!(
            near(place, Rect::from_ltwh(left, top, side, side)),
            "{place:?}"
        );
        let MapDraw::Areas(place, WATER) = map_draws[4 + at] else {
            panic!("{:?} is no water", map_draws[4 + at]);
        };
        let half = side / 2.0;
        assert!(
            near(place, Rect::from_ltwh(left, top, half, half)),
            "{place:?}"
        );
        for (layer, width, color) in [(8, 9.0, EDGE), (12, 6.0, STREET)] {
            let MapDraw::Lines(begins, is_wide, is, _) = map_draws[layer + at] else {
                panic!("{:?} is no street", map_draws[layer + at]);
            };
            let away = (begins.x - left).hypot(begins.y - (top + side * 0.75));
            assert!(away < 0.01, "{begins:?} of {left}, {top}");
            assert!((is_wide - width).abs() < 1e-6, "{is_wide} for {width}");
            assert_eq!(is, color);
        }
    }
}

/// From light to dark no tile is read again and no shape made again.
///
/// Red-check: another colour is another source.
/// ```diff
/// src/sheet.rs
/// -            && *self.loader.format() == format(source, ratio)
/// +            && self.style.borrow().as_ref() == source.style()
/// ```
#[test]
fn another_colour_draws_the_same_shapes() {
    let color = Rc::new(Cell::new(STREET));
    let of_street = Rc::clone(&color);
    let mut world = world(server(), camera(0.0, 0.0, 2.0), move || {
        style(of_street.get())
    });
    until_streets(&mut world, 8);
    world.until_quiet();
    let asked = world.server.requests().len();
    let before = map_draws(&mut world);
    color.set(Color::RED);
    // The page reads where the map is, and is built again.
    world.map().jump_to(camera(0.0, 0.001, 2.0));
    world.t.pump();
    let after = map_draws(&mut world);
    let meshes = |map_draws: &[MapDraw], of: Color| -> Vec<usize> {
        let address = |it: &MapDraw| match it {
            MapDraw::Lines(.., color, address) if *color == of => Some(*address),
            _ => None,
        };
        map_draws.iter().filter_map(address).collect()
    };
    assert_eq!(meshes(&before, STREET).len(), 4);
    assert_eq!(meshes(&after, Color::RED), meshes(&before, STREET));
    assert_eq!(world.server.requests().len(), asked);
}

/// A pattern is drawn along the shapes there are: a style that has dashes where there was a whole line, or
/// arrows, asks the server for nothing and draws the same meshes.
///
/// Red-check: draw the lines whole whatever the layer has.
/// ```diff
/// src/style.rs
/// -            Some(pattern) => width.patterned(pattern),
/// +            Some(_) => width.into(),
/// ```
#[test]
fn another_pattern_draws_the_same_shapes() {
    let dashes = LinePattern::dashes(3.0, 2.0).expect("two lengths");
    let arrows = LinePattern::arrows(9.0).expect("room for an arrow");
    let pattern = Rc::new(Cell::new(None));
    let of_street = Rc::clone(&pattern);
    let mut world = world(server(), camera(0.0, 0.0, 2.0), move || {
        let line = MapLayer::lines("streets", 3.0, STREET);
        MapStyle::new(GROUND).layer(match of_street.get() {
            Some(pattern) => line.pattern(pattern),
            None => line,
        })
    });
    until_streets(&mut world, 4);
    world.until_quiet();
    let asked = world.server.requests().len();
    let strokes = |world: &mut World| -> Vec<_> {
        let commands = world.t.frame().shown_commands();
        let of = |command: &flui_painting::DrawCommandBuf| match &command.op {
            DrawOp::LineMesh { lines, .. } => {
                let lines = command.payload(*lines);
                Some((lines.mesh.address(), lines.stroke.pattern))
            }
            _ => None,
        };
        (commands.iter())
            .filter_map(|shown| of(&shown.command))
            .collect()
    };
    let whole = strokes(&mut world);
    assert_eq!(whole.len(), 4);
    for (at, wanted) in [Some(dashes), Some(arrows), None].into_iter().enumerate() {
        pattern.set(wanted);
        // The page reads where the map is, and is built again.
        let aside = 0.001 * f64::from(u8::try_from(at + 1).expect("a few"));
        world.map().jump_to(camera(0.0, aside, 2.0));
        world.t.pump();
        let expected: Vec<_> = whole.iter().map(|(mesh, _)| (*mesh, wanted)).collect();
        assert_eq!(strokes(&mut world), expected);
    }
    assert_eq!(world.server.requests().len(), asked);
}

/// A layer one sees through is one group over all tiles, so nothing in it shows twice.
#[test]
fn a_translucent_layer_is_one_group() {
    let faint = STREET.with_alpha(0x80);
    let mut world = world(server(), camera(0.0, 0.0, 2.0), move || style(faint));
    until_streets(&mut world, 8);
    let map_draws = map_draws(&mut world);
    let group = map_draws.iter().position(|it| *it == MapDraw::Group);
    let group = &map_draws[group.expect("a group")..];
    assert_eq!(group.len(), 6, "{group:#?}");
    assert_eq!(group[5], MapDraw::Ends);
    assert!((group[1..5].iter()).all(|it| matches!(it, MapDraw::Lines(.., STREET, _))));
}

/// Where a tile lacks, or its bytes are none, the one above lies under the others, and the ground of
/// each covers what of it is not to be seen.
#[test]
fn a_tile_above_lies_under_those_that_are_here() {
    let server = server();
    let broken = shapes()[..80].to_vec();
    server.respond(address((2, 1, 1)), ScriptedResponse::ok(broken));
    let mut world = world(server, camera(0.0, 0.0, 3.0), || style(STREET));
    until_streets(&mut world, 8);
    let map_draws = map_draws(&mut world);
    let grounds: Vec<_> = (map_draws.iter().enumerate())
        .filter_map(|(at, it)| match it {
            MapDraw::Ground(place, _) => Some((at, place.width().round())),
            _ => None,
        })
        .collect();
    // The world is one tile of level 0 here, four times as wide.
    assert_eq!(grounds, [(0, 2048.0), (4, 512.0), (5, 512.0), (6, 512.0)]);
}

/// The colours and the widths of the lines drawn, tile after tile.
fn lines(world: &mut World) -> Vec<(Color, f64)> {
    let line = |it| match it {
        MapDraw::Lines(_, width, color, _) => Some((color, width)),
        _ => None,
    };
    map_draws(world).into_iter().filter_map(line).collect()
}

/// A layer that begins between two zooms of one level of tiles is there from it on, and a dense display
/// has as many more pixels in a line.
///
/// Red-check: the list is not another where a layer comes or goes.
/// ```diff
/// src/sheet.rs
/// -            |lists: &Lists| lists.base == base && lists.there == there && !self.restyled.get();
/// +            |lists: &Lists| lists.base == base && !self.restyled.get();
/// ```
#[test]
fn a_layer_is_there_from_its_zoom_on() {
    let late = || {
        MapStyle::new(GROUND).layers([
            MapLayer::lines("streets", 3.0, EDGE),
            MapLayer::lines("streets", 2.0, STREET).from_zoom(2.6),
        ])
    };
    let dense = WindowSpec::new(VIEW, VIEW);
    let dense = dense.scale(DevicePixelRatio::try_new(2.0).expect("a ratio"));
    let mut world = world_in(dense, server(), camera(0.0, 0.0, 2.5), late);
    until_streets(&mut world, 4);
    world.until_quiet();
    let widths = |world: &mut World| -> Vec<_> {
        let lines = lines(world).into_iter();
        lines
            .map(|(color, width)| (color, (width * 1e3).round() / 1e3))
            .collect()
    };
    assert_eq!(widths(&mut world), [(EDGE, 6.0); 4]);
    world.map().jump_to(camera(0.0, 0.0, 2.7));
    world.t.pump();
    let both = [[(EDGE, 6.0); 4], [(STREET, 4.0); 4]].concat();
    assert_eq!(widths(&mut world), both);
    world.map().jump_to(camera(0.0, 0.0, 2.5));
    world.t.pump();
    assert_eq!(widths(&mut world), [(EDGE, 6.0); 4]);
}

/// A rule that was not there takes other shapes, which come.
#[test]
fn other_rules_draw_other_shapes() {
    let kind = Rc::new(Cell::new("secondary"));
    let of_streets = Rc::clone(&kind);
    let mut world = world(server(), camera(0.0, 0.0, 2.0), move || {
        MapStyle::new(GROUND).layers([
            MapLayer::areas("water", WATER),
            MapLayer::lines("streets", 2.0, STREET).only("kind", [of_streets.get()]),
        ])
    });
    world.until("the water is here", |world| {
        let water = |it: &MapDraw| matches!(it, MapDraw::Areas(..));
        map_draws(world).iter().filter(|it| water(it)).count() == 4
    });
    assert_eq!(lines(&mut world), []);
    kind.set("primary");
    world.map().jump_to(camera(0.0, 0.001, 2.0));
    until_streets(&mut world, 4);
}

/// The style of streets finds what the tiles of OpenStreetMap have, by the names of their schema.
#[test]
fn the_streets_of_openstreetmap_are_drawn() {
    let corner = |at: i32| vec![vec![[at, 0], [at + 200, 0], [at + 200, 200], [at, 200]]];
    let way = |at: i32| vec![vec![[0, at], [4096, at]]];
    let is = |kind| vec![("kind", Says::Text(kind))];
    let tunnel = vec![
        ("kind", Says::Text("motorway")),
        ("tunnel", Says::Flag(true)),
    ];
    let border = vec![("admin_level", Says::Number(2.0))];
    let disputed = [border.clone(), vec![("disputed", Says::Flag(true))]].concat();
    let state = vec![("admin_level", Says::Number(4.0))];
    // One street is driven as its line goes, the other against it: both say that they are of one way.
    let there = [is("residential"), vec![("oneway", Says::Flag(true))]].concat();
    let back = [there.clone(), vec![("oneway_reverse", Says::Flag(true))]].concat();
    let written = tile(&[
        ("ocean", 4096, vec![(Is::Area, vec![], corner(0))]),
        (
            "land",
            4096,
            vec![
                (Is::Area, is("forest"), corner(300)),
                (Is::Area, is("residential"), corner(600)),
                (Is::Area, is("beach"), corner(900)),
            ],
        ),
        (
            "water_polygons",
            4096,
            vec![(Is::Area, is("water"), corner(1200))],
        ),
        (
            "water_lines",
            4096,
            vec![(Is::Line, is("river"), way(1500))],
        ),
        ("buildings", 4096, vec![(Is::Area, vec![], corner(1800))]),
        (
            "boundaries",
            4096,
            vec![
                (Is::Line, border, way(100)),
                (Is::Line, disputed, way(120)),
                (Is::Line, state, way(140)),
            ],
        ),
        (
            "streets",
            4096,
            vec![
                (Is::Line, is("footway"), way(2000)),
                (Is::Line, is("residential"), way(2200)),
                (Is::Line, is("primary"), way(2400)),
                (Is::Line, is("motorway"), way(2600)),
                (Is::Line, tunnel, way(2800)),
                (Is::Line, is("rail"), way(3000)),
                (Is::Line, there, way(3200)),
                (Is::Line, back, way(3400)),
            ],
        ),
    ]);
    let server = ScriptedHttp::new();
    let middle = 1 << 13;
    for (x, y) in [(-1, -1), (0, -1), (-1, 0), (0, 0)].map(|(x, y)| (middle + x, middle + y)) {
        let address = format!("https://shapes.test/14/{x}/{y}.mvt");
        server.respond(address, ScriptedResponse::ok(written.clone()));
    }
    let palette = MapPalette::of(Color::WHITE, Color::BLACK);
    let window = WindowSpec::new(VIEW, VIEW);
    let mut world = World::in_window(server, camera(0.0, 0.0, 16.0), window, move |map, _| {
        let words = Attribution::new("© nobody");
        let style = MapStyle::streets(&palette);
        let address = "https://shapes.test/{z}/{x}/{y}.mvt";
        MapView::new(
            map,
            VectorSource::try_new(address, words, style).expect("a source"),
        )
    });
    world.until("the areas are here", |world| {
        let areas = |it: &MapDraw| matches!(it, MapDraw::Areas(..));
        map_draws(world).iter().filter(|it| areas(it)).count() == 6 * 4
    });
    let mut colors: Vec<_> = (map_draws(&mut world).into_iter())
        .filter_map(|it| match it {
            MapDraw::Areas(_, color) | MapDraw::Lines(_, _, color, _) => Some(color),
            _ => None,
        })
        .collect();
    colors.dedup();
    let p = palette;
    let [town, green, sand, water] = [p.town, p.green, p.sand, p.water];
    let tunnel = Color::lerp(p.ground, p.street_edge, 0.6);
    assert_eq!(
        colors,
        [
            town,
            green,
            sand,
            water,
            p.building,
            p.building_edge,
            p.path,
            tunnel,
            p.street_edge,
            p.road_edge,
            p.motorway_edge,
            p.street,
            p.road,
            p.motorway,
            p.rail,
            Color::lerp(p.street, p.words, 0.45),
            Color::lerp(p.ground, p.border, 0.6),
            p.border,
        ]
    );

    let commands = world.t.frame().shown_commands();
    let mut marks: Vec<_> = (commands.iter())
        .filter_map(|shown| match &shown.command.op {
            DrawOp::LineMesh { lines, .. } => {
                let lines = shown.command.payload(*lines);
                let [_, y] = first_point(&lines.mesh);
                Some(((y * 8.0).round(), lines.stroke.pattern?.mark()))
            }
            _ => None,
        })
        .collect();
    marks.dedup();
    let is_dash = |mark| matches!(mark, LineMark::Dash(_));
    assert!(
        matches!(
            marks[..],
            [
                (2000.0, path),
                (3200.0, LineMark::Arrow),
                (3400.0, LineMark::ArrowBack),
                (140.0, state),
                (120.0, disputed),
            ] if is_dash(path) && is_dash(state) && is_dash(disputed)
        ),
        "{marks:?}"
    );
}
