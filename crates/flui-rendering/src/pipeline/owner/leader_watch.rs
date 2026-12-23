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
//! caused. A [`LeaderWatch`] is that signal: the owner compares each live
//! watch against the scene version each painted frame is applied as and
//! queues only the watches whose value changed into the frame's post-frame
//! lane. A steady layout queues nothing and requests no frame.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::{Rc, Weak};

use flui_foundation::ListenerCallback;
use flui_foundation::geometry::{DevicePixelRatio, Matrix4, Point, Rect, Size};
use flui_foundation::{ChangeNotifier, Listenable, ListenerObserver};
use flui_layer::{LayerLink, SceneVersion};
use flui_scheduler::PostFrameHandle;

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
    geometry: Cell<Option<LeaderGeometry>>,
    /// Incremented each time the leader leaves the painted scene (`Some` to
    /// `None`), so listeners whose delivery was deferred past an offstage round
    /// trip still observe that the leader left and returned.
    absence_epoch: Cell<u64>,
    /// Whether a delivery waits in the post-frame lane. Cleared before the
    /// listeners run, so a change during them queues another delivery.
    queued: Cell<bool>,
    lane: PostFrameHandle,
    notifier: ChangeNotifier,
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
    entries: RefCell<Vec<Weak<WatchEntry>>>,
    /// Scratch buffer reused by [`Self::check`] so steady-state scene
    /// applications allocate nothing; drained before returning so no
    /// `Rc<WatchEntry>` is retained past the pass.
    scratch: RefCell<Vec<Rc<WatchEntry>>>,
    /// The last applied version, with the scale and the window size it was
    /// applied at.
    committed: RefCell<Option<(SceneVersion, DevicePixelRatio, Size<f64>)>>,
}

impl LeaderWatches {
    pub(crate) fn watch(&self, link: LayerLink, lane: PostFrameHandle) -> LeaderWatch {
        let entry =
            Rc::new(WatchEntry {
                link,
                geometry: Cell::new(self.committed.borrow().as_ref().and_then(
                    |(version, dpr, window)| leader_geometry(version, link, *dpr, *window),
                )),
                absence_epoch: Cell::new(0),
                queued: Cell::new(false),
                lane,
                notifier: ChangeNotifier::new(),
            });
        let mut entries = self.entries.borrow_mut();
        entries.retain(|entry| entry.strong_count() > 0);
        entries.push(Rc::downgrade(&entry));
        LeaderWatch(entry)
    }

    /// Reads the leaders of `version`, the scene a frame's paint was just
    /// applied as at `device_pixel_ratio` in a window of `window` logical
    /// pixels (the root's laid-out size), and queues a delivery for each live
    /// watch whose logical geometry changed by more than rounding
    /// ([`same_reading`]): a watch whose reading is the same keeps the value
    /// it holds. Runs no user code: listeners run in the post-frame lane.
    #[must_use = "the replaced version drops its annotations, user code"]
    pub(crate) fn check(
        &self,
        version: &SceneVersion,
        device_pixel_ratio: DevicePixelRatio,
        window: Size<f64>,
    ) -> Option<SceneVersion> {
        let mut live = self.scratch.borrow_mut();
        live.clear();
        {
            let mut entries = self.entries.borrow_mut();
            entries.retain(|entry| entry.strong_count() > 0);
            live.extend(entries.iter().filter_map(Weak::upgrade));
        }
        for entry in live.drain(..) {
            let geometry = leader_geometry(version, entry.link, device_pixel_ratio, window);
            let previous = entry.geometry.get();
            if same_reading(previous, geometry) {
                continue;
            }
            if previous.is_some() && geometry.is_none() {
                entry
                    .absence_epoch
                    .set(entry.absence_epoch.get().wrapping_add(1));
            }
            entry.geometry.set(geometry);
            if entry.queued.replace(true) {
                continue;
            }
            let delivered = Rc::downgrade(&entry);
            let scheduled = entry.lane.schedule(move |_| {
                if let Some(entry) = delivered.upgrade() {
                    entry.queued.set(false);
                    entry.notifier.notify_listeners();
                }
            });
            if let Err(error) = scheduled {
                entry.queued.set(false);
                tracing::warn!(
                    ?error,
                    link = entry.link.id(),
                    "LeaderWatch: the post-frame lane is closed; the change is not delivered",
                );
            }
        }
        // The version replaced goes back to the caller, which drops it once
        // no pipeline borrow is held: an annotation's `Drop` is user code.
        self.committed
            .replace(Some((version.clone(), device_pixel_ratio, window)))
            .map(|(previous, _, _)| previous)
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
) -> Option<LeaderGeometry> {
    let size = version.leader_size(link)?;
    let scale = device_pixel_ratio.get();
    let logical = |value: f64| value / scale;
    let placement = version.leader_placement(link);
    // Every watch is read each frame that paints, so the chain is walked once:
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
        let clip = match placement.clip {
            None => Some(window),
            Some(clip) => window.intersect(&Rect::from_ltrb(
                logical(clip.left()),
                logical(clip.top()),
                logical(clip.right()),
                logical(clip.bottom()),
            )),
        }
        .filter(|clip| clip.width() > 0.0 && clip.height() > 0.0)
        .unwrap_or(Rect::ZERO);
        Some((transform, clip))
    });
    Some(LeaderGeometry {
        size,
        origin: origin
            .map(|origin| Point::new(logical(origin.x), logical(origin.y)))
            .filter(|origin| origin.x.is_finite() && origin.y.is_finite()),
        transform: placed.map(|(transform, _)| transform),
        clip: placed.map_or(Rect::ZERO, |(_, clip)| clip),
    })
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
