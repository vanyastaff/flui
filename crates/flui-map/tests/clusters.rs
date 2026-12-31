//! Places that stand as one until the map is near enough.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_map::{GeoPoint, MapCluster, MapClusters, MapView};
use flui_protocol::geometry::LogicalPoint;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{SizedBox, Text};
use flui_testing::scenario::{HeldPointer, WindowSpec, find};

use crate::common::{VIEW, World, camera, point, server};

/// Two shops ten degrees apart, and one far from them.
fn shops() -> [GeoPoint; 3] {
    [(0.0, 0.0), (0.0, 10.0), (0.0, 80.0)].map(|(north, east)| point(north, east))
}

/// A map over `clusters`, each a plate with how many it is of and its first; and how often one was made.
fn shows(clusters: MapClusters) -> (World, Rc<Cell<usize>>) {
    let made = Rc::new(Cell::new(0));
    let makes = Rc::clone(&made);
    let window = WindowSpec::new(VIEW, VIEW);
    let at = camera(0.0, 0.0, 1.0);
    // The page is not built again where the map comes to rest: the groups follow it by themselves.
    let mut world =
        World::in_a_page_that_does_not_look(server(), at, window, move |map, source| {
            let makes = Rc::clone(&makes);
            MapView::new(map, source).clusters(&clusters, move |cluster| {
                makes.set(makes.get() + 1);
                let words = format!("{}:{:?}", cluster.count(), cluster.places());
                SizedBox::new(40.0, 20.0).child(Text::new(words))
            })
        });
    world.until_quiet();
    (world, made)
}

#[track_caller]
fn middle(world: &mut World, words: &str) -> f64 {
    world.t.rect(&find::text(words)).x + 20.0
}

/// Near places are one group in their middle, and part where there is room for both.
///
/// Red-check: groups of another level than that of the map.
///
/// ```diff
/// src/clusters.rs
/// -    zoom.get().clamp(0.0, f64::from(DEEPEST)) as u8
/// +    (zoom.get() + 2.0).clamp(0.0, f64::from(DEEPEST)) as u8
/// ```
///
/// Red-check: nobody follows the map.
///
/// ```diff
/// src/clusters.rs
/// -            self.follow(&view.scene);
/// ```
#[test]
fn near_places_are_one_until_the_map_is_near() {
    let (mut world, _) = shows(MapClusters::new(shops(), 40.0));
    // Ten degrees are 14 points at zoom 1, and 57 at zoom 3.
    let five = 512.0 / 72.0;
    assert!((middle(&mut world, "2:[0, 1]") - 256.0 - five).abs() <= 1.0);
    assert!((middle(&mut world, "1:[2]") - 256.0 - 16.0 * five).abs() <= 1.0);
    world.map().jump_to(camera(0.0, 0.0, 3.0));
    world.until_quiet();
    assert!((middle(&mut world, "1:[0]") - 256.0).abs() <= 1.0);
    assert!((middle(&mut world, "1:[1]") - 256.0 - 8.0 * five).abs() <= 1.0);
    assert!(world.t.try_rect(&find::text("1:[2]")).is_err());
}

/// A short pan builds nothing, and a long one what comes into view.
///
/// Red-check: groups for what is seen and no more.
///
/// ```diff
/// src/clusters.rs
/// -        let (level, area) = Area::seen(&view.scene, view.look, 1.0);
/// +        let (level, area) = Area::seen(&view.scene, view.look, 0.0);
/// ```
#[test]
fn a_short_pan_makes_no_group() {
    let (mut world, made) = shows(MapClusters::new(shops(), 40.0));
    world.map().jump_to(camera(0.0, 0.0, 3.0));
    world.until_quiet();
    let before = made.get();
    let finger = HeldPointer::touch();
    let at = |x: f64| LogicalPoint::new(x, 300.0);
    finger.press(&mut world.t, at(500.0));
    finger.sweep(&mut world.t, &[at(490.0), at(440.0), at(400.0)]);
    assert_eq!(made.get(), before);
    finger.sweep(&mut world.t, &[at(300.0), at(200.0), at(20.0)]);
    world.t.pump_for(Duration::from_millis(50));
    assert!(made.get() > before);
    // 80 degrees are 455 points, of which the finger has gone nearly all.
    let is = middle(&mut world, "1:[2]");
    assert!(is < 256.0, "{is}");
    finger.release(&mut world.t);
}

/// What holds a group shows it in parts, and those at one address stay one at every zoom.
#[test]
fn a_group_is_what_it_is_made_of() {
    let home = [point(50.0, 10.0); 3];
    let clusters = MapClusters::new(shops().into_iter().chain(home), 40.0);
    let bounds = Rc::new(Cell::new(None));
    let out = Rc::clone(&bounds);
    let mut world = World::with(server(), camera(0.0, 0.0, 1.0), move |view| {
        let out = Rc::clone(&out);
        view.clusters(&clusters, move |cluster| {
            if cluster.places() == [0, 1] {
                assert_eq!((cluster.count(), cluster.alone()), (2, None));
                out.set(Some(cluster.bounds()));
            }
            Text::new(format!("{:?} {:?}", cluster.places(), cluster.alone()))
        })
    });
    world.until_quiet();
    let bounds = bounds.get().expect("a group");
    let sides = [bounds.south_west(), bounds.north_east()].map(GeoPoint::longitude);
    assert!(
        sides[0].abs() < 1e-9 && (sides[1] - 10.0).abs() < 1e-9,
        "{sides:?}"
    );
    world.map().jump_to(camera(50.0, 10.0, 4.0));
    world.until_quiet();
    let _ = world.t.rect(&find::text("[3, 4, 5] None"));
    world.map().jump_to(camera(0.0, 0.0, 4.0));
    world.until_quiet();
    let _ = world.t.rect(&find::text("[0] Some(0)"));
}

/// Every place is in one group of a level, and the groups stand apart.
///
/// Red-check: groups as near as half of what was asked for.
///
/// ```diff
/// src/clusters.rs
/// -            let near = apart / (WORLD_SIDE * f64::from(level).exp2());
/// +            let near = apart / 2.0 / (WORLD_SIDE * f64::from(level).exp2());
/// ```
#[test]
fn a_crowd_is_in_groups_whole() {
    // Ten thousand places in a square of twenty degrees, thicker in the north.
    let places: Vec<_> = (0..10_000_u32)
        .map(|it| {
            let (x, y) = (it * 7919 % 10_007, it * 104_729 % 10_009);
            let (x, y) = (f64::from(x) / 1e4, f64::from(y) / 1e4);
            point(10.0 - 20.0 * x * x, 20.0 * y - 10.0)
        })
        .collect();
    let clusters = MapClusters::new(places, 50.0);
    let seen: Rc<RefCell<Vec<MapCluster>>> = Rc::default();
    let sees = Rc::clone(&seen);
    let mut world = World::with(server(), camera(0.0, 0.0, 0.0), move |view| {
        let sees = Rc::clone(&sees);
        view.clusters(&clusters, move |cluster| {
            sees.borrow_mut().push(cluster.clone());
            SizedBox::new(40.0, 40.0)
        })
    });
    let mut counts = Vec::new();
    for zoom in 0..=4_u8 {
        world.map().jump_to(camera(0.0, 0.0, f64::from(zoom)));
        world.until_quiet();
        // The page may be built once more for the same place, with the same groups.
        seen.borrow_mut().clear();
        world.map().jump_to(camera(0.0, 0.001, f64::from(zoom)));
        world.until_quiet();
        let groups = seen.borrow();
        let mut places: Vec<_> = groups.iter().flat_map(MapCluster::places).collect();
        places.sort_unstable();
        assert!(places.into_iter().eq(0..10_000), "zoom {zoom}");
        // A group stands in the middle of its places, so two may be a little nearer than what was asked for.
        let side = 256.0 * f64::from(1_u32 << zoom) / 360.0;
        for (at, one) in groups.iter().enumerate() {
            for other in &groups[..at] {
                let (one, other) = (one.place(), other.place());
                let (east, north) = (
                    one.longitude() - other.longitude(),
                    one.latitude() - other.latitude(),
                );
                let away = east.hypot(north) * side;
                assert!(away > 25.0, "zoom {zoom}: {away}");
            }
        }
        counts.push(groups.len());
    }
    assert!(counts.is_sorted() && counts[0] == 1, "{counts:?}");
    assert!(counts[4] > 12, "{counts:?}");
}

/// What a group keeps: its number among those made.
#[derive(Clone, StatefulView)]
struct Plate {
    words: String,
    made: Rc<Cell<usize>>,
}

struct PlateState(usize);

impl StatefulView for Plate {
    type State = PlateState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> PlateState {
        self.made.set(self.made.get() + 1);
        PlateState(self.made.get())
    }
}

impl ViewState<Plate> for PlateState {
    fn build(&self, view: &Plate, _ctx: &dyn BuildContext) -> impl IntoView {
        Text::new(format!("{} is {}", view.words, self.0))
    }
}

/// Clusters made anew with one place more leave the state of a group with that group.
///
/// Red-check: a group known by its number.
///
/// ```diff
/// src/clusters.rs
/// -                let key = ValueKey::new((stands, *nth));
/// +                let key = ValueKey::new(cluster.node);
/// ```
#[test]
fn a_group_keeps_its_state_as_a_place_comes() {
    let clusters = Rc::new(RefCell::new(MapClusters::new(shops(), 40.0)));
    let of_page = Rc::clone(&clusters);
    let made = Rc::new(Cell::new(0));
    let mut world = World::with(server(), camera(0.0, 0.0, 1.0), move |view| {
        let made = Rc::clone(&made);
        view.clusters(&of_page.borrow(), move |cluster| Plate {
            words: format!("{} at {:.0}", cluster.count(), cluster.place().longitude()),
            made: Rc::clone(&made),
        })
    });
    world.until_quiet();
    let numbers = |world: &mut World| {
        [1, 2].map(|number| {
            ["2 at 5", "1 at 80"].map(|group| {
                let words = format!("{group} is {number}");
                world.t.try_rect(&find::text(&*words)).is_ok()
            })
        })
    };
    let before = numbers(&mut world);
    assert_eq!(before.as_flattened().iter().filter(|it| **it).count(), 2);
    let more = std::iter::once(point(50.0, -80.0)).chain(shops());
    clusters.replace(MapClusters::new(more, 40.0));
    // The page is built again as the map comes to rest elsewhere.
    world.map().jump_to(camera(0.0, 1.0, 1.0));
    world.until_quiet();
    assert_eq!(numbers(&mut world), before);
    let _ = world.t.rect(&find::text("1 at -80 is 3"));
}
