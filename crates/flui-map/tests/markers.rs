//! Widgets that stand at places of a map.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use flui_map::{MapMarker, MapView};
use flui_protocol::geometry::LogicalPoint;
use flui_sdk::foundation::ValueKey;
use flui_sdk::painting::Alignment;
use flui_sdk::rendering::HitTestBehavior;
use flui_sdk::widgets::{Focus, GestureDetector, Semantics, SizedBox, Text};
use flui_testing::scenario::gesture::Pointer;
use flui_testing::scenario::{Gesture, HeldPointer, find};

use crate::common::{VIEW, World, camera, point, server};

/// The middle of the view.
const MIDDLE: f64 = 256.0;

fn at(x: f64, y: f64) -> LogicalPoint {
    LogicalPoint::new(x, y)
}

/// A pin of 80 by 40 points whose lower edge has the place in its middle.
fn pin(name: &'static str, latitude: f64, longitude: f64) -> MapMarker {
    let shows = SizedBox::new(80.0, 40.0).child(Text::new(name));
    MapMarker::new(ValueKey::new(name), point(latitude, longitude), shows)
        .anchor(Alignment::BOTTOM_CENTER)
}

/// The corner of what `name` is written on.
#[track_caller]
fn stands_at(world: &mut World, name: &str) -> (f64, f64) {
    let rect = world.t.rect(&find::text(name));
    (rect.x, rect.y)
}

/// A pin stands at its place at each zoom, and is as large at all of them.
///
/// Red-check: the anchor on the wrong side of the place.
///
/// ```diff
/// src/markers.rs
/// -            let corner = to_pixels(at - anchor.along_size(context.child_size(index)), ratio);
/// +            let corner = to_pixels(at + anchor.along_size(context.child_size(index)), ratio);
/// ```
#[test]
fn a_marker_stands_at_its_place_and_keeps_its_size() {
    let mut world = World::with(server(), camera(0.0, 0.0, 2.0), |view| {
        view.markers([pin("middle", 0.0, 0.0), pin("east", 0.0, 22.5)])
    });
    world.until_quiet();
    let (middle, east) = (
        stands_at(&mut world, "middle"),
        stands_at(&mut world, "east"),
    );
    assert_eq!(middle, (MIDDLE - 40.0, MIDDLE - 40.0));
    // A tile of level 2 is 90 degrees wide.
    assert_eq!(east.0 - middle.0, 64.0);
    world.map().jump_to(camera(0.0, 0.0, 3.0));
    world.until_quiet();
    let (middle, east) = (
        stands_at(&mut world, "middle"),
        stands_at(&mut world, "east"),
    );
    assert_eq!(middle, (MIDDLE - 40.0, MIDDLE - 40.0));
    assert_eq!(east.0 - middle.0, 128.0);
}

/// A pan builds no marker and lays none out.
///
/// Red-check: markers that hear of no move stay where they were.
///
/// ```diff
/// src/markers.rs
/// -        (!self.at.is_empty()).then(|| self.scene.listenable())
/// +        self.at.is_empty().then(|| self.scene.listenable())
/// ```
///
/// Red-check: a pin put on the nearest pixel by itself trembles over the picture.
///
/// ```diff
/// src/markers.rs
/// -            let at = camera.to_view(place, rules.view) + beside;
/// +            let at = camera.to_view(place, rules.view);
/// ```
#[test]
fn a_pan_moves_the_markers_with_the_map() {
    let mut world = World::with(server(), camera(10.0, 30.0, 2.0), |view| {
        view.markers([pin("shop", 10.0, 30.0)])
    });
    world.until_quiet();
    let over_its_tile = |world: &mut World| {
        let (left, top) = stands_at(world, "shop");
        let tile = world.tile_pictures()[0].place;
        (left - tile.left(), top - tile.top())
    };
    let before = over_its_tile(&mut world);
    let finger = HeldPointer::touch();
    finger.press(&mut world.t, at(300.0, 300.0));
    finger.sweep(&mut world.t, &[at(290.0, 300.0), at(270.0, 300.0)]);
    let measured = world.t.measure(|t| {
        finger.sweep(t, &[at(268.0, 300.0), at(266.0, 301.0), at(264.0, 302.0)]);
    });
    // By parts of a pixel the picture and the pin go on to the next one together.
    for step in 1..=10 {
        let by = f64::from(step) * 0.3;
        finger.sweep(&mut world.t, &[at(264.0 - by, 302.0 + by)]);
        assert_eq!(over_its_tile(&mut world), before, "{by}");
    }
    finger.release(&mut world.t);
    let report = measured.report().expect("a report");
    let (built, laid_out) = (report.build.elements_built, report.pipeline.nodes_laid_out);
    assert_eq!((built, laid_out), (0, 0), "{report:#?}");
}

/// A marker is in one copy of the world, the one nearest to the middle.
///
/// Red-check: the place in the copy of the world it was written in.
///
/// ```diff
/// src/markers.rs
/// -            let at = camera.to_view(place, rules.view) + beside;
/// +            let at = camera.to_view_as_is(place, rules.view) + beside;
/// ```
#[test]
fn a_marker_past_the_180th_meridian_is_beside_the_middle() {
    let mut world = World::with(server(), camera(0.0, 179.0, 3.0), |view| {
        view.markers([pin("fiji", 0.0, -179.0)])
    });
    world.until_quiet();
    let across = stands_at(&mut world, "fiji").0 + 40.0 - MIDDLE;
    // Two degrees of 2048 points, on the pixels of tiles that are on theirs.
    assert!((across - 2.0 / 360.0 * 2048.0).abs() <= 1.0, "{across}");
}

/// What is pressed on a marker is the marker's at once, though a second tap would zoom the map.
///
/// Red-check: markers under the tiles, which take every press.
///
/// ```diff
/// /crates/flui-widgets/src/scroll/scene_gestures/state.rs
/// -        let layers = Stack::new(layers).fit(StackFit::Passthrough);
/// +        layers.reverse();
/// +        let layers = Stack::new(layers).fit(StackFit::Passthrough);
/// ```
#[test]
fn a_press_on_a_marker_is_its_own() {
    let (shop, map) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    let (of_shop, of_map) = (Rc::clone(&shop), Rc::clone(&map));
    let mut world = World::with(server(), camera(0.0, 0.0, 2.0), move |view: MapView| {
        let (shop, map) = (Rc::clone(&of_shop), Rc::clone(&of_map));
        let button = Semantics::new().label("Shop").child(
            GestureDetector::new()
                .behavior(HitTestBehavior::Opaque)
                .on_tap(move |_| shop.set(shop.get() + 1))
                .child(SizedBox::new(40.0, 40.0)),
        );
        view.on_tap(move |_, _| map.set(map.get() + 1))
            .markers([MapMarker::new(ValueKey::new(1), point(0.0, 0.0), button)])
    });
    world.until_quiet();
    let tap = |x: f64| Gesture::new().pointer(Pointer::touch(at(x, 256.0)).down().up());
    world.t.perform(&tap(256.0).build());
    assert_eq!((shop.get(), map.get()), (1, 0), "told as the finger lifts");
    world.t.perform(&tap(100.0).build());
    world.t.pump_for(Duration::from_millis(500));
    assert_eq!((shop.get(), map.get()), (1, 1));
}

/// A drag that starts on a marker moves the map under it.
#[test]
fn a_drag_on_a_marker_moves_the_map() {
    let mut world = World::with(server(), camera(0.0, 0.0, 2.0), |view| {
        view.markers([pin("shop", 0.0, 0.0)])
    });
    world.until_quiet();
    let finger = HeldPointer::touch();
    finger.press(&mut world.t, at(256.0, 246.0));
    let on_the_way = [230.0, 210.0, 190.0, 160.0].map(|x| at(x, 246.0));
    let before = world.tile_pictures()[0].place.left();
    finger.sweep(&mut world.t, &on_the_way);
    assert_eq!(world.tile_pictures()[0].place.left(), before - 96.0);
    finger.release(&mut world.t);
}

/// The focus on a marker past the edge brings the map to it.
///
/// Red-check: a scene that does not pan to what takes the focus.
///
/// ```diff
/// /crates/flui-widgets/src/scroll/scene_gestures/reveal.rs
/// -        if away != Vec2::ZERO && core.input.get().pan_enabled {
/// +        if away == Vec2::ZERO && core.input.get().pan_enabled {
/// ```
#[test]
fn the_map_goes_to_the_marker_that_is_focused() {
    let mut world = World::with(server(), camera(0.0, 0.0, 3.0), |view| {
        view.markers([(1, 0.0), (2, 90.0)].map(|(key, longitude)| {
            let shows = Focus::new(SizedBox::new(40.0, 20.0).child(Text::new(key.to_string())));
            MapMarker::new(ValueKey::new(key), point(0.0, longitude), shows)
        }))
    });
    world.until_quiet();
    assert!(world.t.try_rect(&find::text("2")).is_err(), "out of sight");
    for _ in 0..4 {
        world.t.press_keys(&["Tab"]);
        if world.t.try_rect(&find::text("2")).is_ok() {
            break;
        }
    }
    world.until_quiet();
    let left = stands_at(&mut world, "2").0;
    assert!(left <= f64::from(VIEW) - 40.0, "{left}");
}
