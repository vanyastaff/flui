//! What a layout decided to show of its children, kept as one answer that paint and the
//! reported clip read instead of computing their own; the semantics and input-region walks
//! read the reported clip. Hit testing reads nothing of it (see the contract).
//!
//! [`OverflowClip`] is the answer of a box that clips its children to its own size only while
//! one of them lies outside it (`RenderStack`, `RenderIndexedStack`, `RenderWrap`,
//! `RenderFittedBox`, `RenderAnimatedSize`, `RenderConstraintsTransformBox`,
//! `RenderAnimatedInset`).
//!
//! # Contract
//!
//! - **One writer, on every exit.** `perform_layout` is three statements: [`OverflowClip::begin`],
//!   the object's own `lay_out`, which returns its size together with whether a child lies
//!   outside it, and [`OverflowClip::commit`] (or [`OverflowClip::commit_shown`]) of that result. An early `return Ok(..)` inside
//!   `lay_out` (no children, a hidden index) gives an answer as the last line does. A layout that
//!   returns `Err`, or panics and is caught by the pipeline, leaves what `begin` wrote: the box
//!   clips to the size it keeps, because the failed pass may already have moved children and no
//!   earlier answer is true of them.
//! - **No answer from a stand-in.** A descendant whose layout failed hands the box a stand-in
//!   size, a size this pass did not compute: zero in the pass where its layout fails, its last
//!   committed size in a later pass that skips it as poisoned. A pass that the walk reports as
//!   degraded therefore commits no answer either: the box keeps clipping as `begin` left it until
//!   it lays out again in a pass that is not degraded. A descendant that recovers below a relayout
//!   boundary does not lay the box out again, so the clip can outlast the failure
//!   (`docs/gaps.md`, "A layout that recovers below a relayout boundary leaves the nodes above it
//!   degraded"). A pass whose size the walk refuses once `perform_layout` returns commits no
//!   answer either, since the box keeps its old geometry. A box that lays out children it does
//!   not show (an indexed stack) refuses only a stand-in its shown child read
//!   ([`OverflowClip::commit_shown`]), so a hidden child that stays poisoned does not keep the
//!   shown one clipped.
//! - **The answer is the geometry.** A box that places children by offset answers whether a
//!   child's rectangle leaves its own ([`OverflowClip::leaves`]), every child it shows, not a
//!   proxy such as a target size or whether the child is positioned, which disagree with where
//!   the child lies on the exits that do not reach them. The fitted box is the one box that does
//!   not place its child by offset: it answers whether its fit crops the child, and its
//!   alignment, a paint property, can still carry the fitted child outside the box unclipped
//!   when it lies beyond -1..=1.
//! - **Readers delegate.** `paint` pushes a clip only when [`OverflowClip::clip`] is `Some`, and
//!   `describe_approximate_paint_clip` returns that same value for every child, so the semantics
//!   walk and the input-region walk cut a child where paint cuts it. Hit testing needs no read:
//!   a box hit test rejects a point outside the box's own size, clipped or not.
//! - **Pure.** The readers are functions of the record and the size handed to them and run no
//!   user code, as the pipeline's walks require of these hooks.
//!
//! The record is a bool, not a rectangle: the rectangle is the box's size, which the hooks are
//! handed, and a stored copy would go stale on a size change committed without the record
//! (ADR-0224).

use flui_foundation::Arity;
use flui_foundation::geometry::{Offset, PRECISION_ERROR_TOLERANCE, Point, Rect, Size};
use flui_painting::paint::Clip;
use flui_rendering::{
    BoxLayoutContext, BoxProtocol, LayoutContextApi, ParentData, Protocol, RenderResult,
};

/// Whether a box must clip its children to its size: `true` until a layout that returned `Ok`,
/// from a pass with no stand-in and with a size the walk accepts, says no child lies outside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OverflowClip {
    clips: bool,
}

impl OverflowClip {
    /// A record no layout has written: the box clips.
    pub(crate) const fn new() -> Self {
        Self { clips: true }
    }

    /// Starts a layout: the box clips until [`Self::commit`] says otherwise.
    pub(crate) fn begin(&mut self) {
        self.clips = true;
    }

    /// Ends a layout. `Ok((size, overflows))` stores `overflows` and hands `size` on when the
    /// pass is one the walk accepts: no descendant's layout in it was degraded to a stand-in, and
    /// `size` passes the walk's own check of a box's output
    /// ([`Protocol::validate_layout_output`]), which runs after `perform_layout` returns and
    /// fails the pass otherwise. `Err` stores nothing. In each of those cases the box keeps
    /// clipping as [`Self::begin`] left it.
    pub(crate) fn commit<'ctx, A, PD>(
        &mut self,
        ctx: &BoxLayoutContext<'ctx, A, PD>,
        laid_out: RenderResult<(Size, bool)>,
    ) -> RenderResult<Size>
    where
        A: Arity,
        PD: ParentData + Default,
        <BoxProtocol as Protocol>::LayoutContext<'ctx, A, PD>:
            LayoutContextApi<'ctx, BoxProtocol, A, PD>,
    {
        let (size, overflows) = laid_out?;
        let answer = (!ctx.descendant_layout_degraded()).then_some(overflows);
        self.store(ctx, size, answer);
        Ok(size)
    }

    /// Ends a layout like [`Self::commit`], for a box that lays out children it does not show
    /// (an indexed stack). `Ok((size, Some(overflows)))` is an answer read from the shown child;
    /// `Ok((size, None))` is a pass whose shown child read a stand-in, which stores nothing. A
    /// stand-in among the children the box does not show holds the answer back no more than
    /// where they lie does: they are neither painted, hit nor published.
    pub(crate) fn commit_shown<'ctx, A, PD>(
        &mut self,
        ctx: &BoxLayoutContext<'ctx, A, PD>,
        laid_out: RenderResult<(Size, Option<bool>)>,
    ) -> RenderResult<Size>
    where
        A: Arity,
        PD: ParentData + Default,
        <BoxProtocol as Protocol>::LayoutContext<'ctx, A, PD>:
            LayoutContextApi<'ctx, BoxProtocol, A, PD>,
    {
        let (size, answer) = laid_out?;
        self.store(ctx, size, answer);
        Ok(size)
    }

    /// Stores `answer` when there is one and the walk accepts `size`.
    fn store<'ctx, A, PD>(
        &mut self,
        ctx: &BoxLayoutContext<'ctx, A, PD>,
        size: Size,
        answer: Option<bool>,
    ) where
        A: Arity,
        PD: ParentData + Default,
        <BoxProtocol as Protocol>::LayoutContext<'ctx, A, PD>:
            LayoutContextApi<'ctx, BoxProtocol, A, PD>,
    {
        let Some(overflows) = answer else {
            return;
        };
        let accepted = <BoxProtocol as Protocol>::validate_layout_output(
            "OverflowClip",
            ctx.constraints(),
            &size,
        )
        .is_ok();
        if accepted {
            self.clips = overflows;
        }
    }

    /// Whether a child of `child_size` at `offset` leaves a box of `size` on any side by more
    /// than [`PRECISION_ERROR_TOLERANCE`]. A child aligned to the far edge sits at
    /// `size - child_size`, and adding `child_size` back can round past `size`: the tolerance
    /// keeps a child that fits from reading as one that overflows. It is absolute, 1e-10 px,
    /// more than one `f64` ulp of a side shorter than 2^19 px (524,288 px); on a longer side
    /// a child that fits can still read as leaving it by an ulp, and the box clips nothing of
    /// it.
    pub(crate) fn leaves(size: Size, offset: Offset, child_size: Size) -> bool {
        offset.dx < -PRECISION_ERROR_TOLERANCE
            || offset.dy < -PRECISION_ERROR_TOLERANCE
            || offset.dx + child_size.width - size.width > PRECISION_ERROR_TOLERANCE
            || offset.dy + child_size.height - size.height > PRECISION_ERROR_TOLERANCE
    }

    /// The box's rectangle when it must clip and `behavior` clips, else `None`.
    pub(crate) fn clip(&self, behavior: Clip, size: Size) -> Option<Rect> {
        (self.clips && behavior != Clip::None).then(|| Rect::from_origin_size(Point::ZERO, size))
    }

    /// Whether the box must clip: a child of the last committed layout lies outside it, or no
    /// layout has committed an answer since the last one began.
    pub(crate) const fn clips(&self) -> bool {
        self.clips
    }
}

impl Default for OverflowClip {
    fn default() -> Self {
        Self::new()
    }
}
