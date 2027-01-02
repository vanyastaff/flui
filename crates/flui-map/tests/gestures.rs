//! How a map is moved, by a person and by the application.

use std::cell::RefCell;
use std::num::NonZeroU32;
use std::rc::Rc;
use std::time::Duration;

use flui_map::{Attribution, GeoBounds, MapCamera, MapView, TileSource};
use flui_platform::http::HttpUrl;
use flui_protocol::geometry::LogicalPoint;
use flui_sdk::animation::MotionOverride;
use flui_sdk::geometry::EdgeInsets;
use flui_testing::scenario::gesture::{Pointer, Trackpad};
use flui_testing::scenario::{Gesture, HeldPointer, Role, WindowSpec, find};

use crate::common::{VIEW, World, camera, point, server};

fn at(x: f64, y: f64) -> LogicalPoint {
    LogicalPoint::new(x, y)
}

#[track_caller]
fn is_near(is: MapCamera, to: MapCamera) {
    let near = |a: f64, b: f64| (a - b).abs() < 0.01;
    assert!(
        near(is.centre().latitude(), to.centre().latitude())
            && near(is.centre().longitude(), to.centre().longitude())
            && near(is.zoom().get(), to.zoom().get()),
        "{is:?} is not {to:?}"
    );
}

/// A pan among the same tiles moves a matrix: nothing is built, laid out or recorded.
#[test]
fn a_pan_moves_a_matrix_and_nothing_else() {
    let mut world = World::new(camera(10.0, 30.0, 2.0));
    world.until_quiet();
    let before = world.tile_pictures();
    let finger = HeldPointer::touch();
    finger.press(&mut world.t, at(300.0, 300.0));
    // The first moves say that it is a pan.
    finger.sweep(&mut world.t, &[at(290.0, 300.0), at(270.0, 300.0)]);
    let measured = world.t.measure(|t| {
        finger.sweep(t, &[at(268.0, 300.0), at(266.0, 301.0), at(264.0, 302.0)]);
    });
    let after = world.tile_pictures();
    assert_eq!(before.len(), after.len());
    assert!(after[0].place.left() < before[0].place.left() - 5.0);
    finger.release(&mut world.t);
    let report = measured.report().expect("a report");
    let (built, laid_out, painted) = (
        report.build.elements_built,
        report.pipeline.nodes_laid_out,
        report.pipeline.nodes_painted,
    );
    assert_eq!((built, laid_out, painted), (0, 0, 0), "{report:#?}");
}

#[test]
fn a_pinch_zooms_about_the_fingers() {
    let mut world = World::new(camera(0.0, 0.0, 2.0));
    world.until_quiet();
    let pinch = Trackpad::at(at(256.0, 256.0)).pinch_in(2.0, 8);
    world.t.perform(&Gesture::new().trackpad(pinch).build());
    world.until_quiet();
    is_near(world.rests_at(), camera(0.0, 0.0, 3.0));
    assert_eq!(world.tiles(), [(3, 3, 3), (3, 3, 4), (3, 4, 3), (3, 4, 4)]);
}

/// The way there ends exactly where it was told, with the tiles of that place, and what is told
/// to rest is told once.
#[test]
fn the_application_sends_the_map_somewhere() {
    let mut world = World::new(camera(0.0, 0.0, 2.0));
    world.until_quiet();
    let there = camera(40.0, 100.0, 4.0);
    world.map().go_to(there);
    world.t.pump_for(Duration::from_millis(100));
    is_near(world.rests_at(), camera(0.0, 0.0, 2.0));
    world.until_quiet();
    assert_eq!(world.rests_at(), there);
}

/// Red-check: a map that wants only what it shows now asks for what flies by.
///
/// ```diff
/// src/sheet.rs
///          cells_of(at_rest, rest, view, &mut lists.around);
/// -        lists.wishes.add(&lists.around);
/// ```
#[test]
fn on_the_way_the_tiles_of_its_end_are_asked_for_first() {
    let mut world = World::new(camera(0.0, 0.0, 3.0));
    world.until_quiet();
    let before = world.asked().len();
    world.map().go_to(camera(60.0, 120.0, 4.0));
    world.until("something is asked for", |world| {
        world.asked().len() > before
    });
    let first = world.asked()[before];
    // 60° N and 120° E is the corner of columns 13 and 12, rows 4 and 5.
    assert_eq!(first.0, 4, "{:?}", world.asked().split_off(before));
    assert!((12..=14).contains(&first.1), "{first:?}");
}

#[test]
fn a_press_ends_the_way() {
    let mut world = World::new(camera(0.0, 0.0, 2.0));
    world.until_quiet();
    world.map().go_to(camera(40.0, 100.0, 4.0));
    world.t.pump_for(Duration::from_millis(200));
    let press = Pointer::touch(at(256.0, 256.0))
        .down()
        .hold(Duration::from_millis(50))
        .up();
    world.t.perform(&Gesture::new().pointer(press).build());
    world.until_quiet();
    let stopped = world.rests_at().centre().longitude();
    assert!(stopped > 0.1 && stopped < 99.0, "{stopped}");
}

#[test]
fn who_asked_for_less_motion_is_there_at_once() {
    let mut world = World::new(camera(0.0, 0.0, 2.0));
    world.t.platform().set_motion(MotionOverride::Reduce);
    world.until_quiet();
    let there = camera(40.0, 100.0, 4.0);
    world.map().go_to(there);
    world.t.pump();
    world.t.pump();
    assert_eq!(world.rests_at(), there);
}

#[test]
fn bounds_are_shown_whole_between_their_insets() {
    let mut world = World::new(camera(0.0, 0.0, 2.0));
    let bounds = GeoBounds::try_new(point(-20.0, -40.0), point(20.0, 40.0)).expect("bounds");
    world.map().show(bounds, EdgeInsets::only_left(256.0));
    world.until_quiet();
    let shown = world.rests_at();
    // 80 degrees fill the half that is free: 256 points, so the world is 1152 wide.
    assert!((shown.zoom().get() - (1152.0_f64 / 256.0).log2()).abs() < 1e-6);
    // Its middle is a quarter of the view right of the middle: the map looks left of it.
    assert!((shown.centre().longitude() + 128.0 / 1152.0 * 360.0).abs() < 1e-6);
}

/// The two controls are what one finger, a keyboard and assistive technology zoom with.
#[test]
fn the_controls_zoom_the_map() {
    let mut world = World::new(camera(0.0, 0.0, 2.0));
    world.until_quiet();
    world.t.tap(&find::button("Zoom in"));
    world.until_quiet();
    let near = world.rests_at().zoom().get();
    assert!(near > 2.4, "{near}");
    world.t.tap(&find::button("Zoom out"));
    world.until_quiet();
    is_near(world.rests_at(), camera(0.0, 0.0, 2.0));
}

#[test]
fn a_tap_says_what_place_is_under_it() {
    let heard = Rc::new(RefCell::new(Vec::new()));
    let hears = Rc::clone(&heard);
    let mut world = World::with(server(), camera(0.0, 0.0, 2.0), move |view| {
        let hears = Rc::clone(&hears);
        view.on_tap(move |_, tap| hears.borrow_mut().push(tap))
    });
    world.until_quiet();
    let press = Pointer::touch(at(384.0, 256.0)).down().up();
    world.t.perform(&Gesture::new().pointer(press).build());
    world.t.pump_for(Duration::from_secs(1));
    let heard = heard.borrow();
    let [tap] = heard[..] else {
        panic!("one tap: {heard:?}");
    };
    assert!((tap.place.longitude() - 45.0).abs() < 1e-9, "{tap:?}");
    assert!(tap.place.latitude().abs() < 1e-9, "{tap:?}");
    is_near(world.rests_at(), camera(0.0, 0.0, 2.0));
}

/// They are read as they are written, beside the map and no part of its name.
#[test]
fn the_words_of_the_source_are_on_the_map() {
    let mut world = World::new(camera(0.0, 0.0, 2.0));
    let words = world.t.rect(&find::text("© nobody"));
    assert!(
        words.x + words.width > 480.0 && words.y + words.height > 480.0,
        "{words:?}"
    );
    let mut without = World::with(server(), camera(0.0, 0.0, 2.0), |view| {
        view.attribution_elsewhere()
    });
    assert!(without.t.try_read(&find::text("© nobody")).is_err());
}

#[test]
fn the_words_open_what_they_lead_to() {
    let opened = Rc::new(RefCell::new(Vec::new()));
    let hears = Rc::clone(&opened);
    let window = WindowSpec::new(VIEW, VIEW);
    let mut world = World::in_window(server(), camera(0.0, 0.0, 2.0), window, move |map, _| {
        let terms = HttpUrl::try_new("https://tiles.test/terms").expect("an address");
        let source = TileSource::try_new(
            "https://tiles.test/{z}/{x}/{y}.png",
            Attribution::new("© nobody").link(terms),
        );
        let hears = Rc::clone(&hears);
        MapView::new(map, source.expect("a source"))
            .on_link(move |_, link| hears.borrow_mut().push(link.as_str().to_owned()))
    });
    world.t.tap(&find::role(Role::Link));
    assert_eq!(*opened.borrow(), ["https://tiles.test/terms"]);
}

/// A phone that is turned, or a panel that opens over a part of the map, ends no way: the map
/// comes where it was sent.
///
/// Red-check: a run that ends with the rules it began under.
///
/// ```diff
/// /crates/flui-widgets/src/scroll/scene_gestures/state.rs
/// -        if !same_place || (changed && !goes_on) {
/// +        if !same_place || changed || goes_on {
/// ```
#[test]
fn a_map_that_gets_another_size_comes_where_it_was_sent() {
    let mut world = World::new(camera(0.0, 0.0, 2.0));
    world.until_quiet();
    let there = camera(40.0, 100.0, 4.0);
    world.map().go_to(there);
    world.t.pump_for(Duration::from_millis(200));
    world.t.resize(VIEW / 2, VIEW, NonZeroU32::MIN);
    world.t.pump_for(Duration::from_millis(100));
    let on_the_way = world.rests_at();
    assert_ne!(on_the_way, there, "no rest on the way");
    world.until_quiet();
    is_near(world.rests_at(), there);
}

/// Told to stop, it stays where it is, and says so.
#[test]
fn a_map_told_to_stop_stays() {
    let mut world = World::new(camera(0.0, 0.0, 2.0));
    world.until_quiet();
    world.map().go_to(camera(40.0, 100.0, 4.0));
    world.t.pump_for(Duration::from_millis(400));
    world.map().stop();
    world.until_quiet();
    let stays = world.rests_at().centre();
    assert!(
        stays.latitude() > 0.5 && stays.latitude() < 39.5,
        "{stays:?}"
    );
}
