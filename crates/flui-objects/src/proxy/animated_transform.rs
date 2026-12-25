//! `RenderAnimatedTransform` — a transform that follows an animation without
//! rebuilding the element tree.
//!
//! # One cached sample
//!
//! The node subscribes to its animation in `attach` and caches the last
//! finite value it read, with the motion read beside it (the *sample*), next
//! to the size it was last laid out at. The motion is `Moving` while the
//! animation's `is_animating()` answers true and `AtRest` otherwise, read
//! under the value's ticket (ADR-0425 §2). Paint, paint effects, hit-testing,
//! `apply_paint_transform` and the semantics geometry derived from it all
//! compute from that cache: no user `Animation::value()` or `is_animating()`
//! runs inside a paint or hit-test walk. The animation is read only in
//! `attach` and in the tick listener, whose notification a change of
//! `is_animating()` sends as a change of the value does.
//!
//! # Dirty-marking rule
//!
//! A tick classifies the matrix the new sample produces as *identity*,
//! *layered* (finite, invertible and not the identity) or *degenerate*
//! (singular — a scale of 0 — or non-finite). Crossing between classes
//! adds or removes the transform layer, so it marks paint; a tick that stays
//! layered marks only a composited-layer update, which patches the existing
//! `TransformLayer` in the enclosing repaint boundary's retained capture
//! instead of repainting the subtree. Every committed change of the value also
//! marks semantics, because the child's semantics bounds move with the matrix.
//! A change of the motion alone is a composited-layer update on a layered
//! sample, which restates the layer's motion, and marks nothing on any other.
//!
//! Unlike [`RenderTransform`](crate::RenderTransform) at rest, a pure translation is
//! reported as a layer whatever the motion: a node that moves every frame is cheaper to patch
//! than to repaint (the decision and its measurement are recorded in the
//! crate's `ARCHITECTURE.md`, `## Mapping decisions`). On the identity there
//! is no layer.
//!
//! # Failure keeps the cache
//!
//! A tick publishes its sample before admitting visual and semantics phases
//! together through [`LocalRenderInvalidationHandle::request_update`]. Accepted
//! marks survive a failing wake and remain deliverable without another tick.
//! Render samples stay on the UI owner (ADR-0175). The cache also tracks the
//! last acknowledged admission, so reentrant publication cannot acknowledge an
//! older sample as newer work. A non-finite animation value is
//! ignored (the last finite value stays) while the motion read with it is
//! taken, so a run that ends on such a value comes to rest; a finite sample whose matrix
//! overflows is degenerate: nothing is painted or hit, and coordinate
//! conversion falls back to the untransformed position rather than
//! publishing non-finite geometry.
//!
//! # A track
//!
//! The motion of the value can be stated whole with [`RenderAnimatedTransform::set_track`]
//! (ADR-0439 §2). The node keeps the track in the units of its value and draws it as a matrix
//! at the size and pixel ratio of its last layout: the layer carries the drawn track in place
//! of the cached sample, the raster side samples it at each of its ticks with no frame from
//! this tree, and the hit test reads it at the time it asks about. When the raster side reports
//! the track settled ([`RenderBox::track_settled`]) the node drops the drawn copy and paints
//! the sample, which the animation holds at the track's rest.
//!
//! # Ownership
//!
//! The node owns the [`ProxyAnimation`] it was built with; the owning widget
//! swaps the proxy's parent to retarget, so the node is never replaced. The
//! tick listener captures only the shared sample cache, the invalidation
//! handle and a `Weak` to the node's proxy handle: a strong capture would form
//! a proxy â†’ listener â†’ proxy cycle that outlives the tree.

use std::cell::Cell;
use std::f64::consts::TAU;
use std::rc::{Rc, Weak};
use std::sync::Arc;

use flui_animation::{Animation, ProxyAnimation};
use flui_foundation::TextDirection;
use flui_foundation::geometry::{Matrix4, Offset, Point, Size};
use flui_foundation::{Single, panic::FirstPanic};
use flui_layer::{MotionTrack, TrackTime, TransformTrack};
use flui_rendering::{
    RenderUpdateImpact,
    context::{BoxHitTestContext, BoxLayoutContext, PaintContext},
    parent_data::BoxParentData,
    pipeline::LocalRenderInvalidationHandle,
    traits::{Motion, PaintEffects, RenderBox},
};

use crate::TranslationFraction;
use crate::layout::{matrix_collapses, paint_transform};
use crate::subscription::RenderSubscription;

/// The motion a [`RenderAnimatedTransform`] follows.
///
/// A closed set: each variant names the animation that drives it and how
/// its value maps to a matrix. Scale and rotation pivot on the centre of the
/// node's laid-out size.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum TransformMotion {
    /// Translation by a fraction of the node's own size: `(dx·width,
    /// dy·height)` logical pixels. Under [`TextDirection::Rtl`] `dx` is
    /// mirrored, so a positive value moves toward the reading-direction start.
    Slide {
        /// The fractional offset.
        offset: ProxyAnimation<TranslationFraction>,
        /// The reading direction `dx` is interpreted against.
        text_direction: TextDirection,
    },
    /// Uniform scale about the centre; `1.0` is the natural size and `0.0`
    /// collapses the child (nothing painted, nothing hit).
    Scale {
        /// The scale factor.
        scale: ProxyAnimation<f64>,
    },
    /// Rotation about the centre, in turns (`1.0` = one full revolution,
    /// clockwise in the y-down canvas).
    Rotation {
        /// The rotation in turns.
        turns: ProxyAnimation<f64>,
    },
    /// Translation by an offset in logical pixels, whatever the node's size:
    /// content that follows a finger.
    Translate {
        /// The offset, in logical pixels.
        offset: ProxyAnimation<Offset<f64>>,
    },
}

/// The whole motion of an animated value in that value's units: of what a [`TransformMotion`]
/// follows, or of an alpha.
#[derive(Debug, Clone, Copy, PartialEq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "an animated value is one number or two"
)]
pub enum ValueTrack {
    /// Of a scale factor, a count of turns or an alpha.
    Scalar(MotionTrack),
    /// Of an offset, across and down.
    Pair(MotionTrack, MotionTrack),
}

impl ValueTrack {
    /// The value it comes to rest at, the second of a scalar zero.
    fn rest(&self) -> (f64, f64) {
        match self {
            Self::Scalar(track) => (track.rest(), 0.0),
            Self::Pair(first, second) => (first.rest(), second.rest()),
        }
    }
}

/// The motion's kind without its animation: what the matrix computation
/// needs, `Copy` so paint reads it without touching the proxy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Slide(TextDirection),
    Scale,
    Rotation,
    Translate,
}

/// Which side of the layer boundary a matrix sits on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    /// No transform: painted and hit without a layer.
    Identity,
    /// Finite, invertible, not the identity: painted through a
    /// `TransformLayer` that a tick patches in place.
    Layered,
    /// Singular or non-finite: nothing painted, nothing hit.
    Degenerate,
}

/// A sample tagged with the order its reading was taken in: the value and
/// the motion read under one ticket.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Versioned {
    generation: u64,
    value: (f64, f64),
    motion: Motion,
}

impl Versioned {
    /// Whether `other` carries the same value, bit for bit, and the same motion.
    fn same_sample(&self, other: &Self) -> bool {
        self.value.0.to_bits() == other.value.0.to_bits()
            && self.value.1.to_bits() == other.value.1.to_bits()
            && self.motion == other.motion
    }
}

/// Publishes a newer reading without letting reentry restore an older one.
/// No user code runs between the generation check and the whole-value store.
fn publish_newer(cell: &Cell<Versioned>, entry: Versioned) -> Option<u64> {
    let previous = cell.get();
    if entry.generation <= previous.generation {
        return None;
    }
    cell.set(entry);
    Some(previous.generation)
}

/// The published sample, the last delivered sample and the size they are
/// mapped against.
///
/// Reads and callbacks run on the UI owner. Each commit takes a
/// [`ticket`](Self::ticket) before calling the animation: a reentrant newer
/// reading supersedes the outgoing one. Published and delivered records stay
/// separate so a failed mark leaves delivery debt even after A -> B -> A.
#[derive(Debug)]
struct SampleCell {
    tickets: Cell<u64>,
    published: Cell<Versioned>,
    delivered: Cell<Versioned>,
    size: Cell<Size>,
}

impl SampleCell {
    fn new(sample: (f64, f64), motion: Motion) -> Self {
        let seed = Versioned {
            generation: 0,
            value: sample,
            motion,
        };
        Self {
            tickets: Cell::new(0),
            published: Cell::new(seed),
            delivered: Cell::new(seed),
            size: Cell::new(Size::ZERO),
        }
    }

    /// The generation for a reading about to be taken. Saturates: a cell
    /// that exhausted `u64` keeps its last sample rather than reissuing an
    /// older generation.
    fn ticket(&self) -> u64 {
        let next = self.tickets.get().saturating_add(1);
        self.tickets.set(next);
        next
    }

    /// The published value, never a mix of two writes.
    fn sample(&self) -> (f64, f64) {
        self.published.get().value
    }

    /// The published value and motion, from one read.
    fn reading(&self) -> Versioned {
        self.published.get()
    }

    fn size(&self) -> Size {
        self.size.get()
    }

    fn store_size(&self, size: Size) {
        self.size.set(size);
    }
}

/// The motion's matrix for `sample` over `size`.
fn matrix(kind: Kind, (first, second): (f64, f64), size: Size) -> Matrix4 {
    let centre = (size.width / 2.0, size.height / 2.0);
    let about_centre = |linear: Matrix4| {
        Matrix4::translation(centre.0, centre.1, 0.0)
            * linear
            * Matrix4::translation(-centre.0, -centre.1, 0.0)
    };
    match kind {
        Kind::Slide(direction) => {
            let dx = match direction {
                TextDirection::Rtl => -first,
                TextDirection::Ltr => first,
            };
            Matrix4::translation(dx * size.width, second * size.height, 0.0)
        }
        Kind::Scale => about_centre(Matrix4::scaling(first, first, 1.0)),
        // Reduced to one turn first: rotation is periodic, and a large finite
        // turn count would overflow the multiplication into a non-finite
        // (degenerate) matrix.
        Kind::Rotation => about_centre(Matrix4::rotation_z(first.rem_euclid(1.0) * TAU)),
        Kind::Translate => Matrix4::translation(first, second, 0.0),
    }
}

/// Whether every entry of `m` is finite. A degenerate matrix that passes is
/// singular (a scale of 0 maps the child to a point); one that fails
/// overflowed and must not be composed into coordinate conversion.
fn is_finite(m: &Matrix4) -> bool {
    m.m.iter().all(|entry| entry.is_finite())
}

/// Classifies `sample`'s matrix over `size`. Every motion is a 2D affine map,
/// so its entries are finite exactly when the determinant (the linear part)
/// and the image of the origin (the translation part) are.
fn classify(kind: Kind, sample: (f64, f64), size: Size) -> Class {
    classify_matrix(&matrix(kind, sample, size))
}

fn classify_matrix(m: &Matrix4) -> Class {
    let (ox, oy) = m.transform_point(0.0, 0.0);
    if matrix_collapses(m) || !ox.is_finite() || !oy.is_finite() {
        Class::Degenerate
    } else if m.is_identity() {
        Class::Identity
    } else {
        Class::Layered
    }
}

fn finite(sample: (f64, f64)) -> Option<(f64, f64)> {
    (sample.0.is_finite() && sample.1.is_finite()).then_some(sample)
}

fn fraction_sample(value: &TranslationFraction) -> (f64, f64) {
    (value.dx, value.dy)
}

fn scalar_sample(value: &f64) -> (f64, f64) {
    (*value, 0.0)
}

fn offset_sample(value: &Offset<f64>) -> (f64, f64) {
    (value.dx, value.dy)
}

/// One reading of `proxy`: its value through `read`, then whether a run or a
/// gesture holds it (ADR-0425 §2). A paused run is still a run, so it reads
/// `Moving`.
fn read_pair<T>(proxy: &ProxyAnimation<T>, read: fn(&T) -> (f64, f64)) -> ((f64, f64), Motion)
where
    T: Clone + std::fmt::Debug + 'static,
{
    let value = read(&proxy.value());
    (value, Motion::when(proxy.is_animating()))
}

/// The node's animation, held behind an `Rc` the node alone owns so the tick
/// listener can capture a `Weak` to it.
#[derive(Debug)]
enum Source {
    Fraction(Rc<ProxyAnimation<TranslationFraction>>),
    Scalar(Rc<ProxyAnimation<f64>>),
    Pixels(Rc<ProxyAnimation<Offset<f64>>>),
}

impl Source {
    /// The value, then the motion: one reading of the pair.
    fn read(&self) -> ((f64, f64), Motion) {
        match self {
            Self::Fraction(proxy) => read_pair(proxy, fraction_sample),
            Self::Scalar(proxy) => read_pair(proxy, scalar_sample),
            Self::Pixels(proxy) => read_pair(proxy, offset_sample),
        }
    }

    fn subscribe(
        &self,
        cell: &Rc<SampleCell>,
        kind: Kind,
        handle: &LocalRenderInvalidationHandle,
        failure: &mut FirstPanic,
    ) -> Option<RenderSubscription> {
        fn listen<T>(
            proxy: &Rc<ProxyAnimation<T>>,
            read: fn(&T) -> (f64, f64),
            cell: &Rc<SampleCell>,
            kind: Kind,
            handle: &LocalRenderInvalidationHandle,
            failure: &mut FirstPanic,
        ) -> Option<RenderSubscription>
        where
            T: Clone + std::fmt::Debug + 'static,
        {
            let weak: Weak<ProxyAnimation<T>> = Rc::downgrade(proxy);
            let cell = Rc::clone(cell);
            let handle = handle.clone();
            RenderSubscription::subscribe_callback(
                || Some(proxy.clone()),
                move || {
                    if let Some(proxy) = weak.upgrade() {
                        // The ticket precedes the read: see `SampleCell`.
                        let generation = cell.ticket();
                        let (value, motion) = read_pair(&proxy, read);
                        // Release the proxy before marking: the marks never call
                        // back into it, but nothing here needs it any longer.
                        drop(proxy);
                        commit(&cell, kind, generation, (value, motion), &handle);
                    }
                },
                failure,
            )
        }
        match self {
            Self::Fraction(proxy) => listen(proxy, fraction_sample, cell, kind, handle, failure),
            Self::Scalar(proxy) => listen(proxy, scalar_sample, cell, kind, handle, failure),
            Self::Pixels(proxy) => listen(proxy, offset_sample, cell, kind, handle, failure),
        }
    }
}

/// Applies a fresh animation reading, the value and the motion read under
/// `generation`: publishes it, then sends the marks the change from the last
/// *delivered* sample owes, and records it as delivered only once every mark
/// was sent. A reading whose `generation` is older than the published one is
/// discarded unmarked: the newer commit owns delivery. A non-finite value
/// keeps the published one and still takes the motion. Returns whether a
/// change was delivered.
fn commit(
    cell: &SampleCell,
    kind: Kind,
    generation: u64,
    (value, motion): ((f64, f64), Motion),
    handle: &LocalRenderInvalidationHandle,
) -> bool {
    let value = finite(value).unwrap_or_else(|| cell.sample());
    let entry = Versioned {
        generation,
        value,
        motion,
    };
    // Published first: a mark may run (or wake) the frame that reads it.
    let Some(replaced) = publish_newer(&cell.published, entry) else {
        return false;
    };
    let delivered = cell.delivered.get();
    let old = delivered.value;
    // A replaced publication newer than the delivery record is in flight (or
    // its marks failed): a frame may already show it, so equality with the
    // delivered sample proves nothing and the class it painted is unknown.
    let in_flight = replaced > delivered.generation;
    let value_changed =
        old.0.to_bits() != value.0.to_bits() || old.1.to_bits() != value.1.to_bits();
    let size = cell.size();
    let before = classify(kind, old, size);
    let after = classify(kind, value, size);
    let layer_impact = if in_flight || before != after {
        flui_rendering::RenderUpdateImpact::PAINT
    } else if after == Class::Layered && !delivered.same_sample(&entry) {
        // A new matrix, or the same matrix with a new motion: either lands
        // only on the layer.
        flui_rendering::RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
    } else {
        flui_rendering::RenderUpdateImpact::NONE
    };
    let impact = if in_flight || value_changed {
        layer_impact | flui_rendering::RenderUpdateImpact::SEMANTICS
    } else {
        layer_impact
    };
    if impact == flui_rendering::RenderUpdateImpact::NONE {
        // This generation owes no marks: an equal sample, or a motion that
        // changed where there is no layer to state it on. Record its
        // completed delivery so a later equal notification cannot mistake it
        // for outstanding work.
        let _ = publish_newer(&cell.delivered, entry);
        return false;
    }
    if let Err(error) = handle.request_update(impact) {
        tracing::warn!(
            %error,
            "RenderAnimatedTransform: the attachment ended before invalidation admission"
        );
        return false;
    }
    // Ordered like the published sample: an older commit finishing late
    // cannot replace a newer delivery record.
    let _ = publish_newer(&cell.delivered, entry);
    true
}

/// A render object whose child is transformed by an animation, updated per
/// tick without rebuilding the element tree.
///
/// Built from a [`TransformMotion`]; see the module docs for the dirty-marking
/// rule, why a pure translation gets a layer, and the failure contract. Layout
/// is the child's: the transform is paint-, hit-test- and semantics-only.
///
/// ```rust
/// use std::{rc::Rc, time::Duration};
/// use flui_animation::{Animation, AnimationController, ProxyAnimation};
/// use flui_objects::{RenderAnimatedTransform, TransformMotion};
///
/// let controller = AnimationController::builder(Duration::from_millis(300)).build();
/// let proxy = ProxyAnimation::new(Rc::new(controller) as Rc<dyn Animation<f64>>);
/// let _node = RenderAnimatedTransform::new(TransformMotion::Scale { scale: proxy });
/// ```
pub struct RenderAnimatedTransform {
    source: Source,
    kind: Kind,
    cell: Rc<SampleCell>,
    transform_hit_tests: bool,
    has_child: bool,
    listener_id: Option<RenderSubscription>,
    /// The track the value follows to the one the animation holds (ADR-0439 §2), as
    /// [`set_track`](Self::set_track) stated it; kept after it settles, so the same track
    /// stated again changes nothing.
    track: Option<ValueTrack>,
    /// `track` as a matrix at the size and pixel ratio of the last layout: what the
    /// node's layer carries and its hit test reads. `None` without a track, and once the
    /// raster side reported it settled ([`RenderBox::track_settled`]).
    drawn: Option<Arc<TransformTrack>>,
    /// The device pixel ratio of the last layout: a drawn track rests within half a device
    /// pixel.
    ratio: f64,
}

impl RenderAnimatedTransform {
    /// A node following `motion`. Reads the animation once to seed the cache
    /// (a non-finite first value seeds the motion's identity).
    #[must_use]
    pub fn new(motion: TransformMotion) -> Self {
        let (source, kind, identity) = match motion {
            TransformMotion::Slide {
                offset,
                text_direction,
            } => (
                Source::Fraction(Rc::new(offset)),
                Kind::Slide(text_direction),
                (0.0, 0.0),
            ),
            TransformMotion::Scale { scale } => {
                (Source::Scalar(Rc::new(scale)), Kind::Scale, (1.0, 0.0))
            }
            TransformMotion::Rotation { turns } => {
                (Source::Scalar(Rc::new(turns)), Kind::Rotation, (0.0, 0.0))
            }
            TransformMotion::Translate { offset } => {
                (Source::Pixels(Rc::new(offset)), Kind::Translate, (0.0, 0.0))
            }
        };
        let (value, motion) = source.read();
        let seed = finite(value).unwrap_or(identity);
        Self {
            source,
            kind,
            cell: Rc::new(SampleCell::new(seed, motion)),
            transform_hit_tests: true,
            has_child: false,
            listener_id: None,
            track: None,
            drawn: None,
            ratio: 1.0,
        }
    }

    /// Sets whether hit-testing follows the painted transform (default
    /// `true`). With `false` the child is hit where it was laid out.
    /// Hit-testing reads the flag live, so nothing is marked.
    pub fn set_transform_hit_tests(&mut self, value: bool) -> RenderUpdateImpact {
        self.transform_hit_tests = value;
        RenderUpdateImpact::NONE
    }

    /// Sets the reading direction a [`TransformMotion::Slide`] mirrors `dx`
    /// against. A change repaints and moves the subtree's semantics; other motions
    /// ignore it and report no impact.
    pub fn set_text_direction(&mut self, direction: TextDirection) -> RenderUpdateImpact {
        match self.kind {
            Kind::Slide(current) if current != direction => {
                self.kind = Kind::Slide(direction);
                if self.drawn.is_some() {
                    self.drawn = self.track_over(self.cell.size());
                }
                RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS
            }
            _ => RenderUpdateImpact::NONE,
        }
    }

    /// States the whole motion of the value, or takes it back with `None` (ADR-0439 §2): the
    /// node's layer carries it, the raster side samples it at each of its ticks with no frame
    /// from this tree, and the hit test reads it at the time it asks about. The track is in
    /// the units of the motion's value: fractions of the node's size for a
    /// [`TransformMotion::Slide`] (its `dx` mirrored under [`TextDirection::Rtl`]), logical
    /// pixels for a [`TransformMotion::Translate`], a factor or turns for the other two.
    ///
    /// The track takes the place of the animation's value until it settles: a widget that
    /// lowers a run to a track holds its animation at the run's target and states the track
    /// from the shown value to it. The same track stated again changes nothing, also after it
    /// settled. A track of another shape than the value (a [`ValueTrack::Pair`] for a scale)
    /// is refused with a warning, and the animation draws.
    pub fn set_track(&mut self, track: Option<ValueTrack>) -> RenderUpdateImpact {
        if self.track == track {
            return RenderUpdateImpact::NONE;
        }
        let before = self.owns_layer();
        self.track = track;
        self.drawn = self.track_over(self.cell.size());
        if before && self.owns_layer() {
            RenderUpdateImpact::COMPOSITED_LAYER_UPDATE | RenderUpdateImpact::SEMANTICS
        } else {
            RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS
        }
    }

    /// The track the node's layer carries, in its own space: `None` without a track, and
    /// once the raster side drew it settled.
    #[must_use]
    pub fn drawn_track(&self) -> Option<&TransformTrack> {
        self.drawn.as_deref()
    }

    /// The stated track over `size`, at rest once no corner of the node is half a device
    /// pixel from where it stops. A track that cannot be drawn (a size or a value that is not
    /// finite, a shape that is not the value's) leaves the animation to draw.
    fn track_over(&self, size: Size) -> Option<Arc<TransformTrack>> {
        let near = 0.5 / self.ratio;
        let translation = |x: MotionTrack, y: MotionTrack, (sx, sy): (f64, f64)| {
            let (x, y) = (x.try_scaled(sx, near)?, y.try_scaled(sy, near)?);
            Ok(TransformTrack::translation(x, y))
        };
        let centre = Point::new(size.width / 2.0, size.height / 2.0);
        // The corner is the farthest point of the node. What a child draws outside a small one
        // is taken to reach `OUTSIDE`: told by its own size, a spring over a node of a pixel
        // would be at rest half-way.
        const OUTSIDE: f64 = 50.0;
        let corner = centre.x.hypot(centre.y).max(OUTSIDE);
        let drawn = match (self.kind, *self.track.as_ref()?) {
            (Kind::Slide(direction), ValueTrack::Pair(x, y)) => {
                let across = match direction {
                    TextDirection::Rtl => -size.width,
                    TextDirection::Ltr => size.width,
                };
                translation(x, y, (across, size.height))
            }
            (Kind::Translate, ValueTrack::Pair(x, y)) => translation(x, y, (1.0, 1.0)),
            (Kind::Scale, ValueTrack::Scalar(factor)) => factor
                .try_scaled(1.0, near / corner)
                .map(|factor| TransformTrack::scale(factor, centre)),
            (Kind::Rotation, ValueTrack::Scalar(turns)) => turns
                .try_scaled(1.0, near / (TAU * corner))
                .map(|turns| TransformTrack::rotation(turns, centre)),
            (kind, track) => {
                tracing::warn!(
                    ?kind,
                    ?track,
                    "RenderAnimatedTransform: a track of another shape"
                );
                return None;
            }
        };
        match drawn {
            Ok(drawn) => Some(Arc::new(drawn)),
            Err(error) => {
                tracing::warn!(%error, "RenderAnimatedTransform: a track it cannot draw");
                None
            }
        }
    }

    /// Whether the node paints through a transform layer: a layered sample, or any sample
    /// with a drawn track, whose place changes with time alone.
    fn owns_layer(&self) -> bool {
        self.has_child
            && (self.drawn.is_some() || self.current(self.cell.size()).0 == Class::Layered)
    }

    /// The class and matrix of one read of the cached sample over `size`.
    /// Always taken together: a tick between two reads could pair a class
    /// approved for one sample with the (possibly overflowed) matrix of the
    /// next.
    fn current(&self, size: Size) -> (Class, Matrix4) {
        Self::class_and_matrix(self.kind, self.cell.sample(), size)
    }

    fn class_and_matrix(kind: Kind, sample: (f64, f64), size: Size) -> (Class, Matrix4) {
        let m = matrix(kind, sample, size);
        (classify_matrix(&m), m)
    }
}

impl std::fmt::Debug for RenderAnimatedTransform {
    // From the cache alone: formatting the proxy would run the animation's
    // own `value()`/`status()`, which this node reads only in `attach` and
    // the tick listener.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RenderAnimatedTransform")
            .field("kind", &self.kind)
            .field("sample", &self.cell.sample())
            .field("motion", &self.cell.reading().motion)
            .field("transform_hit_tests", &self.transform_hit_tests)
            .field("has_child", &self.has_child)
            .finish_non_exhaustive()
    }
}

impl flui_foundation::inspect::Inspect for RenderAnimatedTransform {
    fn kind(&self) -> &'static str {
        "RenderAnimatedTransform"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        let (first, second) = self.cell.sample();
        let motion = match self.kind {
            Kind::Slide(_) => "slide",
            Kind::Scale => "scale",
            Kind::Rotation => "rotation",
            Kind::Translate => "translate",
        };
        out.field("motion", motion);
        // `first` is the x offset, the scale or the rotation in turns; `second` is the y
        // offset and only the two-component motions have one.
        out.field("first", &first);
        if matches!(self.kind, Kind::Slide(_) | Kind::Translate) {
            out.field("second", &second);
        }
        if let Some(drawn) = &self.drawn {
            out.field("track_rest", &drawn.matrix_at(TrackTime::REST));
        }
        out.field("transform_hit_tests", &self.transform_hit_tests)
            .default(&true);
    }
}

impl RenderBox for RenderAnimatedTransform {
    type Arity = Single;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let constraints = *ctx.constraints();
        let size = if ctx.child_count() > 0 {
            self.has_child = true;
            ctx.layout_child(0, constraints)?
        } else {
            self.has_child = false;
            constraints.smallest()
        };
        self.cell.store_size(size);
        // A track still drawn follows the size and ratio it is drawn at; one the raster side
        // reported settled stays off the layer.
        self.ratio = ctx.device_pixel_ratio().get();
        if self.drawn.is_some() {
            self.drawn = self.track_over(size);
        }
        Ok(size)
    }

    flui_rendering::forward_single_child_box_queries!();

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>) -> bool {
        // Only the child decides, as for `RenderTransform`: a moved or scaled
        // child is hittable where it paints, outside this node's own box.
        if !self.has_child {
            return false;
        }
        //
        // The one sample this visit uses was read by `hit_test_transform`; the
        // walk mapped the position through that matrix's inverse, or refused
        // a degenerate one before this call. An untransformed hit, or an
        // identity sample, leaves the position as it was.
        self.has_child && ctx.hit_test_child(0, *ctx.position())
    }

    fn skip_paint(&self) -> bool {
        // A drawn track that rests at nothing still shows the child on its way there.
        self.drawn.is_none() && self.current(self.cell.size()).0 == Class::Degenerate
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Single>) {
        // The layered matrix is reported through `paint_effects`, which the
        // pipeline pushes before replaying this fragment; a bare splice here.
        if self.has_child {
            ctx.paint_child();
        }
    }

    fn paint_effects(&self, size: Size) -> PaintEffects {
        if !self.has_child {
            return PaintEffects::NONE;
        }
        if let Some(drawn) = &self.drawn {
            // The layer carries the track whatever the sample, one that rests at the identity
            // or at nothing included: its place changes with time alone, which no repaint of
            // this tree states.
            let mut effects = PaintEffects::NONE;
            effects.track = Some(Arc::clone(drawn));
            return effects;
        }
        // One read of the cached pair: the matrix and the motion it states
        // come from the same sample.
        let reading = self.cell.reading();
        match Self::class_and_matrix(self.kind, reading.value, size) {
            (Class::Layered, matrix) => {
                PaintEffects::NONE.with_transform(paint_transform(matrix, reading.motion))
            }
            (Class::Degenerate | Class::Identity, _) => PaintEffects::NONE,
        }
    }

    fn apply_paint_transform(
        &self,
        _child: usize,
        child_offset: Offset,
        size: Size,
        transform: &mut Matrix4,
    ) {
        // A singular matrix composes (the child maps to a point); an
        // overflowed one is left out, so coordinate conversion falls back to
        // the untransformed position instead of publishing NaN or infinity.
        // A coordinate query names no time: a drawn track is read at rest.
        let (class, matrix) = match &self.drawn {
            Some(drawn) => {
                let matrix = drawn.matrix_at(TrackTime::REST);
                (classify_matrix(&matrix), matrix)
            }
            None => self.current(size),
        };
        if class != Class::Identity && is_finite(&matrix) {
            *transform *= matrix;
        }
        *transform *= Matrix4::translation(child_offset.dx, child_offset.dy, 0.0);
    }

    fn hit_test_transform(&self, size: Size, at: TrackTime) -> Option<Matrix4> {
        // The visit's only read of the sample: the walk maps the position and
        // the entries through this one matrix, so a tick cannot pair one
        // sample on the entry with another for the child's position. An
        // untransformed hit gets no matrix, or the delivered position would
        // be mapped through a transform the hit did not use. A degenerate
        // matrix is reported so the walk refuses it: nothing is visible.
        if !self.transform_hit_tests {
            return None;
        }
        if let Some(drawn) = &self.drawn {
            // The track is read at the time the hit test asks about: where the raster side
            // draws the child at that tick (ADR-0439 §4).
            return Some(drawn.matrix_at(at));
        }
        match self.current(size) {
            (Class::Degenerate | Class::Layered, matrix) => Some(matrix),
            (Class::Identity, _) => None,
        }
    }

    fn track_settled(&mut self, at: TrackTime) -> RenderUpdateImpact {
        // The raster side drew the track at rest: the layer goes back to the sample, which the
        // animation holds at the track's rest. A track that rests away from the
        // sample stays drawn, or dropping it would move the child. The stated track stays, so
        // the widget restating it changes nothing.
        let settled = self
            .drawn
            .as_deref()
            .is_some_and(|drawn| drawn.is_settled(at));
        let rest = self.track.as_ref().map(ValueTrack::rest);
        if !settled || rest != Some(self.cell.sample()) {
            return RenderUpdateImpact::NONE;
        }
        let before = self.owns_layer();
        self.drawn = None;
        if before && self.owns_layer() {
            RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
        } else {
            RenderUpdateImpact::PAINT
        }
    }

    fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
        self.detach();
        let mut failure = FirstPanic::new();
        self.listener_id = self
            .source
            .subscribe(&self.cell, self.kind, &handle, &mut failure);
        failure.resume();
        // Catch up with a change made while nothing listened (a reattach).
        // Its ticket is taken before the read like a listener's, so a
        // listener delivery that read later wins over this reading.
        let generation = self.cell.ticket();
        commit(
            &self.cell,
            self.kind,
            generation,
            self.source.read(),
            &handle,
        );
    }

    fn detach(&mut self) {
        if let Some(subscription) = self.listener_id.take() {
            let mut failure = FirstPanic::new();
            subscription.close(&mut failure);
            failure.resume();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flui_animation::AnimationController;
    use flui_foundation::Listenable;
    use flui_rendering::pipeline::PipelineOwner;
    use flui_rendering::protocol::BoxProtocol;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    /// An owner with one scale node, the handle bound to it, and the owner's
    /// visual-update wake set to `wake` (it fires inside every mark send).
    fn owner_with_handle(
        wake: impl Fn() + Send + Sync + 'static,
    ) -> (PipelineOwner, LocalRenderInvalidationHandle) {
        let controller = AnimationController::builder(Duration::from_millis(100)).build();
        controller.set_value(1.0).expect("no build is running");
        let proxy =
            ProxyAnimation::new(std::rc::Rc::new(controller) as std::rc::Rc<dyn Animation<f64>>);
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        owner.set_on_need_visual_update(wake);
        let anchor = owner.insert(
            Box::new(RenderAnimatedTransform::new(TransformMotion::Scale {
                scale: proxy,
            })) as Box<dyn flui_rendering::traits::RenderObject<BoxProtocol>>,
        );
        let handle = owner
            .local_render_invalidation_handle(anchor)
            .expect("just-inserted id must be live");
        (owner, handle)
    }

    fn at_rest(value: (f64, f64)) -> ((f64, f64), Motion) {
        (value, Motion::AtRest)
    }

    fn scale_cell() -> SampleCell {
        let cell = SampleCell::new((1.0, 0.0), Motion::AtRest);
        cell.store_size(Size::new(40.0, 40.0));
        cell
    }

    // A failure path the public surface cannot reach: the mark send fails
    // (the pipeline owner is gone). The delivery debt must survive it, so the
    // next tick re-sends the marks even when it carries the same value.
    #[test]
    fn failed_mark_retries() {
        let (owner, dead) = owner_with_handle(|| {});
        drop(owner);
        let cell = scale_cell();
        assert!(
            !commit(
                &cell,
                Kind::Scale,
                cell.ticket(),
                at_rest((0.5, 0.0)),
                &dead
            ),
            "a failed send must report the change undelivered"
        );
        let (_owner, live) = owner_with_handle(|| {});
        assert!(
            commit(
                &cell,
                Kind::Scale,
                cell.ticket(),
                at_rest((0.5, 0.0)),
                &live
            ),
            "the next tick with the same value must retry the owed marks"
        );
    }

    // A user read or invalidation hook can reenter. The newer ticket stays
    // published and delivered even if the outgoing call returns last.
    #[test]
    fn newer_generation_wins_in_either_commit_order() {
        let (_owner, handle) = owner_with_handle(|| {});
        for older_finishes_last in [false, true] {
            let cell = scale_cell();
            let older = cell.ticket();
            let newer = cell.ticket();
            let commits = [(older, (0.5, 0.0)), (newer, (0.25, 0.0))];
            let order: Vec<_> = if older_finishes_last {
                commits.iter().rev().collect()
            } else {
                commits.iter().collect()
            };
            for &&(generation, value) in &order {
                commit(&cell, Kind::Scale, generation, at_rest(value), &handle);
            }
            assert_eq!(
                cell.sample(),
                (0.25, 0.0),
                "older finishes last = {older_finishes_last}: the newer reading must stay published"
            );
            assert_eq!(
                cell.delivered.get(),
                Versioned {
                    generation: newer,
                    value: (0.25, 0.0),
                    motion: Motion::AtRest,
                },
                "older finishes last = {older_finishes_last}: delivery must record the newer commit"
            );
        }

        let cell = scale_cell();
        cell.tickets.set(u64::MAX - 1);
        assert!(commit(
            &cell,
            Kind::Scale,
            cell.ticket(),
            at_rest((0.5, 0.0)),
            &handle
        ));
        for value in [(0.25, 0.0), (1.0, 0.0)] {
            assert!(
                !commit(&cell, Kind::Scale, cell.ticket(), at_rest(value), &handle),
                "exhaustion must permanently refuse newer readings"
            );
            assert_eq!(cell.sample(), (0.5, 0.0));
            assert_eq!(cell.delivered.get().value, (0.5, 0.0));
        }
    }

    // A (delivered) -> B -> A: B's commit published and marked, then stalled
    // before recording delivery; the frame it woke may already show B. The
    // final A equals the stale delivery record yet must still mark, and B's
    // late record must not replace A's.
    #[test]
    fn restoring_a_delivered_value_while_a_newer_one_is_in_flight_still_marks() {
        let (_owner, handle) = owner_with_handle(|| {});
        let cell = scale_cell();
        let a = (0.5, 0.0);
        let b = (0.25, 0.0);
        assert!(commit(
            &cell,
            Kind::Scale,
            cell.ticket(),
            at_rest(a),
            &handle
        ));
        let stalled = Versioned {
            generation: cell.ticket(),
            value: b,
            motion: Motion::AtRest,
        };
        assert!(publish_newer(&cell.published, stalled).is_some());
        assert!(
            commit(&cell, Kind::Scale, cell.ticket(), at_rest(a), &handle),
            "the restored value owes marks while B's delivery is in flight"
        );
        assert!(publish_newer(&cell.delivered, stalled).is_none());
        assert_eq!(cell.delivered.get().value, a);
    }

    fn rotation_node(turns: f64) -> RenderAnimatedTransform {
        let controller = AnimationController::builder(Duration::from_millis(1))
            .unbounded()
            .build();
        controller.set_value(turns).expect("no build is running");
        RenderAnimatedTransform::new(TransformMotion::Rotation {
            turns: ProxyAnimation::new(
                std::rc::Rc::new(controller) as std::rc::Rc<dyn Animation<f64>>
            ),
        })
    }

    // Rotation is periodic: a huge finite turn count is a whole number of
    // turns, so the child stays visible and untransformed rather than the
    // TAU multiplication overflowing into a degenerate matrix.
    #[test]
    fn huge_finite_turns_stay_visible() {
        let node = rotation_node(f64::MAX);
        let size = Size::new(40.0, 40.0);
        node.cell.store_size(size);
        let (class, m) = node.current(size);
        assert_ne!(class, Class::Degenerate, "{m:?}");
        assert!(is_finite(&m));
    }

    #[derive(Debug)]
    struct Probe(Arc<AtomicBool>, flui_foundation::ChangeNotifier);

    impl Listenable for Probe {
        fn listen(
            &self,
            listener: flui_foundation::ListenerCallback,
        ) -> flui_foundation::Subscription {
            self.1.listen(listener)
        }
        fn listen_with_recovery(
            &self,
            relay: flui_foundation::ListenerObserver,
        ) -> flui_foundation::Subscription {
            self.1.listen_with_recovery(relay)
        }
    }

    impl Animation<f64> for Probe {
        fn is_animating(&self) -> bool {
            false
        }

        fn value(&self) -> f64 {
            self.0.store(true, Ordering::SeqCst);
            1.0
        }
        fn status(&self) -> flui_animation::AnimationStatus {
            self.0.store(true, Ordering::SeqCst);
            flui_animation::AnimationStatus::ReverseSettled
        }

        fn listen_status_with_recovery(
            &self,
            observer: flui_animation::StatusObserver,
        ) -> flui_foundation::Subscription {
            drop(observer);
            flui_foundation::Subscription::inert()
        }
    }

    // Debug formats the cache, never the animation.
    #[test]
    fn debug_does_not_read_the_animation() {
        let called = Arc::new(AtomicBool::new(false));
        let node = RenderAnimatedTransform::new(TransformMotion::Scale {
            scale: ProxyAnimation::new(std::rc::Rc::new(Probe(
                Arc::clone(&called),
                flui_foundation::ChangeNotifier::default(),
            )) as std::rc::Rc<dyn Animation<f64>>),
        });
        called.store(false, Ordering::SeqCst);
        let text = format!("{node:?}");
        assert!(text.contains("sample"), "{text}");
        assert!(
            !called.load(Ordering::SeqCst),
            "Debug ran the animation: {text}"
        );
    }
}
