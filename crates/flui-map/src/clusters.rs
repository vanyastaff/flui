//! Places that stand too close, shown as one until the map is near enough to tell them apart.

use std::cell::Cell;
use std::fmt;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use flui_sdk::foundation::{Subscription, ValueKey};
use flui_sdk::geometry::Offset;
use flui_sdk::view::prelude::*;
use flui_sdk::view::{SignalWriteExt, WriterSource};
use flui_sdk::widgets::scene::SceneController;

use crate::camera::{WORLD_SIDE, Zoom};
use crate::geo::{GeoBounds, GeoPoint, World};
use crate::markers::{MapMarker, pins};
use crate::rules::Place;
use crate::sheet::{Look, Sheet};

/// From this level on nothing parts any more: what stands so near is one place to a person.
const DEEPEST: u8 = 20;

/// Places in groups, for every zoom.
///
/// It is made once, on any thread, and the state of a widget holds it: a hundred thousand places take up to
/// half a second, which belongs on a worker. [`MapView::clusters`](crate::MapView::clusters) stands a
/// widget over each group that is in view.
#[derive(Clone)]
pub struct MapClusters(Arc<Groups>);

struct Groups {
    /// How many places there are; the first nodes are these, in the order they were given.
    places: usize,
    nodes: Vec<Node>,
    /// The nodes each group is made of, by [`Node::parts`].
    parts: Vec<u32>,
    /// The nodes there are at each level, from the north to the south. Levels with the same ones share them.
    levels: Vec<Arc<[u32]>>,
}

struct Node {
    middle: World,
    /// The north west and the south east of its places.
    corners: [World; 2],
    places: u32,
    parts: Range<u32>,
}

impl fmt::Debug for MapClusters {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MapClusters")
            .field("places", &self.0.places)
            .finish_non_exhaustive()
    }
}

impl PartialEq for MapClusters {
    /// Whether they are the same ones, made once.
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl MapClusters {
    /// Groups `places` that would stand less than `apart` points from one another on the screen: what a
    /// widget over one takes, and a little more. Those that are as near at zoom 20 still, some metres, are one
    /// group at every zoom: a list of its [places](MapCluster::places) tells them apart.
    ///
    /// Places on both sides of the 180th meridian are in two groups.
    #[must_use]
    pub fn new(places: impl IntoIterator<Item = GeoPoint>, apart: f64) -> Self {
        let mut nodes: Vec<Node> = (places.into_iter())
            // The nodes are counted in `u32`, and there are less than two for each place.
            .take(1 << 30)
            .map(|place| Node {
                middle: World::from(place),
                corners: [World::from(place); 2],
                places: 1,
                parts: 0..0,
            })
            .collect();
        let places = nodes.len();
        let mut parts = Vec::new();
        let apart = if apart.is_finite() {
            apart.max(1.0)
        } else {
            1.0
        };
        let mut there: Vec<u32> = (0..places as u32).collect();
        let mut scratch = GroupScratch::with_capacity(places);
        let mut levels: Vec<Arc<[u32]>> = Vec::with_capacity(usize::from(DEEPEST) + 1);
        for level in (0..=DEEPEST).rev() {
            let before = nodes.len();
            let near = apart / (WORLD_SIDE * f64::from(level).exp2());
            scratch.group(near, &mut there, &mut nodes, &mut parts);
            let same = levels.last().filter(|_| nodes.len() == before).cloned();
            levels.push(same.unwrap_or_else(|| {
                let mut southwards = there.clone();
                southwards.sort_unstable_by(|a, b| {
                    let y = |node: &u32| nodes[*node as usize].middle.y;
                    y(a).total_cmp(&y(b)).then(a.cmp(b))
                });
                southwards.into()
            }));
        }
        levels.reverse();
        Self(Arc::new(Groups {
            places,
            nodes,
            parts,
            levels,
        }))
    }

    /// The groups at `level` whose middles are in `area`.
    fn at(&self, level: u8, area: &Area) -> Vec<MapCluster> {
        let there = &self.0.levels[usize::from(level)];
        let middle = |node: u32| self.0.nodes[node as usize].middle;
        let (north, south) = (area.middle.y - area.half.dy, area.middle.y + area.half.dy);
        let from = there.partition_point(|node| middle(*node).y < north);
        let to = there.partition_point(|node| middle(*node).y <= south);
        (there[from..to.max(from)].iter())
            .filter(|node| area.has(middle(**node)))
            .map(|node| MapCluster {
                of: self.clone(),
                node: *node as usize,
            })
            .collect()
    }
}

/// Reusable spatial grid and generation stamps across zoom levels of [`MapClusters::new`].
struct GroupScratch {
    squares: FxHashMap<(i64, i64), SmallVec<[u32; 4]>>,
    taken_stamp: Vec<u32>,
    stamp: u32,
    next: Vec<u32>,
}

impl GroupScratch {
    fn with_capacity(places: usize) -> Self {
        Self {
            squares: FxHashMap::with_capacity_and_hasher(places, rustc_hash::FxBuildHasher),
            taken_stamp: vec![0; places * 2],
            stamp: 0,
            next: Vec::with_capacity(places),
        }
    }

    /// Puts those of `there` that are less than `near` from one another into one group, updating
    /// `there` in place with the resulting nodes.
    fn group(
        &mut self,
        near: f64,
        there: &mut Vec<u32>,
        nodes: &mut Vec<Node>,
        parts: &mut Vec<u32>,
    ) {
        self.squares.clear();
        self.stamp += 1;
        let stamp = self.stamp;
        if self.taken_stamp.len() < nodes.len() {
            self.taken_stamp.resize(nodes.len(), 0);
        }
        let near_sq = near * near;
        let square = |at: World| ((at.x / near) as i64, (at.y / near) as i64);
        for &node in &*there {
            let at = square(nodes[node as usize].middle);
            self.squares.entry(at).or_default().push(node);
        }
        self.next.clear();
        for &node in &*there {
            if std::mem::replace(&mut self.taken_stamp[node as usize], stamp) == stamp {
                continue;
            }
            let middle = nodes[node as usize].middle;
            let (x, y) = square(middle);
            let begins = parts.len();
            parts.push(node);
            for cell in (y - 1..=y + 1).flat_map(|y| (x - 1..=x + 1).map(move |x| (x, y))) {
                // What is taken is let go of, so a crowd in one place is not walked by each of it.
                let Some(square) = self.squares.get_mut(&cell) else {
                    continue;
                };
                let taken_stamp = &mut self.taken_stamp;
                square.retain(|other| {
                    let at = nodes[*other as usize].middle;
                    let is_free = taken_stamp[*other as usize] != stamp;
                    let (dx, dy) = (at.x - middle.x, at.y - middle.y);
                    let is_near = dx.mul_add(dx, dy * dy) < near_sq;
                    if is_free && is_near {
                        taken_stamp[*other as usize] = stamp;
                        parts.push(*other);
                    }
                    is_free && !is_near
                });
            }
            if parts.len() - begins == 1 {
                parts.pop();
                self.next.push(node);
                continue;
            }
            let mut group = Node {
                middle: World { x: 0.0, y: 0.0 },
                corners: nodes[node as usize].corners,
                places: 0,
                parts: begins as u32..parts.len() as u32,
            };
            for &part in &parts[begins..] {
                let part = &nodes[part as usize];

                let [from, to] = &mut group.corners;
                (from.x, from.y) = (from.x.min(part.corners[0].x), from.y.min(part.corners[0].y));
                (to.x, to.y) = (to.x.max(part.corners[1].x), to.y.max(part.corners[1].y));
                group.places += part.places;
                group.middle.x += part.middle.x * f64::from(part.places);
                group.middle.y += part.middle.y * f64::from(part.places);
            }
            group.middle.x /= f64::from(group.places);
            group.middle.y /= f64::from(group.places);
            self.next.push(nodes.len() as u32);
            nodes.push(group);
        }
        std::mem::swap(there, &mut self.next);
    }
}

/// A group of places, or one that stands alone, as a map shows it.
#[derive(Debug, Clone)]
pub struct MapCluster {
    of: MapClusters,
    node: usize,
}

impl MapCluster {
    fn node(&self) -> &Node {
        &self.of.0.nodes[self.node]
    }

    /// The middle of its places.
    #[must_use]
    pub fn place(&self) -> GeoPoint {
        GeoPoint::from(self.node().middle)
    }

    /// How many places are in it.
    #[must_use]
    pub fn count(&self) -> usize {
        self.node().places as usize
    }

    /// Which place it is, by the order they were given in, where it is one alone.
    #[must_use]
    pub fn alone(&self) -> Option<usize> {
        (self.node < self.of.0.places).then_some(self.node)
    }

    /// Its places, by the order they were given in.
    #[must_use]
    pub fn places(&self) -> Vec<usize> {
        let mut places = Vec::with_capacity(self.count());
        let mut left = vec![self.node];
        while let Some(node) = left.pop() {
            if node < self.of.0.places {
                places.push(node);
            } else {
                let Range { start, end } = self.of.0.nodes[node].parts.clone();
                let parts = &self.of.0.parts[start as usize..end as usize];
                left.extend(parts.iter().map(|part| *part as usize));
            }
        }
        places.sort_unstable();
        places
    }

    /// What holds all of its places. [`Map::show`](crate::Map::show) brings the map as near to it as its source
    /// has zooms, where the group parts unless its places are nearly one.
    #[must_use]
    pub fn bounds(&self) -> GeoBounds {
        let [from, to] = self.node().corners.map(GeoPoint::from);
        let corner =
            |south: GeoPoint, east: GeoPoint| GeoPoint::try_new(south.latitude(), east.longitude());
        (corner(to, from).and_then(|south_west| GeoBounds::try_new(south_west, corner(from, to)?)))
            .expect("BUG: the south of a group is south of its north")
    }
}

/// Makes the widget of a group.
pub(crate) type BuildCluster = Rc<dyn Fn(&MapCluster) -> BoxedView>;

/// A part of the world, whose `x` may be in any copy of it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Area {
    middle: World,
    /// Half of how wide and how high it is.
    half: Offset<f64>,
}

impl Area {
    /// What is seen, and `more` times half of it on each side.
    fn seen(scene: &SceneController<Place>, look: Look, more: f64) -> (u8, Self) {
        let camera = look.rules.camera(scene.place());
        let view = look.rules.view;
        let across = camera.turned_to_world(Offset::new(view.width, 0.0));
        let along = camera.turned_to_world(Offset::new(0.0, view.height));
        let half = Offset::new(
            across.dx.abs() + along.dx.abs(),
            across.dy.abs() + along.dy.abs(),
        ) * (f64::midpoint(1.0, more) / camera.zoom().side());
        let area = Self {
            middle: camera.world_centre(),
            half,
        };
        (level_of(camera.zoom()), area)
    }

    fn has(&self, place: World) -> bool {
        let place = place.beside(self.middle.x);
        (place.x - self.middle.x).abs() <= self.half.dx
            && (place.y - self.middle.y).abs() <= self.half.dy
    }

    /// Whether all of `other` is in it.
    fn holds(&self, other: &Self) -> bool {
        let middle = other.middle.beside(self.middle.x);
        (middle.x - self.middle.x).abs() + other.half.dx <= self.half.dx
            && (middle.y - self.middle.y).abs() + other.half.dy <= self.half.dy
    }
}

fn level_of(zoom: Zoom) -> u8 {
    zoom.get().clamp(0.0, f64::from(DEEPEST)) as u8
}

/// The widgets of the groups in view. They are built anew where the map comes to another level or past those
/// there are.
#[derive(Clone, StatefulView)]
pub(crate) struct ClusterPins {
    pub(crate) clusters: MapClusters,
    pub(crate) build: BuildCluster,
    pub(crate) scene: SceneController<Place>,
    pub(crate) sheet: Option<Rc<Sheet>>,
    pub(crate) look: Look,
}

pub(crate) struct ClusterPinsState {
    /// Another number once others are to be built.
    round: Signal<u64>,
    writer: WriterSource,
    widget_build_key: Rc<WidgetBuildKey>,
    /// What it is told of, and by which map.
    follows: Option<(SceneController<Place>, Subscription)>,
}

/// What the widgets there are were built for.
struct WidgetBuildKey {
    look: Cell<Look>,
    /// The level, and what they cover.
    covers: Cell<Option<(u8, Area)>>,
}

impl StatefulView for ClusterPins {
    type State = ClusterPinsState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        ClusterPinsState {
            round: ctx.signal(0),
            writer: ctx.writer_source(),
            widget_build_key: Rc::new(WidgetBuildKey {
                look: Cell::new(self.look),
                covers: Cell::new(None),
            }),
            follows: None,
        }
    }
}

impl ClusterPinsState {
    fn follow(&mut self, scene: &SceneController<Place>) {
        let (round, writer, widget_build_key) = (
            self.round,
            self.writer.clone(),
            Rc::clone(&self.widget_build_key),
        );
        let at = scene.clone();
        let told = scene.animation().listen(Rc::new(move || {
            let (level, seen) = Area::seen(&at, widget_build_key.look.get(), 0.0);
            let is_covered = (widget_build_key.covers.get())
                .is_some_and(|(built, area)| built == level && area.holds(&seen));
            if !is_covered && widget_build_key.covers.get().is_some() {
                // One whose widget is off the tree takes nothing.
                let taken = writer.write(|ctx| round.update(ctx, |round| *round += 1));
                if taken.is_ok() {
                    // Once is enough until they are built.
                    widget_build_key.covers.set(None);
                }
            }
        }));
        self.follows = Some((scene.clone(), told));
    }
}

impl ViewState<ClusterPins> for ClusterPinsState {
    fn apply_view(&mut self, view: &ClusterPins, _ctx: &dyn BuildContext) {
        if !(self.follows.as_ref()).is_some_and(|(scene, _)| scene.ptr_eq(&view.scene)) {
            self.follow(&view.scene);
        }
    }

    fn build(&self, view: &ClusterPins, ctx: &dyn BuildContext) -> impl IntoView {
        let _ = self.round.get(ctx);
        let (level, area) = Area::seen(&view.scene, view.look, 1.0);
        self.widget_build_key.look.set(view.look);
        self.widget_build_key.covers.set(Some((level, area)));
        // A group is the same one where it stands in the same place for as many, also in clusters made anew
        // with a place more elsewhere. Two that agree in both are told apart by their order.
        let mut same: FxHashMap<([u64; 2], u32), u32> = FxHashMap::default();
        let markers: Vec<_> = (view.clusters.at(level, &area).iter())
            .map(|cluster| {
                let Node { middle, places, .. } = *cluster.node();
                let stands = ([middle.x.to_bits(), middle.y.to_bits()], places);
                let nth = same.entry(stands).or_default();
                *nth += 1;
                let key = ValueKey::new((stands, *nth));
                MapMarker::new(key, cluster.place(), (view.build)(cluster))
            })
            .collect();
        pins(&markers, view.scene.clone(), view.sheet.clone(), view.look)
    }
}
