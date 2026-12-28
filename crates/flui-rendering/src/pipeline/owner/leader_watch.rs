//! Watches on a leader's geometry in the painted scene, delivered after the
//! frame that changed it.
//!
//! A follower's *position* tracks its leader at composite time. A follower
//! whose *build* depends on its leader (a selection handle sized to its end's
//! line, a menu that opens above or below its anchor), and an observer of how
//! much of its child the clips leave, need to hear when that geometry changes:
//! its size, where it stands (its origin and the map from its space into the
//! window, which a scroll or a transform above it moves), and the part of the
//! window the clips on its chain leave it, including after a relayout no build
//! caused. A [`LeaderWatch`] is that signal: in the scene version each painted
//! frame is applied as, the owner reads the live watches whose leader stands
//! under what the version changed, and queues only those whose value is another
//! into the frame's post-frame lane. A steady layout queues nothing and requests
//! no frame.

use std::cell::{Cell, RefCell};
use std::collections::hash_map::Entry;
use std::fmt;
use std::rc::{Rc, Weak};
use std::sync::Arc;

use flui_foundation::ListenerCallback;
use flui_foundation::geometry::{DevicePixelRatio, Matrix4, Point, Rect, Size};
use flui_foundation::panic::FirstPanic;
use flui_foundation::{ChangeNotifier, Listenable, ListenerObserver};
use flui_layer::{LayerLink, LeaderParts, SceneVersion, WatchedLeaders};
use flui_scheduler::PostFrameHandle;
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

/// A leader's geometry in a committed frame, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct LeaderGeometry {
    /// The leader's laid-out size: the extent its followers' anchors align
    /// within.
    pub size: Size<f64>,
    /// The leader's top-left corner in logical pixels relative to the scene's
    /// root, which a scroll or a transform above the leader moves while its
    /// size stays; `None` when a transform on its chain is singular or not
    /// finite, or its logical value is not finite.
    pub origin: Option<Point<f64>>,
    /// The map from the leader's local space into the window, in logical
    /// pixels: every placement, offset and transform on the leader's chain, a
    /// follower's resolved placement included. `None` when a transform on the
    /// chain is not finite, a follower on it resolves to nothing, a clip on
    /// it has no rect in the window (one that is not finite, or one a
    /// perspective puts partly at or behind the eye), or the map in logical
    /// pixels is not finite.
    pub transform: Option<Matrix4>,
    /// The part of the window, in logical pixels relative to the scene's
    /// root, that the clips on the leader's chain leave it: the window (the
    /// root's laid-out box) cut by each clip the scene paints the leader
    /// under, a clip under a rotation by the rect that covers it. It is the
    /// paint clip, which cuts pixels: a sibling painted over the leader, a
    /// pinned sliver header over a row included, does not narrow it, so it
    /// can be wider than the approximate paint clip
    /// `PipelineOwner::presented_placement` reports for the leader's node.
    /// Under a popup it is the popup's page cut by the clips below that alone, which may lie past
    /// the window.
    /// `Rect::ZERO` when the clips leave nothing, clips that only touch the
    /// window or each other included, and when [`Self::transform`] is
    /// `None`.
    pub clip: Rect<f64>,
}

/// A watch on the leader that publishes under one [`LayerLink`] in one
/// pipeline's frames ([`PipelineCell::watch_leader`]).
///
/// Its listeners run in the post-frame lane of the frame whose paint changed
/// [`Self::geometry`], outside every render-tree borrow. A listener that
/// rebuilds from the new value is seen one frame later: the change is known
/// only once paint has committed, and the rebuild it asks for runs in the
/// next frame, whose paint reports the same value and so queues nothing.
///
/// Clones share one watch; it ends when the last clone drops.
///
/// [`PipelineCell::watch_leader`]: super::PipelineCell::watch_leader
#[derive(Clone)]
pub struct LeaderWatch(Rc<WatchEntry>);

struct WatchEntry {
    link: LayerLink,
    /// Its place among the watches of its pipeline, in the order they were made.
    place: u64,
    geometry: Cell<Option<LeaderGeometry>>,
    /// The parts of the leader `geometry` was read of.
    parts: RefCell<Option<Arc<LeaderParts>>>,
    /// Incremented each time the leader leaves the painted scene (`Some` to
    /// `None`), so listeners whose delivery was deferred past an offstage round
    /// trip still observe that the leader left and returned.
    absence_epoch: Cell<u64>,
    /// Whether a delivery waits in the post-frame lane. Cleared before the
    /// listeners run, so a change during them queues another delivery.
    queued: Cell<bool>,
    lane: PostFrameHandle,
    notifier: ChangeNotifier,
    watches: Weak<LeaderWatches>,
}

impl LeaderWatch {
    /// The link this watch follows.
    #[must_use]
    pub fn link(&self) -> LayerLink {
        self.0.link
    }

    /// The leader's geometry in the last committed frame that painted; `None`
    /// while no leader publishes under the link. A frame whose reading is the
    /// one held to rounding (a stationary leader at a new scale factor) keeps
    /// the value held.
    #[must_use]
    pub fn geometry(&self) -> Option<LeaderGeometry> {
        self.0.geometry.get()
    }

    /// The ends and the boxes of the place in a text the leader stands over, in the leader's own
    /// space, in the frame [`Self::geometry`] is of; `None` where it stands over none.
    #[must_use]
    pub fn parts(&self) -> Option<Arc<LeaderParts>> {
        self.0.parts.borrow().clone()
    }

    /// How many times the leader has left the painted scene since this watch
    /// started. Listeners that deduplicate against their last report compare
    /// this alongside [`Self::geometry`] so an offstage round trip spanned by a
    /// deferred delivery is not coalesced away.
    #[must_use]
    pub fn absence_epoch(&self) -> u64 {
        self.0.absence_epoch.get()
    }
}

impl fmt::Debug for LeaderWatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LeaderWatch")
            .field("link", &self.0.link)
            .field("geometry", &self.0.geometry.get())
            .finish_non_exhaustive()
    }
}

impl Listenable for LeaderWatch {
    fn listen(&self, listener: ListenerCallback) -> flui_foundation::Subscription {
        self.0.notifier.listen(listener)
    }
    fn listen_with_recovery(&self, relay: ListenerObserver) -> flui_foundation::Subscription {
        self.0.notifier.listen_with_recovery(relay)
    }
}

/// The live watches of one pipeline, shared by its cell (which registers
/// them) and its owner (which checks them against each applied scene), with
/// the last applied version, so a watch made later starts from its leaders.
#[derive(Default)]
pub(crate) struct LeaderWatches {
    live: RefCell<LiveWatches>,
    /// The links of the watches that ended since the live ones were last
    /// touched: a watch ends wherever its last clone drops.
    ended: RefCell<Vec<LayerLink>>,
    /// The last applied version, with the scale and the window size it was
    /// applied at.
    committed: RefCell<Option<(SceneVersion, DevicePixelRatio, Size<f64>)>>,
    #[cfg(feature = "testing")]
    pub(crate) probes: crate::testing::LeaderWatchTotals,
}

#[derive(Default)]
struct LiveWatches {
    /// The watches of each link, which [`Self::leaders`] watches.
    of_link: FxHashMap<LayerLink, SmallVec<[Weak<WatchEntry>; 1]>>,
    leaders: WatchedLeaders,
    /// How many watches were ever made: the place of the next one among them.
    made: u64,
    /// The watches a check reads, empty between two and kept for its room.
    reading: Vec<Rc<WatchEntry>>,
}

impl LiveWatches {
    /// Lets go of the watches of `links` that ended, and of each leader left
    /// with none.
    fn let_go(&mut self, links: impl Iterator<Item = LayerLink>) {
        for link in links {
            let Entry::Occupied(mut entries) = self.of_link.entry(link) else {
                continue;
            };
            entries.get_mut().retain(|entry| entry.strong_count() > 0);
            if entries.get().is_empty() {
                entries.remove();
                self.leaders.unwatch(link);
            }
        }
    }
}

impl LeaderWatches {
    pub(crate) fn watch(self: &Rc<Self>, link: LayerLink, lane: PostFrameHandle) -> LeaderWatch {
        let (geometry, parts) = self
            .committed
            .borrow()
            .as_ref()
            .and_then(|(version, dpr, window)| leader_geometry(version, link, *dpr, *window))
            .unzip();
        let mut live = self.live.borrow_mut();
        live.let_go(self.ended.borrow_mut().drain(..));
        let place = live.made;
        live.made += 1;
        let entry = Rc::new(WatchEntry {
            link,
            place,
            geometry: Cell::new(geometry),
            parts: RefCell::new(parts.flatten()),
            absence_epoch: Cell::new(0),
            queued: Cell::new(false),
            lane,
            notifier: ChangeNotifier::new(),
            watches: Rc::downgrade(self),
        });
        live.leaders.watch(link);
        live.of_link
            .entry(link)
            .or_default()
            .push(Rc::downgrade(&entry));
        LeaderWatch(entry)
    }

    /// Reads the leaders `version` may draw elsewhere than the scene before
    /// it: the scene a frame's paint was just applied as, at
    /// `device_pixel_ratio` in a window of `window` logical pixels (the
    /// root's laid-out size), and every leader where one of those two changed.
    /// Each live watch whose logical geometry changed by more than rounding
    /// ([`same_reading`]) holds the new one and is owed a delivery; a watch
    /// whose reading is the same keeps the value it holds. Watches are read
    /// and owed in the order they were made.
    ///
    /// Runs no code the owner does not own, so the caller may hold the
    /// pipeline: that is left to [`AppliedScene::announce`].
    pub(crate) fn check(
        self: &Rc<Self>,
        version: &SceneVersion,
        device_pixel_ratio: DevicePixelRatio,
        window: Size<f64>,
    ) -> AppliedScene {
        let mut reading = {
            let held = self.committed.borrow();
            let mut live = self.live.borrow_mut();
            live.let_go(self.ended.borrow_mut().drain(..));
            let LiveWatches {
                of_link,
                leaders,
                reading,
                ..
            } = &mut *live;
            let moved = leaders.moved(held.as_ref().map(|(before, ..)| before), version);
            let surface = held.as_ref().map(|&(_, ratio, size)| (ratio, size));
            if surface == Some((device_pixel_ratio, window)) {
                for link in moved {
                    let watches = of_link.get(&link).into_iter().flatten();
                    reading.extend(watches.filter_map(Weak::upgrade));
                }
            } else {
                drop(moved);
                reading.extend(of_link.values().flatten().filter_map(Weak::upgrade));
            }
            std::mem::take(reading)
        };
        reading.sort_unstable_by_key(|entry| entry.place);
        reading.retain(|entry| {
            #[cfg(feature = "testing")]
            self.probes.leader_read();
            entry.take(leader_geometry(
                version,
                entry.link,
                device_pixel_ratio,
                window,
            ))
        });
        let replaced =
            self.committed
                .borrow_mut()
                .replace((version.clone(), device_pixel_ratio, window));
        AppliedScene {
            changed: reading,
            replaced: replaced.map(|(version, ..)| version),
            watches: Rc::clone(self),
        }
    }
}

/// What a version taken in by [`PipelineOwner::scene_applied`] leaves to do
/// that runs code the pipeline does not own: the watches of the leaders it
/// moved are to be told, and the version it replaced is to be dropped.
///
/// [`PipelineOwner::scene_applied`]: super::PipelineOwner::scene_applied
#[must_use = "a leader watch hears of the version once this is announced"]
pub struct AppliedScene {
    changed: Vec<Rc<WatchEntry>>,
    replaced: Option<SceneVersion>,
    watches: Rc<LeaderWatches>,
}

impl fmt::Debug for AppliedScene {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppliedScene")
            .field("changed", &self.changed.len())
            .finish_non_exhaustive()
    }
}

impl AppliedScene {
    /// Queues a delivery to each watch whose leader moved, in the post-frame
    /// lane it was made with, and drops the version replaced.
    ///
    /// Call it with no borrow of the pipeline held. The scheduler's hook for a
    /// scheduled frame, a `tracing` subscriber and the `Drop` of an annotation
    /// run here, and may ask the pipeline for a watch: the version is the one
    /// its watches start from by now.
    ///
    /// # Panics
    ///
    /// With the first panic of that code, once every watch has its delivery.
    pub fn announce(self) {
        let Self {
            mut changed,
            replaced,
            watches,
        } = self;
        let mut first = FirstPanic::new();
        for entry in changed.drain(..) {
            first.contain(|| entry.queue());
            // It may be the last clone of a watch let go of meanwhile, and drop
            // the listeners' captures.
            first.retire(entry);
        }
        // Back for its room, unless a frame applied meanwhile left its own.
        if let Ok(mut live) = watches.live.try_borrow_mut()
            && live.reading.capacity() < changed.capacity()
        {
            live.reading = changed;
        }
        first.retire(replaced);
        first.resume();
    }
}

impl WatchEntry {
    /// Holds `reading`, of a scene just applied, where it is
    /// another than the one held, and answers whether it was.
    fn take(&self, reading: Option<Reading>) -> bool {
        let (geometry, parts) = reading.unzip();
        let parts = parts.flatten();
        let previous = self.geometry.get();
        if same_reading(previous, geometry)
            && same_parts(self.parts.borrow().as_ref(), parts.as_ref())
        {
            return false;
        }
        if previous.is_some() && geometry.is_none() {
            self.absence_epoch
                .set(self.absence_epoch.get().wrapping_add(1));
        }
        self.geometry.set(geometry);
        self.parts.replace(parts);
        true
    }

    /// Queues a delivery to the listeners, unless one waits already.
    fn queue(self: &Rc<Self>) {
        if self.queued.replace(true) {
            return;
        }
        let delivered = Rc::downgrade(self);
        let scheduled = self.lane.schedule(move |_| {
            if let Some(entry) = delivered.upgrade() {
                entry.queued.set(false);
                entry.notifier.notify_listeners();
            }
        });
        if let Err(error) = scheduled {
            self.queued.set(false);
            tracing::warn!(
                ?error,
                link = self.link.id(),
                "LeaderWatch: the post-frame lane is closed; the change is not delivered",
            );
        }
    }
}

impl Drop for WatchEntry {
    fn drop(&mut self) {
        if let Some(watches) = self.watches.upgrade() {
            watches.ended.borrow_mut().push(self.link);
        }
    }
}

/// A leader's geometry, and the parts of the leader it was read of.
type Reading = (LeaderGeometry, Option<Arc<LeaderParts>>);

/// Whether `a` and `b` are the same ends and boxes: they are in the leader's own space, which no
/// scale factor changes, so equal is exact.
fn same_parts(a: Option<&Arc<LeaderParts>>, b: Option<&Arc<LeaderParts>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a == b,
        (None, None) => true,
        _ => false,
    }
}

/// The logical geometry `version` gives the leader publishing `link` at
/// `device_pixel_ratio` in a window of `window` logical pixels, `None`
/// without an attached one.
///
/// The scene is in the surface's device pixels. Every logical value is the
/// device value divided by the ratio, the transform's rows that give a
/// point's place included. An edge of the clip and the same edge of the
/// leader mapped through the transform still reach the surface along
/// different sums, so at a ratio that is not a power of two they can differ
/// by a unit in the last place: a reader that compares them allows for it,
/// as `VisibilityObserver` does when it moves an edge within rounding onto
/// its child's.
fn leader_geometry(
    version: &SceneVersion,
    link: LayerLink,
    device_pixel_ratio: DevicePixelRatio,
    window: Size<f64>,
) -> Option<Reading> {
    let leader = version.leader(link)?;
    let scale = device_pixel_ratio.get();
    let logical = |value: f64| value / scale;
    let placement = version.leader_placement(link);
    // Every leader under a scroll is read each frame of it, so the chain is walked once:
    // the origin is where the placement's map puts the leader's corner. A clip
    // with no rect on the surface refuses the placement and not the origin,
    // which is then read over the chain on its own.
    let origin = match &placement {
        Some(placement) => placement
            .transform
            .project_plane_point(0.0, 0.0)
            .map(|(x, y)| Point::new(x, y)),
        None => version.leader_origin(link),
    };
    let placed = placement.and_then(|placement| {
        let mut transform = placement.transform;
        for row in [0, 1] {
            for column in 0..4 {
                transform.m[column * 4 + row] = logical(transform.m[column * 4 + row]);
            }
        }
        if !transform.m.iter().all(|value| value.is_finite()) {
            return None;
        }
        let window = Rect::from_origin_size(Point::ZERO, window);
        let clip = placement.clip.map(|clip| {
            Rect::from_ltrb(
                logical(clip.left()),
                logical(clip.top()),
                logical(clip.right()),
                logical(clip.bottom()),
            )
        });
        let clip = match clip {
            // A popup's surface ends at its page, not at the window's edge.
            Some(clip) if placement.on_popup => Some(clip),
            Some(clip) => window.intersect(&clip),
            None => Some(window),
        }
        .filter(|clip| clip.width() > 0.0 && clip.height() > 0.0)
        .unwrap_or(Rect::ZERO);
        Some((transform, clip))
    });
    let geometry = LeaderGeometry {
        size: leader.size(),
        origin: origin
            .map(|origin| Point::new(logical(origin.x), logical(origin.y)))
            .filter(|origin| origin.x.is_finite() && origin.y.is_finite()),
        transform: placed.map(|(transform, _)| transform),
        clip: placed.map_or(Rect::ZERO, |(_, clip)| clip),
    };
    Some((geometry, leader.parts().cloned()))
}

/// Whether `a` and `b` are one reading of the leader: equal, or apart only by
/// what rounding leaves in a value read at another scale factor, at most a
/// billionth of the value's magnitude or of a logical pixel. A stationary
/// leader read at a new ratio is not a change.
fn same_reading(a: Option<LeaderGeometry>, b: Option<LeaderGeometry>) -> bool {
    let close =
        |x: f64, y: f64| x == y || (x - y).abs() <= ROUNDING * x.abs().max(y.abs()).max(1.0);
    let rects = |a: Rect<f64>, b: Rect<f64>| {
        close(a.left(), b.left())
            && close(a.top(), b.top())
            && close(a.right(), b.right())
            && close(a.bottom(), b.bottom())
    };
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            a.size == b.size
                && match (a.origin, b.origin) {
                    (None, None) => true,
                    (Some(a), Some(b)) => close(a.x, b.x) && close(a.y, b.y),
                    _ => false,
                }
                && match (a.transform, b.transform) {
                    (None, None) => true,
                    (Some(a), Some(b)) => a.m.iter().zip(b.m.iter()).all(|(x, y)| close(*x, *y)),
                    _ => false,
                }
                && rects(a.clip, b.clip)
        }
        _ => false,
    }
}

/// How far apart, relative to its magnitude or to one logical pixel, two
/// readings of a value may be and still be one reading: far above the few
/// units in the last place a division by another ratio moves it, far below
/// any pixel.
const ROUNDING: f64 = 1e-9;
