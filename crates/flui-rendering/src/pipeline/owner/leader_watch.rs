//! Watches on a leader's laid-out geometry, delivered after the frame that
//! changed it.
//!
//! A follower's *position* tracks its leader at composite time. A follower
//! whose *build* depends on its leader (a selection handle sized to its end's
//! line, a menu that opens above or below its anchor) needs to hear when that
//! geometry changes (its size, or where it stands after a scroll), including
//! after a relayout no build caused. A
//! [`LeaderWatch`] is that signal: the owner compares each live watch against
//! the scene version each painted frame is applied as and queues only the watches whose
//! value changed into the frame's post-frame lane. A steady layout queues
//! nothing and requests no frame.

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
    /// finite.
    pub origin: Option<Point<f64>>,
    /// The map from the leader's local space into the window, in logical
    /// pixels: every placement, offset and transform on the leader's chain, a
    /// follower's resolved placement included. `None` when a transform on the
    /// chain is not finite or a follower on it resolves to nothing.
    pub transform: Option<Matrix4>,
    /// The part of the window, in logical pixels relative to the scene's
    /// root, that the clips on the leader's chain leave it: the window (the
    /// root's laid-out box) cut by each clip the scene paints the leader
    /// under, a clip under a rotation by the rect that covers it. It is the
    /// paint clip, which cuts pixels: a sibling painted over the leader, a
    /// pinned sliver header over a row included, does not narrow it, so it
    /// can be wider than the approximate paint clip
    /// `PipelineOwner::presented_placement` reports for the leader's node.
    /// `Rect::ZERO` when the clips leave nothing, and when
    /// [`Self::transform`] is `None`.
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
    /// while no leader publishes under the link.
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
    /// watch whose logical geometry changed. Runs no user code: listeners run
    /// in the post-frame lane.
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
            if previous == geometry {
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
fn leader_geometry(
    version: &SceneVersion,
    link: LayerLink,
    device_pixel_ratio: DevicePixelRatio,
    window: Size<f64>,
) -> Option<LeaderGeometry> {
    let size = version.leader_size(link)?;
    // The scene is in the surface's device pixels; the geometry a watch
    // compares and reports is logical, so a scale-factor change alone moves
    // nothing.
    let scale = device_pixel_ratio.get();
    let (transform, clip) = match version.leader_placement(link) {
        Some(placement) => {
            let window = Rect::from_origin_size(Point::ZERO, window);
            let clip = match placement.clip {
                None => Some(window),
                Some(clip) => window.intersect(&Rect::from_ltrb(
                    clip.left() / scale,
                    clip.top() / scale,
                    clip.right() / scale,
                    clip.bottom() / scale,
                )),
            };
            (
                Some(Matrix4::scaling(scale.recip(), scale.recip(), 1.0) * placement.transform),
                clip.unwrap_or(Rect::ZERO),
            )
        }
        None => (None, Rect::ZERO),
    };
    Some(LeaderGeometry {
        size,
        origin: version
            .leader_origin(link)
            .map(|origin| Point::new(origin.x / scale, origin.y / scale)),
        transform,
        clip,
    })
}
