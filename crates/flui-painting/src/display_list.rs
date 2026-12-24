//! `DisplayList` — the recorded sequence of drawing commands a
//! [`Canvas`](crate::Canvas) produces and the engine replays.
//!
//! - [`command`] — the `DrawCommand` enum, the wire vocabulary shared with
//!   `flui-engine`.
//! - [`command_ops`] — `DrawCommand::bounds` and its per-variant geometry.
//! - [`paragraph`] — [`ShapedParagraph`], the shaped text a
//!   `DrawOp::Paragraph` carries.

use std::num::NonZeroUsize;
use std::sync::Arc;

use smallvec::SmallVec;

use flui_foundation::geometry::{Matrix4, Rect};
use flui_foundation::inspect::{Fields, Inspect, Unit};

mod blur;
mod box_shadow;
mod clip_box;
mod command;
mod command_ops;
pub(crate) mod fingerprint;
mod finite;
mod glyph_fill;
#[cfg(debug_assertions)]
mod inked;
mod paragraph;
mod payload;

pub use blur::BlurSigma;
pub use box_shadow::BoxShadowSide;
pub(crate) use clip_box::ClipBox;
pub use command::{DrawCommand, DrawCommandBuf, DrawOp};
pub use command_ops::DamageExtent;
pub(crate) use command_ops::{paragraph_box, paragraph_extent, paragraph_shadow_extent};
pub use fingerprint::CommandValues;
pub use finite::RefusedOps;
pub(crate) use finite::{PaintVerdict, TransformRefusal};
use finite::{RefusalReason, Replacement, payload_finite};
pub use glyph_fill::{GlyphFill, PlacedGradient};
pub(crate) use glyph_fill::{OwnFill, PlacedFills, UNFILLED};
#[cfg(debug_assertions)]
pub(crate) use inked::Inked;
pub use paragraph::{FontBlob, FontFace, GridPlacement, ShapedGlyph, ShapedParagraph, ShapedRun};
pub(crate) use paragraph::{GenericFamily, RunData, ShapedFamily, SpanDescription};
pub(crate) use paragraph::{INLINE_COORDS, INLINE_FACES, INLINE_GLYPHS, INLINE_RUNS, INLINE_SPANS};
use payload::StoredPayload;
pub use payload::{
    ImageNineSlicePlacement, ImageRegionPlacement, NestedRRects, Payload, PayloadId,
    SpatialPlacement, SpriteAtlas, TexturePlacement, VertexMesh,
};
// The paint vocabulary the commands carry; defined in `crate::paint`.
pub(crate) use crate::paint::{
    BlendMode, Clip, ClipOp, ColorFilter, FilterQuality, ImageRepeat, Paint, PointMode, TextureId,
};

/// Which entry of its list's transform table an op was recorded under:
/// `None` is the identity, which takes no entry, and `Some(n)` is
/// `transforms[n - 1]`. Private to this module, so the ids of two lists can
/// be neither compared nor mixed (ADR-0306 §1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TransformId(Option<NonZeroUsize>);

impl TransformId {
    const IDENTITY: Self = Self(None);

    /// This id moved past `offset` entries of a receiving table.
    #[expect(
        clippy::expect_used,
        reason = "each table holds at most isize::MAX / 128 entries, so two never overflow a usize"
    )]
    fn rebased(self, offset: usize) -> Self {
        Self(self.0.map(|entry| {
            entry
                .checked_add(offset)
                .expect("BUG: two transform tables fit in the address space")
        }))
    }
}

/// One stored command: its transform's id and the op.
#[derive(Clone, Debug)]
struct RecordedOp {
    transform: TransformId,
    op: DrawOp,
}

/// The identity a command recorded without a table entry yields: a single
/// static item, so every such command yields the same address even across
/// codegen units in release builds.
static IDENTITY_MATRIX: Matrix4 = Matrix4::IDENTITY;
const IDENTITY: &Matrix4 = &IDENTITY_MATRIX;

/// The capacity a command list takes when it leaves its inline command.
const FIRST_SPILL: usize = 4;

// A stored command is its op and one word for its transform, and an op that
// carries a payload larger than the others holds its id (ADR-0333).
const _: () = assert!(size_of::<TransformId>() == size_of::<usize>());
const _: () = assert!(size_of::<DrawOp>() <= 64);
const _: () = assert!(size_of::<RecordedOp>() <= 72);

/// A recorded sequence of drawing commands.
///
/// The output of [`Canvas::finish`](crate::Canvas::finish) and the input to
/// `PictureLayer`. Commands are read-only; recording and concatenation
/// compute the cached [`bounds`](Self::bounds) from command geometry.
///
/// Transforms are interned: an op holds a list-private id of its entry,
/// a transform equal to the last entry recorded reuses it, the identity takes
/// none, and [`Self::iter`] yields the transform and the op of each command
/// (ADR-0306 §1, §5).
#[derive(Debug, Clone)]
pub struct DisplayList {
    /// The transforms the commands were recorded under, each finite and none
    /// of them the identity. The first is held inline, so a run under one
    /// transform, the common case of a recorder that translates its canvas,
    /// allocates no table.
    transforms: SmallVec<[Matrix4; 1]>,

    /// Drawing commands in order. The first is held inline, so a run of one
    /// command allocates no buffer.
    commands: SmallVec<[RecordedOp; 1]>,

    /// The payloads the commands name by [`PayloadId`], in the order they
    /// were recorded (ADR-0333).
    payloads: Vec<StoredPayload>,

    /// Cached union of every command that contributes bounds, or
    /// `None` while no command has contributed one yet.
    ///
    /// `None` and "an empty rect" are different states, and collapsing
    /// them is a bug: a list whose first bounds-carrying command sits at
    /// (100, 100) must not report a rect reaching back to the origin just
    /// because a clip or a `Save` was recorded ahead of it. Seeding is
    /// therefore keyed on this being `None` — never on `commands` being
    /// empty, which asks a different question, and never on the rect
    /// comparing equal to `Rect::ZERO`, which a degenerate command can
    /// legitimately produce.
    pub(crate) bounds: Option<Rect<f64>>,

    /// Cached conservative extent of every pixel the list can change, or
    /// `None` while no command has drawn anything — see
    /// [`Self::damage_extent`].
    ///
    /// Kept apart from `bounds` because the two answer different questions:
    /// `bounds` is the layout-facing box (a paragraph's laid-out size, no
    /// entry for a full-canvas fill), while this one must never fall short of
    /// the ink, since a damage region computed from it decides which pixels a
    /// partial repaint may leave untouched.
    pub(crate) damage: Option<DamageExtent>,

    /// Cached extent of every command whose pixels come from outside the
    /// list, or `None` while no such command was recorded — see
    /// [`Self::volatile_extent`].
    pub(crate) volatile: Option<DamageExtent>,

    /// The ops refused at record, which [`Self::refused`] reports.
    pub(crate) refused: RefusedOps,
}

/// Folds one command's bounds into an accumulating union: the one place that
/// decides whether a rect *seeds* the union or *joins* it, shared by
/// [`DisplayList::account`], [`DisplayList::note`] and [`DisplayList::append`].
fn accumulate_bounds(acc: &mut Option<Rect<f64>>, cmd_bounds: Rect<f64>) {
    *acc = Some(match *acc {
        Some(current) => current.union(&cmd_bounds),
        None => cmd_bounds,
    });
}

/// Folds one command's damage extent into an accumulating one; the
/// counterpart of [`accumulate_bounds`] for [`DisplayList::damage_extent`].
fn accumulate_damage(acc: &mut Option<DamageExtent>, extent: DamageExtent) {
    *acc = Some(match *acc {
        Some(current) => current.union(extent),
        None => extent,
    });
}

impl Inspect for DisplayList {
    fn kind(&self) -> &'static str {
        "DisplayList"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("commands", &self.commands.len());
        out.field("bounds", &self.bounds).unit(Unit::LogicalPx);
        // Printed only when something was refused or dropped, so a clean list
        // reads as before.
        if !self.refused.is_empty() {
            out.field("refused_transform", &self.refused.transform);
            out.field("refused_geometry", &self.refused.geometry);
            out.field("refused_perspective", &self.refused.perspective);
            out.field("refused_gradients", &self.refused.gradients);
            out.field("dropped_mask_filters", &self.refused.dropped_mask_filters);
        }
    }
}

impl DisplayList {
    /// An empty list.
    #[must_use]
    pub fn new() -> Self {
        Self {
            transforms: SmallVec::new(),
            commands: SmallVec::new(),
            payloads: Vec::new(),
            bounds: None,
            damage: None,
            volatile: None,
            refused: RefusedOps::default(),
        }
    }

    /// Empties the list and keeps its room, so a buffer a scene let go of is
    /// recorded into again without allocating. The commands and the payloads
    /// drop last, once the empty state is committed, so a destructor of either
    /// that panics (a payload's scene can hold a caller's font bytes) leaves an
    /// empty list (ADR-0306 §7). Both are emptied outside the list: a panic
    /// there leaves the list its fresh empty buffers and drops what still
    /// stands as the taken ones unwind.
    pub fn clear(&mut self) {
        self.bounds = None;
        self.damage = None;
        self.volatile = None;
        self.refused = RefusedOps::default();
        self.transforms.clear();
        let mut commands = std::mem::take(&mut self.commands);
        let mut payloads = std::mem::take(&mut self.payloads);
        commands.clear();
        self.commands = commands;
        payloads.clear();
        self.payloads = payloads;
    }

    /// Whether dropping the list can run a caller's code: it holds a paragraph, whose font
    /// bytes may be a caller's `Arc<dyn AsRef<[u8]>>`, or a scene, whose materials hold lists
    /// recorded elsewhere.
    #[must_use]
    pub fn holds_callers_value(&self) -> bool {
        self.commands
            .iter()
            .any(|command| command.op.holds_callers_value())
    }

    /// Whether every value of a caller's the list holds ([`Self::holds_callers_value`]) is one
    /// `kept` holds too, at the same command: while `kept` stands, dropping the list runs no
    /// caller's code. A scene is told apart always, as its lists may be another recording.
    #[must_use]
    pub fn shares_callers_values(&self, kept: &Self) -> bool {
        self.commands.iter().enumerate().all(|(at, command)| {
            !command.op.holds_callers_value()
                || kept
                    .commands
                    .get(at)
                    .is_some_and(|kept| command.op.shares_paragraph(&kept.op))
        })
    }

    /// The commands the list holds room for without allocating.
    #[must_use]
    pub fn room(&self) -> usize {
        self.commands.capacity()
    }

    /// The ops refused at record, by reason: a value that is not finite or a
    /// gradient whose stops break [`Shader::check_stops`] (ADR-0306 §4), or a
    /// transform with a perspective row (ADR-0465 §2); and the draws kept
    /// whole whose paint's mask filter no engine route draws: an image, an
    /// atlas, a vertex mesh, an arc or a double rounded rectangle (ADR-0455
    /// §2).
    ///
    /// [`Shader::check_stops`]: crate::paint::Shader::check_stops
    ///
    /// A refused draw is absent from the list, a refused clip clips
    /// everything until its scope's restore, a refused save-layer opens
    /// unbounded, and no command of the list holds a non-finite matrix or a
    /// perspective row, so its [`bounds`](Self::bounds) and
    /// [`damage_extent`](Self::damage_extent) hold only finite values.
    /// [`Self::append`] sums the counts.
    #[must_use]
    pub fn refused(&self) -> RefusedOps {
        self.refused
    }

    /// The commands, in recording order.
    #[must_use]
    pub fn iter(&self) -> DrawCommands<'_> {
        DrawCommands {
            transforms: &self.transforms,
            payloads: &self.payloads,
            commands: self.commands.iter(),
        }
    }

    /// The command at `index`, or `None` past the end.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<DrawCommand<'_>> {
        self.commands
            .get(index)
            .map(|recorded| view(&self.transforms, &self.payloads, recorded))
    }

    /// The number of commands.
    #[must_use]
    pub fn len(&self) -> usize {
        self.commands.len()
    }

    /// Whether no command was recorded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// The union of every command that contributes bounds, or `None` when
    /// none has — a list of only clips, saves, or `DrawPaint`s has no extent,
    /// which is a different answer from an empty rect at the origin.
    #[must_use]
    pub fn bounds(&self) -> Option<Rect<f64>> {
        self.bounds
    }

    /// A conservative extent of every pixel replaying this list can change,
    /// in the list's own coordinate space; `None` when no command draws.
    ///
    /// Unlike [`Self::bounds`], this never falls short of the ink: a paragraph
    /// contributes its glyph overflow as well as its laid-out box, a shadow
    /// its blur, a stroke its joins, and a full-canvas fill (`drawColor`,
    /// `drawPaint`, an unbounded save-layer) makes the extent
    /// [`DamageExtent::Unbounded`]. What the list's own clips keep from
    /// showing is cut: a draw under a clip reaches no farther than the box
    /// around it, a full-canvas fill included. This is what a damage region
    /// is built from: a rect that misses a pixel the list changed leaves that
    /// pixel stale.
    ///
    /// A drawing its painter bounded ([`Canvas::draw_within`](crate::Canvas::draw_within))
    /// counts as the bound it stated, not as what it drew: there the extent is as true as the bound.
    ///
    /// A cut extent is what a draw and its clips share, or a strip of the clip where they
    /// share nothing, so it meets every pixel that touches both while the pixels stand
    /// upright in the list's space. One that a transform outside the list turns touches the
    /// two beside it: a reader under such a transform takes the extent grown by
    /// [`Matrix4::pixel_reach`] of it.
    #[must_use]
    pub fn damage_extent(&self) -> Option<DamageExtent> {
        self.damage
    }

    /// The extent of the commands whose pixels this list does not
    /// determine, in the list's own coordinate space; `None` when there is
    /// none.
    ///
    /// A texture draw (`DrawOp::Texture`) names an external texture whose
    /// content its producer (a video decoder, a camera, a platform surface)
    /// replaces behind the same id, so replaying an unchanged list can paint
    /// different pixels there. A damage producer that vouches for unchanged
    /// content by the list's identity treats this extent as changed on
    /// every frame.
    #[must_use]
    pub fn volatile_extent(&self) -> Option<DamageExtent> {
        self.volatile
    }

    /// Maximum transitive 2D-in-3D surface nesting depth carried by commands
    /// in this list (`0` when no `DrawOp::Spatial` holds a live 2D surface).
    ///
    /// Derived from `payloads` rather than stored inline so `DisplayList`
    /// (`align(16)` from `SmallVec<[Matrix4; 1]>`) gains zero padding bytes.
    #[must_use]
    pub fn surface_depth(&self) -> u8 {
        self.payloads
            .iter()
            .map(|entry| match entry {
                StoredPayload::Spatial(payload::SpatialPlacement::Scene3d(scene)) => {
                    scene.max_surface_depth()
                }
                StoredPayload::Spatial(payload::SpatialPlacement::CardScene3d(group)) => {
                    group.max_surface_depth()
                }
                _ => 0,
            })
            .max()
            .unwrap_or(0)
    }

    /// Records `op` under `ctm`: the canvas's one way in.
    ///
    /// An op under a `ctm` the canvas refuses (`transform_refusal`, which it keeps
    /// equal to [`TransformRefusal::of`] of `ctm`), holding a non-finite value,
    /// or holding a paint whose gradient breaks [`Shader::check_stops`], is
    /// refused by its kind and counted in [`Self::refused`] (ADR-0306 §4,
    /// ADR-0465 §2); `verdict` answers for the op's paint. Nothing here runs
    /// user code.
    ///
    /// [`Shader::check_stops`]: crate::paint::Shader::check_stops
    pub(crate) fn record(
        &mut self,
        ctm: &Matrix4,
        transform_refusal: Option<TransformRefusal>,
        clip: &mut ClipBox,
        op: DrawOp,
        verdict: impl Fn(&Arc<Paint>) -> PaintVerdict,
    ) {
        self.record_parts(ctm, transform_refusal, clip, op, None, verdict);
    }

    /// Records the op `op` builds around `payload`'s id under `ctm`, as
    /// [`Self::record`] does; the payload is kept only when the op is. A
    /// payload known to equal the last one stored is not stored again: the
    /// op names that entry, so a shape shadowed and then filled is kept once.
    pub(crate) fn record_with<T: Payload>(
        &mut self,
        ctm: &Matrix4,
        transform_refusal: Option<TransformRefusal>,
        clip: &mut ClipBox,
        payload: T,
        op: impl FnOnce(PayloadId<T>) -> DrawOp,
        verdict: impl Fn(&Arc<Paint>) -> PaintVerdict,
    ) {
        let stored = payload.into_stored();
        match self.payloads.last() {
            // The stored entry passed the finite check when its op was kept.
            Some(last) if last.known_equal(&stored) => {
                let op = op(PayloadId::at(self.payloads.len() - 1));
                self.record_parts(ctm, transform_refusal, clip, op, None, verdict);
            }
            _ => {
                let op = op(PayloadId::at(self.payloads.len()));
                self.record_parts(ctm, transform_refusal, clip, op, Some(stored), verdict);
            }
        }
    }

    /// Records `op` under `ctm`, its payload, when it names one, pushed
    /// first: the entry its id was built for.
    fn record_parts(
        &mut self,
        ctm: &Matrix4,
        transform_refusal: Option<TransformRefusal>,
        clip: &mut ClipBox,
        op: DrawOp,
        payload: Option<StoredPayload>,
        verdict: impl Fn(&Arc<Paint>) -> PaintVerdict,
    ) {
        debug_assert_eq!(transform_refusal, TransformRefusal::of(ctm));
        // The transform is answered before the op's values, so an op under a
        // refused transform counts under the transform's reason whatever it
        // holds, as `refuse_non_finite_draw` counts it; a non-finite value is
        // answered before a gradient's stops.
        let reason = if let Some(refusal) = transform_refusal {
            refusal.reason()
        } else if !op.is_finite(|paint| verdict(paint).finite)
            || !payload.as_ref().is_none_or(payload_finite)
        {
            RefusalReason::Geometry
        } else if !op.every_paint(|paint| verdict(paint).stops_hold) {
            RefusalReason::Gradient
        } else {
            if op.drops_mask_filter() {
                self.refused.count_dropped_mask_filter();
            }
            self.payloads.extend(payload);
            self.account(ctm, clip, &op);
            self.push(ctm, op);
            return;
        };
        // A replacement for a value keeps the CTM; under a refused CTM it is
        // recorded under the identity, which only the replaced op's own
        // geometry would have needed, so no command of the list holds a
        // non-finite matrix or a perspective row. No replacement names a
        // payload, so the refused op's is dropped.
        let transform = match reason {
            RefusalReason::Transform | RefusalReason::Perspective => IDENTITY,
            RefusalReason::Geometry | RefusalReason::Gradient => ctm,
        };
        match finite::replacement(op, reason) {
            Replacement::Omitted => self.refused.count(reason),
            Replacement::Replaced(op) => {
                self.refused.count(reason);
                self.account(transform, clip, &op);
                self.push(transform, op);
            }
            Replacement::Marker(op) => self.push(transform, op),
        }
    }

    /// Counts a draw that records no command under `ctm`, which is finite, and `clip`, the box the
    /// open clips leave open: its `bounds` and its `extent`, both in its own space, are what
    /// recording the draw would have added to [`bounds`](Self::bounds) and
    /// [`damage_extent`](Self::damage_extent).
    pub(crate) fn note(
        &mut self,
        ctm: &Matrix4,
        clip: ClipBox,
        bounds: Rect<f64>,
        extent: DamageExtent,
    ) {
        accumulate_bounds(&mut self.bounds, ctm.transform_rect(&bounds));
        self.note_extent(ctm, clip, extent);
    }

    /// [`Self::note`] of a draw whose box is not told.
    pub(crate) fn note_extent(&mut self, ctm: &Matrix4, clip: ClipBox, extent: DamageExtent) {
        if let Some(extent) = clip.cut(extent.transformed(ctm)) {
            accumulate_damage(&mut self.damage, extent);
        }
    }

    /// Puts the commands from `first` on in a save of their own, so that a clip among them ends
    /// with them. They are balanced.
    pub(crate) fn isolate_from(&mut self, first: usize) {
        self.make_room(2);
        self.commands.insert(
            first,
            RecordedOp {
                transform: TransformId::IDENTITY,
                op: DrawOp::Save,
            },
        );
        self.push(IDENTITY, DrawOp::Restore);
    }

    /// Counts a draw refused before constructing its op (for instance, a shadow
    /// whose blur radius is not finite), under the reason `record_parts` would
    /// count it under: the transform's refusal first, then the value.
    pub(crate) fn refuse_non_finite_draw(&mut self, transform_refusal: Option<TransformRefusal>) {
        self.refused
            .count(transform_refusal.map_or(RefusalReason::Geometry, TransformRefusal::reason));
    }

    /// Folds `op`, recorded under `ctm` and `clip`, into the cached bounds and extents, and
    /// has `clip` follow it. The op's payload, when it names one, is stored.
    fn account(&mut self, ctm: &Matrix4, clip: &mut ClipBox, op: &DrawOp) {
        let command = DrawCommand {
            transform: ctm,
            op,
            payloads: &self.payloads,
        };
        if let Some(bounds) = command.bounds() {
            accumulate_bounds(&mut self.bounds, bounds);
        }
        if let Some(extent) = command.damage_extent().and_then(|extent| clip.cut(extent)) {
            accumulate_damage(&mut self.damage, extent);
            let has_volatile_tex = match command.op {
                DrawOp::Texture { .. } => true,
                DrawOp::Spatial { spatial, .. } => match command.payload(*spatial) {
                    payload::SpatialPlacement::Scene3d(scene) => scene.has_texture(),
                    payload::SpatialPlacement::CardScene3d(group) => group.has_texture(),
                },
                _ => false,
            };
            if has_volatile_tex {
                accumulate_damage(&mut self.volatile, extent);
            }
        }
        clip.follow(command);
    }

    /// Stores `op` under `ctm`, which is finite: the identity takes no
    /// entry, a CTM equal to the last entry reuses it, and any other pushes
    /// one. `Matrix4`'s `==` is exact and reflexive on finite values.
    fn push(&mut self, ctm: &Matrix4, op: DrawOp) {
        let transform = if *ctm == Matrix4::IDENTITY {
            TransformId::IDENTITY
        } else {
            if self.transforms.last() != Some(ctm) {
                self.transforms.push(*ctm);
            }
            TransformId(NonZeroUsize::new(self.transforms.len()))
        };
        self.make_room(1);
        self.commands.push(RecordedOp { transform, op });
    }

    /// Leaves room for `additional` more commands. A list that outgrows its
    /// inline command moves straight to a buffer of at least
    /// [`FIRST_SPILL`], the first capacity a `Vec` takes, rather than
    /// doubling from one; a list already on the heap grows as it would.
    fn make_room(&mut self, additional: usize) {
        let len = self.commands.len();
        let wanted = len.saturating_add(additional);
        if !self.commands.spilled() && wanted > self.commands.inline_size() {
            self.commands.reserve_exact(wanted.max(FIRST_SPILL) - len);
        }
    }

    /// Moves every command of `other` onto the end of this list, unioning
    /// the cached bounds and summing the [`refused`](Self::refused) counts.
    ///
    /// Concatenates replay state too: a root clip in this list affects `other`,
    /// even when both lists have balanced save/restore pairs. Use
    /// [`Self::append_isolated`] for each independently recorded paint run
    /// when building an accumulator.
    pub fn append(&mut self, mut other: DisplayList) {
        self.refused = self.refused.saturating_add(other.refused);
        if self.commands.is_empty() {
            std::mem::swap(&mut self.transforms, &mut other.transforms);
            std::mem::swap(&mut self.commands, &mut other.commands);
            std::mem::swap(&mut self.payloads, &mut other.payloads);
            self.bounds = other.bounds;
            self.damage = other.damage;
            self.volatile = other.volatile;
        } else if !other.commands.is_empty() {
            let offset = self.transforms.len();
            let payload_offset = self.payloads.len();
            self.transforms.append(&mut other.transforms);
            self.payloads.append(&mut other.payloads);
            self.make_room(other.commands.len());
            if offset == 0 && payload_offset == 0 {
                self.commands.append(&mut other.commands);
            } else {
                self.commands
                    .extend(other.commands.drain(..).map(|mut recorded| {
                        recorded.op.map_payloads(|index| index + payload_offset);
                        RecordedOp {
                            transform: recorded.transform.rebased(offset),
                            op: recorded.op,
                        }
                    }));
            }
            if let Some(other_bounds) = other.bounds {
                accumulate_bounds(&mut self.bounds, other_bounds);
            }
            if let Some(other_damage) = other.damage {
                accumulate_damage(&mut self.damage, other_damage);
            }
            if let Some(other_volatile) = other.volatile {
                accumulate_damage(&mut self.volatile, other_volatile);
            }
        }
    }

    /// Appends a balanced paint run inside its own save/restore scope.
    ///
    /// The run inherits the caller's clip state, but its clips do not affect
    /// subsequent commands. A run that changes no replay state (no clip, save,
    /// restore or layer scope) is appended as it stands, since a scope around
    /// it would change nothing. An empty run records no command but still adds
    /// its [`refused`](Self::refused) counts: a run whose every op was
    /// refused is empty. The caller must provide balanced save/restore
    /// commands within the run.
    pub fn append_isolated(&mut self, mut other: DisplayList) {
        if other.is_empty() {
            self.refused = self.refused.saturating_add(other.refused);
            return;
        }
        if !other
            .commands
            .iter()
            .any(|recorded| recorded.op.scopes_replay())
        {
            self.append(other);
            return;
        }
        if self.commands.is_empty() {
            // The first run is wrapped in its own buffer, which becomes this
            // list's: splicing it allocates nothing while the run has room
            // for the two scope commands. The markers hold no geometry, so
            // they move no cached extent.
            other.isolate_from(0);
            other.refused = other.refused.saturating_add(self.refused);
            *self = other;
            return;
        }
        self.push(IDENTITY, DrawOp::Save);
        self.append(other);
        self.push(IDENTITY, DrawOp::Restore);
    }
}

/// The command `recorded` is, with its transform resolved in `transforms`.
fn view<'a>(
    transforms: &'a [Matrix4],
    payloads: &'a [StoredPayload],
    recorded: &'a RecordedOp,
) -> DrawCommand<'a> {
    let transform = match recorded.transform.0 {
        None => IDENTITY,
        Some(entry) => &transforms[entry.get() - 1],
    };
    DrawCommand {
        transform,
        op: &recorded.op,
        payloads,
    }
}

impl Default for DisplayList {
    fn default() -> Self {
        Self::new()
    }
}

/// The commands of a [`DisplayList`] in recording order: what
/// [`DisplayList::iter`] returns.
#[derive(Clone, Debug)]
pub struct DrawCommands<'a> {
    transforms: &'a [Matrix4],
    payloads: &'a [StoredPayload],
    commands: std::slice::Iter<'a, RecordedOp>,
}

impl<'a> Iterator for DrawCommands<'a> {
    type Item = DrawCommand<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let (transforms, payloads) = (self.transforms, self.payloads);
        self.commands
            .next()
            .map(|recorded| view(transforms, payloads, recorded))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.commands.size_hint()
    }

    fn nth(&mut self, n: usize) -> Option<Self::Item> {
        let (transforms, payloads) = (self.transforms, self.payloads);
        self.commands
            .nth(n)
            .map(|recorded| view(transforms, payloads, recorded))
    }
}

impl DoubleEndedIterator for DrawCommands<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        let (transforms, payloads) = (self.transforms, self.payloads);
        self.commands
            .next_back()
            .map(|recorded| view(transforms, payloads, recorded))
    }
}

impl ExactSizeIterator for DrawCommands<'_> {}

impl std::iter::FusedIterator for DrawCommands<'_> {}

impl<'a> IntoIterator for &'a DisplayList {
    type Item = DrawCommand<'a>;
    type IntoIter = DrawCommands<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::{DisplayList, IDENTITY};
    use flui_foundation::geometry::Matrix4;

    use crate::DrawOp;

    #[test]
    fn a_cleared_list_keeps_none_of_its_transforms() {
        let mut list = DisplayList::new();
        for frame in 0..4 {
            list.clear();
            for step in 0..8 {
                list.push(
                    &Matrix4::translation(f64::from(frame * 8 + step + 1), 0.0, 0.0),
                    DrawOp::Save,
                );
            }
            assert_eq!(
                list.transforms.len(),
                8,
                "frame {frame} keeps an earlier frame's transforms"
            );
        }
    }

    #[test]
    fn a_list_keeps_one_command_inline_and_then_grows_as_a_vec_does() {
        for (commands, room) in [(0, 1), (1, 1), (2, 4), (4, 4), (5, 8), (9, 16)] {
            let mut list = DisplayList::new();
            for _ in 0..commands {
                list.push(IDENTITY, DrawOp::Save);
            }
            assert_eq!(list.room(), room, "{commands} commands");
        }
    }

    #[test]
    fn an_append_that_leaves_the_inline_command_takes_a_vecs_first_room() {
        let filled = |commands: usize| {
            let mut list = DisplayList::new();
            for _ in 0..commands {
                list.push(IDENTITY, DrawOp::Save);
            }
            list
        };
        for (held, appended, room) in [(1, 1, 4), (1, 3, 4), (1, 5, 6), (2, 2, 4)] {
            let mut list = filled(held);
            list.append(filled(appended));
            assert_eq!(
                (list.len(), list.room()),
                (held + appended, room),
                "{held} commands and {appended} appended"
            );
        }
    }
}
