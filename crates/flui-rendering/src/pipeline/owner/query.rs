//! Memoizing intrinsic/dry-layout query walks.
//!
//! These walks share one skeleton: a [`QueryWalk`] lease on the tree enters each node as the walk
//! reaches it and holds its in-flight bit for the node's own computation, making re-entry through
//! a cyclic child link detectable rather than UB.

use flui_foundation::geometry::{Axis, Size};
use flui_foundation::{RenderId, ensure_stack};
use smallvec::SmallVec;

/// Inline child capacity for dry-layout and intrinsic query scratch slices.
const INLINE_QUERY_CHILDREN: usize = 8;

use crate::constraints::Constraints;
use crate::context::{DryLayoutChildRequest, DryLayoutChildResponse};
use crate::layout::{End, Limit, Room};
use crate::parent_data::ParentData;
use crate::pipeline::{RatioLender, TextLender};
use crate::storage::{EnterRefusal, RenderTree};

use super::{
    PipelineOwner,
    poison::{LayoutFailureKind, LayoutPoison},
    subtree_arena::QueryWalk,
};

// ============================================================================
// Phase-generic query methods on PipelineOwner
// ============================================================================

impl PipelineOwner {
    /// One intrinsic dimension of a box subtree, memoized per node.
    ///
    /// Every node's answer for `(dimension, extent)` is cached in its
    /// `RenderState` layout cache, and `mark_needs_layout` clears the cache with
    /// boundary-crossing escalation. Repeated probes of the same child
    /// at the same extent — the canonical N-child container pattern —
    /// cost one computation each.
    ///
    /// Average O(subtree) on a cold cache, O(1) per cached node;
    /// worst case adds the hash-collision factor of the per-node maps.
    ///
    /// # Errors
    ///
    /// [`RenderError::NodeNotFound`](crate::error::RenderError::NodeNotFound)
    /// for a stale/foreign id,
    /// [`RenderError::ProtocolMismatch`](crate::error::RenderError::ProtocolMismatch)
    /// if the subtree contains a sliver node (box intrinsics are
    /// undefined there).
    pub fn box_intrinsic_dimension(
        &mut self,
        id: RenderId,
        dimension: crate::storage::IntrinsicDimension,
        extent: f64,
    ) -> crate::error::RenderResult<f64> {
        self.run_query(id, Memo::Cache, |walk, ctx| {
            intrinsic_root(walk, ctx, id, dimension, extent)
        })
    }

    /// The size a box subtree WOULD take under `constraints`, memoized
    /// per `(node, constraints)` (a dry layout).
    ///
    /// # Errors
    ///
    /// Same surface as [`Self::box_intrinsic_dimension`].
    pub fn box_dry_layout(
        &mut self,
        id: RenderId,
        constraints: crate::constraints::BoxConstraints,
    ) -> crate::error::RenderResult<flui_foundation::geometry::Size> {
        self.run_query(id, Memo::Cache, |walk, ctx| {
            dry_layout_query(walk, ctx, id, constraints)
        })
    }

    /// The dry baseline of a box node for `constraints`, memoized per
    /// `(constraints, baseline)` (a dry baseline). The
    /// computed answer may be `None` ("no baseline"); that answer is
    /// cached too.
    ///
    /// # Errors
    ///
    /// Same surface as [`Self::box_intrinsic_dimension`].
    pub fn box_dry_baseline(
        &mut self,
        id: RenderId,
        constraints: crate::constraints::BoxConstraints,
        baseline: crate::traits::TextBaseline,
    ) -> crate::error::RenderResult<Option<f64>> {
        self.run_query(id, Memo::Cache, |walk, ctx| {
            dry_baseline_query(walk, ctx, id, constraints, baseline)
        })
    }

    /// [`Self::box_intrinsic_dimension`] computed again at every node of the subtree, reading
    /// and writing no layout cache and recording no layout poison (ADR-0406 §4): the answer
    /// the subtree gives now, which a test holds to its layout without moving what a later
    /// query or a mark would find.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn box_intrinsic_dimension_uncached(
        &mut self,
        id: RenderId,
        dimension: crate::storage::IntrinsicDimension,
        extent: f64,
    ) -> crate::error::RenderResult<f64> {
        self.run_query(id, Memo::Bypass, |walk, ctx| {
            intrinsic_root(walk, ctx, id, dimension, extent)
        })
    }

    /// [`Self::box_dry_layout`] computed again at every node of the subtree, as
    /// [`Self::box_intrinsic_dimension_uncached`] computes an intrinsic.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn box_dry_layout_uncached(
        &mut self,
        id: RenderId,
        constraints: crate::constraints::BoxConstraints,
    ) -> crate::error::RenderResult<flui_foundation::geometry::Size> {
        self.run_query(id, Memo::Bypass, |walk, ctx| {
            dry_layout_query(walk, ctx, id, constraints)
        })
    }

    /// [`Self::box_dry_baseline`] computed again at every node of the subtree, as
    /// [`Self::box_intrinsic_dimension_uncached`] computes an intrinsic.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn box_dry_baseline_uncached(
        &mut self,
        id: RenderId,
        constraints: crate::constraints::BoxConstraints,
        baseline: crate::traits::TextBaseline,
    ) -> crate::error::RenderResult<Option<f64>> {
        self.run_query(id, Memo::Bypass, |walk, ctx| {
            dry_baseline_query(walk, ctx, id, constraints, baseline)
        })
    }

    /// The distance from the top of box `id` to its first baseline of `baseline` kind after
    /// its layout, as its parent's layout reads it: through every box whose line is that of a child
    /// or the highest of several ([`LineOwner`](crate::traits::LineOwner)).
    ///
    /// # Errors
    ///
    /// [`RenderError::NodeNotFound`](crate::error::RenderError::NodeNotFound) for a stale or
    /// foreign id, and the error the box's own baseline query returns.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn box_actual_baseline(
        &mut self,
        id: RenderId,
        baseline: crate::traits::TextBaseline,
    ) -> crate::error::RenderResult<Option<f64>> {
        if !self.render_tree.contains(id) {
            return Err(crate::error::RenderError::NodeNotFound(id));
        }
        let lease = self.render_tree.lease();
        super::subtree_arena::distance_to_actual_baseline(&lease, id, baseline).line
    }

    /// Run `query` over the subtree at `id` on a lease of the tree. A walk that memoizes
    /// fills layout caches and may poison (and unflag) nodes, so it forgets the scheduler's
    /// layout walks and drains what it recorded into the poison table; a walk that bypasses
    /// the caches changes neither, and drops what it recorded.
    fn run_query<T>(
        &mut self,
        id: RenderId,
        memo: Memo,
        query: impl FnOnce(
            &QueryWalk<'_, '_>,
            &mut QueryPoisonContext<'_>,
        ) -> crate::error::RenderResult<T>,
    ) -> crate::error::RenderResult<T> {
        if memo == Memo::Cache {
            self.scheduler.forget_layout_walks();
        }
        let text = self.text_handle();
        let Self {
            render_tree,
            layout_poison,
            text_measurers,
            text_sizing,
            device_pixel_ratio,
            ratio_readers,
            ..
        } = self;
        if !render_tree.contains(id) {
            return Err(crate::error::RenderError::NodeNotFound(id));
        }
        let lease = render_tree.lease();
        let walk = QueryWalk::over(&lease, memo);
        let mut ctx = QueryPoisonContext::new(
            layout_poison,
            TextLender::new(
                text.cell(),
                text_measurers,
                text_sizing,
                RatioLender::new(device_pixel_ratio.get(), ratio_readers),
            ),
            memo,
        );
        let result = query(&walk, &mut ctx);
        let QueryPoisonContext {
            failures,
            successes,
            ..
        } = ctx;
        if memo == Memo::Cache {
            apply_query_poison_drain(render_tree, layout_poison, failures, successes);
        }
        result
    }
}

/// Whether a query walk reads and writes the per-node layout caches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Memo {
    /// Answer from a node's cache, and cache what is computed.
    Cache,
    /// Compute every node again and cache nothing: a check that the answers agree with the
    /// layout, which must leave the caches as a later query or mark finds them.
    #[cfg_attr(
        not(any(test, feature = "testing")),
        expect(
            dead_code,
            reason = "only the testing kit's prediction check bypasses the caches"
        )
    )]
    Bypass,
}

/// The intrinsic query of a walk's root: the root's own failure is recorded exactly like a
/// dirty root's in `run_layout`. The failure closures only see parent/child pairs, so the
/// root of the query must be counted here or it would never accrue budget itself.
fn intrinsic_root(
    walk: &QueryWalk<'_, '_>,
    ctx: &mut QueryPoisonContext<'_>,
    id: RenderId,
    dimension: crate::storage::IntrinsicDimension,
    extent: f64,
) -> crate::error::RenderResult<f64> {
    let result = intrinsic_query(walk, ctx, id, dimension, extent);
    if let Err(e) = &result {
        ctx.note_failure(id, id, e);
    }
    result
}

// ============================================================================
// Poison context and free query functions
// ============================================================================

/// Poison context threaded through the query walks: a read-only view
/// of the owner's [`LayoutPoison`] for skip checks plus the failure /
/// success sinks the walk records into. Kept as one bundle so the
/// recursive free functions stay readable. Records are drained into
/// the owner's poison table by [`apply_query_poison_drain`] after the
/// walk's borrows are released.
pub(super) struct QueryPoisonContext<'a> {
    poison: &'a LayoutPoison,
    /// Whether the walk reads and writes the per-node layout caches.
    memo: Memo,
    /// The UI runtime's text context, lent to every node the query measures;
    /// each loan records the node it was made for.
    text: TextLender<'a>,
    pub(super) failures: Vec<(
        RenderId,
        RenderId,
        LayoutFailureKind,
        Option<crate::storage::ErasedConstraints>,
    )>,
    pub(super) successes: Vec<RenderId>,
    /// How often the walk answered for a poisoned node. An answer computed over a rise of it is
    /// built on a stand-in, and is not kept.
    pub(super) stand_ins: u64,
    /// How often a question about a content went on over a child that refused a dry layout
    /// ([`refused`]). An answer computed over a rise of it is not kept either, but nothing is wrong
    /// with the child.
    pub(super) refusals: u64,
}

impl<'a> QueryPoisonContext<'a> {
    pub(super) fn new(poison: &'a LayoutPoison, text: TextLender<'a>, memo: Memo) -> Self {
        Self {
            poison,
            memo,
            text,
            failures: Vec::new(),
            successes: Vec::new(),
            stand_ins: 0,
            refusals: 0,
        }
    }

    /// How often the walk went on over an answer that rests on nothing: a rise of it over a node's
    /// computation keeps the answer out of the node's cache.
    const fn unkept(&self) -> u64 {
        self.stand_ins + self.refusals
    }

    /// True while `id` is layout-poisoned (the intrinsic query must
    /// skip it, returning its last-good cached value or 0.0).
    #[inline]
    fn is_poisoned(&self, id: RenderId) -> bool {
        self.poison.is_poisoned(id)
    }

    /// Records a child-query failure swallowed at a recursion closure:
    /// `parent` is the node whose own measurement invoked the query,
    /// `failed` the child whose query returned `err`. Intrinsic queries
    /// carry no layout constraints, so the attempt slot is `None` and
    /// the entry's previous last-attempt constraints stay intact.
    fn note_failure(
        &mut self,
        parent: RenderId,
        failed: RenderId,
        err: &crate::error::RenderError,
    ) {
        if err.is_recoverable_layout_error() {
            return;
        }
        self.failures
            .push((parent, failed, LayoutFailureKind::of(err), None));
    }

    /// Records a child-query success, but only for a node with open
    /// (not yet poisoned) failure records — the poison skip returns
    /// cached/0.0 through the same `Ok` channel, and that stand-in
    /// must not be misread as a recovery.
    fn note_success(&mut self, id: RenderId) {
        if self.poison.has_open_failures(id) {
            self.successes.push(id);
        }
    }
}

/// Feeds a finished query walk's failure/success sinks into the
/// owner's poison table. On a 0 → 1 poison transition the failed
/// node's `NEEDS_LAYOUT` is cleared (its last committed geometry
/// stands, so paint shows last-good content rather than skipping the
/// node forever); parent flags are NOT touched here — unlike the
/// layout walk, an out-of-layout probe never set them.
///
/// Takes the sinks unpacked (rather than the whole [`QueryPoisonContext`])
/// so the caller's shared borrow of the poison table has ended before
/// `layout_poison` is taken mutably.
fn apply_query_poison_drain(
    render_tree: &RenderTree,
    layout_poison: &mut LayoutPoison,
    failures: Vec<(
        RenderId,
        RenderId,
        LayoutFailureKind,
        Option<crate::storage::ErasedConstraints>,
    )>,
    successes: Vec<RenderId>,
) {
    for succeeded in successes {
        layout_poison.note_success(succeeded);
    }
    for (parent, failed, kind, first_report) in layout_poison.note_failures(&failures) {
        if let Some(node) = render_tree.get(failed) {
            node.clear_needs_layout();
        }
        if first_report {
            tracing::error!(
                ?failed,
                ?parent,
                ?kind,
                "layout poison engaged: intrinsic query failed with a structural \
                 error (or exhausted its retry budget); the node is skipped in \
                 later queries until freshly invalidated (mark_needs_layout) or \
                 reassembled. \
                 Its last-good cached value (or 0.0) stands in.",
            );
        } else {
            tracing::debug!(
                ?failed,
                ?parent,
                ?kind,
                "layout poison re-engaged after a fresh invalidation; the \
                 node's intrinsic query still fails and stays skipped.",
            );
        }
    }
}

/// Builds the per-child parent-data slice for the current node's children: a copy of each
/// child's committed parent data.
///
/// The slice is built from owned `Box<dyn ParentData>` values so it can
/// coexist with the entered nodes that the recursion closure needs.
fn build_child_parent_data(
    walk: &QueryWalk<'_, '_>,
    children: &[RenderId],
) -> SmallVec<[Option<Box<dyn ParentData>>; INLINE_QUERY_CHILDREN]> {
    children
        .iter()
        .map(|child_id| walk.child_parent_data(*child_id))
        .collect()
}

/// Borrows the owned parent-data boxes as a `&[Option<&dyn ParentData>]`
/// suitable for passing to `*_raw` methods.
fn parent_data_refs(
    owned: &[Option<Box<dyn ParentData>>],
) -> SmallVec<[Option<&dyn ParentData>; INLINE_QUERY_CHILDREN]> {
    owned.iter().map(|opt| opt.as_deref()).collect()
}

/// Recursive memoized intrinsic query over the leased tree.
///
/// Per node: cache peek → on miss, run the object's `intrinsic_raw`
/// with a child callback that recurses through this same function →
/// store the result. Errors inside the child callback are stashed and
/// re-raised after the object call returns (the raw callback channel
/// is infallible by design — same convention as the hit-test walk).
///
/// `ctx` carries the layout-poison table: a poisoned node is skipped
/// (its last-good cached value, or 0.0 when it never succeeded, stands
/// in) and child-query failures feed the same retry budget the layout
/// walk uses.
pub(super) fn intrinsic_query(
    walk: &QueryWalk<'_, '_>,
    ctx: &mut QueryPoisonContext<'_>,
    id: RenderId,
    dimension: crate::storage::IntrinsicDimension,
    extent: f64,
) -> crate::error::RenderResult<f64> {
    ensure_stack(|| intrinsic_query_impl(walk, ctx, id, dimension, extent))
}

/// Body of [`intrinsic_query`]; split out so every recursion level
/// enters through the [`ensure_stack`] probe.
fn intrinsic_query_impl(
    walk: &QueryWalk<'_, '_>,
    ctx: &mut QueryPoisonContext<'_>,
    id: RenderId,
    dimension: crate::storage::IntrinsicDimension,
    extent: f64,
) -> crate::error::RenderResult<f64> {
    let mut held = match walk.enter(id) {
        Ok(held) => held,
        Err(EnterRefusal::Missing) => return Err(crate::error::RenderError::NodeNotFound(id)),
        Err(EnterRefusal::InFlight) => {
            // Only reachable through a cyclic child link: the node's own
            // computation is still on the stack. Degenerate-but-defined in
            // release; loud in debug.
            debug_assert!(
                false,
                "intrinsic query re-entered node {id:?} mid-computation — cyclic child links"
            );
            return Ok(0.0);
        }
    };
    let node = held.node_mut();

    // Layout-poison skip: do not re-measure a node that exhausted its
    // retry budget until it is freshly invalidated. The cache is only
    // written on success, so a hit is a real previously computed
    // answer; a miss falls back to 0.0 — the same value the
    // error-swallow path used before the poison mechanism existed. The
    // slot is restored before returning, exactly like the error path
    // below. A walk that bypasses the caches computes a poisoned node
    // again too: it answers what the node says now, and records no poison.
    if ctx.memo == Memo::Cache && ctx.is_poisoned(id) {
        ctx.stand_ins += 1;
        let value = node
            .as_box()
            .and_then(|entry| {
                entry
                    .state()
                    .layout_cache()
                    .peek_intrinsic(dimension, extent)
            })
            .unwrap_or(0.0);
        return Ok(value);
    }

    (|| {
        let Some(entry) = node.as_box_mut() else {
            return Err(crate::error::RenderError::ProtocolMismatch {
                node_protocol: "sliver",
                constraints_protocol: "box",
            });
        };
        if ctx.memo == Memo::Cache
            && let Some(hit) = entry
                .state()
                .layout_cache()
                .peek_intrinsic(dimension, extent)
        {
            return Ok(hit);
        }

        let unkept_before = ctx.unkept();
        let children: SmallVec<[RenderId; INLINE_QUERY_CHILDREN]> =
            SmallVec::from_slice(entry.links().children());

        // Build the per-child parent-data slice before creating the recursion
        // closure. The owned boxes coexist with the &walk the closure needs.
        let child_parent_data_owned = build_child_parent_data(walk, &children);
        let child_parent_data_refs = parent_data_refs(&child_parent_data_owned);

        let value = {
            let answering = Answering::content_of(entry.render_object());
            let text = ctx.text;
            let mut child_query =
                |index, request| child_answer(walk, ctx, id, &children, index, request, answering);
            let mut query = crate::context::BoxIntrinsicsContext::new(
                children.len(),
                &child_parent_data_refs,
                &mut child_query,
                text.source(id),
            );
            entry
                .render_object()
                .intrinsic_raw(dimension, extent, &mut query)
        }?;
        if ctx.memo == Memo::Cache && ctx.unkept() == unkept_before {
            entry
                .state_mut()
                .layout_cache_mut()
                .insert_intrinsic(dimension, extent, value);
        }
        Ok(value)
    })()
}

/// Recursive memoized dry-layout query; same skeleton as
/// [`intrinsic_query`] with `(constraints → Size)` payloads.
///
/// `ctx` is threaded through only so intrinsic sub-queries keep their
/// poison skip; dry-layout's own collapse sites do not feed the retry
/// budget (out of the intrinsic channel's scope).
pub(super) fn dry_layout_query(
    walk: &QueryWalk<'_, '_>,
    ctx: &mut QueryPoisonContext<'_>,
    id: RenderId,
    constraints: crate::constraints::BoxConstraints,
) -> crate::error::RenderResult<flui_foundation::geometry::Size> {
    ensure_stack(|| dry_layout_query_impl(walk, ctx, id, constraints))
}

/// Body of [`dry_layout_query`]; split out so every recursion level
/// enters through the [`ensure_stack`] probe.
fn dry_layout_query_impl(
    walk: &QueryWalk<'_, '_>,
    ctx: &mut QueryPoisonContext<'_>,
    id: RenderId,
    constraints: crate::constraints::BoxConstraints,
) -> crate::error::RenderResult<flui_foundation::geometry::Size> {
    let mut held = match walk.enter(id) {
        Ok(held) => held,
        Err(EnterRefusal::Missing) => return Err(crate::error::RenderError::NodeNotFound(id)),
        Err(EnterRefusal::InFlight) => {
            debug_assert!(
                false,
                "dry-layout query re-entered node {id:?} mid-computation — cyclic child links"
            );
            return Ok(flui_foundation::geometry::Size::ZERO);
        }
    };
    let node = held.node_mut();
    (|| {
        let Some(entry) = node.as_box_mut() else {
            return Err(crate::error::RenderError::ProtocolMismatch {
                node_protocol: "sliver",
                constraints_protocol: "box",
            });
        };
        if ctx.memo == Memo::Cache
            && let Some(hit) = entry.state().layout_cache().peek_dry_layout(constraints)
        {
            return Ok(hit);
        }

        let unkept_before = ctx.unkept();
        let children: SmallVec<[RenderId; INLINE_QUERY_CHILDREN]> =
            SmallVec::from_slice(entry.links().children());

        // Build the per-child parent-data slice strictly before the recursion
        // closure — no new re-entrancy surface, no aliasing with the walk.
        let child_parent_data_owned = build_child_parent_data(walk, &children);
        let child_parent_data_refs = parent_data_refs(&child_parent_data_owned);

        let value = {
            let text = ctx.text;
            let mut child_query = |index, request| {
                child_answer(walk, ctx, id, &children, index, request, Answering::Dry)
            };
            let mut query = crate::context::BoxDryLayoutContext::new(
                children.len(),
                &child_parent_data_refs,
                &mut child_query,
                text.source(id),
            );
            entry
                .render_object()
                .dry_layout_raw(constraints, &mut query)
        }?;
        if ctx.memo == Memo::Cache && ctx.unkept() == unkept_before {
            entry
                .state_mut()
                .layout_cache_mut()
                .insert_dry_layout(constraints, value);
        }
        Ok(value)
    })()
}

/// Recursive memoized dry-baseline query; same skeleton as
/// [`dry_layout_query`] with `(constraints, baseline → Option<f64>)`
/// payloads. `ctx` is threaded through for intrinsic sub-queries only
/// (see [`dry_layout_query`]).
pub(super) fn dry_baseline_query(
    walk: &QueryWalk<'_, '_>,
    ctx: &mut QueryPoisonContext<'_>,
    id: RenderId,
    constraints: crate::constraints::BoxConstraints,
    baseline: crate::traits::TextBaseline,
) -> crate::error::RenderResult<Option<f64>> {
    ensure_stack(|| dry_baseline_query_impl(walk, ctx, id, constraints, baseline))
}

/// Body of [`dry_baseline_query`]; split out so every recursion level
/// enters through the [`ensure_stack`] probe.
fn dry_baseline_query_impl(
    walk: &QueryWalk<'_, '_>,
    ctx: &mut QueryPoisonContext<'_>,
    id: RenderId,
    constraints: crate::constraints::BoxConstraints,
    baseline: crate::traits::TextBaseline,
) -> crate::error::RenderResult<Option<f64>> {
    let mut held = match walk.enter(id) {
        Ok(held) => held,
        Err(EnterRefusal::Missing) => return Err(crate::error::RenderError::NodeNotFound(id)),
        Err(EnterRefusal::InFlight) => {
            debug_assert!(
                false,
                "dry-baseline query re-entered node {id:?} mid-computation — cyclic child links"
            );
            return Ok(None);
        }
    };
    let node = held.node_mut();
    (|| {
        let Some(entry) = node.as_box_mut() else {
            return Err(crate::error::RenderError::ProtocolMismatch {
                node_protocol: "sliver",
                constraints_protocol: "box",
            });
        };
        if ctx.memo == Memo::Cache
            && let Some(hit) = entry
                .state()
                .layout_cache()
                .peek_dry_baseline(constraints, baseline)
        {
            return Ok(hit);
        }

        let unkept_before = ctx.unkept();
        let children: SmallVec<[RenderId; INLINE_QUERY_CHILDREN]> =
            SmallVec::from_slice(entry.links().children());

        // Build the per-child parent-data slice strictly before the recursion
        // closure — no new re-entrancy surface, no aliasing with the walk.
        let child_parent_data_owned = build_child_parent_data(walk, &children);
        let child_parent_data_refs = parent_data_refs(&child_parent_data_owned);

        let value = {
            let text = ctx.text;
            let mut child_query = |index, request| {
                child_answer(walk, ctx, id, &children, index, request, Answering::Dry)
            };
            let mut query = crate::context::BoxDryBaselineContext::new(
                children.len(),
                &child_parent_data_refs,
                &mut child_query,
                text.source(id),
            );
            entry
                .render_object()
                .dry_baseline_raw(constraints, baseline, &mut query)
        }?;
        if ctx.memo == Memo::Cache && ctx.unkept() == unkept_before {
            entry
                .state_mut()
                .layout_cache_mut()
                .insert_dry_baseline(constraints, baseline, value);
        }
        Ok(value)
    })()
}

/// What a parent asks its children for: how a failure and a refusal of a child are taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answering {
    /// A question about its content, in one body: a failed content of a child feeds the retry budget
    /// of the child, and one that refuses a dry layout counts as empty ([`refused`]).
    Content,
    /// An intrinsic of the old form: a refusal is the error of the parent.
    Intrinsic,
    /// A dry layout or a dry baseline: the errors of a child are those of the parent, and feed no
    /// budget.
    Dry,
}

impl Answering {
    /// The question about a content that `object` answers.
    fn content_of(object: &dyn crate::traits::RenderObject<crate::protocol::BoxProtocol>) -> Self {
        if object.takes_rooms() {
            Self::Content
        } else {
            Self::Intrinsic
        }
    }
}

/// The size of a child that refused `err` a dry layout under `constraints`, while its parent answers a
/// question about its content in one body: the least, as of an empty child (ADR-0521 §3). The body
/// asks for whole sizes where the question is about one axis, so a scroll view without a height does
/// not take the width from a box that has one. Any other error is a defect or stops the frame, and is
/// handed on.
pub(super) fn refused(
    err: crate::error::RenderError,
    constraints: crate::constraints::BoxConstraints,
) -> crate::error::RenderResult<Size> {
    if !err.is_dry_layout_refusal() {
        return Err(err);
    }
    tracing::debug!(%err, "a child refused a dry layout within a question about a content");
    Ok(constraints.smallest())
}

/// The answer of child `index` of `parent` to `request`, by the walk of its kind.
fn child_answer(
    walk: &QueryWalk<'_, '_>,
    ctx: &mut QueryPoisonContext<'_>,
    parent: RenderId,
    children: &[RenderId],
    index: usize,
    request: DryLayoutChildRequest,
    answering: Answering,
) -> crate::error::RenderResult<DryLayoutChildResponse> {
    let Some(&child) = children.get(index) else {
        let err = crate::error::RenderError::contract_violation(
            "child query",
            "child index out of range for this node's children",
        );
        if answering != Answering::Dry {
            ctx.note_failure(parent, parent, &err);
        }
        return Err(err);
    };
    let answer = match request {
        DryLayoutChildRequest::Intrinsic(dimension, extent) => {
            intrinsic_query(walk, ctx, child, dimension, extent)
                .map(DryLayoutChildResponse::Intrinsic)
        }
        DryLayoutChildRequest::Content(room) => {
            room_query(walk, ctx, child, room).map(DryLayoutChildResponse::DryLayout)
        }
        DryLayoutChildRequest::DryLayout(constraints) => {
            let size = dry_layout_query(walk, ctx, child, constraints);
            let size = match size {
                Err(err) if answering == Answering::Content => {
                    ctx.refusals += 1;
                    refused(err, constraints)
                }
                size => size,
            };
            return size.map(DryLayoutChildResponse::DryLayout);
        }
        DryLayoutChildRequest::Baseline(constraints, baseline) => {
            return dry_baseline_query(walk, ctx, child, constraints, baseline)
                .map(DryLayoutChildResponse::Baseline);
        }
    };
    if answering != Answering::Dry {
        match &answer {
            Ok(_) => ctx.note_success(child),
            Err(err) => ctx.note_failure(parent, child, err),
        }
    }
    answer
}

/// The size box `id` takes in `room`: its dry layout, unless the room asks about its content.
pub(super) fn room_query(
    walk: &QueryWalk<'_, '_>,
    ctx: &mut QueryPoisonContext<'_>,
    id: RenderId,
    room: Room,
) -> crate::error::RenderResult<Size> {
    match room.constraints() {
        Some(constraints) => dry_layout_query(walk, ctx, id, constraints),
        None => ensure_stack(|| content_query_impl(walk, ctx, id, room)),
    }
}

/// The size of a box in a room that asks about its content, memoized as [`intrinsic_query`] is.
fn content_query_impl(
    walk: &QueryWalk<'_, '_>,
    ctx: &mut QueryPoisonContext<'_>,
    id: RenderId,
    room: Room,
) -> crate::error::RenderResult<Size> {
    let mut held = match walk.enter(id) {
        Ok(held) => held,
        Err(EnterRefusal::Missing) => return Err(crate::error::RenderError::NodeNotFound(id)),
        Err(EnterRefusal::InFlight) => {
            debug_assert!(
                false,
                "content query re-entered node {id:?} mid-computation — cyclic child links"
            );
            return Ok(room.clamp(Size::ZERO));
        }
    };
    let Some(entry) = held.node_mut().as_box_mut() else {
        return Err(crate::error::RenderError::ProtocolMismatch {
            node_protocol: "sliver",
            constraints_protocol: "box",
        });
    };
    if !entry.render_object().takes_rooms() {
        drop(held);
        return content_query_of_old_form(walk, ctx, id, room);
    }
    let kept = (ctx.memo == Memo::Cache)
        .then(|| entry.state().layout_cache().peek_content(room))
        .flatten();
    // As an intrinsic: a poisoned node is not measured again until it is marked.
    if ctx.memo == Memo::Cache && ctx.is_poisoned(id) {
        ctx.stand_ins += 1;
        return Ok(kept.unwrap_or_else(|| room.clamp(Size::ZERO)));
    }
    if let Some(kept) = kept {
        return Ok(kept);
    }

    let unkept_before = ctx.unkept();
    let children: SmallVec<[RenderId; INLINE_QUERY_CHILDREN]> =
        SmallVec::from_slice(entry.links().children());
    let parent_data = build_child_parent_data(walk, &children);
    let parent_data = parent_data_refs(&parent_data);
    let size = {
        let text = ctx.text;
        let mut child_query = |index, request| {
            child_answer(walk, ctx, id, &children, index, request, Answering::Content)
        };
        let mut query = crate::context::BoxDryLayoutContext::new(
            children.len(),
            &parent_data,
            &mut child_query,
            text.source(id),
        );
        entry.render_object().content_size_raw(room, &mut query)
    }?;
    if ctx.memo == Memo::Cache && ctx.unkept() == unkept_before {
        entry
            .state_mut()
            .layout_cache_mut()
            .insert_content(room, size);
    }
    Ok(size)
}

/// The answer of a box written as a [`RenderBox`](crate::traits::RenderBox) (ADR-0521 §8): along an
/// axis whose content is asked, its intrinsic at the upper end of the other, and across it the dry
/// layout at that size.
fn content_query_of_old_form(
    walk: &QueryWalk<'_, '_>,
    ctx: &mut QueryPoisonContext<'_>,
    id: RenderId,
    room: Room,
) -> crate::error::RenderResult<Size> {
    use crate::storage::IntrinsicDimension::{MaxHeight, MaxWidth, MinHeight, MinWidth};
    let upper = |axis| match room.limit(axis) {
        Limit::At(most) => most,
        Limit::Open | Limit::Content(_) => f64::INFINITY,
    };
    let mut content = |axis, least, most| {
        let dimension = match room.asks(axis) {
            None => return Ok(None),
            Some(End::Least) => least,
            Some(End::Most) => most,
        };
        intrinsic_query(walk, ctx, id, dimension, upper(axis.opposite())).map(Some)
    };
    let width = content(Axis::Horizontal, MinWidth, MaxWidth)?;
    let height = content(Axis::Vertical, MinHeight, MaxHeight)?;
    let along = |room: Room, axis, extent: Option<f64>| {
        extent.map_or(room, |extent| room.give(axis, extent..=extent))
    };
    let given = along(along(room, Axis::Horizontal, width), Axis::Vertical, height);
    // Where both extents are settled the box has no choice, and is not asked.
    let size = match given.constraints() {
        Some(constraints) if !constraints.is_tight() => {
            dry_layout_query(walk, ctx, id, constraints).or_else(|err| {
                ctx.refusals += 1;
                refused(err, constraints)
            })?
        }
        _ => given.clamp(Size::ZERO),
    };
    Ok(Size::new(
        width.unwrap_or(size.width),
        height.unwrap_or(size.height),
    ))
}
