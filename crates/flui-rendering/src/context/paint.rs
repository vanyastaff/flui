//! Sans-IO fragment-recording paint context.
//!
//! Paint is a pure encoder pass: a render object's `paint` records a
//! node-local [`PaintFragment`] (draw-command runs, child splice
//! markers, and clip-layer scopes) without ever touching the live
//! render tree, the retained scene, or the GPU. The pipeline owner
//! lowers dirty boundaries' fragments into `BoundaryContent` chunks and
//! effect entries published through a `SceneWriter` (see
//! `PipelineOwner::run_paint`, ADR-0304).
//!
//! Why this shape (design amendments D1/D9):
//!
//! * **No recording state machine leaks into user code.** The open
//!   picture buffer is sealed at deterministic points (scope
//!   enter/exit, child markers, `finish`) inside [`FragmentRecorder`];
//!   render objects cannot observe or corrupt it.
//! * **No live recursion.** `paint_child` records a marker instead of
//!   re-entering the pipeline, so `paint` borrows nothing but the
//!   recorder and, when it asks, the text context: a self-contained
//!   encode that a later change can run per-boundary on the data plane.
//! * **Local coordinates.** The recorder pre-translates every run to
//!   the node's origin, so paint code draws in the node's own space
//!   with no manual offset arithmetic (a recurring paint-bug class).
//!
//! # Coordinate model
//!
//! Inline children sit in the boundary's space: the composer emits one
//! `Chunk` (`DisplayList`) per painting render object and preserves clean
//! chunks' `ContentVersion`s across repaints (ADR-0304 §2). Repaint-boundary
//! children are rebased to `Offset::ZERO` and placed in their parent's
//! `BoundaryContent` as `Entry::Slot` nodes with a `Placement`. Clip scopes
//! do **not** rebase: the clip shape is recorded in the current boundary
//! space.
//!
//! # Canvas state is run-local
//!
//! `canvas().save()/clip_*()` affect only the current run: a child
//! marker seals the run, and the child's commands replay in a fresh
//! one. An effect that must cover children — a clip, a shader mask, or
//! a backdrop filter — goes through [`PaintContext::with_clip_rect`] /
//! `with_clip_rrect` / `with_clip_path` / `with_shader_mask` /
//! `with_backdrop_filter`, which all produce real layers. (A
//! composer-side fast path may later lower non-composited clip layers
//! back into canvas clips — correctness is identical, so the API does
//! not expose the choice.)

use std::cell::Cell;
use std::marker::PhantomData;
use std::ops::Range;
use std::sync::Arc;

use flui_foundation::geometry::{DevicePixelRatio, Offset, Point, Rect, Size};
use flui_foundation::{Arity, AtLeast, Exact, Fin, Optional, Single, Variable};
use flui_layer::{
    ColorTrack, CrossingLayer, DecorationTrack, FollowerLayer, LayerFilter, LeaderLayer, LensTrack,
    MeshTrack, MotionTrack, PictureMotionLayer, StaysWithin, TransformTrack,
};
use flui_painting::paint::{BlendMode, Clip, Paint, Shader};
use flui_painting::styling::{Color, MeshGradient};
use flui_painting::{Canvas, DamageExtent, DisplayList, MeasuringCanvas, RecordingCanvas};

use crate::delegates::InkMotion;
use crate::pipeline::{TextContextMut, TextSource, lend_text};
use crate::traits::{PaintClip, PaintOpacity, PaintTransform};

// ============================================================================
// Fragment ops
// ============================================================================

/// One step of a recorded paint fragment.
///
/// Pipeline-internal paint IR. Not part of the stable public API surface —
/// re-exported publicly only when the `testing` feature (or `#[cfg(test)]`)
/// is active so that `flui_objects` render objects can inspect their own paint
/// output in tests. Under default/production features this type is intentionally
/// absent from the external re-export paths.
#[derive(Debug)]
#[cfg_attr(
    any(test, feature = "testing"),
    expect(
        clippy::exhaustive_enums,
        reason = "the recorder handles each op, and a `_` arm would drop paint"
    )
)]
#[expect(
    clippy::large_enum_variant,
    reason = "a run is the op the recorder writes most, and a boxed list would cost every run the allocation its inline first command saves; the buffer of ops is kept across frames"
)]
pub enum FragmentOp {
    /// A sealed run of draw commands in the current layer space
    /// (node origin already baked into each command's transform).
    Run(DisplayList),

    /// What was drawn since the operation before, a run or nothing, does not move with the
    /// node: its painter set the canvas transform outright, read where the canvas is or what
    /// is on it, or started a recording of its own, outside a bounded drawing
    /// (`RecordedFragment::moves_with_start`), so no reach is kept for it (ADR-0490 §1).
    Unplaced,

    /// How far a run of ink a measuring recorder kept nothing else of reaches
    /// (ADR-0490 §4): what a [`Run`](Self::Run) of it would report, or a box
    /// that holds it.
    Measured(DamageExtent),

    /// The painter of what was drawn since the operation before read what it had drawn, counted it
    /// after a draw a measure cannot count, or drew on another canvas than the one it was lent
    /// (`RecordedFragment::drawn_blind`): what it records in a paint may not be what it records in a
    /// measure, so only a paint tells how far it reaches.
    Unmeasured,

    /// Splice points for the children in the range, each painted after the one
    /// before it at its laid-out offset (`RenderState.offset`).
    ///
    /// A parent that splices its children first to last records one op, not
    /// one per child, so the pass's buffer holds one operation for a column
    /// of 3 000 rows, not 3 000, and a frame that repaints the column grows
    /// no room for them.
    Children(Range<usize>),

    /// Splice point for child `index`'s subtree at `offset` instead of its
    /// laid-out position (`paint_child_at`).
    ChildAt {
        /// Zero-based child index within this node's arity.
        index: usize,
        /// Where the child is painted in this paint pass.
        offset: Offset,
    },

    /// Splice point for child `index`'s subtree at its laid-out offset, under a transform layer that
    /// holds the place ([`PaintContext::paint_child_in_own_space`]).
    ChildInOwnSpace(usize, StaysWithin),

    /// Opens an effect-layer scope (clip, shader mask, backdrop filter);
    /// balanced by a matching [`Self::Pop`]. Inline: no scope is larger than
    /// the [`DisplayList`] a run carries (asserted below), so it
    /// does not grow the op.
    Push(FragmentScope),

    /// Opens a transform-layer scope; balanced by a matching [`Self::Pop`].
    /// Inline for the same reason as [`Self::Push`].
    PushTransform(PaintTransform),

    /// Opens the scope of a transform layer that moves what is inside it by the offset; everything
    /// inside is recorded that much back, so it shows where it stands. The track, where there is one,
    /// scrolls it on from there with no paint ([`PaintContext::in_scrolled_space`]). Balanced by a matching
    /// [`Self::Pop`].
    PushMove(Offset, Option<Arc<TransformTrack>>),

    /// Closes the innermost open scope.
    Pop,
}

/// A scope op is held inline in the recorder's buffer, which a run's
/// [`DisplayList`] already sizes, so a scope or a transform that outgrew it
/// would grow every op of every paint: it fails the build here instead.
const _: () = assert!(
    size_of::<FragmentScope>() <= size_of::<DisplayList>()
        && size_of::<PaintTransform>() <= size_of::<DisplayList>()
);

/// An effect-layer scope operation recorded during paint.
///
/// Despite the name's origin (it started as clip-only), this enum now
/// covers every closure-scoped paint effect that must bracket a child
/// subtree as a real layer: clips, shader masks, and backdrop filters all
/// share the identical push-scope/paint-inside/pop-scope shape (`with_*`
/// methods below), so they share one recorded IR rather than three
/// near-identical enums.
///
/// Pipeline-internal paint IR. Not part of the stable public API surface.
/// Re-exported at `pub(crate)` scope only — consumers outside the crate
/// have no reason to name or match on this type (the composer handles all
/// `Push`/`Pop` ops; test introspection goes through `FragmentOp::Run`).
#[derive(Debug, Clone)]
pub enum FragmentScope {
    /// Group opacity applied to all content inside the scope.
    Opacity(PaintOpacity),
    /// A clip scope (rect, rounded-rect, or arbitrary path) in
    /// node-local coordinates — the same [`PaintClip`] value a node's
    /// declarative `paint_effects().clip` carries. `clip_layer`
    /// (`pipeline/owner/paint/effect_layers.rs`) maps it onto its `flui-layer` layer
    /// identically whether it arrived here (an imperative `with_clip*`
    /// scope) or through that value, so the two routes stay one
    /// implementation. A scope nothing was recorded in is dropped as it closes.
    Clip(PaintClip),
    /// GPU shader mask (`RenderShaderMask`) — the shader is resolved by
    /// the render object from its LOCAL bounds (`Offset.zero & size`)
    /// before being recorded here; the composer shifts `bounds` by the
    /// accumulated origin the same way it already does for [`Self::Clip`],
    /// which gives the local-shader, global-mask-rect split "for free".
    ShaderMask {
        /// The shader to apply as a mask over everything painted inside
        /// this scope.
        shader: Shader,
        /// How the masked result blends with what's already painted.
        blend_mode: BlendMode,
        /// The mask rect in node-local coordinates.
        bounds: Rect<f64>,
    },
    /// Gives everything drawn inside the colour of a track, in place of its own (ADR-0439 §2).
    Tint(ColorTrack),
    /// Planes that go through each other, or one of them, drawn in parts (ADR-0591 §2).
    Crossing(CrossingLayer),
    /// Moves the points and colours of the mesh gradients drawn inside by a track (ADR-0439 §2).
    MoveMesh(MeshTrack),
    /// Draws a picture that moves in place of what is drawn inside (ADR-0606).
    MovePicture(PictureMotionLayer),
    /// Composites everything drawn inside as one group at the alpha of a track (ADR-0439 §2).
    Fade(Arc<MotionTrack>),
    /// Moves everything drawn inside by a track in the node's own space (ADR-0439 §2).
    Move(Arc<TransformTrack>),
    /// Backdrop filter (`RenderBackdropFilter`) — samples and filters
    /// whatever was already painted behind this scope before the scope's
    /// own content (the child) is painted on top.
    BackdropFilter {
        /// The image filter applied to the backdrop, in node-local
        /// coordinates: the composer moves a transform filter by the
        /// accumulated origin along with `bounds`.
        filter: LayerFilter,
        /// How the filtered backdrop blends with the child painted on
        /// top of it.
        blend_mode: BlendMode,
        /// The backdrop-sampling rect in node-local coordinates.
        bounds: Rect<f64>,
        /// The shared backdrop sampled instead of the live one, if grouped.
        group: Option<flui_layer::BackdropGroupKey>,
        /// The pane of glass the filtered backdrop is seen through, if any.
        lens: Option<LensTrack>,
    },
    /// Annotated region (`RenderAnnotatedRegion`) — attaches `value` to
    /// this node's box for readers of the composited scene.
    AnnotatedRegion {
        /// The type-erased annotation.
        value: flui_layer::AnnotationValue,
        /// The annotated rect in node-local coordinates.
        bounds: Rect<f64>,
    },
    /// A leader (`RenderLeaderLayer`, and each place a text publishes): what its followers and
    /// watches resolve against. An anchor and not an effect, so nothing is painted inside. Its
    /// offset is node-local.
    Leader(LeaderLayer),
    /// Follower-layer link tag (`RenderFollowerLayer`) — positions
    /// everything painted inside relative to whichever `Leader`
    /// currently publishes under the layer's link. Also pushed
    /// UNCONDITIONALLY; the layer's transform is resolved against its leader
    /// at composite time (`SceneVersion::follower_transform`), not
    /// here. The layer's `size` is this node's laid-out size (node-local),
    /// published as a [`Leader`](FragmentScope::Leader)'s is.
    Follower(FollowerLayer),
    /// Mesh surface (`RenderScene3dView`): everything inside is drawn on a mesh of the
    /// node's scene instead of at its place in the boundary (ADR-0438).
    MeshSurface {
        /// The surface a material of the scene names.
        id: flui_painting::scene3d::MeshSurfaceId,
        /// Where the surface's subtree is laid out, in node-local coordinates.
        bounds: Rect<f64>,
        /// The box the scene is drawn over, in node-local coordinates.
        viewport: Rect<f64>,
        /// How many times its size the surface's offscreen is, on each axis.
        zoom: [f64; 2],
    },
    /// What goes over the popups (`RenderOverPopups`): everything inside is drawn in the window
    /// and over the page of each popup it crosses (ADR-0536 §5).
    OverPopups,
    /// Popup (`RenderPopup`): everything inside is drawn on the surface of a popup of the
    /// window, and nowhere in the window's picture (ADR-0536 §5).
    Popup {
        /// The popup whose surface shows the scope.
        id: flui_foundation::PopupId,
        /// The page's box, in node-local coordinates.
        page: Rect<f64>,
    },
}

/// An immutable recorded paint fragment — the output of one render
/// object's `paint`.
#[derive(Debug, Default)]
pub struct PaintFragment {
    /// The sequence of operations recorded during paint.
    ///
    /// Crate-internal: the ops enum is a pipeline implementation detail.
    /// Cross-crate access is available only under the `testing` feature
    /// via the `ops()` accessor and the re-exported `FragmentOp` type.
    pub(crate) ops: Vec<FragmentOp>,
}

impl PaintFragment {
    /// `true` when the fragment recorded nothing at all — no draws, no
    /// child markers, no scopes. (An offstage subtree, for example.)
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.ops.is_empty()
    }

    /// Returns a slice of all recorded ops.
    ///
    /// Available only when the `testing` feature is enabled (or in tests).
    /// Consumers enabling `flui-rendering/testing` can pattern-match on
    /// [`FragmentOp`] to inspect paint output in their own tests.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn ops(&self) -> &[FragmentOp] {
        &self.ops
    }
}

// ============================================================================
// PaintAnchor
// ============================================================================

/// Where a painting node sits relative to its nearest paint anchor
/// (`RenderObject::is_paint_anchor`), read through
/// [`PaintContext::paint_anchor`].
///
/// The offset accumulates every parent's child offset between the anchor
/// and the node, across repaint boundaries, in the anchor's untransformed
/// paint space: a transform in between moves the node and what it draws
/// together, so drawing in anchor coordinates stays aligned with siblings
/// that share the transform.
///
/// A repaint boundary that is reused without repainting keeps what its
/// nodes recorded, so a painter that depends on this offset is correct on
/// the frames it repaints; one that animates repaints every frame anyway.
#[derive(Clone, Copy, Debug, PartialEq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "a box stands at an offset and has a size"
)]
pub struct PaintAnchor {
    /// The painting node's origin in the anchor's coordinates; zero for the
    /// anchor itself.
    pub offset: Offset,
    /// The anchor's laid-out size.
    pub size: Size,
}

// ============================================================================
// FragmentRecorder
// ============================================================================

/// What a node recorded before its paint panicked, given up by
/// [`FragmentRecorder::abandon`]. Dropping an operation or a recording can run a caller's code.
#[derive(Debug)]
#[must_use = "what the node recorded drops where a caller's code may run"]
pub(crate) struct AbandonedRecording {
    /// The operations it recorded.
    pub(crate) ops: Vec<FragmentOp>,
    /// What stood on its open canvas, where that has to be handed on.
    pub(crate) run: Option<DisplayList>,
    /// Whether a paint of the node panics too: the recording was one, or a measure in which the
    /// node read back no command it had drawn, which a canvas that only measures lacks.
    pub(crate) paint_panics_too: bool,
}

// ============================================================================
// SpareRuns
// ============================================================================

/// How many emptied runs [`SpareRuns`] keeps.
const SPARE_RUNS: usize = 4;

/// The emptied buffers of the runs the scene has taken in, for the next ones to be recorded into.
///
/// More than one is on its way at once: a node that draws after its children has recorded that run
/// before the first of them paints, and each of them records its own meanwhile. Every buffer of a
/// place (transforms, commands, payloads) has at least the room of the same one of the next place, so
/// the first place is the one to record into, and what falls past the last is the least.
#[derive(Debug, Default)]
struct SpareRuns([DisplayList; SPARE_RUNS]);

impl SpareRuns {
    /// Keeps the room of `emptied`, whose commands the scene holds.
    fn keep(&mut self, mut emptied: DisplayList) {
        for place in &mut self.0 {
            place.take_room(&mut emptied);
        }
    }

    /// The buffer with the most room, one with none where nothing is kept.
    fn take(&mut self) -> DisplayList {
        let most = std::mem::take(&mut self.0[0]);
        self.0.rotate_left(1);
        most
    }
}

/// Accumulates fragment ops for one render object's `paint` call.
///
/// Constructed by the pipeline per node (origin = the node's position
/// in the current layer space); handed to `paint` wrapped in the typed
/// [`PaintContext`]. Sealing is deterministic: the open canvas is finished
/// into a sealed run whenever a child marker or scope
/// boundary needs ordering, and at [`Self::finish`].
#[derive(Debug)]
pub struct FragmentRecorder {
    ops: Vec<FragmentOp>,
    /// Where this recorder's operations begin in `ops`: 0 unless it appends
    /// to a buffer the pass shares between nodes.
    start: usize,
    /// The canvas every run of this recorder records into, in turn: a
    /// sealed run takes its recording and leaves it empty, keeping the
    /// paints it interned, so a pass that hands one canvas from node to node
    /// allocates each paint it repeats once.
    canvas: RecordingCanvas,
    /// What `canvas` is given room from when it starts a run: between runs it has none of its own.
    spare: SpareRuns,
    /// Whether `canvas` holds an open run, translated to `origin`.
    open: bool,
    origin: Offset,
    anchor: Option<PaintAnchor>,
    /// Whether the node recording read its `anchor`: a recording that
    /// did depends on where the anchor is, which its own flags do not
    /// follow (ADR-0304 §2).
    anchor_read: Cell<bool>,
    /// Currently open `Push` scopes; must be 0 at `finish` (the
    /// closure-based `with_*` API makes imbalance unreachable from
    /// safe user code, the counter turns an internal bug into a loud
    /// debug failure instead of a silently malformed layer tree).
    open_scopes: usize,
    device_pixel_ratio: DevicePixelRatio,
    /// Whether what the node records is only measured: its runs record into
    /// `measuring` and are kept as their extents (ADR-0490 §4).
    measures: bool,
    /// The canvas the runs of a node that is only measured record into.
    measuring: MeasuringCanvas,
    /// How many runs `measuring` was lent for since [`Self::take_canvases_measured`].
    canvases_measured: u64,
}

impl FragmentRecorder {
    /// Creates a recorder for a node positioned at `origin` within the
    /// current layer space.
    #[must_use]
    pub fn new(origin: Offset, device_pixel_ratio: DevicePixelRatio) -> Self {
        Self {
            ops: Vec::new(),
            start: 0,
            canvas: RecordingCanvas::new(),
            spare: SpareRuns::default(),
            open: false,
            origin,
            anchor: None,
            anchor_read: Cell::new(false),
            open_scopes: 0,
            device_pixel_ratio,
            measures: false,
            measuring: MeasuringCanvas::new(),
            canvases_measured: 0,
        }
    }

    /// Starts the next node's recording in a recorder a pass reuses from
    /// node to node: its operations go after the ones already in the buffer,
    /// and its runs record into the canvas the nodes before it left empty,
    /// so a node's fragment costs no buffer and no canvas of its own.
    pub(crate) fn begin(
        &mut self,
        origin: Offset,
        device_pixel_ratio: DevicePixelRatio,
        anchor: Option<PaintAnchor>,
        measures: bool,
    ) {
        debug_assert!(
            !self.open
                && self.canvas.is_empty()
                && self.measuring.is_empty()
                && self.open_scopes == 0,
            "BUG: a node's recording begins after the last one ended"
        );
        self.measures = measures;
        self.start = self.ops.len();
        self.origin = origin;
        self.device_pixel_ratio = device_pixel_ratio;
        self.anchor = anchor;
        self.anchor_read.set(false);
    }

    /// Moves the recording [`Self::begin`] started, before the node paints, to `origin`, where
    /// `anchor` is what the node reads of its paint anchor.
    pub(crate) fn move_to(&mut self, origin: Offset, anchor: Option<PaintAnchor>) {
        debug_assert!(!self.open, "BUG: a node is moved before it paints");
        self.origin = origin;
        self.anchor = anchor;
    }

    /// Whether the node since [`Self::begin`] read its paint anchor.
    pub(crate) fn anchor_read(&self) -> bool {
        self.anchor_read.get()
    }

    /// Ends the recording [`Self::begin`] started, sealing its open run:
    /// the node's operations are the buffer's from the returned index on.
    pub(crate) fn end(&mut self) -> usize {
        self.seal();
        debug_assert_eq!(
            self.open_scopes, 0,
            "FragmentRecorder finished with unbalanced clip scopes — \
             a with_clip_* closure must have leaked its scope",
        );
        self.start
    }

    /// Keeps the room of `buffer`, a run the scene has taken in, for the next runs
    /// ([`RecordingCanvas::record_into`]).
    pub(crate) fn record_into(&mut self, buffer: DisplayList) {
        self.spare.keep(buffer);
    }

    /// Gives up the recording [`Self::begin`] started, after the node's
    /// paint panicked: the buffer without anything the node recorded, and
    /// a fresh canvas for the next node where a run was open. What the node
    /// recorded is handed back, not dropped here: dropping it can run a
    /// caller's code (ADR-0478 §1).
    pub(crate) fn abandon(&mut self) -> AbandonedRecording {
        self.open_scopes = 0;
        let (run, run_blind) = match (std::mem::take(&mut self.open), self.measures) {
            (false, _) => (None, true),
            (true, true) => {
                let measured = std::mem::take(&mut self.measuring).abandon();
                (measured.held, measured.drawn_blind)
            }
            (true, false) => {
                let drawn = std::mem::take(&mut self.canvas).abandon();
                (Some(drawn), true)
            }
        };
        let _ = self.measuring.take_bounded();
        let ops = self.ops.split_off(self.start.min(self.ops.len()));
        let sealed_blind = !ops.iter().any(|op| matches!(op, FragmentOp::Unmeasured));
        AbandonedRecording {
            ops,
            run,
            paint_panics_too: !self.measures || (run_blind && sealed_blind),
        }
    }

    /// Records `rect`, in the node's own space, filled with `color`: what the
    /// walk draws for a node whose paint panicked (ADR-0478 §1), between
    /// [`Self::begin`] and [`Self::end`].
    pub(crate) fn fill_rect(&mut self, rect: Rect<f64>, color: flui_painting::styling::Color) {
        self.canvas()
            .draw_rect(rect, &flui_painting::paint::Paint::fill(color));
    }

    /// Empties the recorder for the next pass, whatever a failed one left
    /// in it.
    pub(crate) fn reset(&mut self) {
        self.start = 0;
        drop(self.abandon());
    }

    /// How many canvases were lent to measures since the last call.
    pub(crate) fn take_canvases_measured(&mut self) -> u64 {
        std::mem::take(&mut self.canvases_measured)
    }

    /// The pass's buffer: every node's operations, each after its parent's.
    pub(crate) fn ops_mut(&mut self) -> &mut Vec<FragmentOp> {
        &mut self.ops
    }

    /// Device pixel ratio for this paint pass (text shaping and
    /// hairline snapping need it).
    pub fn device_pixel_ratio(&self) -> DevicePixelRatio {
        self.device_pixel_ratio
    }

    /// The open recording canvas, pre-translated to the node origin.
    pub(crate) fn canvas(&mut self) -> &mut Canvas {
        // A sealed run left either canvas at the identity.
        let starts = !std::mem::replace(&mut self.open, true);
        match (self.measures, starts) {
            (true, true) => {
                self.canvases_measured += 1;
                self.measuring.start_at(self.origin)
            }
            (true, false) => self.measuring.canvas(),
            (false, true) => {
                self.canvas.record_into(self.spare.take());
                self.canvas.start_at(self.origin)
            }
            (false, false) => self.canvas.canvas(),
        }
    }

    /// Draws with `draw` inside `bounds` on the canvas, or on a node that is only measured adds
    /// the bounds to the run and draws nothing ([`Canvas::draw_within`]). The canvas is lent to a
    /// measure for this only where the run has it open.
    pub(crate) fn draw_within(&mut self, bounds: Rect<f64>, draw: impl FnOnce(&mut Canvas)) {
        if self.measures && !self.open {
            self.measuring.add_bound(self.origin, bounds);
        } else {
            self.canvas().draw_within(bounds, draw);
        }
    }

    /// Seals the open canvas into a `Run` op, or on a node that is only
    /// measured into a `Measured` one (dropped when empty).
    ///
    /// The run stays open until its canvas is empty again: ending a recording runs code the
    /// pipeline does not own (a subscriber's, a caller's destructor), and a panic there leaves
    /// [`Self::abandon`] a canvas to replace.
    fn seal(&mut self) {
        if !self.open {
            if self.measures
                && let Some(extent) = self.measuring.take_bounded()
            {
                self.ops.push(FragmentOp::Measured(extent));
            }
            return;
        }
        let (moves_with_start, drawn_blind) = if self.measures {
            let measured = self.measuring.take();
            self.open = false;
            if let Some(extent) = measured.extent {
                self.ops.push(FragmentOp::Measured(extent));
            }
            // Only the walk can hand it on to be dropped (ADR-0490 §4).
            self.ops.extend(measured.held.map(FragmentOp::Run));
            (measured.moves_with_start, measured.drawn_blind)
        } else {
            let canvas_recording = self.canvas.take();
            self.open = false;
            if canvas_recording.list.is_empty() {
                self.spare.keep(canvas_recording.list);
            } else {
                self.ops.push(FragmentOp::Run(canvas_recording.list));
            }
            (
                canvas_recording.moves_with_start,
                canvas_recording.drawn_blind,
            )
        };
        // Of a run that drew nothing too: a painter that read where it is may
        // draw at another place, and one that read what it drew something else.
        if !moves_with_start {
            self.ops.push(FragmentOp::Unplaced);
        }
        if !drawn_blind {
            self.ops.push(FragmentOp::Unmeasured);
        }
    }

    fn push_scope(&mut self, scope: FragmentScope) {
        self.seal();
        self.ops.push(FragmentOp::Push(scope));
        self.open_scopes += 1;
    }

    /// [`PaintContext::with_tint`], for a painter that is lent the recorder alone.
    pub(crate) fn with_tint(&mut self, track: ColorTrack, f: impl FnOnce(&mut Self)) {
        self.within([FragmentScope::Tint(track)], f);
    }

    /// Records the picture of `layer`, which draws in place of the command recorded here: that one draws
    /// nothing and tells where the picture is.
    pub(crate) fn draw_moving_picture(&mut self, layer: PictureMotionLayer) {
        let reach = layer.reach();
        self.within([FragmentScope::MovePicture(layer)], |recorder| {
            recorder.draw_within(reach, |canvas| {
                canvas.draw_rect(reach, &Paint::fill(Color::TRANSPARENT));
            });
        });
    }

    /// Records what `f` draws inside `scopes`, the outermost first.
    pub(crate) fn within(
        &mut self,
        scopes: impl IntoIterator<Item = FragmentScope>,
        f: impl FnOnce(&mut Self),
    ) {
        let mut opened = 0usize;
        for scope in scopes {
            self.push_scope(scope);
            opened += 1;
        }
        f(self);
        for _ in 0..opened {
            self.pop_scope();
        }
    }

    fn push_transform_scope(&mut self, transform: PaintTransform) {
        self.seal();
        self.ops.push(FragmentOp::PushTransform(transform));
        self.open_scopes += 1;
    }

    /// Opens a space moved by `by`, and answers where the node stood in the one around it.
    fn push_move(&mut self, by: Offset, track: Option<Arc<TransformTrack>>) -> Offset {
        self.seal();
        self.ops.push(FragmentOp::PushMove(by, track));
        self.open_scopes += 1;
        let stood = self.origin;
        self.origin = stood - by;
        stood
    }

    /// Closes the space [`Self::push_move`] opened, where it answered `stood`.
    fn pop_move(&mut self, stood: Offset) {
        self.pop_scope();
        self.origin = stood;
    }

    /// Closes the innermost scope. A clip that nothing was recorded in leaves no operation: it would
    /// cut nothing, and still be a layer.
    fn pop_scope(&mut self) {
        self.seal();
        if let Some(FragmentOp::Push(FragmentScope::Clip(_))) = self.ops.last() {
            self.ops.pop();
        } else {
            self.ops.push(FragmentOp::Pop);
        }
        debug_assert!(
            self.open_scopes > 0,
            "FragmentRecorder scope underflow: Pop without matching Push — \
             only the closure-scoped with_clip_* API may emit scope ops",
        );
        self.open_scopes = self.open_scopes.saturating_sub(1);
    }

    fn child(&mut self, index: usize, offset_override: Option<Offset>) {
        self.seal();
        if let Some(offset) = offset_override {
            self.ops.push(FragmentOp::ChildAt { index, offset });
            return;
        }
        // Only this node's own last op extends: the ops before `start` are
        // its ancestors', still being replayed.
        if self.ops.len() > self.start
            && let Some(FragmentOp::Children(slots)) = self.ops.last_mut()
            && slots.end == index
        {
            slots.end += 1;
        } else {
            self.ops.push(FragmentOp::Children(index..index + 1));
        }
    }

    fn child_in_own_space(&mut self, index: usize, within: StaysWithin) {
        self.seal();
        self.ops.push(FragmentOp::ChildInOwnSpace(index, within));
    }

    /// Finishes recording, sealing any open run.
    pub fn finish(mut self) -> PaintFragment {
        self.seal();
        debug_assert_eq!(
            self.open_scopes, 0,
            "FragmentRecorder finished with unbalanced clip scopes — \
             a with_clip_* closure must have leaked its scope",
        );
        PaintFragment { ops: self.ops }
    }
}

// ============================================================================
// PaintContext
// ============================================================================

/// Typed paint context handed to `RenderBox::paint`.
///
/// Wraps a [`FragmentRecorder`] with the node's child count, its text
/// source and an arity parameter that gates the child-painting surface at
/// compile time: `Leaf` objects have **no** `paint_child` method at all.
///
/// A render object that shapes text while it paints borrows the UI runtime's
/// text context through [`Self::text`], as layout does; the loan records the
/// node, so registering a font paints it again.
///
/// `tests/compile_fail/a_leaf_paints_no_child.rs` pins the diagnostic (`tests/compile_fail.rs`).
///
/// The same call is available to a single-child render object's paint method:
///
/// ```
/// use flui_rendering::context::PaintContext;
/// use flui_foundation::{Leaf, Single};
///
/// fn paint(ctx: &mut PaintContext<'_, Single>) {
///     ctx.paint_child();
/// }
/// ```
pub struct PaintContext<'a, A: Arity> {
    rec: &'a mut FragmentRecorder,
    /// The UI runtime's text context as the paint walk carries it to this
    /// node; lent only when the render object asks.
    text: TextSource<'a>,
    child_count: usize,
    size: Size,
    _arity: PhantomData<fn() -> A>,
}

impl<A: Arity> std::fmt::Debug for PaintContext<'_, A> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // `rec` is the live recording canvas; report the node-scoped scalars.
        f.debug_struct("PaintContext")
            .field("child_count", &self.child_count)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

impl<'a, A: Arity> PaintContext<'a, A> {
    /// Creates a typed context over a recorder.
    ///
    /// Called by the protocol blanket impl (`paint_raw`); render
    /// objects never construct their own context. `size` is the node's
    /// laid-out paint size, resolved by the pipeline from
    /// [`RenderState`](crate::storage::RenderState) (geometry's sole
    /// owner) — paint code reads it via [`Self::size`]. `text` is the
    /// source [`Self::text`] lends from: the pipeline's for the node, or a
    /// test's (`TextContextHandle::source`, under the `testing` feature).
    pub fn new(
        rec: &'a mut FragmentRecorder,
        text: TextSource<'a>,
        child_count: usize,
        size: Size,
    ) -> Self {
        const { A::VALID };
        Self {
            rec,
            text,
            child_count,
            size,
            _arity: PhantomData,
        }
    }

    /// The UI runtime's text context, lent for as long as the returned
    /// [`TextContextMut`] lives, to shape text this node paints.
    ///
    /// Asking records the node as one that measured text, so registering a
    /// font lays it out and paints it again
    /// (`PipelineOwner::apply_font_change`). A render object that never asks
    /// is not recorded. The loan borrows the context, so it ends before the
    /// next [`Self::canvas`] call: shape first, then draw.
    ///
    /// # Errors
    ///
    /// Returns [`crate::error::RenderError::TextContextBusy`] when an
    /// independently held loan already uses the runtime's shared resource.
    pub fn text(&mut self) -> crate::error::RenderResult<TextContextMut<'_>> {
        lend_text(self.text)
    }

    /// The recorder and the node's text source, apart, so a
    /// [`CustomPaintContext`](crate::delegates::CustomPaintContext) can hand
    /// a painter both.
    pub(crate) fn recorder_and_text(&mut self) -> (&mut FragmentRecorder, TextSource<'a>) {
        (self.rec, self.text)
    }

    /// The recording canvas, pre-translated to this node's origin —
    /// draw in local coordinates.
    ///
    /// Canvas `save`/`clip_*` state is run-local: it does not extend
    /// across `paint_child` markers. Clips that must cover children go
    /// through [`Self::with_clip_rect`] and friends.
    ///
    /// What a painter reads from the canvas holds for that call alone: the
    /// node may be shown elsewhere without its painter being called, so one
    /// that keeps an answer for a later call draws by the wrong one.
    ///
    /// A painter out of view may be called to learn how far it draws, on a
    /// canvas that builds no text. That canvas answers
    /// [`len`](Canvas::len) and [`bounds`](Canvas::bounds) as a drawing does,
    /// and the texts are missing from its
    /// [`display_list`](Canvas::display_list), as is what was drawn in a
    /// bounded drawing. A painter that takes a command it drew for granted
    /// there panics, which ends the program where a panic does not unwind, as
    /// on the Web.
    ///
    /// A painter that reads the bounds or the transform draws by where its
    /// canvas is, so it is called again for every paint of its repaint
    /// boundary, out of view too, unless a clip it opens around what it draws
    /// ([`Self::with_clip_rect`]) is itself out of view. One that reads the
    /// list, or asks for the count or the bounds after a text's shadow or a
    /// bounded drawing, is besides drawn, not measured, each time it owes a
    /// paint. None of this holds for what it reads inside a bounded drawing
    /// ([`Self::draw_within`]), which a measure does not run.
    pub fn canvas(&mut self) -> &mut Canvas {
        self.rec.canvas()
    }

    /// Draws with `draw`, all of whose ink lies in `bounds`, in local coordinates.
    ///
    /// A node out of view is painted only to learn how far it draws, and such a paint takes
    /// `bounds` for the answer: `draw` is not called. State the bound of what is costly to
    /// build, and where a node draws nothing else a paint out of view costs it the bound alone.
    /// [`Canvas::draw_within`] says what `bounds` holds and what of `draw` ends with it. `draw`
    /// may read the canvas: the reads bound nothing here.
    ///
    /// `draw` is lent the canvas alone, so a text it draws is shaped before the call
    /// ([`Self::text`]), for a node out of view too. A
    /// [`CustomPainter`](crate::delegates::CustomPainter) shapes its texts inside
    /// ([`CustomPaintContext::draw_within`](crate::delegates::CustomPaintContext::draw_within)).
    pub fn draw_within(&mut self, bounds: Rect<f64>, draw: impl FnOnce(&mut Canvas)) {
        self.rec.draw_within(bounds, draw);
    }

    /// Device pixel ratio for this paint pass.
    #[must_use]
    pub fn device_pixel_ratio(&self) -> DevicePixelRatio {
        self.rec.device_pixel_ratio()
    }

    /// This node's position relative to the nearest paint anchor at or above
    /// it, with the anchor's size; `None` when no ancestor is an anchor.
    /// See [`PaintAnchor`].
    #[must_use]
    pub fn paint_anchor(&self) -> Option<PaintAnchor> {
        self.rec.anchor_read.set(true);
        self.rec.anchor
    }

    /// Number of children attached to this node.
    #[must_use]
    pub fn child_count(&self) -> usize {
        self.child_count
    }

    /// The node's laid-out paint size in local pixels.
    ///
    /// Resolved by the pipeline from [`RenderState`](crate::storage::RenderState)
    /// — the sole owner of geometry — so paint code draws against its
    /// committed size without caching a per-object `size` field
    /// (2B field dedup). For the box protocol this is the box `Size`; for
    /// slivers it is the absolute paint size.
    #[must_use]
    pub fn size(&self) -> Size {
        self.size
    }

    /// Records child markers for every child in tree order.
    ///
    /// This is the default `RenderBox::paint` body — a pass-through
    /// node (Padding, Flex without overflow clip, …) paints nothing
    /// itself and splices its children in order. An override that does NOT call any
    /// child-painting method hides its subtree (offstage semantics).
    pub fn paint_children_in_order(&mut self) {
        for index in 0..self.child_count {
            self.rec.child(index, None);
        }
    }

    /// Splices child `index` at a custom offset, whatever the arity.
    pub(crate) fn paint_slot_at(&mut self, index: usize, offset: Offset) {
        if index < self.child_count {
            self.rec.child(index, Some(offset));
        }
    }

    /// Clips everything recorded inside `f` — self draws AND child
    /// subtrees — to `clip` (local coordinates).
    ///
    /// The shared entry point behind every `with_clip_*` convenience
    /// below: each builds the same [`PaintClip`] value a node's
    /// declarative `paint_effects().clip` carries and pushes it through
    /// here, so an imperative scope and the declarative value produce identical layers around
    /// whatever is recorded. A scope nothing is recorded in leaves no layer.
    pub fn with_clip(&mut self, clip: PaintClip, f: impl FnOnce(&mut Self)) {
        self.rec.push_scope(FragmentScope::Clip(clip));
        f(self);
        self.rec.pop_scope();
    }

    /// Clips everything recorded inside `f` — self draws AND child
    /// subtrees — to `rect` (local coordinates).
    pub fn with_clip_rect(&mut self, rect: Rect<f64>, behavior: Clip, f: impl FnOnce(&mut Self)) {
        self.with_clip(PaintClip::Rect { rect, behavior }, f);
    }

    /// Clips everything recorded inside `f` to a rounded rect
    /// (local coordinates).
    pub fn with_clip_rrect(
        &mut self,
        rrect: flui_foundation::geometry::RRect,
        behavior: Clip,
        f: impl FnOnce(&mut Self),
    ) {
        self.with_clip(
            PaintClip::RRect {
                rrect: rrect.into(),
                behavior,
            },
            f,
        );
    }

    /// Clips everything recorded inside `f` to an arbitrary path
    /// (local coordinates).
    pub fn with_clip_path(
        &mut self,
        path: flui_painting::paint::Path,
        behavior: Clip,
        f: impl FnOnce(&mut Self),
    ) {
        self.with_clip(PaintClip::Path { path, behavior }, f);
    }

    /// Applies `shader` as a mask over everything recorded inside `f` —
    /// self draws AND child subtrees (`RenderShaderMask`).
    ///
    /// `bounds` must be in node-LOCAL coordinates — the composer shifts it
    /// by the accumulated origin when building the layer, exactly like
    /// [`Self::with_clip_rect`]'s `rect`. Do not pre-offset it: the
    /// split (shader resolved against the LOCAL rect, mask rect stored in
    /// GLOBAL space) falls out of this for free.
    pub fn with_shader_mask(
        &mut self,
        shader: Shader,
        blend_mode: BlendMode,
        f: impl FnOnce(&mut Self),
    ) {
        let bounds = Rect::from_origin_size(Point::ZERO, self.size);
        self.rec.push_scope(FragmentScope::ShaderMask {
            shader,
            blend_mode,
            bounds,
        });
        f(self);
        self.rec.pop_scope();
    }

    /// Annotates this node's box with `value` around everything recorded
    /// inside `f`, for readers of the composited scene
    /// ([`SceneVersion::find_annotation`](flui_layer::SceneVersion::find_annotation)).
    pub fn with_annotated_region(
        &mut self,
        value: flui_layer::AnnotationValue,
        f: impl FnOnce(&mut Self),
    ) {
        let bounds = Rect::from_origin_size(Point::ZERO, self.size);
        self.rec
            .push_scope(FragmentScope::AnnotatedRegion { value, bounds });
        f(self);
        self.rec.pop_scope();
    }

    /// Gives everything recorded inside `f` the colour `track` has at each time, and leaves it its
    /// own coverage: a fill drawn in opaque white shows the colour, stated once and drawn by the
    /// raster side at each tick (ADR-0439 §2).
    pub fn with_tint(&mut self, track: ColorTrack, f: impl FnOnce(&mut Self)) {
        self.rec.push_scope(FragmentScope::Tint(track));
        f(self);
        self.rec.pop_scope();
    }

    /// Draws the planes recorded inside `f` by the places of their parts, whatever the order they are
    /// recorded in: `layer` is the [space](CrossingLayer::space) around calls of this for its
    /// [planes](CrossingLayer::plane), which hold all that is recorded in it. The clips of the parts are in
    /// the coordinates of this node (ADR-0591 §2).
    pub fn with_crossing(&mut self, layer: CrossingLayer, f: impl FnOnce(&mut Self)) {
        self.rec.push_scope(FragmentScope::Crossing(layer));
        f(self);
        self.rec.pop_scope();
    }

    /// Shows the mesh `track` has at each time in the box `rect`, cut to it, stated once and drawn by
    /// the raster side at each tick (ADR-0439 §2).
    pub fn draw_moving_mesh(&mut self, track: MeshTrack, rect: Rect<f64>) {
        // The layer gives the command its points. This mesh fills the box, so that what the command
        // is known to draw holds what any other shows of it.
        let stand_in =
            MeshGradient::try_even(2, [Color::WHITE; 4]).expect("BUG: two rows of two make a mesh");
        self.rec.push_scope(FragmentScope::MoveMesh(track));
        self.draw_within(rect, |canvas: &mut Canvas| {
            canvas.with_clip_rect(rect, |canvas| {
                canvas.draw_mesh_gradient(&stand_in, rect, &Paint::fill(Color::WHITE));
            });
        });
        self.rec.pop_scope();
    }

    /// Paints the decoration `track` has at each time into `rect`, stated once and drawn by the raster
    /// side at each tick (ADR-0439 §2).
    pub fn draw_moving_decoration(&mut self, track: DecorationTrack, rect: Rect<f64>) {
        let layer = PictureMotionLayer::decoration(track, rect, self.device_pixel_ratio());
        self.rec.draw_moving_picture(layer);
    }

    /// Draws with `draw` ink of this node's own that moves by `motion`: recorded once and drawn by
    /// the raster side at each tick (ADR-0439 §2). [`InkMotion`] says in what order its parts apply.
    ///
    /// A track that settles stays in the scene until the node paints without it: a node whose
    /// motion ends answers [`RenderBox::track_settled`](crate::traits::RenderBox::track_settled).
    pub fn draw_in_motion(&mut self, motion: &InkMotion, draw: impl FnOnce(&mut Canvas)) {
        (self.rec).within(motion.scopes(), |recorder| draw(recorder.canvas()));
    }

    /// Samples and filters the backdrop behind everything recorded inside
    /// `f`, then paints `f`'s content on top (`RenderBackdropFilter`).
    ///
    /// `bounds` is this node's own LOCAL rect (`Rect::from_origin_size(Point::ZERO, self.size())`)
    /// — shifted to global space by the composer, matching every other
    /// `with_*` scope method.
    ///
    /// A `filter` that is a [`BlurTrack`](flui_layer::BlurTrack) and a `lens` that is a [`LensTrack`] are stated once and drawn by the
    /// raster side at each tick (ADR-0439 §2).
    ///
    /// With a `group`, the filter samples the backdrop shared by every
    /// filter of that group on the same compositing surface (see
    /// [`BackdropGroupKey`](flui_layer::BackdropGroupKey)).
    pub fn with_backdrop_filter(
        &mut self,
        filter: impl Into<LayerFilter>,
        blend_mode: BlendMode,
        group: Option<flui_layer::BackdropGroupKey>,
        lens: Option<LensTrack>,
        f: impl FnOnce(&mut Self),
    ) {
        let bounds = Rect::from_origin_size(Point::ZERO, self.size);
        self.rec.push_scope(FragmentScope::BackdropFilter {
            filter: filter.into(),
            blend_mode,
            bounds,
            group,
            lens,
        });
        f(self);
        self.rec.pop_scope();
    }

    /// Publishes `leader`, whose offset is from this node's origin (`RenderLeaderLayer`, and the
    /// places a text publishes).
    ///
    /// A leader is a coordinate anchor and not an effect: it stands beside what the node paints
    /// and holds none of it. Its layer moves what is inside it to its offset, where this node's
    /// drawing already stands at its own place.
    pub fn publish_leader(&mut self, leader: LeaderLayer) {
        self.rec.push_scope(FragmentScope::Leader(leader));
        self.rec.pop_scope();
    }

    /// Wraps everything painted inside `f` in `follower`, publishing this
    /// node's own paint-time size as the layer's `size` (`RenderFollowerLayer`).
    ///
    /// Pushed unconditionally: whether it is hidden, and where it goes, are
    /// decided at composite time, not here.
    pub fn with_follower(&mut self, follower: FollowerLayer, f: impl FnOnce(&mut Self)) {
        self.rec
            .push_scope(FragmentScope::Follower(follower.with_size(self.size)));
        f(self);
        self.rec.pop_scope();
    }

    /// Records everything painted inside `f` as the surface `id` of a mesh in this node's
    /// scene, laid out over `surface` from the node's origin, instead of at its place in the
    /// boundary (`RenderScene3dView`, ADR-0438). The scene drawn over this node's box after the
    /// scope samples it through a material that names `id`. Its offscreen is `zoom` times as large
    /// as `surface` on each axis (`Scene3d::surface_zoom`, ADR-0568).
    pub fn with_mesh_surface(
        &mut self,
        id: flui_painting::scene3d::MeshSurfaceId,
        surface: Size<f64>,
        zoom: [f64; 2],
        f: impl FnOnce(&mut Self),
    ) {
        self.rec.push_scope(FragmentScope::MeshSurface {
            id,
            bounds: Rect::from_origin_size(Point::ZERO, surface),
            viewport: Rect::from_origin_size(Point::ZERO, self.size),
            zoom,
        });
        f(self);
        self.rec.pop_scope();
    }

    /// Records everything painted inside `f` for the surface of popup `id`, whose page is this
    /// node's box, instead of at its place in the window (`RenderPopup`, ADR-0536 §5).
    pub fn with_popup(&mut self, id: flui_foundation::PopupId, f: impl FnOnce(&mut Self)) {
        self.rec.push_scope(FragmentScope::Popup {
            id,
            page: Rect::from_origin_size(Point::ZERO, self.size),
        });
        f(self);
        self.rec.pop_scope();
    }

    /// Records everything painted inside `f` where it is painted, and over the pages of the
    /// window's popups it crosses too: what the window alone drew of it would stand under them
    /// (`RenderOverPopups`, ADR-0536 §5).
    pub fn with_over_popups(&mut self, f: impl FnOnce(&mut Self)) {
        self.rec.push_scope(FragmentScope::OverPopups);
        f(self);
        self.rec.pop_scope();
    }

    /// Applies `transform` to everything recorded inside `f` — self draws
    /// AND child subtrees — pivoting around this node's own origin
    /// (matching the per-node `paint_effects().transform` convention,
    /// conjugated the same way in the pipeline replay).
    ///
    /// Unlike `paint_effects().transform` (one transform value for the
    /// whole node, read once by the pipeline), this lets a single
    /// Variable-arity node give each child its own transform at paint
    /// time — the primitive a flow-style layout needs and no other FLUI
    /// render object has required until now. The scope reaches the scene
    /// as a transform layer with `transform`'s motion (ADR-0425 §2).
    pub fn with_transform(&mut self, transform: PaintTransform, f: impl FnOnce(&mut Self)) {
        self.rec.push_transform_scope(transform);
        f(self);
        self.rec.pop_scope();
    }

    /// Paints everything recorded inside `f` where it would stand without this, in a space that
    /// has moved by `by`: under one layer that holds `by`, and with none of it in the recordings.
    ///
    /// For content that scrolls. A child that stands still in the space keeps its recording from
    /// one paint to the next, however far the space moved between them, and only the layer
    /// changes (ADR-0622). A child that stands still in this node's own space, as a pinned header
    /// does, moves in that one, and is painted again but for what is painted in a space of its own
    /// ([`Self::paint_child_in_own_space`]).
    ///
    /// A painter that sets or reads the whole matrix of its canvas finds the place its node has in
    /// the space there, not the one in the window.
    pub fn in_moved_space(&mut self, by: Offset, f: impl FnOnce(&mut Self)) {
        // Nothing stands elsewhere in a space that has not moved, so the first move of it keeps
        // the recordings too.
        if by == Offset::ZERO || !by.is_finite() {
            f(self);
            return;
        }
        let stood = self.rec.push_move(by, None);
        f(self);
        self.rec.pop_move(stood);
    }

    /// Paints as [`Self::in_moved_space`] does, in a space that the raster side moves on along
    /// `track`, the scroll of a viewport's content ([`TransformTrack::scrolled`], ADR-0639 §3).
    ///
    /// What the track brings into the clips around the space is painted with what they show now,
    /// slivers that only the cache laid out among it. What keeps its place in the window meanwhile is
    /// painted with [`Self::paint_child_in_own_space`].
    pub fn in_scrolled_space(
        &mut self,
        by: Offset,
        track: Arc<TransformTrack>,
        f: impl FnOnce(&mut Self),
    ) {
        if !by.is_finite() {
            f(self);
            return;
        }
        let stood = self.rec.push_move(by, Some(track));
        f(self);
        self.rec.pop_move(stood);
    }

    /// Composites the recorded content, child markers and repaint boundaries
    /// included, as one group. One whose composite is the identity needs no layer.
    pub fn with_opacity(&mut self, opacity: PaintOpacity, f: impl FnOnce(&mut Self)) {
        if opacity.composite().is_identity() {
            f(self);
            return;
        }
        self.rec.push_scope(FragmentScope::Opacity(opacity));
        f(self);
        self.rec.pop_scope();
    }
}

// ============================================================================
// Arity-gated child painting
// ============================================================================

impl PaintContext<'_, Single> {
    /// Splices the single child at its laid-out offset
    /// (`RenderState.offset`).
    pub fn paint_child(&mut self) {
        if self.child_count > 0 {
            self.rec.child(0, None);
        }
    }

    /// Splices the single child at a custom offset instead of its
    /// laid-out position.
    pub fn paint_child_at(&mut self, offset: Offset) {
        if self.child_count > 0 {
            self.rec.child(0, Some(offset));
        }
    }

    /// Splices the single child at its laid-out offset, in a space of its own: one transform layer
    /// holds its place, and none of it is in the recordings. `within` says over which stretch of the
    /// scroll around it the child keeps its place in the window.
    ///
    /// For a child that moves in the space it is painted in while it stays as it is: what a sliver
    /// keeps at the edge of a viewport moves against the content the viewport scrolls. The child
    /// keeps its recording wherever it moves, and only the layer changes (ADR-0622 §5). It costs a
    /// layer, so a child that moves with its siblings is better in a space with them, and one whose
    /// `within` does not hold where it is now is in theirs, until the raster side scrolls it
    /// ([`Self::in_scrolled_space`]): then the layer holds its place in the window over `within`.
    ///
    /// A repaint boundary and a child under a transform its parent gives have a layer of their own that
    /// holds the place, and a child at the origin has none to hold: those are painted as by
    /// [`Self::paint_child`], while nothing scrolls the space.
    pub fn paint_child_in_own_space(&mut self, within: StaysWithin) {
        if self.child_count > 0 {
            self.rec.child_in_own_space(0, within);
        }
    }
}

impl PaintContext<'_, Optional> {
    /// `true` when a child is attached.
    #[must_use]
    pub fn has_child(&self) -> bool {
        self.child_count > 0
    }

    /// Splices the optional child at its laid-out offset when attached.
    pub fn paint_child(&mut self) {
        if self.child_count > 0 {
            self.rec.child(0, None);
        }
    }

    /// Splices the optional child at a custom offset when attached.
    pub fn paint_child_at(&mut self, offset: Offset) {
        if self.child_count > 0 {
            self.rec.child(0, Some(offset));
        }
    }

    /// Splices the optional child at its laid-out offset in a space of its own when attached:
    /// see [`PaintContext::<Single>::paint_child_in_own_space`](PaintContext::paint_child_in_own_space).
    pub fn paint_child_in_own_space(&mut self, within: StaysWithin) {
        if self.child_count > 0 {
            self.rec.child_in_own_space(0, within);
        }
    }
}

mod batch_paint {
    use flui_foundation::{Arity, AtLeast, Exact, Variable};

    pub trait Sealed: Arity {
        fn bound(child_count: usize) -> usize {
            child_count
        }
    }

    impl Sealed for Variable {}
    impl<const N: usize> Sealed for AtLeast<N> {}
    impl<const MIN: usize, const MAX: usize> Sealed for flui_foundation::Range<MIN, MAX> {}
    impl<const N: usize> Sealed for Exact<N> {
        fn bound(child_count: usize) -> usize {
            child_count.min(N)
        }
    }
}

/// Marker trait for arities whose children can be spliced in bulk via
/// [`PaintContext::paint_children`] and [`PaintContext::paint_children_reverse`].
pub trait BatchPaintArity: batch_paint::Sealed {}

impl<T: batch_paint::Sealed> BatchPaintArity for T {}

impl<A: BatchPaintArity> PaintContext<'_, A> {
    /// Splices all attached children in order (first to last).
    pub fn paint_children(&mut self) {
        for index in 0..A::bound(self.child_count) {
            self.rec.child(index, None);
        }
    }

    /// Splices all attached children in reverse order (last to first).
    pub fn paint_children_reverse(&mut self) {
        for index in (0..A::bound(self.child_count)).rev() {
            self.rec.child(index, None);
        }
    }
}

impl<const N: usize> PaintContext<'_, Exact<N>> {
    /// Splices the bounded child slot `child` (`0..N`) at its laid-out offset.
    pub fn paint_exact_child(&mut self, child: Fin<N>) {
        let index = child.get();
        if index < self.child_count {
            self.rec.child(index, None);
        }
    }

    /// Splices the bounded child slot `child` (`0..N`) at a custom offset.
    pub fn paint_exact_child_at(&mut self, child: Fin<N>, offset: Offset) {
        let index = child.get();
        if index < self.child_count {
            self.rec.child(index, Some(offset));
        }
    }

    /// Splices the bounded child slot `child` (`0..N`) in a space of its own:
    /// see [`PaintContext::<Single>::paint_child_in_own_space`](PaintContext::paint_child_in_own_space).
    pub fn paint_exact_child_in_own_space(&mut self, child: Fin<N>, within: StaysWithin) {
        let index = child.get();
        if index < self.child_count {
            self.rec.child_in_own_space(index, within);
        }
    }
}

macro_rules! impl_indexed_paint_context {
    ([$($generics:tt)*] $arity:ty) => {
        impl<$($generics)*> PaintContext<'_, $arity> {
            /// Splices child `index` at its laid-out offset. Out-of-range
            /// indices record nothing.
            pub fn paint_child(&mut self, index: usize) {
                if index < self.child_count {
                    self.rec.child(index, None);
                }
            }

            /// Splices child `index` at a custom offset.
            pub fn paint_child_at(&mut self, index: usize, offset: Offset) {
                if index < self.child_count {
                    self.rec.child(index, Some(offset));
                }
            }

            /// Splices child `index` at its laid-out offset, in a space of its own: see
            /// [`PaintContext::<Single>::paint_child_in_own_space`](PaintContext::paint_child_in_own_space).
            pub fn paint_child_in_own_space(&mut self, index: usize, within: StaysWithin) {
                if index < self.child_count {
                    self.rec.child_in_own_space(index, within);
                }
            }
        }
    };
}

impl_indexed_paint_context!([] Variable);
impl_indexed_paint_context!([const N: usize] AtLeast<N>);
impl_indexed_paint_context!([const MIN: usize, const MAX: usize] flui_foundation::Range<MIN, MAX>);

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use flui_foundation::Leaf;
    use flui_foundation::geometry::{Point, Size};
    use flui_painting::{paint::Paint, styling::Color};

    use super::*;

    fn rect(w: f64, h: f64) -> Rect<f64> {
        Rect::from_origin_size(Point::ZERO, Size::new(w, h))
    }

    fn fill() -> Paint {
        Paint::fill(Color::RED)
    }

    // Paint-context run matrix: ordered runs between child markers and baked origin.
    #[test]
    fn draws_between_child_markers_split_into_ordered_runs() {
        let mut rec = FragmentRecorder::new(Offset::ZERO, DevicePixelRatio::ONE);
        let text = crate::pipeline::TextContextHandle::standalone();
        let mut ctx = PaintContext::<Variable>::new(&mut rec, text.source(), 2, Size::ZERO);

        ctx.canvas().draw_rect(rect(10.0, 10.0), &fill()); // background
        ctx.paint_child(0);
        ctx.canvas().draw_rect(rect(5.0, 5.0), &fill()); // between
        ctx.paint_child(1);
        ctx.canvas().draw_rect(rect(2.0, 2.0), &fill()); // foreground

        let frag = rec.finish();
        let kinds: Vec<&str> = frag
            .ops
            .iter()
            .map(|op| match op {
                FragmentOp::Run(_) => "run",
                FragmentOp::Unplaced => "unplaced",
                FragmentOp::Measured(_) => "measured",
                FragmentOp::Unmeasured => "unmeasured",
                FragmentOp::Children(_)
                | FragmentOp::ChildAt { .. }
                | FragmentOp::ChildInOwnSpace(..) => "child",
                FragmentOp::Push(_) => "push",
                FragmentOp::PushTransform(_) => "push_transform",
                FragmentOp::PushMove(..) => "push_move",
                FragmentOp::Pop => "pop",
            })
            .collect();
        assert_eq!(
            kinds,
            vec!["run", "child", "run", "child", "run"],
            "draw / child interleave must preserve z-order as run-child-run-child-run",
        );
        let indices: Vec<Range<usize>> = frag
            .ops
            .iter()
            .filter_map(|op| match op {
                FragmentOp::Children(slots) => Some(slots.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(indices, vec![0..1, 1..2]);
    }

    /// A node's marker never extends the one its parent left in the pass's
    /// buffer: the parent's ops before `start` are still being replayed, and
    /// a child whose first marker joined them would paint its own child under
    /// the parent's index.
    #[test]
    fn a_nodes_first_marker_starts_an_op_of_its_own() {
        let mut rec = FragmentRecorder::new(Offset::ZERO, DevicePixelRatio::ONE);
        let text = crate::pipeline::TextContextHandle::standalone();
        PaintContext::<Variable>::new(&mut rec, text.source(), 2, Size::ZERO).paint_children();
        rec.begin(Offset::ZERO, DevicePixelRatio::ONE, None, false);
        let mut child = PaintContext::<Variable>::new(&mut rec, text.source(), 4, Size::ZERO);
        child.paint_child(2);
        child.paint_child(3);
        let start = rec.end();
        let ops: Vec<Range<usize>> = rec
            .ops_mut()
            .iter()
            .filter_map(|op| match op {
                FragmentOp::Children(slots) => Some(slots.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(start, 1, "the child's ops follow its parent's one");
        assert_eq!(ops, vec![0..2, 2..4]);
    }

    /// A recorder that measures keeps, of every run, the extent the run it would have
    /// recorded reports, and every other operation as it is.
    #[test]
    fn a_measuring_recorder_keeps_the_extent_of_each_run() {
        type Recorded = fn(&mut PaintContext<'_, Variable>);
        let cases: [(&str, Recorded); 13] = [
            ("nothing", |_| {}),
            ("a bounded drawing", |ctx| {
                ctx.draw_within(rect(30.0, 30.0), |canvas| {
                    canvas.draw_rect(rect(10.0, 10.0), &fill());
                });
            }),
            ("bounded drawings in one run", |ctx| {
                ctx.draw_within(rect(30.0, 5.0), |canvas| {
                    canvas.draw_rect(rect(10.0, 5.0), &fill());
                });
                ctx.draw_within(rect(5.0, 30.0), |canvas| {
                    canvas.draw_rect(rect(5.0, 10.0), &fill());
                });
            }),
            ("a bounded drawing around a child", |ctx| {
                ctx.draw_within(rect(30.0, 5.0), |canvas| {
                    canvas.draw_rect(rect(10.0, 5.0), &fill());
                });
                ctx.paint_child(0);
                ctx.canvas().draw_rect(rect(5.0, 5.0), &fill());
            }),
            ("a bounded drawing before a canvas and on it", |ctx| {
                ctx.draw_within(rect(30.0, 5.0), |canvas| {
                    canvas.draw_rect(rect(10.0, 5.0), &fill());
                });
                ctx.canvas().scale(0.5, 0.5);
                ctx.canvas().draw_rect(rect(10.0, 40.0), &fill());
                ctx.draw_within(rect(100.0, 5.0), |canvas| {
                    canvas.draw_rect(rect(10.0, 5.0), &fill());
                });
            }),
            ("a drawing bounded by nothing finite", |ctx| {
                ctx.draw_within(rect(f64::INFINITY, 5.0), |canvas| {
                    canvas.draw_rect(rect(10.0, 5.0), &fill());
                });
            }),
            ("a canvas left empty", |ctx| {
                ctx.canvas().save();
                ctx.canvas().restore();
            }),
            ("runs around a child", |ctx| {
                ctx.canvas().draw_rect(rect(10.0, 10.0), &fill());
                ctx.paint_child(0);
                ctx.canvas().draw_rect(rect(30.0, 5.0), &fill());
            }),
            ("a flood", |ctx| ctx.canvas().draw_paint(&fill())),
            ("ink under a transform and a clip", |ctx| {
                let canvas = ctx.canvas();
                canvas.scale(2.0, 0.5);
                canvas.clip_rect(rect(4.0, 4.0));
                canvas.draw_rect(rect(10.0, 10.0), &fill());
            }),
            ("ink placed outright", |ctx| {
                ctx.canvas()
                    .set_transform(flui_foundation::geometry::Matrix4::identity());
                ctx.canvas().draw_rect(rect(10.0, 10.0), &fill());
            }),
            ("nothing, by where it is", |ctx| {
                let _ = ctx.canvas().transform_matrix();
            }),
            ("a rect that is not finite", |ctx| {
                ctx.canvas().draw_rect(rect(f64::NAN, 10.0), &fill());
            }),
        ];
        for (named, record) in cases {
            let recorded = |measures: bool| {
                let mut rec = FragmentRecorder::new(Offset::ZERO, DevicePixelRatio::ONE);
                rec.begin(Offset::new(7.0, 3.0), DevicePixelRatio::ONE, None, measures);
                let text = crate::pipeline::TextContextHandle::standalone();
                record(&mut PaintContext::new(
                    &mut rec,
                    text.source(),
                    1,
                    Size::ZERO,
                ));
                assert_eq!(rec.end(), 0);
                std::mem::take(rec.ops_mut())
            };
            // A run that draws nothing is recorded, and measured as no operation.
            let extents = |ops: Vec<FragmentOp>| -> Vec<(DamageExtent, bool)> {
                ops.into_iter()
                    .filter_map(|op| match op {
                        FragmentOp::Run(list) => Some((list.damage_extent()?, false)),
                        FragmentOp::Measured(extent) => Some((extent, false)),
                        _ => Some((DamageExtent::Unbounded, true)),
                    })
                    .collect()
            };
            let measured = recorded(true);
            assert!(
                measured.iter().all(|op| !matches!(op, FragmentOp::Run(_))),
                "{named}: a measure keeps no run"
            );
            assert_eq!(extents(measured), extents(recorded(false)), "{named}");
        }
    }

    #[test]
    fn origin_is_baked_into_run_transforms() {
        let mut rec = FragmentRecorder::new(Offset::new(7.0, 3.0), DevicePixelRatio::ONE);
        let text = crate::pipeline::TextContextHandle::standalone();
        let mut ctx = PaintContext::<Leaf>::new(&mut rec, text.source(), 0, Size::ZERO);
        ctx.canvas().draw_rect(rect(10.0, 10.0), &fill());

        let frag = rec.finish();
        let FragmentOp::Run(list) = &frag.ops[0] else {
            panic!("expected a single sealed run, got {:?}", frag.ops);
        };
        // The run's cached bounds reflect the origin translation —
        // local (0,0,10,10) lands at (7,3,17,13) in layer space.
        assert_eq!(
            list.bounds(),
            Some(Rect::from_ltrb(7.0, 3.0, 17.0, 13.0)),
            "record-time bounds must include the node-origin translation",
        );
    }
}
