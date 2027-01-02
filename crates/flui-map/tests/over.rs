//! What an application draws over the ground of a map.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_map::{
    ByZoom, GeoPoint, MapCamera, MapGeometry, MapGeometryError, MapShape, MapTap, MapView,
};
use flui_painting::DrawOp;
use flui_protocol::geometry::LogicalPoint;
use flui_sdk::geometry::Point;
use flui_sdk::painting::LineMesh;
use flui_sdk::painting::styling::Color;
use flui_testing::scenario::gesture::Pointer;
use flui_testing::scenario::{Gesture, HeldPointer, WindowSpec};

use crate::common::{VIEW, World, camera, point, server};

const BLUE: Color = Color::rgb(0x1A, 0x73, 0xE8);

/// One drawing of a shape, in points of the window.
#[derive(Debug, Clone, PartialEq)]
enum ShapeDraw {
    Tile,
    /// The points of the lines, how wide they are, and which mesh it is.
    Lines(Vec<Point<f64>>, f64, Color, usize),
    Area(Color),
    Group,
    Ends,
}

fn shape_draws(world: &mut World) -> Vec<ShapeDraw> {
    let commands = world.t.frame().shown_commands();
    (commands.iter())
        .filter_map(|shown| {
            let command = &shown.command;
            let transform = &command.transform;
            Some(match &command.op {
                DrawOp::ImageRegion { .. } => ShapeDraw::Tile,
                DrawOp::AreaMesh { color, .. } => ShapeDraw::Area(*color),
                DrawOp::LineMesh { lines, color } => {
                    let lines = command.payload(*lines);
                    let marks = [LineMesh::BREAK, LineMesh::RING_BREAK];
                    let points = (lines.mesh.points().iter())
                        .filter(|point| !marks.contains(point))
                        .map(|&[x, y]| {
                            let (x, y) = transform.transform_point(x.into(), y.into());
                            Point::new(x, y)
                        });
                    let scale = transform.m[0].hypot(transform.m[1]);
                    let width = lines.stroke.width.physical(scale);
                    ShapeDraw::Lines(points.collect(), width, *color, lines.mesh.address())
                }
                DrawOp::SaveLayer { .. } => ShapeDraw::Group,
                DrawOp::RestoreLayer => ShapeDraw::Ends,
                _ => return None,
            })
        })
        .collect()
}

/// The lines alone.
fn lines(world: &mut World) -> Vec<(Vec<Point<f64>>, f64, usize)> {
    (shape_draws(world).into_iter())
        .filter_map(|shape_draw| match shape_draw {
            ShapeDraw::Lines(points, width, _, mesh) => Some((points, width, mesh)),
            _ => None,
        })
        .collect()
}

/// The tiles are put on the pixels, and the shapes go with them.
#[track_caller]
fn are_at(points: &[Point<f64>], at: &[(f64, f64)]) {
    let is_near = |(is, at): (&Point<f64>, &(f64, f64))| {
        (is.x - at.0).abs() <= 0.5 && (is.y - at.1).abs() <= 0.5
    };
    assert_eq!(points.len(), at.len(), "{points:?}");
    assert!(points.iter().zip(at).all(is_near), "{points:?} {at:?}");
}

fn line(places: &[(f64, f64)]) -> MapGeometry {
    let places = places.iter().map(|&(north, east)| point(north, east));
    MapGeometry::line(places).expect("a line")
}

fn shows(at: MapCamera, shapes: impl Fn() -> Vec<MapShape> + 'static) -> World {
    let mut world = World::with(server(), at, move |view| view.shapes(shapes()));
    world.until_quiet();
    world
}

/// A route begins at its place at each zoom, is as wide as is said there, and is made once.
///
/// Red-check: a shape that keeps the picture it was painted for goes to another place with the tiles.
///
/// ```diff
/// src/shapes.rs
/// -        let is_other = self.picture_validity.replace(Some(picture_validity))
/// -            != Some(picture_validity)
/// -            && !self.is_empty();
/// +        let is_other = self.picture_validity.get().is_none() && self.picture_validity.replace(Some(picture_validity)) != Some(picture_validity);
/// ```
///
/// Red-check: a width in the numbers of another zoom.
///
/// ```diff
/// src/shapes.rs
/// -const OWN_ZOOM: f64 = 16.0;
/// +const OWN_ZOOM: f64 = 15.0;
/// ```
#[test]
fn a_route_lies_at_its_places_over_the_tiles() {
    let route = line(&[(0.0, 0.0), (0.0, 22.5)]);
    let shows = move |map: &_, source| {
        let width = ByZoom::new([(2.0, 6.0), (3.0, 10.0)]);
        MapView::new(map, source).shapes([MapShape::stroke(&route, width, BLUE)])
    };
    let (at, window) = (camera(0.0, 0.0, 2.0), WindowSpec::new(VIEW, VIEW));
    // Nobody builds the page again as the map comes to rest elsewhere.
    let mut world = World::in_a_page_that_does_not_look(server(), at, window, shows);
    world.until_quiet();
    let all = shape_draws(&mut world);
    assert!(matches!(all.last(), Some(ShapeDraw::Lines(..))), "{all:?}");
    assert!(all.contains(&ShapeDraw::Tile), "{all:?}");
    let before = lines(&mut world);
    are_at(&before[0].0, &[(256.0, 256.0), (320.0, 256.0)]);
    assert!((before[0].1 - 6.0).abs() < 1e-3, "{before:?}");

    world.map().jump_to(camera(0.0, 22.5, 3.0));
    world.until_quiet();
    let after = lines(&mut world);
    are_at(&after[0].0, &[(128.0, 256.0), (256.0, 256.0)]);
    assert!((after[0].1 - 10.0).abs() < 1e-3, "{after:?}");
    assert_eq!(after[0].2, before[0].2, "the same mesh");
}

/// A pan moves the shapes and paints none of them.
#[test]
fn a_pan_paints_no_shape() {
    let route = line(&[(0.0, 0.0), (0.0, 22.5)]);
    let mut world = shows(camera(0.0, 0.0, 2.0), move || {
        vec![MapShape::stroke(&route, 6.0, BLUE)]
    });
    let finger = HeldPointer::touch();
    let at = |x: f64| LogicalPoint::new(x, 300.0);
    finger.press(&mut world.t, at(300.0));
    finger.sweep(&mut world.t, &[at(290.0), at(270.0)]);
    let before = lines(&mut world)[0].0[0].x;
    let measured = world
        .t
        .measure(|t| finger.sweep(t, &[at(268.0), at(266.0)]));
    let after = lines(&mut world)[0].0[0].x;
    finger.release(&mut world.t);
    assert!((before - after - 4.0).abs() < 0.01, "{before} {after}");
    let report = measured.report().expect("a report");
    let (built, painted) = (report.build.elements_built, report.pipeline.nodes_painted);
    assert_eq!((built, painted), (0, 0), "{report:#?}");
}

/// Lines cross and dots lie over one another, and each place of what is seen through is coloured once. An
/// area is a group by itself.
///
/// Red-check: each line coloured by itself.
///
/// ```diff
/// src/shapes.rs
/// -            let is_seen_through = shape.width.is_some() && !shape.color.is_opaque();
/// +            let is_seen_through = false;
/// ```
#[test]
fn a_translucent_stroke_is_one_group() {
    let zone = MapGeometry::area([(0.0, 0.0), (0.0, 20.0), (20.0, 20.0)].map(|(n, e)| point(n, e)))
        .expect("an area");
    let glass = BLUE.with_alpha(0x40);
    let mut world = shows(camera(0.0, 0.0, 2.0), move || {
        vec![
            MapShape::fill(&zone, glass),
            MapShape::stroke(&zone, 4.0, glass),
            MapShape::stroke(&zone, 2.0, Color::TRANSPARENT),
        ]
    });
    let all = shape_draws(&mut world);
    let from = all
        .iter()
        .position(|it| *it != ShapeDraw::Tile)
        .expect("one");
    let [
        ShapeDraw::Group,
        ShapeDraw::Area(fill),
        ShapeDraw::Ends,
        ShapeDraw::Group,
        ShapeDraw::Lines(_, _, stroke, _),
        ShapeDraw::Ends,
    ] = &all[from..]
    else {
        panic!("{all:?}");
    };
    assert_eq!((*fill, *stroke), (BLUE, BLUE));
}

/// A route over the 180th meridian goes the short way, and is on each copy of the world that is in view.
///
/// Red-check: each place in the world it was written in.
///
/// ```diff
/// src/shapes.rs
/// -        let place = place.beside(last.unwrap_or(origin).x);
/// ```
#[test]
fn a_route_goes_over_the_180th_meridian() {
    let route = line(&[(0.0, 170.0), (0.0, -170.0)]);
    let mut world = shows(camera(0.0, 180.0, 2.0), move || {
        vec![MapShape::stroke(&route, 6.0, BLUE)]
    });
    let ten = 1024.0 / 36.0;
    let both = [(256.0 - ten, 256.0), (256.0 + ten, 256.0)];
    let is = lines(&mut world);
    assert_eq!(is.len(), 1, "{is:?}");
    are_at(&is[0].0, &both);
    // From the other side it is the next copy of it.
    world.map().jump_to(camera(0.0, -170.0, 2.0));
    world.until_quiet();
    are_at(&lines(&mut world)[0].0, &both.map(|(x, y)| (x - ten, y)));
    // The whole earth is as wide as the view, and has an end of the route on each side.
    world.map().jump_to(camera(0.0, 0.0, 1.0));
    world.until_quiet();
    let is = lines(&mut world);
    assert_eq!(is.len(), 2, "{is:?}");
    let half = ten / 2.0;
    are_at(&is[0].0, &[(-half, 256.0), (half, 256.0)]);
    are_at(&is[1].0, &[(512.0 - half, 256.0), (512.0 + half, 256.0)]);
}

/// Other colours for the same route draw the same mesh.
#[test]
fn another_colour_is_another_picture_of_the_same_mesh() {
    let route = line(&[(0.0, 0.0), (0.0, 22.5)]);
    let color = Rc::new(Cell::new(BLUE));
    let of_page = Rc::clone(&color);
    let mut world = shows(camera(0.0, 0.0, 2.0), move || {
        vec![MapShape::stroke(&route, 6.0, of_page.get())]
    });
    let before = lines(&mut world);
    color.set(Color::RED);
    // The page is built again as the map comes to rest elsewhere.
    world.map().jump_to(camera(0.0, 1.0, 2.0));
    world.until_quiet();
    let all = shape_draws(&mut world);
    let Some(ShapeDraw::Lines(_, _, Color::RED, mesh)) = all.last() else {
        panic!("{all:?}");
    };
    assert_eq!(*mesh, before[0].2);
}

/// A tap says what it is on: inside of an area and not of its hole, and the nearest dot of many.
///
/// Red-check: the breaks between lines counted as lines.
///
/// ```diff
/// src/shapes.rs
/// -            line += usize::from(is_mark(after));
/// +            line += 1;
/// ```
#[test]
fn a_tap_knows_what_it_is_on() {
    let heard: Rc<RefCell<Vec<MapTap>>> = Rc::default();
    let hears = Rc::clone(&heard);
    let mut world = World::with(server(), camera(0.0, 0.0, 2.0), move |view| {
        let hears = Rc::clone(&hears);
        view.on_tap(move |_, tap| hears.borrow_mut().push(tap))
    });
    world.until_quiet();
    let mut tap = |x: f64, y: f64| {
        let press = Pointer::touch(LogicalPoint::new(x, y)).down().up();
        world.t.perform(&Gesture::new().pointer(press).build());
        world.t.pump_for(std::time::Duration::from_secs(1));
        heard.borrow_mut().pop().expect("a tap")
    };
    let square = |by: f64| [(by, -by), (by, by), (-by, by), (-by, -by)].map(|(n, e)| point(n, e));
    let zone = MapGeometry::many_areas([[square(40.0), square(10.0)]]).expect("an area");
    // Ten degrees are 28 points.
    let (inside, hole, outside) = (tap(306.0, 256.0), tap(256.0, 256.0), tap(400.0, 256.0));
    assert!(inside.is_on(&zone, 0.0));
    assert!(!hole.is_on(&zone, 5.0));
    assert!(hole.is_on(&zone, 30.0), "near the border of the hole");
    assert!(!outside.is_on(&zone, 5.0));

    let lines = [
        vec![(0.0, -60.0), (0.0, -50.0), (0.0, -40.0)],
        vec![(0.0, 40.0), (20.0, 50.0)],
    ];
    let lines = lines.map(|line| line.into_iter().map(|(n, e)| point(n, e)));
    let lines = MapGeometry::many_lines(lines).expect("lines");
    assert_eq!(tap(256.0 - 130.0, 260.0).nearest_of(&lines, 8.0), Some(0));
    assert_eq!(tap(256.0 + 118.0, 254.0).nearest_of(&lines, 8.0), Some(1));
    assert_eq!(hole.nearest_of(&lines, 8.0), None);

    // The last of them are on the other side of the earth.
    let dots = (0..10).map(|dot| point(0.0, f64::from(dot) * 40.0));
    let dots = MapGeometry::dots(dots).expect("dots");
    assert_eq!(
        tap(256.0 + 40.0 / 360.0 * 1024.0, 250.0).nearest_of(&dots, 20.0),
        Some(1)
    );
    assert_eq!(
        tap(256.0 - 80.0 / 360.0 * 1024.0, 250.0).nearest_of(&dots, 20.0),
        Some(7)
    );
}

/// Many dots are one mesh, each as wide as it is said.
#[test]
fn dots_are_one_drawing() {
    let dots = MapGeometry::dots((0..1000).map(|dot| point(0.0, f64::from(dot) / 100.0)));
    let dots = dots.expect("dots");
    let mut world = shows(camera(0.0, 0.0, 2.0), move || {
        vec![MapShape::stroke(&dots, 9.0, BLUE)]
    });
    let is = lines(&mut world);
    // A dot is a line from its place to its place.
    assert_eq!((is.len(), is[0].0.len()), (1, 2000));
    assert!((is[0].1 - 9.0).abs() < 1e-3, "{}", is[0].1);
}

/// Red-check: a line of any length is gathered first.
///
/// ```diff
/// src/shapes.rs
/// -        let mut left = LineMesh::MAX_POINTS;
/// -        for line in lines {
/// +        let mut left = usize::MAX;
/// +        for line in lines.into_iter().take(1) {
/// ```
#[test]
fn an_endless_line_is_refused() {
    let endless = std::iter::repeat(point(1.0, 1.0));
    assert_eq!(
        MapGeometry::line(endless.clone().take(20_000_000)),
        Err(MapGeometryError::TooManyPoints)
    );
    assert_eq!(
        MapGeometry::area(endless),
        Err(MapGeometryError::TooManyPoints)
    );
    let none: [GeoPoint; 0] = [];
    let endless = std::iter::repeat(none);
    assert_eq!(
        MapGeometry::many_lines(endless.clone()),
        Err(MapGeometryError::TooManyPoints)
    );
    let endless = MapGeometry::many_areas([endless]);
    assert_eq!(endless, Err(MapGeometryError::TooManyPoints));
    // Nothing is a geometry too, and is not drawn.
    assert!(MapGeometry::line(none).is_ok() && MapGeometry::area(none).is_ok());
    let mut world = shows(camera(0.0, 0.0, 2.0), move || {
        let nothing = MapGeometry::dots(none).expect("nothing");
        vec![
            MapShape::fill(&nothing, BLUE),
            MapShape::stroke(&nothing, 2.0, BLUE),
        ]
    });
    assert!(
        shape_draws(&mut world)
            .iter()
            .all(|it| *it == ShapeDraw::Tile)
    );
}

/// What is wider than the world is there in each copy of it, for a tap as for the eye, and a hole is in the
/// copy its border is in.
///
/// Red-check: a hole beside the last place of its border.
///
/// ```diff
/// src/shapes.rs
/// -                    let x = f64::midpoint(west, east);
/// +                    let x = last.map_or(0.0, |last| last.x);
/// ```
///
/// Red-check: a tap in the world it was made in alone.
///
/// ```diff
/// src/shapes.rs
/// -        self.copies(place.x - within, place.x + within)
/// +        (0..=0)
/// ```
#[test]
fn a_tap_is_on_what_goes_round_the_world() {
    let heard: Rc<RefCell<Vec<MapTap>>> = Rc::default();
    let hears = Rc::clone(&heard);
    let mut world = World::with(server(), camera(30.0, -140.0, 2.0), move |view| {
        let hears = Rc::clone(&hears);
        view.on_tap(move |_, tap| hears.borrow_mut().push(tap))
    });
    let mut tap = |north: f64, east: f64| {
        world.map().jump_to(camera(north, east, 2.0));
        world.until_quiet();
        let press = Pointer::touch(LogicalPoint::new(256.0, 256.0)).down().up();
        world.t.perform(&Gesture::new().pointer(press).build());
        world.t.pump_for(std::time::Duration::from_secs(1));
        heard.borrow_mut().pop().expect("a tap")
    };
    let points = |line: Vec<(f64, f64)>| line.into_iter().map(|(n, e)| point(n, e));
    let lines = [
        vec![(50.0, 0.0), (50.0, 20.0)],
        vec![(30.0, -118.0), (30.0, -158.0)],
        vec![(50.0, 140.0), (50.0, -118.0)],
    ];
    let lines = MapGeometry::many_lines(lines.map(points)).expect("lines");
    assert_eq!(tap(30.0, -140.0).nearest_of(&lines, 5.0), Some(1));
    assert_eq!(tap(30.0, -140.0).nearest_of(&lines, f64::INFINITY), Some(1));
    assert_eq!(tap(50.0, 170.0).nearest_of(&lines, 5.0), Some(2));
    assert_eq!(tap(50.0, -150.0).nearest_of(&lines, 5.0), Some(2));

    let border = [
        (70.0, -179.0),
        (70.0, -60.0),
        (70.0, 60.0),
        (70.0, 179.0),
        (-70.0, 179.0),
        (-70.0, 60.0),
        (-70.0, -60.0),
        (-70.0, -179.0),
    ];
    let hole = [(30.0, 20.0), (30.0, 50.0), (60.0, 50.0), (60.0, 20.0)];
    let all_but = MapGeometry::many_areas([[points(border.into()), points(hole.into())]]);
    let all_but = all_but.expect("an area");
    assert!(!tap(45.0, 35.0).is_on(&all_but, 1.0));
    assert!(tap(45.0, 0.0).is_on(&all_but, 1.0));
    assert!(tap(0.0, -170.0).is_on(&all_but, 1.0));
}
